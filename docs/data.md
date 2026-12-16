# Data

TODO: Discussion of various data formats.

## Data directory

Each user lives under `user_<user_id>` in the configured data directory. In addition to the user and item logs, derived AI/search artifacts are stored alongside the user's data:

- `text/<first-two-item-id-chars>/<item_id>_text` holds standard PDF Markdown, the image description (JSON) for an image, or a copy of the original for a Markdown, plain text or `.chat` item. `<item_id>_manifest.json` describes it.
- `pdf_high_quality/<item_id>/active.json` identifies the published `<generation>.md` for a PDF. It records the source and text checksums, model, quantization when known, prompt version, publication time and page count.
- `pdf_reconstruction/<item_id>/` holds the latest request and any unfinished pages. A failed or cancelled request leaves the published copy in use.
- `text/<first-two-item-id-chars>/<item_id>_geo.json` and `<item_id>_geo_manifest.json` hold an image's location lookup, when location lookup is configured.
- `fragments/<first-two-item-id-chars>/<item_id>/fragments.jsonl` contains the searchable fragments built from the local text.
- `fragments/<first-two-item-id-chars>/<item_id>/fragments_manifest.json` describes the fragment build.
- `fragments/<first-two-item-id-chars>/<item_id>/index_receipt.json` records which fragments were last committed to the content index.
- `indexes/document_fragments_tantivy/` is the content search index: document text and image-derived captions, tags, OCR, locations, and dates.
- `indexes/item_titles_tantivy/` is the title search index.
- `indexes/*.tmp/` directories are used while `rebuild-search-index` runs.
- `search_startup_check.json` records, for each item whose search files were verified at startup, a summary of those files' sizes and modification times. On the next start, items whose files are unchanged skip the detailed check, which keeps restarts fast.
- `rebuild_search_index_checkpoint.json` records resumable `rebuild-search-index` progress and is removed after a successful rebuild.
- `search_status.json` may exist in older installations. It is no longer used and can be deleted.

Infumap regenerates missing search artifacts automatically. High-quality PDF extraction runs only on request. Keep a copy of `pdf_high_quality/` if you want to avoid repeating that work. Index changes are committed in batches at most every 10 minutes, so search can lag behind edits and new content by that long. About once a day (first an hour after startup) the server merges accumulated index segments in the background.

### PDF text versions

Once high-quality extraction succeeds, Infumap uses the published Markdown. The standard copy remains available for inspection. With permission to read the item, open `/files/<item_id>/text` for the active version, or append `?version=standard` or `?version=high-quality` to request a specific copy.

During extraction or after a failure, the owner can select a saved page under **ⓘ → Unpublished preview** and open its Markdown in a new tab.
Infumap lists their physical page numbers in `job.savedPages` at `/files/<item_id>/pdf-extraction`.
Use `/files/<item_id>/pdf-extraction/<request_id>/<page_number>` with the current `job.requestId` to
read one validated page as JSON. Page numbers start at 1. Previews stay separate from chat attachments,
work item inputs, fragments and search.

New chat attachments and work item inputs can use the published text immediately. Previously sent messages keep their original attachments. If the active Markdown exceeds the 1 MB attachment limit, use search or read individual fragments.

While the PDF's ⓘ popup says **Updating search**, Infumap hides the previous content matches. The title stays searchable. Content matches return after the new fragments are indexed, normally within the next ten-minute batch window. Infumap can rebuild high-quality fragments from the saved Markdown with GPU tools offline.

If a published file is missing or its checksum changes, Infumap reports the problem and blocks replacement. Stop the server, save any manual edits separately and restore the matching `active.json` and Markdown file from your copy. Editing the standard text has no effect on a published PDF.

With the server stopped, `infumap extract pdf --delete-all --dry-run` lists both versions and any reconstruction jobs. Replacing `--dry-run` with `--force` deletes all of them, including manual edits. The original PDFs remain in the object store.

### Chats

`chats/<query_item_id>.chat` holds the chats in the Queries page, one file per query item (see [Chats](chats.md)). Unlike everything else here, these are primary data, not derived:

- They are not in backups, and nothing regenerates them. Losing the data directory loses them. A chat dragged out of the Queries page is moved into the object store as a `.chat` item, and its file here is removed.
- They are stored as plain text, not encrypted like objects.
- Each file is JSON Lines, appended to and synced as a chat runs. The header holds the chat's fixed setup: its system prompt, tool definitions, scope and tools. Each turn then has a record for your message exactly as the model got it (attachments and skills included, each attachment marked by where its text is), a record for each request to the model written before it is sent (with every field of the request but the messages and tools, and how many messages it sent), each reply, each tool result or message the server added, and the turn's end. From these the exact body of every request can be rebuilt. A reply cut short by a stop or failure is kept, marked partial, and is not sent again. Chats saved in the earlier transcript format can't be opened.

`chats/<query_item_id>.run` holds a deep research run instead, with the same storage caveats. It uses the same records
as a chat's turn: a header with the question as the model got it and the run's fixed setup (system prompt and tool
definitions), then a record for each request written before it is sent, each reply, each tool result or stage
instruction the server added, a record as each stage starts, and the end. Each message is stored once; the report is
the last reply, and the activity shown is derived from these records. The exact body of every request can be rebuilt
from them. Runs saved in the earlier log format can't be opened. Keeping a
run moves its log into the object store as a `.run` item (`application/x-infumap-research-run`), indexed by its
question and report, and removes it here.

Search fragments for these chats are generated locally from their transcripts, without uploading objects. They
contain user messages and completed assistant answers, excluding reasoning and tool exchanges. They are refreshed
after completed turns and checked against the transcript at startup. Saved `.chat` items use the same visible-text
selection. `chats/<query_item_id>.sources.json`, when present, records the saved source conversations that a continued
chat's own tools must exclude. This local metadata is removed with its transcript and is not part of backups.

Do not edit or delete them while the server runs. At startup, a file whose query item no longer exists is removed, along with temporary files left by an interrupted write. A query item whose file is missing, as after restoring the item database from a backup, shows as an empty chat.

### Deleting derived files

Stop the web server before deleting or editing these files. On the next start, Infumap notices what is missing or changed, removes stale search entries, and regenerates in the background. Progress is shown on the `Search processing` page, opened from the hourglass icon at the bottom right of a new query.

When a new version changes how the indexes store text, as when stemming was added, indexes built by an older version are removed at startup and rebuilt in the same way. Search returns nothing until the rebuild completes.

| Delete | What happens | Why you might |
| --- | --- | --- |
| An image's or standard-only PDF's `_text` and `_manifest.json` | Extraction runs again with the current GPU tools. Fragments and search entries are rebuilt. The item has no searchable content until then. An image's location lookup is kept. | Get better output from upgraded GPU tools, or retry a bad result. |
| A Markdown or text item's `_text` and `_manifest.json` | The local copy is recreated from the original file. | Discard manual edits to the copy. |
| `_geo.json` / `_geo_manifest.json` | The location lookup is repeated, using location service quota. | Refresh location results. |
| An item's `fragments/` directory | Fragments are rebuilt from the local text without the GPU, except PDFs whose only content was a first-page caption. | Rarely needed; repairs damaged fragment files. |
| An `index_receipt.json` | The item is recommitted to the content index at startup. | Never needed. |
| `search_startup_check.json` | The next start checks every item's search files in detail, which takes longer. | After restoring generated files from a backup with a tool that preserves modification times; such changes are otherwise not noticed. |
| `indexes/document_fragments_tantivy/` or `indexes/item_titles_tantivy/` | Rebuilt at startup from existing fragments and titles. No GPU work is repeated. | Repair a damaged index. `rebuild-search-index` does the same and also compacts the index. |

You can also edit an active `_text` file instead of deleting it. Keep image descriptions valid JSON. On the next start the item's fragments and search entries are rebuilt from your edited text.

### Following progress in the log

At startup the log reports the search check for each user, with progress every 30 seconds for large collections. While search work is outstanding, a `Search progress` line per stage appears every two minutes: what is being processed now, how many items are queued, waiting to retry or need attention, and recent results. Index commits and daily index merges are logged as they happen. An item's first failure that needs attention is logged as a warning; repeated failures and waits for GPU tools are summarized in the progress lines rather than logged individually.

### Reprocessing after upgrading GPU tools

Upgrading GPU tools does not change existing output. Only items processed afterwards use the new version. Reprocessing existing items is manual and selective:

- To replace [high-quality PDF text](chats.md#high-quality-pdf-extraction), open **ⓘ → Run again**. The last successful version stays active until its replacement is ready.
- While the server runs, `infumap reprocess --id <item_id>` redoes one item. It clears standard text and fragments and queues them again. For a PDF with published high-quality text, Docling refreshes the standard copy and search rebuilds from the published text independently.
- With the server stopped, `infumap extract pdf --item-id <item_id>` and `infumap extract pdf --container-id <container_id> --overwrite` refresh only standard PDF text. Both preserve published text and reconstruction jobs.
- For many items, stop the server, delete the `_text` and `_manifest.json` files of the standard-only PDFs and images you want redone, and start it again (see the table above).

Each reprocessed item costs a full GPU request again, and a large batch can keep GPU tools busy for a long time. Content searches can miss items until their search entries are rebuilt. Manual edits to standard text are lost. Location lookups are kept.

Older installations may still contain `indexes/fragments.sqlite3` or `indexes/fragments.sqlite3.tmp`. Infumap no longer reads these legacy semantic-search databases, so they can be deleted.

## Object Files
