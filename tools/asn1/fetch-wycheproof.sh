#!/usr/bin/env bash
# Fetch Project Wycheproof's ECDSA signature vectors (Apache-2.0,
# https://github.com/C2SP/wycheproof) and keep the DER-encoding part of
# each case (signature hex, result, flags, comment) as a conformance suite
# for utilify-asn1. ECDSA signatures are DER-encoded
# Ecdsa-Sig-Value ::= SEQUENCE { r INTEGER, s INTEGER } (RFC 3279 2.2.3), and
# the suite contains many BER-only and malformed encodings of it.
#   tools/asn1/fetch-wycheproof.sh [commit-ish]
set -euo pipefail
cd "$(dirname "$0")/../.."
REV=${1:-main}
OUT=crates/utilify-asn1/tests/fixtures/wycheproof
mkdir -p "$OUT"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
FILES="ecdsa_secp256r1_sha256_test ecdsa_secp384r1_sha384_test ecdsa_secp521r1_sha512_test ecdsa_secp256k1_sha256_test"
for f in $FILES; do
  curl -sfL "https://raw.githubusercontent.com/C2SP/wycheproof/$REV/testvectors_v1/$f.json" -o "$T/$f.json"
done
curl -sfL "https://raw.githubusercontent.com/C2SP/wycheproof/$REV/LICENSE" -o "$OUT/LICENSE"
python3 -I - "$T" "$OUT" "$REV" $FILES <<'PY'
import json, sys
tmp, out, rev, *files = sys.argv[1:]
cases = []
for f in files:
    d = json.load(open(f"{tmp}/{f}.json"))
    for g in d["testGroups"]:
        for t in g["tests"]:
            cases.append({"file": f, "tcId": t["tcId"], "sig": t["sig"], "result": t["result"],
                          "flags": t["flags"], "comment": t["comment"]})
doc = {"source": "https://github.com/C2SP/wycheproof testvectors_v1", "revision": rev,
       "license": "Apache-2.0 (see LICENSE in this directory)", "cases": cases}
json.dump(doc, open(f"{out}/ecdsa_signatures.json", "w"), indent=0)
print(len(cases), "cases")
PY
