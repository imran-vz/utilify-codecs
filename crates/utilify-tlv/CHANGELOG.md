# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate
follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `ber::decode_length` and `ber::Length` (`Definite(u64)`, `Indefinite`):
  decode one BER length field on its own (X.690 §8.1.3), honouring
  `max_length_bytes` and `require_minimal_length`; the indefinite form
  `80` is returned as `Length::Indefinite` rather than an error, `FF`
  (reserved) and over-long forms stay `InvalidLength`. `Length::to_bytes`,
  `Length::definite`.
- Fixed-size TLV: `tag_size` 0 for length-value records with no tag field
  (tag 0).
- Fixed-size TLV: `FixedOptions::length_encoding` with
  `LengthEncoding::{Fixed, Ber}`: a BER definite length after a
  fixed-size tag (ISO/IEC 7816-4 §5.2.2.2), at most `length_size`
  subsequent bytes; `FixedOptions::require_minimal_length` for DER-style
  minimal lengths. Encoders write the minimal form.
- Fixed-size TLV: fields of up to `fixed::MAX_FIELD_SIZE` (32) bytes;
  values beyond `u64` are `ErrorKind::TagOverflow` (new) or
  `ErrorKind::LengthOverflow`, leading zero bytes are accepted and
  written. `fixed::Tlv::header_len`.

- `ber::MAX_LENGTH_BYTES` (126): BER long-form lengths of up to 126
  subsequent bytes (`81` to `FE`, X.690 §8.1.3.5), for
  `BerOptions::max_length_bytes` and for `FixedOptions::length_size` with
  `LengthEncoding::Ber`. Values must fit in `u64`: extra leading bytes
  must be zero (`LengthOverflow` otherwise), and zero padding is refused
  with `require_minimal_length`.
- `BerCodec::max_frame_len` (default `DEFAULT_MAX_FRAME_LEN`, 1 MiB) and
  `ErrorKind::FrameLimit`: the encoded size of a record one codec call
  decodes or encodes; `BerCodec::frame_limit`.
- `BerCodec::frame_only`: a codec that only frames records (no check of
  nested objects, no frame limit) and yields the raw value bytes.

### Changed

- `BerOptions::validate` accepts `max_length_bytes` up to 126 (was 1 to
  8), and `FixedOptions::validate` accepts a BER `length_size` up to 126
  (fixed-size fields stay capped at 32). Defaults and presets are
  unchanged. The stream readers' inline header buffer grows to 131 bytes
  for BER (was 13) and 159 for fixed-size TLV (was 65).
- `FixedOptions::validate` accepts `tag_size` 0 and field sizes up to 32
  (was 1 to 8), and rejects `LengthEncoding::Ber` with
  `length_includes_header`. `FixedOptions::header_len` is the largest
  header with a BER length. Defaults are unchanged.
- Async readers and `write_ber` check the nested objects of a constructed
  value a bounded amount per poll (about 32 Ki objects) and yield between
  steps; `write_ber` finishes the check before writing anything.
- Stream readers zero new value buffer space at most 64 KiB per step, and
  async readers charge it to the per-poll budget.

### Fixed

- `cargo test --no-default-features --features alloc` builds and passes:
  the integration tests and the README `io` example gate their use of
  the `std`-only APIs (`io` readers and writers) on the `std` feature.
- `BerCodec` computes a record's encoded size with checked arithmetic: a
  header declaring a length near `u64::MAX` (possible with
  `max_length_bytes(8)` and `max_value_len(usize::MAX)`) is refused with
  `FrameLimit` instead of wrapping past the frame limit (or panicking in
  debug builds).

## [0.1.0] - unreleased

### Added

- BER-TLV (`ber`) following ISO/IEC 7816-4 §5.2 and EMV Book 3 Annex B:
  multi-byte tags, short and long definite lengths, nested constructed
  objects, optional `00`/`FF` padding, bounded depth; presets
  `BerOptions::STRICT` (default), `ISO_7816` and `EMV`.
- Zero-copy lazy parser `ber::iter` / `Tlv::children` / `Tlv::find`,
  usable without `alloc`.
- Whole-input `ber::parse` into a flat `BerTree` (pre-order, no recursion
  when building or dropping), `ber::validate`, `Node::parent`,
  `Node::tlv`, `BerTree::reencode_into`.
- `BerWriter` (linear in the output at any depth), `ber::encode`,
  `encode_into`, `encode_length` (no allocation), `encode_length_into`.
- `Tag::new`, `Tag::is_minimal`, `FromStr` / `Display` / hex formatting,
  `TryFrom<u32>`, `TryFrom<&[u8]>`, `TagBytes`; `Class::bits`.
- Fixed-size TLV (`fixed`): 1-8 byte fields, either byte order,
  `length_includes_header` (RFC 2865 §5, RFC 1661 §6), `fixed::iter`,
  `parse`, `encode`, `encode_into` (atomic), `encode_header`.
- `max_value_len` limit (default 16 MiB) in both option types, applied by
  every entry point.
- Owned `ber::Record` and `fixed::Record`, generic over the value storage.
- `io::{BerReader, FixedReader, write_ber, write_fixed}` (std): exact
  reads, bounded buffering, resumable after I/O errors.
- `tokio` and `futures_io` modules with the same names (feature `tokio`,
  `futures-io`); cancel-safe `read_record`.
- `codec::{BerCodec, FixedCodec}` for `tokio-util` (feature `tokio-util`),
  zero-copy `Bytes` values.
- `serde` feature: `Tag` (hex or bytes) and records.
- `#![no_std]` support; features `std` (default) and `alloc`.
- `Error` struct with `kind()` (`ErrorKind`) and `offset()`, I/O error
  wrapping with `source()`, conversions to and from `std::io::Error`;
  `Result` alias.
- Differential tests against `openssl asn1parse`; fuzz targets for the
  slice, stream, codec and serde paths.

- `BerOptions::allow_ff_tags` (off in `STRICT`/`ISO_7816`: ISO/IEC 7816-4
  §5.2.2.1) and `BerOptions::emv_length_limits` (on in `EMV`: Annex B2),
  `ErrorKind::InvalidTagByte`.
- Encoders check options and limits before writing and never produce
  output their decoder rejects; `write_ber` takes `&BerOptions`.
- Async reads yield after 128 reads without a record; async writers after
  128 write attempts (including `Interrupted`).
- `BerCodec::max_padding_run` (default 64 KiB, `ErrorKind::PaddingLimit`);
  codec decoding errors are sticky.

### Changed (from the pre-release API)

- `parse_ber` → `ber::parse`, `parse_fixed` → `fixed::parse`,
  `encode_fixed` → `fixed::encode`, `FixedIter` → `fixed::Iter`,
  `FixedTlv` → `fixed::Tlv` (accessor methods).
- `Error` is a struct; match on `err.kind()`, read `err.offset()`.
- `BerOptions` and `FixedOptions` are `#[non_exhaustive]`.
- `Tag::to_bytes` returns `TagBytes`; `encode_length` returns
  `LengthBytes` (the appending form is `encode_length_into`).
- Within one object the depth limit is checked before the value length.
- `EMV` preset: `max_length_bytes` 2 with the Annex B2 length limits.
- The codecs no longer reserve buffer space for declared lengths.
