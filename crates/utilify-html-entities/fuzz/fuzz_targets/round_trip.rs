//! encode then decode gives the input back, for every escape set and option.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_html_entities::{
    DecodeOptions, EncodeOptions, EscapeSet, Names, Numeric, decode, decode_with, encode_with,
};

fn awkward(c: char) -> bool {
    let u = u32::from(c);
    u == 0
        || u == 0x0D
        || (u < 0x20 && !matches!(u, 0x09 | 0x0A | 0x0C))
        || (0x7F..=0x9F).contains(&u)
        || (0xFDD0..=0xFDEF).contains(&u)
        || (u & 0xFFFE) == 0xFFFE
}

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let Some((&mask, rest)) = rest.split_first() else {
        return;
    };
    let Ok(s) = std::str::from_utf8(rest) else {
        return;
    };
    let sets = [
        EscapeSet::MINIMAL,
        EscapeSet::ASCII_ONLY,
        EscapeSet::ALL,
        EscapeSet::SERIALIZE_TEXT,
        EscapeSet::SERIALIZE_ATTRIBUTE,
        EscapeSet::UNQUOTED_ATTRIBUTE,
        // A custom set from the second byte: every ASCII byte whose low
        // bits match, plus `&`.
        (0u8..128)
            .filter(|b| b & 0x0F == mask & 0x0F)
            .fold(EscapeSet::NONE.with_ascii(b'&'), |s, b| s.with_ascii(b))
            .with_non_ascii(mask & 0x10 != 0)
            .with_nbsp(mask & 0x20 != 0),
    ];
    let escape = sets[usize::from(sel % 7)];
    let names = [Names::None, Names::Basic, Names::All][usize::from((sel / 7) % 3)];
    let o = EncodeOptions::DEFAULT
        .escape(escape)
        .names(names)
        .numeric(if sel & 0x20 != 0 {
            Numeric::Hex
        } else {
            Numeric::Decimal
        })
        .hex_uppercase(sel & 0x80 != 0)
        .hex_min_digits(if sel & 0x40 != 0 { mask } else { 1 });
    let clean: String = s
        .chars()
        .filter(|&c| !(escape.contains(c) && awkward(c)))
        .filter(|&c| c != '&' || escape.contains('&'))
        .collect();
    // Any input, any options: the output is never rejected by the decoder.
    let raw = encode_with(s, &o);
    assert!(decode(&raw).is_ok(), "{raw:?}");
    let e = encode_with(&clean, &o);
    assert_eq!(decode(&e).as_deref(), Ok(clean.as_str()));
    assert_eq!(
        decode_with(&e, &DecodeOptions::STRICT.attribute()).as_deref(),
        Ok(clean.as_str())
    );
});
