## Configuration

You can specify configuration in a .toml file, or via environment variables or a combination of both.

Configuration values specified via environment variables should be prefixed with `INFUMAP_` and are case insensitive. Values specified in this way will override those in the settings file. You can specify that configuration should be exclusively taken from environment variables by setting the `INFUMAP_ENV_ONLY` environment variable to `true`. In this case, no `settings.toml` file will not be loaded or auto-created.

For documentation on each of the properties, refer to comments in the auto-generated `settings.toml` file, or [the template file](../infumap/default_settings.toml) in the source tree from which this is derived.

### Startup maintenance

Server startup automatically migrates account logs and then compacts each `user.json` or `items.json` that
can save at least `startup_compact_min_savings_bytes` (default `1048576`, or 1 MiB). This setting must be a
positive integer; zero, negative, fractional, boolean, and out-of-range values are rejected. It can also be
supplied as `INFUMAP_STARTUP_COMPACT_MIN_SAVINGS_BYTES`. There are no
migration/compaction off switches or percentage threshold. With `enable_s3_backup = true`, account maintenance
requires a permanent snapshot of both logs before migration starts or compaction installs. Compaction
preparation/upload failure skips the optional operation; a required migration failure blocks startup. The
shared `pending_users.json` is migrated with a local pre-migration snapshot and is excluded from these S3 snapshots
and automatic compaction. See [migration](cli.md#migrate), [compaction](cli.md#compact), and
[restoring maintenance archives](cli.md#restore) for recovery behavior.

The v46 to v47 item log upgrade preserves existing items and leaves chat transcripts on local disk.
Older servers cannot open v47 logs. If you need to roll back, the v46 copy in
`items.v46.before-migration` contains only changes made before the upgrade.

Each account log has two independent local recovery slots, named from the source schema version:
`<stem>.vN.before-migration` and `<stem>.vN.before-compaction`. Migration v37 → v40 followed by compaction
retains both `items.v37.before-migration` and `items.v40.before-compaction`. Keep the latest snapshot of each
purpose per log; a subsequent compaction refreshes only the pre-compaction recovery point, and a subsequent
migration refreshes only the pre-migration recovery point. Older snapshots of that same purpose are pruned
only after successful installation. A same-version snapshot is replaced atomically with the newly synced source
copy before installing the candidate, so the immediate input is available if replacement is interrupted.
Pending users keep only `pending_users.vN.before-migration`. Existing `.previous` and bare `.vN` recovery files
are preserved unchanged, as are manual/unrelated files and permanent S3 archives. No timestamps or additional
local snapshot history are introduced.

Savings are measured from the actual candidate file after migration, independently for each account log.
Saving exactly the configured number of bytes qualifies. With the default, 100 MiB becoming 99 MiB qualifies,
while 500 KiB becoming 100 KiB does not. Candidate generation, validation, and any required upload can add startup
time proportional to the logs' size; compaction runs only on startup and does not bound growth between restarts.

With S3 backup enabled, maintenance uses the backup provider and `backup_encryption_key`, independently of
the object stores configured for file/image data. A migration chain creates one pre-chain archive; qualifying
compaction creates its own pre-compaction archive of the current pair. Neither updates regular backup tracking.
All binaries sharing the bucket must support these archive names before the first maintenance upload;
older binaries may reject them when listing backups. Existing regular backups remain readable.

Permanent archives are excluded from every Infumap automatic cleanup path, including regular backup retention.
Bucket lifecycle rules, manual deletion, and other clients remain outside that guarantee. Keep the original
archive filenames and the encryption keys used to create them. Archives consume storage until removed externally;
rotating the configured key does not re-encrypt existing archives. See [restore](cli.md#restore) for manual recovery.

Run only one Infumap binary against a data directory at a time, including offline writing commands. Logs are
replaced individually; an interruption can leave files at different schema versions. The next startup finishes
required migrations before serving. Unfinished maintenance scratch files are discarded rather than promoted.
A failure reported after the final rename may mean the new file is already installed; inspect the active log
and the reported retained-snapshot path before manually replacing anything.

At the default `info` log level, maintenance reports transformations and measured candidates with account/file,
schema versions, input/output bytes, bytes saved, elapsed time, archive key, and retained source where applicable.
Startup logs also show account discovery, migration requirements, each intermediate migration step, candidate
replay/validation, archive preparation/upload, per-account compaction completion/errors, and final loaded item
counts, epochs, and container sync versions. Already-current schemas, absent pending users, small-file skips,
and insufficient savings have explicit explanations at `info`, so a startup with nothing to change is visible.
Use `log_level = "debug"` or `INFUMAP_LOG_LEVEL=debug` for temporary-file paths and cleanup, per-root traversal
counts, candidate syncing, purpose-specific snapshot rotation, and atomic replacement details. Encryption keys and
log contents are not included in these diagnostic messages.

### GPU tools and chat

Configure `gpu_tools_url` to point at either the local GPU gateway or a single direct GPU tool service. Infumap calls `GET /gpu-tools` on that URL to discover supported endpoints such as `/image-extract`, `/pdf-extract`, and `/pdf-extract-caption-only`.

When configured and reported by `/gpu-tools`, the web server uses these services to maintain derived artifacts in the background: PDFs are text-extracted, images are tagged, fallback first-page PDF captions can be generated when extracted text produces no search fragments, image/PDF search fragments are generated from those artifacts, and lexical search indexes are updated after fragment or title changes.

Search is local and lexical. Full-user searches use BM25-backed title and search-fragment indexes; no embedding service is required.

For [high-quality PDF extraction](chats.md#high-quality-pdf-extraction), set `gpu_tools_url` to the
gateway. The **ⓘ** popup checks for `pdf_reconstruct_jobs` in `GET /gpu-tools`. That entry requires
the PDF service and a working vision model with its projector. Discovery results are cached for a
minute. Owners start these jobs explicitly. Previously extracted text remains available when GPU
tools are offline.

When the GPU gateway reports a `chat` endpoint, the **GPU tools** chat provider offers the same
model used for image extraction and high-quality PDFs. The [GPU launcher](../tools/gpu/README.md#choose-the-shared-vision-and-chat-model)
requires a model argument. Run `./tools/gpu/run.sh qwen9b` for Qwen3.5-9B or
`./tools/gpu/run.sh qwen35b` for Unsloth Qwen4-35B-A3B Q6.
For [DwarfStar4](../tools/gpu/README.md#dwarfstar4), start GPU tools in external
mode and load the matching vision encoder on the model server.
After restarting GPU tools, click the chip icon beside the model name below the chat input to refresh
the model list, context size and reasoning choices. The built-in provider requests High for
chat set to Default when the model advertises High. Otherwise Default uses the server setting.
[Check the active model](../tools/gpu/README.md#check-the-active-model)
against a newly completed PDF. Changing models leaves existing extractions unchanged.
Chat requests share the GPU with background extraction, so replies can be slower during processing.
Infumap trusts the built-in GPU tools endpoint. Configure it only within your trusted environment.
All entries in `chat_providers` default to `trusted = false`, including a configured provider
with the id `gpu_tools` that replaces the built-in provider. Set `trusted = true` only
for a provider that keeps all prompts, attachments and tool results inside the trusted environment.
Trust applies to every model on the provider. Private and Guarded chats reject untrusted providers,
including for title generation. A loopback address alone does not establish trust.

In the macOS app, select **Trusted for Private and Guarded chats** in **Chat Providers**.
Changing the API base URL in the editor clears this checkbox.

Other chat providers must speak the OpenAI Chat Completions protocol. Each entry requires
a stable `id` (also its display label), an API base `url` including its version path and an
`adapter`. The `api_key` is optional. The built-in GPU tools provider selects its adapter
automatically.

```toml
chat_providers = [
  { id = "local", url = "http://127.0.0.1:8080/v1", adapter = "openai_compatible", trusted = true, discover_models = false },
  { id = "openrouter", url = "https://openrouter.ai/api/v1", adapter = "openrouter", api_key = "YOUR_KEY" },
]
```

This syntax keeps subsequent settings at the root of the TOML file. Provider IDs contain 1–64 ASCII
letters, digits, dots, underscores or hyphens. Profiles, favorites and chats store those IDs, so keep
them stable. `url` can also be the full chat completions URL. Infumap appends
`chat/completions` to the API base; it does not insert `/v1` automatically.

`discover_models` defaults to `true`: Infumap discovers models through `GET <url>/models`, using the
API key when needed, and users select an explicit model from the catalog. Generic discovery preserves
the returned order.

For a local server whose active model changes frequently, set `discover_models = false`. Infumap
skips the model catalog and sends `"model": "default"`. The picker shows the active model
alias when `llama_cpp` reports one in `/props`. Otherwise it shows **Server default**.
The optional `model_name` changes that request ID and the displayed choice, for example:

```toml
chat_providers = [
  { id = "local", url = "http://127.0.0.1:8080/v1", adapter = "openai_compatible", trusted = true, discover_models = false, model_name = "my-alias" },
]
```

`model_name` must be nonblank and is only accepted when discovery is disabled. Configure the server
to accept the chosen ID or alias; Infumap sends it literally. With a stable alias, profiles continue
to work when you change the underlying model. Existing profiles with a different saved model ID
must select the new choice once. Configure only models that support tool calling: generic catalogs
may not report this capability.

The `openrouter` adapter requires discovery, rejects `discover_models = false` and `model_name`, and
never accepts `"default"` as a request model. The former `models` configuration field is rejected;
replace it with discovery or `discover_models = false` plus an optional `model_name` for a single ID.

Choose `openai_compatible` for a generic endpoint that uses standard messages and the
`reasoning_effort` parameter. This is the initial choice for new providers in macOS Settings.
If an existing entry omits `adapter` or uses the former name `openai`, set it to
`openai_compatible` or choose the adapter for your server before restarting Infumap.

`openrouter` uses the catalog to show models with tool support, their reasoning levels and
the generation settings each model advertises. It leaves reasoning at the provider default
until you select an effort.

For [per-chat generation settings](chats.md#generation-settings) on a local server, choose
the matching adapter below. Infumap does not infer it from the provider ID or URL. Keep the provider
ID unchanged when editing an existing provider.

```toml
chat_providers = [
  { id = "llama", url = "http://127.0.0.1:8080/v1", adapter = "llama_cpp", trusted = true, discover_models = false },
  { id = "mac", url = "http://127.0.0.1:8000/v1", adapter = "omlx", trusted = true },
  { id = "ds4", url = "http://127.0.0.1:8081/v1", adapter = "dwarfstar4", trusted = true },
]
```

- `llama_cpp` reads reasoning levels, context length and sampling defaults from `/props`
  when discovery returns one model or `discover_models = false`. With discovery disabled,
  Infumap skips `/models` and keeps the configured request ID. Reopen **Model and provider**
  after switching models to refresh these settings.
- `omlx` supplements the model catalog with per-model reasoning levels from `<url>/models/status`.
  Set the provider's `api_key` to an oMLX subkey if this endpoint requires authentication
  even when the model list is public. If status is unavailable, generation settings
  still work. Forced oMLX settings can override the chat's choices.
- `dwarfstar4` reads effort levels from `reasoning.supported_efforts` in the model catalog.
  A `reasoning_effort` entry in `supported_parameters` alone does not specify which levels
  are available. GPU tools detects DwarfStar4 automatically.

All three send `chat_template_kwargs.enable_thinking` with a specific `reasoning_effort`.
The llama.cpp and DwarfStar4 adapters replay reasoning text and convert later system messages
to user messages. A provider's adapter is independent of its ID and trust setting.

Infumap uses the reasoning levels each provider advertises. Remove `reasoning_efforts`
from existing provider entries before starting Infumap. The setting is no longer accepted.

`chat_providers` can also be supplied as a JSON string through `INFUMAP_CHAT_PROVIDERS`. Likewise,
`chat_tool_servers` accepts a TOML array or a JSON string through `INFUMAP_CHAT_TOOL_SERVERS`.
For example:

```sh
export INFUMAP_CHAT_PROVIDERS='[{"id":"local","url":"http://127.0.0.1:8080/v1","adapter":"openai_compatible","api_key":"YOUR_KEY","trusted":true,"discover_models":false}]'
export INFUMAP_CHAT_TOOL_SERVERS='[{"id":"web_search","url":"http://127.0.0.1:8791/mcp/search"},{"id":"web_fetch","url":"http://127.0.0.1:8791/mcp/fetch"}]'
```

The standalone IMWebSearch MCP server exposes `web_search` at `/mcp/search` and
`web_fetch` at `/mcp/fetch`. Configure them as separate entries so search
and fetch can each be selected or replaced independently. Each entry's stable `id` also serves as its
display label; omit either entry if it is not needed.

IMWebSearch returns up to 10 results per `web_search` call. Infumap passes the tool arguments
through unchanged, so each search server controls its own result count. In Chat, Infumap adds
a reminder after four web searches in a user turn without enforcing a search limit. Call counts,
mode and model stay in Infumap. With LLM logging enabled, tool-call context is recorded in
`/tmp/llm.txt`.

IMWebSearch is a separate project, typically checked out alongside Infumap. Start it with
`./run.sh` from its own directory; Infumap does not start it. See its
[integration guide](../../imwebsearch/INFUMAP.md) for setup. Provider credentials, browser setup
and native PDF extraction are configured in `~/.imwebsearch/config.toml`. Set Infumap's fetch
`timeout_secs` above the whole IMWebSearch fetch budget, for example 330 seconds for a
300-second sidecar budget.

Chat uses the [privacy mode](chats.md#privacy) selected for each turn. Private blocks external tool
calls and downloads, Guarded reviews them, and Unrestricted permits them. Guarded is the default
and replaces both previous approval modes. These restrictions govern chat content and tool arguments.
Catalog discovery can still contact configured servers to list available models and tools.

Guarded review uses the `chat` endpoint discovered through `gpu_tools_url`, even if you configure a
chat provider named `gpu_tools`. The endpoint must report a single active model and support
non-streaming JSON chat completions. The reviewer requests Low reasoning effort and uses no
tools or other provider. The model server controls the output token budget. Infumap allows
up to 30 minutes between reads and accepts responses up to 4 MiB including reasoning.
If discovery or review fails, the reply is malformed or any decision is missing, all external
calls in that round require manual approval.

Each `chat_tool_servers` entry also accepts these settings.

- `require_approval` (default `false`) requires manual approval for every permitted call when set to
  `true`, even in Unrestricted mode or after a successful Guarded review. Background work refuses
  these calls. Setting it to `false` leaves the privacy checks in place.
- `external_requests` (default `true`): the source may forward tool arguments to external services.
  Set `false` only for a trusted source that keeps arguments inside the trusted environment.
  The classification comes from server configuration, never from tool descriptions or read-only hints.

The web-search sidecar remains external even when its MCP endpoints listen on localhost, because it
sends queries and URLs to web services. Discovery includes both settings so the Tools picker can show
external disclosure and mandatory approval requirements.

`web_download_url` lets a chat that can add items save web pages as Text items and save original PDFs
as File items. The model gives an item a web address, and Infumap stores the response directly.
IMWebSearch provides the service with this setting.

```toml
web_download_url = "http://127.0.0.1:8791/download"
```

Only `infumap_import` calls the service. It sends a JSON `POST` with `{"url":"…"}` for a text response
or `{"url":"…","format":"pdf"}` for the original bytes as `application/pdf`. Successful responses
include the URL after redirects in `X-Final-Url`. Errors use an error status and `{"error":"…"}`.
Text downloads can also return a PDF's extracted text. A tool call can download up to 16 MiB of text
per item and 64 MiB in total, plus up to 128 MiB of PDF bytes per file and in total. A failed download
leaves out that item and its attachments. Guarded reviews the requested addresses before downloading.

Work items are model requests stored as items, each with one result. The server runs queued work items
in the background, `work_item_concurrency` at a time (default `1`, at most `64`). Raise it only if the
model server answers several requests at once, for example a llama-server with more than one slot.
The work-item editor estimates input size at four characters per token. If the model server rejects a
request, the failed run shows its error.

Work items and recipes can enable Infumap reads and individual `chat_tool_servers` sources.
The runner offers only MCP tools with `annotations.readOnlyHint` set to `true`. That hint is
a declaration by the server. Configure only servers you trust. An unavailable selected source or a
server with no read-only tools fails the run.

**Work queued by a chat** retains its privacy mode. **Independently started work** skips chat
privacy checks. Neither can show approval prompts. Both refuse individual calls that need manual
approval, including calls to sources with `require_approval = true`. Other calls can still run.
Tool arguments may include private data. Tool-enabled work allows up to
8 rounds and 24 calls per item, with a 10-minute timeout for tool discovery and inference.
The last-run log in `user_<user-id>/work/<work-item-id>.json` contains model requests, replies and tool
results. Protect it like the inputs.

```toml
work_item_concurrency = 1
```

API keys are instance wide: every user shares the configured credentials and any associated spending.
They are sent as Bearer tokens by the server and are never included in the browser's provider catalog.

Discovered catalogs are cached separately for each provider configuration: five minutes for generic
providers, six hours for OpenRouter. OpenRouter's public catalog is fetched anonymously and provides
model names, context sizes, prices and reasoning choices. If refreshing fails, the last successful
catalog remains available for browsing and is labelled unverified. A failed or stale discovery cannot
establish that a saved model disappeared; its explicit selection can still be tried at the provider.

Accounts start without query profiles. Until a user saves a profile, new chats use the
first provider with an available model, then that provider's first model, in configuration/catalog
order, and Infumap tools plus tool sources with `enabled_by_default`. This is worked out from the
current catalog each time, so providers configured later are picked up. If no model can be found, users
choose one before sending a message. Changing server configuration does not rewrite saved profiles or existing chats.
The old `llama_server`, `llama_servers`, `llama_server_url`, `openrouter_api_key`, `chat_default_backend`
and `chat_default_openrouter_model` settings are ignored, like other unrecognized settings.

Once a user has profiles, new chats copy the first one in **Manage profiles…** once. Picking a different profile or changing the model, reasoning effort, scope or tools affects
only that chat. The last choice never automatically becomes the account default. Profiles and
model favorites are saved with the account and included in account backups. See
[Query profiles](chats.md#query-profiles) for the controls.

Chat requests use the explicit saved provider ID, model ID and effort. With discovery disabled, the
saved model ID is `model_name` (default `"default"`), and the provider resolves it to the actual model.
An unavailable selected provider, model, scope or tool source is reported rather than replaced with a server default or silently
disabled. Search needs no model and uses only its selected scope.
