#!/usr/bin/env bash
# Build an Ubuntu 24.04 package from a clean, pinned llama.cpp checkout.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 022
package_id=$(cargo pkgid --locked --package cue-thread)
version=${package_id##*[#@]}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'Invalid application version' >&2; exit 1; }
arch=$(dpkg --print-architecture)
case "$arch" in
    amd64) target=x64 ;;
    arm64) target=arm64 ;;
    *) echo "Unsupported Ubuntu architecture: $arch" >&2; exit 1 ;;
esac

mkdir -p dist
file="CueThread-linux-$target.deb"
stage=$(mktemp -d "$PWD/dist/.cue-deb.XXXXXXXX")
trap 'rm -r -- "$stage"' EXIT
root="$stage/package"
mkdir -p "$root"/{DEBIAN,opt,usr/bin,usr/share/applications,usr/share/icons/hicolor/256x256/apps}
cargo run --locked --quiet --package cue-native-build -- portable --output "$root/opt/CueThread"
ln -s /opt/CueThread/CueThread "$root/usr/bin/cue-thread"
convert 'support/CueThread.ico[0]' -resize 256x256 "$root/usr/share/icons/hicolor/256x256/apps/cue-thread.png"
cat >"$root/usr/share/applications/cue-thread.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=CueThread
Exec=/opt/CueThread/CueThread
Icon=cue-thread
Terminal=false
Categories=AudioVideo;Audio;
DESKTOP
cat >"$root/DEBIAN/control" <<CONTROL
Package: cue-thread
Version: $version
Architecture: $arch
Maintainer: CueThread <purpleeddy@users.noreply.github.com>
Depends: libwebkit2gtk-4.1-0 (>= 2.40), libgtk-3-0t64 (>= 3.24), libpulse0, libstdc++6, libgomp1, xdg-utils, pavucontrol, fonts-noto-cjk
Description: Local live English to Korean captions
CONTROL
chmod -R a+rX,go-w "$root/opt"
dpkg-deb --root-owner-group -Zxz -z6 --build "$root" "$stage/$file"
(cd "$stage" && sha256sum "$file" >"$file.sha256")
mv -- "$stage/$file" "$stage/$file.sha256" dist/
