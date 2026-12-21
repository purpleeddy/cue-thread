#!/bin/bash
# Sign the nested runtime before sealing the outer application.
set -euo pipefail
app=${1:?Pass the path to the freshly built CueThread.app}
resources="$app/Contents/Resources"
test -f "$app/Contents/MacOS/CueThread"
test -x "$resources/llama-server"
for name in ct_mlx ct_whisper libsherpa-onnx-c-api libonnxruntime libmlx libjaccl; do
    test -f "$resources/runtime/$name.dylib"
done
test -s "$resources/runtime/mlx.metallib"
test -z "$(find "$app" -type l -print -quit)"
identity=${CUETHREAD_SIGN_IDENTITY:-}
candidates=$(security find-identity -v -p codesigning | awk '/"Developer ID Application: / {print $2}')
if [[ -z "$identity" ]]; then
    identity="$candidates"
fi
if [[ ! "$identity" =~ ^[0-9A-Fa-f]{40}$ ]] || ! grep -Fxiq "$identity" <<<"$candidates"; then
    echo "Select one Developer ID Application certificate with CUETHREAD_SIGN_IDENTITY." >&2
    exit 1
fi
sign() {
    codesign --force --sign "$identity" --options runtime --timestamp "$1"
}
for binary in "$resources/runtime/"*.dylib; do
    sign "$binary"
done
sign "$resources/llama-server"
sign "$app"
codesign --verify --strict --deep "$app"
codesign -dv --verbose=4 "$app" 2>&1 | grep '^Timestamp=' >/dev/null
echo "Developer ID signature and secure timestamp verified."
if [[ -n "${2:-}" ]]; then
    bash support/sign-dmg.sh "$app" "$2" "$identity"
fi
