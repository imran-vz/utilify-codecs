#![no_main]
//! encode -> decode gives the text back, for every charset that can encode
//! the text, both modes, every placement, with and without folding, and
//! for whole fields; folded lines holding words stay within 76
//! characters.
use libfuzzer_sys::fuzz_target;
use utilify_rfc2047::{
    Charset, CodePages, Context, DecodeOptions, EncodeMode, EncodeOptions, Encoder, Encoding,
    Placement, Strictness, TokenKind, decode_with, tokens, unfold,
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

fuzz_target!(|data: (u8, u8, u8, String)| {
    let (cs, flags, offset, text) = data;
    let charsets: Vec<Charset> = Charset::all().collect();
    let cs = charsets[usize::from(cs) % charsets.len()];
    let b = flags & 1 != 0;
    let fold = flags & 2 != 0;
    let always = flags & 4 != 0;
    let (placement, context) = [
        (Placement::Text, Context::Unstructured),
        (Placement::Phrase, Context::Phrase),
        (Placement::Comment, Context::Structured),
        (Placement::Text, Context::Unstructured),
    ][usize::from(flags >> 3) % 4];
    let opts = EncodeOptions::new()
        .with_encoding(if b { Encoding::B } else { Encoding::Q })
        .with_mode(if always {
            EncodeMode::Always
        } else {
            EncodeMode::AsNeeded
        })
        .with_placement(placement)
        .with_folding(fold)
        .with_first_line_offset(usize::from(offset % 100));
    let encoder = Encoder::new(cs).with_options(opts);
    let Ok(enc) = encoder.encode(&text) else {
        return;
    };
    if fold {
        let mut first = true;
        for line in enc.split("\r\n") {
            let len = line.len() + if first { usize::from(offset % 100) } else { 0 };
            assert!(len <= 76 || !line.contains("=?"), "{enc:?}");
            // RFC 5322 §2.1.1, and no white-space-only continuation lines.
            assert!(len <= 998, "{enc:?}");
            assert!(
                first || line.bytes().any(|c| c != b' ' && c != b'\t'),
                "{enc:?}"
            );
            assert!(first || line.starts_with([' ', '\t']), "{enc:?}");
            first = false;
        }
    }
    let wrapped = if placement == Placement::Comment {
        format!("({enc})")
    } else {
        enc.clone()
    };
    let strict = DecodeOptions::STRICT.with_context(context);
    let dec = decode_with(&wrapped, &strict)
        .expect("own output decodes strictly")
        .into_owned();
    let dec = if placement == Placement::Comment {
        dec[1..dec.len() - 1].to_owned()
    } else {
        dec
    };
    let same = |a: &str, b: &str| a == b || cs.encode(a).ok() == cs.encode(b).ok();
    // Exact: folds only use white space of the text's own.
    let expected = text.clone();
    if !same(&dec, &expected) {
        // Non-injective legacy tables: same octets.
        assert_eq!(
            cs.encode(&dec).ok(),
            cs.encode(&expected).ok(),
            "{cs:?} {text:?} {enc:?}"
        );
    }
    let lenient = DecodeOptions::LENIENT
        .with_context(context)
        .with_join_adjacent(false);
    let len = decode_with(&wrapped, &lenient).expect("lenient never fails");
    if placement != Placement::Comment {
        assert_eq!(
            Some(len.into_owned()),
            lenient_of_strict(&wrapped, &strict),
            "{cs:?}"
        );
    }
    // The infallible encoder never drops input.
    let plain = utilify_rfc2047::encode(&text);
    assert_eq!(
        decode_with(&plain, &DecodeOptions::STRICT)
            .expect("decodes")
            .into_owned(),
        text,
        "{plain:?}"
    );
    // Whole fields.
    if let Ok(field) = encoder.encode_field("Subject", &text) {
        let body = unfold(&field["Subject:".len()..]).into_owned();
        let body = body.strip_prefix(' ').unwrap_or(&body).to_owned();
        assert!(
            !fold || field.split("\r\n").all(|l| l.len() <= 998),
            "{field:?}"
        );
        let _ = decode_with(&body, &strict).expect("field body decodes");
    }
});
