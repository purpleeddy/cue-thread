#!/bin/bash
# Submit the signed distribution or verify an already stapled copy.
set -euo pipefail
umask 077
image=${1:?Expected a signed CueThread DMG}
mode=${2:---submit}
[[ -f "$image" && ! -L "$image" && "$image" == *.dmg ]]
work=$(mktemp -d)
cleanup() {
    rm -f "$work/auth.p8" "$work/result.json"
    if [[ ${mounted:-0} == 1 ]]; then
        hdiutil detach -quiet "$work/mount" || return 1
    fi
    rmdir "$work/mount" "$work"
}
mkdir "$work/mount"
trap cleanup EXIT
codesign --verify --strict "$image"
hdiutil verify -quiet "$image"
case "$mode" in
    --submit)
        if [[ ${GITHUB_ACTIONS:-} == true ]]; then
            : "${APPLE_API_KEY_P8:?Missing App Store Connect key}"
            printf '%s' "$APPLE_API_KEY_P8" | base64 --decode > "$work/auth.p8"
            unset APPLE_API_KEY_P8
            openssl pkey -in "$work/auth.p8" -passin pass: -noout
            auth=(--key "$work/auth.p8" --key-id "${APPLE_API_KEY:?Missing key ID}" --issuer "${APPLE_API_ISSUER:?Missing issuer ID}")
        else
            auth=(--keychain-profile "${CUETHREAD_NOTARY_PROFILE:-CueThread}")
        fi
        xcrun notarytool submit "$image" "${auth[@]}" --wait --timeout 30m --output-format json > "$work/result.json"
        plutil -extract id raw "$work/result.json"
        if [[ $(plutil -extract status raw "$work/result.json") != Accepted ]]; then
            echo "Apple did not accept this submission. Inspect its notarytool log." >&2
            exit 1
        fi
        xcrun stapler staple "$image"
        ;;
    --verify) ;;
    *) echo "Use --submit or --verify." >&2; exit 2 ;;
esac
xcrun stapler validate "$image"
codesign --verify --strict "$image"
spctl --assess --type open --context context:primary-signature --verbose=2 "$image"
hdiutil attach -readonly -nobrowse -quiet -mountpoint "$work/mount" "$image"
mounted=1
app="$work/mount/CueThread.app"
test "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" = com.cuethread.mac
codesign --verify --strict --deep "$app"
spctl --assess --type execute --verbose=2 "$app"
