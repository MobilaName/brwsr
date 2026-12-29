#!/usr/bin/env bash
set -euo pipefail

MODEL_FILENAME="en-es-it-pt.tzf"
MODEL_ARCHIVE="en-es-it-pt.tzf.gz"
MODEL_URL="https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/${MODEL_ARCHIVE}"
MODEL_SHA256="7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20"

VAD_FILENAME="silero_vad.onnx"
VAD_ARCHIVE="silero_vad.onnx.gz"
VAD_URL="https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/${VAD_ARCHIVE}"
VAD_SHA256="4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"

default_models_dir() {
    case "$(uname -s)" in
        Darwin)
            printf '%s/Library/Application Support/Brwsr/models\n' "$HOME"
            ;;
        Linux)
            local data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
            printf '%s/brwsr/models\n' "$data_home"
            ;;
        *)
            printf '.brwsr/models\n'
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

fetch_and_extract() {
    local url="$1"
    local expected_sha="$2"
    local dest_path="$3"
    local label="$4"

    mkdir -p "$(dirname "$dest_path")"

    if [[ -s "$dest_path" ]]; then
        echo "Model already present: $dest_path"
        return 0
    fi

    if ! command -v curl >/dev/null 2>&1; then
        echo "error: curl is required to download $label" >&2
        exit 1
    fi
    if ! command -v gzip >/dev/null 2>&1; then
        echo "error: gzip is required to decompress $label" >&2
        exit 1
    fi

    local tmp_gz="${dest_path}.gz.tmp.$$"
    local tmp_out="${dest_path}.tmp.$$"
    trap 'rm -f "$tmp_gz" "$tmp_out"' RETURN

    echo "Downloading ${label} to ${dest_path}..."
    curl -fL --retry 3 --progress-bar --output "$tmp_gz" "$url"

    local actual_sha
    actual_sha="$(sha256_file "$tmp_gz")"
    if [[ "$actual_sha" != "$expected_sha" ]]; then
        echo "error: SHA-256 verification failed for ${label}" >&2
        echo "  expected: ${expected_sha}" >&2
        echo "  actual:   ${actual_sha}" >&2
        exit 1
    fi

    gzip -dc "$tmp_gz" > "$tmp_out"
    mv "$tmp_out" "$dest_path"
    rm -f "$tmp_gz"
    echo "Verified and installed ${label} at ${dest_path}"
}

if [[ -n "${BRWSR_TINYASR_MODEL_PATH:-}" ]]; then
    MODEL_DEST="$BRWSR_TINYASR_MODEL_PATH"
elif [[ $# -ge 1 && -n "$1" ]]; then
    MODEL_DEST="${1%/}/${MODEL_FILENAME}"
else
    MODEL_DEST="$(default_models_dir)/${MODEL_FILENAME}"
fi

if [[ -n "${BRWSR_TINYASR_VAD_PATH:-}" ]]; then
    VAD_DEST="$BRWSR_TINYASR_VAD_PATH"
else
    VAD_DEST="$(dirname "$MODEL_DEST")/${VAD_FILENAME}"
fi

fetch_and_extract "$MODEL_URL" "$MODEL_SHA256" "$MODEL_DEST" "$MODEL_ARCHIVE"
fetch_and_extract "$VAD_URL" "$VAD_SHA256" "$VAD_DEST" "$VAD_ARCHIVE"
