# Data

TODO: Discussion of various data formats.

## Data directory

Each user lives under `user_<user_id>` in the configured data directory. In addition to the user and item logs, derived AI/search artifacts are stored alongside the user's data:

- `text/<first-two-item-id-chars>/<item_id>_text` holds standard PDF Markdown, the image description (JSON) for an image, or a copy of the original for a Markdown or plain text item. `<item_id>_manifest.json` describes it.
- `pdf_high_quality/<item_id>/active.json` identifies the published `<generation>.md` for a PDF. It records the source and text checksums, model, quantization when known, prompt version, publication time and page count.
- `pdf_reconstruction/<item_id>/` holds the latest request and any unfinished pages. Paused runs keep their saved pages across restarts. Pausing, cancelling or failing a run leaves the published copy in use.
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

During extraction, while paused or after a failure, the owner can select a saved page under **ⓘ → Unpublished preview** and open its Markdown in a new tab.
Infumap lists their physical page numbers in `job.savedPages` at `/files/<item_id>/pdf-extraction`.
Use `/files/<item_id>/pdf-extraction/<request_id>/<page_number>` with the current `job.requestId` to
read one validated page as JSON. Page numbers start at 1. Previews stay separate from chat attachments,
work item inputs, fragments and search.

New chat attachments and work item inputs can use the published text immediately. Previously sent messages keep their original attachments. If the active Markdown exceeds the 1 MB attachment limit, use search or read individual fragments.

While the PDF's ⓘ popup says **Updating search**, Infumap hides the previous content matches. The title stays searchable. Content matches return after the new fragments are indexed, normally within the next ten-minute batch window. Infumap can rebuild high-quality fragments from the saved Markdown with GPU tools offline.

If a published file is missing or its checksum changes, Infumap reports the problem and blocks replacement. Stop the server, save any manual edits separately and restore the matching `active.json` and Markdown file from your copy. Editing the standard text has no effect on a published PDF.

With the server stopped, `infumap extract pdf --delete-all --dry-run` lists both versions and any reconstruction jobs. Replacing `--dry-run` with `--force` deletes all of them, including manual edits. The original PDFs remain in the object store.

### Chats

`chats/<query_item_id>.chat` holds the working copy of each [chat](chats.md).
[Moving a chat](chats.md#moving-and-sharing-chats) keeps its item ID, file and object versions.
A chat on a public page shares its entire transcript, including private tool results.

- The newest chat stays local until the server accepts the first message in another chat.
  Infumap groups further messages in each older chat into a single daily snapshot. Deleting
  turns from a published chat queues a replacement immediately. Existing local chats stay
  local across the upgrade until continued. See [chat storage status](chats.md#where-chats-are-stored).
- Account backups include the item log with its snapshot references. Back up the data directory
  separately to protect local-only conversations and unpublished changes. Keep the object stores
  available to recover snapshots referenced by account backups.
- Local transcripts are plain text.
- Infumap appends and syncs JSON Lines records as the chat runs. The header holds the fixed system prompt,
  tool definitions and scope. Each turn records your message as sent, including skills and attachment text
  with its offsets. It also records model requests, replies, tool results, messages added by the server and
  the turn's outcome. Replies cut short by a stop or failure are marked partial and excluded from later requests.
- [Steering](chats.md#steering-a-response) adds a `message` record with role `user` to the same turn.
  If it interrupts a model reply, Infumap marks the reply partial and sends its answer text with an
  interruption notice before the correction. A correction received before the first model request
  is appended to that request's user prompt.
- Before each model request, Infumap records the message count, whether tools were sent, the remaining
  request parameters and the adapter used to format messages. Together with the header and message history,
  these let Infumap reconstruct the exact request body even if the provider configuration changes.
  Chats with older requests that lack an adapter can still be read and continued, but those requests
  cannot be reconstructed exactly. Transcript formats before version 5 are unsupported.
- The turn's end record includes `privacyReviews` when Guarded reviewed external calls. Each entry
  records the round, exact GPU tools request when sent, elapsed time, decisions and approval outcomes.
  The request preserves the original system prompt, topic permissions and inference parameters.
  Successful reviews omit token usage. Failed reviews keep the provider reply when available for
  diagnosis. Earlier reviews retain their original replies and any recorded token counts. The same data
  appears as `privacyReview` on the corresponding exchange in a work run log. Review records stay out of
  the chat history sent to the main model.

Search fragments for these chats are generated locally from their transcripts, without uploading objects. They
contain user messages and completed assistant answers, excluding reasoning and tool exchanges. Infumap refreshes
them when a turn finishes or you delete turns. It checks them against the transcript at startup.

Do not edit or delete chat transcripts while the server runs. At startup, Infumap removes transcript files
whose query items no longer exist and temporary files left by interrupted writes.

If a local-only transcript is missing after a restore, the chat appears empty in Chats. On another
page it cannot be opened until you restore the file. If the restored item
log references a published snapshot, Infumap retrieves that exact version from object storage when
the chat or search index needs it. Recovery requires hard links in the `chats` directory. A failed
recovery blocks loading and continuing the chat until the snapshot is available again. Infumap keeps
existing working copies. In the `chats` directory, `newest` identifies the chat excluded from
daily uploads. Each `<query_item_id>.storage.json` file records the last published version, if any,
and whether the local copy has unpublished changes. Keep these files with the transcripts.
On startup and every 24 hours, Infumap uploads outstanding changes to older chats outside the trash.
Chats in the trash keep their files until permanent deletion.

Each encrypted snapshot includes the full transcript, including attachments and tool results.
Older snapshots remain available for restoring earlier account backups until permanent deletion
of the query removes all its versions from every configured store.

Older `.chat` items saved on other pages retain their objects in the object store. Infumap leaves those
objects in place until you [delete the items](chats.md#deleting-an-earlier-chat).

### Deleting derived files

Stop the web server before deleting or editing these files. On the next start, Infumap notices what is missing or changed, removes stale search entries, and regenerates in the background. Progress is shown on the `Search processing` page, opened from the hourglass icon at the bottom right of the empty Search screen.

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
