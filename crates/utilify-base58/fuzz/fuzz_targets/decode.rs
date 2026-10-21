//! Spec decoder: no panics on arbitrary bytes, and anything accepted
//! re-encodes to the same text.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_base58::Alphabet;

fuzz_target!(|data: &[u8]| {
    for alphabet in [Alphabet::BITCOIN, Alphabet::RIPPLE, Alphabet::FLICKR] {
        if let Ok(bytes) = alphabet.decode(data) {
            assert_eq!(alphabet.encode(&bytes).as_bytes(), data);
        }
    }
    // A non-ASCII alphabet takes the per-character path. 'α'..='ω' is 25
    // characters (it includes final sigma 'ς'), so 25 + 26 + 7 = 58.
    let symbols: String = ('α'..='ω').chain('a'..='z').chain('0'..='6').collect();
    let alphabet = Alphabet::new(&symbols).expect("58 distinct symbols");
    if let Ok(bytes) = alphabet.decode(data) {
        assert_eq!(alphabet.encode(&bytes).as_bytes(), data);
    }
    // Arbitrary bytes rarely form valid multi-byte symbols, so also map each
    // byte to a symbol: every such string decodes and re-encodes to itself.
    let text: String = data
        .iter()
        .map(|&b| alphabet.symbols()[usize::from(b % 58)])
        .collect();
    let bytes = alphabet.decode(&text).expect("all symbols valid");
    assert_eq!(alphabet.encode(&bytes), text);
});
