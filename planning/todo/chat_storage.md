# Durable chat history

Keep every chat's working copy on local disk. The newest chat stays local-only. When the user
starts another chat, publish any pending changes to the previous conversation. Users can
continue an older chat under the same item ID. The common case costs one transcript upload
per conversation, replicated to the configured stores.

The saved-chat removal and step 1a are complete. Reconciliation understands versioned names.
Queries still have no object references. Step 1b adds the server-managed version field.

## Starting point

- Chats stay in Queries. An earlier chat can move to the trash and back. Opening a transcript,
  copying turns and attachments, the chat panel, search and AI retrieval all use the live chat.
  A chat's tools exclude the chat itself.
- The old save and continue flow converted a query into a separate `.chat` Text item and copied
  it back to a new query. That flow and its viewer are gone. Existing items remain visible by
  title and can be trashed and deleted. Leave them out of rendering, search and AI retrieval.
  No conversion or automatic deletion of these objects is planned.
- Today **every** query transcript lives only in `user_<id>/chats/<query_item_id>.chat`.
  These local JSONL files are primary data. [Account backups](../../infumap/src/storage/backup/mod.rs)
  contain the item and user logs. Losing the server disk can therefore lose every conversation.
- Leave work items out of this change. Their instructions, run state and answers are in the item
  database. The [last run log](../../infumap/src/web/routes/command/work_items/runner.rs) is local
  diagnostic history. [Atomic answer replacement](work_items.md#make-answer-replacement-atomic-when-itemdb-supports-transactions)
  is a separate database problem.

## Proposed behaviour

| Event | Transcript storage |
|---|---|
| Start chat A and send several messages | Append locally. No object writes. |
| Open New Query, run a search or reopen A | No change. |
| Send the first accepted message in B | B becomes the local-only chat. Queue a snapshot of A, waiting for any running turn in A to finish. |
| Read A | Use the local working copy. If it is missing, restore it from the published version. |
| Continue A or delete turns in A | Edit locally, then publish a snapshot. B remains the newest chat. |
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
to identify each user's newest chat in Queries. Ignore the empty pinned **New Query** entry.

Existing chats, including those already in the trash at upgrade, stay local until the user
continues them. Restoring a chat to Queries, opening it, renaming it or starting another chat
leaves it local. A missing `objectVersionId` alone never triggers an upload.

- An accepted new message makes the transcript eligible for its first full snapshot, including
  the remaining pre-upgrade history. Publish an older chat when the turn ends. For the newest
  chat, defer publication until the next chat starts.
- Deleting turns alone never triggers a first upload. If an upload is already pending, ensure
  the published snapshot reflects the deletion. For an already published chat, queue a replacement.

After upgrade, the first accepted message starts a new chat. Count it once across retries,
concurrent tabs and restarts. Creating the next empty [New Query](../../infumap/src/web/routes/command/chat/mod.rs)
entry leaves the conversation that just started local-only.

## Suggested implementation order

1. **[Version backing objects](#step-1-version-backing-objects).** Keep existing file keys and
   add an optional `objectVersionId` to identify a query's current published transcript.
   Give the server one way to resolve the objects an item owns. Prove this works through
   edits, log replay and compaction before enabling uploads.

2. **Teach maintenance tools about references before writing new objects.**
   Extend [reconciliation](../../infumap/src/cli/reconcile.rs) to find referenced objects missing
   from each store, including objects missing everywhere.
   Distinguish uploads in progress, superseded snapshots and genuine orphans. Check local and S3
   listings, [rekey](../../infumap/src/cli/rekey.rs), restore and permanent deletion. Use the actual
   object key for encryption and decryption. Keep access checks on the owning item.

3. **Centralise transcript reads and recovery.** Route chat loading, continuation, attachment reads,
   formatted JSON, [search](../../infumap/src/ai/chat_transcripts.rs) and index rebuilds through the
   same storage rules. Distinguish a local-only transcript, a local copy matching a published object
   and unpublished local changes. A missing file for a backed chat requires a fetch. A failed fetch
   must never turn an existing conversation into an empty one. Keep the full transcript private and
   continue indexing only user messages and completed answers.

4. **Publish immutable snapshots safely.** Capture a consistent copy under the
   [transcript lock](../../infumap/src/web/routes/command/chat/transcript.rs). Upload it under a fresh
   key through the [existing object store](../../infumap/src/storage/object/mod.rs) outside database
   locks. After all configured stores acknowledge it, recheck the owner, item, previous reference
   and local content before committing the new reference in the item log. A turn's revision alone
   cannot identify its bytes while responses are still being appended. Preserve newer local edits,
   retry failed uploads after restart and retire the old object only when safe.

5. **Connect the lifecycle and UI.** On the first accepted message of the next chat, queue any
   pending changes to the previous chat. For older chats, publish pending changes after a turn
   ends or turns are deleted. Avoid uploads for streaming events, reads, renames and moves.
   Show which chats are local-only and which uploads are pending or failed. Update the cloud
   tooltip and the [chat](../../docs/chats.md),
   [data](../../docs/data.md) and [scope](../../docs/scopes.md) guides when the behaviour ships.

6. **Consider ordinary page placement separately.** If moving chats returns, move the same item
   and reuse the live renderer and composer. Placement should affect visibility and scope without
   changing storage. Decide who can read a transcript containing private tool results before
   allowing placement on a shared page.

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

Serialise publications per item. Try version 1 for the first upload, otherwise use
`current.checked_add(1)`. Report exhaustion instead of wrapping to zero. A crash after upload
or a restore from an older backup can leave the next number occupied.

- Attempt a create-only write on each configured store without a preliminary existence check.
  Use exclusive creation locally and a conditional PUT where the S3 provider supports it.
- If a store explicitly reports that the key exists, advance to the next number for **all**
  stores. For example, if the log points to 7 and one store already has 8, try 9 everywhere.
- Treat timeouts, permission errors and other failures as upload failures. Preserve the local
  changes for retry. During rollback, delete only copies known to have been created by this attempt.
- Record the new version in the item log only after every store accepts the same snapshot.

### Resolve the current version

Represent an `ObjectKey` as `(ownerId, itemId, optional versionId)`. Derive the first two
components from the owning item. Initially only queries (`ItemType::Search`) can publish
replacements. The meaning of an absent version ID depends on the item type.

Track pending publication locally across restarts. Record the version the working copy is based
on, if any, and mark changes that require publication as pending. Clear that state only after
the item log records the upload and no newer edits remain. On read, authorise access through A
and check the fetched transcript's `queryItemId` before installing it. Preserve unpublished
local changes during recovery.

[`object_refs(item)`](../../infumap/src/storage/object/key.rs) enumerates the originals an item
owns without disk or network access. Extend it to return each key's role (original or published
transcript), then use it for reads and deletion as well as inventory.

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

Local and S3 inventories return `ObjectKey` values. `reconcile orphaned` compares them with
`object_refs(item)`. `reconcile missing` compares and copies complete keys between stores.
The next check should find missing references even when no store has a copy. If A points to
version 2 and a store contains only `U_A_1`, report version 2 missing there.

Grouping by owner and item finds every version even after the reference changes. Use the item
log to select the current version during restore. Check pending uploads and backup retention
before treating any other version as disposable. Flag malformed keys for review.

### Make the reference server-managed

1. Follow the separation between log and API fields used by `work_execution` in
   [the SDK item model](../../infusdk/src/item/mod.rs). Cover construction, cloning, validation,
   full log records, update records and replay. Reject zero and out-of-range versions. Reject the field in
   client adds and edits. Expose only the storage status the UI needs.
2. Preserve the stored reference across ordinary edits in [item operations](../../infumap/src/web/routes/command/item_ops.rs).
   This includes server edits that round-trip through API JSON, such as
   [query archiving](../../infumap/src/web/routes/command/chat/mod.rs). A rename from a tab that
   loaded A before publication must preserve the current version.
3. Give [ItemDb](../../infumap/src/storage/db/item_db.rs) a narrow operation to switch the
   version. Under the database lock, load the latest item, verify the owner, type and expected
   previous version, then update only `objectVersionId`.
   If another snapshot won or A was deleted, discard the stale result. Coordinate with the
   transcript lock so a newer local edit remains pending. Keep uploads outside both locks.
4. Use the item log's normal backup tracking and keep container versions consistent across replay
   and compaction. Check the durability boundary before retiring the previous version. An ordinary
   [KVStore append](../../infusdk/src/db/kv_store.rs) flushes its writer. Power-loss recovery and
   recovery from a remote backup each require separate checks.

### Small reviewable changes

| Change | Proof before proceeding |
|---|---|
| 1a. Introduce typed keys and enumerate existing originals (done) | Tests cover ownership after log replay, malformed keys and copying an encrypted original alongside two versions between local stores. |
| 1b. Add the optional version ID and guarded update | Test first publication, replacement, retry, a stale rename, a racing upload and deletion. Replay and compact the log. Reject client-supplied versions and check overflow. |
| 1c. Support versioned reads, create-only writes and deletion | Round-trip both formats through local and S3 listing, read and deletion. Test a collision on one store and verify rollback preserves existing objects. Reject malformed keys. |

Stop before enabling automatic publication. Step 2 must first make reconciliation, rekey, restore
and cleanup safe for the new keys. Decide the log version and upgrade policy before writing the
new field to real accounts. In particular, check whether an older server could silently discard
the field on compaction.

## Decisions before rollout

- **Compatibility.** Decide how to upgrade the item log and handle older servers.
- **Write frequency.** A full snapshot is simple but repeatedly continuing a long chat rewrites
  its entire history. Measure bytes and requests. Consider batching or immutable segments if this
  becomes common. Decide whether users need a way to protect the newest chat without starting another.
- **Recovery and deletion.** Recovering version 2 after disk loss requires a recoverable item log
  pointing to it. If the latest backup still points to version 1, deleting version 1 immediately can leave
  neither version recoverable. Define how long to retain old objects, how explicit deletion affects
  older backups, and how to clean up abandoned uploads. A local-only object store still shares the
  server disk's failure risk.

## Acceptance checks

- Upgrade an account where A was continued after B started and New Query is empty. Verify that
  B remains the newest chat based on its transcript's `createdAt`. Start C and restart the server.
  Neither A nor B should upload. Continue A and verify that only A publishes its first snapshot.
- Upgrade with an older chat already in the trash. Restore it to Queries, delete a turn and
  restart. Verify zero uploads until a new message is accepted. After publication, trash and
  restore it again and verify that the version stays unchanged.
- Exercise A → B → A and verify item IDs, object write counts, attachment access and self-exclusion.
  Start B while A is streaming. Retry the same first message and restart the server mid-upload.
- Publish A, restart and verify that opening A, reading its attachments and rebuilding search
  require no object downloads. Remove the working copy in the test fixture and verify that one
  successful fetch restores it for subsequent reads.
- Fail one store, interrupt publication before and after the reference update, and race a replacement
  with a turn deletion or emptying the trash. Verify retries preserve the latest accepted history.
- Restore from a backup with no local transcript files. Check the referenced history, rebuild search,
  and run reconciliation and rekey. Verify ordinary files and legacy `.chat` deletion still work.
