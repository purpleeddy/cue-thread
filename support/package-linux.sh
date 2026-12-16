#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["package"]["version"])')
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
test "$(dpkg --print-architecture)" = amd64
stage=$(mktemp -d "$PWD/target/deb.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
chmod 755 "$stage"
mkdir -p "$stage"/{DEBIAN,opt,usr/bin,usr/share/applications,usr/share/icons/hicolor/256x256/apps} dist
python3 support/build_portable.py target/asr/llama --output "$stage/opt/CueThread"
ln -s /opt/CueThread/CueThread "$stage/usr/bin/cue-thread"
convert 'support/CueThread.ico[0]' -resize 256x256 "$stage/usr/share/icons/hicolor/256x256/apps/cue-thread.png"
cat >"$stage/usr/share/applications/cue-thread.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=CueThread
Exec=/opt/CueThread/CueThread
Icon=cue-thread
Terminal=false
Categories=AudioVideo;Audio;
EOF
cat >"$stage/DEBIAN/control" <<EOF
Package: cue-thread
Version: $version
Architecture: amd64
Maintainer: CueThread <purpleeddy@users.noreply.github.com>
Depends: python3.12, python3-gi, python3-gi-cairo, gir1.2-gtk-3.0, gir1.2-webkit2-4.1, libpulse0, libgomp1, libsndfile1, xdg-utils, pavucontrol, fonts-noto-cjk
Description: Local live English to Korean captions
EOF
chmod -R a+rX,go-w "$stage/opt"
file=dist/CueThread-linux-x64.deb
dpkg-deb --root-owner-group -Zzstd -z6 --build "$stage" "$file"
(cd dist && sha256sum CueThread-linux-x64.deb > CueThread-linux-x64.deb.sha256)
