# AI writes to Infumap

The original proposals precede the implementation notes for each tool. Their status lines and
permission rules reflect the time of writing. See [page context and grants](chat_page_context.md)
for the later authorization design and [open work](../todo/ai_writes.md) for evaluation and follow-up.

## The add experiment

> Proposed, not implemented. Revised 2026-12-07.

This is an experiment, not the product feature. The question it answers: **how well do the models in use create
native Infumap structure, given a comprehensive add API and a good explanation of how Infumap works?** Everything
not needed to answer that is kept as simple as possible. The [hardening a real feature needs](../todo/ai_writes.md#deferred)
is deferred until the results say the feature is worth it.

Models to test: the local Qwen 3.8 FN (125B, with n-gram speculation) and Qwen 4 35B A3B, and frontier models
through OpenRouter. The local models already reason about the `@x,y w×h` geometry the read tools give for
spatial pages, so the API lets them write coordinates in the same units.

### What the experiment covers

- **Every page layout and every table is a destination**, existing or created in the same call.
- **Item types:** notes, pages (any layout), composites, tables, ratings, links, dividers and attachments, nested to
  any reasonable depth. Table rows and cells are expressed natively, as items and their attachments.
- **Not covered:** moving, changing or deleting existing items; filling an occupied cell; files, images and
  passwords; groups and pinning; page settings beyond the layout and sort (grid columns, document width, canvas
  size).

### Setup

- **Capability.** A new chat capability `infumap_write`, offered beside **Infumap** (`infumap_data`) and only with
  it. It adds the tool `infumap_add` and the write section of the system prompt. Like every capability it is fixed
  for the chat.
- **Where to run it.** A throwaway server loaded with a copy of real data, not the live instance. There is no undo:
  a bad result is discarded with the copy.
- **Authorization (experiment rule).** A destination must be owned by the user and either within the chat's read
  scope or attached by the user to a message in this chat, or in or attached to something that was. The second case
  matters for a scoped chat started from the chat panel: the page the user is on is attached, but often outside a
  collection scope, and adding to a table on that page is as natural as adding to the page. A link target follows
  the same rule. This merges read and write authority, which a real feature must not do
  (see [Deferred](../todo/ai_writes.md#deferred)).
- **Destinations the UI refuses** are refused too: the Queries page and everything under it (the server gives those
  items capabilities that forbid edits), the trash and anything in it, and the virtual search status pages.
- **Approval.** The existing `toolApproval` setting. `always_ask` shows the call before it runs; the raw call is
  enough as a preview for now.
- **Execution.** One DB lock: resolve and validate the whole call, then write every item. A validation problem
  writes nothing. A crash part way through can leave part of a call written; acceptable for the experiment.
- **Seeing the result.** Open views pick up new items through container sync, which polls every 2 seconds. The
  client can also request a sync when a write call completes.

### The tool: `infumap_add`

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

#### Destinations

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
  ([mouse_up.ts](../../web/src/input/mouse_up.ts), `mouseUpHandler_moving_hitboxAttachTo` and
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

#### How each layout places items

The rule: **a destination takes a position exactly where the UI lets the user choose one, in the same terms.**
Where the UI decides the place itself (a sort, a date), the API takes no position, and a position given fails with
an error saying why. It isn't silently ignored, so the model learns how the page works.

What the client does today, from `childrenAreInOrderingOrder` in [ItemState.ts](../../web/src/store/ItemState.ts) and
the layouts the sort control is offered for (`showOrderByButton` in
[Toolbar_Page.tsx](../../web/src/components/toolbar/item/Toolbar_Page.tsx)):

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
  in [ItemState.ts](../../web/src/store/ItemState.ts)), so an anchor in a pinned band is allowed there too. The new item
  joins that band, as a drop in a band does in the UI (`placeItemsInListPageBand` in
  [move_group.ts](../../web/src/input/move_group.ts)); a drop in the middle unpins. Only list pages have bands, and not the
  Queries, trash or dock pages (`listPageAcceptsPins`). New items are otherwise never pinned.
- **Default widths** when `w` is omitted follow the client's defaults for new items: notes 10 blocks, pages and
  links 4, tables 11 (and 6 high), dividers 4. A composite takes a note's width, 10: the UI only makes a composite
  by wrapping an item, and gives it that item's width (`wrapNoteInNewComposite`, and the attach-to-item drop in
  [mouse_up.ts](../../web/src/input/mouse_up.ts)). The bare constructor's 4 is never what a user sees.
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

### Item specs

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
  ([markdown.rs](../../infumap/src/web/routes/command/workspace_tools/markdown.rs)). Block Markdown in a non-code note fails, with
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

#### Tables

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

#### Results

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

#### Errors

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

### Read changes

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
     between systems): `measureLineCount` in [text.ts](../../web/src/layout/text.ts). The server can only estimate.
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

### The explanation for the model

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

#### Declared schema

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

### Implementation steps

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
   [container_fragments.rs](../../infumap/src/web/routes/command/workspace_tools/container_fragments.rs):
   - each column's slot on the Columns line of a table read on its own;
   - how children are ordered, in container headings;
   - estimated note heights on spatial pages, in a function step 4 reuses, with the legend line updated. The
     estimate is in [geometry.rs](../../infumap/src/web/routes/command/workspace_tools/geometry.rs); composites add up their
     members, and files and other one-line items are `~1`.

   Unit tests beside the existing ones. Compare the estimates with rendered heights on a few real pages before
   relying on them.
2. **Block links (read change 1).** Done 2026-12-07. `blockLinks` in the `infumap_get_fragment` spec and its
   execution. Links on document blocks, on tables on document pages and on their rows. Fragment boundaries computed
   without the links.
   - Test: the same page gives the same fragment ordinals with and without links.
3. **Specs and shape validation.** Done 2026-12-07, in
   [add/spec.rs](../../infumap/src/web/routes/command/workspace_tools/add/spec.rs). A new module, `chat/add/`, so `chat/mod.rs`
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
4. **Resolution and building.** Done 2026-12-07, in [add/plan.rs](../../infumap/src/web/routes/command/workspace_tools/add/plan.rs):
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
5. **Writing.** Done 2026-12-07, in [add/write.rs](../../infumap/src/web/routes/command/workspace_tools/add/write.rs):
   `execute(&mut guard, grant, call)` plans and writes under the lock the caller holds, and returns `Done` (the plan
   and what to index) or the problems, having written nothing. No sync ack: no client sent the write (step 6).
   - Removes the placeholders the plan replaces, then adds each item in the plan's order.
   - Container sync deltas, built after everything is written so attachment snapshots are complete, using
     add-item's helpers in [command/mod.rs](../../infumap/src/web/routes/command/mod.rs) as they are: they take the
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
     - `infumap_write` in [query_configuration.rs](../../infumap/src/query_configuration.rs). Normalizing drops it
       without `infumap_data`, and it is reserved as a tool server id.
     - `infumap_add` is offered only in chat mode, never in research runs, and only with `infumap_data`.
     - The write section of the system prompt is [add/explanation.md](../../infumap/src/web/routes/command/workspace_tools/add/explanation.md),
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

[Evaluation and steps 7–8](../todo/ai_writes.md#evaluation)

## Changing existing items

> Proposed, not implemented. Written 2026-12-07. Builds on [the add experiment](#the-add-experiment) (the add tool), and
> reuses its destinations, item specs, problems and results.

The aim is the general tool we will want in the end, not a first slice: **every change a user can make to an
existing item in the UI, in the add tool's terms.** That means field changes, sizes and positions, moves (into
another container, reordering, attaching and detaching), deleting (to the trash), the type conversions the UI
offers, and table column changes that move cells.

### The tool: `infumap_update`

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

#### Which item a link means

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

### Fields

#### From the add specs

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

#### Fields add doesn't take yet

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

#### Type conversions

Only the conversions the UI offers, through the server's existing convert commands:

- a table-layout page ↔ a table: `"convertTo": "table"` on the page, `"convertTo": "page"` on the table;
- a document page ↔ a composite: `"convertTo": "composite"` on the page, `"convertTo": "page"` on the composite.

A change can convert and set fields together; `set` is checked against the new type, after the conversion.

The same restrictions apply as in the UI: not the home, trash, dock or Queries pages, only an ordinary child of an
owned page. Anything else (a note into a page, say) is an add and a trash, which the explanation says.

#### Table columns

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

### Moves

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

### Trash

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

### Authorization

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

### Results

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

### Errors

As add: every problem with its path, nothing written. Further codes:

- `protected`: a special page, or an item the UI wouldn't let the user change in that way.
- `unchanged`: no `set` field, `clear`, `moveTo`, `convertTo` or `trash` in a change. A change that sets a field to its current value
  is fine, and listed with an `undo` that sets it again.

Limits: 500 changes per call.

### Read changes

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

### The explanation for the model

The system prompt's write section splits into a shared part (how Infumap is organized, layouts, tables, links) and
one part per tool. Both tools come with the one capability, so the prompt grows; the update part should stay short by pointing at
add's sections for destinations and fields. Points it must make:

- Changes are partial: `set` only what changes.
- Moving, resizing or trashing what a page shows through a link uses the link item's own link.
- Trash, not delete; the user can restore.
- Columns: cells move with `from`; leaving a column out trashes its cells.
- Undo is a call with the `undo` changes, in reverse order.

### Chat wiring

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

### Add: text items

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

### Implementation steps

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

### Decided 2026-12-08

1. One capability, `infumap_write`, for both add and update.
2. The approval preview comes last (step 11); until then `always_ask` shows the raw call.
3. The text-edit conflict is accepted for now.
4. The object store is immutable: no changing the content of files, images or text items, only item fields.
5. Add moves to the narrower authorization rule (step 2).
6. Add makes text items, plain text and Markdown (step 4).
7. A chat that reads everything (Everything, or everything except a collection) writes only to attached pages;
   a collection or chosen items are written in scope as well (step 7).
