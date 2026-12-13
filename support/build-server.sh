#!/bin/bash
# Offline release build using the pinned checkout from the developer installation.
set -euo pipefail
source_dir="${1:?expected llama.cpp checkout}"
output="${2:?expected output directory}"
cmake="${CMAKE:-$(dirname "$source_dir")/runtime/bin/cmake}"
[ "$(git -C "$source_dir" rev-parse HEAD)" = 1579b02545274244eb159d204218d8dfab37baf0 ]
git -C "$source_dir" diff --quiet HEAD --
export MACOSX_DEPLOYMENT_TARGET=26.0
"$cmake" -S "$source_dir" -B "$output" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_OSX_DEPLOYMENT_TARGET=26.0 -DCMAKE_OSX_ARCHITECTURES=arm64 \
  -DBUILD_SHARED_LIBS=OFF -DGGML_NATIVE=OFF -DGGML_METAL=ON \
  -DGGML_METAL_EMBED_LIBRARY=ON -DLLAMA_OPENSSL=OFF -DLLAMA_CURL=OFF \
  -DLLAMA_USE_PREBUILT_UI=OFF -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_SERVER=ON
"$cmake" --build "$output" --target llama-server -j "${BUILD_JOBS:-6}"
