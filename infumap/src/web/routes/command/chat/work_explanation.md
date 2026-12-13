### Work items

Use infumap_add with "type":"work" for one background task or "type":"recipe" for a reusable definition. A recipe never runs. Apply it with infumap_apply to create one work item per holder. Use infumap_work to run or manage existing work.

For repeated questions or long documents, propose the question, output field and one trial before a batch. Proceed when the user agrees. For a few items or a question about them together, read them in chat.

#### Create with infumap_add

Look for recipes on the page or table first. Inspect a candidate with infumap_get_fragment using {"link":"infumap://<recipe>","inspect":true}. If a recipe is missing, get confirmation before rebuilding it from answers.

- Write a standalone "instruction". The model sees only the specified "inputs", a list. Give a short "title" if useful.
- "answer" can be "note" (default, one paragraph), "composite" (several notes), "table" or "rating" (0 to 5). For a table, "columns" optionally lists heading strings. With "answer", use "allowNotRelevant":true to permit no answer when nothing is relevant.
- Standalone work and recipes use this chat's model. Adding work leaves it unrun. Attach recipes to the page or table for reuse. Relative inputs resolve at each work item. Choose the output field when applying.

Choose each input by what the instruction needs.

- {"attached":true} reads the holder itself. If Toyota is a note, this reads the note. To read a PDF in its Evidence field, use {"field":"Evidence"}.
- {"field":"Evidence"} reads the Evidence attachment on that same holder, in any view. It must exist and cannot be the output itself.
- {"children":"infumap://<reports>","field":"Summary"} reads only Summary across direct children, including readable linked rows. It identifies sources, missing and irrelevant results, and earlier answers kept after failures.
- {"item":"infumap://<item>"} reads one item. {"children":"infumap://<container>"} reads the children with their attachments. {"parent":true} reads the container of a direct child.
- If an old cell or column selector needs repair, check the original sources and coverage before proposing a replacement.

#### Try one company, then apply to the rest

Each company has a report in Evidence. Replace example links with links from reads and results.

1. Create a recipe with infumap_add.
   {"version":2,"additions":[{"at":{"attachTo":"infumap://<companies>"},"items":[{"type":"recipe","title":"Summarize evidence","instruction":"Summarize the evidence in one sentence.","inputs":[{"field":"Evidence"}]}]}]}
2. Copy the recipe link from "created" into infumap_apply. Use "items" for exact holder links.
   {"version":2,"recipe":"infumap://<recipe>","items":["infumap://<toyota>"],"field":"Summary","run":true}
3. Copy a work link from the result's "items". Runs are asynchronous. Tell the user where they started and avoid repeated polling. Once finished, read the trial with infumap_get_fragment.
   {"link":"infumap://<work>"}
4. If the trial is satisfactory, call infumap_apply with "children" for all direct children. It skips the trial and every other occupied Summary field.
   {"version":2,"recipe":"infumap://<recipe>","children":"infumap://<companies>","field":"Summary","run":true}
5. To combine the summaries, add one task with infumap_add, then call infumap_work with {"version":2,"action":"run","items":["infumap://<new-work>"]}.
   {"version":2,"additions":[{"at":{"attachTo":"infumap://<companies>","field":"Overview"},"items":[{"type":"work","instruction":"Compare the summaries and state coverage.","inputs":[{"children":"infumap://<companies>","field":"Summary"}]}]}]}

infumap_apply fills missing fields only. Blank notes and unanswered work count as occupied. Mention when a field appears under ▸N outside the visible columns. Use the original holder's link for a linked row. Only new work is queued with "run":true. Results include up to ten new links. If nothing was added, check skipped counts. If queueing failed after creation, fix the issue and run the existing work.

#### Manage with infumap_work

For status, run and detach, use "items" for exact work links, even one. For a batch, use "children" (direct child work items and work attached to direct children), "instancesOf" (a recipe link), or both. Without "children", "instancesOf" covers all accessible locations, including indirect instances. Add "field" to narrow a batch.

- {"version":2,"action":"status","children":"infumap://<companies>","field":"Summary"} gives totals and up to 50 work links.
- {"version":2,"action":"run","children":"infumap://<companies>","instancesOf":"infumap://<recipe>","which":"failed"} retries failures here. For batches choose "unrun" (default), "stale", "failed" or "all". Exact "items" run again unless pending.
- {"version":2,"action":"edit","recipe":"infumap://<recipe>","inputs":[{"attached":true},{"field":"Evidence"}]} replaces all inputs. Inspect first and start from "definition.inputs". Never replace a list containing unavailable (null) inputs. You can also edit "instruction". Changes affect work using those settings. Answers stay until rerun.
- {"version":2,"action":"detach","items":["infumap://<work>"]} permanently replaces work with its editable answer, keeping its link and field. It can no longer run. Shared recipes, pending work and unanswered work stay unchanged. Use only when requested or needed to edit an answer.
- {"version":2,"action":"remove","items":["infumap://<work>"]} moves work and answers to Trash. Only remove work this chat created. Wait for pending runs. Remove or detach instances before removing the recipe by its link.

Bulk writes skip linked rows and read-only places. Explicit targets must be writable. Runs require access to the full recipe and inputs, including linked targets. If needed, ask the user to attach sources or run directly. Work waits for pending inputs. Existing answers can be read even when sources are outside this chat's access.

#### Advanced cases

- For custom overrides in infumap_add, use "recipe":"infumap://<recipe>" on a work item or another recipe. Omitted settings come from that recipe. Inspect work with "inspect":true for overrides and current sources (up to ten per input). Read normally for the answer.
- Use fill only when copying an example with its overrides. Call infumap_work with {"version":2,"action":"fill","items":["infumap://<work>"]} to fill the same missing field on peers. For unnamed work ask for the output "field". The original stays unnamed. "run":true queues only the copies.
