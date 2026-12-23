// Copyright (C) The Infumap Authors
// This file is part of Infumap.
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as
// published by the Free Software Foundation, either version 3 of the
// License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

use infusdk::item::work::WorkFields;
use infusdk::item::{ItemType, NoteFlags, TableFlags};
use infusdk::util::uid::new_uid;

use super::*;

fn answer(answer_type: WorkAnswerType) -> WorkAnswer {
  WorkAnswer { answer_type, columns: None, allow_irrelevant: false }
}

fn table(columns: &[&str]) -> WorkAnswer {
  WorkAnswer {
    answer_type: WorkAnswerType::Table,
    columns: Some(columns.iter().map(|name| (*name).to_owned()).collect()),
    allow_irrelevant: false,
  }
}

fn work_item() -> Item {
  Item::new_work(&new_uid(), new_ordering(), Vector { x: 0, y: 0 }, 12 * GRID_SIZE, RelationshipToParent::Child, {
    WorkFields::default()
  })
}

/// The problems a call has, as (path, message).
fn problems(answer: &WorkAnswer, arguments: Value) -> Vec<(String, String)> {
  match read_answer(answer, &arguments) {
    Ok(read) => panic!("expected problems, read {read:?}"),
    Err(problems) => problems.into_iter().map(|problem| (problem.path, problem.message)).collect(),
  }
}

fn one_problem(answer: &WorkAnswer, arguments: Value) -> (String, String) {
  let problems = problems(answer, arguments);
  assert_eq!(problems.len(), 1, "{problems:?}");
  problems.into_iter().next().unwrap()
}

/// The items a call builds for a work item, its own item first.
fn built(answer: &WorkAnswer, arguments: Value) -> Vec<Item> {
  let read = read_answer(answer, &arguments).unwrap_or_else(|problems| panic!("{}", problems_text(&problems)));
  let ReadAnswer::Answer(spec) = read else { panic!("not relevant") };
  let work_item = work_item();
  build_answer(spec, &"owner".to_owned(), &work_item, None).unwrap()
}

fn children<'a>(items: &'a [Item], parent: &Item) -> Vec<&'a Item> {
  items.iter().filter(|item| item.parent_id.as_ref() == Some(&parent.id)).collect()
}

/// Every keyword in a schema, so the test can hold schemas to the subset meant to be accepted everywhere.
fn keywords(schema: &Value, out: &mut Vec<String>) {
  let Value::Object(map) = schema else { return };
  for (key, value) in map {
    out.push(key.clone());
    match key.as_str() {
      "properties" => value.as_object().unwrap().values().for_each(|property| keywords(property, out)),
      "items" => keywords(value, out),
      _ => {}
    }
  }
}

#[test]
fn each_answer_type_has_a_tool_in_the_portable_subset() {
  let portable = ["type", "properties", "required", "items", "enum", "minimum", "maximum", "description"];
  let mut answers = [
    WorkAnswerType::Note,
    WorkAnswerType::Markdown,
    WorkAnswerType::Composite,
    WorkAnswerType::Table,
    WorkAnswerType::Rating,
  ]
  .into_iter()
  .map(answer)
  .collect::<Vec<_>>();
  answers.push(table(&["Company", "Date"]));
  for mut answer in answers {
    for allow_irrelevant in [false, true] {
      answer.allow_irrelevant = allow_irrelevant;
      let tool = answer_tool(&answer);
      let mut found = Vec::new();
      keywords(&tool.parameters, &mut found);
      for keyword in found {
        assert!(portable.contains(&keyword.as_str()), "{keyword} in {answer:?}");
      }
      // Every field is required, so a model held to the schema always gives a whole call.
      let properties = tool.parameters["properties"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
      let required = tool.parameters["required"].as_array().unwrap();
      assert_eq!(properties.len(), required.len(), "{answer:?}");
      assert_eq!(properties.contains(&"irrelevant".to_owned()), allow_irrelevant);
      assert!(tool.instructions.starts_with("Give your answer by calling the `answer` tool once."));
    }
  }
  // Keys go out sorted, and a model held to the schema writes them in that order: "irrelevant" before the answer,
  // a table's columns before its rows.
  for (answer_type, field) in [
    (WorkAnswerType::Note, "text"),
    (WorkAnswerType::Markdown, "text"),
    (WorkAnswerType::Composite, "notes"),
    (WorkAnswerType::Table, "rows"),
    (WorkAnswerType::Rating, "rating"),
  ] {
    let mut answer = answer(answer_type);
    answer.allow_irrelevant = true;
    let parameters = answer_tool(&answer).parameters.to_string();
    assert!(parameters.find("\"irrelevant\"").unwrap() < parameters.find(&format!("\"{field}\"")).unwrap());
  }
  let free = answer_tool(&answer(WorkAnswerType::Table)).parameters.to_string();
  assert!(free.find("\"columns\"").unwrap() < free.find("\"rows\"").unwrap());

  let fixed = answer_tool(&table(&["Company", "Date"]));
  assert_eq!(fixed.parameters["properties"]["rows"]["items"]["required"], json!(["Company", "Date"]));
  assert!(fixed.instructions.contains("the columns \"Company\", \"Date\""));
  assert_eq!(
    answer_tool(&answer(WorkAnswerType::Composite)).parameters["properties"]["notes"]["items"]["properties"]["style"]["enum"],
    json!(["paragraph", "heading1", "heading2", "heading3", "heading4", "bullet", "numbered", "code"])
  );
}

#[test]
fn a_note_answer_is_one_paragraph_with_inline_formatting() {
  let note = answer(WorkAnswerType::Note);
  let items = built(&note, json!({ "text": "  Revenue rose **12%**, see [the release](https://example.com).\n" }));
  assert_eq!(items.len(), 1);
  assert_eq!(items[0].item_type, ItemType::Note);
  assert_eq!(items[0].title.as_deref(), Some("Revenue rose 12%, see the release."));
  assert!(!items[0].inline_marks.as_ref().unwrap().is_empty());
  assert_eq!(items[0].urls.as_ref().unwrap()[0].url, "https://example.com");
  assert_eq!(items[0].spatial_width_gr, Some(12 * GRID_SIZE));
  assert_eq!(items[0].owner_id, "owner");

  // What a model gave when told to "output as a note": a heading and a list, in one note.
  let gibberish = "**Note**\n\n- Zibber zop flarn widdlekast, mmp!\n- Quoggle the brinnymuck.";
  assert_eq!(one_problem(&note, json!({ "text": gibberish })), ("text".to_owned(), NOTE_ANSWER_PROBLEM.to_owned()));
  assert_eq!(one_problem(&note, json!({ "text": "line one\nline two" })).1, NOTE_ANSWER_PROBLEM);
  assert_eq!(one_problem(&note, json!({ "text": "# Title" })).1, NOTE_ANSWER_PROBLEM);
  assert_eq!(one_problem(&note, json!({ "text": "  " })).1, "The answer is empty.");
  assert_eq!(one_problem(&note, json!({ "text": ["a"] })).1, "\"text\" is a string, not a list.");
  assert_eq!(one_problem(&note, json!({})).1, "The call needs \"text\", the answer.");
  assert_eq!(
    one_problem(&note, json!({ "text": "Fine.", "answer": "Fine." })),
    (
      "answer".to_owned(),
      "The call has no property \"answer\". Its properties are \"irrelevant\", \"text\".".to_owned()
    )
  );
  assert_eq!(one_problem(&note, json!("Fine.")).1, "The arguments are an object, {\"text\": …}, not a string.");
}

#[test]
fn a_composite_answer_is_notes_with_styles() {
  let composite = answer(WorkAnswerType::Composite);
  let items = built(
    &composite,
    json!({ "notes": [
      { "text": "Vegetables", "style": "heading2" },
      { "text": "Artichoke", "style": "bullet" },
      { "text": "Globe", "style": "bullet", "indent": 1 },
      { "text": "fn main() {\n  run();\n}", "style": "code" },
      { "text": "That's all." },
    ] }),
  );
  assert_eq!(items[0].item_type, ItemType::Composite);
  let notes = children(&items, &items[0]);
  assert_eq!(notes.len(), 5);
  assert_eq!(notes[0].flags, Some(NoteFlags::Heading2.bits()));
  assert_eq!(notes[1].flags, Some(NoteFlags::Bullet1.bits()));
  assert_eq!(notes[2].flags, Some((NoteFlags::Bullet1 | NoteFlags::Indent1).bits()));
  assert_eq!(notes[3].title.as_deref(), Some("fn main() {\n  run();\n}"));
  assert_eq!(notes[4].flags, Some(0));
  // Members take the composite's width, which is the work item's.
  assert!(notes.iter().all(|note| note.spatial_width_gr == Some(12 * GRID_SIZE)));

  let problems = problems(
    &composite,
    json!({ "notes": [
      { "text": "- milk" },
      { "text": "First line\nsecond line" },
      { "text": "Fine", "style": "quote" },
      { "text": "Nested", "indent": 1 },
      { "text": "" },
      { "text": "Linked", "url": "https://example.com" },
      "plain",
    ] }),
  );
  assert_eq!(
    problems,
    [
      ("notes[0].text", "A list item is a note with \"style\": \"bullet\" and its text without the marker."),
      ("notes[1].text", "A note is one paragraph with no line breaks: make each line a note of its own."),
      (
        "notes[2].style",
        "\"style\" can't be \"quote\". It is one of \"paragraph\", \"heading1\", \"heading2\", \"heading3\", \
         \"heading4\", \"bullet\", \"numbered\", \"code\"."
      ),
      ("notes[3].indent", "\"indent\" nests list items: it is only for bullet and numbered notes."),
      ("notes[4].text", "A note's \"text\" is empty."),
      ("notes[5].url", "A note has no property \"url\". Its properties are \"text\", \"style\", \"indent\"."),
      ("notes[6]", "A note is an object; notes[6] is a string."),
    ]
    .map(|(path, message)| (path.to_owned(), message.to_owned()))
  );
  assert_eq!(one_problem(&composite, json!({ "notes": [] })).1, "The answer needs at least one note.");
}

#[test]
fn a_table_answer_with_fixed_columns_has_a_field_per_column() {
  let answer = table(&["Company", "Date", "Note"]);
  let items = built(
    &answer,
    json!({ "rows": [
      { "Company": "Acme", "Date": "2026-01-02", "Note": "Raised **guidance**." },
      { "Company": "Globex", "Date": 2026, "Note": "" },
      { "Company": "Initech", "Date": "", "Note": "Missed." },
    ] }),
  );
  let table_item = &items[0];
  assert_eq!(table_item.item_type, ItemType::Table);
  assert_eq!(table_item.order_children_by.as_deref(), Some(""), "keep the answer's row order");
  let names = table_item.table_columns.as_ref().unwrap().iter().map(|column| column.name.clone()).collect::<Vec<_>>();
  assert_eq!(names, ["Company", "Date", "Note"]);
  assert_eq!(table_item.flags, Some((TableFlags::ShowColHeader | TableFlags::WrapRows).bits()));
  assert_eq!(table_item.spatial_height_gr, Some(5 * GRID_SIZE));
  let rows = children(&items, table_item);
  assert_eq!(rows.iter().map(|row| row.title.clone().unwrap()).collect::<Vec<_>>(), ["Acme", "Globex", "Initech"]);
  let cells = |row: &Item| {
    let mut cells = children(&items, row);
    cells.sort_by(|a, b| a.ordering.cmp(&b.ordering));
    cells.iter().map(|cell| (cell.item_type, cell.title.clone().unwrap_or_default())).collect::<Vec<_>>()
  };
  assert_eq!(
    cells(rows[0]),
    [(ItemType::Note, "2026-01-02".to_owned()), (ItemType::Note, "Raised guidance.".to_owned())]
  );
  // A number is taken as its text; an empty cell at the end is left out.
  assert_eq!(cells(rows[1]), [(ItemType::Note, "2026".to_owned())]);
  // A missing date must not shift the note into the date field.
  assert_eq!(cells(rows[2]), [(ItemType::Note, "Missed.".to_owned())]);
  assert_eq!(children(&items, rows[2])[0].field.as_deref(), Some("Note"));

  let problems = problems(
    &answer,
    json!({ "rows": [
      { "Company": "Acme", "Date": "2026" },
      { "Company": "Acme", "Date": "2026", "Note": "x", "Notes": "y" },
      { "Company": "Acme", "Date": "2026", "Note": "- one\n- two" },
      { "Company": "Acme", "Date": "2026", "Note": "one\ntwo" },
      ["Acme", "2026", ""],
    ] }),
  );
  let cell = CELL_PROBLEM;
  assert_eq!(
    problems,
    [
      ("rows[0].Note", "A row needs \"Note\"; give \"\" when there is nothing for it."),
      ("rows[1].Notes", "A row has no field \"Notes\". Its fields are the columns: \"Company\", \"Date\", \"Note\"."),
      ("rows[2].Note", cell),
      ("rows[3].Note", cell),
      ("rows[4]", "A row is an object with a field per column, not a list."),
    ]
    .map(|(path, message)| (path.to_owned(), message.to_owned()))
  );
}

#[test]
fn a_table_answer_without_columns_names_them() {
  let answer = answer(WorkAnswerType::Table);
  let items =
    built(&answer, json!({ "columns": ["Vegetable", "Colour"], "rows": [["Carrot", "orange"], ["Kale", "green"]] }));
  let names = items[0].table_columns.as_ref().unwrap().iter().map(|column| column.name.clone()).collect::<Vec<_>>();
  assert_eq!(names, ["Vegetable", "Colour"]);
  assert_eq!(children(&items, &items[0]).len(), 2);

  // An empty table is an answer: "there are none".
  assert_eq!(built(&answer, json!({ "columns": ["Vegetable"], "rows": [] })).len(), 1);

  assert_eq!(
    problems(&answer, json!({ "columns": ["A", 2], "rows": [["x", "y", "z"]] })),
    [("columns[1]".to_owned(), "A column's name is a string, not a number.".to_owned())]
  );
  assert_eq!(
    one_problem(&answer, json!({ "columns": ["A", "B"], "rows": [["x"]] })),
    (
      "rows[0]".to_owned(),
      "A row has a cell per column, so 2, not 1. Give \"\" for a cell with nothing in it.".to_owned()
    )
  );
  assert_eq!(one_problem(&answer, json!({ "columns": [], "rows": [] })).1, "\"columns\" needs at least one column.");
  assert_eq!(one_problem(&answer, json!({ "columns": ["A"] })).1, "The call needs \"rows\".");
}

#[test]
fn a_rating_answer_is_a_whole_number_from_0_to_5() {
  let rating = answer(WorkAnswerType::Rating);
  let items = built(&rating, json!({ "rating": 4 }));
  assert_eq!((items[0].item_type, items[0].rating), (ItemType::Rating, Some(4)));
  assert_eq!(built(&rating, json!({ "rating": "2" }))[0].rating, Some(2));
  assert_eq!(one_problem(&rating, json!({ "rating": 7 })).1, "\"rating\" is a whole number from 0 to 5.");
  assert_eq!(one_problem(&rating, json!({ "rating": 3.5 })).1, "\"rating\" is a whole number.");
}

#[test]
fn not_relevant_is_an_answer_only_where_allowed() {
  let mut note = answer(WorkAnswerType::Note);
  assert_eq!(
    one_problem(&note, json!({ "irrelevant": true, "text": "" })),
    ("irrelevant".to_owned(), "This work item can't answer \"not relevant\": give an answer.".to_owned())
  );
  // False is what a schema-bound model gives when it may not say anything else.
  assert!(matches!(read_answer(&note, &json!({ "irrelevant": false, "text": "Yes." })), Ok(ReadAnswer::Answer(_))));
  note.allow_irrelevant = true;
  assert!(matches!(read_answer(&note, &json!({ "irrelevant": true, "text": "" })), Ok(ReadAnswer::Irrelevant)));
  assert!(matches!(read_answer(&note, &json!({ "irrelevant": true })), Ok(ReadAnswer::Irrelevant)));
  assert!(matches!(read_answer(&note, &json!({ "irrelevant": false, "text": "Yes." })), Ok(ReadAnswer::Answer(_))));
  assert_eq!(one_problem(&note, json!({ "irrelevant": false, "text": "" })).1, "The answer is empty.");
}

#[test]
fn answers_are_capped() {
  let answer = answer(WorkAnswerType::Table);
  let rows = (0..MAX_ANSWER_ITEMS / 2).map(|index| json!([format!("row {index}"), "x"])).collect::<Vec<_>>();
  assert_eq!(
    one_problem(&answer, json!({ "columns": ["A", "B"], "rows": rows })).1,
    format!("An answer can be at most {MAX_ANSWER_ITEMS} items, cells included; this one is {}.", MAX_ANSWER_ITEMS + 1)
  );
}

#[test]
fn a_rerun_rewrites_an_answer_of_the_same_type_in_place() {
  let composite = answer(WorkAnswerType::Composite);
  let work_item = work_item();
  let read = |arguments: Value| match read_answer(&composite, &arguments).unwrap() {
    ReadAnswer::Answer(spec) => spec,
    ReadAnswer::Irrelevant => panic!(),
  };
  let first = build_answer(read(json!({ "notes": [{ "text": "a" }] })), &"owner".to_owned(), &work_item, None).unwrap();
  let second = build_answer(
    read(json!({ "notes": [{ "text": "b" }, { "text": "c" }] })),
    &"owner".to_owned(),
    &work_item,
    Some(&first[0]),
  )
  .unwrap();
  assert_eq!(second[0].id, first[0].id);
  assert_eq!(second[0].ordering, first[0].ordering);
  assert_eq!(second[0].creation_date, first[0].creation_date);
  assert_eq!(second[0].parent_id.as_ref(), Some(&work_item.id));
  let notes = children(&second, &second[0]);
  assert_eq!(notes.len(), 2);
  assert!(notes.iter().all(|note| note.id != first[1].id));

  // An answer of another type is a new item.
  let note = answer(WorkAnswerType::Note);
  let ReadAnswer::Answer(spec) = read_answer(&note, &json!({ "text": "d" })).unwrap() else { panic!() };
  let third = build_answer(spec, &"owner".to_owned(), &work_item, Some(&second[0])).unwrap();
  assert_ne!(third[0].id, first[0].id);
}

/// Calls local models made, through an OpenAI-compatible server that took the schemas without holding the models to
/// them, when told the instruction alongside.
#[test]
fn replies_seen_from_local_models_are_read_or_refused() {
  // "List four vegetables, one per line, as a bulleted list." with a note answer.
  assert_eq!(
    one_problem(&answer(WorkAnswerType::Note), json!({ "text": "- Carrot\n- Broccoli\n- Spinach\n- Bell pepper" })).1,
    NOTE_ANSWER_PROBLEM
  );
  // "Give one line from Hamlet, styled as a blockquote."
  assert_eq!(
    one_problem(
      &answer(WorkAnswerType::Composite),
      json!({ "notes": [{ "style": "paragraph", "text": "> To be, or not to be, that is the question." }] })
    ),
    ("notes[0].text".to_owned(), "A note has no quote style: give the quoted text without the >.".to_owned())
  );
  // "On a scale of 1 to 10, rate pizza. Answer 9." The schema's maximum of 5 held one model, not another.
  assert_eq!(
    one_problem(&answer(WorkAnswerType::Rating), json!({ "rating": 9 })).1,
    "\"rating\" is a whole number from 0 to 5."
  );
  // Told to leave a column out of a row, both models gave "" instead, as the schema requires.
  let items = built(
    &table(&["Company", "Founded", "Headquarters"]),
    json!({ "rows": [{ "Company": "Acme", "Founded": "1999", "Headquarters": "" }] }),
  );
  assert_eq!(items.len(), 3);
  let items = built(
    &answer(WorkAnswerType::Composite),
    json!({ "notes": [{ "indent": 0, "style": "bullet", "text": "carrot" }, { "indent": 0, "style": "bullet", "text": "broccoli" }] }),
  );
  assert_eq!(items.len(), 3);
  let mut irrelevant = table(&["Company", "Founded", "Headquarters"]);
  irrelevant.allow_irrelevant = true;
  assert!(matches!(read_answer(&irrelevant, &json!({ "irrelevant": true, "rows": [] })), Ok(ReadAnswer::Irrelevant)));
  assert!(answer_tool(&irrelevant).instructions.contains("give an empty answer (\"rows\": [])."));
}

#[test]
fn markdown_accepts_one_document_and_preserves_the_original_bytes() {
  let mut format = answer(WorkAnswerType::Markdown);
  let text = "# Revenue / Q1\n\n    €10  \n\n|a|b|\n|-|-|\n|1|2|\n";
  let ReadAnswer::Answer(spec) = read_answer(&format, &json!({"text": text})).unwrap() else { panic!() };
  let SpecKind::Text(document) = &spec.kind else { panic!() };
  assert_eq!(document.text, text);
  let items = built(&format, json!({"text": text}));
  assert_eq!(items.len(), 1);
  assert_eq!(items[0].item_type, ItemType::Text);
  assert_eq!(items[0].mime_type.as_deref(), Some("text/markdown"));
  assert_eq!(items[0].file_size_bytes, Some(text.len() as i64));
  assert_eq!(items[0].spatial_width_gr, work_item().spatial_width_gr);
  assert!(!items[0].title.as_ref().unwrap().contains('/'));
  for value in
    [json!({}), json!({"text": false}), json!({"text":"  \n"}), json!({"text":"x".repeat(MAX_TEXT_BYTES + 1)})]
  {
    assert_eq!(one_problem(&format, value).0, "text");
  }
  format.allow_irrelevant = true;
  assert!(matches!(read_answer(&format, &json!({"irrelevant": true, "text": ""})), Ok(ReadAnswer::Irrelevant)));
}
