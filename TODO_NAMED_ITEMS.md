# Named attachments and records

## Simplify tables

Plan for 2026-12-13. The [first eight steps](#implementation-steps) introduced mixed tables.
This plan replaces the earlier decision to leave old tables positional. **Convert
existing tables and the attachments that currently fill their cells.** Do this once during
migration. Opening a table or moving a row into it must never infer names again.

An item has attachments. A named attachment is a field. A table chooses which fields to show.

```text
Company                 Country     Rating
Toyota         [PDF]    Japan       ★★★★       ▸1
```

The PDF is unnamed. Toyota also has a Summary field. Adding a Summary column reveals the
existing value and removes `▸1`. Removing that column brings the indicator back. Neither action
writes to Toyota, including when Toyota is shown through a link.

| Part of the row | What it shows |
|---|---|
| First column | The row item with its own editable heading. Unnamed attachments sit at the right of this cell in calendar order. |
| Every subsequent column | The field named by its heading. A missing field leaves an empty cell. |
| `▸N` at the row's right edge | Accessible named values without a visible column, including values hidden by the current width. |

### 1. Define one name per column

Implemented 2026-12-13. Fresh item logs use v45. Startup refuses older item
logs until the matching client and server ship in step 10. The [legacy decoder and row mapping](infusdk/src/item/legacy_table.rs)
retain the old semantics for migration. If a heading matches both the row and a field, the name
selects the field. Use column 0 to address the row.

- In the [SDK](infusdk/src/item/mod.rs) and [web client](web/src/items/base/tabular-item.ts),
  use a single column `name` with width and alignment. Column 0 names the row heading. Each
  later name selects an attachment. Keep `field` on the attachment. Remove the independent
  caption and optional binding from the live column model.
- Trim field names, preserve spelling and match ignoring ASCII case as today. Require a nonempty
  unique field name across all attachment columns, including hidden ones. Column 0 does not
  reserve a field. Address it explicitly when its heading also names a field. Keep the existing
  one-value-per-field rule on each holder.
- Keep the old column decoder and [row mapping](#row-mapping-examples) available to log
  migration before changing [JSON decoding](infusdk/src/util/json.rs). Older migrations,
  including v43 → v44, must still read the old meaning of a column without `field`.
  Coordinate the storage, server and client changes in one release.

### 2. Reconstruct the old cells before changing any data

Implemented 2026-12-13. The [v44 snapshot](infumap/src/storage/db/item_db/legacy_tables.rs)
is available through [`infumap migrate --preview`](docs/cli.md#migrate). The snapshot keeps
each table's original proposals alongside the account-wide resolution from step 3.
The preview makes no changes. Step 5 uses the same plan for manual conversion.

Build a whole-account conversion in [item_db.rs](infumap/src/storage/db/item_db.rs). Use the same
planner for a read-only preview and the actual migration. A single log record cannot tell us
which value belonged to which column.

1. Replay the old log to its final state. Index tables, pages with table settings, direct rows,
   linked rows, holders, attachments and work inputs. Include restorable tables in trash and
   tables inside work answers. Distinguish a page currently in table layout from a page that
   only retains column settings from an earlier layout.
2. For every active table layout, resolve **all configured columns**, even hidden ones, against
   the original attachments ordered by `ordering` then ID. Use the old resolver for each
   row placement. Record the table, column index, old caption, binding, row, holder and
   occupying attachment ID or empty slot. Keep links and work items as cell placements. Their
   targets and answers do not own the field.
3. Keep existing field names. A column captioned Strength bound to Financial strength becomes
   Financial strength. For a positional column propose its trimmed heading. Only propose a
   field for the real attachment occupying that slot. Old placeholders consume a slot but
   never become values. Extras contribute no name proposal from this table. Never infer
   from a row's title.

For example, the old columns are Company, Country, Stars (bound to Rating), Website and
Summary (hidden). The stored order is `Japan, Rating=★★★★, gap, Profitable, PDF`. The new
fields are Country=Japan, Rating=★★★★ and Summary=Profitable. Website stays empty, Summary
appears under `▸1` and the PDF appears beside the company. Assigning names by array index or
considering only visible columns would corrupt this row.

### 3. Resolve names across the account

Implemented 2026-12-13. The [planner](infumap/src/storage/db/item_db/legacy_tables/resolve.rs)
adds resolved columns, new field assignments, review findings and placement changes to the
preview. When agreeing links differ only in ASCII case and no direct proposal exists, the
lowest table ID supplies the spelling.

Apply these rules to the snapshot, before writing any changes. Processing tables in a different
order must produce the same result.

1. **Reserve existing bindings first.** Keep meaningful positional headings where possible.
   Keep defaults such as `col 2` and report them for review. Give blanks a name based on their
   column number. Resolve collisions in column order with suffixes such as `Cost (2)`,
   `Cost (3)`. Reserve actual headings before generating names so a later real `Cost (2)`
   survives. Report blank, repeated and adjusted names with their old and new spelling.
2. **Check the entire column.** If a holder already has a named Cost outside a positional Cost
   column, using Cost would either displace the old cell or fill an old gap with unrelated data.
   Keep the existing field. Choose a free name for that positional column across the table and
   report the collision. Never generate a different heading for each row.
3. **Prefer the holder's own table.** For each unnamed attachment, use its direct table's
   proposal first. Where it supplies none, use a name only if the same owner's linked views
   proposing a name agree. Deduplicate repeated links. If linked views disagree with the direct
   table, keep the direct assignment and report the other views. If they disagree with one
   another and there is no direct assignment, leave the value unnamed and report it. Never
   write through a foreign, remote or unresolved link.
4. **Check both directions.** One attachment can receive only one name and one holder can have
   only one value per normalized name. Reject conflicting inferences together at equal priority.
   Re-resolve every view, including previously empty cells. Report any changed placements,
   including a field newly shown in another table. Keep every displaced value accessible
   inline or through the popup. Never duplicate an item to satisfy two views.

For pages currently using another layout, convert retained attachment columns and flag
them for review. Never infer names from those settings alone. The current children may
have arrived after the layout changed.

### 4. Identify broken recipes and old calls

Implemented 2026-12-13. The preview includes [work repairs](infumap/src/storage/db/item_db/legacy_tables/repairs.rs)
and [stored calls](infumap/src/storage/db/item_db/legacy_tables/calls.rs). A legacy selector
or conflicting fixed schema is itself a durable repair marker. The work dialog shows it
and the runner refuses it, including through inheritance. Column edits no longer rewrite
selectors. A valid field input that gains a source stays valid.

Step 5 applies the planned work updates alongside the field assignments. They keep
the last answer and read history, set `workSourcesChanged` for affected results, and stop
affected pending runs with a retryable failure so startup cannot resume them. The preview
only computes these updates. The [version 2 check](infumap/src/ai/write_contract.rs) also
applies to submitted calls that could never appear in a saved log.

Make a clean break in the chat and recipe interfaces. Provide a repair list instead of
interpreting old instructions against new names.

- Inspect [saved work inputs](infusdk/src/item/work.rs), inherited recipes, overrides, pending
  runs and fixed table-answer schemas. Identify uses of the old `cell` and `column`
  selectors, renamed captions, conflicting columns and changed source placements. Preserve
  valid field inputs. Include the recipe that owns an affected input and the instances using it.
- Preserve the original selector, work ID, last answer and run history. Mark affected inputs
  as needing repair, surface them in the work dialog and block dependent runs until repaired.
  Suggest `attached` for the row itself, `field` for a sibling and `children` with `field` for
  an aggregate where appropriate. Following a view and reading a field can yield different
  sources. Never silently rewrite shared recipes or mark a changed answer current.
- Flag identifiable old calls in stored chat instructions, queued writes and undo data. Keep
  transcripts readable. Reject obsolete requests before any write, with the offending path
  and a new example. A call outside the stored data can only be diagnosed when submitted.
  Distinguish old and new request versions wherever identical JSON would change meaning,
  especially unnamed attachments supplied on a row. Require stale clients to reload.

### 5. Build the migration and recovery path

Implemented 2026-12-13 for [manual upgrades on copies](docs/cli.md#migrate).
The [candidate writer](infumap/src/storage/db/item_db/legacy_tables/candidate.rs) compacts
v45 to one entry per surviving item and verifies the replay against the plan. The CLI
retains the full v44 history and a private review report. Automatic upgrades remain
disabled until step 10. Develop against copies until the readers, writers and client ship.

- Add the next item-log migration (currently v44 → v45) to the existing
  [migration dispatch](infumap/src/storage/maintenance/migration.rs) used by server startup
  and the CLI. Expose the preview before upgrade. Report account totals and provide an
  owner-scoped list of table, row, column, holder, attachment and recipe IDs needing review,
  with reasons and suggested repairs. Keep private cell contents out of server logs.
- Write a separate candidate from the resolved snapshot. Ensure every record replayed by the
  new decoder is valid, including historical column updates. Simply appending final updates
  to records the new decoder cannot read would break replay. Preserve IDs, relationships,
  ordering, widths, alignment, visibility, sorts, links, runs and container versions. Advance
  the sync epoch so cached rows are refreshed. Retire obsolete table gaps only after mapping
  them and checking for references. Leave unrelated placeholder uses alone.
- Replay the candidate before installation. Compare old and new occupying IDs by row and
  column, including empty and hidden cells. Account for every real attachment, compare
  references and require an explanation in the report for each change in placement. Stop
  installation on unexplained differences, duplicate fields or missing items.
- Use the [existing backup and replacement process](infumap/src/storage/maintenance/mod.rs).
  Retain the original log and report. A retry must skip a completed conversion. Restore the
  original log with the matching server version if rollback is needed.

### 6. Simplify row resolution and all table readers

Implemented 2026-12-13. The live resolvers return configured cells, ordered unnamed
attachments in `inline` and named values outside visible columns in `overflow`. Only
the [legacy reader](infusdk/src/item/legacy_table.rs) reconstructs positional cells.
Full listings include hidden fields once. Document Markdown keeps the visible headings
and includes unnamed values beside the row.

- Replace the live [Rust](infusdk/src/item/table_row.rs) and
  [TypeScript](web/src/items/base/table-row.ts) positional branches with the same three
  outputs. Resolve named cells for all configured fields, collect ordered unnamed attachments
  and collect named values outside the visible columns. Empty cells need only a field name.
  Remove gap counts, placeholder replacement and synthetic columns beyond the table.
- Use this mapping for table items and table pages, including linked rows, sorting, wrapping,
  selection, copying, search, Markdown, chat and work inputs. Resolve the placement before
  following a cell link or displaying a work answer. Preserve access checks. Full listings
  include each value once, even when they explicitly include hidden columns.
- Update column serialization, hashes, sync invalidation, copy and page ↔ table conversion
  together. Keep layout changes local to the view. Moving a row between tables preserves
  named and unnamed attachments without reinterpreting their order.

### 7. Draw the unnamed attachments in the first cell

Implemented 2026-12-13. Table items and table pages share the first-cell strip,
filtered overflow controls and drop handling. The strip reserves one block for
the icon, two for the title and space for any trailing controls before fitting
whole tiles. Dropping onto it clears the field after previewing the change.

- Reuse the [calendar strip](web/src/layout/arrange/page_calendar.ts) in the
  [shared table layout](web/src/layout/arrange/table.ts), filtered to unnamed row attachments.
  Lay tiles out from the right, sized to one line even on wrapped rows. Reserve space for
  the row icon, indentation and readable title text before allocating tiles. Use the same
  available width for wrapping, editing, selection and hit testing.
- Keep the strip's `◂` for unnamed items that do not fit. Keep the row's
  [`▸N`](web/src/components/items/HiddenAttachmentsMarker.tsx) exclusively for named values
  outside visible columns. Reserve room for both in a one-column table. Both open the
  [attachments popup](web/src/components/overlay/AttachmentsPopup.tsx) with the corresponding
  filter and **Show all**. The toolbar paperclip always opens all accessible values.
- Support opening, dragging, reordering and dropping on the strip. An unnamed drop there
  stays unnamed. Preview any change that clears or replaces a name. Keep attachments of a
  cell's own item distinct from attachments of the row. Other layouts keep their existing
  attachment presentation.

### 8. Simplify editing and every table creator

Implemented 2026-12-13. Change field previews the effect on loaded rows and edits
only the view. Rename field checks direct rows on the server, with an opt-in for
same-owner links. It rechecks the preview before atomically replacing the account's
item log with a copy containing the rename. Other views and recipe definitions stay
unchanged. Spreadsheet paste uses configured columns, including hidden ones, leaves
empty cells unoccupied and rejects extra values before adding any rows.

- Replace **Bind**, **Unbind** and **Edit caption** after column 0 in the
  [column menu](web/src/components/overlay/TableColumnContextMenu.tsx) with **Add field**
  and **Change field**. Offer existing names from the rows and allow typing a new one.
  Make the [column stepper](web/src/components/toolbar/Toolbar_TableColumnsPopup.tsx)
  reveal hidden columns first and request a name for each genuinely new column.
- **Change field** selects another field for this view. Preview how many values will disappear
  from the column and how many will appear. Moving, hiding or removing a column changes no
  attachments. Remap the sort when columns move. Keep column 0 fixed and its heading editable.
- **Rename field** changes data. Keep single-item rename and clear in the popup. For a table-wide
  rename, show the proposed scope, conflicts, links, other affected views and recipe references.
  Preflight every holder on the server, deduplicate targets and require explicit scope for linked
  targets. Rename the selected column with its values, leave other views unchanged and
  provide recovery for partial writes before exposing bulk rename. Never silently change
  a shared recipe. Clearing a name returns the value to the strip without creating a gap.
- Route typing, Tab, paste, drops, file placement, copies and undo through
  [field placement](web/src/input/table_cell.ts). An empty field takes the column name.
  Refuse overwrites. A blank note or unanswered work still occupies its field. Remove the
  old logic that inserts gaps or shifts later values.
- Update [Markdown import and virtual tables](web/src/items/text-document.ts),
  [generated table answers](infumap/src/web/routes/command/work_items/answer.rs), clipboard
  creation and chat builders. Map each supplied cell to its header before omitting gaps.
  Preserve the difference between an absent cell and an intentionally created blank item.
  Use the same name rules for generated and imported headings.

### 9. Make fields the ordinary chat and work interface

Implemented 2026-12-13. Chat creation accepts heading strings and optional settings
objects. Updates and undo track retained columns by `from`. Attachment moves use
field names and restore strip order with a sibling link. Apply requires an output
field. Fill like uses the source field or asks where unnamed work should write its
copies. Both preview occupied fields, skipped links and outputs outside the view.
See [Tables and work items](docs/chats.md#tables-and-work-items).

```json
{
  "type": "table",
  "title": "Companies",
  "columns": ["Company", "Country", "Summary", "Rating"],
  "items": [
    {
      "type": "note",
      "text": "Toyota",
      "attachments": [
        {"field": "Country", "type": "note", "text": "Japan"},
        {"field": "Rating", "type": "rating", "value": 4}
      ]
    }
  ]
}
```

- Accept column strings in [add](infumap/src/web/routes/command/chat/fields.rs). Allow an
  object with one name for width or alignment. Keep column order and identity explicit in
  [updates](infumap/src/web/routes/command/chat/update/plan/columns.rs) and undo. Remove
  caption-only updates, positional cell movement, null gaps and index-based cell insertion.
- Use `field` for add, move, apply and [Fill like](infumap/src/web/routes/command/work_items/fill.rs).
  Ordinary attachments can still be unnamed. Require an output field for recipe application.
  For unnamed work, ask for a destination field before filling. Allow a field absent from
  the view and make that consequence clear in the preview. Skip occupied values and linked
  rows in bulk. Preserve names on detach.
- Keep the work dialog, input resolution, coverage and staleness consistent. Prefer
  `{"field":"Evidence"}` and `{"children":"infumap://<reports>","field":"Summary"}`.
  Step 4 retired `cell` and `column` inputs and their automatic remapping. Keep field
  reads independent of column visibility, order and removal.
- Update read-only and writing prompts, tool schemas, examples, previews, error messages and
  user documentation. Use the same Companies example throughout. Remove obsolete live code
  once all callers use fields. Keep the old resolver isolated to migration.

### 10. Review the result before rollout

Compare the preview and installed report on a copy of real data. Inspect the flagged tables
and recipes, then follow a reading through two differently ordered tables and a spatial page.
Check a narrow one-column table, a linked report shown in several views, a sparse imported
table and a generated table after detach. Confirm that removing and restoring a column reveals
the same item IDs, and that an old call cannot silently write to a different destination.
Enable the startup migration with the matching server and client release. Make the review
report and the repair actions available to the owner after upgrade.
Revisit records and templates only after using the simpler model for contacts and reports.

## Earlier implementation and rationale

The following sections describe the mixed model implemented in steps 1–8. Keep its mapping
examples as the specification for reading old data. The [simplification plan](#simplify-tables)
supersedes the earlier proposals wherever they differ.

<details>
<summary>Original design, rollout decisions and completed steps 1–8</summary>

**Build named attachments first.** Keep the current item, child and attachment relationships. A cell is
a place in a table where an item appears. It needs no stored identity of its own. Defer records and
templates until experience with named attachments gives us a reason to build them.

## Why this is worth doing now

In a positional table an attachment’s position determines both where it appears and what it means. A reading
with values `128`, `82` and `64` makes sense under the headings H, L and Pulse. Move the row onto a
spatial page and those labels disappear. Drop it into a table with the last two headings swapped and
the reading looks plausible but says something different. Matching headers at drop time would miss a
row that passed through a spatial page.

Work items give us three more reasons to keep the meaning with the attachment.

- **Portable recipes.** A recipe reading the Evidence field on its holder works on a PDF on a
  spatial page and on the same PDF in a table. The column caption can change independently.
- **Durable results.** After detaching a generated rating, the name Financial strength still explains
  the stars. [Applying a recipe](infumap/src/web/routes/command/work_items/fill.rs) to a named field
  skips any existing value, including a hand-edited one. Applying without a field outside a table
  only checks for an existing work item, so a detached answer can be duplicated.
- **Combining answers.** A summary can read one field across a container's children without requiring a
  table, counting columns or reading every attachment into the chat.

For smaller models, eliminate the calculation between attachment 0, column 1 and the second visible
column. The model should be able to copy the field name it just read into the next operation. We can
improve column addressing in today's tables independently of storing field names.

Names alone don't make queries such as “every document expiring this year” complete. Finding every
candidate, interpreting dates and reporting missing values are separate problems. Leave typed fields,
formulas, relation integrity, a query language and additional saved views out of this work.

## How it should look

One report belongs to a page. Its three attachments are ordinary items.

```text
Annual report.pdf
  Published           2025-03-15                         note
  Summary             Revenue increased by 12%.          work item showing a note
  Financial strength  ★★★★                               rating
```

A table of links to the reports might show just two of those fields.

| Document | Strength | Summary | |
|---|---|---|---:|
| Annual report.pdf | ★★★★ | Revenue increased by 12%. | ▸1 |

Here Strength is the heading for Financial strength. Clicking `▸1` opens the attachments popup
showing only Published. Another table can show Published in the second column, immediately after
the PDF. Detaching the summary keeps its name, location, work item's link and visible text. The user
can now edit that note. Applying a recipe to the empty Summary fields leaves it alone.

The same rule covers the reading above. A note titled `2026-10-30 08:15` has attachments H = 128,
L = 82 and Pulse = 64. In a table headed Date, H, Pulse, L it reads `2026-10-30 08:15 | 128 | 64 | 82`.
Outside the table all three labels remain visible in the attachments popup.

## Proposed rules

### Field names and identity

- Store an optional string on an attachment describing its role on its parent. Keep the item's own
  title, type, ID and ordering. A link used as an attachment owns its field name. Its target is unchanged.
- The first column shows the row item itself. The row item has no field name. Its column heading is
  a caption. Only subsequent columns can bind to attachment fields.
- Use plain strings so independently created items and tables can agree on a name. Trim whitespace,
  preserve the entered spelling for display, and treat an empty name as unnamed. Matching ignores ASCII
  case, as in [same-row inputs](infumap/src/web/routes/command/work_items/inputs.rs).
- Allow many unnamed attachments and at most one value per normalized field name on a parent. Reject a
  conflicting add, rename, copy or move before changing either parent. Suggest choosing another name or
  putting several values in a composite or page. Never silently pick a winner on a collision.
- A missing field has no item. A blank note, an unrun work item, a failed work item or a work item that
  found nothing relevant still occupies its field. Positional placeholders reserve gaps only among
  unnamed attachments.
- The field name belongs to the attachment relationship. Moving the holder keeps all its field names.
  Moving a value to another holder as an attachment keeps its name unless the user explicitly chooses
  another field. Moving the value out as a child clears its name. Show the effect before a drag clears or
  replaces a name, since drag moves have no general undo.

### Tables and other views

A column has a heading and an optional field binding. In the usual creation flow the user supplies one
name and the heading displays that name. Let the user choose a different caption when needed. A heading alone
cannot tell us whether an existing column is bound. Old defaults like `col 2` can repeat.

1. Show the row item in the first column.
2. Resolve each bound column by its field name. A missing field leaves that position empty. Reject two
   columns binding to the same field in one table.
3. Fill positional columns from unnamed attachments in order, retaining placeholder gaps. Count hidden
   columns when determining positions so hiding one cannot shift values into a different heading.
4. At the right edge of each row, keep the existing right-pointing triangle, add a count and make
   the whole indicator clickable. For example, `▸3` means three more attachments are available in
   this view. Count accessible named and unnamed attachments outside the visible columns, excluding
   placeholders. Hide the indicator when the count is zero. A named value never falls back to a
   positional column.

Displaying, sorting, linking or changing the layout never writes names onto items. Use the same mapping for
table items, pages with the table layout, linked rows, chat and work inputs. A link can show its target's
fields without granting permission to change the target. Do not let bulk operations write through linked
rows implicitly.

| Action | Proposed result |
|---|---|
| Type in an empty bound cell, or drop a value directly there | Create or move the attachment into that field. Refuse an occupied destination. |
| Drop an entire row into a table | Keep its names and unnamed values. Show unmatched attachments through `▸N`. |
| Reorder bound columns or change a caption | Change only the view. A recipe continues reading the same field. |
| Change a column's binding | Show a different field. Leave values under their existing names. |
| Rename a field on an item | Change the stored name. Show affected bindings and recipe inputs where known. |
| Remove a bound column | Keep the values under `▸N` and mark whole-column inputs deleted. |

In a mixed table, naming a positional value can shift every unnamed value after it. Preserve the vacated
slot with a placeholder where necessary. When clearing a name, show where the newly unnamed value will
land.

Separate caption edits from field renames in the toolbar and chat. A recipe can serve many tables, so
renaming one item's field must never silently rewrite the shared recipe. Surface unresolved inputs.
Defer bulk field rename until its scope, conflict handling and recovery are defined.

### Row mapping examples

The [Rust](infusdk/src/item/table_row.rs) and [TypeScript](web/src/items/base/table-row.ts) resolvers
use the same rules. Pass the row placement ID, the holder ID, all column bindings, the number of
visible columns including column 0, and the holder's attachments sorted by `ordering` then ID.
The visible columns form a prefix. A narrow view can show fewer columns than the table specifies.

Suppose link **L** displays report **R**. R holds these attachments in order.

| ID | Field | Item |
|---|---|---|
| A | unnamed | Note |
| W | Summary | Work item displaying answer X |
| P | unnamed | Placeholder |
| D | Published | Link displaying target Y |
| B | unnamed | Rating |
| C | Source | Note |

Below, `Row` marks the unbound first column and `–` means a positional attachment column. The first
table shows R through L. The second shows R directly. Leftovers always follow attachment order.

| Bindings | Visible count | Resolved columns, including hidden ones | Leftovers |
|---|---:|---|---|
| Row, Summary, –, –, Published, – | 4 | L, W, A, replace P, D, B | D, B, C |
| Row, Published, Summary, Review, – | 5 | R, D, W, create Review, A | B, C |
| Row, –, –, –, –, Summary, – | 6 | L, A, replace P, B, append with 0 gaps, W, append with 1 gap | D, C |
| Row, – | 2 | L, A | W, D, B, C |

- X and Y are display content. W and D occupy the columns, even if W has no answer or Y cannot
  be opened. Keep inaccessible placements in the mapping so they reserve their positions. Check
  access before showing values, IDs or counts. A mapping grants no permission to write through L.
- Replacing P reuses its ordering. In the third view, writing column 6 first requires appending one
  placeholder for column 4 before the new item. Creating Review requires no placeholders.
- For an edit preview, start with unnamed A, B and columns Row, –, –, Summary. Naming A Summary
  and leaving a placeholder in its old slot gives Row, empty, B, A. Clearing the name while keeping
  that placeholder immediately before A gives Row, empty, A, empty with B in leftovers. Show that
  shift before accepting it.
- Trim Unicode `White_Space` at both ends. A blank name is unnamed. `" Summary "` and `"SUMMARY"`
  match. `École` and `ÉCOLE` match, while `école` is distinct. U+0085 trims and U+FEFF stays.
- Reject duplicate normalized bindings even in hidden columns, duplicate fields even if unbound,
  a binding on column 0 and a named placeholder. Repeated captions alone are harmless.

### Attachment strip and popup

Keep the attachment strip useful at a glance. A rating, generated answer or running indicator should
remain visible wherever it fits. The earlier proposal hid all named values behind one marker. That
would make a page of generated ratings hard to scan. Keep tag buttons off the small tiles.
To edit an attachment’s field name, select its parent and open the toolbar paperclip.

Use one attachments popup with two entry points.

- The toolbar or strip opens all attachments in order, including unnamed ones. This must work even on
  an item with no attachments. Show the name and the usual line-item rendering side by side. Let the
  user name, rename or clear a field and open a value in a new tab.
- A row's `▸N` opens the same popup in attachment order, initially filtered to values outside its
  visible columns. The same field controls apply. **Show all** reveals every accessible
  attachment. Naming a value after an empty bound column makes it appear in that column.

Reuse the table's interaction and rendering where practical. The popup is a view of actual attachments.
Opening it must never reparent them or create a stored table.

## Chat and work items

These model-facing examples use the same field names on a page, in a table and in a recipe.

| Intent | Example |
|---|---|
| Attach a value to a particular item | `{"at":{"attachTo":"infumap://<report>","field":"Published"},"items":[{"type":"note","text":"2025-03-15"}]}` inside `additions` |
| Read the work item's holder | `{"attached":true}` |
| Read a sibling field on that holder | `{"field":"Evidence"}` |
| Read one field across the direct children of a container | `{"children":"infumap://<reports>","field":"Summary"}` |
| Apply a recipe to one item first | `{"action":"apply","recipe":"infumap://<recipe>","items":["infumap://<report>"],"field":"Summary","run":true}` |
| Fill missing values across the container | `{"action":"apply","recipe":"infumap://<recipe>","container":"infumap://<reports>","field":"Summary","run":true}` |

- Return the actual field names in reads of a row, search hits and tables. If a caption differs, show
  both, for example `Strength (field "Financial strength")`. A visible empty cell, an occupied field
  without an answer and an inaccessible value need distinct handling without revealing protected data.
- A field input is relative to the holder of the work item. A recipe attached to a table describes the
  inputs of its instances. The recipe's own title and where it is attached do not determine the output
  field. The caller specifies the destination field explicitly.
- Apply only to eligible holders with an empty destination. Report created, occupied and skipped counts
  with reasons and usable links for follow-up. Preserve existing access checks for recipes, sources,
  links and destinations. A chat must never use an aggregate to bypass source access.
- Keep the field on the work item through reruns and transfer it to the ordinary replacement on detach.
  The generated answer inside the work item has no independent field on the holder. Re-evaluate dependent
  work when a field appears, disappears, changes name or changes value. A caption edit alone should not
  invalidate a field input.
- For aggregation, identify source items and report coverage, including missing fields, irrelevant
  results and previous answers retained after failed runs. A required sibling field that is missing or
  refers to the work item itself should fail with a useful error. An inaccessible required input must
  still fail the run.
- Keep positional column selection available for operations that genuinely concern the table view.
  Today's `cell` looks up a heading, including the row item's heading, and `column` follows a specific
  table's cells through structural edits. Field inputs are separate. Existing calls and saved references
  retain their meanings.

### Short explanation for the model

> A container holds child items. An item can also have attachments. A named attachment is a field on
> that item, such as Published, Summary or Rating.
>
> A table shows each child as a row. The first column shows the row item. A column bound to Summary
> shows the row item's Summary attachment. Other views can show different fields of the same item.
> A positional column shows an unnamed attachment in order.
>
> To add a row, add a child. To fill a named field, attach a value to the row item using the field name
> from the read. A work item can occupy a field and display its answer there. Detaching keeps that
> value in the field as an ordinary editable item.

Give this explanation to read-only chats too, omitting write instructions where appropriate. Keep a
worked example of creating a recipe, trying one report, reading the answer and filling the remaining
empty fields in the writing guidance.

## Rollout decisions

1. **Existing tables stayed positional in the original rollout.** This decision is superseded
   by the [conversion plan](#simplify-tables). Users could name individual attachments and
   bind columns without changing existing values.
2. **Removing a bound column keeps all values.** The menu and chat remove only the column. The
   values remain on their holders, including linked targets. Whole-column inputs become deleted
   references. Chat undo restores the binding and caption. Users must reselect deleted inputs.
   Reducing the visible count only hides columns and retains their bindings and inputs.

## Implementation steps

1. **Make today's table addresses unambiguous.** Implemented 2026-12-12. Chat add, move, apply,
   sort and whole-column work inputs share [column lookup](infumap/src/web/routes/command/chat/column.rs).
   Copy a unique heading from a table read or use its zero-based column number. For example,
   `{"attachTo":"infumap://<row>","column":"Summary"}` fills one empty cell and
   `{"table":"infumap://<table>","column":"Summary"}` reads that column. Previews identify the
   resolved column. Whole-column inputs still store the number and follow the existing remapping rules.
   **Compatibility** — Numeric chat sorts now count from 0. Older chat prompts and undo instructions
   may still count from 1. Stored sorts are unchanged. Earlier attachment indices and whole-column
   calls with `column` as a link and `index` as a number remain accepted.
2. **Define the row mapping once.** Implemented 2026-12-12. See the shared
   [row mapping examples](#row-mapping-examples). The client uses the mapping for row rendering,
   the hidden attachments marker and Tab-to-create. The server uses it for document table Markdown,
   same-row work inputs and recipe placement, including fill-like. Step 4 covers the remaining readers.
3. **Carry names and bindings through storage.** Implemented 2026-12-12. The optional JSON property
   `field` names an [attachment](infusdk/src/item/mod.rs) or binds a [column](infusdk/src/util/json.rs).
   For example, `{"name":"Strength","field":"Financial strength","widthGr":240}` displays an
   attachment with `"field":"Financial strength"`. No heading is inferred as a binding. Full item
   saves replace the supplied state. A missing, null or blank field means unnamed or positional.
   An incremental log update omitting `field` leaves it unchanged. Clearing an attachment name writes
   `"field":null`. Column changes replace the column array.

   [ItemDb](infumap/src/storage/db/item_db.rs) checks names under the write lock, including planned
   siblings before a batch starts. A batch cannot take a name another item still holds, even if
   that item would give it up later in the batch. Replay and compaction retain the metadata.
   [Client items](web/src/items/base/item.ts) and [columns](web/src/items/base/tabular-item.ts)
   carry it through copy, sync and page ↔ table conversion. Moving an attachment to a child clears
   its name. Detach transfers the work item's field to its replacement.
4. **Use the mapping in every read path.** Implemented 2026-12-12.
   [Tables](web/src/layout/arrange/table.ts) and [table pages](web/src/layout/arrange/page_table.ts)
   use the mapping for layout, wrapped heights, navigation and copying. [Client sorting](web/src/store/ItemState.ts)
   and [server sorting, listings, search labels and Markdown](infumap/src/web/routes/command/chat/container_fragments.rs)
   resolve attachments in each view before following cell links or displaying work answers. Chat
   distinguishes the heading from the binding and labels fields outside their tables. Table Markdown
   uses the visible columns. Full listings include hidden columns and list unmatched values separately.

   **Saved recipes** — [Whole-column and table-children inputs](infumap/src/web/routes/command/work_items/inputs.rs)
   now include readable values shown through linked rows. This can change the next result. Reading a
   link grants no new access. Restricted runs fail if a selected input is inaccessible. Reading a view
   never assigns names or changes attachment order.
5. **Make fields visible and editable outside tables.** Implemented 2026-12-13.
   The toolbar paperclip opens the [attachments popup](web/src/components/overlay/AttachmentsPopup.tsx)
   even on an empty holder. The strip shows the individual tiles without tag buttons.
   A row's [▸N](web/src/components/items/HiddenAttachmentsMarker.tsx) opens the
   same popup filtered to the values outside that view's visible columns. **Show all** includes
   both named and unnamed attachments in stored order. Placeholders stay out of both lists.

   The popup uses the existing line renderer. Click a field to name, rename or clear it inline.
   Press Enter or leave the field to save. [Changes](web/src/input/attachments.ts) check for
   name conflicts. Naming an unnamed value leaves a gap when needed to keep later
   values in place. Creating that gap and updating the attachment are separate server calls.
6. **Implement placement and column editing.** Implemented 2026-12-13.
   The [column menu](web/src/components/overlay/TableColumnContextMenu.tsx) can insert a field,
   bind or unbind an existing column, move a bound column and edit captions independently.
   Renaming and clearing fields in the attachments popup support editor undo.
   Drag moves still have no general undo.

   [Cell placement](web/src/input/table_cell.ts) uses the displayed column for typing, Tab,
   file placement, moves and copies. An empty bound cell takes its binding. An empty positional
   cell takes an unnamed value. Occupied cells refuse placement. A single line pasted over a bound
   cell in the focused table fills it. Multi-line and positional table pastes still create rows.
   A named blank note occupies its field. Moving a row through a spatial page or converting between
   a page and table retains names. Drag hints announce field changes.

   [Chat column edits](infumap/src/web/routes/command/chat/update/plan/columns.rs) and the menu
   move only unnamed values for structural positional edits. They refuse bulk changes that would
   rewrite linked targets. Sorts and whole-column inputs follow column moves. Caption and binding
   edits leave the attachments alone. Chat add, move and undo resolve existing columns and can
   target a named attachment. Applying a recipe by column can fill an empty bound cell.
7. **Integrate work items.** Implemented 2026-12-13.
   The [SDK](infusdk/src/item/work.rs) and [work dialog](web/src/components/toolbar/Toolbar_WorkItemPopup.tsx)
   support `{"field":"Evidence"}` on the same holder and
   `{"children":"<container-id>","field":"Summary"}` across direct children. Existing `cell` and
   `column` references keep their meanings. [Column remapping](infumap/src/web/routes/command/work_items/columns.rs)
   leaves field references alone.

   [Input resolution](infumap/src/web/routes/command/work_items/inputs.rs) checks access to the holder,
   placement and linked content. A missing or self-referential sibling input blocks the run. Apply
   validates all proposed placements before writing. Aggregates include readable linked rows and report
   coverage by source, including missing fields, irrelevant results and earlier answers kept after
   failed runs. The dialog lets you inspect those sources.

   [Apply and Fill like](infumap/src/web/routes/command/work_items/fill.rs) can fill a field on a page
   or in a table without a matching column. Apply accepts a field with `itemIds` or `containerId`.
   Bulk placement skips links. Any existing value occupies the field, including blank notes and
   unanswered work. [Detach](infumap/src/web/routes/command/work_items/detach.rs) keeps the field and
   work item ID for individual and bulk replacements. Reapplying leaves edited results alone.

   [Staleness](infumap/src/web/routes/command/work_items/stale.rs) tracks field values and coverage
   independently of captions. Live notifications retain the existing limit of 200 work items per edit.
   The attachment editor warns about sibling inputs it can resolve from loaded recipes. A rename
   leaves the recipe unchanged.
8. **Complete the chat API.** Implemented 2026-12-13.
   [Add](infumap/src/web/routes/command/chat/add/spec.rs) accepts `field` inside `attachments`
   and on columns after column 0. For an existing holder use `at.attachTo` with `at.field`.
   Only unnamed values and null gaps advance through positional columns. Previews show bindings
   and inputs. Results identify each named value by its field and link.

   [Work](infumap/src/web/routes/command/chat/work.rs) accepts sibling and aggregate field inputs
   when adding work or editing a recipe. Apply takes `field` with `items` or `container`, including a
   table. Explicit targets require write access. Use the original holder's link for a linked row.
   Apply and fill report skipped counts, up to ten new work links and the remaining count. If queueing
   fails after creation, the result still identifies the new work.

   [Prompt assembly](infumap/src/web/routes/command/chat/mod.rs) explains rows and fields to read-only
   and writing chats. The [writing guidance](infumap/src/web/routes/command/chat/write_explanation.md)
   distinguishes captions and fields. The [worked example](infumap/src/web/routes/command/chat/work_explanation.md)
   creates a recipe, tries one report, reads the new work by link, fills missing summaries and combines them.

</details>

## Records and templates (deferred)

Contacts are the first candidate. Others include household documents with scans and expiry dates,
purchases with receipts and warranty information, and papers with authors, year and PDF. Tables
already work well for comparing companies across many rows. Records would earn their keep when people
want to open one item and see a particular arrangement of images, files and short fields.

If the contacts trial warrants it, proceed in three steps.

1. **Template.** Use a spatial page containing field items. Each defines a name, preferred type and
   position. Start with notes and images. Keep field names unique within a template.
2. **Record.** Reference the template and store values as named attachments. Draw each attachment in
   the matching field's bounds. A missing value leaves an empty field. Show unmatched values through `▸N`.
   A link can hold a relationship such as Employer pointing to a company. When the template is missing,
   trashed, inaccessible or too large to display, fall back to the attachments popup.
3. **Editing.** Typing or dropping into an empty field creates the attachment. Moving a value to another
   record preserves the field name unless a different destination is chosen. Separate editing the
   template from editing a record, and show how many records a template change affects.

Keep the first version small.

- Attachments hold attributes and children hold content. A record can appear as an ordinary table row.
  Avoid combining a template layout and a second canvas of children. A page held in a field can contain
  additional material.
- Start with a contact's headshot. The template needs to render the image well, allow replacement and
  handle an unexpected item type after a move. Field types guide creation. Render an existing value
  even when its type differs.
- Keep the record title as its identity. Revisit binding a template field to the title if contacts
  duplicate the person's name in a field.
- Keep tables independent of templates. Changing which field a column displays is local. Renaming a stored field across
  records in many places would need a way to find every affected record and handle conflicts.
- Defer miniatures, tables derived from templates, propagation of renames across records and title
  binding until a record can be edited in place and read without its template.
