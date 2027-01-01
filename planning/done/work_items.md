# Work items: work run in its own context, stored as items

See [open work](../todo/work_items.md) for the review follow-up, end-to-end checks and deferred features.
The [answer limit decision](#keep-the-current-answer-limits) follows the recipe implementation notes.

The v1 definition and step plan were agreed on 2026-12-10. Below them is the brainstorm from 2026-12-08, kept as
background. Where the two disagree, the v1 sections win. Builds on the chat write tools
([add](ai_writes.md#the-add-experiment), [update](ai_writes.md#changing-existing-items)).

## v1: what a work item is

A work item is a stored, re-runnable model request that produces one result. It's like a spreadsheet cell: the
item shows the result, and opening it shows the recipe, the inputs and the status.

### Fields

New `ItemType::Work`, stored as `"work"`. The fields are flat in JSON and grouped in Rust as `Item.work:
Option<WorkFields>` (`infusdk/rust/src/item/work.rs`). A work item also has a title, which may be empty: it's the name
shown for an archetype ("from Questions"). It is x-sizeable.

**Recipe fields**: each is optional, an unset one is inherited, and null in an update clears a field back to
inherited.

| Field | Type | Meaning |
|---|---|---|
| `archetypeId` | uid | Another work item to inherit unset fields from. It can't be the work item itself. |
| `instruction` | string | What to do. Must stand alone, because the request sees nothing else. |
| `workShape` | `{kind: "text" \| "list", allowIrrelevant: bool}` | The form of the answer. |
| `workInputs` | list of input references (below) | Overrides as a whole list, not entry by entry. |
| `workModel` | the chat model picker's selection id | The model that runs it. If unset all the way up the chain, the user's default chat model. |

**Run fields**: one object, `workRun`, written only by the server. A client's copy is replaced by the server's on
update, and removed on add, so a copied work item starts unrun. No `workRun` means it has never been queued.

| Field | Meaning |
|---|---|
| `status` | `queued` \| `running` \| `done` \| `irrelevant` \| `failed` |
| `result` | A string, or a list of strings. Required when `done`, absent when `irrelevant`. While a re-run is queued or running, or after it fails, the previous answer stays. |
| `error` | Why the last run failed. Only when `failed`. |
| `ranAt` | When the answer shown was produced. |
| `ranWith` | The inputs the run behind the answer shown read, in order: each with its id and a `stamp`, a hash of the fields its text is made of. |
| `recipe` | A hash of the effective recipe that run used (instruction, shape, inputs, model, wherever in the chain each came from). |

### Archetypes

- **Reading a field.** Look at the work item, then its archetype, then that archetype's archetype, and so on. The
  first one that has the field set wins.
- **Limits.** A cycle is refused when written. The chain is capped at 8 levels.
- **What isn't inherited.** The archetype's own run fields: its result, status and the rest.
- **The archetype is an ordinary work item.** It has its own inputs and its own result. One that is never meant to
  run is just an unrun work item.
- **Fill and shift-drag** point the new work item at the source's archetype if the source has one, and at the
  source itself if it doesn't. That stops accidental chains 600 levels deep.
- **A missing archetype is allowed.** Trashing or deleting one leaves the work items that inherit from it pointing
  at nothing, and they fail with "archetype missing" when run. This is the user's foot to shoot in v1.
- **Detach recipe** copies the effective recipe into the work item and clears `archetypeId`.

### Inputs

A list of references. Only what they resolve to goes into the request: no scope, no page context, nothing from the
surrounding tree.

| Reference | Resolves to |
|---|---|
| `{"attached": true}` | The item this work item is attached to. For a table cell, that's the row item. |
| `{"parent": true}` | The container this work item is a child of. |
| `{"item": "<id>"}` | That item. |
| `{"children": "<id>"}` | The container's children, in order, each with its attachments (table cells). |
| `{"column": "<tableId>", "index": n}` | The cell in column `n` of each row of that table. |

How a resolved item becomes text:

- It goes through the same Markdown the chat's reads produce: note text, extracted file text, a text item's text.
- A work item becomes its result.
- Work items that are unrun, failed or irrelevant are left out.
- The resolved text has to fit a budget (`work_item_input_tokens`, estimated at 4 characters per token). If it
  doesn't, the run fails with "inputs too large". In v1 the user splits the input, for example one table per year.

### Running

- **The request.**
  - System message: the instruction and the shape's rules.
  - User message: the inputs, in input order.
  - The answer comes back as a call to one tool, `answer`, whose parameter schema is the shape. The request sets
    `tool_choice: "required"`. The payload builder has no `response_format`, but it does have tools and
    `tool_choice`.
  - Nothing has sent `"required"` yet: chat only ever sends `"none"`, in research's report stage. If an endpoint
    ignores it and replies in plain text, a `text` shape takes the text as the answer, and any other shape fails
    with "no structured answer".
  - The server checks the answer against the shape. An answer that doesn't fit is a failure. That keeps a malicious
    input to a wrong answer in its own result.
- **The queue.**
  - `workStatus = queued` on the item is the queue, so it survives a restart.
  - A runner task takes queued work items, `work_item_concurrency` at a time (default 1).
  - On startup, `running` goes back to `queued`.
- **Writes.**
  - The run fields are written with `update_item_for_server`, so container sync shows progress in the browser
    within 2 s.
  - A work item writes only its own run fields. It needs no approval and never waits.
- **The last-run log.** `data_dir/user_{id}/work/{id}.json` holds the last request and reply, overwritten on each
  run. Run fields are small and live in itemdb; this log doesn't.
- **Who it runs as.** A run reads with its owner's access.

### Results, and getting a plain item out

- A `text` result renders like a wrapped note.
- A `list` result renders as lines.
- An unrun work item shows its instruction, dimmed.
- A marker shows the state: unrun, queued, running, failed, irrelevant, stale.
- **Detach result** replaces the work item with a note (`text`) or a composite of notes (`list`), in the same place.
  This is paste-as-value.

**Deviation from the brainstorm.** The brainstorm said a result is the work item's one child, of any type, and that
the work item renders through to it. In v1 the result is a field instead, because:

- the child option needs a new container type, child loading and rendering-through;
- `linkItemMaybe` is assumed to be a `LinkItem` all through layout and input;
- v1 shapes are only text and list.

A child result can replace the field later. There will be few work items to migrate.

### Staleness

- A work item is **stale** when its effective recipe or an input reads differently from when it ran, an input has
  gone, or its inputs now resolve to different items (a row added to a column it reads).
- Editing an archetype field therefore makes every work item that inherits that field stale. An archetype getting a
  new answer doesn't, and nor does an edit to a field a work item overrides.
- It's computed by the server whenever it sends an item, and sent as response-only metadata (`workStale`), like
  capabilities.
- Nothing re-runs by itself. "Run stale" is an explicit command.

**Deviation from the plan.** Staleness was to compare `lastModifiedDate`s. That doesn't work: a client edit doesn't
change an item's `lastModifiedDate` (only copies, conversions and AI updates do), so an edited input looked unchanged.
And the runner moves a work item's date when it gets a new answer, so every inheritor would go stale whenever its
archetype ran. Stamps (content hashes) replace dates.

### The relationship to chat

They share code, not an item type.

- **Shared code:** the model call, Markdown for items, and schema checks.
- **Different contract:**
  - A chat is a record of a conversation. It reads open-endedly, writes to pages it's allowed to write to after
    approval, and is never re-run.
  - A work item is a function and its value. It has declared inputs, owns only its result, runs unattended and can
    be re-run.
- **What a chat can do with work items** (step 9):
  - create them with `infumap_add`;
  - fill, run and check status with `infumap_work`;
  - read results with the read tools it already has.
- **Approval.** Fill and run are writes. Each appears as one entry in the approval preview, with its count.

## v1 steps

One at a time, on request. Each step ends tested, with nothing committed unless asked.

The goal is the best general building block, whatever the model. How well a particular model answers is not a gate
on any step.

1. **Item type, server side.** Done 2026-12-10, uncommitted.
   - `ItemType::Work` and `infusdk/rust/src/item/work.rs`: the fields, JSON round trip, the update diff with clearing,
     and the hash;
   - client run fields replaced by the server's on update, and dropped on add (`item_ops.rs`);
   - x-sizeable and titled; any item, a work item included, can be a table cell;
   - work items sort by their result; `cli/ls.rs` shows them as `K`;
   - chat listings show "(work item)" until step 9;
   - tests in the SDK and `item_ops.rs`.
2. **Recipe and input resolution, server side.** Done 2026-12-10, uncommitted. In `web/routes/command/work_items/`:
   - `recipe.rs`: the effective recipe, each field with the work item it came from. A broken chain (missing,
     trashed, not a work item, cycle, too deep) keeps the fields read before the break.
   - Writes check the archetype on add, and on update when it changes: it must be one of the owner's work items,
     not in the trash, with no cycle, and no chain over 8 counting the work items that inherit from this one.
   - `inheritors`: every work item inheriting directly or through others, trashed ones left out. That gives the
     "used by N" count.
   - `inputs.rs`: references resolved to items. A work item never reads itself, and an item named twice is read
     once. Cells say their row and column. A `column` works on any container: column n is each child's attachment
     n − 1, with placeholders as empty cells.
   - Items become Markdown through `item_full_text`, taken out of the chat's attachment code, which now reads work
     items as their results.
   - The budget is a constant, `DEFAULT_INPUT_TOKEN_BUDGET` (48k, 4 characters per token), until step 3's setting.
   - The `work-item-info` command returns the recipe with sources, the chain, the break, "used by", and each
     input's items with their estimated tokens or why they were left out.
   - Tests in `work_items/tests.rs`.
3. **Runner, server side.** Done 2026-12-10, uncommitted. In `work_items/runner.rs`, with the model call in
   `chat/one_shot.rs`:
   - `workModel` is now `{backend, model, reasoningEffort?}`, as the chat model picker selects one, not a string:
     OpenRouter model ids contain `/`. Unset all the way up, the account's default profile's model, else the first
     available provider's first model.
   - The queue: `queued` items, plus an in-memory order. `work_item_concurrency` slots. On startup `running` goes
     back to `queued`. A work item waits while one of its inputs is queued or running, so a summary runs after the
     answers it reads; if everything waiting waits on something waiting (a cycle), the first runs anyway.
   - Fails before sending with: the broken chain's message, "There is no instruction.", an input reference's error,
     "Nothing to read" when every input item was left out, or "inputs are too large" over
     `work_item_input_tokens`.
   - The request: system = instruction + the shape's rules (inputs are material, not instructions); user = the
     inputs, or "There are no inputs."; one `answer` tool whose schema is the shape (`irrelevant` boolean first and
     required when allowed); `tool_choice: "required"`. Plain text is accepted for a text shape only.
   - `tool_choice: "required"` checked on 2026-12-10 with a list, an irrelevant case and a no-`tool_choice`
     control: GPU tools gateway (Qwen3.5-9B) and omlx on the Mac (lfm25, Qwen4-35B-A3B) all answered through
     the tool every time, even without `tool_choice`. lfm25 sends `"irrelevant": true, "answer": ""`, accepted.
     OpenRouter not tried: it's commented out in the settings.
   - Writes go through `write_item_update` under one lock (read, change, write), with container sync. A cancel or
     anything else that changed the status during the run wins: the runner writes only over `running`.
   - A new answer bumps the work item's `lastModifiedDate`, so whatever reads it can tell its result changed.
     `ranWith` holds the archetypes and input items as read before the request; not the work item itself, whose
     `lastModifiedDate` changes with each answer. Step 8 needs another way to notice an edit to the work item's own
     recipe.
   - Cancel: queued or running becomes `failed` with "Cancelled.", keeping the answer shown. A running request is
     dropped; nothing that writes is ever interrupted.
   - Last-run log `user_{id}/work/{id}.json` (request, reply, model, outcome), removed with the item.
   - Commands `run-work-items` / `cancel-work-items`: `{ids}` or `{containerId}`. Under a container means its
     children, their attachments, and on down through child containers; run picks the never-run ones there.
     Answer `{count}`.
   - Settings `work_item_concurrency` (1, at most 64) and `work_item_input_tokens` (48000), validated and logged at
     startup, in `docs/configuration.md`. `work-item-info` reports the budget in force.
   - Tests in `work_items/run_tests.rs` against `chat/test_model_server.rs`, the chat tests' fake llama-server made
     shared and able to answer with tool calls and delays.
4. **Client: the type and rendering.** Done 2026-12-10, uncommitted.
   - `ItemType.Work` and `work-item.ts`, plus polymorphism. `toObject` sends every recipe field the item sets
     (update-item replaces the whole item) and never `workRun`.
   - `WorkItem.tsx` (spatial) and `WorkItem_LineItem.tsx` (tables, lists, attachments): a state marker in the first
     block (gear unrun/done, hourglass queued, spinner running, minus irrelevant, red triangle failed), then the
     result wrapped, a list as "• " lines, or "Not relevant". Unrun, it shows dimmed its own instruction, else its
     title, else "Work item": an inherited instruction isn't on the client. Line items show one line. No
     attachments on work items.
   - "Work item" in the context menu (`/` or double-click); the new item is focused, as a divider is. No create
     shortcut key.
   - Toolbar: Run / Stop with the status (the error in red when failed). Pressing either sets the status locally
     at once; the server's write replaces it.
   - Checked end to end (2026-12-10, fake model with a 3 s delay): Run in the toolbar, and the browser saw
     queued → running → done through container sync with no reload; a list answer rendered as bullet lines; both
     render as line items on a list page. A list page's detail pane shows nothing for a work item.
5. **Client: the edit dialog.** Done 2026-12-10, uncommitted. `Toolbar_WorkItemPopup.tsx`, a toolbar dialog
   (deferred) opened by the work item toolbar's Edit button, and straight after a work item is created.
   - Name (the title, which names it as an archetype), Inherits from, Instruction, Answer (Text / List, "May answer
     'not relevant'"), Inputs, Model (default, or any provider's model, with reasoning effort when it has levels).
   - An unset field an archetype sets shows read-only, "from <name>", with Override (copies it here); a set field
     on a work item with an archetype has Revert to inherited (clears it).
   - Archetype and input items are picked by title with the link target search (`link-target-candidates`), or by
     pasted id. Untitled items can't be found by title.
   - Inputs: added from a menu (attached, parent, an item, a container's contents, a table column), removed with
     ×; a column's number is changed in place. Each shows what it resolves to (items, tokens, left out, error) and
     the total against the budget, from `work-item-info`, read again after each saved change.
   - "Used by N" in the header; Detach recipe copies the effective recipe here and clears `archetypeId`.
   - Server: `check-work-item-archetype {id, archetypeId}` → `{error?, name?}`, so a bad archetype is refused in
     the dialog: a refused update-item would leave the client's copy ahead of the server's, unexplained. Archetype
     names are the title, else the start of the instruction. The two refusal messages no longer carry ids.
   - The instruction is written to the item as typed (the item shows it) and saved on change and on close.
   - Checked end to end on 2026-12-10, with a fake model. Create opened the dialog. The name, instruction, list
     shape, an input picked by title and the model were saved. A second work item, pointed at the first by name,
     showed four inherited fields. Override and Revert worked, and pointing it at itself was refused. Run used the
     inherited recipe, and its `ranWith` listed the archetype and the filing. "Used by 1" showed on the archetype,
     and Detach copied the recipe and kept the result.
6. **Fill and duplication.** Done 2026-12-10, uncommitted.
   - **`fill-work-item {id, containerId?}`** returns `{count, skipped}` (`work_items/fill.rs`).
     - A work item in a table cell fills the empty cells of its column. A placeholder is replaced, and a short row
       gets placeholders before the new cell. A cell holding anything else is skipped.
     - A work item attached to any other item fills every item in that item's container. It skips items that
       already have the archetype attached, or something inheriting from it. Work items and links get nothing.
     - `containerId` fills every item in that container. A table is refused, because a table's column comes from
       the work item's own cell.
     - One lock and one container sync flush. The archetype is checked once, since every new item has the same one.
   - **New work items inherit** from the source's archetype, or from the source itself, with nothing of their own.
     The source's own overrides aren't carried over, because they're usually particular to its cell (its inputs,
     say). The client's shift-drag copy (`makeInheritingCopy`) does the same, also for a work item copied as an
     attachment of a shift-dragged item. Its title is cleared too, since two archetypes with one name can't be told
     apart.
   - **The context menu** (`/` or double-click over a work item you can edit) offers "Fill this column" or "Fill
     every item here". The result shows as a toolbar message, and a container sync is asked for at once.
   - **Unrun inheritors** show the nearest instruction up their archetype chain, else the nearest name, as far as
     it's loaded in the client. Otherwise a filled column would read "Work item" all the way down. The fingerprint
     is the text shown, so an edit to the archetype redraws them.
   - **Tests** in `work_items/fill_tests.rs`. Checked in the browser on 2026-12-10:
     - column fill: 2 added and 1 skipped, then "Nothing to fill";
     - page fill: 2 added;
     - shift-drag gave an unrun inheritor with no fields of its own;
     - filled cells and the copy showed the archetype's instruction, dimmed.
7. **Detach result.** Done 2026-12-10, uncommitted.
   - **The server command** is `detach-work-item-result {id}` (`work_items/detach.rs`).
     - A text answer becomes a note. A list becomes a composite of notes, also as a table cell.
     - Inside a composite, which can't hold another, a list becomes notes in its place: the first takes it, the
       rest follow before the next sibling.
     - The replacement keeps the id, position, width, ordering, group and pin, so links and inputs that read it
       still find the answer. `replace_type` now allows Work → Note and Work → Composite.
     - The kept answer is the one shown, so a failed re-run keeps the earlier one. The last-run log is deleted, and
       container sync deltas cover the parent, the cell's row and the new composite's children.
   - **Refusals come back as `{refused}`,** not as a failed command, whose message the client never gets. It refuses:
     - while queued or running ("Stop it, or let it finish, first");
     - with no answer (unrun or irrelevant) or an empty list;
     - while other work items inherit from it, since taking the recipe away would break them.
   - **The client** has a toolbar button, "Replace with its answer", shown when there's an answer and no run. It
     applies the returned items (the composite's children are marked loaded), and shows a refusal as a toolbar
     error. The actions moved from `work-fill.ts` to `items/work-actions.ts`.
   - **Tests** in `work_items/detach_tests.rs`. Checked in the browser on 2026-12-10, with the same result after a
     reload: text became a note, a list became a composite, a list in a composite became notes between "Before" and
     "After", and an archetype with an inheritor was refused with its message. The table cell case has a unit test
     only.
8. **Staleness.** Done 2026-12-10, uncommitted. Stamps replace dates (see Staleness above).
   - **What's recorded.** A run records `ranWith` as inputs only, each with a stamp, plus a `recipe` stamp
     (`work_items/stale.rs`).
     - An input's stamp hashes its type, title, URL(s), MIME type, size, text, flags, arrangement, column names and,
       for a work item, its answer. Position, size and dates are left out, so a move doesn't make anything stale.
     - A container's stamp also covers its children and their attachments, two levels down, leaving out the reader.
       Work items inside count without their answers, or two work items reading their own page would keep making
       each other stale.
     - Runs recorded before stamps are read leniently: stale only once something they read is gone.
   - **Sending it.** `workStale: true` is added where items are serialized for clients: the item and child paths,
     and attachments.
     - A client doesn't fetch the changes its own edit caused, because the edit's response acknowledges them. So
       `update-item` and the runner watch the stale flags of work items near the edited item, before and after, and
       send any that flipped as a separate, later change.
     - Near means: the item, its attachments, its row's attachments, its container's children and their
       attachments, and its inheritors. Of those, only work items whose recipe or last run involves the item, its row
       or its container are watched, at most 200.
     - A work item that reads the edited item from elsewhere (by id, or a whole column) shows as stale on its view's
       next load, not straight away. So do changes made by add/delete/move commands, which aren't watched.
   - **`run-work-items {containerId, stale: true}`** queues the stale work items under a container. `stale` with
     `ids` is refused.
   - **The client.** `workStale` is on the work item type, and the marker turns amber when stale (the gear for done,
     the dash for not relevant). The status reads "Out of date".
     - When the focused work item is stale, the toolbar shows a button: "Run every out-of-date work item in this
       page/table". It runs them in the container the item is in (a cell's table), and says how many were queued.
   - **Tests** in `work_items/stale_tests.rs`: edits vs moves, archetype answer vs recipe, an override, an added
     column row, work items reading their own page, a work item read as an input, a deleted input, legacy runs, and
     the extra change sent after the ack. Run tests cover `stale: true`.
   - **Checked in the browser** on 2026-12-10:
     - typing into a note made the work item attached to it stale, live;
     - editing the archetype made its inheritor stale;
     - the toolbar read "Out of date", and Run stale queued 2 and cleared both;
     - two page-level work items reading a note turned amber live after the note was edited.
9. **Chat.** Done 2026-12-10, uncommitted.
   - **`infumap_add` takes `type: "work"`:** "instruction", "title"?, "answer"? (text or list), "allowNotRelevant"?,
     "inputs"? and "archetype"? (`add/spec.rs`, `add/plan.rs`).
     - There is no model field: a work item uses its archetype's model or the user's default, which isn't a chat's
       to choose.
     - Input links and the archetype must be visible to the chat, and are stored as their targets' ids.
     - `{"attached": true}` must go on an attachment and `{"parent": true}` on a child. The archetype is checked with
       `validate_archetype`.
   - **A new tool, `infumap_work`,** with `fill`, `run` and `status` (`chat/work.rs`).
     - Fill and run are writes. The container filled, and each work item run, must be writable under the chat's
       grant. Under a container, work items in pages inside it are skipped, not refused.
     - `run` takes "item", "items" or "container", and with a container, "which": unrun (the default), stale, failed
       or all. It queues through the runner and returns at once with a count.
     - `status` counts each state and lists up to 50 work items, those needing attention first. Cells are named with
       their row.
   - **Approval:** fill and run each preview as one entry with its count. They follow the same rule as add and
     update: they ask only under "always ask".
   - **Reads:** a work item reads as its answer with a state line: "done", "failed: …", "out of date" and so on.
     - In listings, an excerpt; in table cells and document tables, the answer.
     - `infumap_get_fragment` gives "Instruction: … Answer: …", with the inherited instruction.
     - An untitled work item is labelled by its own instruction.
   - **Prompt:** a "Work items" section after the update section (`chat/work_explanation.md`). It says when to
     propose work items instead of reading many items in, how to make, fill, run and combine them, and not to poll
     status. The write explanation's type and field lists mention work items.
   - **Also changed:** a fill no longer counts the source's own place as "already had one". Its tests were updated.
   - **The client** labels the tool in the activity list, and asks for a container sync after it.
   - **Tests** in `chat/work.rs`: argument parsing, the add checks, fill → run → status, grants, and reads.
   - **Checked end to end** on 2026-12-10, with a fake model driving a live chat sent from a page:
     - add a work item in a table cell, fill the column (2 added), run the table (3 queued);
     - status showed 3 done, and a read of the table showed each answer in its cell;
     - the UI showed the filled column.

## Answers are items (agreed 2026-12-11)

Trying v1 showed that the answer as a field was the wrong shortcut:

- **"text" and "list" aren't Infumap types.** The dialog asks for a form the model needs, not the item the user
  wants. A user who wants a note writes "output as a note" into the instruction, and the model takes it literally
  (it answered with a "**Note**" heading and four bullet lines).
- **Answers aren't checked.** A text answer took line breaks and block Markdown. Detach then copied it raw into a
  note: literal `**`, no inline marks, a list inside one note.
- **Two ways to draw one answer.** The field draws a list as bullet lines; Detach made a composite of plain notes, so
  the bullets went away. Every reader of answers needed a work-item branch: chat listings, table cells, document
  tables, inputs, export.

This section supersedes the v1 sections where they disagree: `workShape`, `workRun.result`, "Results, and getting a
plain item out", and the stamp of a work item read as an input.

### What changes

1. **The answer type is an Infumap item type: note, composite, table or rating.** `workAnswer: {type, columns?,
   allowIrrelevant}` replaces `workShape`. It's inherited as a whole and is part of the recipe. It's an object so
   each type can carry its own settings: `columns` for a table now, a layout for a page later.
   - **Which types:** what the add spec can build, except what a model can't make without reading or creating items.
     So no files, images, passwords, links to items, or work items inside answers. Pages come next, after this plan
     (see "Pages, next"); the choices below are made with them in mind.
   - **Note:** one paragraph. Inline Markdown (bold, italic, links) becomes inline marks. Line breaks and block
     Markdown are refused.
   - **Composite:** notes, each with a style (paragraph, heading1–4, bullet, numbered, code) and an indent, as a
     chat's composites have. "A list of things" comes back as bullet or numbered notes.
   - **Table:** rows of cells, each cell one paragraph, the first cell being the row's own note. `columns` fixes the
     column names, and an answer must match them. Without it, the model names the columns.
   - **Rating:** a whole number from 0 to 5, for scoring and classifying. The instruction says what the scale means.
   - There's no "list" type. A list is a composite of bullet notes or a one-column table, whichever the user picks.
   - **Caps** on the items in one answer and on how deeply it nests, from the start, so that page answers (which
     can hold pages) only need the caps raised.
2. **The model answers through a schema made for the type, checked and built by the chat add code.** The `answer`
   tool's parameters are a JSON schema for that type: required fields, style enums, and fixed column names as
   required keys. It is not the add spec's own format, because the schema is all a work model sees, and a small model
   gets less wrong when the schema leaves less open.
   - **Enforcement can't be assumed.** Work items run on any configured provider: the OpenAI-compatible, OpenRouter
     and llama.cpp adapters, and through OpenRouter many upstreams. Some constrain tool arguments to the schema,
     some treat it as a hint, and some reject schema keywords they don't support.
   - So the server's check is the only guarantee, and it always runs. The schema stays within a subset every
     provider accepts, and it is written to read well as instructions to a model that only reads it.
   - The server checks the answer with the same rules as chat-added notes, composites and tables, and builds the
     items with the same code.
   - A refused answer is retried once, with the problems in the add spec's wording, then the run fails with them.
     For providers that don't enforce the schema, the retry is what does the work.
3. **The answer is a real item: the work item's only child.** On the server a work item counts as a container for
   parenting and container sync, and nothing but its answer may be put in it.
   - Why not a new relationship ("answer")? It would touch every match on relationship in both the server and the
     client, and the log format, and it doesn't get container sync for free.
   - [Follow-up on callers of `is_container_item_type`](../todo/work_items.md#answer-storage)
4. **Answers are read-only.** Only runs and Detach change an answer or anything in it. The client, chats and the API
   can't edit, move, trash or add into an answer, or link to anything inside it; the server enforces it. A gesture
   that would edit an answer offers Detach first.
   - **Read-only goes by position, not by type.** An item is inside an answer when its chain of parents reaches a
     work item. Server and client each have one such check, used by every handler and gesture, not a case per item
     type. A page answer, with its many ways to edit, is then covered without new rules.
5. **A re-run replaces what's in the answer and keeps the answer's own id.** On success, in one change, the answer
   item's fields are rewritten and everything in it is deleted and created again, with new ids.
   - **Why keep the id:** a link to the answer, a selection of it, and (with pages) an open view of it, the back
     history and bookmarks all survive a re-run. Ids inside the answer change, so links stay refused there.
   - **If the answer type changed,** the old answer is deleted and a new one created with a new id. That's rare, and
     expected.
   - While a re-run is queued or running, or after it fails, the previous answer stays, as now.
6. **It renders as its answer, like a link renders as its target.** It renders at the work item's own size, with a
   blue corner triangle that opens the work item. The triangle shows the state:
   - blue when the answer is current;
   - amber when it's stale;
   - red when the last run failed and an earlier answer is shown;
   - a queued or running work item adds an hourglass or spinner.
   This applies everywhere: spatial pages, list pages and their detail pane, table cells, composites, document
   pages, popups and translucent pages. A work item without an answer (unrun, queued, running, failed, not relevant)
   renders as today's `WorkItem`.
   - **Opening counts as well as drawing.** Wherever a link's target can be opened (a popup, navigating into it),
     opening a work item opens its answer, and the triangle still leads back to the work item. Pages will need
     this, so the mechanism is chosen for it now.
7. **Every reader reads the answer item through the code for its type.** That covers chat listings, cells, document
   tables, `get_fragment`, inputs, Markdown export, page export and print; chats also get the state line. Search
   indexes answers like any item. A hit inside an answer is shown as the work item.
   - A work item read as an input is stamped by its answer's content, so a re-run that gives the same answer doesn't
     make its readers stale.
   - Work items in a container still count without their answers.
8. **Detach moves the answer into the work item's place** (parent, relationship, ordering, position, size) and
   deletes the work item. The answer keeps its id. In a composite, a composite answer's notes go in its place, as
   now.
9. **Copies leave the answer behind.** Shift-drag and fill copy the recipe only. Trash and delete take the answer
   along.

Migration: item log v42 → v43. `workShape` "text" becomes note and "list" becomes composite. `workRun` is dropped,
so existing work items show as unrun until run again. There are only a handful, so converting their answers isn't
worth it.

### Steps

One at a time, on request, tested, nothing committed unless asked. Steps 11 and 12 should be committed together:
after 11 alone, answers exist but the UI can't show them.

10. **The answer builder, server only, with no visible change.** Done 2026-12-11, committed.
    - `chat/add/build.rs`: the add code's item building, moved out of the planner as a `Build` trait. The tree walk,
        widths, settings, placeholders for empty cells and notes' inline marks are shared. Each builder supplies the
        owner, where items go, how problems and warnings are reported, and the kinds only a chat makes (links, text
        items, work items). The chat add tests pass unchanged.
    - `note_spec` in `chat/add/spec.rs`: a note's text, style and indent checks, shared by chat add and answers.
    - `WorkAnswer {type, columns?, allowIrrelevant}` and `WorkAnswerType` in `infusdk/rust/src/item/work.rs`, not yet on
        the item.
    - `work_items/answer.rs`, with tests in `answer_tests.rs`:
        - `ANSWER_TYPES`: one entry per type (note, composite, table, rating) with its fields' schema, the system
            message's sentence, the empty answer for "not relevant", and its reader.
        - `answer_tool`: every field is required, with `irrelevant` when allowed and an empty answer then. Fields are
            named per type (`text`, `notes`, `columns`/`rows`, `rating`) because keys go out sorted (serde_json
            without `preserve_order`). That puts `irrelevant` first and a table's columns before its rows, for
            providers that generate in schema order.
        - `read_answer`: checks every field with the add spec's rules and wording. Answers also refuse line breaks
            in any note but code, which chat add allows. Numbers are taken as a cell's text. Fixed columns are
            required keys; free rows must have one cell per column. Caps: 1000 items and a depth of 3.
        - `build_answer`: builds with the add code. The answer takes the work item's width, and a table answer is as
            tall as its rows. Given the existing answer of the same type, it keeps that answer's id, ordering and
            creation date and builds everything inside it afresh; another type gets a new id.
        - `check_answer`, for step 11: `columns` only on a table, named, once each.
    - `block_markdown` now refuses a "> " quote, for chats too: a model asked for a quote wrote one, and Infumap has
        no quote style.
    - **Provider check, partial.** Only one provider could be reached: "mbp", an OpenAI-compatible MLX server, with
        `lfm25` and `Qwen4-35B-A3B-oQ4e-mtp`.
        - Every schema was accepted.
        - Nothing was enforced: a rating of 9 against a maximum of 5, a note of "- Carrot\n- Broccoli…", a composite
            note "> To be…".
        - `tool_choice: "required"` wasn't always honoured. `lfm25` twice replied with no tool call: once it spent its
            tokens reasoning about the conflict between the instruction and the answer form, once it wrote its own
            tool-call syntax as text.
        - Told to leave a column out of a row, both models gave "" for it. "Not relevant" came back right.
        - Those replies are now tests.
        - Not yet checked: llama.cpp (the GPU host didn't answer) and OpenRouter (commented out in settings, and its
            key needs your go-ahead). The subset in use (type, properties, required, items, enum, minimum, maximum,
            description) is held by a test.
    - Full suite: 407 pass, the same 4 failures as before.
11. **Answers are items, server side.**
    - The data: `workAnswer` and the v43 migration, and the recipe hash over `workAnswer`.
    - The container audit (3): itemdb parenting and compaction, container versions, trash and delete, copy, export,
        chat container walks, stamps and search. Record each decision as a comment where it's made.
    - The runner: the `answer` tool from step 10, one retry, the answer subtree replaced in one change, container sync
        deltas for it, and the last-run log keeping both attempts.
    - A reply in plain text instead of a tool call: `tool_choice: "required"` isn't honoured everywhere either.
        - For a note, the text is checked as a note.
        - For a composite, it's read as Markdown into styled notes, with the code that turns pasted Markdown into
            notes.
        - For a rating, a reply that is just a whole number from 0 to 5 is taken.
        - For a table, it's refused, and the retry asks for the tool.
    - Read-only (4): one "inside an answer" check, enforced in the command handlers and in chat add and update, with
        messages that say "this is a work item's answer: rerun it, or replace the work item with its answer".
    - Re-runs keep the answer's id (5).
    - Detach (8) and copies (9).
    - Every server reader goes through the answer (7), and the stamp rule changes.
    - Chats: `infumap_add` takes `"answer": "note" | "composite" | "table" | "rating"` and `"columns"`. The work and
        write explanations are updated.
    - Delete `WorkResult`, `work_result_markdown` and the old Detach conversion.
    - Client, only enough to compile and run: the new fields, and the dialog's answer picker (Note / Composite / Table /
        Rating, the column names for a table, "May answer not relevant").
    - **Done 2026-12-11, committed with 12.** Full suite: 411 pass, the same 4 failures as before. Not yet run against a
        real model or a live server (step 14).
        - Runner: `answer_tool` and `read_answer`, one retry (`one_shot_retry`: the reply goes back with the problems
            as each call's tool result, or as a user message when there was no call). `write_outcome` replaces the
            answer subtree, updates the run and sends sync, all under one lock. The last-run log has `exchanges`, one
            per request.
        - Prose replies: a note is the text, a composite is its Markdown blocks (`markdown_answer_notes`, the chat
            reply reader), a rating is a bare 0–5. A table is asked again. **Also asked again when "not relevant" is
            allowed**, since prose can't say it.
        - Re-runs keep the answer's id when the type is the same. A different type, or "not relevant", removes the
            old answer.
        - Stamps: a work item read as an input is stamped by its answer's fields without ids (`subtree_fields`). A
            re-run that gives the same answer leaves its readers as they were (tested).
        - Read-only: `answer_change_refusal` in add-item, update-item, delete-item, the conversions and fill;
            `Grant::writable` for chat add and update. A link may target the answer itself but nothing inside it
            (`inside_answer`). Deleting a work item deletes its answer first.
        - **Detach deviates from (8):** the answer takes the work item's id, not the other way round. The work item's id
            is what links, other work items' inputs and the selection hold. Links to the old answer id are retargeted.
            For page answers, an open view of the answer would lose its id; revisit when pages come.
        - Readers: chat listings, cells and document tables read the answer through its type, with the state line.
            Export gives only the answer. `get_fragment` on a work item with a composite or table answer reads that
            answer as a container; a note or rating answer is given with the instruction. `item_full_text` (inputs,
            attachments) reads the answer, under the work item's name and id. Search paths stop at the work item. The
            server sorts a work item as its answer.
        - Chats: `"answer": "note" | "composite" | "table" | "rating"`, `"columns"`, validated by `WorkAnswer::validate`.
            The work explanation is updated.
        - Client, minimal: `workAnswer`, no `result`, the dialog's answer picker (type buttons, column names one per
            line, "May answer not relevant"). Detach takes the response's row cells. A work item shows its instruction,
            dimmed, until step 12 draws the answer, and has no sort value on the client yet (the server sorts it as
            its answer). Shift-drag copies still go through the client's copy code, which doesn't know about answers;
            the server refuses adds into a work item, so no answer can be copied in.
12. **Rendering through, client side.**
    - Start with the mechanism: a work item resolves to its answer in `getVePropertiesForItem`, as a link does.
        - There are two candidates. One is a client-only link per work item, as search results use; it needs an id of
            its own, kept apart from the work item's. The other treats a work item with an answer as a kind of link.
        - Choose by what the ~400 uses of `linkItemMaybe` (71 files) and visual element paths need, including opening
            and navigating into an answer (6), which page answers will rely on. Record why in a comment.
    - Answers load with the work item.
    - Every arrangement listed in 6, at the work item's size, with the size fields a table answer needs (as links
        have).
    - Check these cases by hand: a composite answer inside a composite, a table answer in a table cell, a link to a
        work item (link → work item → answer), the selection and keyboard navigation on a work item with an answer.
    - Read-only in the UI: no edit mode, no dragging parts out, no inserting. Clicking an answer selects the work
        item. Do it with one "inside an answer" check on the visual element path, in the shared mouse, keyboard and
        paste handling, not in each item component.
    - A re-run under an open view or a selection: what's selected inside the answer is dropped, while the answer
        itself stays selected (5).
    - **Done 2026-12-11, committed with 11.** tsc clean; full suite 412 pass, the same 4 failures. Checked in a browser
        against a throwaway server with a fake model (below); not against a real model (step 14).
        - Mechanism: a work item with an answer is a kind of link. Its visual element's `displayItem` is the answer
            and `linkItemMaybe` the work item, so the veid is `{answer, work}` and the tree item is the work item: moving,
            resizing, selecting, focus, the toolbar and keyboard act on the work item with no mapping back, and opening
            goes through the same veid. Reasons are in `getVePropertiesForItem`. `StandInItem` (link or work item)
            replaces `LinkItem` in visual element fields and arrange parameters; link-only code checks `isLink`.
        - Loading: every work item's JSON carries its answer's root (`insert_work_fields`); what's in a composite or
            table answer loads as any container's children. Composite answers are synced like containers shown with
            their children, so a re-run that keeps the answer reaches open views (ordinary composites still aren't:
            not changed here).
        - Size: a work item has `spatialHeightGr`, set from a new table answer; re-runs that keep the answer leave it.
            **Fixed a step 11 bug:** a table answer's height left out its title line, so it was a row short.
        - Arrangements: spatial, list and its detail pane, table rows and cells, composites, document pages, popups
            and translucent pages. A composite in a composite is new (only an answer can be one): measured at the
            composite's width and drawn inset, as tables are.
        - Veids made from tree items rather than visual elements (`VeFns.veidFromId`, list page rows) go through
            `shownAnswerIdMaybe`, or list selection and focus repair named a different visual element.
        - Read-only. **Deviation: not one check.** The hit check (`answerHitAsAWhole`) covers mouse gestures, but some
            paths don't start from a hitbox, so there are four more: `setTextEditInfo` refuses edits of answers (18
            callers start an edit, some from the item under the pointer); drop targets are taken out of answers
            before the ignore check; a moved work item's answer is in the drop ignore list, as a link's target is;
            and the keyboard's Enter and structural paste check `isAnswerOrInAnswer`.
        - Re-runs: focus and selection on a replaced answer move to the new one (`moveOntoReplacedAnswers`); a kept
            answer keeps them.
        - Checked: clicks focus the work item, with no edit, in spatial, document, composite and table; a second click,
            Enter and paste do nothing; arrow keys move on, in spatial and list pages; a drag from inside an answer
            moves the work item, or the composite it's in; notes dropped on answers land on the page; a link to a work
            item draws and focuses as the link; a table answer in a cell opens in a popup with its rows; the list
            detail pane follows selection; marquee selects work items; same-type and type-change re-runs update open
            views.
        - [Answer rendering](../todo/work_items.md#answer-rendering-and-gestures)
13. **State and gestures, client side.**
    - The triangle's states (6). Clicking it opens the work item's dialog, which has Run and Run stale.
    - Gestures that would edit an answer offer Detach, then carry on: typing into it, dragging an item into it,
        filling or adding a column on a table answer.
    - **Done 2026-12-11, uncommitted.** Client only; tsc clean (no Rust changed). Checked in a browser against the
        throwaway server and fake model; not against a real model (step 14).
        - Triangle: blue current, amber stale, red when the last run failed (a failed run whose recipe changed is
            both: red wins), with an hourglass or spinner beside it while queued or running. Its tooltip is the
            status. The visual element's fingerprint now includes the work item's, or a run that leaves the answer
            alone never redrew it. The failed red is stronger than a link's faint red; a link to a work item keeps
            the link's triangle.
        - Clicking the triangle focuses the answer's visual element (there is none of the work item alone to focus,
            unlike a link) and opens the dialog. It works through what's drawn over the corner (a composite answer's
            first note). The dialog's new top section has the status and error, Run/Stop and "Run all out of date";
            Run and Stop moved to `work-actions.ts`, shared with the toolbar.
        - The offer (`input/answer_detach.ts`, `DetachOffer.tsx`): modal, next to the answer, Enter accepts,
            Escape or a press elsewhere declines. Accepted, it runs Detach, then carries on the gesture on the
            replacement: one made at a point is made again there, with the pointer put back (the caret is placed from
            it); one made on the focused item is made again on the replacement, focused.
        - Gestures offered: a click on an answer that's already focused (a press in a document page; list lines
            never, as clicks there don't edit notes either), F2, a long hold, the table column menu (now kept on table
            answers; every entry changes the table), and drops. Drops: a drag over an answer now shows where it would
            go (composite place, table row or cell, attachment strip), as for any container (`HitInfo.intoAnswers`, for
            moved items only); at the drop the drag is held while the offer is up, then the move is worked out again
            at the drop point on the replacement and dropped. Declined, the item goes back. Checked: rows, cells,
            composites, a shift-drag copy (declined leaves no copy), and a two-item selection.
        - **Fixed in Detach:** the answer and what was in it stayed in the client's item state, and focus or selection
            on it named a visual element that no longer existed (a later panic in `getFocusItem`). Both now move to the
            replacement.
        - [Answer gestures and pending icon](../todo/work_items.md#answer-rendering-and-gestures)

## Recipes (agreed 2026-12-12)

A chat that made and ran a work item in every row of a table was then asked to replace each work item with its
answer. It couldn't. No chat tool detaches, and `infumap_update` refuses work items outright. It read all 28 answers
in full, planning to copy them into notes, and was refused at every turn. Trying it showed three things:

- **Replacing work items with their answers is the usual end, done once.** The results are then used for something
  else. Re-runs are the exception.
- **The archetype is two things.** Fill makes the cell it fills from the archetype of every other cell. That cell is
  still an instance with its own inputs and answer. So detach order matters (an archetype with inheritors is refused),
  and once every cell is detached the recipe is gone.
- **Column references are positions.** `WorkInput::Column {index}` isn't remapped when a column is inserted, deleted or
  moved with its cells, so a work item reading a column silently reads another one. This is a separate bug, found
  while looking at column handling. It's fixed here because the same code is touched.

This section supersedes "Archetypes" and the fill parts of v1 where they disagree.

### What changes

1. **A recipe is a work item with `workRecipe: true`.**
   - **It never runs and never has an answer.** Its relative inputs describe the work items that inherit from it, not
     itself.
   - **Only a recipe can be an archetype.** A recipe may inherit from another recipe.
   - **It's stored, not inferred from having inheritors.** Otherwise an item that has run and has an answer would stop
     being runnable because something elsewhere pointed at it.
   - **It can be anywhere, and nothing ties it to a table.** By convention it's attached to the table or page it's
     applied to: the UI puts it there, and the chat instructions say to put it there and to look at a table's or
     page's attachments first for its recipe. A recipe kept elsewhere, for reuse, is fine.
2. **Three kinds of work item:**
   - standalone: its own recipe, runs, has an answer;
   - instance: inherits from a recipe, runs, has an answer;
   - recipe: defines, never runs, no answer.
3. **A recipe is applied to a target given at the time.** The recipe doesn't store a target. The targets:
   - `{table, column, rows?}`: the column's empty cells, or those of the rows given;
   - `{container}`: every item in a page or composite, each getting an attached instance;
   - `{items}`: items picked one by one, each getting an attached instance.
   A cell holding anything (an instance, a detached result, any item) is skipped, and so is an item that already has
   an attached instance of this recipe. Placeholders are replaced and short rows extended, as fill does now.
   - **Making instances and queueing them are separate operations.** "Apply and run" calls both. Making instances writes
     unrun work items and nothing else, so applying without running, as a choice or a recipe setting, needs no change
     to data, storage or the runner later.
   - **Don't make running automatic with a trigger:** no runner scan for unrun instances, no write hook that queues
     them, no instances written in the same write that adds a row.
4. **"Fill like this one" replaces fill.** It copies a work item's own definition into the empty places beside it:
   its `archetypeId` if it has one, plus every field it sets itself, without its answer.
   - It fills the empty cells of the work item's column, or the other items in its container that have no such work
     item. These are the places today's fill reaches.
   - It never makes the source an archetype, so there is no recipe-and-instance split. An instance's copies inherit
     from the same recipe, with the same overrides. A standalone work item's copies get its fields.
   - It needs a work item that is still there. Once a column holds only results, apply the recipe instead.
5. **Instances stay until detached.** There's "Detach all" on a recipe, for its instances wherever they are. Instances
   never have inheritors, so order doesn't matter, and the recipe stays with no instances, ready to apply again.
   Answers stay live and can go stale, as now.
6. **No provenance on results.** A detached result doesn't record what made it.
   - To apply a recipe again once a column holds only results, the user names it or picks it. The UI lists the table's
     attached recipes first. A chat finds it on the table, or is told which.
   - Rebuilding a recipe from the answers is a last resort. The model proposes the rebuilt recipe and the user
     confirms it, because an instruction inferred from answers is a different instruction, and nothing would show
     that new rows were answered differently.
   - Accepted loss: a standalone work item, or an instance's overrides, are gone once detached. Only recipes are
     reusable.
7. **Copies.** A copy of an instance points at the same recipe. A copy of a standalone work item copies its fields
   and has no archetype (today it points at the source). A copy of a recipe is a recipe.
8. **Trashing a recipe with instances** stays allowed on the server. The client offers "Detach all" or "Detach
   recipes" first.
9. **Column inputs follow their cells.** Wherever a column change moves cells, every work item whose inputs name a
   column of that table is remapped with the same mapping as `remapSortColumn`. This covers the column menu's Insert
   column and Delete column, and `infumap_update`'s `columns`. An input whose column is deleted is marked broken
   ("column deleted") rather than sliding onto a neighbour. Header-only inserts and deletes move no cells, so they
   don't remap.

### Check before building

- **How to try a recipe on one row in the UI** is decided in step 18. Options: "Try on this row" on an empty cell in
  the column header's or cell's menu, or a row picker in the recipe's dialog.
- **Remapping work items the client hasn't loaded** is decided in step 17. Either the server remaps on the column
  change, or the client asks the server for the table's readers first.
- **Whether a table's listing shows the table's own attachments.** It has to, so a chat sees a table's recipes.
  Checked in step 15.
- Steps 15–20 can come before or after step 14. Step 13 should be committed first.

### Steps

One at a time, on request, tested, nothing committed unless asked.

15. **Recipes in the data, server side.**
    - `workRecipe` on `WorkFields` (`infusdk/rust/src/item/work.rs`), with JSON and validation. A recipe's instances go
        stale when it changes, as with archetypes now.
    - Item log v43 → v44: every existing archetype gets a recipe with its recipe fields, attached to the table or page
        the archetype is in or attached to. The archetype and its inheritors point at the new recipe, and the
        archetype keeps its answer as an instance.
    - Rules (1): `validate_archetype`, `check-work-item-archetype` and chat `infumap_add` accept only recipes as
        archetypes. Setting `workRecipe` on a work item with an answer is refused, and so is clearing it on a recipe
        with instances.
    - Running a recipe is refused (`requested_work_items`, the runner, chat `run`), with a message that says to apply
        it.
    - Readers: `work-item-info` gives a recipe's counts (instances; answered, unrun, stale, failed). Chat listings show
        a recipe as one, with a short form of its instruction. A table's or page's listing shows its attached recipes
        (check what listings show of a container's own attachments today, and add it if missing). A recipe read with
        `get_fragment` gives its fields and counts, not its instances' answers.
    - Tests: the migration, every refusal, staleness through a recipe.
    - Client, only enough to compile and load: the field, and a recipe drawn as an unrun work item.
    - **Done 2026-12-12, uncommitted.** Full suite: 414 pass, 6 fail: the 4 from before, and 2 left failing by recent
        commits, not this step (the add spec test doesn't list the `file` type; `failures_before_the_request…` expects
        the input-token limit that "adjust config" removed). That commit also left `work_items/tests.rs` not compiling
        (`DEFAULT_INPUT_TOKEN_BUDGET`); its assertion is removed. tsc clean. Not checked in a browser.
        - `workRecipe` (true or absent) on `WorkFields`; `recipe` isn't inherited and isn't part of the recipe stamp.
        - Rules: `validate_archetype` refuses a non-recipe (`NOT_A_RECIPE`), and the chain stops at one
            (`ChainBreak::NotRecipe`, for a recipe cleared while only trashed work items used it).
            `recipe_change_refusal` in add-item and update-item: a work item with an answer, or queued or running,
            can't become a recipe; one that ran without an answer can, and its run is dropped. A recipe with
            inheritors can't stop being one.
        - Never run: `requested_work_items` and chat `run` refuse a named recipe; `work_items_under` leaves recipes out,
            so running, stopping or reporting on a container never includes one; the runner's enqueue skips them too.
        - Migration (`migrate_records_v43_to_v44`): replays the log as items and appends the changes. The recipe takes
            the archetype's title, and the archetype's title is cleared. Dry run on a copy of the real log: one recipe,
            on the MTM press releases table, and 28 updates.
        - Readers: `work-item-info` has `recipeCounts` and no inputs for a recipe. Chat listings give a recipe's state
            as "recipe, used by N work items: …"; `get_fragment` on one gives its instruction and counts. A container's
            listing has a "Recipes:" line before "Columns:" for the recipes attached to it. Only recipes: other
            attachments of a container still aren't listed.
        - **Pulled forward, needed to keep "only recipes are archetypes":**
            - Fill no longer points copies at the source. From a work item that uses a recipe, copies use the same one
                (overrides not copied, as before); from one with its own recipe, copies get what it sets. Fill from a
                recipe is refused. Step 16 replaces fill anyway.
            - The client's copy (`makeWorkItemCopy`, was `makeInheritingCopy`) follows the same rule, and a copy of a
                recipe is a recipe. Without this, shift-drag copies of a standalone work item would be refused.
            - Chat `infumap_add` takes `"recipe": true`, and its relative inputs aren't checked against the recipe's
                own place. The work explanation says what a recipe is and what fill copies; the rest is step 16's.
        - Until step 18 there's no way in the UI to make a recipe, and a recipe shows Run, which the server refuses.
16. **Apply a recipe, and fill like this one, server side and chat.**
    - `make_instances(db, recipe, target) -> Vec<Item>`, for the three targets in (3), built from the fill code in
        `work_items/fill.rs`: its empty-place detection, placeholders and short rows.
    - `fill_like(db, work_item) -> Vec<Item>`: the source's own definition copied into the places today's fill
        reaches. Fill now points the copies at the source; this changes that.
    - Commands: `apply-recipe {recipeId, target, run}` and `fill-like {id, run}` replace `fill-work-item`. Both make
        instances first, then queue the new ones when `run` is set, under one lock and one sync flush.
    - `infumap_work`:
        - `apply` takes `recipe`, a target (`table` with `column` and optional `rows`, `container`, or `items`) and
            `run`;
        - `fill` becomes fill like this one, taking `item` and `run`;
        - `run` with a recipe as `item` runs its instances, with `which`;
        - `status` on a recipe gives its counts.
        Previews count what would be made and queued.
    - The work explanation:
        - the convention: attach a recipe to the table or page it's applied to, and look there first for a column's
            recipe;
        - the usual way: add a recipe there, apply it to one row and run it, read that answer, adjust the recipe,
            then apply it to the column and run;
        - that "fill" copies a work item's definition and needs one still there;
        - if no recipe can be found for a column, propose a rebuilt one and wait for the user to confirm it.
    - Tests: each target; occupied cells skipped (a result, a note); rows given; short rows; nothing queued without
        `run`; fill like an instance with overrides and like a standalone work item; a recipe's own `{"attached":
        true}` never resolved for the recipe.
    - **Done 2026-12-12, uncommitted.** Full suite: 420 pass, the same 6 fail as after step 15. tsc clean. Not checked
        in a browser or with a real model.
        - `work_items/fill.rs`: `make_instances(db, user, recipe, ApplyTo)` and `fill_like(db, user, id)`, both through
            one `plan` and one `write` (one sync flush). `ApplyTo::Column` counts columns as a column input does (row
            items 0); column 0, a missing column, a row not of the table, a table given as a container, a work item or
            link given as an item, and a non-recipe are refused. An item counts as having one when any attached work
            item uses the recipe, overrides or not; for fill, only one defined the same way.
        - Commands `apply-recipe {recipeId, target: {tableId, column, rowIds?} | {containerId} | {itemIds}, run}` and
            `fill-like {id, run}`, returning `{count, skipped, queued}`.
        - `infumap_work`: `apply` (`recipe`; `table` + `column` by name or number + optional `rows`, `container`, or
            `items`; `run`), `fill` (`item`, `run`), `run`/`status` with a recipe as `item` meaning its work items
            (`which` allowed then). Each action now refuses fields that aren't its own.
        - Work explanation: the convention, the usual way with a recipe, what fill copies, and proposing a rebuilt
            recipe for the user to confirm.
        - **Deviations:**
            - Not "under one lock": queueing writes each work item under the lock itself, so instances are made and
                flushed under the lock, which is then released before queueing. Views briefly see them unrun. The
                command looks up the runner first, so with no runner it refuses before making anything; the chat makes
                them, then reports "Added N work items, but couldn't run them".
            - `fill-work-item` isn't removed: it's an alias of `fill-like` until step 18 replaces the button.
                `containerId` is gone from fill (apply covers containers); the client never sent it.
            - Fill now copies an instance's overrides (the plan), which step 15's interim fill didn't. The client's
                shift-drag copy still drops them (step 18, item 7).
            - Fill in a page laid out as a table fills the column, as in a table. Before, it attached a copy after each
                row's last attachment, which landed in different columns from row to row. The client's menu label
                follows.
            - A run or status on a recipe includes the work items of recipes inheriting from it, as `recipeCounts`
                does. Work items the chat can't change, under a container or using a recipe, are now counted in the
                run summary rather than skipped silently.
17. **Column inputs follow their cells (9).**
    - Client: Insert column and Delete column in `TableColumnContextMenu.tsx` remap `WorkInput::Column` next to
        `remapSortColumn`.
    - Server: `infumap_update`'s `columns` (`chat/update/plan/columns.rs`) remaps them for its moves, inserts and
        removals, with undo entries for the work items it changes.
    - Readers that aren't loaded in the client: choose between remapping on the server and asking it for the readers
        first, and record why in a comment.
    - A deleted column leaves the input broken, and a run of that work item fails saying which column went.
    - Tests: insert left of, delete, delete the column itself, and (server) move, for a work item reading the column.
    - **Done 2026-12-12, uncommitted.** Full suite: 423 pass, the same 6 fail. infusdk 26 pass. tsc clean. Not checked
        in a browser.
        - Decided: the server remaps (`work_items/columns.rs`, `remap_column_inputs`), for every work item of the user,
            trashed ones included. Readers can be on pages the client hasn't loaded, and only the server can carry a
            run's recipe stamp over, so a column that only changed its number leaves answers up to date (a recipe's
            instances included). Reason recorded in the module comment.
        - A deleted column becomes `WorkInput::DeletedColumn {table_id, index, name}`, JSON
            `{"column", "index", "deleted": name}`. It resolves to an error ("Column 2, "Questions", of the table was
            deleted…"), so the work item is out of date and a run fails with that message. Choosing a column with the
            dialog's stepper makes it an ordinary input again.
        - Client: the column menu's Insert column and Delete column call the new `remap-column-inputs {tableId,
            inserted | deleted, deletedName}` and remap loaded work items locally without saving, so an edit before
            the sync arrives doesn't send old inputs back. Only for tables on this server (`origin == null`). The
            dialog shows a deleted column as "Column “Questions” of Filings, deleted".
        - `infumap_update` `columns` remaps readers with the same mapping as its cell moves; `headersOnly` doesn't.
        - **Deviations:**
            - No undo entries for the work items. The table's undo is itself a column change, which remaps them back
                (tested). Entries of their own would apply twice, and `infumap_update` refuses work items anyway. A
                reader of a column left out stays "deleted" after undo; the result's warning names those readers.
            - Readers are remapped on pages outside the chat's grant: they change because their cells moved, not by
                the chat's choice, as the UI remaps readers on pages it hasn't loaded.
            - Not done: the toolbar's column count (hiding columns) and page/table conversion move no cells, so they
                don't remap. A drag of a whole column doesn't exist in the UI.
18. **Recipes in the UI.**
    - A recipe is drawn as a recipe, not as an unrun work item, with how many instances it has.
    - The recipe dialog: apply (to a column of the table it's attached to, to the items of its page, or a picked target),
        try on one row (the affordance decided here), run its instances (unrun, out of date, failed), "Detach all", and
        the counts.
    - The column header's menu: "Apply recipe…", listing the table's attached recipes first, and "Fill like this one"
        on a cell's work item, replacing "Fill this column" and "Fill every item here".
    - Instances' dialogs say which recipe they come from, and link to it.
    - Making a recipe: "Make this a recipe" on a work item with no answer, and a new-recipe entry on a table's or page's
        attachments.
    - Trash on a recipe with instances offers "Detach all" or "Detach recipes" first.
    - Copies follow (7) in the client's copy code.
    - [Manual recipe checks](../todo/work_items.md#recipe-ui)
    - **Done 2026-12-12, uncommitted.** Full suite: 427 pass, the same 6 fail (4 new tests: `bulk_tests.rs`, and
        `run_tests::running_a_recipe_queues_its_work_items_outside_the_trash`). tsc clean. **Not checked in a browser:
        none of the linked hand checks have been done.**
        - Item JSON carries `workRecipeInstances` for a recipe (instances, through recipes inheriting from it, not
            trashed). A recipe is drawn with a scroll marker, its name and "used by N work items", not dimmed.
        - Recipe dialog: counts (from `work-item-info`'s `recipeCounts`, read fresh), Run N not run / out of date /
            failed, Detach all, and "Stop being a recipe" when nothing uses it. Apply section: the attached table or
            page, or "Elsewhere…" (a picker); a column select (a number if the table isn't loaded); rows "Every empty
            cell" or "Only: <row>". Apply, and Apply and run. Run, Stop, Run stale and Detach result are hidden on a
            recipe's toolbar.
        - Decided, try on one row: the Apply section's row select ("Only: <row>"), which applies with `rowIds`. A
            separate "try" button would do the same thing with less control.
        - Column header menu: one row per attached recipe (the name applies, the play button applies and runs), then
            "New recipe…". "Fill like this one" is on a work item's own context menu, which is where a cell's work item
            is right-clicked; "Fill this column" / "Fill every item here" are gone.
        - Instances' dialogs label the archetype "Recipe" with a Show link that navigates to it.
        - Making a recipe: "Make this a recipe" in the dialog of a work item with no answer that isn't running; a
            "Recipe" entry after "Work item" in the right-click menu makes one attached to the table under the
            pointer, else the page, with input `{attached: true}`, and opens its dialog.
        - Trash: dropping recipes used by work items into the trash page holds the drop and offers Detach recipe
            (Enter), Detach all (those with no answer then get a copy of the recipe, so none is left broken), Trash
            anyway, or Cancel (they go back). Detaching is done before the drop is made again.
        - Copies: `makeWorkItemCopy` no longer resets an instance to its bare archetype, so overrides are kept as fill
            keeps them, and a standalone copy keeps its fields with no archetype; it clears run, stale, the count and
            the title.
        - **Deviations:**
            - Pulled forward from 19: `detach-work-items {ids? | recipeId?}` (server only; the chat action is still
                19's) and, new, `detach-recipe {recipeId}` (each direct inheritor gets the effective recipe's fields
                it doesn't override, and stops inheriting; answers stay up to date). `run-work-items` takes
                `recipeId`, with `stale` or `failed`, leaving trashed instances out.
            - [Recipe counts and trash](../todo/work_items.md#recipe-counts-and-trash-step-18)
            - The column menu lists only the table's attached recipes; another recipe is applied to the column from
                its own dialog ("Elsewhere…").
19. **Detach in bulk, server and chat.**
    - `detach-work-items {ids?, recipeId?}`: the per-item `detach` in `work_items/detach.rs`, looped under one lock,
        skipping (and listing, with why) work items with no answer and those queued or running. A recipe as an id is
        refused ("a recipe has no answer"). The inheritors check in `detach` stays as a guard: instances never have
        inheritors now.
    - Client "Detach all" (from 18) calls it. Check that open views get the replacements through container sync alone,
        with no leftover answer items or stale selection (step 13 had to fix the client's own path for this).
    - `infumap_work` `{"action": "detach", "item" | "items" | "container"}`, with a recipe as `item` meaning its
        instances, and a preview that counts what would be replaced and what skipped. The work explanation says detach
        needs no answers read.
    - Chat messages that send the model nowhere:
        - The answer refusal says "rerun it, or replace the work item with its answer": name `infumap_work` "detach".
        - `infumap_update` on a work item says only "This item can't be changed." (`changeable` leaves out
            `ItemType::Work`). Say why and what to use. Decide whether `moveTo` and `trash` should work on work items.
        - `write_explanation.md` still says "You can't yet move or trash items", which contradicts `infumap_update`'s
            explanation.
    - Tests: bulk detach with skips, a composite answer in a composite cell, links retargeted, the chat refusals.
    - **Done 2026-12-12, uncommitted.** Full suite: 428 pass, the same 6 fail. tsc clean. Not checked in a browser.
        - `detach-work-items` (from 18) now runs through `bulk::detach_each`, shared with the chat. It re-sends every
            recipe up each detached work item's archetype chain, so drawn counts follow. `detach::refusal` holds
            detach's checks (running, no answer, inherited from, an empty composite answer in a composite) without
            writing, so a preview counts exactly what a run leaves. Summaries group what was left: "Replaced 2 work
            items with their answers. 1 had no answer to keep; 1 was queued or running."
        - `infumap_work` `{"action": "detach", "item" | "items" | "container"}`: a recipe alone means its work items
            (not trashed); picked work items on pages the chat can't change are left and counted, named ones must be
            changeable. The preview names what it would replace (up to 10), says what it would leave and why, and
            warns "This can't be undone." The result gives `replaced` and `left` ([{item, why}], up to 50). The work
            explanation describes detach, says it reads no answers, and says it's the usual end, done when asked.
        - Chat messages: an answer refusal in a chat now names the work item's link and infumap_work "detach" / "run"
            (`Grant::unwritable_message`); the UI keeps "replace the work item with its answer". `write_explanation.md`
            no longer says items can't be moved or trashed. The update explanation says work items aren't changed by
            it, and that moving or trashing what one is attached to takes it along.
        - Decided: `infumap_update` still refuses every change to a work item, `moveTo` and `trash` included, now
            saying why and pointing at infumap_work. A move silently changes what its relative inputs read; trashing a
            recipe breaks its work items where the UI offers detach first; its fields follow rules update doesn't
            check. Reason recorded next to the check in `chat/update/plan.rs`. Easy to relax for `trash` of
            non-recipes if wanted.
        - Client, sync alone: checked by reading, not in a browser. The replacement arrives as an upsert of the same id
            with a new type, and `applyWorkAnswer` already dropped the old answer's subtree. Found and fixed: focus and
            selection through the answer ({answer, work item}, or {answer, link}) were left naming the gone answer, so
            the sync fallback dropped focus to the page and selection went stale. Now a detached answer is recorded as
            a `ReplacedAnswer` with `detached`, and `moveOntoReplacedAnswers` moves them onto the replacement, as the
            client's own Detach path does.
        - **Deviations:**
            - A recipe among the ids of `detach-work-items` is skipped with "A recipe has no answer.", not refused for
                the whole call: the rest are still detached. (Through the chat, a recipe among several items is still
                refused, as run refuses it.)
            - [Sync after bulk detach](../todo/work_items.md#sync-after-bulk-detach-step-19)
            - Instances are untitled, so a chat names them "untitled work item" (on their row): existing behaviour,
                not changed here.

## Keep the current answer limits

Leave both constants in [`answer.rs`](../../infumap/src/web/routes/command/work_items/answer.rs) for now.

- `MAX_ANSWER_ITEMS` is 1,000 per answer. The root, rows, cells and stored placeholders all count, so a
  table can reach the limit well before 1,000 rows.
- `MAX_ANSWER_DEPTH` is 3, enough for a table, its rows and their cells. Revisit depth if page answers
  introduce further nesting.

## Background: the brainstorm (2026-12-08)

### The problem

A chat reads too much to keep it all in its context. Every `infumap_get_fragment` read stays in the transcript,
which only grows (we keep it append-only so the prompt prefix stays cached), so 200 documents won't fit in 64k. The
output side has the same problem: an answer per item that comes back into the chat has to be written out again by
the model to reach Infumap.

Cases that motivate this:

1. **Rename ~200 press-release PDFs** to start with `YYYYMMDD_`, the date read from each file's text.
2. **Summarize each press release** and make a table of the summaries.
3. **Deep research** where the user sees a high-level plan, cuts parts, adjusts others, and asks for more detail
   elsewhere, then runs it.
4. **A deep dive on one point:** fetch every press release from a company's website into Infumap (one table per
   year), ask one question of every release, and combine the answers into one cited document.

### The idea

Anything run in a context separate from the chat (one request per item, a sub-agent, a fetch) is a **work item**,
stored in Infumap.

- A work item has an instruction, inputs, a status (complete or not) and a result.
- It is run from the UI or by a chat. A chat can make several kinds of work item.
- The working is always stored as work items, so it can be seen, edited, linked and searched, and it outlives the
  chat.
- Dependencies are expressed by the hierarchy and ordering, or by input references (see Work items resolve to
  their result).
- A plan is a tree of work items that the user edits with Infumap's ordinary editing (move, cut, reorder, nest,
  link) between runs.

### Why Infumap and not a harness

Agent harnesses do something similar: coding agents plan with a todo list and hand work to sub-agents; deep
research products show a plan to edit once before running; per-row AI columns (Elicit, Clay, Airtable, Notion) are
the established form of "the same question of every item".

What Infumap adds:

- **The plan editor already exists:** moving, nesting, cutting and linking items. A harness would have to build
  one.
- **Results sit among their sources:** a summary next to its release, searchable, linkable from a document.
- **Citations are a chain of links:** a claim in the result links to a per-item answer, which links to the source
  item, which links to its URL. For research this may be the most valuable property, and harnesses rarely keep it.
- **Intermediate state is visible.** For research and document work the check is a person reading intermediate
  results; coding agents can check themselves with tests.

Infumap should compete on the storage and the UI, not on agent cleverness: keep the run loop simple and
predictable (one bounded request per unit) on a local model.

### AI columns, and why they don't fit as they are

In those products a column is an instruction and an answer type, a row is a source item, and a cell is that row's
result, with its own status. They share:

- explicit inputs: a reference to a named field, or the row's own content;
- per-cell status: a failed cell doesn't fail the column; re-run a cell, a column, or only new rows;
- dependencies within a row as column references (Clay chains domain → website → question → score);
- evidence per cell (Elicit: click a cell for its supporting quotes);
- cost control before running (conditions, visible credits);
- no combining across rows: that is a separate feature.

They don't fit Infumap as they are: in an Infumap table each cell is empty or holds an explicit item, and items can
be taken out of a table and live on their own (cells are attachments). A column that generates its cells implicitly
breaks that. The idea below gets the same effect with explicit items.

### Work items resolve to their result

The current leading idea, from 2026-12-08; it changes several points below.

- **A work item resolves to an item of any type.** Before it runs it appears as an unrun work item. Once run it
  appears as its result (a note, a table, a page, a composite…), with a marker (a triangle) the user clicks to get
  at the work item: instruction, inputs, run, status. This is like how link items render as their target.
- **Shift-drag duplicates the work item** (instruction and inputs) **without its result.** That makes "the same
  question of every row" easy, as in the AI-column products, with every cell still an explicit item.
- **It is a spreadsheet formula:** the cell shows the value; click to see or change the formula.

#### What follows

1. **Where the result lives.** A link's target has its own home; a work item's result needs one too.
   - **The work item holds its result as its one child** and renders as that child (leaning this way). A re-run
     sends the old child to the trash (undoable) and puts in the new one. Dragging the result out leaves a plain
     item, like "paste as value". No other item type changes, and results can be any type, including a page with
     its own subtree.
   - **Any item can carry a recipe:** the work-item fields live on the result itself. No hidden child, but every
     type gains fields, and an unrun work item has no result to be, so needs a placeholder type.

   Either way this is probably a new `ItemType`, as `Link` is, which reverses the "possibly no new type" lean in
   Chats are close to work items.
2. **Inputs must be relative, or duplication doesn't work.** A work item that names its source by absolute link
   reads the same press release in all 200 copies. It needs relative references, as spreadsheets have (`A1` versus
   `$A$1`):
   - "the item I'm attached to": the row item, for a work item in a table cell;
   - "the cell in column X of my row";
   - "my parent".

   Absolute links remain for things like a combine step reading a whole table.
3. **Fill.** Shift-drag doesn't scale to 200. Fill puts a copy of a work item in the same column of every row, or
   attached to every item in a container, skipping places already filled: spreadsheet fill-down. It is one
   operation, so a chat asks for it in one call instead of writing 200 items.
4. **It works outside tables.** Table cells are attachments, so a work item attached to each PDF on a page is the
   same structure. Press releases don't have to move into a table first.
5. **Several design points get simpler:**
   - **Covering a set** (design point 1): fill and many small work items replace one work item with internal units.
     Each work item is a unit on the queue with its own status, so per-cell status, resuming and "run all unrun in
     this selection" come for free.
   - **Dependencies** (design point 3, open question on hierarchy): input references (column B reads column A in the
     same row; a combine step reads a column), not the tree.
   - **Tool steps** (design point 5): a fetch work item with a URL resolves to the fetched `.md` item. A column of
     URLs filled with fetch work items is the acquisition step.
6. **What it doesn't cover:**
   - **Changes to other items.** A result is an item, not a change. The rename is still a date column, then a
     separate template update that goes through review (design point 4).
   - **Re-running over corrections.** If the user fixed a wrong result by hand, a re-run would overwrite it. A work
     item should notice its result was edited since its run, and skip or ask.
   - **Telling markers apart.** The work-item marker must differ from the link marker, since a result can itself be
     a link. It also needs visible states: unrun, running, failed, stale.
   - **Logs.** A single request per cell needs only its last request and answer kept on the side. A work item that
     runs a whole conversation needs a transcript, and Storage applies.
7. **Chats.** This weakens "a work item is a chat with no human turns". The work item is its own type that resolves
   to its result; chats stay query items. A chat creates, fills and runs work items, but isn't one. Follow-up
   questions on a result could come back as "open a chat about this work item".

Mapping the cases:

- **Rename:** fill a `date` work item into an attachment of each PDF (or a column of a table of them), run them,
  then a template update `{date}_{title}` over the results, reviewed in the approval preview.
- **Summarize each into a table:** a table of the releases, a `summary` work item filled down a column.
- **Deep dive:** fetch work items filled down a column of URLs; a question work item filled down the releases; a
  combine work item reading the answers column by absolute reference, resolving to a document page.
- **Deep research:** plan work items resolving to pages of child work items (design point 12).

### Design points so far

Raised in discussion and not rejected; none decided.

1. **One work item covers a set of items.** *Superseded by fill (Work items resolve to their result, point 3): many
   small work items, made in one operation.* If each press release needs its own work item, a chat writes 200 of
   them: the output-token problem again, plus clutter. A work item runs its instruction over a container's items
   (or several containers), with one result per input. The natural result is a table: one row per source item, one
   column per answer field, plus a link to the source.
2. **Answers have a declared shape,** e.g. `date` as `YYYYMMDD` or `unknown`, plus `evidence`. The server checks
   each answer against the shape and marks failures. That also limits prompt injection: the worst a malicious
   document can do is give a wrong answer in its own row.
3. **Inputs are explicit:** the instruction, the items it links to, and the results of the work items it names.
   Nothing is inherited implicitly from the tree, which would gradually rebuild the big context this is meant to
   avoid. Explicit includes relative references ("the item I'm attached to"), which duplication needs.
4. **Writes outside the work item go through review.** A work item writes only its own results (including its
   results table). Changing other items, such as the rename, goes through a chat's `infumap_update` with the
   approval preview. A bulk form avoids the model copying 200 links and titles: a template applied to the
   results, such as `"title": "{date}_{title}"`. Whether the template lives on `infumap_update`, on `infumap_add`
   (rows from results) or on the work item is open.
5. **Tool steps alongside model steps.** The model is needed for judgment: finding a site's press releases (listing
   pages, pagination, which links are releases), answering, combining. Going from a URL to a stored item is
   mechanical (fetch, take the main content, convert to markdown, store with its source URL) and needs no model.
   A model step can produce a structured list (of URLs) that a tool step then fans out over.
6. **The item shape is the contract between fetching and analysis.** An item added by hand (a page web_fetch
   couldn't get) looks the same as a fetched one: a markdown text item, or a file for a PDF release, with its
   source URL and date in the same fields. Analysis doesn't care how an item got there.
7. **Source URL is a fetched item's identity,** so a run that stopped resumes without duplicates, and running again
   later fetches only what's new.
8. **Per-item answers carry relevance, an answer and evidence** (a short quote and a link). Most releases are
   irrelevant to a narrow question; dropping them before combining keeps the combine step small and honest.
9. **Grouping doubles as the combine tree.** With 300 answers, one combine step may not fit a context. With a
   table per year, combine each year, then the years.
10. **The model's side of the contract is narrow.** The user gets the full flexibility of the item model; the model
    writes a few work-item shapes and treats the rest as data. Every extra structure is another way for a local
    model to get it wrong.
11. **Staleness needs a rule.** A result is marked stale when its instruction or inputs change after it ran; the
    user decides what to re-run. Re-running down the tree automatically would spend GPU hours without asking.
12. **Work items can create work items** (a plan step whose result is child work items). This is where deep
    research gets its power. It needs limits on depth and count, and review before the children run.

### Chats are close to work items

Written before Work items resolve to their result, which weakens it (point 7 there). Kept for the precedents and
for how chats might host follow-up questions.

A chat already is an item, a query item (`ItemType::Search`, stored as `"query"`, `QueryItem` on the client), and
already has most of what a work item needs:

- an instruction and context: the message, scope, attached pages, context chips;
- runs that the user can step away from, reattach to and cancel, which record what the model was given (`runs.rs`,
  `research.rs`);
- a status: running, complete, cancelled, error, interrupted;
- a log: the transcript, which only grows;
- a result: the answer, and items the chat writes;
- a UI showing activity, tool calls and approvals;
- a precedent: research runs are a separate-context job that a chat starts.

So a work item might be **a chat with no human turns**: a fixed instruction, explicit inputs, a declared answer
shape, run to completion. A chat is a work item with a human in the loop. What follows from that:

- **Possibly no new item type.** Extending the query item avoids touching storage, serialization and conversions,
  and reuses the running, the activity UI and the transcript.
- **Follow-up questions on a step's result, in place.** Open a work item and ask "why X?" or "dig further into the
  third point": the interactive refinement wanted for deep research, for free.
- **The chat is the natural planner.** A chat creating work items is design point 12 in a form that already
  exists.

Where the fit breaks:

1. **Per-item units aren't chats.** A work item over 200 releases is one chat-like thing (instruction, log, status,
   results table). Its 200 units are single requests whose answers go into the table. Making each one a chat would
   bring back 200 items and 200 transcripts.
2. **Editing.** A chat's setup is fixed so its prompt prefix stays cached, and a sent message can't be edited. A
   work item's instruction is meant to be edited and re-run. Recording each run as a new entry in the transcript
   fits both; staleness is then defined per run.
3. **Unattended mode.** A chat stops to wait for approvals. A work item never does, and writes only its own results.
   That can be a mode on the same type, but a work item must never be able to end up waiting for approval at 3am.
4. **Running.** `runs.rs` was built for one conversation turn. Unknown whether it can host a long run that leases
   units, survives a server restart and spreads across machines; the leases may need to live inside a run, or a run
   may need to become a queue consumer.
5. **Where they live.** Chats live on the Queries page and in chat history; work items would sit in the research
   tree among content. Query items have their own workspace flag and renderer; unknown how well one behaves placed
   on an ordinary page.

### Search, chats and the query type

How it works today:

- One type with three names (above). The drift suggests the concept moved after the name was chosen.
- The item stores almost nothing: a title. What it shows depends on a mode kept only in the client
  (`QueryMode`: `search` | `chat` | null), plus a global input-mode toggle.
- A search is transient: running one clears the chat view (`clearQueryChat`), and results aren't stored unless
  materialized into items.
- A chat is persistent: its transcript is the record, its setup is fixed, and it has history on the Queries page,
  with first-turn archiving.

So one item stands for two things with opposite lifecycles: a live thing you re-run, and a record of what
happened.

**The case for one type:** to the user both are "ask something of my stuff", with one input box, the same scope
and profiles, and a toggle; searching then chatting is a natural flow. They can be read as one concept, a run over
your items, with modes: search (no model), chat (human turns), task (no human turns), map (over a set). On that
reading "query" means "an inquiry" and work items are two more modes.

**The case that it's conflated:** the difference that matters is workspace versus record, not search versus chat.
The input box is transient and could live anywhere; what a run leaves behind is what deserves an item. The query
item tries to be both, hence search results that vanish, chats that need archiving, and an item whose identity
changes once its first message is sent. Work items sharpen this: they are almost all record.

Whatever the answer, a mode decided at runtime and kept only in the client is wrong for work items: the UI, the
runner and the staleness rules depend on what an item is, so it must be stored on the item.

Two shapes to weigh as part of the work-item design (not before it, since work items are what strains the type):

1. **One type with a stored kind:** search | chat | task | map. Search stays transient, the rest are records.
   Least disruptive, and reversible.
2. **Separate workspace from record:** the input box is UI, not an item, and each run leaves its own kind of item (a
   chat, a work item, a results page). Cleaner, but it means migrating existing query items and their transcripts,
   and reworking the Queries page.

Leaning towards 1; the cost of 2 hasn't been looked at closely (the Queries page and history code).

### Storage

The general model: object-store-backed items are immutable once created, partly because, depending on
configuration, the object store may hold each object three times. Chats that can be continued, and work items that
are re-run and edited, don't fit that.

How chats are stored today:

- **A live chat** is a query item plus a local transcript, `data_dir/user_{id}/chats/{id}.chat`, append-only, not in
  the object store.
- **Saving a chat** writes the transcript as an immutable `.chat` Text item (`CHAT_TRANSCRIPT_MIME_TYPE`) through
  the object store, and deletes the query item.
- **Continuing a saved chat** copies the whole saved transcript into a new live transcript, and records the source
  ids (`{id}.sources.json`).

So each save → continue → save stores the whole transcript again, up to three times, and storage grows with the
square of the conversation's length for a chat that is returned to. Old copies stay behind.

What belongs where:

| Data | Behaviour | Where |
|---|---|---|
| fetched sources, attachments, files | big, written once | object store (fits) |
| status, instructions, per-item answers, combined reports | small, changing | itemdb |
| transcripts, run logs | big, only appended to | nothing fits well yet |

- **Work-item results live in itemdb as notes:** table cells for per-item answers, a document page of notes for a
  combined report. A re-run replaces them in place, the user can edit them, and nothing goes to the object store. A
  report as a `.md` Text item would create a new object on every re-run.
- **Never copy a whole transcript into the object store again.**
- **"Save" stops being the moment a chat becomes durable.** A chat or work item stays live. Durability comes from
  either:
  - **backing up `chats/`:** simpler, and extends the backup system already in use (leaning towards this); or
  - **immutable segments in the object store:** each run or session appends a new object and the item lists its
    segments. Only new data is stored, never re-copied, and continuing adds a segment. Costs: segment lists,
    cleanup when a chat is deleted, perhaps compaction.
- **An explicit export stays:** an immutable `.chat` or Markdown item made on request, as a frozen copy.
- Keep transcripts out of itemdb: they can be large, and itemdb is believed to be held in memory and replayed from
  its log on start (not checked).

### Running

Runs take tens of minutes to hours (hundreds of fetches and model requests); the user will run them overnight, and
later spread them across two machines.

- **State lives in items, not in a run's memory,** so runs resume, show progress and can be cancelled.
- **The runner is a queue, not a loop.** Each unit (one fetch, one per-item question, one combine) is independent
  and claimed by a worker with a lease that times out, so a dead worker's unit goes back in the queue. Running a
  unit twice replaces its result. More machines are more workers.
- **Unattended runs never stop to ask.** A failure is recorded on its item and the run carries on; the user re-runs
  failures in the morning. This depends on design point 4.
- **Spreading across machines might not need Infumap.** Chats reach the GPU through the gateway (`/llm/v1`). If the
  gateway can spread requests across llama-servers on both machines, Infumap needs only a setting for how many
  requests to send at once. Unknown whether it can today.
- **Cheaper first: more slots on one GPU.** llama-server runs with `-np 1`. Per-item requests are a few thousand
  tokens, so e.g. 4 slots of 16k would batch them on the same GPU. The main chat needs the full 64k, so this may
  mean a second llama-server instance for per-item work, if VRAM allows.
- **The main chat's cache is lost once per run:** with one slot, per-item requests push it out, and the next chat
  turn reprocesses the whole context.
- **Instruction first, document last** in a per-item request, so the shared prefix stays cached across items.
- **The transcript keeps the instruction and the per-item answers,** not every prompt.

### Fetching

The user is working on fetching separately. web_fetch already drives a real browser; where it fails, the user adds
pages by hand (design point 6). Hundreds of fetches need rate limiting and a sensible User-Agent.

### Open questions

- **Work items as a new `ItemType`, or query items.** Resolving to a result, as links do, points to a new type like
  `Link`. A new type is the most invasive change in the codebase (storage, serialization, rendering, conversions,
  the chat's field tables); how much the link machinery (rendering through to another item) can be reused decides
  the cost.
- **Where a result lives:** the work item's one child, or recipe fields on the result itself.
- **The form of relative references:** which ones (attached-to, my row's column X, my parent), how they are written,
  and what happens when the work item is moved somewhere they no longer resolve.
- **Fill:** its targets (a table column, every item in a container, a selection), what counts as already filled,
  and whether new rows are filled automatically later (leaning no: explicit items).
- **A result edited by the user,** then re-run: skip, ask, or keep both.
- **The marker and states:** distinct from the link marker; unrun, running, failed, stale.
- **What a work item keeps of its runs:** last request and answer, or a transcript.
- **What a query item stores about what it is:** one type with a stored kind, or workspace separated from record.
  See Search, chats and the query type.
- **Whether `runs.rs` can host long runs** with leases that survive a restart, or runs need to become queue
  consumers.
- **How a query item behaves on an ordinary page,** outside the Queries page.
- **How chats become durable:** backing up `chats/` or immutable segments. Depends on the next question.
- **Are live chats backed up today?** `create_raw_backup` covers only the items and user logs, so as far as seen,
  losing the data directory loses every live chat. Check whether anything else backs up `chats/`.
- **How backups would handle large, growing transcripts:** a full copy each cycle may be fine for a few chats but
  not for hundreds of work-item logs.
- **What happens to existing saved `.chat` items and the save/continue flow** once saving stops being how chats
  become durable.
- **"Work item types" meaning templates** (instruction, answer shape, allowed tools) overlaps with the Prompts
  page. Keep the two meanings apart.
- **What hierarchy means:** children before parent for decomposition; whether sibling order is a dependency or
  just display (one GPU slot runs one thing at a time anyway). A dependency across branches doesn't fit a tree;
  links could express it later.
- **What other moves mean:** dragging a work item into a composite, attaching it to another item, linking to it
  from elsewhere. Each needs a defined meaning or an explicit "means nothing".
- **Long answers:** summaries make results tables large, and the chat's view of results has to be capped.
- **Research runs** (`research.rs`) are already separate-context jobs; they could become work items or share their
  machinery.
- **Later, not first:** read-only tools inside a per-item request for documents longer than a context; full
  sub-agents if a task needs tools. Per-item requests never get write access.

### Check before building

1. **Instruction quality on the local model.** A per-item request doesn't see the conversation, so the instruction
   must stand alone. Try the date question by hand on about 10 press releases, including which date counts
   (dateline, embargo, dates in the body).
2. **Site discovery on the local model.** Finding a site's releases is the step to trust least; try one or two real
   company sites.
3. **Gateway routing** across machines, and the gain from more slots on one GPU.

### A possible first slice

Agree the concept, then build narrowly:

- a work item type that resolves to its result: one model request over its inputs, a declared answer shape,
  resolving to a note (itemdb, replaced in place on a re-run);
- relative input "the item I'm attached to", and absolute links;
- shift-drag duplication without the result, and fill over a table column or a container's items;
- run from the UI (a selection, or all unrun) or by a chat tool, on the queue, one work item at a time;
- the template write that turns results into a rename.

This covers cases 1 and 2. Other result types, column references, plans that create children, staleness, tool steps
and the combine step follow once it has been used.
