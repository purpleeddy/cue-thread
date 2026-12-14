#!/bin/bash
# Prepare isolated build inputs without installing or reading any user models.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
python=/opt/homebrew/opt/python@3.12/bin/python3.12
asr=${CUETHREAD_BUILD_ASR:?Set CUETHREAD_BUILD_ASR to a build directory containing llama/}
speaker=${CUETHREAD_BUILD_SPEAKER:?Set CUETHREAD_BUILD_SPEAKER to a separate build directory}
test -d "$asr/llama"
for dir in "$asr" "$speaker"; do
    if [[ -e "$dir/runtime" ]]; then
        echo "Use a fresh build directory: $dir" >&2
        exit 1
    fi
    "$python" -m venv "$dir/runtime"
done
"$asr/runtime/bin/python3" -m pip install --only-binary=:all: --no-deps -r support/model-requirements.txt
"$speaker/runtime/bin/python3" -m pip install --only-binary=:all: --no-deps --require-hashes -r support/speaker-requirements.txt
