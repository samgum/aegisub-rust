#!/usr/bin/env bash
# Integration-only scripts. Never copy these into the source tree or packages.
set -euo pipefail
work=$(mktemp -d)
repo=https://raw.githubusercontent.com
curl_args=(-fsS --max-time 20 --retry 2)
if ! curl "${curl_args[@]}" "$repo/unanimated/luaegisub/ade40a212b0aef2689f0504654e47c310173ad89/ua.iBus.lua" -o "$work/ua.iBus.lua" ||
   ! curl "${curl_args[@]}" "$repo/Daiz/AegisubMacros/2a7b04da204533e9011d7102d1721dacb5760d4f/cpscalc.lua" -o "$work/cpscalc.lua"; then
    echo "::warning::Community compatibility check skipped because script sources were unavailable"
    exit 0
fi
(
    cd "$work"
    sha256sum --check <<'CHECKSUMS'
5dafe0c7beda9f1782b988eaa8e5c850d7a5e3c0a2b1d441fb10fc0a11e2276a  ua.iBus.lua
936e5aa550168c6161e3b987722af969ac5dc42986231f30234b4c65ee528305  cpscalc.lua
CHECKSUMS
)
cargo run -p aegisub-automation --example community_compat -- "$work"
