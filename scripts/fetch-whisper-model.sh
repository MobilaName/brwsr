#!/usr/bin/env bash
set -euo pipefail

MODEL_FILENAME="ggml-large-v3-turbo-q5_0.bin"
MODEL_URL="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/${MODEL_FILENAME}"
EXPECTED_SHA256="394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"

default_models_dir() {
    case "$(uname -s)" in
        Darwin)
            printf '%s/Library/Application Support/AgentBrowser/models\n' "$HOME"
            ;;
        Linux)
            local data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
            printf '%s/agent-browser/models\n' "$data_home"
            ;;
        *)
            printf '.agent-browser/models\n'
            ;;
    esac
}

sha256_file() {
    local file="$1"
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{print $1}'
    elif command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{print $1}'
    else
        echo "error: neither shasum nor sha256sum is available" >&2
        exit 1
    fi
}

if [[ -n "${AGENT_BROWSER_WHISPER_MODEL_PATH:-}" ]]; then
    DEST_PATH="$AGENT_BROWSER_WHISPER_MODEL_PATH"
elif [[ $# -ge 1 && -n "$1" ]]; then
    DEST_PATH="${1%/}/${MODEL_FILENAME}"
else
    DEST_PATH="$(default_models_dir)/${MODEL_FILENAME}"
fi

DEST_DIR="$(dirname "$DEST_PATH")"
mkdir -p "$DEST_DIR"

if [[ -f "$DEST_PATH" ]]; then
    ACTUAL_SHA256="$(sha256_file "$DEST_PATH")"
    if [[ "$ACTUAL_SHA256" == "$EXPECTED_SHA256" ]]; then
        echo "Model already present and verified: $DEST_PATH"
        exit 0
    fi
    echo "Existing model checksum mismatch ($ACTUAL_SHA256); re-downloading..." >&2
fi

if ! command -v curl >/dev/null 2>&1; then
    echo "error: curl is required to download $MODEL_FILENAME" >&2
    exit 1
fi

TMP_PATH="${DEST_PATH}.tmp.$$"
cleanup() {
    rm -f "$TMP_PATH"
}
trap cleanup EXIT

echo "Downloading ${MODEL_FILENAME} to ${DEST_PATH}..."
curl -fL --retry 3 --progress-bar --output "$TMP_PATH" "$MODEL_URL"

ACTUAL_SHA256="$(sha256_file "$TMP_PATH")"
if [[ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]]; then
    echo "error: SHA-256 verification failed for ${MODEL_FILENAME}" >&2
    echo "  expected: ${EXPECTED_SHA256}" >&2
    echo "  actual:   ${ACTUAL_SHA256}" >&2
    exit 1
fi

mv "$TMP_PATH" "$DEST_PATH"
echo "Verified and installed ${MODEL_FILENAME} at ${DEST_PATH}"
