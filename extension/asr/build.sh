#!/bin/sh
set -eu
cd "$(dirname "$0")"
. ../../support/chrome-assets.sh

# Rebuild the browser runtime only when its source pins or patch change.
key=$(cat build.sh reuse-encoder.patch | shasum -a 256 | cut -c1-16)
runtime="$cache/whisper-$key"
copy_runtime() {
    cp "$1/whisper-node.js" "$1/whisper-node.wasm" "$2/"
}
if [ -f "$runtime/checksums" ] && (cd "$runtime" && shasum -a 256 -c checksums >/dev/null); then
    copy_runtime "$runtime" .
    exit 0
fi

if command -v emcmake >/dev/null; then
    # These are the sources of @fugood/node-whisper-wasm 1.2.0-rc.3.
    asset "$cache/whisper.node.tgz" 9d8feae179c522b75c3f9c303755f54fed84629654893d77c30d63d45ab10698 \
        https://codeload.github.com/mybigday/whisper.node/tar.gz/b474a15d218825d2e8d5acecf5140680db760cab
    asset "$cache/whisper.rn.tgz" 672e7d5cf14f4fd6d43878c016f823d77bbf0dca5a90a73c3087793e2a530239 \
        https://codeload.github.com/mybigday/whisper.rn/tar.gz/4b48946fa56332632f522e5197628024905f9cce
    work=$(mktemp -d "$cache/whisper.XXXXXXXX")
    trap 'rm -rf "$work"' EXIT
    tar -xzf "$cache/whisper.node.tgz" --strip-components 1 -C "$work"
    tar -xzf "$cache/whisper.rn.tgz" --strip-components 1 -C "$work/src/whisper.rn"
    (
        export GIT_CEILING_DIRECTORIES="$(cd "$cache" && pwd)"
        git -C "$work" apply "$PWD/reuse-encoder.patch"
        cd "$work"
        export JOBS=${JOBS:-2} EMCC_CORES=${EMCC_CORES:-2}
        export CFLAGS="${CFLAGS:-} -ffile-prefix-map=\"$PWD\"=."
        export CXXFLAGS="${CXXFLAGS:-} -ffile-prefix-map=\"$PWD\"=."
        # Manifest V3 permits WebAssembly, but blocks generated JS invokers.
        export LDFLAGS="${LDFLAGS:-} -sDYNAMIC_EXECUTION=0"
        bash scripts/build-wasm.sh --no-threads --webgpu
    )
    mkdir -p "$runtime"
    copy_runtime "$work/packages/node-whisper-wasm/wasm" "$runtime"
    (cd "$runtime" && shasum -a 256 whisper-node.js whisper-node.wasm > checksums)
    copy_runtime "$runtime" .
    exit 0
fi

echo "Using stock Whisper WASM. Activate Emscripten for the optimized build." >&2
asset "$cache/whisper.tgz" 46d7cdb80863f72a3bb781c7c8af6dd838a6696cfe2e28e51b25f2fbf65e3f0f \
    https://registry.npmjs.org/@fugood/node-whisper-wasm/-/node-whisper-wasm-1.2.0-rc.3.tgz
tar -xzf "$cache/whisper.tgz" --strip-components 2 \
    package/wasm/whisper-node.js package/wasm/whisper-node.wasm
