# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

gpu_model_help() {
    cat <<EOF
Usage: $0 MODEL

Choose one model for chat and image extraction.

  $0 qwen9b     Qwen3.5-9B Q4_K_M
  $0 qwen35b    Qwen4-35B-A3B Unsloth UD-Q6_K

For a custom model, use <huggingface-repo>:<gguf-file> as MODEL.
Use '$0 env' to read IMAGE_TAGGING_MODEL, local paths or external server settings.
EOF
}

# Validate before starting services so a typo never enters the restart loop.
select_gpu_model() {
    if [ "$#" -ne 1 ] || [ -z "${1:-}" ]; then
        gpu_model_help >&2
        exit 2
    fi
    local selector="$1"
    case "$selector" in
        -h|--help) gpu_model_help; exit 0 ;;
        env) selector="${IMAGE_TAGGING_MODEL:-}" ;;
    esac

    local projector="mmproj-BF16.gguf"
    local qwen9b_repo="unsloth/Qwen3.5-9B-GGUF"
    DEFAULT_LLAMA_CTX=65536
    case "$selector" in
        "")
            # Only reachable through 'env'. Local files and external servers
            # need no download selector. A filename alone uses the 9B repo.
            MODEL_REPO="$qwen9b_repo"
            MODEL_FILE="${IMAGE_TAGGING_MODEL_FILE:-}"
            if [ "${IMAGE_TAGGING_MANAGE_LLAMA_SERVER:-1}" = 1 ] &&
                [ -z "${IMAGE_TAGGING_MODEL_PATH:-}$MODEL_FILE" ]; then
                fail "Set IMAGE_TAGGING_MODEL or supply local model and projector paths. Run '$0 --help' for options."
            fi
            ;;
        qwen9b)
            MODEL_REPO="$qwen9b_repo"
            MODEL_FILE="Qwen3.5-9B-Q4_K_M.gguf"
            ;;
        qwen35b)
            MODEL_REPO="unsloth/Qwen4-35B-A3B-GGUF"
            MODEL_FILE="UD-Q6_K/Qwen4-35B-A3B-UD-Q6_K-00001-of-00002.gguf"
            DEFAULT_LLAMA_CTX=262144
            ;;
        *:*)
            MODEL_REPO="${selector%%:*}"
            MODEL_FILE="${selector#*:}"
            if [ -z "$MODEL_REPO" ] || [ -z "$MODEL_FILE" ]; then
                fail "Expected both a Hugging Face repo and filename. Run '$0 --help' for options."
            fi
            ;;
        *) fail "Unknown model '$selector'. Run '$0 --help' for options." ;;
    esac

    if [ -n "$selector" ] && [[ "$selector" != *:* ]]; then
        # An explicit profile must never silently run a different set of weights.
        if [ "${IMAGE_TAGGING_MANAGE_LLAMA_SERVER:-1}" != 1 ]; then
            fail "Profile $selector requires a managed llama-server. Choose the model on the external server instead."
        fi
        if [ -n "${IMAGE_TAGGING_MODEL_PATH:-}${IMAGE_TAGGING_MMPROJ_PATH:-}" ] ||
            [ "${IMAGE_TAGGING_MODEL_REPO:-$MODEL_REPO}" != "$MODEL_REPO" ] ||
            [ "${IMAGE_TAGGING_MODEL_FILE:-$MODEL_FILE}" != "$MODEL_FILE" ] ||
            [ "${IMAGE_TAGGING_MMPROJ_FILE:-$projector}" != "$projector" ]; then
            fail "Profile $selector conflicts with file overrides. Unset IMAGE_TAGGING_MODEL_{REPO,FILE,PATH} and IMAGE_TAGGING_MMPROJ_{FILE,PATH} or use '$0 env' with custom weights."
        fi
    fi

    MODEL_REPO="${IMAGE_TAGGING_MODEL_REPO:-$MODEL_REPO}"
    MODEL_FILE="${IMAGE_TAGGING_MODEL_FILE:-$MODEL_FILE}"
    MMPROJ_FILE="${IMAGE_TAGGING_MMPROJ_FILE:-$projector}"
    export IMAGE_TAGGING_MODEL="$selector"
}
