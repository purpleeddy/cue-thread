#!/bin/sh
set -eu
cd "$(dirname "$0")"
. ../../support/chrome-assets.sh

# Model provenance and version are shared with the app installer.
model() { node -p "require('../../support/catalog.json').components.speaker.files[0].$1"; }
asset "$cache/wespeaker.onnx" "$(model sha256)" "$(model url)"
cp "$cache/wespeaker.onnx" .
asset "$cache/ort.tgz" bdccdb9fbb9ab537247c0c734e9b1d2b1b338b4f2a09faa58f0dc1cfa27c312c \
    https://registry.npmjs.org/onnxruntime-web/-/onnxruntime-web-1.31.1.tgz
tar -xzf "$cache/ort.tgz" --strip-components 2 \
    package/dist/ort.wasm.bundle.min.mjs package/dist/ort-wasm-simd-threaded.wasm
asset ThirdPartyNotices.txt 143764b952fdb1a7c69ce653bfba74a7744d6a8a573bfb73e235fba356c83de3 \
    https://raw.githubusercontent.com/microsoft/onnxruntime/v1.31.1/ThirdPartyNotices.txt
