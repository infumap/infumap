# AI writes to Infumap: the add experiment

Proposed, not implemented. Revised 2026-12-07.

This is an experiment, not the product feature. The question it answers: **how well do the models in use create
native Infumap structure, given a comprehensive add API and a good explanation of how Infumap works?** Everything
not needed to answer that is kept as simple as possible. The hardening a real feature needs is listed at the end,
deferred until the results say the feature is worth it.

Models to test: the local Qwen 3.8 FN (125B, with n-gram speculation) and Qwen 4 35B A3B, and frontier models
through OpenRouter. The local models already reason about the `@x,y w×h` geometry the read tools give for
spatial pages, so the API lets them write coordinates in the same units.

## What the experiment covers

- **Every page layout and every table is a destination**, existing or created in the same call.
- **Item types:** notes, pages (any layout), composites, tables, ratings, links, dividers and attachments, nested to
  any reasonable depth. Table rows and cells are expressed natively, as items and their attachments.
- **Not covered:** moving, changing or deleting existing items; filling an occupied cell; files, images and
  passwords; groups and pinning; page settings beyond the layout and sort (grid columns, document width, canvas
  size).

## Setup

- **Capability.** A new chat capability `infumap_write`, offered beside **Infumap** (`infumap_data`) and only with
  it. It adds the tool `infumap_add` and the write section of the system prompt. Like every capability it is fixed
  for the chat.
- **Where to run it.** A throwaway server loaded with a copy of real data, not the live instance. There is no undo:
  a bad result is discarded with the copy.
- **Authorization (experiment rule).** A destination must be owned by the user and either within the chat's read
  scope or attached by the user to a message in this chat, or in or attached to something that was. The second case
  matters for a scoped chat started from the chat panel: the page the user is on is attached, but often outside a
  collection scope, and adding to a table on that page is as natural as adding to the page. A link target follows
  the same rule. This merges read and write authority, which a real feature must not do (see Deferred).
- **Destinations the UI refuses** are refused too: the Queries page and everything under it (the server gives those
  items capabilities that forbid edits), the trash and anything in it, and the virtual search status pages.
- **Approval.** The existing `toolApproval` setting. `always_ask` shows the call before it runs; the raw call is
  enough as a preview for now.
- **Execution.** One DB lock: resolve and validate the whole call, then write every item. A validation problem
  writes nothing. A crash part way through can leave part of a call written; acceptable for the experiment.
- **Seeing the result.** Open views pick up new items through container sync, which polls every 2 seconds. The
  client can also request a sync when a write call completes.

## The tool: `infumap_add`

```text
infumap_add({ additions: [ { at: Destination, items: Spec[] } ] })
```

A call is a list of additions. Each addition has a destination (`at`) and the items to put there, in the order
given.

- **One destination per addition, several additions per call.** To put items in several places at once, such as
  filling three cells or attaching a note to each of five pages, make one call with one addition per place.
- **Every addition names its destination.** There is no default, such as "the current page", and no running
  insertion point that moves along as items are added. To add to the page the user is on, the model uses that
  page's link, which it has when the page was attached to a message (the chat panel's page chip).
- **Items created in a call can't be a destination or a link target in the same call.** Build a new structure by
  nesting instead: a page spec holds its own items, a table spec its rows. To add to something created by an
  earlier call, use the link that call's result returned.

### Destinations

```text
Destination = { into: <page | table | composite>, position?: "start" | "end", after?: <item>, before?: <item> }
            | { attachTo: <any item that can hold attachments>, index?: <n> }
```

There is no `row` type and no `cell` destination: they aren't Infumap ideas. A table's rows are its children, and a
row's cells after the first are the row item's attachments (see Tables).

- `into` adds at the end by default. At most one of `position`, `after` and `before`, and only where the
  container's order is manual (below).
- An `after` or `before` anchor is one of the container's children. The read tools give a link's target, not the
  link placement, so the anchor matches a child by its own id or by the id of the item it links to. If more than
  one child matches, the call fails and asks for a different anchor.
- `attachTo` takes any item that can hold attachments: a note, page, table, file, image, text item or password
  (`is_attachments_item_type` in infusdk). The model can't create files, images, text items or passwords, but it
  can attach to existing ones: a summary on a PDF is a main use. Composites, ratings, links and dividers can't hold
  attachments. A link given as the destination resolves to its target, as reads show targets, and the attachment
  goes on the target, as in the UI: a drop on a link attaches to its `displayItem`, the target. Attachments are an
  ordered list of
  slots, and `index` (from 0) picks one, as a drop does in the UI
  ([mouse_up.ts](web/src/input/mouse_up.ts), `mouseUpHandler_moving_hitboxAttachTo` and
  `mouseUpHandler_moving_toTable_attachmentCell`):
  - No `index`: after the last attachment.
  - A placeholder at `index`: the item replaces it.
  - `index` past the end: on a table row's item, placeholders fill the slots up to it, as a drop on a cell does.
    Elsewhere it fails: the UI adds no placeholders outside a table, and appends instead.
  - An occupied slot: the item is inserted there, moving the later attachments along.
- **On a table row's item, `index` is required and must be empty.** There the slot is a column, so inserting would
  shift the row's later cells into the wrong columns. The UI inserts in that case, and its own TODO says it should
  probably refuse; the API refuses. Several items at one `index` fill consecutive slots, each of which must be
  empty.

### How each layout places items

The rule: **a destination takes a position exactly where the UI lets the user choose one, in the same terms.**
Where the UI decides the place itself (a sort, a date), the API takes no position, and a position given fails with
an error saying why. It isn't silently ignored, so the model learns how the page works.

What the client does today, from `childrenAreInOrderingOrder` in [ItemState.ts](web/src/store/ItemState.ts) and
the layouts the sort control is offered for (`showOrderByButton` in
[Toolbar_Page.tsx](web/src/components/toolbar/item/Toolbar_Page.tsx)):

| Destination | What decides where a child shows | Position in the API |
| --- | --- | --- |
| spatial page | Its coordinates. The children's order is only their stacking (z-order). The page's sort setting is ignored, and no sort control is offered. | `x`, `y` required; `w` optional. New items go on top, as items made in the UI do. `position`, `after` and `before` fail: "after" means nothing on a canvas. |
| document page; composite | Manual order, always. A document page ignores the sort setting; neither offers a sort control. | `position`, `after` or `before`. |
| list, grid, catalog, justified and table pages; table items | Manual order, or the sort chosen with the sort control: title A→Z or Z→A, type, or a table column. | Manual order: `position`, `after` or `before`. Sorted: none. A position fails with the sort named: "[Hotels] is sorted by title, so its sort decides where items show; leave out the position." |
| calendar page | The item's date. | `date: "YYYY-MM-DD"` required, `endDate` (inclusive, not before `date`) optional. `position`, `after` and `before` fail. |

- **Fields that don't apply fail.** `x`, `y`, `w` are rejected outside spatial pages, `date` and `endDate` outside
  calendar pages, a position on a sorted or dated destination. The error names the destination's kind and order.
- **Reads say how a destination orders its children,** so the model can get it right the first time (read change 4).
- **Sort on created pages and tables.** They get the UI's defaults: a page sorts by title A→Z, a table is in manual
  order. This only shows on layouts the sort applies to, as on pages made in the UI. `sort` on a page or table spec
  sets it, with the UI's choices: `manual`, `title`, `title_desc`, `type`, and for a table or table-layout page
  `{ "column": <name, or number from 1>, "descending"?: bool }`, numbered from 1 as reads number unnamed columns.
  A model building an ordered list page (chapters, steps) has to choose
  `manual`, as a user would. Leaving it out and getting titles sorted is a failure the evaluation should count.
- **Pinned bands on list pages.** Pinned items keep their manual order even on a sorted list page (`sortChildren`
  in [ItemState.ts](web/src/store/ItemState.ts)), so an anchor in a pinned band is allowed there too. The new item
  joins that band, as a drop in a band does in the UI (`placeItemsInListPageBand` in
  [move_group.ts](web/src/input/move_group.ts)); a drop in the middle unpins. Only list pages have bands, and not the
  Queries, trash or dock pages (`listPageAcceptsPins`). New items are otherwise never pinned.
- **Default widths** when `w` is omitted follow the client's defaults for new items: notes 10 blocks, pages and
  links 4, tables 11 (and 6 high), dividers 4. A composite takes a note's width, 10: the UI only makes a composite
  by wrapping an item, and gives it that item's width (`wrapNoteInNewComposite`, and the attach-to-item drop in
  [mouse_up.ts](web/src/input/mouse_up.ts)). The bare constructor's 4 is never what a user sees.
- **Single-cell pages** aren't offered in the layout menu, so they aren't a destination or a layout to create.
- **Calendar dates are stored at 12:00 UTC.** The read tools format dates in UTC and the client in local time.
  Midday UTC falls on the same date in both for every offset from UTC−11 to UTC+11, so dates the model writes come
  back unchanged in reads and show on the intended day. (UTC+12 and beyond would show the next day.) Items made in
  the UI at local times can still read as a different day; that mismatch is unchanged.
- **No time of day.** A time would need the user's timezone, which chat requests don't carry; sending the UTC
  offset or an IANA zone was considered and left for the real timezone contract (Deferred). Items within a day show
  in the order they were added.
- **Dates only on calendar pages.** Nothing outside a calendar shows an item's date, and the UI never lets the user
  set one there, so `date` elsewhere fails. Revisit if features that use dates elsewhere arrive (a timeline, a sort
  by date, finishing the list page's `filterDate`).
- **Overlaps.** The server estimates each new item's height (notes from their text and width) and warns in the
  result when a new item overlaps another. It writes anyway: the estimate is rough, and false failures would cost
  calls.

## Item specs

Every spec has a `type`. Unknown fields fail validation, with the path of the field; a near miss such as `end_date`
is named ("did you mean `endDate`?"). A null field counts as left out, and a number may come as a string (`"24"`), as
models send them.

| Type | Fields | Notes |
| --- | --- | --- |
| `note` | `text`, `style?`, `indent?`, `url?`, `attachments?` | `style`: `paragraph` (default), `heading1`–`heading4`, `bullet`, `numbered`, `code`. `indent`: 0–3, only on bullet and numbered notes, as in the client. `url` (http or https) links the whole note. |
| `page` | `title`, `layout`, `items?`, `sort?`, `attachments?` | `layout`: `spatial`, `document`, `list`, `grid`, `catalog`, `justified`, `calendar`, `table`. A table-layout page also takes `columns`, and its items are rows, as in a table. `sort` as above, only for the layouts with a sort control. |
| `composite` | `items` | Members can't be composites. |
| `table` | `title`, `columns`, `items?`, `h?`, `sort?`, `attachments?` | `columns`: `[{ name, align?: left \| center \| right, w? }]`. Column widths default to an even split of the table's width. Its items are its rows. |
| `rating` | `value`, `display?` | `value` 0–5. `display`: `stars` (default), `number`, `horizontal_bar`, `vertical_bar`. |
| `link` | `target` | An `infumap://` link to a readable item. Never moves or copies it. |
| `divider` | none | Horizontal. |

Plus `x`, `y`, `w` (and a table's `h`) on a spatial parent, and `date`, `endDate` on a calendar parent, on any
spec placed there, including inside a page created by the same call. Ranges: `x` and `y` 0–1000 blocks, `w` and
`h` 1–200.

- **Note text.** One block: a paragraph, a heading, one list item or one code block. Inline `**bold**`, `*italic*`
  and `[text](https://…)` are converted to the note's inline marks and links, reusing the chat's Markdown converter
  ([markdown.rs](infumap/src/web/routes/command/chat/markdown.rs)). Block Markdown in a non-code note fails, with
  an error saying which style to use instead: an ATX heading (`## ` but not `#1`), a list marker (`- `, `* `, `+ `,
  `1. `, `1) `), a code fence, a Markdown table, or a blank line between paragraphs. This is the failure expected
  most often, so it is made loud, at the cost of rejecting the rare text that legitimately looks like that. A code
  note may hold anything but its own ``` fences.
- **Attachments.** A spec can have `attachments` if its type can hold them: of the creatable types, notes, pages
  and tables. Any creatable item can be an attachment; the client puts no limit on what is dropped onto an item.
- **`null` in an attachments list** is an empty slot, stored as a placeholder. It is allowed only on a table row's
  item, where a slot is a column. Natively, placeholders exist elsewhere too: outside a table they show as gaps in
  the attachment strip (`attachments.ts`), and they keep a row's columns lined up when it leaves a table or a table
  becomes a page. But the UI never creates a gap outside a table, so neither does the API.

### Tables

Stated natively, as Infumap stores them:

- A table's children are its rows, and so are the children of a table-layout page.
- A row's first column is the child item itself. Column k (k ≥ 1) is the row item's attachment k−1.
- An empty cell is a placeholder in its slot, or a slot past the row's last attachment.
- Only some types can hold attachments, so a row with any cell after the first filled must be one of them. A new
  row is therefore a note, page or table. An existing row can also be a file, image, text item or password, and its
  empty cells can be filled the same way. A row with an empty first column is a note with empty text. Both follow
  from the native rules; neither is a table-specific rule.

Creating a populated table is a `table` spec whose `items` are row items with `attachments`:

```json
{ "type": "table", "title": "Inns", "columns": [{ "name": "Inn" }, { "name": "Rating" }, { "name": "Website" }],
  "items": [
    { "type": "note", "text": "Kyoto Inn", "attachments": [
      { "type": "rating", "value": 4 },
      { "type": "note", "text": "kyotoinn.example", "url": "https://kyotoinn.example" }] },
    { "type": "note", "text": "Gion House", "attachments": [null, { "type": "note", "text": "gion.example" }] }] }
```

Adding a row to an existing table is `into` the table with a row item. Filling an empty cell is `attachTo` the row's
item with the column's attachment index.

- **More attachments than the table shows columns** are allowed natively, but the extras are hidden. The result
  warns.
- **Off-by-one is the expected failure:** the model sees columns but writes attachment indices. Reads therefore give
  each column's attachment index (read change 2), so the model copies the number instead of working it out. If the
  evaluation still finds the error common, a `cell` destination can come back as a convenience over the same
  mechanism.

### Results

```json
{
  "created": [
    { "path": "additions[0].items[0]", "link": "infumap://…", "type": "page", "in": "infumap://…", "geometry": "@2,3 10×4" },
    { "path": "additions[0].items[0].items[1]", "link": "infumap://…", "type": "note", "in": "infumap://…" }
  ],
  "warnings": ["additions[0].items[2]: may overlap [Budget](infumap://…) (note heights are estimates)."]
}
```

Every created item is listed with its input path, so the model can address what it made. `geometry` is given for
items on spatial pages, with an estimated height for notes (`~3`), in the form reads use. The activity line reads
like "Added 12 items to [Trip](infumap://…)".

### Errors

```json
{
  "error": "invalid_input",
  "problems": [
    { "path": "additions[0].items[1].text", "message": "A note is one block. Split the heading and the list items into separate notes with style heading2 and bullet." },
    { "path": "additions[1].at.index", "message": "Attachment 1 of [Kyoto Inn](infumap://…) is the Website column of [Hotels](infumap://…), which isn't empty. A table cell can only be filled when it is empty." }
  ]
}
```

All problems are reported together. Codes: `invalid_input`, `not_found`, `outside_scope` (worded as for reads, so
nothing out of scope is revealed), `occupied_cell`, `ambiguous_anchor`, `limit`. Limits: 500 created items per
call, nesting depth 8.

## Read changes

The add API needs a few things the reads don't give yet. Changes 2–4 are cheap and help reading too, so they apply
in every chat, whether or not `infumap_write` is on. Change 1 costs tokens on every document read, so the model asks
for it.

These reach attachments as well as fragment reads. A page or table attached to a message is rendered by the same
code as a read (`whole_container` and `infumap_get_fragment` both build on `container_outline`), so the two never
differ. What differs is where a table appears:

- **A table read on its own,** by its link or as an attachment: a Columns line, then one line per row with the row
  item's link and its cells.
- **A table in a listing** of a page in any layout but document: one line, `[Tasks](…) (table, 3 rows; columns:
  Name | Status)`. Search results give the same line.
- **A table on a document page:** written out whole as a Markdown table, with no links.

1. **Block links, on request.** `infumap_get_fragment` gets `blockLinks: boolean`, available in every chat. It gives
   each block of a document page (or a composite read on its own) a short link, so a block can be an anchor or be
   cited. Without it, notes on a document page are plain Markdown without ids.
   - A note or other block ends with ` [↗](infumap://…)`; after a code fence or a divider the link goes on the next
     line, since text on the fence's or divider's line would change the Markdown.
   - A composite starts with a `[↗ composite](…)` line, before its members' own links.
   - A table gets `[↗ table](…)` after its title, or on a line before its header when the title is hidden, and
     again with the header a later fragment repeats. Each row's link is in its first cell: `| Tea [↗](…) | 3 |`.
   - The link is the block's own item: for a link item, the link, not its target.
   - Markdown views and page exports never have them.
   - **Fragment boundaries are computed without the links,** so fragment ordinals are the same in both modes and
     the ordinals search results give stay right. Fragments with links can run somewhat over the size cap.
   - **Not automatic in write chats:** links cost about 15–20 tokens a block. Document pages are mostly short notes,
     so that would add something like 30–50% to every document read in a write chat, and stay in the log, whether
     or not the model writes there. The cost of asking is a second read when the model decides to write after a
     plain read. The explanation tells the model to read with `blockLinks` before anchoring in a document page, and
     an unusable anchor's error says the same. Task 9 of the evaluation measures whether models use it. If they
     mostly don't, making it automatic in write chats is a small change.
2. **Each column's slot, in a table read on its own only:** `Columns: Name (row item) | Status (attachment 0) |
   Rating (attachment 1)`. It is the only place rows are addressable, and the line is given once per fragment, not
   per row. Listing lines, search results and tables on document pages are unchanged: there, attachment structure
   would be noise. To write to a table on a document page, the model reads the table by its link (from
   `blockLinks`). Empty cells already keep their position in a row's line: a placeholder renders as an empty cell
   between ` | ` separators, and only trailing empty cells are dropped.
3. **Estimated note heights on spatial pages:** `~3` instead of `?`, from the same estimate the results use, and
   marked as an estimate in the page's legend line. It helps any reasoning about a page's layout, not only placing
   items.
   - The client measures a note's height in the browser, in the user's own font (`ui-sans-serif`, so it differs
     between systems): `measureLineCount` in [text.ts](web/src/layout/text.ts). The server can only estimate.
   - The estimate: lines from the text at a fixed number of characters per block of width, less the note's 10 px of
     horizontal padding; times the style's line height (heading1 1.9 blocks, heading2 1.45, heading3 1.2, others
     1); rounded up to half a block, as the client rounds.
   - The estimate can't be right for every user, since every system renders the font stack in its own font. It is
     one fixed model for everyone, marked as an estimate (`~`), and it only feeds overlap warnings and the model's
     own spacing.
   - Characters per line of body text, measured in headless Chrome:

     | Width (blocks) | 4 | 6 | 10 | 16 | 24 |
     | --- | --- | --- | --- | --- | --- |
     | Liberation Sans (Arial's metrics, close to Helvetica, Segoe UI and San Francisco) | 9.3 | 15.7 | 29.1 | 49.5 | 74.2 |
     | DejaVu Sans (common on Linux desktops without those fonts) | 8.1 | 12.8 | 24.0 | 42.9 | 68.0 |

     DejaVu Sans fits 10–20% fewer characters. Wrapping at word boundaries wastes more of a narrow line, hence the
     constant term.
   - The model: `3.0 × w − 3` characters per line, divided by the style's font scale for headings. It lies between
     the two fonts, a little on the tall side for the common fonts: overestimating a height costs some unused space,
     underestimating it causes overlaps. Expect estimates within about 15% of what a user sees.
4. **Headings say how children are ordered** where it isn't fixed by the layout: `(page, list layout, sorted by
   title A→Z)`, `(page, list layout, manual order)`, `(table, sorted by Status, descending)` (the column's name, or "column N" when it has none). Spatial, document
   and calendar pages need nothing more: their layout says it. A reader benefits too: in a manually ordered list,
   position can mean priority; in a sorted one it means nothing.

## The explanation for the model

Added to the system prompt when `infumap_write` is on, fixed at the first turn like the rest of the prompt. The tool
description stays short and points to it. Draft:

````text
## Adding to Infumap

You can add items to the user's Infumap workspace with infumap_add. You can't change, move or delete existing
items, so place things carefully: a mistake stays until the user removes it.

### How Infumap is organized

Everything is an item, and an item is in one place. Pages, tables and composites hold other items. A link is an
item that shows another item somewhere else; adding a link never moves or copies the original.

- note: one block of text. A paragraph, a heading, one list item or one code block. A note is not a document: a
  section is a heading note followed by paragraph and bullet notes, each its own note, in order. Inside a note you
  can write **bold**, *italic* and [text](https://...) links; no other Markdown. A note with `url` is a link to a
  website.
- page: a titled container. Where it sits, it shows as a small box with its title; the user opens it to see its
  contents. Use a page for anything the user would open on its own: a topic, a project, a document.
- composite: items stacked into one block that is shown and moved as a unit, like a card. Use one on a spatial page
  to keep a heading and its notes together. A composite can't hold a composite.
- table: a title, named columns and rows; see Tables below. Use a table for things compared on the same
  properties.
- rating: 0 to 5, shown as stars unless you choose otherwise.
- divider: a horizontal line between items.
- link: shows an existing item here, by its infumap:// link.

An attachment is an item fixed to another item and shown with it, as a small square in a row along the item's top
edge, starting from its right corner: a rating on a page, a summary note on a PDF.
Notes, pages, tables, files, images, text items and passwords can have attachments; composites, ratings, links and
dividers can't. Attachments are in order, numbered from 0. In a table, a row's attachments are its other columns.

### Page layouts

- spatial: a canvas. Each item has a position and a width, in blocks; a block is one line of text high and about
  three characters of text wide. Reading a spatial page gives each item as @x,y w×h from the top left, and the
  page's area; a height starting with ~ is an estimate. Related items sit near each other, and position carries
  meaning: read the page before adding to it, and put new items where they belong, beside what they relate to, in
  free space.
- document: one column, top to bottom, like a text document. Notes and tables read as prose and tables.
- list: the items' titles in a list; the item selected is shown beside it. Good for a set of pages.
- grid: items in equal cells, several to a row.
- catalog: one row per item, each shown as a scaled-down preview with its attachments.
- justified: rows of images at their natural shape. For images, which you can't create.
- calendar: each item on the day of its date.
- table: the page's items as rows of a table with columns, like a table item.

Prefer the layouts the user already uses around the destination. Use document for linear text.

### Where items go

Each addition has a destination `at`:

- {"into": container} adds at the end. Where the container is in manual order, add "position": "start", or
  "after"/"before" with an item already in it, to put it elsewhere.
- {"attachTo": item} adds attachments to an item that can have them, existing files and images included, after
  its last one, or at "index" (from 0) if given.

How a container orders its items decides how you say where an item goes. A read tells you which applies.

- Spatial page: give each item x and y, and w if the default width doesn't suit, in blocks. There is no "after" on
  a canvas. A note's height comes from its text: about one block per line, at about three characters per block of
  width. Leave a block of space between groups. A new spatial page's area is 60 blocks wide and 30 high.
- Document page, and anything in manual order: the end, or "position", "after" or "before". Blocks on a document
  page have no links in a plain read: read the page with "blockLinks": true to get them. To add to a table on a
  document page, read the table by its link.
- Sorted page or table: the sort decides where an item shows. Give no position.
- Calendar page: give each item "date": "YYYY-MM-DD", and "endDate" for something lasting several days.

A new page sorts its items by title, as one made by the user does. For a list, grid, catalog, justified or table
page whose items you put in a meaningful order, set "sort": "manual".

### Tables

A table's rows are its items: a row is one item, and the table shows it across the columns.

- The first column is the row item itself.
- The other columns are the row item's attachments, in order: attachment 0 is the second column, attachment 1 the
  third, and so on. null in attachments leaves that cell empty.
- A read gives each column's slot, for example:
  Columns: Inn (row item) | Rating (attachment 0) | Website (attachment 1)
  Use the attachment numbers it gives; don't count columns yourself.
- If a new row has anything beyond its first column, its first column must be a note, page or table: of the items
  you can create, only those can have attachments. For an empty first column, use a note with empty text.
- A cell holds one item: usually a note, but a rating, a link or a page works too, and a page in a cell can hold
  anything.

To create a table with rows, give the table spec its rows as items, each with its attachments. To add a row to an
existing table, add an item into the table. To fill an empty cell of an existing row, attach to the row's item at
the column's attachment number: {"attachTo": "infumap://<row item>", "index": 1}. A cell that isn't empty can't be
filled, and in a table row "index" is required.

A page with the table layout works the same way: its items are the rows.

### Links and results

Use the infumap:// links from reads and earlier results. A result lists every item created with its path in your
call, such as additions[0].items[1].items[0].attachments[1], and its new link. Check the result before going on. If
a call fails, nothing was added: fix what the errors name and call again.

### Example

Add a section and a comparison table beside an existing note on a spatial page:

{"additions": [{"at": {"into": "infumap://<page>"}, "items": [
  {"type": "composite", "x": 24, "y": 2, "w": 12, "items": [
    {"type": "note", "text": "Kyoto options", "style": "heading2"},
    {"type": "note", "text": "Two inns near the station, both with breakfast."}]},
  {"type": "table", "title": "Inns", "x": 24, "y": 7, "w": 14, "h": 4,
    "columns": [{"name": "Inn"}, {"name": "Rating"}, {"name": "Website"}],
    "items": [
      {"type": "note", "text": "Kyoto Inn", "attachments": [{"type": "rating", "value": 4},
        {"type": "note", "text": "kyotoinn.example", "url": "https://kyotoinn.example"}]},
      {"type": "note", "text": "Gion House"}]}]}]}
````

Checked against the client: the list, catalog and attachment descriptions (`page_list.ts`, `page_catalog.ts`,
`attachments.ts`) and that composites can't nest (a composite dropped into one is flattened,
`moveGroupIntoComposite`). "About three characters per block" matches the height model (read change 3).

The draft is about 1,150 words, roughly 1,600 tokens. The schema adds little (below). A second, shorter example
for a list of document pages may be worth its tokens; the evaluation decides. Examples get copied, so they should
differ from the tasks.

### Declared schema

Loose on purpose. The server validates strictly and returns path-specific errors. Deep recursive schemas are where
providers and llama-server's grammar support differ, and the errors teach the model anyway.

```json
{
  "type": "object",
  "properties": {
    "additions": {
      "type": "array",
      "minItems": 1,
      "items": {
        "type": "object",
        "properties": {
          "at": { "type": "object", "description": "Destination: into (with position, after or before) or attachTo (with index). See the system prompt." },
          "items": { "type": "array", "minItems": 1, "items": { "type": "object" },
                     "description": "Item specs." }
        },
        "required": ["at", "items"],
        "additionalProperties": false
      }
    }
  },
  "required": ["additions"],
  "additionalProperties": false
}
```

A fully typed variant (`$defs` per type, recursive) is a variable for the evaluation: whether it helps the local
models or breaks their tool-call grammar.

## Evaluation

- **Tasks.** 15–25, from real use, run against a fixed snapshot. Categories to cover, each with real content:
  1. Lay out a summary of some documents on an existing spatial page, beside what it relates to.
  2. Build a comparison table with ratings, website notes and a page per row.
  3. Append rows to an existing table from information in documents.
  4. Fill an empty column (ratings, a status) of an existing table.
  5. Put dated items from a document on a calendar page.
  6. Create a list page of document pages from a long note or file.
  7. Attach a short summary to each of several files and pages.
  8. Gather links to relevant items onto a page.
  9. Add into a document page after a given block.
  10. Add to a sorted list page with and without a position, and to a page outside the scope (both failures
      should be clean and the retry right).
- **Harness.** A script that restores the snapshot on a throwaway server, runs each task through the real chat
  endpoint for each model, and keeps the transcript, the tool calls and a Playwright screenshot of each destination.
- **Measured.** Calls per task, validation errors and whether the model recovered, overlap warnings, wrong
  destinations, wrong types (block Markdown, tables as notes, pages where a composite fits), off-by-one columns,
  forgotten `sort: manual`, reads without `blockLinks` before anchoring in a document page, incomplete work.
  Correctness and layout quality are judged by looking, with a short rubric.
- **Variables.** Model; the explanation (with and without examples); loose and typed schemas.

## Implementation steps

Each step ends with tests passing and the change left in the working tree for review. The order puts the read
changes first: they are useful on their own, carry the least risk, and the height estimate they introduce is
reused by the add tool.

0. **Settle what the steps depend on.** No code. Done 2026-12-07:
   - The claims that were marked "to check" are confirmed against the client: drops in pinned bands, composite
     width, drops onto links, empty cells in table reads, and the list, catalog and attachment descriptions.
   - Found on the way: the destinations the UI refuses (Setup).
   - Decided: block Markdown in notes fails, overlaps warn, dates only on calendar pages, no time of day.
   - The height estimate: one font-independent model, measured against two fonts (read change 3).
   - The remaining open questions can wait until step 6.
1. **Read changes 2–4, in every chat.** Done 2026-12-07, except the comparison with rendered heights. All in
   [container_fragments.rs](infumap/src/web/routes/command/chat/container_fragments.rs):
   - each column's slot on the Columns line of a table read on its own;
   - how children are ordered, in container headings;
   - estimated note heights on spatial pages, in a function step 4 reuses, with the legend line updated. The
     estimate is in [geometry.rs](infumap/src/web/routes/command/chat/geometry.rs); composites add up their
     members, and files and other one-line items are `~1`.

   Unit tests beside the existing ones. Compare the estimates with rendered heights on a few real pages before
   relying on them.
2. **Block links (read change 1).** Done 2026-12-07. `blockLinks` in the `infumap_get_fragment` spec and its
   execution. Links on document blocks, on tables on document pages and on their rows. Fragment boundaries computed
   without the links.
   - Test: the same page gives the same fragment ordinals with and without links.
3. **Specs and shape validation.** Done 2026-12-07, in
   [add/spec.rs](infumap/src/web/routes/command/chat/add/spec.rs). A new module, `chat/add/`, so `chat/mod.rs`
   (6,800 lines) doesn't grow.
   - Types for the call, destinations and each spec type, with unknown fields denied. The JSON is read by hand, not
     with serde's derive, which stops at the first problem and gives no field path.
   - Placement fields are checked here where the call itself says what holds the item (a page or table created in
     the call, a composite, an attachment); items added into an existing container wait for step 4.
   - Every check that needs no database:
     - required fields and value ranges;
     - block Markdown in notes;
     - composites inside composites;
     - attachments only on types that hold them;
     - nesting depth and the item limit.
   - Problems are collected with their input paths rather than stopping at the first.
   - Pure functions, tested exhaustively.
4. **Resolution and building.** Done 2026-12-07, in [add/plan.rs](infumap/src/web/routes/command/chat/add/plan.rs):
   `plan(db, grant, call)` gives the items to add (parents first), the placeholders they replace, the created list
   and warnings, or every problem. Nothing is written.
   - **Resolving destinations, anchors and link targets** by the authorization rule (Setup). The caller passes the
     ids the user attached in this chat. Step 6 must include the running turn's attachments: `has_item_in_history`
     only looks at completed turns. A link given as a destination, `into` or `attachTo`, is its target.
   - **Checks that depend on the destination:**
     - `x`/`y`/`w`/`h` only on spatial pages, where `x` and `y` are required;
     - dates only on calendar pages, where `date` is required;
     - positions only in manual order, pinned bands included (not the dock);
     - `null` cells only in rows of tables;
     - the `index` rules on table rows and elsewhere;
     - occupied cells;
     - ambiguous anchors;
     - composites into composites;
     - attachments only on types that hold them;
     - nothing added inside the Queries page or the trash, `attachTo` included.
   - **Building the items:**
     - `new_rating` and `new_composite` added to infusdk;
     - `new_ordering_between` ported from the client;
     - several additions to one place in a call are ordered among each other, and attachment slots are tracked
       across additions, so a placeholder planned by one is filled by a later one rather than replaced.
     - Tables the model makes show their column header and wrap rows, as tables from chat Markdown do.
     - A new page's area is 60 blocks wide. Its shape is the user's `default_page_natural_aspect`, where the client
       uses the screen's (`autoPageAspect`). So the explanation's "30 high" holds only for an aspect of 2.
     - A table-layout page's columns default to 8 blocks each, the client's width for a page's first column.
     - A code note keeps its text as given, with no inline marks.
     - A note with `url` and inline links in its text is an error: the url covers the whole text.
   - **Results and warnings:**
     - `result_json` gives the paths, links, geometry (`spatial_prefix`, as reads give it) and warnings.
     - Overlaps warn between new and existing items and between new items. Items the chat can't read are left out,
       so a warning never names one.
     - Errors: `problems_json` puts the first problem's code at the top, and gives each problem its own code where
       it differs.
   - Tested against a test database, with a helper that writes a plan, so display order is checked as well.
5. **Writing.** Done 2026-12-07, in [add/write.rs](infumap/src/web/routes/command/chat/add/write.rs):
   `execute(&mut guard, grant, call)` plans and writes under the lock the caller holds, and returns `Done` (the plan
   and what to index) or the problems, having written nothing. No sync ack: no client sent the write (step 6).
   - Removes the placeholders the plan replaces, then adds each item in the plan's order.
   - Container sync deltas, built after everything is written so attachment snapshots are complete, using
     add-item's helpers in [command/mod.rs](infumap/src/web/routes/command/mod.rs) as they are: they take the
     lock's guard, which the chat tool holds anyway.
     - A child upsert for each new item in an existing container.
     - The attachment snapshot of each existing item given attachments, for the container that shows it.
     - Nothing for items inside new containers: they load when the container is opened.
   - `Done::queue_indexing`, to call once the lock is released, queues:
     - title index updates for the new items and for existing items given attachments;
     - index removal for replaced placeholders.
   - A failure part way through the writes leaves what was written, as Setup accepts.
   - Tests: items stored, the placeholder gone, deltas recorded for open views, and nothing written or recorded when
     any problem is found.
6. **Chat wiring.** Done 2026-12-07.
   - **Server:**
     - `infumap_write` in [query_configuration.rs](infumap/src/query_configuration.rs). Normalizing drops it
       without `infumap_data`, and it is reserved as a tool server id.
     - `infumap_add` is offered only in chat mode, never in research runs, and only with `infumap_data`.
     - The write section of the system prompt is [add/explanation.md](infumap/src/web/routes/command/chat/add/explanation.md),
       the draft below unwrapped. It adds an "Item fields" list, drops "30 high" (see step 4) and drops passwords
       from the types with attachments.
     - `infumap_add` is added to the tools `always_ask` stops for.
     - The activity line is the result's summary, such as "Added 4 items to Home.", or "Nothing added: N problems ·
       <first>". The result itself gained `summary`, with links.
     - The ids attached in the chat are read from the locked transcript once the turn has started, the running
       turn's included.
     - The backends catalog lists the tool as `infumapWriteTools`.
   - **Client:**
     - "Add to Infumap" in the Tools picker, below Infumap. It can be ticked only while Infumap is, and
       unticking Infumap unticks it.
     - Labels, an activity name and signature, and the status "Adding to Infumap".
     - A container sync request when an `infumap_add` call finishes.
     - It is off by default everywhere, the chat panel included (open question 3).
   - **Checked end to end** on a throwaway server with a fake model, from the chat panel over the home page:
     - tick the box;
     - the model calls `infumap_add` with a note and a table with a rated row;
     - the items appear on the open page without a reload.

     The panel attached the page itself, so the write went through the attachment rule rather than the scope.
     Unticking Infumap with the box ticked wasn't exercised in the browser.
7. **Harness and task set.**
   - The throwaway server, restored from a copy of real data before each run.
   - A script that runs each task through the chat endpoint for each model (local llama-server, OpenRouter) and
     keeps transcripts, tool calls, errors and Playwright screenshots, with a summary table.
   - The tasks come from your real use.
8. **First round, then iterate.** The local models first, then frontier models. Change the explanation and the API
   in response to what the round shows, not in anticipation.

## Open questions

1. **Created pages sort by title**, as in the UI, so the model has to ask for `manual`. Right, or is that a
   default the UI should change anyway?
2. **Anchors matching a link's target:** acceptable for the experiment, or should reads give placement ids?
3. **The chat panel:** offer `infumap_write` there by default during the experiment, or opt in per chat?
4. **The authorization rule:** is "owned, and in scope or attached" acceptable on the throwaway server?

## Deferred

From the earlier design, needed before writes ship for real, not for the experiment:

- Durable atomic batches and recovery; retry identity per tool call.
- Undo per turn, with rules for items the user has since changed.
- Write authority separate from read scope: captured destination, chosen write targets, approval to expand.
- A default insertion cursor and an omitted destination.
- Revision and stale-anchor checks; column schema checks.
- Moves; filling an occupied or first cell; rewriting and deleting; groups, pinning and page settings.
- A `cell` destination as a convenience, if off-by-one column errors turn out common.
- An approval preview that shows the items rather than the call.
- A fixed timezone contract for calendar reads and writes, which would also allow a time of day.
