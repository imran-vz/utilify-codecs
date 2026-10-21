#!/bin/sh
# Fetches the parsing tests of nst/JSONTestSuite (MIT licence, (c) 2016 Nicolas
# Seriot) at a pinned commit into crates/utilify-js-json/tests/fixtures/.
# The test files are stored verbatim with the upstream licence next to them.
set -eu
COMMIT=1ef36fa01286573e846ac449e8683f8833c5b26a
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
DEST="$ROOT/crates/utilify-js-json/tests/fixtures/JSONTestSuite"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
git -C "$WORK" init -q jts
git -C "$WORK/jts" fetch -q --depth 1 https://github.com/nst/JSONTestSuite.git "$COMMIT"
git -C "$WORK/jts" checkout -q FETCH_HEAD
rm -rf "$DEST"
mkdir -p "$DEST"
cp -R "$WORK/jts/test_parsing" "$DEST/test_parsing"
cp "$WORK/jts/LICENSE" "$DEST/LICENSE"
cat > "$DEST/SOURCE.md" <<EOT
Files in this directory come from https://github.com/nst/JSONTestSuite
at commit $COMMIT (directory test_parsing/), unmodified.
Licence: MIT, Copyright (c) 2016 Nicolas Seriot; see LICENSE.
EOT
echo "fetched $(ls "$DEST/test_parsing" | wc -l) files into $DEST"
