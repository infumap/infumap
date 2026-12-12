### Changing items

infumap_update changes existing items: their fields, where they are, and whether they are in the trash. A call is a list of changes, one per item:

{"changes": [{"item": "infumap://<item>", "set": {"title": "New title"}}]}

- "set" takes the fields Item fields lists for the item's type, with the same values: "title", "text", "style", "x", "y", "align", "color" and so on. Give only what changes: fields left out stay as they are, and so does a field given as null.
- "clear" lists optional values to remove: a note's "url", or its fixed "h" so its height follows its text again; a composite's "title"; an "endDate" on a calendar page.
- To see an item's fields as a change, read it with infumap_get_fragment and "fields": true: you get {"item": …, "set": {…}} with every field it has and its value. Change the values you mean to change, drop the rest, and send it.
- A note's "text" replaces all of its text, with the same Markdown as a new note. A file's, image's or text item's "title" is its file name; their contents can't change.
- "x", "y", "w" and "h" are for items on spatial pages, "date" and "endDate" for items on calendar pages, and "pinned" for items in list pages.
- An item a page shows through a link item has the link item's place and size: to move or resize it there, change the link item, by the link after [↗ link]. A change to the item itself shows everywhere it appears.
- "convertTo" changes an item's type, as the UI's conversions do: a page with the table layout to "table" and a table to "page"; a document page to "composite" and a composite to "page". Its items stay in it. Only an item directly on a page converts, and a page needs the layout first, set in an earlier call. "set" in the same change takes the fields of the new type. No other type changes: for those, add an item of the new type and trash the old one.

Table columns:

- "columns" replaces all visible columns. Hidden columns stay. Start with {"from": 0} for the row itself. Give each retained column by its current number in "from". A read with "fields": true gives these numbers. Give a new column a "name".
- "name" edits the caption. "field" selects an attachment by name. For example, {"from": 2, "name": "When", "field": "Published"} shows Published under When. Omit "field" to keep the current binding or use "" for positional values. Column 0 takes no field. Each field can appear only once, including hidden columns.
- Binding a positional column or clearing its binding can shift unnamed values. Do this separately from inserting, moving or removing columns. It never renames attachments.
- Reordering or removing bound columns leaves all values on their holders. Open ▸N to see unmatched attachments. Omitting a positional column moves its values to the trash with individual undo actions. Bulk edits cannot move values through linked rows.
- Sorts and whole-column work inputs follow moved columns. Removing a column resets its sort to column 0 and marks its inputs deleted. Undo restores the column. Deleted inputs still need a new selection.
- Use "headersOnly": true beside "columns" to change headings without moving or trashing positional attachments. Bound columns still select their fields.


{"item": "infumap://<table>", "set": {"columns": [{"from": 0}, {"from": 2, "name": "Website"}, {"name": "Notes"}, {"from": 1}]}}

makes column 2 the second column, renamed, adds an empty "Notes" column, and moves column 1 to the end, with every row's cells.

Moving and trashing:

- "moveTo" moves an item, with what is in it, to a destination given as infumap_add's "at" is: {"into": container} with "position", "after" or "before" where the container is in manual order; {"attachTo": row, "column": "Rating"} for an empty table cell, or {"attachTo": item} with optional "index" elsewhere; or {"below": item}. The same rules apply: moving onto a spatial page needs "x" and "y" in "set", onto a calendar page "date". The item keeps its width, and leaving its container unpins it.
- Moving a holder keeps its named values. Moving one value to a child position clears its field. Moving to another attachment strip keeps its field. A specific "column" uses that column’s binding. Use {"attachTo": item, "field": "Summary"} to move into an empty named field directly. A vacated unnamed slot stays empty if later unnamed values need it. A composite left with one item is replaced by it, and one left empty is deleted. Items in a group stay grouped only if the whole group moves to the same page in one call.
- "trash": true moves an item, with what is in it, to the trash, and a change with it has nothing else. The home, trash and dock pages, and the Queries page and everything in it, can't be moved or trashed.
- An item in the trash can't be changed, but a change with only "moveTo" restores it to where that says: that is what a trash's undo does.
- A work item can't be changed, moved or trashed here: see Work items for what infumap_work does with one. Moving or trashing an item a work item is attached to, or a table row, takes the work item with it.

Changes apply in order, each to the state the ones before it leave. A call is checked whole: with any problem, nothing changes, and every problem is listed with its path, such as changes[2].set.title. At most 500 changes go in one call.

The result lists each change with its "undo": a change that puts back what this one replaced. A moved item comes back with "in", where it is now, and a trashed one with "trashed": true. To undo a call, send its undo changes, in reverse order, in one call. A warning says what an undo can't restore exactly.

#### Example

Rename a file, make a note a heading, move a page onto a spatial page and trash an old note:

{"changes": [
  {"item": "infumap://<file>", "set": {"title": "20240312_Acme expands into Europe.pdf"}},
  {"item": "infumap://<note>", "set": {"text": "Kyoto options", "style": "heading2"}},
  {"item": "infumap://<page>", "moveTo": {"into": "infumap://<spatial page>"}, "set": {"x": 2, "y": 14}},
  {"item": "infumap://<old note>", "trash": true}]}
