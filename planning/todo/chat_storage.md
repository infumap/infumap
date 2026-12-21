# Durable chat history

Keep every chat's working copy on local disk. The newest chat stays local-only. When the user
starts another chat, publish any pending changes to the previous conversation. Users can
continue an older chat under the same item ID. The common case costs one transcript upload
per conversation, replicated to the configured stores.

The saved-chat removal and steps 1–6 are complete. The server batches further messages in
older chats into daily snapshots, retries pending uploads at startup and recovers missing working copies.
Moving a chat changes its parent and read access without triggering a storage operation.

## Starting point

- Chats start in Queries. Earlier chats can move to other pages and back. Opening a transcript,
  copying turns and attachments, the chat panel, search and AI retrieval all use the live chat.
  A chat's tools exclude the chat itself.
- The old save and continue flow converted a query into a separate `.chat` Text item and copied
  it back to a new query. That flow and its viewer are gone. Existing items remain visible by
  title and can be trashed and deleted. Leave them out of rendering, search and AI retrieval.
  No conversion or automatic deletion of these objects is planned.
- Infumap still creates each transcript locally in `user_<id>/chats/<query_item_id>.chat`.
  These local JSONL files are primary data. [Account backups](../../infumap/src/storage/backup/mod.rs)
  contain the item and user logs. Losing the server disk can lose unpublished changes and
  any snapshots held only in a local object store on that disk.
- Leave work items out of this change. Their instructions, run state and answers are in the item
  database. The [last run log](../../infumap/src/web/routes/command/work_items/runner.rs) is local
  diagnostic history. [Atomic answer replacement](work_items.md#make-answer-replacement-atomic-when-itemdb-supports-transactions)
  is a separate database problem.

## Behaviour

| Event | Transcript storage |
|---|---|
| Start chat A and send several messages | Append locally. No object writes. |
| Open New Query, run a search or reopen A | No change. |
| Send the first accepted message in B | B becomes the local-only chat. Queue a snapshot of A, waiting for any running turn in A to finish. |
| Read A | Use the local working copy. If it is missing, restore it from the published version. |
| Continue A | Save locally. Upload one snapshot of A at the next daily sweep or server restart. B stays local. |
| Delete turns in published A | Queue a replacement immediately, including any outstanding edits. |
| Move A to the trash and restore it | Preserve its object reference and pending state. Neither move queues an upload. Exclude it from retrieval while trashed. |
| Empty the trash | Delete the transcript, its derived files and its owned objects. A late upload must never recreate the item. |

### Local working copies

Keep each transcript at `user_<ownerId>/chats/<queryItemId>.chat` for the lifetime of the query
item, including its time in the trash. Publication leaves the file in place. Never evict it
because of age or disk usage. Permanent deletion removes it.

Use the local file for reading, continuing, opening attachments and rebuilding search. If a
published chat needs recovery, fetch the version referenced by the item log and save it back
to the same path. Subsequent reads use that file. Preserve any unpublished local changes.

### Existing local transcripts

Leave existing transcripts on disk at upgrade. They remain outside backups until published.
Use `createdAt` in the [transcript header](../../infumap/src/web/routes/command/chat/transcript.rs)
to identify each user's newest chat outside the trash. Ignore the empty pinned **New Query** entry.

Existing chats, including those already in the trash at upgrade, stay local until the user
continues them. Restoring a chat to Queries, opening it, renaming it or starting another chat
leaves it local. A missing `objectVersionId` alone never triggers an upload.

- An accepted new message makes the transcript eligible for its first full snapshot, including
  the remaining pre-upgrade history. Publish an older chat at the next sweep or restart. For the newest
  chat, defer publication until the next chat starts.
- Deleting turns alone never triggers a first upload. If an upload is already pending, ensure
  the published snapshot reflects the deletion. For an already published chat, queue a replacement.

A new chat starts with its first accepted message. Count it once across retries, concurrent
tabs and restarts. Creating the next empty [New Query](../../infumap/src/web/routes/command/chat/mod.rs)
entry leaves the conversation that just started local-only.

## Suggested implementation order

1. **[Version backing objects](#step-1-version-backing-objects) (done).** The item log, inventory
   and storage adapters support optional `objectVersionId` references.

2. **[Maintain versioned objects](#step-2-maintain-versioned-objects) (done).** Reconcile, rekey,
   restore and permanent deletion use the full object identity.

3. **[Centralise transcript reads and recovery](#step-3-centralise-transcript-reads-and-recovery) (done).**
   Chat commands, transcript downloads, search and index rebuilds share one recovery path.

4. **[Publish immutable snapshots](#step-4-publish-immutable-snapshots) (done).** Serialise uploads,
   edits and permanent deletion per chat. Retry pending uploads on restart.

5. **[Connect the lifecycle and UI](#step-5-connect-the-lifecycle-and-ui) (done).** The first
   accepted message selects the newest chat. The cloud indicator shows the open chat's status.

6. **[Move and share chats](#step-6-move-and-share-chats) (done).** The same item and
   conversation can move between Queries and ordinary pages. Readers get the full transcript.

## Step 1. Version backing objects

Each object belongs to one item. The item ID stays fixed throughout the conversation. The only
new item field is `objectVersionId` (`Option<u32>` in Rust). The server numbers versions per
item, starting at 1. The item log selects the current published version. Gaps are allowed.

### Object names

| Object | S3 key | Local path under `user_<ownerId>/files/` |
|---|---|---|
| Original | `<ownerId>_<itemId>` | `<prefix>/<itemId>` |
| Versioned | `<ownerId>_<itemId>_<versionId>` | `<prefix>/<itemId>_<versionId>` |

`prefix` is the first two hex characters of `itemId`. This keeps every version of an item in
the same local directory. Write `versionId` in decimal without leading zeros. Existing originals
keep their two-part keys and require no renaming, re-encryption or re-upload.

For example, user U starts chat A and later starts B. With abbreviated IDs and no collisions,
the first two versions of A have keys `U_A_1` and `U_A_2`.

| Event | A's `objectVersionId` | What a reader of A should see |
|---|---|---|
| A starts | None | A's local transcript |
| B starts and the server publishes A as `U_A_1` | 1 | The local copy or version 1 after a restore |
| The user adds a turn to A | 1 | A's newer local transcript, including the new turn |
| Uploading `U_A_2` fails | 1 | The newer local transcript, with publication still pending |
| The upload succeeds and the item log records version 2 | 2 | The local copy or version 2 after restoring that log |

Throughout, links, permissions, the chat panel, attachment lookups and search results refer to A.
The local file stays at `chats/A.chat`. Publishing version 2 leaves `U_A_1` unchanged.
A backup taken between publications still refers to version 1.

### Allocate a version

The publisher must serialise publications per item. [`put_next_version`](../../infumap/src/storage/object/mod.rs)
starts at 1 or the current version plus one, checks for overflow and returns the version accepted
by every store. It leaves the item log unchanged. Use `get_by_key` and `delete_by_key` for a
specific version. The full object name authenticates the encrypted bytes on every store.

- [Local storage](../../infumap/src/storage/file/mod.rs) syncs a temporary file and creates the
  final name with a hard link. The filesystem must support hard links.
- [S3](../../infumap/src/storage/s3/mod.rs) uses a [conditional PUT](https://docs.aws.amazon.com/AmazonS3/latest/API/API_PutObject.html)
  with `If-None-Match: *`. Confirm each provider honours this condition before enabling publication.
  The tests exercise the S3 client against a local HTTP server.
- A collision in any store advances the version for **all** stores. For example, if the log
  points to 7 and one store already has 8, try 9 everywhere. Rollback removes only confirmed
  writes from this attempt. An ambiguous response or other error stops the upload.

### Resolve the current version

Represent an `ObjectKey` as `(ownerId, itemId, optional versionId)`. Derive the first two
components from the owning item. Initially only queries (`ItemType::Search`) can publish
replacements. The meaning of an absent version ID depends on the item type.

Track pending publication locally across restarts. Record the version the working copy is based
on, if any, and mark changes that require publication as pending. Clear that state only after
the item log records the upload and no newer edits remain. On read, authorise access through A
and check the fetched transcript's `queryItemId` before installing it. Preserve unpublished
local changes during recovery.

[`object_refs(item)`](../../infumap/src/storage/object/key.rs) enumerates original objects and
published transcript references without disk or network access. Use it for reads and deletion
as well as inventory.

| Item | References returned |
|---|---|
| File, Image or Text | The original at `<ownerId>_<itemId>` |
| Legacy `.chat` Text item | The same original as any Text item, retained for reconciliation and deletion |
| Query without `objectVersionId` | None. Never fall back to an item-keyed original. |
| Query with `objectVersionId` | The transcript at `<ownerId>_<itemId>_<objectVersionId>` |
| Link, note, work item or other item without stored bytes | None |

Trash changes visibility only. Apply the same ownership rules there. Keep `is_data_item_type`
for the ordinary upload and file APIs. Adding queries to that predicate would make those paths
expect file data and risk exposing transcripts. The [HQ PDF proposal](pdf_hq_storage.md#object-identity-and-ownership)
could later add a second role alongside the original PDF. Defer a general list of arbitrary
objects on every item until there is a concrete need.

### Parse and reconcile keys

Share the key formatter and parser across the [local store](../../infumap/src/storage/file/mod.rs),
[S3](../../infumap/src/storage/s3/mod.rs), [object encryption and decryption](../../infumap/src/storage/object/mod.rs)
and rekeying. Use the full S3 key as the canonical name for encryption on every store.
Validate the owner and item IDs as complete [UIDs](../../infusdk/src/util/uid.rs) and the optional
version as a decimal integer in `1..=u32::MAX`. Ordinary [uploads](../../infumap/src/web/routes/command/item_ops.rs)
can supply an item ID, so reject composite values such as `A_1` before constructing a key.

### Server-managed reference

Startup migrates v46 to v47 automatically. The migration preserves the item log epoch and leaves
existing chats local. Older servers reject v47. The [SDK](../../infusdk/src/item/mod.rs) keeps
`objectVersionId` out of API JSON and rejects client-supplied values. [Item edits](../../infumap/src/web/routes/command/item_ops.rs)
preserve the stored version, including renames, trash moves and server-side query archiving.

After upload, call [`ItemDb::advance_query_object_version`](../../infumap/src/storage/db/item_db.rs)
under the database lock with the owner, query ID, expected previous version and new version.
It updates only the reference and marks the account dirty for backup. The change leaves the
client-visible container version unchanged. A false result means no write. Check the current
reference before cleaning up, since a retry can refer to the already published version.

The publisher holds the transcript lock and releases the database lock during the upload.
Retain previous versions for recovery.
An ordinary [KVStore append](../../infusdk/src/db/kv_store.rs) flushes its writer. Power-loss
recovery and recovery from a remote backup each require separate checks.

### Small reviewable changes

| Change | Proof before proceeding |
|---|---|
| 1a. Introduce typed keys and enumerate existing originals (done) | Tests cover ownership after log replay, malformed keys and copying an encrypted original alongside two versions between local stores. |
| 1b. Add the optional version ID and guarded update (done) | Tests cover migration, guarded replacement, retries, stale edits, competing updates, deletion, API rejection, overflow, replay and compaction. |
| 1c. Support versioned reads, create-only writes and deletion (done) | Tests cover both formats, collisions across stores, concurrent local writes, rollback, lost responses, malformed keys and overflow. |

## Step 2. Maintain versioned objects

**Retention policy.** Keep superseded snapshots indefinitely. Older account backups may still
reference them. Permanent deletion of a query removes every version in each configured
store, even if that makes the transcript in an earlier backup unrecoverable. Moving an item
to the trash keeps all versions. Reconciliation never deletes objects.

- **[Reconcile](../../infumap/src/cli/reconcile.rs).** Run `reconcile missing -a db -b <store>` for
  each store. This checks exact references from all item logs, including trash, even when no replica
  exists. Only store-to-store comparisons can copy bytes. `reconcile orphaned` reports lower versions
  separately from higher versions or possible first uploads. These may be left over after a restore.
  Objects without a matching owner, item and type are orphans. A dirty marker cannot identify
  which individual versions belong to an interrupted upload.
- **[Rekey](../../infumap/src/cli/rekey.rs).** Re-encrypt every version with its full canonical name
  and preserve its local path. Report malformed names and misplaced objects.
- **Restore.** Tests exercise both [CLI](../../infumap/src/cli/restore.rs) and
  [startup](../../infumap/src/web/mod.rs) recovery. The restored item log selects the exact published
  version even when a newer one exists.
- **[Permanent deletion](../../infumap/src/storage/object/mod.rs).** Both single-item deletion and
  emptying the trash enumerate each query's versions by owner and item in each store.
  List only its local shard and S3 prefix. Delete historical and uncommitted versions before the
  referenced version. This includes queries with no recorded version or local marker. Ordinary files and legacy
  `.chat` items retain their single-object deletion path.

## Step 3. Centralise transcript reads and recovery

[`ChatFile`](../../infumap/src/ai/chat_transcripts.rs) checks ownership and excludes the trash.
An existing local file takes priority, including after a restore. A missing local-only transcript
loads as an empty chat only in Queries. If the item log references an object, recovery must succeed before
the missing transcript can be read or edited.

Recovery takes the chat lock, rechecks the file and downloads the exact version outside the
database lock. The [transcript parser](../../infumap/src/web/routes/command/chat/transcript.rs)
checks the query ID and complete JSON Lines records. Before installing the synced file with a
hard link, the server checks the owner, placement and version again. Concurrent readers share
the download. An existing file cannot be overwritten.

| Working copy | Local state |
|---|---|
| Untouched local chat | No marker until the user sends a message. |
| First upload deferred or pending | `baseVersion: null` and `dirty: true`. The account's `chats/newest` file selects the chat excluded from the sweep. |
| Recovered snapshot | `chats/<queryItemId>.storage.json` records `baseVersion` and `dirty: false`. |
| Unpublished edits | Set `dirty` before the first append or turn deletion. Streaming records need no further marker writes. |
| Existing file with a missing marker or a different base version | Preserve the file and treat it as dirty when taking the edit lock. |

Startup queues missing published transcripts for the search worker without waiting for the
object stores. [Rebuilding search](../../infumap/src/cli/rebuild_search_index.rs) recovers them
inline. Search includes only user messages and completed answers. Full transcript and attachment
access follows the read rules in step 6.

## Step 4. Publish immutable snapshots

[`publish_chat`](../../infumap/src/ai/chat_transcripts.rs) waits for the current turn to finish
and holds the chat lock until publication finishes. This keeps the transcript stable even when
several records share the same revision. Reads of an existing file continue. An edit or deletion
that encounters a busy chat needs a retry. Other chats can proceed during the upload.

1. Check ownership and exclude the trash. Skip a clean copy of the current version.
2. Validate the local transcript and persist the dirty marker before the first PUT.
3. Upload a full snapshot outside the database lock. After every store acknowledges the
   version, recheck the owner, placement and previous version and advance the item log.
4. Mark the local copy clean. A crash after the upload or log update can leave an extra
   version. Keep it with the other snapshots until permanent deletion.

The [startup sweep](../../infumap/src/web/routes/command/chat/transcript.rs) collects storage
markers. A background task retries older dirty chats outside the trash once per startup, using the
latest local bytes. Unmarked chats and chats in the trash stay untouched.

[Direct deletion and emptying the trash](../../infumap/src/web/routes/command/item_ops.rs)
take the same chat lock before listing any versions. They already hold the database lock,
so they fail immediately if the chat is busy. Every query incurs a listing per configured
store, even if the first PUT lost its response and the item log never recorded a version.
If listing or deleting fails, the item remains available for retry. Cleanup covers versions
visible to the stores at deletion time. A remote write that completes after a timeout and
after that listing could still leave an orphan.

## Step 5. Connect the lifecycle and UI

The [publication service](../../infumap/src/ai/chat_transcripts/publication.rs) uses the
first accepted user record at revision zero to rotate the newest chat for that account.
When there is no `chats/newest` file, it compares the creation times of existing conversations
outside the trash. Recording the selected ID preserves acceptance order across restarts, including
when timestamps tie. Permanent deletion clears the selection without promoting another chat.

An accepted message marks an unmarked transcript eligible. Starting a chat queues the previous
eligible chat immediately. Continuing an older chat leaves its changes on disk. Every 24 hours
one server task checks the in-memory list of outstanding changes, skipping each owner's newest
chat, chats in the trash and uploads already in progress. It queues one snapshot per remaining
chat, including failed uploads. A restart can trigger an earlier upload. No additional state
needs to be persisted.

Each upload waits for the chat lock so it includes cancellation and error records too. Deleting
turns from a published chat queues an immediate replacement to keep the recovery copy current.
Reading, searching, renaming, moving and retrying an already accepted message leave the
selection unchanged.

The [storage indicator](../../web/src/components/items/ChatStorageIndicator.tsx) reads the
owner-only `chat-storage` status and polls while an upload is pending after the turn.
It distinguishes untouched local history, the newest chat, daily uploads, pending and failed uploads,
and published snapshots. See [Chats](../../docs/chats.md#where-chats-are-stored),
[Data](../../docs/data.md#chats) and [Scopes](../../docs/scopes.md).

## Step 6. Move and share chats

Only **New Query** stays pinned. The [move checks](../../infumap/src/web/routes/command/item_ops.rs)
allow earlier chats to move directly onto owned pages, including the dock, Queries and trash.
The same [chat workspace](../../web/src/components/items/Query.tsx) opens in a list, a popup
or a direct link. Only the owner can continue the chat. Moving leaves its setup, storage,
attachment references and self-exclusion intact. Search follows the new location.

The [read endpoints](../../infumap/src/web/routes/command/chat/mod.rs) check access to the
chat itself before opening the owner's working copy and again after a possible download.
Queries stays private. Readers of a public page can see the entire transcript, including
private tool results, attachment text and later turns. Run control, storage status, edits
and privacy settings use the session owner's identity.

## Follow-up

- **Abandoned uploads.** Decide how to confirm that an unreferenced upload is abandoned before
  adding any cleanup. A newer version may still belong to a backup made before a restore.
  A local-only object store still shares the server disk's failure risk.

## Acceptance checks

- Upgrade an account where A was continued after B started and New Query is empty. Verify that
  B remains the newest chat based on its transcript's `createdAt`. Start C and restart the server.
  Neither A nor B should upload. Continue A and verify that only A publishes at the next sweep.
- Upgrade with an older chat already in the trash. Restore it to Queries, delete a turn and
  restart. Verify zero uploads until a new message is accepted. After publication, trash and
  restore it again and verify that the version stays unchanged.
- Exercise A → B → A and verify item IDs, object write counts, attachment access and self-exclusion.
  Start B while A is streaming. Retry the same first message and restart the server mid-upload.
  Add several turns to A and run two sweeps. Verify one replacement for A and no upload for B.
- Publish A, restart and verify that opening A, reading its attachments and rebuilding search
  require no object downloads. Remove the working copy in the test fixture and verify that one
  successful fetch restores it for subsequent reads.
- Fail one store, interrupt publication before and after the reference update, and race a replacement
  with a turn deletion or emptying the trash. Verify retries preserve the latest accepted history.
- Restore from a backup with no local transcript files. Check the referenced history, rebuild search,
  and run reconciliation and rekey. Verify ordinary files and legacy `.chat` deletion still work.
