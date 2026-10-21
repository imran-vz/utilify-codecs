#!/usr/bin/env bash
# Generate real-world DER/BER test material for utilify-asn1 with the
# local `openssl` command. Keys are freshly generated (throwaway, test only),
# so re-running changes the files; the tests only rely on them being valid
# encodings of the named structures.
#   tools/asn1/gen-openssl.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
OUT=crates/utilify-asn1/tests/fixtures/openssl
rm -rf "$OUT"
mkdir -p "$OUT"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT

cat > "$T/ext.cnf" <<'EOF'
[req]
distinguished_name = dn
prompt = no
[dn]
C = GB
ST = Test State
L = Testville
O = Utilify Test Org
OU = Codecs
CN = test.example
emailAddress = test@example.com
[v3]
subjectAltName = DNS:test.example, DNS:*.test.example, IP:192.0.2.1, IP:2001:db8::1, email:a@example.com, URI:https://example.com/x
basicConstraints = critical, CA:TRUE, pathlen:1
keyUsage = critical, digitalSignature, keyCertSign, cRLSign
extendedKeyUsage = serverAuth, clientAuth, codeSigning
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always
certificatePolicies = 2.23.140.1.2.1, 1.3.6.1.4.1.99999.1
crlDistributionPoints = URI:http://crl.example.com/ca.crl
authorityInfoAccess = OCSP;URI:http://ocsp.example.com/, caIssuers;URI:http://ca.example.com/ca.der
nameConstraints = permitted;DNS:.example
[v3req]
subjectAltName = DNS:test.example, IP:192.0.2.1, email:a@example.com
basicConstraints = CA:FALSE
keyUsage = digitalSignature, keyEncipherment
extendedKeyUsage = serverAuth
EOF

der() { openssl "$@" -outform DER; }

# Keys (PKCS #8 and traditional forms).
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$T/rsa.pem"
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$T/ec256.pem"
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-384 -out "$T/ec384.pem"
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:secp256k1 -out "$T/k256.pem"
openssl genpkey -algorithm ED25519 -out "$T/ed25519.pem"
openssl genpkey -algorithm X25519 -out "$T/x25519.pem"
openssl genpkey -algorithm ED448 -out "$T/ed448.pem"
for k in rsa ec256 ec384 k256 ed25519 x25519 ed448; do
  openssl pkey -in "$T/$k.pem" -outform DER -out "$OUT/$k-pkcs8.der"
  openssl pkey -in "$T/$k.pem" -pubout -outform DER -out "$OUT/$k-spki.der"
done
openssl rsa -in "$T/rsa.pem" -traditional -outform DER -out "$OUT/rsa-pkcs1.der" 2>/dev/null
openssl ec -in "$T/ec256.pem" -outform DER -out "$OUT/ec256-sec1.der" 2>/dev/null
openssl pkcs8 -topk8 -in "$T/rsa.pem" -v2 aes-256-cbc -passout pass:test -outform DER -out "$OUT/rsa-pkcs8-encrypted.der"
openssl genpkey -genparam -algorithm DSA -pkeyopt dsa_paramgen_bits:2048 -out "$T/dsaparam.pem"
openssl genpkey -paramfile "$T/dsaparam.pem" -out "$T/dsa.pem"
openssl pkey -in "$T/dsa.pem" -outform DER -out "$OUT/dsa-pkcs8.der"
openssl ecparam -name prime256v1 -outform DER -out "$OUT/ecparam-named.der"
openssl ecparam -name prime256v1 -param_enc explicit -outform DER -out "$OUT/ecparam-explicit.der"

# Certificates and requests.
for k in rsa ec256 ec384 ed25519; do
  openssl req -new -x509 -key "$T/$k.pem" -config "$T/ext.cnf" -extensions v3 -days 3650 \
    -set_serial 0x0123456789abcdef0123 -out "$T/$k-cert.pem"
  openssl x509 -in "$T/$k-cert.pem" -outform DER -out "$OUT/$k-cert.der"
  openssl req -new -key "$T/$k.pem" -config "$T/ext.cnf" -reqexts v3req -outform DER -out "$OUT/$k-csr.der"
done

# A CRL signed by the RSA certificate.
mkdir -p "$T/ca"
touch "$T/ca/index.txt"
echo 01 > "$T/ca/crlnumber"
cat > "$T/ca.cnf" <<EOF
[ca]
default_ca = d
[d]
database = $T/ca/index.txt
crlnumber = $T/ca/crlnumber
default_md = sha256
default_crl_days = 30
EOF
openssl ca -config "$T/ca.cnf" -gencrl -keyfile "$T/rsa.pem" -cert "$T/rsa-cert.pem" -out "$T/crl.pem" 2>/dev/null
openssl crl -in "$T/crl.pem" -outform DER -out "$OUT/rsa-crl.der"

# CMS / PKCS #7 (often BER with indefinite lengths) and PKCS #12.
printf 'hello, asn.1\n' > "$T/msg.txt"
openssl cms -sign -in "$T/msg.txt" -signer "$T/rsa-cert.pem" -inkey "$T/rsa.pem" -outform DER -out "$OUT/cms-signed.ber" -nodetach
openssl cms -sign -in "$T/msg.txt" -signer "$T/ec256-cert.pem" -inkey "$T/ec256.pem" -outform DER -out "$OUT/cms-signed-detached.ber"
openssl cms -sign -stream -in "$T/msg.txt" -signer "$T/rsa-cert.pem" -inkey "$T/rsa.pem" -outform DER -out "$OUT/cms-signed-stream.ber" -nodetach
openssl cms -encrypt -stream -in "$T/msg.txt" -aes128 -recip "$T/ec256-cert.pem" -outform DER -out "$OUT/cms-enveloped-stream.ber"
openssl cms -encrypt -in "$T/msg.txt" -aes256 -recip "$T/rsa-cert.pem" -outform DER -out "$OUT/cms-enveloped.ber"
openssl crl2pkcs7 -nocrl -certfile "$T/rsa-cert.pem" -outform DER -out "$OUT/pkcs7-certs.der"
openssl pkcs12 -export -in "$T/ec256-cert.pem" -inkey "$T/ec256.pem" -passout pass:test -out "$OUT/ec256.p12"

# Timestamp request.
openssl ts -query -data "$T/msg.txt" -sha256 -cert -out "$OUT/ts-query.der"

chmod 644 "$OUT"/*
ls -la "$OUT"
