# Durable HQ Markdown and selective re-extraction

Keep one PDF item. Store its published high-quality (HQ) Markdown and
metadata together in the object store so they survive a restore. Keep the
local copy and ⓘ controls for debugging. Show a small HQ badge on the PDF
when a published extraction is in use. Create a separate `.md` item only
when requested.

## Proposed durability policy

HQ Markdown is expensive to regenerate but replaceable. Aim to recover
the current result after losing the server disk. Accept losing an older
extraction on restore. Losing HQ must never prevent opening, restoring or
deleting the original PDF. Never spend GPU time automatically to repair it.

| Data | Where it lives | If lost |
|---|---|---|
| Original PDF | One immutable file object replicated under the existing policy | Recover the original bytes |
| Published HQ Markdown and provenance | One immutable object per generation, with the active generation recorded on the PDF | Restore a copy if possible, otherwise offer a rerun |
| Standard Markdown, local HQ read copy and search fragments | Local data directory | Regenerate standard text, fetch HQ or rebuild fragments |
| Unfinished HQ pages and debug reports | Existing local storage | Keep current resume and debugging behaviour. Losing the disk can lose unfinished work |

### Choosing the stores

**Start with the existing stores and replication policy.** On a server with
two S3 stores, write one small object to each per completed extraction.
The FCT, September Aduro, Comstock and patent samples totalled 26.7 MiB of
PDFs and 209 KiB of pasted Markdown (0.77% by bytes, before metadata and
encryption). A second HQ copy adds about 209 KiB for those four documents.
This sample includes three slide decks. Measure object counts, request
costs and text-heavy documents separately before generalising.

The bigger cost is availability. The [object store](../../infumap/src/storage/object/mod.rs)
requires every enabled destination to accept a write and attempts to
remove successful copies on partial failure. If one store is down, keep
the completed extraction staged locally and retry publication independently
of inference. Keep serving the previous version during the outage.

| Alternative | Benefit | Extra work |
|---|---|---|
| Choose one existing S3 store for HQ | One remote copy plus the local read copy. Only one S3 acknowledgement is needed for the HQ write | Route reads to the chosen store, teach repair tools which omissions are intentional, and migrate existing results when the target changes |
| Dedicated HQ bucket or store | Independent credentials, lifecycle and failure domain if the deployment provides them | Another destination to configure, monitor, restore, rekey and clean up. Expiry rules can remove the active result |

If replication becomes a problem, first consider an explicit HQ destination
among enabled stores. The existing read preference rotates reads and allows
fallback. It does not select write destinations. Avoid choosing whichever
store happens to answer first, which makes intentional gaps hard to identify.
Local-only installations cannot recover from loss of that disk without a
separate backup.

## Object identity and ownership

Keep the original keyed by owner ID and file item ID. Give the PDF a
server-managed optional reference to its current HQ generation. A separate
managed file item would preserve the one-object-per-item rule but would
also need special treatment in permissions, placement, search and deletion.

- Give each publication a fresh key. Keep HQ keys distinct from keys that
  normal file uploads can write. A key such as
  `pdf-hq/<owner>/<pdf>/<generation>` in the same buckets also makes it
  possible to find retired copies for deletion without opening every object.
  The [S3 listing code](../../infumap/src/storage/s3/mod.rs)
  currently expects `owner_item` keys and the local store expects UID
  filenames. A prefix requires explicit support in both inventories.
- Encrypt the Markdown and metadata together under the owner's object key.
  Bind the encrypted object to its identity and verify owner, PDF ID,
  source digest, generation and Markdown digest on read. Check access via
  the PDF. A generation ID alone grants no access.
- Keep the active generation and a compact metadata summary in the backed-up
  item log. The desktop badge and upgrade queries should need no object
  downloads. Preserve server-owned fields across ordinary client edits,
  including a rename from a client that loaded an older generation.
- Links share the PDF's extraction. Moving the PDF within an account leaves
  the key unchanged. Ordinary item updates reject owner changes today.
  A future cross-account copy would need its own encrypted object or could
  omit HQ entirely.

## Publication and recovery

1. Reuse the [staged job](../../infumap/src/ai/text_extraction/reconstruction.rs)
   and its validated pages. Save a stable publication payload for retries.
   After a timeout, check for an already completed upload before retrying.
   Never overwrite a generation with different content.
   Upload outside database locks. Distinguish a storage failure from a
   failed page so retrying a finished job requires no GPU.
2. Recheck the source, owner, trash state, request and expected previous
   generation before committing the new reference. A late upload must not
   undo a cancellation, deletion or newer publication. An upload without a
   committed reference is a cleanup candidate.
3. The item log determines which generation is active. After a crash, if
   the reference already switched, finish local installation and indexing
   without republishing. Keep the local Markdown and manifest for inspection.
   Preserve suspected manual edits separately before repairing a local copy.
4. Use the same generation for viewing published text, chat, work and
   search. [Fragment identity](../../infumap/src/ai/text_extraction/published.rs)
   already includes the generation and Markdown digest. Hide stale fragments
   while rebuilding. A missing local directory alone must no longer select
   standard text when the item refers to HQ.

| Situation | Proposed behaviour |
|---|---|
| Disk lost, item log restored | Fetch and verify the referenced object on demand or during indexing. Rebuild the local copy without GPU work |
| Temporary storage outage | Serve a matching verified local copy. Otherwise report HQ temporarily unavailable, keep the reference and let the reader open standard text explicitly |
| Confirmed missing generation on every store | Offer recovery from a verified local copy. If none exists, mark HQ unavailable, use standard text when available, update search and offer re-extraction |
| Wrong key, access error or digest mismatch | Preserve the reference and report the problem. A failed read is insufficient evidence of loss |
| Older backup points to a retired generation | Accept the missing HQ result. Never silently adopt an unrelated or newer object from a bucket listing |

The current [read path](../../infumap/src/storage/object/mod.rs) returns
the last fetch error after exhausting the stores. If one times out and the
other reports a missing key, the last error alone cannot establish loss.
Only declare a result missing when every expected store confirms absence.

## Maintenance and retirement

- **Reconciliation.** [Orphan detection](../../infumap/src/cli/reconcile.rs)
  currently enumerates data item IDs. Include referenced HQ generations
  and distinguish pending uploads from abandoned ones. The missing-object
  command compares two store inventories and can copy every difference.
  A single-store policy needs filtering in both directions. Also compare
  active references with inventory to catch objects missing everywhere.
- **Key rotation.** [Rekey](../../infumap/src/cli/rekey.rs) walks the local
  `files/` tree. Include HQ in the download, re-encryption and redistribution
  steps, or explicitly retire unavailable results. Keep the same privacy
  protections as the source even if losing the derived text is acceptable.
- **Retirement.** When backups are enabled, aim to keep the previous
  generation until a successful backup includes its replacement. Bound
  retention so a stalled backup cannot accumulate copies indefinitely.
  Recheck live references and unfinished jobs
  before removing abandoned uploads and superseded generations. Account
  [backups](../../infumap/src/storage/db/mod.rs) contain the item and user
  logs. The Markdown bytes live in the object stores.
- **Deletion.** Retain HQ in trash. On permanent deletion, remove local
  copies and schedule deletion of all related HQ objects, including retired
  ones. Record failed cleanup for retry without blocking deletion of the
  PDF. Distinguish clearing a local cache from deleting durable HQ in
  [the extraction CLI](../../infumap/src/cli/extract.rs) and its dry run.

## Record how each result was produced

Carry forward the [publication metadata](../../infumap/src/ai/text_extraction/published.rs),
including the model, quantization, publication date, prompt version,
generation ID, page count and source and Markdown checksums. Also record
the exact model revision when available, reasoning effort and
[reader revision](../../tools/gpu/pdf_extract/page_metrics.py). The reader
can change while the prompt version stays the same. A resumed run may use
multiple configurations, so preserve which pages used each one.

## Let a model request upgrades

> Re-extract every PDF on this page that still uses a model worse than X.

Let the tool filter published metadata without reading the Markdown. Use an
explicit preference or an evaluated ranking for PDF extraction to interpret
“worse”. Model names, sizes and release dates alone cannot establish that.
List unknown or incomparable configurations separately.

Show which PDFs qualify, why and how many pages would run. Reuse the
background extraction queue, skip duplicate jobs and keep the current
Markdown in use until its replacement publishes successfully.

## Decisions before implementation

Confirm the key layout and compatibility with existing maintenance tools,
how to import existing local publications without rerunning extraction,
the retirement window, and what `extract pdf --delete-all` should remove.
Keep local publications readable during the transition.
