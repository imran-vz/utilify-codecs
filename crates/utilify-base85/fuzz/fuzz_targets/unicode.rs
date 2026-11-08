#![no_main]
//! `UnicodeOptions`: decoding arbitrary text never panics, entry points
//! agree, error positions are consistent, and encode/decode round-trips.

use libfuzzer_sys::fuzz_target;
use utilify_base85::{UnicodeAlphabet, UnicodeOptions};

fuzz_target!(|data: &[u8]| {
    let emoji: UnicodeAlphabet = ('\u{1F600}'..='\u{1F654}')
        .collect::<String>()
        .parse()
        .expect("alphabet");
    let mixed: UnicodeAlphabet = ('a'..='z')
        .chain('\u{3B1}'..='\u{3C9}')
        .chain('\u{4E00}'..'\u{4E14}')
        .chain('\u{1F600}'..'\u{1F60E}')
        .collect::<String>()
        .parse()
        .expect("alphabet");
    let text = String::from_utf8_lossy(data);
    for alphabet in [emoji, mixed, UnicodeAlphabet::ASCII85] {
        for opts in [
            UnicodeOptions::new(alphabet),
            UnicodeOptions::new(alphabet).zero_group(Some('\u{2205}')).ignore_whitespace(true),
            UnicodeOptions::new(alphabet).partial(false).skip_invalid(true),
        ] {
            let owned = opts.decode(&text);
            assert_eq!(opts.decoded_len(&text), owned.as_ref().map(Vec::len).map_err(|e| *e));
            if let Err(e) = owned {
                if let (Some(b), Some(c)) = (e.position(), e.char_index()) {
                    let b = b as usize;
                    assert!(text.is_char_boundary(b));
                    assert_eq!(text[..b].chars().count() as u64, c);
                }
            }
            if let Ok(s) = opts.encode(data) {
                assert_eq!(opts.decode(&s).as_deref(), Ok(data));
            }
        }
    }
});
