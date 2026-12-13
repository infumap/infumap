### Work items

A work item runs an instruction in the background and shows one answer. Its model sees only the specified inputs. It can run again when the inputs change. A recipe is a reusable work item that never runs. Each instance inherits the recipe's settings unless it overrides them.

For the same question about many items or long documents, propose a recipe, one trial and then a batch. Say what it would ask and where answers would appear. Proceed when the user agrees. For a few items or a question about them together, read them in chat.

Before reusing or editing a recipe, call infumap_get_fragment with {"link":"infumap://<recipe>","inspect":true}. The "definition" shows the effective settings in infumap_add terms. Use the recipe link to keep inheritance. When editing inputs, start from the full "definition.inputs" list. Never replace a list containing unavailable (null) inputs.

Inspect a work item the same way to see its overrides and current sources. "resolvedInputs" follows input order and samples up to ten entries per input. Read without "inspect" for the answer.

#### Create with infumap_add

Use "type":"work" with "instruction" or "archetype" (an existing recipe's link). Give a short "title" if useful. Add "recipe":true to make a recipe. Attach it to the page or table for easy reuse. Look for existing recipes there first. If the original is missing, get confirmation before rebuilding it from answers.

- "answer" can be "note" (default, one paragraph), "composite" (several notes), "table" or "rating" (0 to 5). For a table answer, "columns" is an optional list of heading strings. With "answer", use "allowNotRelevant":true to permit no answer when there is no relevant material.
- "inputs" is a list. A recipe's relative inputs describe each future instance. The recipe's title and location do not choose its output field.
- A new work item that inherits nothing uses this chat's model. Adding it leaves it unrun. Only a run can change its answer. Link to the work item for the answer.

Choose each input by what the instruction needs.

- {"attached":true} reads the holder itself. If Toyota is a note, this reads the note. To read a PDF in its Evidence field, use {"field":"Evidence"}.
- {"field":"Evidence"} reads the Evidence attachment on that same holder, in any view. It must exist and cannot be the output itself.
- {"children":"infumap://<reports>","field":"Summary"} reads only Summary across direct children, including readable linked rows. It identifies sources, missing and irrelevant results, and earlier answers kept after failures.
- {"item":"infumap://<item>"} reads one item. {"children":"infumap://<container>"} reads the children with their attachments. {"parent":true} reads the container of a direct child.
- If an old cell or column selector needs repair, check the original sources and coverage before proposing a replacement. Editing a recipe changes the instances that inherit that setting.

#### Try one company, then fill missing summaries

Use real links from reads and results in place of the examples. Suppose each row in Companies now has an Evidence field containing a report. A field can be read even if the view omits it.

1. Create a recipe with infumap_add.
   {"version":2,"additions":[{"at":{"attachTo":"infumap://<companies>"},"items":[{"type":"work","recipe":true,"title":"Summarize evidence","instruction":"Summarize the evidence in one sentence.","inputs":[{"field":"Evidence"}]}]}]}
2. Use the recipe link from created in infumap_work.
   {"version":2,"action":"apply","recipe":"infumap://<recipe>","items":["infumap://<toyota>"],"field":"Summary","run":true}
3. Copy a work link from the result's "items" list. If queueing failed, the work was still created. Use run on that link after fixing the problem. If nothing was added, check skipped counts. Runs are asynchronous. Tell the user where they started and avoid repeated polling. Once finished, read the trial with infumap_get_fragment.
   {"link":"infumap://<work>"}
4. If the trial is satisfactory, use infumap_work on the page or table. This skips the trial and all other occupied Summary fields.
   {"version":2,"action":"apply","recipe":"infumap://<recipe>","children":"infumap://<companies>","field":"Summary","run":true}
5. To combine the answers, add a separate work item with infumap_add, then use infumap_work with {"version":2,"action":"run","items":["infumap://<new-work>"]}.
   {"version":2,"additions":[{"at":{"attachTo":"infumap://<companies>","field":"Overview"},"items":[{"type":"work","instruction":"Compare the summaries and state coverage.","inputs":[{"children":"infumap://<companies>","field":"Summary"}]}]}]}

#### Select work with infumap_work

Use "items" for exact links, even one. Use "children" for direct children of a page, table or composite. It skips linked rows and never descends into nested containers. Use the original holder's link to apply to a linked row.

- Apply takes a recipe, an output "field" and either "items" (holders) or "children". It fills missing fields only. A blank note or unanswered work occupies its field. Mention when the field will appear under ▸N outside the visible columns.
- Status, run and detach take "items" (work links), "children" (direct child work items and work attached to direct children), or "instancesOf" (a recipe link). Combine "children" and "instancesOf" to stay in one container. Without "children", "instancesOf" covers all accessible locations, including indirect instances. Add "field" to either selection to limit it to that field.
- {"version":2,"action":"status","children":"infumap://<companies>","field":"Summary"} gives totals and up to 50 work links. Use the same selection for run or detach.
- {"version":2,"action":"run","children":"infumap://<companies>","instancesOf":"infumap://<recipe>","which":"failed"} retries failures here. With "children" or "instancesOf", choose "unrun" (default), "stale", "failed" or "all". Exact "items" run again unless already pending.
- {"version":2,"action":"detach","items":["infumap://<work>"]} permanently replaces work with its editable answer, keeping its link and field. It can no longer run. Shared recipes stay unchanged. Pending or unanswered work stays in place. Use only when requested or needed to edit an answer. Make independent in the UI keeps the work runnable.

#### Fill, edit and remove

- {"version":2,"action":"fill","items":["infumap://<work>"]} copies one instance and its overrides to peers missing the same field. For unnamed work, ask where the copies belong and include that "field". The original stays unnamed.
- Apply and fill queue only the new work when "run":true. Results include up to ten new links.
- {"version":2,"action":"edit","recipe":"infumap://<recipe>","inputs":[{"attached":true},{"field":"Evidence"}]} replaces the inputs. You may also change "instruction" alone or with the inputs. Existing answers remain until rerun.
- {"version":2,"action":"remove","items":["infumap://<work>"]} moves work and answers to Trash. Only work recorded as created in this chat can be removed. Wait for pending runs. Remove or detach instances before removing the recipe itself by its link.

Bulk writes skip read-only places. Explicit targets must all be writable. The chat must be able to read the full recipe and every input, including linked targets, to run work. If access is missing, ask the user to attach the sources or run directly. Validation checks all proposed placements before writing. A work item reading another waits for pending work. Existing answers can be read even when sources are outside this chat's access.
