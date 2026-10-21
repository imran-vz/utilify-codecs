//! encode then decode returns the input, with the RFC alphabet and with a
//! custom alphabet built from the input.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_base45::{Alphabet, Options};

fuzz_target!(|data: &[u8]| {
    let e = utilify_base45::encode(data);
    assert_eq!(utilify_base45::decode(&e).ok().as_deref(), Some(data));

    // A custom alphabet: the first 45 distinct characters of the input.
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut symbols = Vec::new();
    for c in text.chars() {
        if !symbols.contains(&c) {
            symbols.push(c);
            if symbols.len() == 45 {
                break;
            }
        }
    }
    let Ok(a) = Alphabet::new(&symbols.iter().collect::<String>()) else {
        return;
    };
    let opts = Options::rfc9285().with_alphabet(a);
    let e = opts.encode(data);
    assert_eq!(
        e.chars().count(),
        utilify_base45::encoded_len(data.len()).unwrap()
    );
    assert_eq!(opts.decode(&e).ok().as_deref(), Some(data));
});
