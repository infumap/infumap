# Named attachments and records

Design and implementation plan, revised 2026-12-13. Steps 1–8 are implemented. Tables and
table pages can display and edit named attachments. Existing tables stay positional until the
user explicitly names values or binds columns. Removing a bound column keeps its attachments.
See [rollout decisions](#rollout-decisions).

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
| Assign names from columns | Preview the mapping and conflicts, then explicitly label selected positional values. |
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
would make a page of generated ratings hard to scan. Try a small affordance for inspecting names
without displacing the most useful tiles. Show a value's name on focus or hover as well.

Use one attachments popup with two entry points.

- The toolbar or strip opens all attachments in order, including unnamed ones. This must work even on
  an item with no attachments. Show the name and the usual line-item rendering side by side. Let the
  user name, rename or clear a field, add a note, reorder values and drag a value out.
- A row's `▸N` opens the same popup in attachment order, initially filtered to values outside its
  visible columns. The same editing and dragging controls apply. **Show all** reveals every accessible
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

1. **Existing tables stay positional.** Do not infer names from headings or migrate data. A named
   attachment in an unbound table appears under `▸N`. Explicitly binding a column selects matching
   names. Assigning names to existing values is a separate action.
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
   even on an empty holder. The strip keeps the individual tiles and shows field names on hover or
   keyboard focus. A row's [▸N](web/src/components/items/HiddenAttachmentsMarker.tsx) opens the
   same popup filtered to the values outside that view's visible columns. **Show all** includes
   both named and unnamed attachments in stored order. Placeholders stay out of both lists.

   The popup uses the existing line renderer. Select a field to name, rename or clear it, or add
   a note. [Changes](web/src/input/attachments.ts) check for name conflicts and preview the effect
   on loaded tables. Naming or moving an unnamed value leaves a gap when needed to keep later
   values in place. Creating that gap and updating the attachment are separate server calls.
   The arrows reorder attachments. Drag the handle onto a page to move the item out, clearing its
   name, or onto another attachment strip to keep its name.
6. **Implement placement and column editing.** Implemented 2026-12-13.
   The [column menu](web/src/components/overlay/TableColumnContextMenu.tsx) can insert a field,
   bind or unbind an existing column, move a bound column and edit captions independently.
   The toolbar tag edits the focused attachment’s own field. Renaming and clearing support editor
   undo. Drag moves still have no general undo.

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
9. **Roll out without automatic migration.** For an explicit “Assign names from columns” action,
   preview assignments and conflicts, leave linked and unauthorized targets untouched and make
   interrupted work resumable. **Outcome** — Account for every original value and every affected
   recipe after conversion, restart and a second view syncing.
10. **Use it before extending it.** Start with the reading moved between tables, a page of reports
    processed by one recipe, and contacts with a photo and several fields. Check what a small model
    actually reads and writes, especially when headings differ from fields. Keep contacts this way
    for a while. Only revisit templates if a custom layout is genuinely missed.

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
- Keep tables independent of templates. A caption change is local. Renaming a stored field across
  records in many places would need a way to find every affected record and handle conflicts.
- Defer miniatures, tables derived from templates, propagation of renames across records and title
  binding until a record can be edited in place and read without its template.
