# Work items and recipes

Step numbers refer to the [original plans and implementation notes](../done/work_items.md).
The v1 pipeline and the recipe plan both used step 15.

## Work item review follow-up

### Verify the stuck spinner in a browser

The reported symptom was a visible answer with the work item still spinning. A deleted answer could block
the whole view's sync request, including the update that says the run finished. That failure is fixed, but
the original symptom hasn't been reproduced in a browser.

- Keep a table or composite answer visible in one view. From another view, rerun the work item so the old
  answer disappears or changes type. Also try detaching it while the first view is open.
- In the first view, check that the spinner stops, the old answer disappears, and an unrelated edit on the
  same page arrives without a reload. Repeat with the answer visible through a link.
- If the spinner persists, check whether the server sent the final run status and whether the client applied
  it. See [container sync on the server](../../infumap/src/web/routes/command/mod.rs) and
  [`performContainerSync`](../../web/src/server.ts).

### Make answer replacement atomic when ItemDb supports transactions

Deferred. The [runner](../../infumap/src/web/routes/command/work_items/runner.rs) builds and validates the new
answer before touching the old one. The risk starts in `replace_answer`. It removes the old contents, writes
the new items and only then does the runner save the final status. A crash or failed write between those
operations can leave a partial answer and a run still marked as running.

Commit the removals, additions, updates and final run status together in the
[`ItemDb` log](../../infumap/src/storage/db/item_db.rs). After a failed write or restart, the previous answer
should remain intact unless the complete replacement and its final status were committed. This also applies
when a rerun keeps the answer's root ID or returns “not relevant” and removes the answer entirely.

## End-to-end checks

### Answers are items

14. **Check end to end on a local model and on a hosted one through OpenRouter.** Write down what broke.
    - A note answer.
    - A composite list (the vegetables, and the gibberish).
    - A table with and without fixed columns.
    - A rating.
    - Not relevant.
    - A refused answer that the retry fixes.
    - A re-run replacing the answer.
    - Stale.
    - Detach on a page, in a table cell and in a composite.
    - A chat that adds, fills, runs and reads.
    - Markdown and page export.

### Investor pipeline

The pipeline waits for [steps 10–13](../done/work_items.md#answers-are-items-agreed-2026-12-11)
and [step 14](#answers-are-items) so it doesn't get built on answers stored as fields.

15. **Try the investor pipeline end to end** on real filings: questions per filing, a master list, an extract grid
    of filings × questions, and a summary per question. Write down what broke. The master list is a combine step
    reading the questions with `children`. Without rounds it has to fit the budget, so split it by year if it
    doesn't.

### Recipes

20. **Check end to end, local model and OpenRouter.**
    - A chat that adds a recipe to a table, tries one row, applies it to the column and runs it, reads one answer, and
        detaches all without reading the rest.
    - Later, in a new chat, new rows added and the recipe applied to them, the model finding it on the table.
    - The same from the UI, and on a page's items.
    - A column inserted to the left of a column a combine work item reads, and that column deleted.

### Recipe UI

- Check by hand: making a recipe on a table, a trial row, applying to the column and running, fill like a cell,
    re-running stale ones, Detach all, applying again after everything is detached, the same on a page's items,
    and a table converted to a page and back with its recipe.

## Other checks and gaps from the implementation notes

### Chat and approval

- Untested: the approval preview in the UI under "always ask".

### Answer storage

- Still to check: every caller of `is_container_item_type` (about 30) has to decide whether a work item counts.
  Stamps, for one, must keep leaving answers out (see point 7 in [the answer design](../done/work_items.md#what-changes)).

### Answer rendering and gestures

From steps 12–13 of the [answer plan](../done/work_items.md#answers-are-items-agreed-2026-12-11).

- Known gaps: column resize on a table answer is blocked (no edit hitboxes). Answers have no title, so a table
    or composite answer's line in a list or cell is an icon only, and a table answer's empty title line puts
    the triangle above its box. Rows that wrap overflow a table answer's starting height. Not checked: a page
    popup holding answers, or a type-change re-run with the answer open in a popup.

- Not offered, still doing nothing on an answer: paste, files dropped from outside (they land on the page),
    column resize. F2 on a composite answer offers Detach, but then does what F2 on any composite does: nothing
    visible (its title editor only exists for a titled composite).
- The pending icon sits just right of the triangle, over the answer's top padding; on a one-line note it
    touches the first letter.

### Recipe counts and trash (step 18)

- The drawn count can lag. The recipe is sent again after apply, fill like, and the bulk commands; other
    changes (a shift-drag copy of an instance, an instance edited to another recipe, one trashed) show only
    when the recipe is next sent. So the trash offer, which reads the drawn count, can be missed for a
    recipe whose only instances were just copied by shift-drag. The dialog's counts are always fresh.
- The trash offer is for a drag into the trash page only (the only way to trash). Not covered: a recipe
    inside a page or table dragged to the trash, a recipe whose only users are recipes inheriting from it
    (they're not counted), and `infumap_update`'s `trash` from chat (it allows it, as the server does).

### Sync after bulk detach (step 19)

- Not verified: a view that watches a composite answer as a container (its notes shown) after the answer
    id is gone; the subscription should drop with the visual element, but sync of a missing container
    wasn't traced.

## Deferred work

Later, not in v1:

- combine rounds, done automatically when the inputs exceed the budget;
- a request order with the document first, with the runner grouping cells by source so each document is cached once
  for many questions;
- an evidence answer (cells holding links to input items, checked by the server);
- re-runs that merge into a table answer, keeping its rows and columns added to it (see [Table answers](#table-answers));
- page answers (see [Pages, next](#pages-next));
- an agent kind;
- several slots or a second llama-server;
- "Ask about this" from a work item into a chat.

### Chat

- **Later:**
  - "Ask about this" opens a chat with the work item handed over.
  - An agent kind of work item, which needs several tool steps, would use the chat's tool loop headless, with its
    transcript as its log.

### Table answers

10. **Not in this plan: re-runs that merge.** Keeping a table answer's rows across re-runs, so columns added to it
    survive, is the step beyond this. Read-only answers with Detach don't block it.

### Pages, next

The numbers below refer to [the answer design](../done/work_items.md#answers-are-items-agreed-2026-12-11).

Out of this plan, built after it, and planned for in it:
- A page answer's layout is the user's choice, like a table's columns, defaulting to document. Document, list and
  grid layouts need no positions. A spatial layout gets automatic placement, not positions from the model.
- A page can be opened and worked in, so read-only has many more gestures to cover: dragging, resizing, typing to add
  items, pasting. The position-based check (4) is what's meant to cover them.
- An open page answer, the back history and bookmarks all point at the answer's id, which re-runs keep (5).
- A page answer can hold pages, so the caps (1) matter.
- Work items inside answers (a work item that plans and splits a task) stay out even then. That's agent territory.
