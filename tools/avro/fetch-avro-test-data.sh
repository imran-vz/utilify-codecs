#!/bin/sh
# Fetches the Apache Avro project's shared test data (Apache License 2.0)
# into crates/utilify-avro/tests/fixtures/apache-avro/.
#
# Source: https://github.com/apache/avro, tag release-1.12.0,
#   share/test/data/ and share/test/schemas/interop.avsc.
# License: Apache License, Version 2.0 (copied next to the files as LICENSE.txt,
# with the project NOTICE.txt).
set -eu
TAG=release-1.12.0
BASE="https://raw.githubusercontent.com/apache/avro/$TAG"
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT="$ROOT/crates/utilify-avro/tests/fixtures/apache-avro"
mkdir -p "$OUT/messageV1"
for f in schema-tests.txt syncInMeta.avro test.avro12 weather.avro weather-snappy.avro \
         weather-sorted.avro weather.json messageV1/README.md messageV1/test_message.bin \
         messageV1/test_schema.avsc; do
  curl -sSfL "$BASE/share/test/data/$f" -o "$OUT/$f"
done
curl -sSfL "$BASE/share/test/schemas/interop.avsc" -o "$OUT/interop.avsc"
curl -sSfL "$BASE/LICENSE.txt" -o "$OUT/LICENSE.txt"
curl -sSfL "$BASE/NOTICE.txt" -o "$OUT/NOTICE.txt"
cat > "$OUT/SOURCE.md" <<MD
Files copied unmodified from the Apache Avro repository
(https://github.com/apache/avro), tag \`$TAG\`:
\`share/test/data/*\` and \`share/test/schemas/interop.avsc\`.
Licensed under the Apache License, Version 2.0 (see LICENSE.txt and NOTICE.txt in this directory).
Fetched by \`tools/avro/fetch-avro-test-data.sh\`.
MD
echo "fetched into $OUT"
