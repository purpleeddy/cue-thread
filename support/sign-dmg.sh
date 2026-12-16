#!/bin/bash
# Stage the signed app without opening Finder on the build host.
set -euo pipefail
app=${1:?Missing signed app}
image=${2:?Missing DMG path}
identity=${3:?Missing Developer ID}
work=$(mktemp -d)
cleanup() {
    if [[ -L "$work/mount/Applications" ]]; then
        hdiutil detach "$work/mount" -quiet || return 1
    fi
    rmdir "$work/mount" || return 1
    rm -r "$work"
}
trap cleanup EXIT
mkdir "$work/volume" "$work/mount"
ditto "$app" "$work/volume/CueThread.app"
ln -s /Applications "$work/volume/Applications"
umask 022
chmod 755 "$work/volume"
xcrun swift .github/packaging/background.swift "$work/volume/.background.tiff"
hdiutil create -quiet -volname CueThread -srcfolder "$work/volume" -fs HFS+ -format UDRW "$work/stage.dmg"
hdiutil attach -quiet -nobrowse -mountpoint "$work/mount" "$work/stage.dmg"
PYTHONPATH="${CUETHREAD_DMG_TOOLS:-target/dmg-tools}" python3 -B .github/packaging/layout.py "$work/mount"
hdiutil detach -quiet "$work/mount"
hdiutil convert -quiet "$work/stage.dmg" -format ULMO -o "$image"
codesign --force --sign "$identity" --timestamp --identifier com.cuethread.mac.dmg "$image"
codesign --verify --strict "$image"
codesign -dv --verbose=4 "$image" 2>&1 | grep '^Timestamp=' >/dev/null
hdiutil verify -quiet "$image"
hdiutil attach -readonly -nobrowse -quiet -mountpoint "$work/mount" "$image"
test -s "$work/mount/.background.tiff"
test -s "$work/mount/.DS_Store"
test "$(readlink "$work/mount/Applications")" = /Applications
codesign --verify --strict --deep "$work/mount/CueThread.app"
