## Existing work and recipes

Use infumap_get_fragment on a work link to read the answer. Use "inspect":true to read its definition, current sources and status. On a recipe, inspect before editing. For creating and applying recipes see the "recipes" help topic.

### Manage with infumap_work

For status, run and detach, use "items" for exact work links, even one. For a batch, use "children" (direct child work items and work attached to direct children), "instancesOf" (a recipe link), or both. Without "children", "instancesOf" covers all accessible locations, including indirect instances. Add "field" to narrow a batch.

- {"version":2,"action":"status","children":"infumap://<companies>","field":"Summary"} gives totals and up to 50 work links.
- {"version":2,"action":"run","children":"infumap://<companies>","instancesOf":"infumap://<recipe>","which":"failed"} retries failures here. For batches choose "unrun" (default), "stale", "failed" or "all". Exact "items" run again unless pending.
- {"version":2,"action":"edit","recipe":"infumap://<recipe>","inputs":[{"attached":true},{"field":"Evidence"}]} replaces all inputs. Inspect first and start from "definition.inputs". Never replace a list containing unavailable (null) inputs. You can also edit "instruction". Changes affect work using those settings. Answers stay until rerun.
- {"version":2,"action":"detach","items":["infumap://<work>"]} permanently replaces work with its editable answer, keeping its link and field. It can no longer run. Shared recipes, pending work and unanswered work stay unchanged. Use only when requested or needed to edit an answer.
- {"version":2,"action":"remove","items":["infumap://<work>"]} moves work and answers to Trash. Only remove work this chat created. Wait for pending runs. Remove or detach instances before removing the recipe by its link.

Bulk writes skip linked rows and read-only places. Explicit targets must be writable. Runs require access to the full recipe and inputs, including linked targets. If needed, ask the user to attach sources or run directly. Work waits for pending inputs. Existing answers can be read even when sources are outside this chat's access.

### Advanced cases

- For custom overrides in infumap_add, use "recipe":"infumap://<recipe>" on a work item or another recipe. Omitted settings come from that recipe. Inspect work with "inspect":true for overrides and current sources (up to ten per input). Read normally for the answer.
- Use fill only when copying an example with its overrides. Call infumap_work with {"version":2,"action":"fill","items":["infumap://<work>"]} to fill the same missing field on peers. For unnamed work ask for the output "field". The original stays unnamed. "run":true queues only the copies.
