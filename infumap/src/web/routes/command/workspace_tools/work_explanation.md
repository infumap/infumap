## Creating work and applying recipes

Use infumap_add with "type":"work" for one background task or "type":"recipe" for a reusable definition. A recipe never runs. Apply it with infumap_apply to create one work item per holder. Use infumap_work to run or manage existing work.

For repeated questions or long documents, propose the question, output field and one trial before a batch. Proceed when the user agrees. For a few items or a question about them together, read them in chat.

### Create with infumap_add

Look for recipes on the page or table first. Inspect a candidate with infumap_get_fragment using {"link":"infumap://<recipe_id>","inspect":true}. If a recipe is missing, get confirmation before rebuilding it from answers.

- Write a standalone "instruction" specifying what to extract, the output format and what to do if evidence is missing. The worker receives the specified "inputs", a list, without this conversation. Give a short "title" if useful.
- "tools" is optional and defaults to []. Give source ids such as ["infumap_data"] for workspace search and reading, or configured MCP server ids for read-only tools. Use only the sources needed. Work launched from chat inherits its privacy mode. Calls needing approval cannot run in the background. Write the search strategy and when to stop in the instruction. The worker has at most 8 tool rounds and 24 calls.
- "answer" can be "note" (default, one paragraph), "markdown" (a Markdown Text item, preferred for reports and longer answers), "composite" (separate notes you can edit individually after detaching), "table" or "rating" (0 to 5). For a table, "columns" optionally lists heading strings. With "answer", use "allowNotRelevant":true to permit no answer when nothing is relevant.
- A recipe defines all its own settings. Each instance uses the same instruction, input definitions, tools, answer format and model. For row-specific evidence, use a sibling field. For a different question on one row, create standalone work.
- Standalone work and recipes use this chat's model. Adding work leaves it unrun. Attach recipes to the page or table for reuse. Relative inputs resolve at each work item. Choose the output field when applying.

Choose each input by what the instruction needs.

- {"attached":true} reads the holder itself. If Toyota is a note, this reads the note. To read a PDF in its Evidence field, use {"field":"Evidence"}.
- {"field":"Evidence"} reads the Evidence attachment on that same holder, in any view. It must exist and cannot be the output itself.
- {"children":"infumap://<reports_id>","field":"Summary"} reads only Summary across direct children, including readable linked rows. It identifies sources, missing and irrelevant results, and earlier answers kept after failures.
- {"item":"infumap://<item_id>"} reads one item. {"children":"infumap://<container_id>"} reads the children with their attachments. {"parent":true} reads the container of a direct child.
- If an old cell or column selector needs repair, check the original sources and coverage before proposing a replacement.

### Try one company, then apply to the rest

Each company has a report in Evidence. Replace example links with links from reads and results.

1. Create a recipe with infumap_add.
   {"additions":[{"at":{"attachTo":"infumap://<companies_id>"},"items":[{"type":"recipe","title":"Summarize evidence","instruction":"Summarize the evidence in one sentence.","inputs":[{"field":"Evidence"}]}]}]}
2. Copy the recipe link from "created" into infumap_apply. Use "items" for exact holder links.
   {"recipe":"infumap://<recipe_id>","items":["infumap://<toyota_id>"],"field":"Summary","run":true}
3. Copy a work link from the result's "items". Runs are asynchronous. Tell the user where they started and avoid repeated polling. Once finished, read the trial with infumap_get_fragment.
   {"link":"infumap://<work_id>"}
4. If the trial is satisfactory, call infumap_apply with "children" for all direct children. It skips the trial and every other occupied Summary field.
   {"recipe":"infumap://<recipe_id>","children":"infumap://<companies_id>","field":"Summary","run":true}
5. To combine the summaries, add one task with infumap_add, then call infumap_work with {"action":"run","items":["infumap://<new_work_id>"]}.
   {"additions":[{"at":{"attachTo":"infumap://<companies_id>","field":"Overview"},"items":[{"type":"work","instruction":"Compare the summaries and state coverage.","inputs":[{"children":"infumap://<companies_id>","field":"Summary"}]}]}]}

infumap_apply fills missing fields only. Blank notes and unanswered work count as occupied. Mention when a field appears under ▸N outside the visible columns. Use the original holder's link for a linked row. Only new work is queued with "run":true. Results include up to ten new links. If nothing was added, check skipped counts. If queueing failed after creation, fix the issue and run the existing work.
