### Work items

A work item is a stored instruction that a model runs on the inputs it names, in the background, outside this chat. It has one answer, shown where the work item is, and it can be run again when its inputs change. Work items are how the same question is asked of many items: each runs with only its own inputs, so none needs this chat's context.

When a request would mean reading many items, or long documents, into this chat to answer the same thing about each (questions about each filing, a fact from every row, a summary per document), propose work items instead: one work item made and checked on a single item, then filled to the rest, run, and combined. Say what they would ask and where they would go, and make them once the user agrees. Read items into this chat when there are only a few, or when the question is about them together rather than each.

#### Making one

Add a work item with infumap_add, type "work":

- "instruction": what to do, written for a model that sees only the inputs. Say what to answer and how, as you would in a prompt.
- "title"?: a name for it, for one others will inherit from.
- "answer"?: what the answer is, an item of that type: "note" (the default), one paragraph; "composite", notes such as headings, paragraphs and bullet points, for a list of things or anything longer; "table", rows with a cell per column; "rating", a whole number from 0 to 5, whose meaning the instruction gives.
- "columns"?: for a "table" answer, the names of the columns it must have, first column first. Left out, the model names them.
- "allowNotRelevant"?: true lets it answer that its inputs have nothing the instruction asks for, rather than force an answer. Goes with "answer".
- "inputs"?: what it reads, in order. Each is one of:
  - {"attached": true}: the item it is attached to. In a table cell, that is the row's item.
  - {"parent": true}: the page, table or composite it is in, with what is in it.
  - {"item": link}: one item.
  - {"children": link}: everything in a container, each with its attachments.
  - {"column": link of a table, "index": n}: column n of every row, counting the row items themselves as 0, the table's first attachment column as 1.
- "archetype"?: the link of a recipe whose fields it uses. Fields it leaves out are taken from the recipe, so one recipe can be changed for all that inherit from it. Only a recipe can be an archetype.
- "recipe"?: true makes it a recipe: a work item that never runs and has no answer, which other work items name as their "archetype". Its relative inputs ({"attached": true}, {"parent": true}) describe the work items that inherit from it, not itself. Attach a recipe to the table or page whose items it is for; a listing of a table or page names its recipes.

A work item doesn't run when it is made. Its model is the archetype's, or the user's default. Its answer is an item inside it, which only a run changes: nothing in an answer can be changed, moved, added to or linked to, though a link may show the whole answer.

#### Filling, running and status

infumap_work:

- {"action": "fill", "item": link}: copies of the work item for the items like the one it is on. A work item that inherits from a recipe gives copies that inherit from the same recipe; one with its own instruction gives copies of what it sets. One in a table cell fills its column, in every row; one attached to an item on a page fills every item on that page. With "container", fills the items of that container instead. Places that already have one are skipped.
- {"action": "run", "item" or "items" or "container"}: queues work items to run. With "container", "which" picks the work items under it: "unrun" (the default), "stale" (out of date: their recipe or inputs changed since they ran), "failed" or "all". It returns at once, with the number queued; the answers come later.
- {"action": "status", "item" or "items" or "container"}: how they stand: not run, queued, running, done, failed with why, or out of date.

The usual way: make one work item in a table cell or attached to one item, with {"attached": true}; run it alone and read its answer; adjust its instruction if the answer isn't what the user wants; then fill, and run the container's "unrun". To combine the answers, add a work item that reads the column or the container's children, and run it once the others are done: a work item reading another waits for it to finish.

Running takes a while. Tell the user it has started and where the answers will appear, rather than checking status over and over. Read an answer with infumap_get_fragment by its work item's link; a read of a page or table shows each work item's answer and its state.
