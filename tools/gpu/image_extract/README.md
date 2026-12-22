# Image Extract

This service runs local image extraction through a `llama-server` instance.

The default launcher path does three things for you:

- creates a Python virtualenv for the service
- downloads the GGUF + `mmproj` files if they are missing
- starts an installed `llama-server` binary

The service accepts multipart image uploads and forwards them to `llama-server`
via its OpenAI-compatible chat completions endpoint. It also has a PDF
first-page caption fallback endpoint that renders the first page before calling
the same model. Full image extraction computes a local image embedding in
parallel using `facebook/dinov2-with-registers-base` by default when the
optional `torch` / `torchvision` / `transformers` dependencies are available.

## Default Layout

By default:

- the HTTP service listens on `127.0.0.1:8788`
- local `llama-server` listens on `127.0.0.1:18080`
- model files live in the standard Hugging Face cache by default
- the `qwen9b` profile uses:
  - repo: `unsloth/Qwen3.5-9B-GGUF`
  - model file: `Qwen3.5-9B-Q4_K_M.gguf`
  - mmproj file: `mmproj-BF16.gguf`

## Requirements

Minimum requirements:

- `python3` 3.10 through 3.13
- `python3-venv`

Set `PYTHON_BIN=/path/to/python3.13` if your default `python3` is too old or too new.
On macOS, `brew install python@3.13` is enough for the launcher to find it.

Install `llama-server` separately, or set `IMAGE_TAGGING_LLAMA_BIN` to an
executable `llama-server` path.

## Start The Service

From the repo root:

```bash
./tools/gpu/image_extract/run.sh qwen9b
```

That command will:

1. create or reuse `tools/gpu/image_extract/.venv`
2. install the Python wrapper and embedding dependencies
3. download the configured model files if they are missing
4. ensure `llama-server` exists
5. start `llama-server`
6. start the `/image-extract` service

## Sharing the model with chat and PDFs

For Infumap, use the [combined launcher](../README.md#choose-the-shared-vision-and-chat-model)
in place of starting this service separately. This service starts the single
managed `llama-server`. The gateway forwards chat to it and the PDF worker
sends rendered pages directly to it. Each task supplies its own prompt.
The image resize settings below only affect requests through the image wrapper.

The managed server has one inference slot. Chat bypasses the gateway's
extraction lock but can still wait for an in-flight model call. The gateway
releases the lock between PDF pages so queued image work can proceed.
For progress, cancellation and restart behaviour see
[background PDF jobs](../pdf_extract/README.md#background-jobs-in-infumap).
Cancel a PDF from **ⓘ** to keep the shared server available for chat.

Allow memory for the projector, context cache and temporary image buffers
as well as the GGUF weights. The optional image embedding model and Docling
can also consume GPU memory. If the model fails to load, check the
`llama-server` log and the reported context size. Try the smaller `qwen9b`
profile or reduce GPU offload with `IMAGE_TAGGING_LLAMA_NGL` if you have
spare system RAM. Reducing context also limits long chats and dense PDF
reviews. Check [context and image limits](../README.md#context-and-image-limits)
before changing it.

## Important Environment Variables

API wrapper:

- `IMAGE_TAGGING_HOST`
- `IMAGE_TAGGING_PORT`
- `IMAGE_TAGGING_VENV_DIR`
- `IMAGE_TAGGING_MAX_UPLOAD_BYTES`
- `IMAGE_TAGGING_TARGET_MAX_PIXELS`
- `IMAGE_TAGGING_TARGET_MAX_LONG_EDGE`
- `IMAGE_TAGGING_OUTPUT_JPEG_QUALITY`
- `IMAGE_TAGGING_PDF_RENDER_SCALE`
- `IMAGE_TAGGING_ENABLE_IMAGE_EMBEDDING`
- `IMAGE_TAGGING_EMBEDDING_MODEL_ID`
- `IMAGE_TAGGING_EMBEDDING_DEVICE`

llama-server management:

- `IMAGE_TAGGING_MANAGE_LLAMA_SERVER`
- `IMAGE_TAGGING_LLAMA_SERVER_URL`
- `IMAGE_TAGGING_LLAMA_HOST`
- `IMAGE_TAGGING_LLAMA_PORT`
- `IMAGE_TAGGING_LLAMA_BIN`
- `IMAGE_TAGGING_LLAMA_EXTRA_ARGS`

### Model selection

The [shared model instructions](../README.md#choose-the-shared-vision-and-chat-model)
cover the Qwen4 Q6 shards, local weights and switching models. Compare
`model_name` in `GET /healthz` with the chat ID and the model on a newly
completed PDF. The separate `model_id` field identifies the image weights
and can include the repository and filename.

- Both launchers require one argument. Choose `qwen9b`, `qwen35b`, an exact
  `<huggingface-repo>:<gguf-file>` selector or `env` to use environment settings
  such as `IMAGE_TAGGING_MODEL`. For example, `./tools/gpu/image_extract/run.sh qwen35b`
  starts the image service with Unsloth Qwen4-35B-A3B UD-Q6_K.
- Explicit profiles require a managed server and reject conflicting file
  overrides. Use `env` with `IMAGE_TAGGING_MODEL` unset for local files or an external server.
- `IMAGE_TAGGING_MODEL_REPO` and `IMAGE_TAGGING_MODEL_FILE` override the
  respective fields of the selector. Include any subdirectory in the filename.
- `IMAGE_TAGGING_MMPROJ_FILE` selects the projector in the same repo.
- `IMAGE_TAGGING_MODEL_PATH` and `IMAGE_TAGGING_MMPROJ_PATH` together take
  precedence over downloads. For split GGUFs, keep every numbered shard in
  the same directory. The launcher checks the files and loads shard one.
- `IMAGE_TAGGING_MODEL_ID` overrides extraction provenance. The default is
  `repo:filename` for downloads and `local:filename` for local weights.
- `IMAGE_TAGGING_LLAMA_MODEL_NAME` overrides the chat alias and request model.
  The managed default drops the directory, shard suffix and `.gguf`. Use
  distinct aliases for models you want to distinguish in saved profiles.
  In external mode the service reads the single model ID from `/v1/models`.
  Set this option explicitly if the server cannot advertise a unique ID.
  Restart the wrapper when switching the external model.

Default llama-server runtime flags:

- `IMAGE_TAGGING_LLAMA_CTX` defaults to `262144` for the `qwen35b` profile
  and `65536` otherwise. Infumap chat shares this context through the gateway.
- `IMAGE_TAGGING_LLAMA_BATCH_SIZE` default `2048`
- `IMAGE_TAGGING_LLAMA_UBATCH_SIZE` default `512`
- `IMAGE_TAGGING_LLAMA_NGL` default `all` when `nvidia-smi` is present, else `0`
- `IMAGE_TAGGING_LLAMA_FLASH_ATTN` default `auto` when `nvidia-smi` is present
- `IMAGE_TAGGING_LLAMA_CACHE_TYPE_K` and `IMAGE_TAGGING_LLAMA_CACHE_TYPE_V`
  default `q8_0` when flash attention is enabled, else llama-server's `f16`
- `IMAGE_TAGGING_LLAMA_IMAGE_MIN_TOKENS` defaults to `1024` per image.
  Set it to an empty string to omit `--image-min-tokens`.
- `IMAGE_TAGGING_LLAMA_IMAGE_MAX_TOKENS` optional pass-through to `llama-server`
- `IMAGE_TAGGING_LLAMA_REASONING` default `off`
- `IMAGE_TAGGING_LLAMA_REASONING_FORMAT` optional pass-through to `llama-server`

## Common Examples

Run on a different external API port:

```bash
IMAGE_TAGGING_PORT=9001 ./tools/gpu/image_extract/run.sh qwen9b
```

Point the service at an already-running external `llama-server` and skip local
model/binary management:

```bash
IMAGE_TAGGING_MANAGE_LLAMA_SERVER=0 \
IMAGE_TAGGING_LLAMA_SERVER_URL=http://127.0.0.1:18080 \
./tools/gpu/image_extract/run.sh env
```

Use a different GGUF within the Qwen3.5-9B repo:

```bash
IMAGE_TAGGING_MODEL_FILE=Qwen3.5-9B-Q6_K.gguf ./tools/gpu/image_extract/run.sh env
```

Run a different Hugging Face repo/file:

```bash
IMAGE_TAGGING_LLAMA_EXTRA_ARGS='--chat-template-kwargs {"enable_thinking":false}' \
./tools/gpu/image_extract/run.sh \
  unsloth/gemma-4-26B-A4B-it-GGUF:gemma-4-26B-A4B-it-UD-Q4_K_XL.gguf
```

Pass extra flags straight through to `llama-server`:

```bash
IMAGE_TAGGING_LLAMA_EXTRA_ARGS="--no-mmap" ./tools/gpu/image_extract/run.sh qwen9b
```

## Endpoints

- `GET /`
- `GET /healthz`
- `GET /gpu-tools`
- `POST /image-extract`
- `POST /image-extract-caption-only`
- `POST /pdf-extract-caption-only`

Interactive docs remain available at `http://127.0.0.1:8788/docs`.

## Example Request

```bash
curl -sS \
  -F "file=@/path/to/photo.jpg" \
  http://127.0.0.1:8788/image-extract
```

Caption-only extraction:

```bash
curl -sS \
  -F "file=@/path/to/photo.jpg" \
  http://127.0.0.1:8788/image-extract-caption-only
```

PDF first-page caption-only extraction:

```bash
curl -sS \
  -F "file=@/path/to/document.pdf;type=application/pdf" \
  http://127.0.0.1:8788/pdf-extract-caption-only
```

Password-protected PDFs sent to `POST /pdf-extract-caption-only` return HTTP
422 with a structured terminal response:

```json
{
  "success": false,
  "error_code": "pdf_password_required",
  "error": "The PDF is password protected and cannot be processed without a password.",
  "metadata": {
    "error_code": "pdf_password_required"
  }
}
```

## Notes

- The HTTP service uses the multimodal chat model running behind
  `llama-server`, plus a local DINOv2 image-embedding model in the FastAPI
  process.
- The managed server defaults to `--reasoning off`. Infumap can override
  this per request. Chat defaults to High when advertised, and Guarded
  privacy reviews request Low. Set `IMAGE_TAGGING_LLAMA_REASONING=auto`
  to let the template choose for requests without an override. Tag and caption
  requests ask for JSON with `reasoning_effort=none` and
  `chat_template_kwargs.enable_thinking=false`. Avoid `--reasoning-format none` with Qwen3.5. Recent
  `llama-server` builds fail with "Failed to initialize samplers" because the
  JSON grammar rejects the template's `<think>` generation prompt.
- The wrapper first tries the standard OpenAI `image_url` chat format. If the
  running `llama-server` build rejects that format, it automatically retries
  using the older `image_data` payload style.
- GPU-facing inference is intentionally serialized: uploads and preprocessing
  may overlap, but only one `llama-server` request is allowed to execute at a
  time.
- The `/image-extract` endpoint parses the multipart body directly from the
  request stream instead of using FastAPI `UploadFile`, so the service code
  does not spool uploads to temp files on disk.
- The `/image-extract` JSON response also includes
  `face_recognition_candidate_confidence` and
  `visible_face_count_estimate` so downstream services can decide whether an
  image is worth sending to a dedicated face-matching pipeline.
- The `/image-extract` JSON response also includes `image_embedding` as the last
  field. The vector is L2-normalized and is produced in parallel with the
  tagging request for the same prepared image.
- The `/image-extract-caption-only` endpoint uses a narrower prompt that asks for
  only the `detailed_caption` model field and skips local image embedding.
- The `/image-extract` endpoint first tries the full structured extraction. If
  the model returns malformed or truncated non-JSON output, it retries once with
  the caption-only prompt and returns a normal image extraction response with
  the caption, image embedding, and conservative empty defaults for the richer
  fields. Callers can also force this fallback-only path by sending
  `X-Infumap-Image-Extract-Mode: caption_fallback`.
- The `/pdf-extract-caption-only` endpoint accepts only `application/pdf`,
  renders the first page to an image in memory, then uses the same caption-only
  prompt. It does not perform PDF text extraction or OCR, and password-protected
  PDFs are rejected before any model request is made.
- Because uploads stay in memory, the wrapper enforces an in-memory upload cap.
  The default is `67108864` bytes (64 MiB), configurable via
  `IMAGE_TAGGING_MAX_UPLOAD_BYTES`.
- Before calling the model, the wrapper now resizes oversized images
  conservatively and re-encodes them as JPEG for better efficiency. By default
  it caps inputs to `2048` pixels on the long edge and about `3.1` megapixels
  total, with JPEG quality `90`.
- That default is aimed at photo understanding and document-like detection, not
  tiny-text OCR. The knobs are `IMAGE_TAGGING_TARGET_MAX_LONG_EDGE`,
  `IMAGE_TAGGING_TARGET_MAX_PIXELS`, and `IMAGE_TAGGING_OUTPUT_JPEG_QUALITY`.
