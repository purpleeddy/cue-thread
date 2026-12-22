#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

cp ui/tokens.css ui/controls.css ui/welcome.css ui/welcome.js ui/caption-render.css ui/caption-render.js extension/panel/
# Inline the same trusted sprite for extension pages and the offline file preview.
node <<'JS'
const fs = require('node:fs');
const svg = JSON.stringify(fs.readFileSync('ui/speaker-avatars.svg', 'utf8'));
fs.writeFileSync('extension/panel/avatars.js',
  "document.body.prepend(new DOMParser().parseFromString(" + svg + ", 'image/svg+xml').documentElement);\n");

// Copy the PNGs already embedded in the app icon, including on non-Mac builders.
const icon = fs.readFileSync('support/CueThread.icns');
const sizes = new Set([32, 64, 128]);
fs.mkdirSync('extension/icons', { recursive: true });
for (let offset = 8; offset < icon.length;) {
  const length = icon.readUInt32BE(offset + 4);
  if (length < 8 || offset + length > icon.length) throw Error('Invalid icon entry');
  const data = icon.subarray(offset + 8, offset + length);
  offset += length;
  if (data.length < 24 || data.readUInt32BE(0) !== 0x89504e47) continue;
  const size = data.readUInt32BE(16);
  if (size === data.readUInt32BE(20) && sizes.delete(size)) {
    fs.writeFileSync('extension/icons/' + size + '.png', data);
  }
}
if (sizes.size) throw Error('Missing Chrome icon sizes: ' + [...sizes].join(', '));
JS
if [ "${1:-}" = "--panel-only" ]; then exit 0; fi

sh browser-core/build.sh
sh extension/asr/build.sh
sh extension/speaker/build.sh
node --test tests/chrome/core.test.mjs tests/chrome/host.test.mjs

mkdir -p dist
stage=$(mktemp -d dist/chrome.XXXXXXXX)
trap 'rm -rf "$stage"' EXIT
(
    cd extension
    for file in *.js panel/*.js overlay/*.js audio/*.js asr/*.js speaker/*.js; do
        node --check "$file"
    done
    zip -qX "../$stage/CueThread-Chrome.zip" manifest.json *.js icons/32.png icons/64.png icons/128.png \
        panel/*.html panel/*.js panel/*.css overlay/*.html overlay/*.js overlay/*.css \
        audio/*.html audio/*.js audio/core.wasm asr/*.js asr/whisper-node.wasm asr/LICENSES.txt \
        speaker/*.js speaker/*.wasm speaker/*.mjs speaker/wespeaker.onnx speaker/*.txt
)
mv "$stage/CueThread-Chrome.zip" dist/
