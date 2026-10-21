#!/bin/sh
# Fetches kawanet/msgpack-test-suite (MIT, (c) 2017-2018 Yusuke Kawasaki),
# pinned to the commit published as npm msgpack-test-suite 1.0.0, into
# crates/utilify-msgpack/tests/fixtures/msgpack-test-suite/.
#
#   sh tools/msgpack/fetch-test-suite.sh
set -eu
COMMIT=e04f6edeaae589c768d6b70fcce80aa786b7800e
BASE="https://raw.githubusercontent.com/kawanet/msgpack-test-suite/$COMMIT"
DEST="$(cd "$(dirname "$0")/../.." && pwd)/crates/utilify-msgpack/tests/fixtures/msgpack-test-suite"
mkdir -p "$DEST"
curl -fsSL -m 60 "$BASE/dist/msgpack-test-suite.json" -o "$DEST/msgpack-test-suite.json"
curl -fsSL -m 60 "$BASE/LICENSE" -o "$DEST/LICENSE"
cat > "$DEST/SOURCE" <<END
https://github.com/kawanet/msgpack-test-suite
commit $COMMIT (npm msgpack-test-suite 1.0.0)
file dist/msgpack-test-suite.json
license MIT (see LICENSE in this directory)
END
echo "fetched into $DEST"
