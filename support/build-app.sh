#!/bin/bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=26.0

app=${CUETHREAD_APP_OUTPUT:-dist/CueThread.app}
[[ "$app" = /* ]] || app="$PWD/$app"
if [[ "$app" != *.app || -L "$app" ]] ||
   { [[ -e "$app" ]] && [[ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" != com.cuethread.mac ]]; }; then
    echo "Choose a new .app path or a previous CueThread build." >&2
    exit 1
fi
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

cargo run --locked -p cue-native-build -- resources >&2
cargo build --release --locked "$@"
bin="${CARGO_TARGET_DIR:-target}/release/cue-thread"

# Stage from an empty directory so obsolete runtime files never enter a new
# build. Keep a working app in place until all nested signatures have passed.
parent=$(dirname -- "$app")
mkdir -p -- "$parent"
stage=$(mktemp -d "$parent/.cuethread-build.XXXXXXXX")
cleanup() {
    if [[ -d "$stage/previous.app" && ! -e "$app" ]]; then
        mv "$stage/previous.app" "$app" || return 1
    fi
    rm -rf -- "$stage"
}
trap cleanup EXIT
next="$stage/CueThread.app"
res="$next/Contents/Resources"
mkdir -p -- "$next/Contents/MacOS"
ditto target/native-resources "$res"
install -m 644 support/CueThread.icns support/Opus-LICENSE.txt "$res/"
install -m 755 -- "$bin" "$next/Contents/MacOS/CueThread"
install -m 644 support/Info.plist "$next/Contents/Info.plist"
plutil -lint -- "$next/Contents/Info.plist"
test -z "$(find "$next" -type l -print -quit)"
for file in "$res/runtime/"*.dylib "$res/llama-server" "$next"; do
    codesign --force --sign "$identity" --timestamp=none "$file"
done
codesign --verify --deep --strict "$next"
cargo run --locked -p cue-native-build -- verify-macos --output "$next" >&2
if [[ -e "$app" ]]; then
    mv -- "$app" "$stage/previous.app"
fi
mv -- "$next" "$app"
printf '%s\n' "$app"
