# CLI commands

CLI commands are split into two categories:

- **Local**: These commands work directly with Infumap configuration and data. Generally, you should terminate the corresponding web server instance (if it is currently running) before using these commands.

- **API**: These commands operate against a running Infumap instance (started with the "web" command) via an HTTP API.


## Local Commands

### web

Start an Infumap web server. By default, configuration will be read from `~/.infumap/settings.toml`. If this file does not exist, it will be created automatically (by default). Also, suitable on-disk data directories will be automatically created in `~/.infumap` as required. In summary, to get a functional Infumap web instance up and running, it is not necessary do anything beyond simply executing `infumap web`.

In addition to (or instead of) using a settings file, Infumap web server configuration can be specified via environment variables. This approach is particularly useful in containerized deployment scenarios.

For more information on configuring the Infumap web server, refer to [configuration.md](configuration.md).

Options:
- **-s --settings (optional):** Path to a toml settings configuration file, or a directory containing `settings.toml`. If not specified and the `env_only` config value is not defined via an environment variable, `~/.infumap/settings.toml` will be used (and auto-created if it doesn't exist).

### keygen

Generate a 256 bit encryption key suitable for use with the `backup_encryption_key` configuration property or the `objectEncryptionKey` user item property.

To change a user's `objectEncryptionKey`, see [rekey](#rekey).

A (unique) backup encryption key is generated when a new `settings.toml` file is auto-generated. Generally, you won't need to use the `keygen` command unless you are specifying configuration via environment variables, or creating a settings file from scratch.


### migrate

The server [automatically migrates account logs at startup](configuration.md#startup-maintenance).
To upgrade a user or item log manually, run `migrate` on an offline copy of the account directory.
Each run advances the log by one version and saves the original as `<stem>.vN`, where `N` is the
source version. Repeat the command for each remaining version.

Use `-p` or `--log-path` to specify the log file.

```sh
infumap migrate --log-path /path/to/copy/items.json
```

Keep backups and any migration reports private. If interrupted, check the log version before
retrying and preserve any conflicting backups or reports separately.


### reconcile

Compare item references with stored objects or compare two stores. Store names are `local`,
`s3_1` and `s3_2`. Both subcommands accept `-s` or `--settings` for the settings path.
The default is `~/.infumap/settings.toml`. Check the printed counts and error messages when
running this command in a script. The CLI can report an error and still exit with status 0.

#### missing sub-command

Use `-a db` to list the objects required by the current item logs that are missing from the
store given by `-b`. Run this check for each store to find objects missing everywhere.
The long forms of these options are `--a` and `--b`.

```sh
infumap reconcile missing -a db -b local
infumap reconcile missing -a db -b s3_1
```

The check includes items in the trash. Each version is a separate object. For example, if a
query references version 3, a store with only versions 1 and 4 is missing version 3. Local-only
chats have no object to check. The database can only be used as a source for listing.

Use two store names to list all objects present in the source (`-a`) and absent from the
destination (`-b`). This includes older versions and any unreferenced objects. Add `--copy`
or `-c` to copy those objects. Existing destination keys are skipped.

```sh
infumap reconcile missing -a s3_1 -b s3_2
infumap reconcile missing -a s3_1 -b local --copy
```

With `--copy`, `--concurrency` controls how many files are copied at once. It defaults to 1 and
must be 1 for a local destination. A failed copy is retried for about four minutes. The command
reports failures and continues until 20 files fail in a row. Run it again to retry failed copies.

#### orphaned sub-command

Use `-o` or `--o` to check a store for objects outside the current references. This command
only reports findings.

```sh
infumap reconcile orphaned -o s3_2
```

- **Superseded versions** have lower numbers than the version recorded for the query.
  Older backups may still reference them.
- **Possibly unpublished versions** have higher numbers, or belong to a query with no published
  version. An incomplete upload or restoring an older backup can produce this result.
- **Orphaned files** have no matching item of the right type and owner in the current logs.

Keep superseded versions for recovery. Moving a query to the trash leaves them in place.
Permanent deletion lists that query's versions in every configured store and removes them,
including incomplete uploads and snapshots referenced by older backups. Even a query with
no recorded version requires list access because the first upload may have been interrupted.
If a store fails, retry deletion after restoring access.


### rekey

Re-encrypt a user's object files in a local object store with a new object encryption key, writing them to another data directory. The source files are never modified. The current and new keys are prompted for, without echo. Use `keygen` to generate the new key.

The command processes originals and every stored version, including superseded snapshots. It preserves each filename and reports malformed or misplaced objects. It leaves the item database unchanged. Update the user's key separately as described below.

Options:
- **--user-id (required):** The id of the user whose files are re-encrypted.
- **--src (required):** The data directory holding the files to re-encrypt, in `<src>/user_<id>/files/`.
- **--dest (required):** The data directory to write the re-encrypted files to, in `<dest>/user_<id>/files/`. It is created if it does not exist, and cannot be the source.

Files already in the destination are skipped, so an interrupted run can be repeated. Check
the failure count before switching keys. The command reports files it cannot re-encrypt and
continues with the others. Run it again to retry failures. If the first 5 files attempted
all fail, it stops because the old key is probably wrong.

To change a user's key:

1. Stop the web server.
2. If the user's files are only in S3, copy them to the local object store first. This needs `enable_local_object_storage`:

   ```
   infumap reconcile missing -a s3_1 -b local --copy
   ```
3. Run `rekey`, with `--src` set to your data directory and `--dest` set to a new directory:

   ```
   infumap rekey --user-id <id> --src <data_dir> --dest <new_dir>
   ```
4. Move `<data_dir>/user_<id>/files` aside, and move `<new_dir>/user_<id>/files` into its place.
5. In `<data_dir>/user_<id>/user.json`, replace the value of `objectEncryptionKey` with the new key. The server does not allow this value to be changed, so the log has to be edited by hand.
6. Files in S3 are still encrypted with the old key. `reconcile missing` only copies files absent from the destination, so point your S3 settings at new, empty buckets, then copy the files to each of them:

   ```
   infumap reconcile missing -a local -b s3_1 --copy
   ```
7. Start the web server and check that files open.

The old key can still decrypt every copy made with it: the files moved aside and those in the old buckets, including any hidden object versions. If you are changing the key because it was exposed, delete them once the new copies are confirmed good. A backup made before the change has the old key in its `user.json`, so set the new key again after restoring one.


### restore

Decrypt / unpack a user backup file. A backup file includes the `user.json` and `items.json` log files. These will be output to the current directory, and you need to move them manually into the relevant user folder in the configured Infumap data directory.

The item log selects the exact version to read, even if newer objects exist. The archive contains
no object bytes or local chat transcripts. After restoring the logs, use `reconcile missing -a db`
with each destination store to check the referenced objects.

Options:
- **-b --backup-file (required):** Path to the backup file.
- **-k --key (required):** The encryption key used to encrypt the data, specified in the configuration for the instance that created the backup file.


### emergency

Automates pulling the latest backup file for a specific user and preparing a recovery directory
based on this, in a user-specified directory. Use this command in the event there is a problem with your server that you can't resolve quickly
and you need to urgently access information in Infumap. This command is also useful as simple a disaster
recovery test. Since there are a lot of parameters, it's a good idea to have a simple shell script set up so
that you can act quickly if/when the time comes. This command does not start the web server; after setup, run:
`infumap web --settings <directory>`.

The command refuses to run if `<recovery-dir>/data/user_<user-id>/files` exists, because that directory would be
replaced and may hold a full download of the user's files. Use a different recovery directory, or move it out of the way first.

- **--s3-backup-endpoint:** As per your Infumap settings.
- **--s3-backup-region:** As per your Infumap settings.
- **--s3-backup-bucket:** As per your Infumap settings.
- **--s3-backup-key:** As per your Infumap settings.
- **--s3-backup-secret:** As per your Infumap settings.
- **--s3-endpoint (optional):** As per your Infumap settings.
- **--s3-region (optional):** As per your Infumap settings.
- **--s3-bucket (optional):** As per your Infumap settings.
- **--s3-key (optional):** As per your Infumap settings.
- **--s3-secret (optional):** As per your Infumap settings.
- **--user-id:** The user id to retrieve the backup file for.
- **--encryption-key:** As per your Infumap settings.
- **--recovery-dir:** Directory where `settings.toml`, `data`, and `cache` should be created/updated.
- **--port (optional):** Port to write into generated `settings.toml` (default: 8042).
- **--enable-backup (optional):** Enable backup to S3 in generated `settings.toml`. You will need to manually restore the backup using the `restore` command to use it with your main instance.
- **--backup-period-minutes (optional):** Backup period in minutes to write into generated `settings.toml` (default: 1).


### compact

Manually write `items.json.compacted` for a user's item database. Chronological order is not maintained.
Stop the server before running this command or installing its output. Keep the original log as a recovery
copy when replacing it with the compacted version. The command refuses to overwrite an existing candidate.

Server startup automatically compacts account `user.json` and `items.json` - you should generally never need
to use this manual command.

Options:

- **-i --id:** The user id.
- **-s --settings (optional):** Path to a toml settings configuration file. If not specified and the `env_only` config value is not defined via an environment variable, `~/.infumap/settings.toml` will be used (and auto-created if it doesn't exist).

### extract

Extract derived text artifacts from PDFs or images. This command has two subcommands:

- `extract pdf`
- `extract image`

These commands pipeline source-object reads from object storage and are optimized for throughput. When `--delay-secs=0`,
they will overlap gpu tool service requests.

These commands replicate functionality that infumap web runs in the background. Running them at the same time as infumap web, when `gpu_tools_url` reports extraction endpoints, is unintended usage, and may result in bad state.

#### extract pdf

Run standard PDF extraction. Overwriting standard text preserves high-quality text and reconstruction
jobs. To create or replace [high-quality text](chats.md#high-quality-pdf-extraction), use **ⓘ** in Infumap.

Options:

- **-s --settings (optional):** Path to a toml settings configuration file. If not specified, `~/.infumap/settings.toml` will be assumed.
- **--service-url (optional):** Override the `pdf_extract` endpoint discovered from `gpu_tools_url` for this process.
- **--delay-secs (optional):** Sleep for this many seconds after each text extraction request in this process. Defaults to `0`.
- **--item-id (optional):** Extract standard text for this PDF, replacing any existing standard copy.
- **--container-id (optional):** Extract text only for PDFs within this container subtree, then exit after the finite batch completes. By default, items with existing extraction artifacts are skipped.
- **--overwrite (optional):** When used with `--container-id`, reprocess items even if extraction artifacts already exist. `--item-id` always overwrites.
- **--list-failed (optional):** List PDFs for which text extraction previously failed, then exit. When combined with `--container-id`, only failures within that subtree are shown.
- **--mark-failed-item-id (optional, repeatable):** Write a failed text-extraction manifest for this PDF and exit without contacting the extraction service. This keeps the item from being retried until you explicitly reprocess it.
- **--mark-failed-reason (optional):** Reason string to store in manifests written via `--mark-failed-item-id`.
- **--delete-all (optional):** Delete both standard and high-quality PDF text and all reconstruction jobs, including saved pages. Original PDFs and image-tagging results are preserved. Requires exactly one of `--dry-run` or `--force`.
- **--dry-run (optional):** List both versions and jobs that `--delete-all` would remove without deleting anything.
- **--force (optional):** Perform the deletion requested by `--delete-all`.

#### extract image

Run the image captioning and tagging processing loop for supported images.

Options:

- **-s --settings (optional):** Path to a toml settings configuration file. If not specified, `~/.infumap/settings.toml` will be assumed.
- **--service-url (optional):** Override the `image_extract` endpoint discovered from `gpu_tools_url` for this process.
- **--delay-secs (optional):** Sleep for this many seconds after each image tagging request in this process. Defaults to `0`.
- **--item-id (optional):** Tag only this item. The item must have a supported image MIME type. Existing image-tag artifacts are overwritten.
- **--container-id (optional):** Tag only supported images within this container subtree, then exit after the finite batch completes. By default, items with existing image-tag artifacts are skipped.
- **--overwrite (optional):** When used with `--container-id`, reprocess items even if image-tag artifacts already exist. `--item-id` always overwrites.
- **--list-failed (optional):** List supported images for which image tagging previously failed, then exit. When combined with `--container-id`, only failures within that subtree are shown.
- **--mark-failed-item-id (optional, repeatable):** Write a failed image-tagging manifest for this image and exit without contacting the image tagging service. This keeps the item from being retried until you explicitly reprocess it.
- **--mark-failed-reason (optional):** Reason string to store in manifests written via `--mark-failed-item-id`.
- **--delete-all (optional):** Delete all derived image-tagging results while leaving PDF text-extraction results untouched. Requires exactly one of `--dry-run` or `--force`.
- **--dry-run (optional):** Show which image-tagging results `--delete-all` would remove without deleting anything.
- **--force (optional):** Perform the deletion requested by `--delete-all`.

### fragment

Build on-disk fragment artifacts from text artifacts without starting the web server.

This command has four subcommands:

- `fragment image` builds search fragments from image-tagging and geo artifacts.
- `fragment markdown` builds search fragments directly from Markdown file objects.
- `fragment text` builds search fragments directly from plain text file objects.
- `fragment pdf` builds search fragments from the [active PDF text](data.md#pdf-text-versions).

Do not run this command at the same time as infumap web - it will compete for the same work and may result in bad state.

Options:

- **-s --settings (optional):** Path to a toml settings configuration file. If not specified, `~/.infumap/settings.toml` will be assumed.
- **--item-id (optional):** Build fragments only for this item.

### rebuild-search-index

Build fresh per-user lexical search indexes from the current item database and search-fragment artifacts. This command rebuilds both item-title and document-fragment lexical indexes.

For chats, the rebuild reads the [local transcript](data.md#chats) and indexes only user messages
and completed answers. If the local file is missing and the item log references a published snapshot,
the command restores that version from the configured stores. If recovery fails, fix access to the
snapshot and rerun the command.

Stop the Infumap web server before running this command. The existing lexical indexes remain in place while temporary replacements are built. After a user's temporary indexes are complete, they are compacted and installed for that user.

The rebuild commits work and writes a checkpoint after each batch. It is safe to interrupt with Ctrl-C. Running the same command again resumes from a valid checkpoint. If the set of users or items changed after the checkpoint was written, the partial rebuild is discarded and a fresh one begins.

When a rebuild finishes, its checkpoint is removed. Consequently, running `rebuild-search-index` again performs another fresh rebuild; a complete existing index does not make the command a no-op.

Deleting `document_fragments_tantivy` or `item_titles_tantivy` is safe because both directories contain derived data. Search coverage for existing items is absent until `rebuild-search-index` recreates them. New or changed items only repopulate their own entries through live item-level indexing.

Index files have these roles:

- `document_fragments_tantivy`: lexical document and image-derived text.
- `item_titles_tantivy`: lexical item titles and title context.

Normal item additions, changes, and deletions update only the affected lexical documents. To limit disk activity, they are committed in batches, at most once every 10 minutes per user (sooner for very large batches), so changes can take up to 10 minutes to reach search. Deleted items never appear in results, even before their entries are removed. This still uses BM25: corpus statistics are evaluated from the current Tantivy index at query time, so adding an item does not require rebuilding old documents. Removed documents leave internal tombstones that can make corpus statistics slightly approximate until they are merged away. The web server merges index segments in the background about once a day, so running this command is not needed for routine upkeep.

This is a repair tool: routine additions and regenerated content become searchable through the web server's background workers without it. The `Search processing` and `Search needs attention` pages, opened from the icons at the bottom right of the empty Search screen, reflect live processing activity and do not depend on this command.

Example:

```
infumap rebuild-search-index
```

Options:

- **-s --settings (optional):** Path to a toml settings configuration file. If not specified, `~/.infumap/settings.toml` will be assumed.
- **--batch-size (optional):** Number of items committed per checkpoint. Defaults to `100`. Smaller batches reduce repeated work after interruption; larger batches create fewer temporary index segments.

### geo

Reverse geocode GPS-tagged supported images without starting the web server.

This command looks for supported image items that already have saved image-tag/caption output in the local `text` artifact directory. When the saved image-tag JSON includes `image_metadata.gps_latitude` and `image_metadata.gps_longitude`, Infumap calls a reverse-geocoding service and stores the full JSON response beside the image-tag artifact as `<item_id>_geo.json`, along with a separate `<item_id>_geo_manifest.json`.

By default, the command targets the Geoapify reverse-geocoding API and expects an API key in the `geoapify_api_key` configuration property or `INFUMAP_GEOAPIFY_API_KEY`.

Options:

- **-s --settings (optional):** Path to a toml settings configuration file. If not specified, `~/.infumap/settings.toml` will be assumed.
- **--service-url (optional):** Override the reverse-geocoding service URL. Defaults to Geoapify's reverse endpoint.
- **--item-id (optional):** Reverse geocode only this supported image item. Existing geo artifacts are overwritten. The command exits after processing the one item.
- **--overwrite (optional):** Reprocess items even if geo artifacts already exist. `--item-id` always overwrites.
- **--max-requests (optional):** Maximum number of external reverse-geocoding API requests to send in this run. Reused in-memory cache hits do not count toward the limit.
- **--delay-secs (optional):** Sleep for this many seconds after each external reverse-geocoding request. Defaults to `0`.

### stats

Show comprehensive local instance statistics without starting the web server.

The report includes overall item counts, per-item-type counts, supported image and PDF counts, declared data byte totals, image coverage (tagging plus geo), PDF text-extraction coverage, and per-user summaries. In the human-readable report, geo is grouped under the Images section. With `--json`, the same information is emitted as structured JSON.

Options:

- **-s --settings (optional):** Path to a toml settings configuration file. If not specified, `~/.infumap/settings.toml` will be assumed.
- **--json (optional):** Emit machine-readable JSON instead of the default human-readable report.

## API Commands

### tool

Call the built-in read-only LLM tools directly, without invoking an LLM. Requires a running Infumap
web server and a CLI session created with `infumap login`.

The command prints the tool's result to stdout as the model reads it, in plain text. Tool failures
print the error JSON, pretty-printed, on stdout, report a diagnostic on stderr, and exit with a
nonzero status. Session or
transport failures report a diagnostic on stderr and also exit with a nonzero status.

```bash
infumap tool infumap_search "acme onboarding"
infumap tool infumap_search "budget" --within infumap://<page_id>
infumap tool infumap_search "budget" --page-num 2
infumap tool infumap_get_fragment infumap://<item_id>
infumap tool infumap_get_fragment <item_id> --fragment-ordinal 4
infumap tool infumap_search "budget" --session work --collection <collection_id>
infumap tool infumap_search "budget" --except <collection_id>
infumap tool infumap_search "budget" --scope-item <item_id> --scope-item <item_id>
```

Both subcommands accept `-s --session <name>` (default: `default`), `--collection <collection_id>`,
`--except <collection_id>` and `--scope-item <item_id>`. These options may appear before or after the tool
name. `--collection` limits the tool to the [collection](scopes.md#collections)'s members and their children
at every depth. Attachments must be added separately. `--except` hides the members and all their children
and attachments at every depth. A missing, trashed or unflagged collection fails the request. It never
falls back to an unrestricted call.

`--scope-item` limits the tool to the item and everything inside it, in place of a collection. It can be
repeated, up to 32 times. Ids of items that no longer exist are left out, and the request fails if none remain.

`tool infumap_search <text>` accepts:

- **--within:** Page or table link, or bare id, to search within.
- **--page-num:** One-based page of 10 results (default: 1).

`tool infumap_get_fragment <link_or_item_id>` accepts:

- **--fragment-ordinal:** Zero-based starting fragment (default: 0).
- **--inspect** shows a recipe's settings or a work item's settings, status and up to ten sources
  per input. For a page, table or composite it lists field counts across direct children and links
  to attached recipes. Keep `--inspect` when requesting the next fragment.

The tools use the same argument handling, access checks, and result formatting as chat. A result
ending with a `The item continues.` or `For more results,` line has more: run the command again with
`--fragment-ordinal` or `--page-num` set to the value it gives. The local `fragment` command builds artifacts and is
separate from `tool infumap_get_fragment`, which reads them and renders live container contents.

With an authenticated session, you can also call `POST /chat/tool` directly. This example searches one collection.

```json
{"name":"infumap_search","arguments":{"text":"budget"},"scope":{"kind":"collection","id":"<collection_id>"}}
```

Both `infumap_search` and `infumap_get_fragment` accept an optional `scope`. To limit the call to specific items
and their descendants, use `"scopeItemIds":["<item_id>"]` in place of `scope`. Without either, the call covers
the whole workspace. The endpoint returns the result as `text/plain`, or a JSON `error` with HTTP 400 for a tool
error or invalid request and 403 without a session. Requests are limited to 16 KiB.

### login

Open a long-running session on an Infumap instance. An entry in `~/.infumap/cli/sessions.json` is added to keep track of the session.

An open session is required before using other CLI commands that communicate with a running web instance.

Sessions are named. If you don't specify a name, "`default`" will be assumed.

Options:
- **-s --session (optional):** The session name.


### logout

Closes an open session. If no session name is specified, "`default`" will be assumed.

Options:
- **-s --session (optional):** The session name.


### ls

List the children and attachments of an item.

Options:
- **-s --session (optional):** The session name. If no session name is specified, "`default`" will be assumed.
- **-i --id (optional):** The item id. If omitted, the root container of the session user will be assumed.

Tip: You might find the console ctrl-w "kill last word" command useful when executing this command multiple times in a row.


### note

Add a note.

Options:
- **-s --session (optional):** The session name. If no session name is specified, "`default`" will be assumed.
- **-c --container-id (optional):** The id of the container to add the note to. If omitted, the note will be added to the root container of the session user.
- **-n --note (required):** The note to add. Should be in quotes (" ").


### reprocess

Ask a running Infumap server to refresh standard PDF text or an image description and rebuild search
fragments. Manual edits to the refreshed copy are lost. An image's location lookup is kept.
Search updates are committed in batches, normally within about 10 minutes.

For a PDF with published high-quality text, Docling refreshes only the standard copy. Search rebuilds
from the published high-quality text independently. To replace that text, use **ⓘ → Run again**.

Options:
- **-s --session (optional):** The session name. If no session name is specified, "`default`" will be assumed.
- **-i --id (required):** The id of the item to reprocess.
- **--pdf-conversion-timeout (optional):** For a PDF, the conversion time limit for this attempt, e.g. `4h`, `90m` or `3600` (seconds), up to 24 hours. Otherwise the GPU service default (1 hour) is used.

Progress is shown on the `Search processing` page and at `/files/<item_id>/search-status`.


### upload

Bulk upload files or images (item type is auto detected) to an infumap container. This is more reliable / convenient than drag and drop for large numbers of files.

```
infumap upload <DIRECTORY> -c <container_id>
```

Uploads are not recursive. Hidden entries (names beginning with a dot, such as `.DS_Store` or `.git`) are skipped by default, with a count of skipped entries shown.

Arguments:
- **DIRECTORY (required):** The path of the directory to upload files from. Entries not skipped must be regular files (no links or directories).

Options:
- **-s --session (optional):** The session name. If no session name is specified, "`default`" will be assumed.
- **-c --container-id (required):** The id of the container to add the files to.
- **--include-hidden (optional):** Include entries whose names begin with a dot. Hidden directories and links are rejected like other directories and links.
- **-r --resume (optional):** By default, if the Infumap container has a file or image with the same name as a file in the local directory, the bulk upload operation will not start. If this flag is set, these files will be skipped instead.
- **-a --additional (optional):** By default, an attempt to upload files to an Infumap container that contains files with names other than those in the local directory will fail. Setting this flag disables this check.


### pending

List or approve pending users. Requires a session as `root`. People can only sign up when `enable_signup = true` is set
in the instance's settings.

Options:
- **-s --session (optional):** The session name. If no session name is specified, "`default`" will be assumed.

#### list sub-command

Lists all pending users


#### approve sub-command

Options:
- **-u --username (required):** The username of the pending user to approve.
