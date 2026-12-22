# GPU Services

This folder contains two HTTP tools plus a shared HTTP gateway:

- `gateway`
- `image_extract`
- `pdf_extract`

The `image_extract`, `pdf_extract`, and `gateway`
launchers require Python 3.10 through 3.13 because the pinned API and ML
dependencies do not install reliably on Python 3.9 or 3.14. By default they
reuse a valid service `.venv`, then try common versioned `python3.x`
executables, Homebrew Python installs, and common macOS install locations before
plain `python3`. Set `PYTHON_BIN=/path/to/python3.13` to force a specific
interpreter.

Install a vision-capable `llama-server` on your PATH, or set
`IMAGE_TAGGING_LLAMA_BIN` to its executable. From the repo root, start all
three services with the usual 9B model.

```bash
./tools/gpu/run.sh qwen9b
```

For Qwen4 Q6, local weights or an external server, see
[Choose the shared vision and chat model](#choose-the-shared-vision-and-chat-model).

By default the gateway listens on `127.0.0.1:8787` and forwards:

- `/gpu-tools` as the discovery endpoint for Infumap web
- `/image-extract` to the image extract service
- `/image-extract-caption-only` to the image extract service
- `/pdf-extract-caption-only` to the image extract service
- `/pdf-extract` to the PDF extract service
- `/pdf-extract-native` to the PDF extract service for strict native-only text
  extraction, advertised as `pdf_extract_native`; it never performs OCR and
  rejects documents whose native text is unusable or incomplete
- `/pdf-extract/jobs` as the gateway-owned async PDF extraction job API
- `/pdf-reconstruct/jobs` for [high-quality background reconstruction](#background-pdf-reconstruction)
- `/llm/v1/chat/completions` to the shared model server,
  advertised as `chat`, so Infumap can offer the image extraction model for
  chat without further configuration. `/llm/v1/models` lists it with the
  context the server was started with. Chat requests do not take the global
  GPU lock described below

Ordinary PDF uploads and the existing async job API retain OCR fallback. The
native-only endpoint shares their GPU serialization and conversion watchdog,
but has no async job API. It additionally advertises an optional absolute
`X-Pdf-Request-Deadline-Unix-Ms` protocol that bounds native upload/queue/conversion
work across gateway and worker; web fetch requires this capability. Gateway and
worker clocks must be synchronized. Legacy uploads keep their existing timing. See [PDF extraction](pdf_extract/README.md#native-only-extraction)
for its policy metadata and errors.

The child services keep their own defaults:

- `image_extract`: `127.0.0.1:8788`
- `pdf_extract`: `127.0.0.1:8790`

For a gateway on the Infumap host, put this in Infumap's
[`settings.toml`](../../docs/configuration.md#gpu-tools-and-chat) and restart
Infumap after changing the setting. For a separate GPU host use the gateway
address reachable from Infumap. High-quality extraction requires the gateway.

```toml
gpu_tools_url = "http://127.0.0.1:8787"
```

Hugging Face, llama.cpp, PyTorch, Transformers, and Docling downloads use their
standard library cache locations, such as `~/.cache/huggingface` and
`~/.cache/torch`. RapidOCR, used for PDF OCR, stores its models inside its
package in `pdf_extract/.venv-docling`.

## Background PDF reconstruction

The gateway advertises `pdf_reconstruct_jobs` in `GET /gpu-tools` when the PDF
service can confirm a healthy vision model. For llama.cpp it checks
`/health`, `/props` and `/v1/models`. Check that the projector loaded and
`modalities.vision` is true. For [DwarfStar4](#dwarfstar4), check the loaded
model's input modalities in `/v1/models`. Infumap caches discovery for a minute.

Update the Infumap server, gateway and PDF service together. All three
must support prompt version 7 and job protocol 3. Restart both Infumap and
GPU tools after updating. Existing published PDFs stay in use. Older unfinished
requests, including staged results, lack a recorded reasoning effort. Choose
**Retry** in **ⓘ** to restart each one from page 1.

| Gateway request | Result |
| --- | --- |
| `POST /pdf-reconstruct/jobs?prompt_version=7&job_protocol=3&reasoning_effort=low` | Upload one multipart `file`. Use a unique `Idempotency-Key` per submission. Returns the job ID and initial status. |
| `GET /pdf-reconstruct/jobs/{id}` | Read status, page count, completed pages, model, prompt version, resume token and any error. |
| `GET /pdf-reconstruct/jobs/{id}/pages/{n}` | Fetch a completed physical page, counting from 1, including its Markdown and warnings. |
| `GET /pdf-reconstruct/jobs/{id}/result` | Fetch this job's newly produced pages in physical order after success. Previously saved pages stay on the caller. |
| `DELETE /pdf-reconstruct/jobs/{id}` | Cancel outstanding work and release the upload and results. |

Keep gateway and worker ports on a trusted network. Infumap checks the
signed-in owner for its commands. The gateway itself has no user sessions.
Infumap saves each validated page under the owner's `pdf_reconstruction`
directory, even after an earlier page failed. Direct clients should fetch
the physical page numbers in `available_pages` as they appear. The gateway
reports `page_errors` by physical page number and `current_page` separately.
`attempted_pages` counts this pass's successes and page failures.
`completed_pages` counts all usable pages, including the caller's
`resumed_pages`. A pass with gaps ends with `pdf_pages_incomplete`. Its
successful pages remain available individually until deletion or expiry.

In Infumap, the owner can open **ⓘ → Unpublished preview** to inspect any
saved page, including pages after a gap. The browser reads validated pages
from Infumap using the owner's session. The gateway can release the job
without losing these previews. Expand **Unresolved pages** to see errors
and choose **Retry missing pages** after the pass ends to reuse valid pages.

To resume, upload the same PDF with a fresh idempotency key, the previous
`resume_token` query parameter and an `X-PDF-Saved-Pages` header listing
validated one-based numbers or inclusive ranges. For example, `1,3-52`
requests only page 2 of a 52-page document. The old `resume_after` parameter
is rejected. If the document digest, page count, model identity, reasoning effort or prompt
version changed, the gateway starts over. Send `X-PDF-Require-Match: 1` to
reject such changes during automatic recovery instead.
It cannot detect different weights when the server reports identical model
identifiers, path and metadata.

The gateway releases the GPU lock between pages. One page can occupy the
lock for up to 15 minutes of processing. Infumap submits one document at a
time, up to 128 MiB and 2,000 pages, with a 24-hour run limit. The gateway
allows 2 MiB per returned page and 32 MiB of results per job. Idle uploads
and uncollected results expire after 30 minutes. Infumap keeps failed
checkpoints for seven days. **Pause** releases the gateway job and keeps
saved pages on the Infumap server until the owner chooses **Resume** or
**Cancel and discard**. Resume requires a matching configuration to reuse
saved pages. Cancellation removes the saved pages.

Infumap checks the original PDF and every saved page before publishing the
complete Markdown. A completed request left in `staged` at shutdown goes
through those checks at startup. Valid pages need no new GPU work. The previous
publication stays active until the replacement succeeds. See
[PDF text versions](../../docs/data.md#pdf-text-versions) for storage and recovery.

## Choose the shared vision and chat model

Image tagging, captions, [PDF reconstruction](pdf_extract/README.md#reconstruct-one-page)
and Infumap's **GPU tools** chat provider share a model server. By default
`image_extract` manages `llama-server`. Ordinary PDF text extraction uses
Docling independently. To change models, stop the combined launcher with
Ctrl-C and wait for it to exit before starting it again. The launcher retries
the selected configuration on failure. It never loads a fallback model.

With one active model, the gateway reads `chat_template_caps.reasoning_effort_levels`
from `llama-server`'s `/props` and lists supported choices under
`reasoning.supported_efforts` in `/llm/v1/models`. Open **Model and provider**
in Infumap to refresh the list. Chat requests High by default when listed.
If llama-server omits the levels, chat uses the server default. The gateway
also forwards reported sampling defaults. For DwarfStar4, it forwards
the server's supported parameters so Infumap can show the available
[generation settings](../../docs/chats.md#generation-settings).

The launcher requires one argument. Running it without one prints help and
exits before starting any services. Use `./tools/gpu/run.sh --help` to list
profiles. For a service that sets `IMAGE_TAGGING_MODEL` in its environment,
use `./tools/gpu/run.sh env`.

### Download a profile

Run **one** of the following commands from the repository root. The first
launch downloads the matching model and BF16 vision projector from the
same Hugging Face revision. The projector lets the model read page images.

**Qwen3.5-9B Q4_K_M** is the smaller setup. It uses
`Qwen3.5-9B-Q4_K_M.gguf` and `mmproj-BF16.gguf` from `unsloth/Qwen3.5-9B-GGUF`.

```bash
./tools/gpu/run.sh qwen9b
```

**Qwen4-35B-A3B UD-Q6_K** requires a Qwen4-capable `llama-server`. Q6 is a
practical choice if you have room for the larger weights and want to try
higher precision. Check a few dense tables and charts against the originals
before relying on it. Quantization alone cannot predict extraction accuracy.

```bash
./tools/gpu/run.sh qwen35b
```

The launcher fetches these three files from
[Unsloth's Qwen4 repository](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF).

```text
UD-Q6_K/Qwen4-35B-A3B-UD-Q6_K-00001-of-00002.gguf
UD-Q6_K/Qwen4-35B-A3B-UD-Q6_K-00002-of-00002.gguf
mmproj-BF16.gguf
```

### Check Hugging Face authentication

The launcher checks the download credential before requesting the model
files. Look for `Hugging Face: HF_TOKEN verified.` when you supply
`HF_TOKEN`. A saved login can appear as `Hub credential verified.` Public
files also support anonymous downloads. The check reports rejected tokens
and inconclusive requests separately and leaves the download settings alone.
It skips verification in offline mode and for local model files.

To verify a token while a download continues, open another Bash terminal
on the GPU host in the repo root. This prompts without echoing the token
or saving it in shell history.

```bash
(
  read -rsp 'Hugging Face token: ' token
  echo
  HF_TOKEN="${token:?No token entered}" ./tools/gpu/image_extract/.venv/bin/hf auth whoami
)
```

The [Hub CLI](https://huggingface.co/docs/huggingface_hub/en/guides/cli#hf-auth-whoami)
prints the account for the token you entered. This separate check cannot
tell which credentials an already running process received.

### Local files or an external server

Use the `env` argument and leave `IMAGE_TAGGING_MODEL` unset. Replace the
example paths with your own. The two projectors share a filename, so keep
them in separate model directories.

For local **9B** files, point to the single GGUF and its projector.

```bash
IMAGE_TAGGING_MODEL_PATH="/models/qwen3.5/Qwen3.5-9B-Q4_K_M.gguf" \
IMAGE_TAGGING_MMPROJ_PATH="/models/qwen3.5/mmproj-BF16.gguf" \
  ./tools/gpu/run.sh env
```

For local **35B** files, keep both numbered shards together. The launcher
checks every shard and the projector for missing or empty files, then
gives shard one to `llama-server`.

```bash
IMAGE_TAGGING_MODEL_PATH="/models/qwen4/UD-Q6_K/Qwen4-35B-A3B-UD-Q6_K-00001-of-00002.gguf" \
IMAGE_TAGGING_MMPROJ_PATH="/models/qwen4/mmproj-BF16.gguf" \
  ./tools/gpu/run.sh env
```

To use a single externally managed model, leave that server running and start
the tools in external mode. The combined launcher rejects a conflicting
`GPU_LLM_UPSTREAM_URL`. Leave that override unset.

```bash
IMAGE_TAGGING_MANAGE_LLAMA_SERVER=0 \
IMAGE_TAGGING_LLAMA_SERVER_URL=http://127.0.0.1:18080 \
  ./tools/gpu/run.sh env
```

### DwarfStar4

For DeepSeek V4.1 Flash on Metal, start `ds4-server` with
`--vision /path/to/encoder.gguf`. Choose the [encoder matching your model
release](https://github.com/antirez/ds4/blob/main/docs/MODELS.md#deepseek-v41-flash).
Keep your existing model, context and port arguments. For example, on port
8081, check the running server before starting GPU tools.

```bash
curl -fsS http://127.0.0.1:8081/v1/models
```

The selected entry should report `owned_by` as `ds4.c` and include `"image"`
in `architecture.input_modalities`. A text-only server can answer chat requests
but cannot read images or reconstruct PDFs. If the server lists multiple IDs,
set `IMAGE_TAGGING_LLAMA_MODEL_NAME` to the exact ID to use for extraction.

```bash
IMAGE_TAGGING_MANAGE_LLAMA_SERVER=0 \
IMAGE_TAGGING_LLAMA_SERVER_URL=http://127.0.0.1:8081 \
  ./tools/gpu/run.sh env
```

Check for `pdf_reconstruct_jobs` at `http://127.0.0.1:8787/gpu-tools`.
Keep the same weights and encoder loaded throughout a job. DwarfStar4's
model list can look identical across different quantizations.

### Context and image limits

The managed server uses one slot. The `qwen35b` profile defaults to a
262,144-token context. All other selections default to 65,536 tokens.
Set `IMAGE_TAGGING_LLAMA_CTX` to override the default.

Allow memory for weights, projector, context cache and image processing.
A smaller context saves memory but can cut off a transcription. Each call
needs space for the image, instructions, any PDF text hint and up to 12,288
output tokens (16,384 on a retry).

The PDF worker normally reads each nonblank page in one call. It sends
one full-page image at up to 2,880 pixels on the long edge and 5.4 megapixels.
It also sends up to 32 KiB of embedded text hints when available.
Long hints retain their text positions when truncated.
An unusable response or transient request failure can trigger one fresh
reading of the same inputs under the same deadline.
Select **Reasoning effort** in the PDF **ⓘ** popover before starting a run.
Infumap requests `low` by default. The worker enables thinking and sends
the selected effort on every reading, including retries. See the [PDF timing guide](pdf_extract/README.md#reading-reconstruction-timings)
to check reasoning usage. The image tagging service's 2,048-pixel resize
limit applies separately.
The managed launcher sets a minimum of 1,024 tokens per image to help Qwen
locate labels and values. Override it with `IMAGE_TAGGING_LLAMA_IMAGE_MIN_TOKENS`
or set it to an empty string to use the server's own minimum. The launcher
leaves `IMAGE_TAGGING_LLAMA_IMAGE_MAX_TOKENS` unset. If small labels are lost, check the
[image dimensions sent by the worker](pdf_extract/README.md#reconstruct-one-page)
before adjusting those limits. External servers manage their own settings.

### Check the active model

Once the model has loaded, use a second terminal on the GPU host.

```bash
curl -fsS http://127.0.0.1:8787/llm/v1/models
curl -fsS http://127.0.0.1:8787/gpu-tools
curl -fsS http://127.0.0.1:8788/healthz
```

1. Compare the chat model's `id` and optional `context_length` with the launcher
   output. The `model` on the `pdf_reconstruct_jobs` entry and the image service's
   `model_name` should match the chat ID. For the stock 35B profile expect
   `Qwen4-35B-A3B-UD-Q6_K`.
2. In Infumap, click the chip icon beside the model name below the chat input.
   In **Model and provider**, choose **GPU tools** and check the same model.
   Existing chats and saved profiles keep their selections until you change them.
3. Select a PDF you own and open **ⓘ → Run high-quality extraction**. When
   [extraction finishes](../../docs/chats.md#high-quality-pdf-extraction),
   compare the name under **High-quality text** with the chat ID. This records
   the model that produced the saved copy.

### Switch back to 9B

Stop the running launcher with Ctrl-C and wait for it to exit. If using an
external server, stop that server separately. In a shell without custom
model, file or server overrides, run the following from the repo root.

```bash
./tools/gpu/run.sh qwen9b
```

Allow up to a minute for discovery to refresh, then check the model again.
Changing models leaves completed PDFs untouched. Use **ⓘ → Run again** on
an individual PDF to replace its high-quality copy after a successful run.
See [image service configuration](image_extract/README.md#important-environment-variables)
for alias, context size and reasoning options.

## Supervision and request limits

The combined launcher keeps each service independent:

- each child service uses its own `run.sh` for setup and local supervision
- the gateway uses its own `run.sh`
- the top-level launcher monitors all child launchers and restarts a service if its launcher exits
- requests sent through the gateway to image/PDF extraction endpoints are
  serialized by a global GPU lock so only one heavy forwarded endpoint request
  runs at a time
- gateway global-lock waits are bounded by `GPU_GATEWAY_LOCK_WAIT_TIMEOUT_SECS`
  and return HTTP 503 when the lock stays busy too long
- the gateway lock is leased; if a holder is wedged past
  `GPU_GATEWAY_LOCK_LEASE_SECS` (default 1 hour), a later request may take over
  instead of letting one stale request block all GPU work indefinitely. PDF
  extraction requests instead hold a lease of their conversion limit plus 5
  minutes, so a long conversion is never shared with other GPU work
- gateway upstream read/write timeouts are 30 minutes by default, with a 4 hour
  read/write timeout for `/pdf-extract` and `/pdf-extract-native`
- the gateway also exposes async PDF extraction jobs for web-background use:
  `POST /pdf-extract/jobs`, `GET /pdf-extract/jobs/{job_id}`, and
  `GET /pdf-extract/jobs/{job_id}/result`; the gateway holds the global GPU lock
  while each async job calls the PDF extract service, and uses a separate
  async-job upstream timeout defaulting to 24 hours
- child image extract and PDF extract services also bound their internal
  worker-slot waits with `IMAGE_TAGGING_WORKER_SLOT_WAIT_TIMEOUT_SECS` and
  `TEXT_EXTRACTION_WORKER_SLOT_WAIT_TIMEOUT_SECS`
- PDF extract has a per-PDF conversion watchdog
  (`TEXT_EXTRACTION_CONVERSION_TIMEOUT_SECS`, default 1 hour); a timed-out PDF is
  treated as a terminal document failure; its Docling worker process is killed
  and the service keeps running. Callers may request a different
  limit (up to 24 hours) with the `X-Pdf-Conversion-Timeout-Secs` header; the
  gateway resolves the limit, forwards it to PDF extract, and reports it as
  `conversion_timeout_secs` in async job status. Infumap lists timed-out PDFs as
  needing attention and does not retry them; `infumap reprocess --id <id>
  --pdf-conversion-timeout 4h` tries one again with a longer limit
- PDF extract and the image-based PDF caption fallback return structured HTTP
  422 responses with `error_code="pdf_password_required"` for
  password-protected PDFs, allowing Infumap to store a terminal blocked
  extraction status without fragment or indexing follow-up

Optional environment variables:

- `GPU_RESTART_DELAY_SECS`
- `GPU_GATEWAY_HOST`
- `GPU_GATEWAY_PORT`
- `GPU_GATEWAY_VENV_DIR`
- `GPU_GATEWAY_RESTART_DELAY_SECS`
- `GPU_GATEWAY_LOCK_WAIT_TIMEOUT_SECS`
- `GPU_GATEWAY_LOCK_LEASE_SECS`
- `GPU_GATEWAY_PDF_EXTRACT_JOB_UPSTREAM_TIMEOUT_SECS`
- `GPU_GATEWAY_PDF_EXTRACT_JOB_RESULT_RETENTION_SECS`
- `GPU_IMAGE_EXTRACT_UPSTREAM_URL`
- `GPU_PDF_EXTRACT_UPSTREAM_URL`
- `GPU_LLM_UPSTREAM_URL` for the standalone gateway, defaulting to `IMAGE_TAGGING_LLAMA_SERVER_URL`, or
  `IMAGE_TAGGING_LLAMA_HOST` and `IMAGE_TAGGING_LLAMA_PORT`
- `IMAGE_TAGGING_WORKER_SLOT_WAIT_TIMEOUT_SECS`
- `TEXT_EXTRACTION_WORKER_SLOT_WAIT_TIMEOUT_SECS`
- `TEXT_EXTRACTION_CONVERSION_TIMEOUT_SECS`
- all documented service-specific `IMAGE_TAGGING_*` and `TEXT_EXTRACTION_*` variables.
