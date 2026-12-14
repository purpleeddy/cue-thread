#!/bin/bash
# Sign the nested runtime before sealing the outer application.
set -euo pipefail
app=${1:?Pass the path to the freshly built CueThread.app}
resources="$app/Contents/Resources"
test -f "$app/Contents/MacOS/CueThread"
test -x "$resources/llama-server"
test -x "$resources/runtime/bin/speaker-python3"
test -x "$resources/runtime/bin/python3"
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
while IFS= read -r -d '' binary; do
    sign "$binary"
done < <(find "$resources/runtime" -type f \( -name '*.so' -o -name '*.dylib' -o -name Python \) -print0)
sign "$resources/runtime/bin/python3"
sign "$resources/runtime/bin/speaker-python3"
sign "$resources/llama-server"
sign "$app"
codesign --verify --strict --deep "$app"
codesign -dv --verbose=4 "$app" 2>&1 | grep '^Timestamp=' >/dev/null
echo "Developer ID signature and secure timestamp verified."
if [[ -n "${2:-}" ]]; then
    bash support/sign-dmg.sh "$app" "$2" "$identity"
fi
