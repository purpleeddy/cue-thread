#!/bin/bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=26.0
runtime=target/runtime-resources
if ! python3 -B support/package_runtime.py --check-cache; then
    python3 -B support/package_runtime.py >&2
fi
for input in support/{package_runtime.py,build-server.sh,runtime-main.c,model-requirements.txt,speaker-requirements.txt}; do
    if [[ ! -x "$runtime/runtime/bin/python3" || ! -x "$runtime/runtime/bin/speaker-python3" ||
          ! -x "$runtime/llama-server" || "$input" -nt "$runtime" ||
          "${CUETHREAD_REBUILD_RUNTIME:-0}" == 1 ]]; then
        python3 -B support/package_runtime.py >&2
        break
    fi
done
python3 -B support/build_whisper.py "$runtime" >&2
cargo build --release --locked "$@"
bin="${CARGO_TARGET_DIR:-target}/release/cue-thread"
app="${CUETHREAD_APP_OUTPUT:-dist/CueThread.app}"
case "$app" in
    /*) ;;
    *) app="$(pwd)/$app" ;;
esac
mkdir -p -- "$app/Contents/MacOS" "$app/Contents/Resources"
for item in runtime RuntimeLicenses; do
    /usr/bin/rsync -a --delete "$runtime/$item/" "$app/Contents/Resources/$item/"
done
install -m 755 -- "$runtime/llama-server" "$app/Contents/Resources/llama-server"
install -m 644 LICENSE support/CueThread.icns support/silero_vad.onnx support/Silero-LICENSE.txt support/Opus-LICENSE.txt "$app/Contents/Resources/"
install -m 755 -- "$bin" "$app/Contents/MacOS/CueThread"
install -m 644 -- support/Info.plist "$app/Contents/Info.plist"
plutil -lint -- "$app/Contents/Info.plist"
# Ad hoc signing ties macOS privacy grants to a single build's cdhash.
# Prefer a unique Developer ID. Never silently change teams when ambiguous.
identity="${CUETHREAD_SIGN_IDENTITY:-}"
if [[ -z "$identity" ]]; then
    candidates=$(security find-identity -v -p codesigning | awk '/"Developer ID Application: / {print $2}')
    case "$candidates" in
        "") identity=- ;;
        *$'\n'*) echo "Multiple Developer IDs. Set CUETHREAD_SIGN_IDENTITY." >&2; exit 1 ;;
        *) identity="$candidates" ;;
    esac
fi
if [[ "$identity" == "-" ]]; then
    echo "Ad hoc build: macOS may ask again for audio access after updates." >&2
fi
codesign --force --sign "$identity" --timestamp=none "$app"
codesign --verify --deep --strict "$app"
printf '%s\n' "$app"
