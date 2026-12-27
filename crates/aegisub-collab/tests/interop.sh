#!/usr/bin/env bash
# GitHub Actions only. The reference program communicates solely via stdio.
set -euo pipefail
revision=17f9fbff4611a998ac18282d408c99170cf0d274
scratch=$(mktemp -d "$RUNNER_TEMP/aegisub-collab.XXXXXXXX")
upstream="$scratch/source"
git init --quiet "$upstream"
git -C "$upstream" fetch --quiet --no-tags --depth=1 https://github.com/samgum/Aegisub.git "$revision"
git -C "$upstream" checkout --quiet --detach FETCH_HEAD
test "$(git -C "$upstream" rev-parse HEAD)" = "$revision"

# Upstream's own test support replaces the wx-dependent constructors only.
# Keep the real state serialization, op application and wire functions.
echo "Building the upstream collaboration peer at $revision"
g++ -std=c++20 -O1 -ffunction-sections -fdata-sections \
    -include cstring -include algorithm -include iostream -include limits \
    -I"$upstream/libaegisub/include" -I"$upstream/src" \
    crates/aegisub-collab/tests/upstream_peer.cpp \
    "$upstream"/libaegisub/collab/{crypto,protocol,permissions}.cpp \
    "$upstream"/libaegisub/common/cajun/{elements,reader,writer}.cpp \
    "$upstream/libaegisub/common/color.cpp" "$upstream/libaegisub/ass/time.cpp" "$upstream/src/collab_state.cpp" \
    "$upstream/tests/support/collab_sync_stubs.cpp" \
    -Wl,--gc-sections -licuuc -lz -pthread -o "$scratch/peer"

timeout 180s cargo run --quiet --package aegisub-collab --example interop -- "$scratch/peer"
