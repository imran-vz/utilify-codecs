# utilify-codecs

Encodings and data formats for Rust, each a small crate written from its
specification: strict by default, with lenient options where real-world input
needs them, and a documented resource limit for everything it allocates. Built
for [Utilify](https://github.com/imran-vz/Netwatch)'s data workbench; usable
anywhere.

| Crate | What | Integrations |
|---|---|---|
| `utilify-js-json` | JSON with exact JavaScript semantics: UTF-16 strings with lone surrogates, `JSON.stringify` output, ECMAScript key order; strict RFC 8259 parsing | serde, serde_json |
| `utilify-base45` | Base45 (RFC 9285), custom alphabets | serde, tokio, futures-io |
| `utilify-base58` | Base58 and Base58Check (Bitcoin, Ripple, Flickr, custom alphabets) | serde |
| `utilify-base62` | Base62 radix conversion with an explicit leading-zero policy, u64/u128 IDs | serde |
| `utilify-base85` | Ascii85, btoa, Z85, RFC 1924 and custom Base85 | serde, tokio, futures-io |
| `utilify-base92` | Base92 | serde, tokio, futures-io |
| `utilify-quoted-printable` | Quoted-printable (RFC 2045) and the RFC 2047 "Q" encoding | serde, tokio, futures-io |
| `utilify-rfc2047` | MIME encoded words (RFC 2047, RFC 2231): decoding, encoding with folding, pluggable charsets | codepages |
| `utilify-codepages` | Legacy code pages by number: Windows, OEM, ISO 8859, EBCDIC, Mac, CJK, ISO-2022, ISCII, UTF-7/16/32 (for WHATWG encodings, use [`encoding_rs`](https://crates.io/crates/encoding_rs)) | serde, tokio, futures-io |
| `utilify-html-entities` | HTML character references (WHATWG): tokenizer-exact decoding, configurable encoding | tokio, futures-io |
| `utilify-cbor` | CBOR (RFC 8949): preferred and deterministic encoding, sequences, diagnostic notation, JSON mapping | serde, serde_json, tokio, futures-io, tokio-util |
| `utilify-msgpack` | MessagePack: full spec incl. extensions and timestamps, smallest-form encoding | serde, serde_json, tokio, futures-io, tokio-util |
| `utilify-avro` | Apache Avro 1.12: schemas, binary and JSON encodings, schema resolution, object container files, single-object encoding, all standard codecs | serde, serde_json, tokio, futures-io, tokio-util |
| `utilify-amf` | AMF0 and AMF3 with references, externalizable classes and packets | serde, serde_json, tokio, futures-io, tokio-util |
| `utilify-asn1` | ASN.1 BER, CER and DER (X.690): validating readers, an encoder, typed universal values, a text dump | serde, tokio, futures-io, tokio-util, bytes |
| `utilify-rison` | Rison, O-Rison and A-Rison | serde, serde_json |
| `utilify-cobs` | COBS and COBS/R | tokio, futures-io, tokio-util, bytes |
| `utilify-tlv` | BER-TLV (ISO/IEC 7816-4, EMV) and fixed-size TLV | serde, tokio, futures-io, tokio-util |
| `utilify-csv` | CSV (RFC 4180) reading and writing, CSV/JSON conversion with flattening | serde, serde_json, tokio, futures-io, tokio-util |
| `utilify-yaml-emit` | YAML 1.2.2 emitter (no parser): event API, safe scalar styles, YAML 1.1-safe quoting | serde, tokio, futures-io |
| `utilify-hexdump` | Hex dumps (`hexdump -C`, `xxd`, `od`, custom layouts) and parsing them back | serde, tokio, futures-io |

Most crates also build as `no_std` with `alloc`. Async adapters never spawn
tasks and yield after a bounded amount of work per poll; every input-driven
allocation has a finite, documented default limit.

Every crate is spec-correct by default, never panics on input, has no
`unsafe`, builds on Rust 1.85, and is tested with spec vectors, reference
fixtures used as black-box oracles, property tests and fuzzing. See [LIBRARY_STANDARD.md](LIBRARY_STANDARD.md) and [CRATE_GUIDE.md](CRATE_GUIDE.md).

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT) at your option.
