//! Options chosen by the fuzzer from a flags byte and an optional first line.

use utilify_base45::{Alphabet, NonAlphabet, Options};

/// Splits `data` into options and the rest of the input.
pub fn options(data: &[u8]) -> Option<(Options, &[u8])> {
    let (&flags, rest) = data.split_first()?;
    let mut opts = Options::rfc9285();
    let mut input = rest;
    if flags & 1 != 0 {
        if let Some(nl) = rest.iter().position(|&b| b == b'\n') {
            if let Ok(symbols) = std::str::from_utf8(&rest[..nl]) {
                if let Ok(a) = Alphabet::new(symbols) {
                    opts = opts.with_alphabet(a);
                }
            }
            input = &rest[nl + 1..];
        }
    }
    if flags & 2 != 0 {
        opts = opts.with_non_alphabet(NonAlphabet::Skip);
    }
    Some((opts, input))
}
