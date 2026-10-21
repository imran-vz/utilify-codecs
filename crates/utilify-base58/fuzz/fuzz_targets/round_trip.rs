//! decode(encode(x)) == x for every preset alphabet.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_base58::Alphabet;

fuzz_target!(|data: &[u8]| {
    for alphabet in [Alphabet::BITCOIN, Alphabet::RIPPLE, Alphabet::FLICKR] {
        let text = alphabet.encode(data);
        assert_eq!(alphabet.decode(&text).as_deref(), Ok(data));
    }
});
