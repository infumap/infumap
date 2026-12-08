# AI writes to Infumap: changing existing items

Proposed, not implemented. Written 2026-12-07. Builds on [TODO_AI_WRITE.md](TODO_AI_WRITE.md) (the add tool), and
reuses its destinations, item specs, problems and results.

The aim is the general tool we will want in the end, not a first slice: **every change a user can make to an
existing item in the UI, in the add tool's terms.** That means field changes, sizes and positions, moves (into
another container, reordering, attaching and detaching), deleting (to the trash), the type conversions the UI
offers, and table column changes that move cells.

A sub-agent fan-out (one sub-agent per item, for tasks like renaming 200 press releases) is a separate later piece.
It uses this tool; nothing here depends on it.

## The tool: `infumap_update`

```text
infumap_update({ changes: [ Change ] })

Change = { item: <link>, set?: {fields}, clear?: [field], moveTo?: Destination, convertTo?: type, trash?: true }
```

- **`set` is a partial spec.** It takes the same field names and values as an `infumap_add` spec for the item's
  type, plus the fields in Fields below. Fields left out stay as they are. A `null` field counts as left out, as in
  add, because models send nulls for fields they mean to leave alone (strict schemas make them fill every
  property). So `set` is not a JSON merge patch, where `null` would clear: to remove an optional value (a note's
  `url`, an `endDate`, an emoji) the change names it in `clear`.
- **`moveTo` moves the item,** using add's destinations unchanged: `into` with `position`/`after`/`before`, or
  `attachTo` with `index`. Moving to another place in the same container is reordering. Not `at`, as add calls its
  destination: next to `item`, `at` reads as where the item is now, as if it helped to pick the item out, and
  getting that wrong would move it without anyone noticing. Add keeps `at`: a new item has no current place to
  confuse it with.
- **Field values go in `set`; everything else in a change is an action** (`clear`, `moveTo`, `convertTo`, `trash`).
  The split is in the structure rather than a rule the model has to learn, and a field name can never collide with
  an action. The cost is that an add spec can't be pasted in as a change without wrapping it; read change 3 hands
  the model a change in this shape instead. A field given beside `set` rather than in it is a problem that says so
  (`"title" goes inside "set"`).
- **`convertTo` changes the item's type** (Type conversions). Not `"type"` in `set`: a conversion rewrites the item
  and its children, which is an action, and a model copying a spec that holds `type` shouldn't convert anything by
  accident. A `type` in `set` that matches the item is ignored; one that differs is a problem pointing to
  `convertTo`.
- **`trash: true` moves the item to the trash,** which is what deleting is in the UI. It can be restored from
  there. Nothing is ever deleted for good: emptying the trash stays with the user.
- **One change per item per call,** so there is no question of which comes first for one item.
- **Changes apply in order,** each checked against the state the earlier ones leave. "Move A after B, then move B
  to the start" means what it says. If any change has a problem, nothing is written, and every problem is reported
  with its path, as in add.
- **The normal API's update-item takes the whole item.** That is right for the client, which holds the item, and
  wrong for a model, which would have to repeat every field correctly. Field names and values follow the add tool,
  which follows the UI, not the stored JSON.

```json
{"changes": [
  {"item": "infumap://…", "set": {"title": "20240312_Acme expands into Europe.pdf"}},
  {"item": "infumap://…", "set": {"text": "Kyoto options", "style": "heading2"}},
  {"item": "infumap://…", "set": {"x": 24, "y": 10, "w": 14}},
  {"item": "infumap://…", "moveTo": {"into": "infumap://<page>", "after": "infumap://…"}},
  {"item": "infumap://…", "moveTo": {"attachTo": "infumap://<row>", "index": 1}},
  {"item": "infumap://…", "clear": ["url"]},
  {"item": "infumap://…", "trash": true},
  {"item": "infumap://<table page>", "convertTo": "table"}
]}
```

### Which item a link means

Reads give a link's target rather than the link item, so a page showing page B through a link lists
`[B](infumap://<b>)`. For this tool that is dangerous: `trash: true` on `<b>` would trash B itself, not the link on
this page, and `x`/`y` would move B on its own page.

- **Reads give link items their own link** beside the target: `[B](infumap://<b>) (page, 2 items) [↗ link](infumap://<link>)`
  (read change 1).
- **`item` is always the item with that id.** Changing what an item says (title, text, value) uses the item's own
  link. Moving, resizing or trashing what a page shows uses the link item when the page shows it through a link.
  The explanation says this plainly.
- An `after`/`before` anchor keeps add's rule: it matches a child by its own id or its target's, and fails if that
  is ambiguous.

## Fields

### From the add specs

Everything an add spec takes can be changed, with the same values and checks:

| Type | Fields |
| --- | --- |
| `note` | `text`, `style`, `indent`, `url` |
| `page` | `title`, `layout`, `sort`, `columns` (table layout) |
| `table` | `title`, `columns`, `sort` |
| `rating` | `value`, `display` |
| `link` | `target` |
| file, image, text item | `title` (a file's title is its file name) |

Plus `x`, `y`, `w`, `h` where the item is on a spatial page, and `date`, `endDate` where it is on a calendar page,
with the same placement rules as add (a position only where the UI lets the user choose one).

- **`text`** replaces the note's whole text, with the inline Markdown and block-Markdown rules of add. Inline
  marks are rebuilt from it; reads already give a note's text with its marks as Markdown, so a read and a change
  round-trip.
- **`layout`** changes the arrangement as the UI's layout control does. Children keep their stored positions, so
  switching a page to spatial and back loses nothing.
- **Sizes** are the ones the UI's resize handles change (checked in step 0):
  - `w` on pages, notes, tables, images, files, text items, composites and dividers, and on link items (a link has
    its own size). Notes, tables, images, files, text items and composites take half blocks; the rest whole blocks.
  - `h` on tables and dividers, and on notes, where setting it turns on the toolbar's "Fixed height" and
    `clear: ["h"]` turns it off. Everything else takes its height from its content or shape: a page from `aspect`,
    an image from the image.
  - A divider's `w` is its length when horizontal and `h` when vertical, as its toolbar sets them.
- **Only the item database changes, never the object store.** A file's, image's or text item's content is an
  object and objects are immutable, so the tool changes their item fields (title, size, place) and nothing else.
  Decided 2026-12-08. A cleaned-up version of a document is a new text item, made with add (Add: text items).
  `text` in `set` on a text item is a problem that says so: "A text item's content can't be changed. Add a new
  text item with the new content, and trash this one if it is no longer wanted."
- **A file's title is its file name.** Changing it is allowed, as in the UI, but a change that drops or changes the
  extension gets a warning, since the stored type was set from it and doesn't follow.

### Fields add doesn't take yet

The UI edits more than add can set: these come from the item toolbars and their popups, checked in step 0. Add's
specs gain them too, so anything a change can set, a new item can be created with.

| Type | Fields | In the UI |
| --- | --- | --- |
| `note` | `align` (`left`, `center`, `right`, `justify`), `border`, `copyButton`, `icon` | alignment buttons, Show border, Show copy button, Item icon |
| `note` | `h` (Sizes) | Fixed height |
| file, text item | `icon` | Item icon |
| `image` | `border`, `crop` (crop to fit the frame) | Show border, Crop to fit |
| `page` | `color` (0–7, the page colour) | Page color |
| `page` | `aspect` (width ÷ height in popups and where embedded) | Page shape |
| `page` | `canvasWidth` (the spatial canvas width, blocks) | Page size |
| `page` | `embedded` (interactive where embedded), `showEmbeddedTitle` | Interactive when embedded, Show embedded title |
| `page` | `showTitle` (the document title) | Show document title |
| `page` | `docWidth` (blocks) | Document layout |
| `page` | `gridColumns`, `cellAspect` | Grid layout; Catalog layout (`cellAspect` only) |
| `page` | `rowAspect` | Justified layout |
| `page` | `showHeader`, `wrapRows` (table layout) | Table layout, Show column headers, Wrap row text |
| `page` | `listWidth` (the list column of a list page, blocks) | dragging the list's edge |
| `table` | `showHeader`, `showTitle`, `wrapRows` | Show column headers, Show table title, Wrap row text |
| `composite` | `border`, `showTitle`, and `title`, which shows only with `showTitle` | Show border, Show composite title |
| `divider` | `direction` (`horizontal`, `vertical`) | Horizontal / Vertical divider |
| any child of a list page | `pinned` (`top`, `bottom`, `none`) | dragging into a pinned band |

- **`icon`** is `"auto"`, `"none"` or one emoji, as the Item icon popup offers. The stored favicon mode isn't
  offered: the popup doesn't set it.
- **No `visibleColumns`** (changed in step 3). The "Visible columns" stepper of tables and table pages is how the
  user adds columns as well as hides them, which `columns` does; a column it hides is one the model can't see.
  `columns` sets the visible count to the number of columns given.

Not changeable:

- **Public** (the page toolbar's sharing switch): what others can see is the user's decision, never a model's.
- View state the client keeps on the item: popup positions and widths, saved page and table settings.
- The calendar's day row height: stored, but fixed, with no control in the UI.
- Ids, owner and dates, and password items, which the tools can't read.
- Item groups for now (Moves).

### Type conversions

Only the conversions the UI offers, through the server's existing convert commands:

- a table-layout page ↔ a table: `"convertTo": "table"` on the page, `"convertTo": "page"` on the table;
- a document page ↔ a composite: `"convertTo": "composite"` on the page, `"convertTo": "page"` on the composite.

A change can convert and set fields together; `set` is checked against the new type, after the conversion.

The same restrictions apply as in the UI: not the home, trash, dock or Queries pages, only an ordinary child of an
owned page. Anything else (a note into a page, say) is an add and a trash, which the explanation says.

### Table columns

`columns` replaces the column list, as in add, with one addition: an existing column is named by `from`, its
current number (from 0, the row item's column).

```json
{"item": "infumap://<table>", "set": {"columns": [
  {"from": 0}, {"from": 2, "name": "Website"}, {"name": "Notes"}, {"from": 1}]}}
```

- **Cells move with their column.** Here column 2 becomes column 1, a new empty column 2 is inserted, and
  column 1 becomes column 3. Every row's attachments are moved to match, with placeholders for the new column.
- **A column left out has its cells trashed**, and the later cells close up. The UI's Delete column deletes the cells
  for good; the tool trashes them instead, so they can be restored.
- **Column 0 is the row item itself:** `{"from": 0}` must come first, and can be renamed but not moved or removed.
- **`"headersOnly": true`** beside `columns` in `set` changes the headings without moving any cells: the UI's "Insert heading"
  and "Delete heading only", which line headings up with cells that are already off by one.
- A column sort is renumbered with its column, or turned off when its column goes, as the UI does
  (`remapSortColumn`).
- The same on a table-layout page.

## Moves

`moveTo` uses add's destinations and their rules: positions only in manual order, `x`/`y` required on a spatial page,
`date` on a calendar page, an empty cell for `attachTo` a table row with `index`, no composites in composites.

- **Into another container**, with the fields the new place needs (`x`/`y` on a spatial page, `date` on a calendar
  page) given in the same change's `set`. As a drop in the UI does (checked in step 0): the width is kept whatever
  the layout; the position is the given `x`/`y` on a spatial page, reset to 0,0 in a composite, and kept, unused,
  on ordered pages and in tables, so moving back to a spatial page needs `x`/`y` again. Leaving its parent clears
  an item's `pinned`, as in the UI.
- **Attaching and detaching:** `attachTo` makes an item an attachment, and `into` takes an attachment out into a
  container. As in the UI, for every attachment parent and not only table rows: an attachment taken out leaves a
  placeholder in its slot unless it was the last, and afterwards any placeholders left at the end of the parent's
  attachments are deleted, so attachments never end in empty slots.
- **Not into itself:** a container can't move into itself or anything inside it.
- **Composites dissolve as in the UI.** When moves leave a composite empty, it is deleted. When they leave it with
  one member and its title isn't shown, the member takes the composite's place (its position, order and pin) and
  the composite is deleted. These deletions are for good, as in the UI: an empty composite holds nothing. Two
  choices where the UI's own two paths differ: the member also takes the composite's width (the UI's text-edit path
  does; its drag path doesn't), so it stays the width it was shown at; and a composite in a group isn't dissolved
  (the text-edit path's rule), so the group isn't broken.
- **`{"below": <item>}`, a new destination: composing.** The UI makes a composite by dropping an item onto another
  item's lower edge, and add's destinations can't express that. `below` puts the item directly below the other in
  one composite: into the other's composite after it if it is in one, or else in a new composite that takes the
  other's place (position, order, width and pin), with the two inside. A composite moved `below` an item merges its
  members in after it, as the UI does. This is also what makes the `undo` of a dissolve possible: `moveTo` below
  the remaining member rebuilds the composite.
- **Groups.** In the UI, two or more children of a page (not a list, table or calendar page) can be selected and
  grouped; a group is drawn as one box and moves together. A group of one is no group. A move keeps an item's group
  only if its whole group moves with it to the same page, in this tool within one call; otherwise it leaves the
  group. Grouping and ungrouping themselves aren't offered for now: reads don't show groups, and a group spans items,
  which a change to one item doesn't fit. To decide later if wanted.

## Trash

`trash: true` moves the item into the trash, as dropping it on the trash does. Everything in or attached to it goes
with it, as in the UI. Search indexing follows the update command's trash path: the item and everything below it
leave the search index, and their background pipelines are dequeued.

- In the UI, deleting is a drag onto the trash, so trashing follows the move rules above: a trashed attachment
  leaves a placeholder in its slot unless it was the last, so a row's later cells stay in their columns, and a
  composite left empty or with one member dissolves.
- Not the home, trash, dock or Queries pages or anything in Queries, as in the UI.
- Items in the trash can't be changed, with one exception: a change with only `moveTo` restores an item that sits
  directly in the trash, so the `undo` of a trash works (Results). The model can only know such an item's link from
  an earlier result, since the tools can't read the trash. The destination must qualify as for any move; a cell's
  old slot holds the placeholder left behind, which counts as empty.

## Authorization

Changing what is there carries more risk than adding, so the rule is narrower than add's current one, and add moves
to it as well.

- **An item may be changed if it is in the chat's scope, or on a page the user attached in this chat.** "On a page"
  means its nearest page is that page: the page's own items, tables, rows, cells, composites and attachments, but not
  the contents of pages inside it. Today add allows anything at any depth under an attached item, which from Home is
  almost the whole workspace.
- A move needs both the item and the destination to qualify.
- **The scope decides most of it (found in step 2).** A chat whose scope is Everything has the whole workspace in
  scope, so the attached rule alone would let add and update write anywhere the user owns outside the Queries page
  and the trash. **Decided 2026-12-08: a chat that reads everything writes only to attached pages.** Everything, and
  everything except a collection, read the whole workspace but write only by the attached rule; a collection or
  items chosen in the chat are written in scope as well. One instruction planted in a document the model reads
  can't reach the rest of the workspace.
- Owned and readable only, as for reads. Never the trash, the Queries page or anything in it, or the virtual search
  status pages. The home, trash, dock and Queries pages themselves can't be moved, trashed or converted.

## Results

```json
{
  "summary": "Changed 198 items in [Press releases](infumap://…); moved 1; trashed 1.",
  "changed": [
    {"path": "changes[0]", "undo": {"item": "infumap://…", "set": {"title": "Acme expands into Europe.pdf"}}},
    {"path": "changes[2]", "undo": {"item": "infumap://…", "set": {"x": 10, "y": 4, "w": 12}}, "geometry": "@24,10 14×~3"},
    {"path": "changes[3]", "undo": {"item": "infumap://…", "moveTo": {"into": "infumap://…", "after": "infumap://…"}}, "in": "infumap://…"},
    {"path": "changes[5]", "undo": {"item": "infumap://…", "set": {"url": "https://…"}}},
    {"path": "changes[6]", "trashed": true, "undo": {"item": "infumap://…", "moveTo": {"into": "infumap://…", "position": 3}}},
    {"path": "changes[7]", "undo": {"item": "infumap://…", "convertTo": "page"}}
  ],
  "warnings": ["changes[2]: may overlap [Budget](infumap://…) (note heights are estimates)."]
}
```

- **`undo` is a complete change that reverses this one,** ready to send back: the old value of every field the
  change set or cleared, and for a moved or trashed item its old place as `moveTo`. "Undo that" is a call whose
  changes are the `undo` values, in reverse order, with nothing to rebuild and no new machinery. This is also why
  `undo` is given even for 200 renames. A conversion's `undo` is the reverse conversion, with `set` restoring any
  field the conversion couldn't carry over; a column rewrite's
  `undo` restores the old columns, with cells moved back by `from` (cells trashed with a column are restored by
  their own `moveTo`, listed after it).
- `geometry` for items on spatial pages, as add gives it.
- Warnings as in add: overlaps after a move or resize, cells hidden beyond the visible columns.

## Errors

As add: every problem with its path, nothing written. Further codes:

- `protected`: a special page, or an item the UI wouldn't let the user change in that way.
- `unchanged`: no `set` field, `clear`, `moveTo`, `convertTo` or `trash` in a change. A change that sets a field to its current value
  is fine, and listed with an `undo` that sets it again.

Limits: 500 changes per call.

## Read changes

1. **Link items get their own link** after what their target shows: ` [↗ link](infumap://<link>)`, in the style of
   block links. Always on in reads, off in Markdown and exports. In a document page it takes the place of the link
   block's block link, so a block has one link either way. Done 2026-12-08 (step 1).
2. **`blockLinks` also links table cells and attachments shown as text.** Today a note in a cell or a short
   attached note reads as plain text (`attached: urgent`), so the model can't name it to change it. Done 2026-12-08
   (step 1): notes, ratings and dividers shown as text in table cells and attachment lines, note cells in document
   tables, and the attachment line of an item read on its own.
3. **`"fields": true` on a single-item read** gives the item as a change, `{"item": <link>, "set": {…}}`, with
   every field this tool takes and its current value. What the model reads is what it writes: it edits the values
   it wants and drops the rest. This includes fields reads don't show today (alignment, colour, embedded, flags).

## The explanation for the model

The system prompt's write section splits into a shared part (how Infumap is organized, layouts, tables, links) and
one part per tool. Both tools come with the one capability, so the prompt grows; the update part should stay short by pointing at
add's sections for destinations and fields. Points it must make:

- Changes are partial: `set` only what changes.
- Moving, resizing or trashing what a page shows through a link uses the link item's own link.
- Trash, not delete; the user can restore.
- Columns: cells move with `from`; leaving a column out trashes its cells.
- Undo is a call with the `undo` changes, in reverse order.

## Chat wiring

- **The same capability as add,** `infumap_write`, offers both tools. Decided 2026-12-08. Its label and description
  change from adding to writing: "Write to Infumap", "Add, change, move and trash items in pages and tables in
  scope or on pages attached to this chat. Trashed items can be restored."
- `always_ask` stops for `infumap_update` as for `infumap_add`. The approval shows **what the call would do**, not
  the raw call: the server plans the call without writing it and sends a preview (old → new per item, moves,
  trashed items). This is the one way to review a 200-item change before it happens. It comes last (step 11);
  until then the approval shows the raw call.
- The client requests a container sync when a call finishes, as for add.
- **Known conflict, accepted (2026-12-08):** a note the user is editing in the UI while the model changes it. The
  client's text-edit session pauses container sync and saves its own text on exit, which overwrites the model's
  change. Refusing would need the server to know about open edit sessions, which it doesn't today.

## Add: text items

Decided 2026-12-08: add creates text items, plain text and Markdown. They are the way to make a document as a file:
a cleaned-up Markdown version of each press release, say. Since content can't be changed afterwards (the object
store is immutable), a change is a new text item.

```json
{"type": "text", "title": "20240312_Acme expands into Europe.md", "text": "# Acme expands into Europe\n\n…"}
```

- **The title is the file name, and its extension sets the type:** `.md` or `.markdown` for `text/markdown`, `.txt`
  for `text/plain`, through `mime_type_from_title_extension` as uploads use it. Any other title is a problem that
  says to end it in `.md` or `.txt`. A separate `format` field would be a second way to say the same thing, and could
  disagree with the title.
- **`text` is the content,** stored exactly as given, UTF-8. Unlike a note's `text`, nothing is parsed out of it.
  Limits: 256 KiB per text item and 2 MiB per call, far above what a model writes for one document, so they only stop
  runaway output.
- Everywhere else as other items: positions, `w` on a spatial page, attachments, destinations. The height on a
  spatial page is estimated from the content, as for uploaded text items.
- **Writing:** a text item's content goes to the object store, which can be remote and slow, so it is not written
  under the database lock, as add-item doesn't. Each text spec gets its id when the call is read. The call is
  planned under the lock as a dry run (a call with problems stores nothing), the lock is released, the objects are
  put, eight at a time (encrypted with the user's key), and then under the lock again the call is planned once more
  and written; the text items keep their ids, so their objects match. If the second plan has problems (something
  changed in between), or a put fails, the objects already put are deleted and nothing is written. If writing fails
  part way, the objects of text items not written are deleted. Holding the lock through the puts would be simpler,
  and would stop every other request for as long as the uploads take.
- **After the insert,** as add-item does for a text item: the local text copy from the bytes in hand, the title index
  update and the document fragment pipeline. That work moves into a function add-item and add both call.
- **Reading one just added:** `infumap_get_fragment` reads a text item's fragments, which the document pipeline
  builds after the insert, so until it has run (and only if it is active) the read says "This item has no readable
  text yet.", as for a text item the user uploads. Left as it is: the result lists what was created, and the model
  wrote the text.
- **The explanation says** when to use a text item and when a document page: a text item is one file whose content
  is fixed once made; a document page is notes that can be changed one by one later.

## Implementation steps

Each step is reviewable and testable on its own. The tool becomes usable early (step 7, field changes only, which
is enough for the press-release rename), and the actions follow one by one, each extending the tool spec, the
explanation and the tests. Code goes in `chat/update/` (`mod.rs`, `spec.rs`, `plan.rs`, `write.rs`), as for add.

0. **Settle what the steps depend on.** No code. Done 2026-12-08: the toolbar fields (Fields add doesn't take
   yet), sizes per type (Sizes), drops onto other layouts, placeholders, composites and groups (Moves), and trashing
   as a move (Trash). Found on the way: composing by dropping onto an item, now the `below` destination; the
   visible column count is a toolbar field; Public stays out.
1. **Read changes 1–2, in every chat:** link items' own links, and links for table cells and attachments shown as
   text under `blockLinks`. Useful to add already (anchors by link item). Done 2026-12-08, in
   `container_fragments.rs`, with the `infumap_get_fragment` description updated.
2. **The narrower authorization rule for add:** `Grant::permitted` becomes "in scope, or its nearest page is an
   attached page". Add's tests change with it. Small, and separate so the change in behaviour is visible. Done
   2026-12-08: `writable` (in scope, or the attached item's reach up to its nearest page) for destinations, and
   `visible` (the old rule) for link targets and anchors, which are named but not changed. An attached table or
   note is writable too, not only an attached page. Found on the way: see the scope note under Authorization.
3. **Shared fields.** Add's field readers move to a module both tools use, as one table of name → reader → how it
   is applied to an item, so the names can't drift apart. The new fields (Fields add doesn't take yet) go in it,
   and add can create items with them. Add's tool spec and explanation list them. Done 2026-12-08:
   `chat/fields.rs` holds problems, the JSON object reader, the field vocabulary and readers (titles, columns, sorts,
   block Markdown), and `SETTINGS`, the toolbar options with `apply` and `current`. Add takes every option for the
   types it makes, a note's `h` (fixed height), vertical dividers (`direction`, length `h`), a composite's `title`,
   and `pinned` (end of the band; not with a position). The explanation lists them, checked by a test.
4. **Add makes text items** (Add: text items): the object store passed to add, the write split around the
   object puts, the post-insert work shared with add-item, and the explanation's section on text items. Done
   2026-12-08: `{"type": "text", "title": "….md", "text": …}`, with attachments and the `icon` option;
   `Item::new_text` in infusdk; `write::write` around `execute`; `item_ops::item_added` shared with add-item; the
   object store reaches add through `InfumapData`, from the chat stream route. Found on the way: the local file
   store marked a user's directories as made before making them, so concurrent puts for a new user could fail
   (the client's multi-file upload too); fixed in `storage/file` and `util/fs`.
5. **The update tool, field changes only:** `set` and `clear`, not offered to any chat yet. Spec: the change shape
   and its problems (a field beside `set`, `type` in `set`, unknown fields for the type, one change per item, the
   limit). Planning: resolution, authorization, a working copy so later changes see earlier ones, each field's
   checks against the item's type and place (`x`/`y`/`w`/`h` on spatial pages, dates on calendar pages), `undo`,
   `geometry` and warnings, `unchanged`. Writing: under one lock, with update-item's sync deltas and its indexing
   for changed titles. Tested at the tool level. Done 2026-12-08, in `chat/update/`, with `run` not yet called
   outside tests:
   - Shared now: `chat/grant.rs` (Grant, `writable`, `visible`, `reach`, `ancestry`, moved out of add's planner);
     `item_ops::write_item_update` and `UpdateFollowUp` (update-item's write, deltas and indexing, split out so the
     command and the tool run the same code); `Rect`, `gr` and `is_spatial_page` in `geometry.rs`; `midday` and
     `has_pinned_bands` in `fields.rs`, which also gained `Protected` and `Unchanged`, `NoteStyle::of`, `Sort::of`
     and `SettingValue::to_json` for undo values.
   - `columns` in `set` is refused ("isn't possible yet") until step 9, since a column change moves cells.
     `moveTo`, `trash` and `convertTo` are refused the same way.
   - `clear` takes a note's `url` and `h`, a composite's `title`, and `endDate` on a calendar page. Clearing `h`
     removes the stored height with the flag, so the undo of setting it is exact.
   - The dock and everything in Queries are `protected`; the home page's fields can change.
   - Undo limits, each said in a warning or here: a date comes back at midday UTC of its day, not its old time; a
     toolbar option with no stored value (the client's default) can't be restored; a note's old text is escaped
     where it has no marks or links, and a note with both marks and literal `*` or `[` gets a warning.
   - Changed items get a new `lastModifiedDate`, as a client update stamps one.
6. **Read change 3, `"fields": true`:** written from the shared table in reverse. A test reads items of every type
   and sends each back unchanged: no problems, and every field equal. Done 2026-12-08:
   - `chat/update/current.rs` is the reverse table: `current(item, name)` gives a field as `set` takes it (None where
     `clear` gives it), and `restorable` gives a toolbar option only where applying it stores exactly what is
     stored. `undo` is built from the same two, so a read and an undo can't disagree.
   - `infumap_get_fragment` takes `"fields": true` and answers `<fields>\n{"item": …, "set": {…}}\n</fields>`, for
     the item with that id (a link item's own fields, not its target's), or an error for types a change can't set.
     The argument is accepted but not in the tool's schema yet: step 7 adds it with the update tool, so chats
     without writes keep the same tool definitions.
   - Left out of a read: `indent` on notes that aren't lists (refused there); `columns` until step 9; place fields
     that don't apply where the item is; a toolbar option with no stored value; and `align` on a note that follows
     one, an attachment's or a table row's (its column's).
   - Overlap warnings now come only when a change alters the item, so a read sent back with one field edited doesn't
     warn about overlaps that were already there.
   - Tested: 15 items of every changeable type, in spatial, calendar, list (pinned), table, composite, attachment and
     document places, read and sent back with no problems or warnings and every stored field equal.
7. **Chat wiring.** `infumap_update` offered with `infumap_write`, relabelled "Write to Infumap"; the system prompt
   split into a shared part and a part per tool; the activity line, the client (picker, labels, sync request on finish), and `always_ask`
   approval showing the raw call for now. Then an end-to-end check on the throwaway server, and the press-release
   rename as the first real task. Done 2026-12-08, except the press-release rename, which is the user's:
   - The write rule above: `Grant::writable` takes the scope only when it is a collection or chosen items
     (`grant::writes_only_attached`). The refusal for an item the chat can read but not write says why, from one
     place for both tools (`Grant::unwritable_message`). Tests that relied on "no scope" meaning unrestricted now
     run in a scope of the home page.
   - The system prompt's write section: `chat/write_explanation.md` (organization, fields, layouts, tables), a line
     saying where this chat writes (attached pages only, or the scope as well), then `add/explanation.md` (where
     items go, results, example) and `update/explanation.md` (set, clear, `fields` reads, link items, what isn't
     possible yet, undo, example).
   - `infumap_get_fragment` gains the `fields` argument in its schema only in a chat that writes, so read-only chats
     send the same tool definitions as before. Its activity line for a fields read is "N fields read".
   - `always_ask` stops for both tools. The backend catalog lists both under the capability.
   - Client: "Write to Infumap" in the picker and labels, with a description that says where it writes; activity
     names and a call summary for `infumap_update` ("N changes"); a container sync when it finishes.
   - End to end on a throwaway server with a scripted model: a chat limited to the home page read a note with
     `fields`, sent it back with new text and style, and the note changed, with an undo in the result. A chat with
     scope Everything and nothing attached was refused with the new message, and the note stayed. Not checked in
     the browser: the picker and labels (typecheck only), and a live chat with an attached page (covered by tests).
8. **Moves and trash:** `moveTo` and `trash`, which share the reparenting: into another container with the fields
   the new place needs, reordering, attaching and detaching, placeholders for attachments taken out and trailing
   ones removed, no cycles, composites dissolving, the `below` destination (add's destinations are the same reader,
   so add gains it too), groups kept only when whole, the trash path's indexing and pipeline dequeue, restoring
   from the trash, protected pages, sync deltas for both old and new parents, and `undo` as `moveTo`. Done
   2026-12-08, in `update/plan/moves.rs`:
   - A change moves first, then its fields apply to the moved item, so `set` carries the new place's x/y or date.
     The plan now lists items made (placeholders, composites from `below`) and deleted (filled or trailing
     placeholders, dissolved or merged composites) beside the items changed; `write.rs` adds, updates, then
     deletes, and takes attachment snapshots again at the end, since each update's were taken part way.
   - `below` for add: a composite made in the anchor's place (its position, pin, and width if it has one, else the
     client's 4 blocks), the anchor first in it, written through `write_item_update`. A second addition below the
     same anchor in one call joins that composite, directly below the anchor.
   - An item directly in the trash is outside every scope: a change with only `moveTo` restores it whatever the
     scope, the destination being checked as for any move; any other change to it says how to restore it. The
     trash as a destination says to use `"trash": true`.
   - What the undo can't restore exactly is a warning: a composite merged into another (no undo), the anchor left
     in a composite a moved composite took the place of, the order of an item stacked back below a dissolved
     composite's last member, a group, and an attachment index past trimmed placeholders outside tables.
   - Tests at the tool level (moves and undo round trips, attachments and placeholders, composites and `below`,
     trash and restore, protected pages, cycles, groups, the write rule for destinations, deltas for both parents)
     and for add's `below`. Not checked end to end on a server or in the browser.
9. **Table columns:** `from`, new columns with placeholders, trashed cells for columns left out, `headersOnly`, sort
   renumbering, on tables and table-layout pages. The `undo` restores the columns and the trashed cells. Done
   2026-12-08, in `update/plan/columns.rs`:
   - `from` counts from 0, as agreed, while a column sort counts from 1 and reads name cells by attachment number;
     the explanation says the column of attachment n is n + 1, and a `fields` read gives each column with its
     `from`, so a model mostly copies them. Watch for off-by-one mistakes in real use.
   - Only shown columns can be named by `from`; hidden columns keep their headings and cells after the shown ones,
     moving along as the UI's insert and delete move them. A new column is 2 blocks wide, the UI's inserted width.
   - Rows are the container's children, or for a link row its target, whose cells the row shows. A row the chat
     can't write is a problem, as the UI refuses a column change with a row it can't edit; `headersOnly` touches no
     row. Rows whose cells stay put aren't written; those that change get fresh orderings for all their cells.
   - Cells of a column left out go to the trash, each listed before the table's own entry with an undo of
     `moveTo` `attachTo` the row at its old index, so undoing in reverse order brings the column back first, as an
     empty column, and the cells then fill its slots. Empty cells left out are deleted, and so are empty cells left
     at a row's end.
   - The table's undo gives every old column with `align` (left included, which reads leave out), by `from` where
     the column survived. With `headersOnly` it gives the old headings with `headersOnly`.
   - A column sort is remapped only when cells move; a sort given in the same change wins, read against the new
     columns. Warns when more rows than before have cells beyond the columns shown.
   - Reads with `fields` now give `columns` for tables and table-layout pages, and sending one back moves nothing.
   - Tested at the tool level: moves with a trashed column and the undo round trip back to the stored table, a read
     sent back, `headersOnly` and its undo, the column-list rules, a page given the table layout and columns in one
     change, and a link row the chat can't write. Not checked end to end or in the browser.
10. **Conversions:** `convertTo` through the convert commands' code, with `set` checked against the new type, and
   the reverse conversion as `undo`. Done 2026-12-08, in `update/plan/convert.rs`:
    - The four `convert_*` functions and the heading-promotion test (`promotable_heading`) are shared from
      `item_ops`, so the tool converts exactly as the commands do. The planner checks the commands' restrictions
      itself, against the call's working state, to say why in the problem: special pages, only a child of a page,
      a page's layout, and for a composite no attachments, not empty, no composite inside.
    - A page made by a conversion takes the user's default page shape where the UI sends the screen's.
    - `convertTo` with `moveTo` is refused: the convert commands replace an item in place, and `replace_type` refuses
      a new parent. `write_item_update` stores a type change with `replace_type`, and a parent change made by another
      change in the call (a composite made by `below`, say) as an update after it.
    - The undo is the reverse conversion of the item as the change leaves it, simulated, with `set` and `clear` for
      the fields that come back differently (`item_fields` of the original against the reverse). A warning names the
      stored fields that neither restores, leaving out what each form keeps of the other's settings. A table-layout
      page to a table and back comes back exactly; a document page to a composite loses its page settings, and the
      undo sets those a change can set.
    - A composite to a page removes its first note when the UI would make it the page's title; the note's artifacts
      are cleaned up as the convert command cleans them, and a warning says the undo can't bring it back.
    - Tested at the tool level: both round trips with their undo, fields of the new type set with a conversion, the
      promoted heading, and the refusals. Not checked end to end or in the browser.
11. **The approval preview:** `always_ask` shows what the call would do (old → new per item, moves, trashed items),
    from a plan made without writing. Done 2026-12-08, in `chat/preview.rs` and `preview` in `add/mod.rs` and
    `update/mod.rs`:
    - Before a write call waits for approval, the server plans it under the db lock without writing, and sends the
      result on the approval event as `preview`. The plan is made again when the call is allowed: the items may
      have changed while the user read it.
    - Update: one entry per changed item with lines for conversion, move (or reorder), trash, a composite merged
      away, and `field: old → new` from the `item_fields` diff. Place fields are left out after a move or
      conversion, and so are fields that only one type has. Add: one entry per new item ("new note in Trip",
      attached, geometry) and one per item `below` moves into a new composite. Links in the summary become labels.
    - Capped at 200 entries ("and N more"); values cut to the first line, 60 characters. A call with problems
      previews as its problems ("This call would fail; nothing would change").
    - The preview is kept in the live activity, so a reattaching client sees it. It is dropped when the call starts
      or finishes, and from `finished_rounds`, so a transcript never keeps it.
    - The client shows it in the approval box under "What it would do", scrolling past 320px, with the raw
      arguments in a closed "Arguments" section.
    - Not checked end to end in a browser yet.

## Decided 2026-12-08

1. One capability, `infumap_write`, for both add and update.
2. The approval preview comes last (step 11); until then `always_ask` shows the raw call.
3. The text-edit conflict is accepted for now.
4. The object store is immutable: no changing the content of files, images or text items, only item fields.
5. Add moves to the narrower authorization rule (step 2).
6. Add makes text items, plain text and Markdown (step 4).
7. A chat that reads everything (Everything, or everything except a collection) writes only to attached pages;
   a collection or chosen items are written in scope as well (step 7).
