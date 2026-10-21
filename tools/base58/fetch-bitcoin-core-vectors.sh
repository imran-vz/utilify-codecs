#!/bin/sh
# Fetches Bitcoin Core's public Base58 conformance vectors into the
# utilify-base58 test fixtures. Pin a tag so the fixture is reproducible.
#
# Source:  https://github.com/bitcoin/bitcoin  src/test/data/base58_encode_decode.json
# License: MIT (The Bitcoin Core developers), copied into bitcoin-core-LICENSE.txt
set -eu
TAG="${1:-v28.0}"
HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="$HERE/../../crates/utilify-base58/tests/fixtures"
BASE="https://raw.githubusercontent.com/bitcoin/bitcoin/$TAG"
curl -fsSL "$BASE/src/test/data/base58_encode_decode.json" -o "$OUT/bitcoin-core-base58_encode_decode.json"
{
  echo "bitcoin-core-base58_encode_decode.json"
  echo "Source: $BASE/src/test/data/base58_encode_decode.json (Bitcoin Core $TAG)"
  echo "Fetched by tools/base58/fetch-bitcoin-core-vectors.sh"
  echo "Used only as test data; not shipped in the crate package."
  echo
  curl -fsSL "$BASE/COPYING"
} > "$OUT/bitcoin-core-LICENSE.txt"
echo "wrote $OUT/bitcoin-core-base58_encode_decode.json"
