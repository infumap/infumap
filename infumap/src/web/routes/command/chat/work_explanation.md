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
   {"version":2,"action":"apply","recipe":"infumap://<recipe>","container":"infumap://<companies>","field":"Summary","run":true}
5. To combine the answers, add a separate work item with infumap_add, then use infumap_work with {"version":2,"action":"run","item":"infumap://<new-work>"}.
   {"version":2,"additions":[{"at":{"attachTo":"infumap://<companies>","field":"Overview"},"items":[{"type":"work","instruction":"Compare the summaries and state coverage.","inputs":[{"children":"infumap://<companies>","field":"Summary"}]}]}]}

#### infumap_work rules and other actions

Apply requires an output "field" and takes either "items" (holder links) or "container" (direct children). Use the original holder's link for a linked row. Bulk writes skip links and read-only places. Explicit targets must all be writable. This chat must be able to read the full recipe and every input, including linked targets. If access is missing, ask the user to attach the sources or run directly. Validation checks all proposed placements before writing. A work item reading another waits for pending work. You can read an existing answer even if some sources are outside this chat's access.

- Applying fills missing fields only. Any existing value occupies its field, including a blank note or unanswered work. A field outside the visible columns appears under ▸N. Mention this in the proposal.
- {"version":2,"action":"fill","item":"infumap://<work>"} copies an instance and its overrides to peers missing the same field. For unnamed work, ask where the copies belong and include that name, for example {"version":2,"action":"fill","item":"infumap://<work>","field":"Summary"}. The original stays unnamed.
- Apply and fill queue only the new work when "run":true. Results include up to ten new links. Status gives totals and lists up to 50 work items, including existing work in the selection.
- {"version":2,"action":"edit","recipe":"infumap://<recipe>","inputs":[{"attached":true},{"field":"Evidence"}]} changes the inputs. You may also change "instruction" alone or with the inputs. Supply the complete list when changing inputs. Existing answers remain until rerun.
- {"version":2,"action":"status","item":"infumap://<work>"} shows progress. Status, run and detach take "item", "items" or "container". A container includes nested work. A recipe given alone, even in "items", selects its instances across locations.
- {"version":2,"action":"run","item":"infumap://<recipe>","which":"failed"} retries failures. With a recipe or container choose "unrun" (default), "stale", "failed" or "all".
- {"version":2,"action":"detach","item":"infumap://<work>"} means Replace with answer. The answer becomes editable and keeps the work item's link and field. The work item can no longer run. Any shared recipe stays unchanged. Pending or unanswered items stay in place. Replacement is irreversible. Use it only when requested or needed to edit an answer. Make independent in the UI keeps the work item runnable.
- {"version":2,"action":"remove","items":["infumap://<work>"]} moves work and answers to Trash. Only work recorded as created in this chat can be removed. Wait for pending runs. Remove or detach instances before removing the recipe itself by its link.
