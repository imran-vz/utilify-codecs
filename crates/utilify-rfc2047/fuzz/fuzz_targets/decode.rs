#![no_main]
//! Decoding arbitrary bytes never panics, in every context; lenient
//! decoding never fails and agrees with a strict success that decoded every
//! word-shaped candidate; the String, fmt::Write and Cow entry points
//! agree.
use libfuzzer_sys::fuzz_target;
use utilify_rfc2047::{
    CodePages, Context, DecodeOptions, Decoder, EncodedWord, Strictness, TokenKind, decode_with,
    tokens, unfold,
};

/// What lenient decoding must give for a text strict decoding accepted:
/// the words strict decoding recognised, each decoded with the lenient
/// charset rules (the Windows code pages for the registered CJK charsets,
/// so the characters may differ), the white space between them dropped,
/// the text between them unfolded.
fn lenient_of_strict(text: &str, strict: &DecodeOptions) -> Option<String> {
    let mut out = String::new();
    for token in tokens(text, strict) {
        let token = token.ok()?;
        match token.kind() {
            TokenKind::Word { word, placement } => word
                .decode_into(&CodePages, Strictness::Lenient, placement, &mut out)
                .ok()?,
            TokenKind::Space => {}
            _ => out.push_str(&unfold(token.as_str())),
        }
    }
    Some(out)
}

fuzz_target!(|data: &[u8]| {
    for context in [
        Context::Unstructured,
        Context::Structured,
        Context::AddressList,
        Context::Phrase,
        Context::Literal,
    ] {
        let strict_opts = DecodeOptions::STRICT.with_context(context);
        let strict = decode_with(data, &strict_opts);
        // Each word on its own, like strict decoding.
        let lenient_opts = DecodeOptions::LENIENT
            .with_context(context)
            .with_join_adjacent(false);
        let lenient = decode_with(data, &lenient_opts).expect("lenient decoding never fails");
        let joined = decode_with(data, &DecodeOptions::LENIENT.with_context(context));
        assert!(joined.is_ok(), "joined lenient decoding never fails");
        if let Ok(s) = &strict {
            // Without line breaks, when strict decoding left nothing
            // word-shaped undecoded, lenient decoding recognises the same
            // words.
            if !data.contains(&b'\n') && !data.contains(&b'\r') && !s.contains("=?") {
                let text = std::str::from_utf8(data).expect("strict input is UTF-8");
                assert_eq!(
                    lenient_of_strict(text, &strict_opts).as_deref(),
                    Some(&*lenient)
                );
            }
        }
        // decode_into and decode_to_fmt agree with decode.
        for opts in [strict_opts, lenient_opts] {
            let decoder = Decoder::new(CodePages, opts);
            let cow = decoder.decode(data);
            let mut into = String::from("#");
            let r = decoder.decode_into(data, &mut into);
            let mut fmt = String::new();
            let f = decoder.decode_to_fmt(data, &mut fmt);
            match cow {
                Ok(text) => {
                    assert!(r.is_ok() && f.is_ok());
                    assert_eq!(&into[1..], &*text);
                    assert_eq!(fmt, &*text);
                }
                Err(e) => {
                    assert_eq!(r, Err(e.clone()));
                    assert_eq!(into, "#");
                    assert_eq!(f, Err(e));
                }
            }
        }
    }
    if let Ok(s) = std::str::from_utf8(data) {
        if let Ok(w) = EncodedWord::parse(s) {
            let _ = w.decode();
        }
    }
});
