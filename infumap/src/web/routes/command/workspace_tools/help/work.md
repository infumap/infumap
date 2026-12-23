## Existing work and recipes

Use infumap_get_fragment on a work link to read the answer. Use "inspect":true to read its definition, current sources and status. On a recipe, inspect before editing. For creating and applying recipes see the "recipes" help topic.

### Manage with infumap_work

For status, run and detach, use "items" for exact work links, even one. For a batch, use "children" (direct child work items and work attached to direct children), "instancesOf" (a recipe link), or both. Without "children", "instancesOf" covers all accessible locations. Add "field" to narrow a batch.

- {"action":"status","children":"infumap://<companies_id>","field":"Summary"} gives totals and up to 50 work links.
- {"action":"run","children":"infumap://<companies_id>","instancesOf":"infumap://<recipe_id>","which":"failed"} retries failures here. For batches choose "unrun" (default), "stale", "failed" or "all". Exact "items" run again unless pending.
- {"action":"edit","recipe":"infumap://<recipe_id>","inputs":[{"attached":true},{"field":"Evidence"}]} replaces all inputs. Inspect first and start from "definition.inputs". Never replace a list containing unavailable (null) inputs. You can also edit "instruction" and replace "tools" with a list of read-only source ids, e.g. ["infumap_data"]. An empty list disables tools. Runs started here inherit chat privacy and refuse calls needing approval. Changes affect every instance of the recipe. Answers stay until rerun.
- {"action":"detach","items":["infumap://<work_id>"]} permanently replaces work with its answer, keeping its link and field. A Markdown answer becomes a Text item with fixed contents. It can no longer run. Shared recipes, pending work and unanswered work stay unchanged. Use only when requested or needed to edit an answer.
- {"action":"remove","items":["infumap://<work_id>"]} moves work and answers to Trash. Only remove work this chat created. Wait for pending runs. Remove or detach instances before removing the recipe by its link.

Bulk writes skip linked rows and read-only places. Explicit targets must be writable. Runs require access to the full recipe and inputs, including linked targets. If needed, ask the user to attach sources or run directly. Work waits for pending inputs. Existing answers can be read even when sources are outside this chat's access.

### Advanced cases

- An instance uses one recipe's complete definition. With infumap_add use {"type":"work","recipe":"infumap://<recipe_id>"} without settings. A recipe always defines its own settings. For a one-off variation, create standalone work. The user can choose Make independent on an existing instance to keep it runnable and customize it.
- Fill copies the same recipe reference or the standalone definition. Call infumap_work with {"action":"fill","items":["infumap://<work_id>"]} to fill the same missing field on peers. For unnamed work ask for the output "field". The original stays unnamed. "run":true queues only the copies.
