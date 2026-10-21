# utilify-base62

Base62 encoding as big-integer radix conversion: the input bytes are read as
one big-endian unsigned integer and written in base 62 with a 62-symbol
alphabet (GMP order, inverted order, or your own). `u64` and `u128` values
encode directly, without allocation, for short identifiers. Decoding takes
arbitrary bytes, is strict by default, reports the byte position of the
first bad character or malformed UTF-8 sequence, and refuses oversized
input. `no_std` (with or without `alloc`). Built for Utilify.

## Specification

Base62 has no standards-track specification. This crate implements:

- **Positional notation** (Knuth, *The Art of Computer Programming*, Vol. 2,
  section 4.4, "Radix Conversion"): a digit string `d[0] d[1] … d[k-1]` in
  base 62 denotes `Σ d[i] · 62^(k-1-i)`; bytes are a base-256 digit string,
  most significant first.
- **Digit order** of the presets: GMP's `mpz_get_str`/`mpz_set_str` for bases
  37 to 62 use `0-9`, `A-Z`, `a-z` ([GMP manual, section 5.4 "Conversion
  Functions"](https://gmplib.org/manual/Converting-Integers)); [`Alphabet::GMP`].
  [`Alphabet::INVERTED`] (`0-9`, `a-z`, `A-Z`) is the other common order.
- **Leading zeros**, as an explicit choice ([`LeadingZeros`]):
  - `Preserve` (default): every leading zero byte is one zero symbol, the
    convention of Base58 (draft-msporny-base58-03, section 3, "The Base58
    Encoding Algorithm"), so every byte string round-trips;
  - `Integer`: pure number conversion, as most Base62 libraries do; leading
    zero bytes are dropped and zero is written as one zero symbol;
  - `FixedWidth`: `n` bytes are always `w(n) = min { w : 62^w ≥ 256^n }`
    symbols, zero-padded (20 bytes → 27 symbols, the KSUID layout); lossless,
    and with the GMP alphabet the text sorts like the bytes.

## Quick start

```rust
use utilify_base62::{Alphabet, ErrorKind, InvalidSymbols, LeadingZeros, Options};

// Strict default: GMP alphabet, leading zeros preserved.
assert_eq!(utilify_base62::encode(b"\0\0Hi"), "004oz");
assert_eq!(utilify_base62::decode("004oz")?, b"\0\0Hi");
let e = utilify_base62::decode("4o!").unwrap_err();
assert_eq!((e.kind(), e.position()), (ErrorKind::InvalidSymbol('!'), Some(2)));

// Pure integer conversion with lowercase-first digits.
let opts = Options::new()
    .with_alphabet(Alphabet::INVERTED)
    .with_leading_zeros(LeadingZeros::Integer);
assert_eq!(opts.encode(b"\0\0Hi"), "4OZ");

// Lenient decoding of bytes: foreign characters are skipped.
let lenient = opts.with_invalid_symbols(InvalidSymbols::Skip);
assert_eq!(lenient.decode(b"4OZ\r\n")?, b"Hi");

// Fixed-width, sortable identifiers.
assert_eq!(Options::FIXED_WIDTH.encode(&[0, 1]), "001");
# Ok::<(), utilify_base62::Error>(())
```

Integers, without allocation:

```rust
use utilify_base62::Options;

let id = utilify_base62::encode_u64(1_000_000);
assert_eq!(id, "4C92");
assert_eq!(utilify_base62::decode_u64("4C92")?, 1_000_000);
assert_eq!(Options::FIXED_WIDTH.encode_u64(1_000_000), "00000004C92");
assert_eq!(utilify_base62::encode_u128(u128::MAX), "7n42DGM5Tflk9n8mt7Fhc7");
# Ok::<(), utilify_base62::Error>(())
```

## API

| Input → output | Functions (free with default options, or methods of [`Options`]) |
|---|---|
| bytes → text | `encode` → `String`, `encode_into(&mut String)`, `encode_to_slice(&mut [u8])`, `encode_to_fmt(&mut impl fmt::Write)`, `display` → [`Display`] |
| text → bytes | `decode` → `Vec<u8>`, `decode_into(&mut Vec<u8>)`, `decode_to_slice(&mut [u8])` |
| integers | `encode_u64` / `encode_u128` → [`EncodedInt`] (on the stack), `decode_u64` / `decode_u128` |
| `std::io` | `encode_from_reader`, `encode_to_writer`, `decode_from_reader`, `decode_to_writer` |
| serde | `#[serde(with = "utilify_base62::serde")]`, `…::serde::option`, `…::serde::u64`, `…::serde::u128` |

Decoders accept `&str`, `&[u8]` or anything `AsRef<[u8]>`. Errors are an
[`Error`] with [`kind()`](Error::kind) ([`ErrorKind`]) and
[`position()`](Error::position) (byte offset). Radix conversion cannot
stream (each output symbol depends on all input bytes), so the I/O helpers
read the whole input, bounded by the input limit.

## Options

[`Options`] combines four independent settings; `Options::new()` is the
strict, lossless one. Presets: [`Options::DEFAULT`], [`Options::INTEGER`],
[`Options::FIXED_WIDTH`].

| Option | Default | Alternative | Relation to the definitions above |
|---|---|---|---|
| [`Alphabet`] | [`Alphabet::GMP`] | [`Alphabet::INVERTED`] or any 62 distinct characters ([`Alphabet::new`], `const` [`Alphabet::from_ascii`]) | The digit order; positional notation is the same for every alphabet. |
| [`LeadingZeros`] | `Preserve`: one zero symbol per leading zero byte | `Integer`: leading zero bytes dropped, decoding gives the minimal big-endian bytes (`00` → `[0]`); `FixedWidth`: `w(n)` symbols for `n` bytes | `Preserve` is the Base58 rule; `Integer` is plain radix conversion; `FixedWidth` pads to the width of the byte length. |
| [`InvalidSymbols`] | `Reject`: [`ErrorKind::InvalidSymbol`] with byte position | `Skip`: characters outside the alphabet (whitespace, line breaks, punctuation) are ignored | Not part of the notation: a convenience for pasted or wrapped text. |
| `max_input_len` | 64 KiB ([`DEFAULT_MAX_INPUT_LEN`]) | any size; `usize::MAX` for none | A resource limit on Base62 text, see below. |

In every mode the input to `decode` must be valid UTF-8 (RFC 3629);
otherwise decoding fails with [`ErrorKind::InvalidUtf8`] and the byte offset
of the first malformed sequence, unless an invalid symbol comes earlier.
Empty input decodes to empty output for byte strings in every mode; the
integer decoders need at least one digit. Case matters: with
[`Alphabet::GMP`], `a` is 36 and `A` is 10. Decoding errors are reported in
a fixed order: input limit, then the first bad character or UTF-8 sequence,
then length, then range.

## Limits

Byte strings are converted as one big integer (via
[`num-bigint`](https://crates.io/crates/num-bigint)), which is quadratic in
the input length: 100 KB takes tens of milliseconds. `max_input_len`
(default 64 KiB) is the longest Base62 text the options deal in. Every
decoder (bytes, integers, serde, readers) refuses longer input with
[`ErrorKind::InputTooLong`] before doing any work. The fallible encoders
(`encode_to_slice`, `encode_to_writer`, `encode_from_reader`) refuse to
produce longer text with [`ErrorKind::OutputTooLong`] before writing
anything, so the same options can always decode what they encode; the
reader helpers never read more than the limit plus one byte. `encode`,
`encode_into`, `encode_to_fmt` and `display` are not limited (you already
hold the bytes). The integer APIs work in constant space; nothing recurses.

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | `alloc`; `Read` / `Write` helpers; `From<Error> for std::io::Error` |
| `alloc` | via `std` | byte-string APIs and [`Display`] (`no_std` + `alloc`) |
| `serde` | no | the `serde` helper modules (integer helpers need no `alloc`) |

With `default-features = false` the crate is `no_std` without allocation:
[`Alphabet`], [`Options`], [`Error`] and the integer APIs.
`core::error::Error` is implemented in every configuration. No async or
codec integration is offered: with no streaming form there is nothing for
them to do beyond buffering (see `DESIGN.md`).

## Integrations

serde (`features = ["serde"]`):

```rust
# #[cfg(all(feature = "serde", feature = "alloc"))] {
#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    #[serde(with = "utilify_base62::serde::u64")]
    user: u64,
    #[serde(with = "utilify_base62::serde")]
    token: Vec<u8>,
    #[serde(with = "utilify_base62::serde::option")]
    parent: Option<[u8; 4]>,
}
# }
```

`std::io`:

```rust
use utilify_base62::Options;

let opts = Options::new().with_max_input_len(1024);
let text = opts.encode_from_reader(&b"Hello"[..])?;
let mut out = Vec::new();
opts.decode_to_writer(&text, &mut out)?;
assert_eq!(out, b"Hello");
# Ok::<(), std::io::Error>(())
```

Runnable examples: `examples/short_ids.rs`, `examples/serde_fields.rs`,
`examples/io_helpers.rs`.

## MSRV and license

Rust 1.85 for every feature combination. Licensed under MIT or Apache-2.0,
at your option.
