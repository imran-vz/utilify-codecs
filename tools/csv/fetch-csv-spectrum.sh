#!/bin/sh
# Fetches the test data of max-mapper/csv-spectrum (BSD-2-Clause, per its
# package.json; author Max Ogden) at a pinned commit into
# crates/utilify-csv/tests/fixtures/csv-spectrum/. Only the data
# directories (csvs/, json/) are copied, unmodified.
set -eu
COMMIT=d30e80f8b99d2eecb3778f1d7b9ed1cb425502ec
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
DEST="$ROOT/crates/utilify-csv/tests/fixtures/csv-spectrum"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
git -C "$WORK" init -q spectrum
git -C "$WORK/spectrum" fetch -q --depth 1 https://github.com/max-mapper/csv-spectrum.git "$COMMIT"
git -C "$WORK/spectrum" checkout -q FETCH_HEAD
rm -rf "$DEST"
mkdir -p "$DEST"
cp -R "$WORK/spectrum/csvs" "$DEST/csvs"
cp -R "$WORK/spectrum/json" "$DEST/json"
cp "$WORK/spectrum/package.json" "$DEST/package.json"
cat > "$DEST/SOURCE.md" <<EOT
Files in csvs/ and json/ come from https://github.com/max-mapper/csv-spectrum
at commit $COMMIT, unmodified. package.json is the upstream file, kept for
its licence field.

Licence: BSD-2-Clause (declared in package.json; author Max Ogden).

Copyright (c) Max Ogden. Redistribution and use in source and binary forms,
with or without modification, are permitted provided that the following
conditions are met: (1) redistributions of source code must retain the above
copyright notice, this list of conditions and the following disclaimer;
(2) redistributions in binary form must reproduce the above copyright notice,
this list of conditions and the following disclaimer in the documentation
and/or other materials provided with the distribution. THIS SOFTWARE IS
PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR
IMPLIED WARRANTIES ARE DISCLAIMED; IN NO EVENT SHALL THE COPYRIGHT HOLDER OR
CONTRIBUTORS BE LIABLE FOR ANY DAMAGES ARISING IN ANY WAY OUT OF THE USE OF
THIS SOFTWARE.
EOT
echo "fetched $(ls "$DEST/csvs" | wc -l) CSV files into $DEST"
