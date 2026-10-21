//! Property tests: round trips and "never panics".
#![cfg(feature = "codepages")]
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use proptest::prelude::*;
use utilify_rfc2047::{
    Charset, Context, DecodeOptions, EncodeMode, EncodeOptions, Encoder, Encoding, Placement,
    decode, decode_with, encode, encode_with, tokens, unfold,
};

fn charsets() -> impl Strategy<Value = Charset> {
    let all: Vec<Charset> = Charset::all().collect();
    proptest::sample::select(all)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn utf8_round_trip(text in "\\PC*", b in any::<bool>(), fold in any::<bool>(), always in any::<bool>(), lang in proptest::option::of("[a-z]{1,8}(-[A-Z0-9]{1,8})?")) {
        let mut opts = EncodeOptions::new()
            .with_encoding(if b { Encoding::B } else { Encoding::Q })
            .with_mode(if always { EncodeMode::Always } else { EncodeMode::AsNeeded })
            .with_folding(fold);
        if let Some(l) = lang {
            opts = opts.with_language(l);
        }
        let enc = encode_with(&text, &opts).unwrap();
        prop_assert_eq!(decode(enc.as_bytes()).unwrap(), text.clone());
        // Always-encoded words are valid in a phrase too (§5 (3)).
        if always {
            let phrase = DecodeOptions::STRICT.with_context(Context::Phrase);
            prop_assert_eq!(decode_with(enc.as_bytes(), &phrase).unwrap(), text.clone());
        }
        // Folded output keeps every line within 76 characters (§2).
        if fold {
            prop_assert!(enc.split("\r\n").all(|line| line.len() <= 76), "{}", enc);
        }
        prop_assert_eq!(decode_with(enc.as_bytes(), &DecodeOptions::LENIENT).unwrap(), text);
    }

    /// Encoding as needed in each placement decodes back in the matching
    /// context, and folding only inserts CRLF before white space or
    /// between words (unfolding the literal parts gives them back).
    #[test]
    fn as_needed_placements(text in "[ a-zA-Z0-9.,:;()<>@\"\\\\=?_é€\t-]{0,120}", p in 0usize..3, offset in 0usize..30) {
        let (placement, context) = [
            (Placement::Text, Context::Unstructured),
            (Placement::Phrase, Context::Phrase),
            (Placement::Comment, Context::Structured),
        ][p];
        let opts = EncodeOptions::new().with_placement(placement).with_first_line_offset(offset);
        let enc = match encode_with(&text, &opts) {
            Ok(enc) => enc,
            Err(e) => {
                // Only without white space of the text's own to fold at.
                prop_assert_eq!(e.kind(), utilify_rfc2047::ErrorKind::NoRoom);
                prop_assert!(!text.starts_with([' ', '\t']) || text.chars().count() == 1, "{:?}", text);
                return Ok(());
            }
        };
        let mut lines = enc.split("\r\n");
        let first = lines.next().unwrap();
        // RFC 2047 §2: lines holding encoded-words are at most 76
        // characters; folding inserts CRLF only before white space.
        prop_assert!(offset + first.len() <= 76 || !first.contains("=?"), "{:?}", enc);
        prop_assert!(lines.all(|l| (l.len() <= 76 || !l.contains("=?")) && l.starts_with([' ', '\t'])), "{:?}", enc);
        let decoded = match placement {
            Placement::Comment => {
                let wrapped = format!("({enc})");
                let d = decode_with(&wrapped, &DecodeOptions::STRICT.with_context(context)).unwrap().into_owned();
                d[1..d.len() - 1].to_owned()
            }
            _ => decode_with(&enc, &DecodeOptions::STRICT.with_context(context)).unwrap().into_owned(),
        };
        prop_assert_eq!(decoded, text);
    }

    /// Long literal runs with white space around them: every line within
    /// 998 characters (RFC 5322 §2.1.1), none made only of white space.
    #[test]
    fn long_runs_fit(pre in "[ é]{0,3}", n in 950usize..1000, spaces in 0usize..40, offset in 0usize..30) {
        let text = format!("{pre}{}{}", "x".repeat(n), " ".repeat(spaces));
        let enc = match encode_with(&text, &EncodeOptions::new().with_first_line_offset(offset)) {
            Ok(enc) => enc,
            Err(e) => {
                // Only without white space of the text's own to fold at.
                prop_assert_eq!(e.kind(), utilify_rfc2047::ErrorKind::NoRoom);
                prop_assert!(!text.starts_with(' ') || text == " ", "{:?}", text);
                return Ok(());
            }
        };
        for (k, line) in enc.split("\r\n").enumerate() {
            let len = line.len() + if k == 0 { offset } else { 0 };
            prop_assert!(len <= 998 || (k == 0 && line.is_empty()), "{} in {:?}", len, enc);
            prop_assert!(k == 0 || line.bytes().any(|c| c != b' '), "{:?}", enc);
        }
        prop_assert_eq!(decode(&enc).unwrap().into_owned(), text);
    }

    /// `encode_field` keeps every line within 76 characters.
    #[test]
    fn encode_field_lines(name in "[A-Za-z][A-Za-z0-9-]{0,30}", text in "\\PC{0,200}") {
        let field = Encoder::new(utilify_rfc2047::BasicCharset::Utf8).encode_field(&name, &text).unwrap();
        let prefix = format!("{name}:");
        prop_assert!(field.starts_with(&prefix));
        let body = unfold(&field[prefix.len()..]).into_owned();
        // One space separates the colon from the body.
        let body = body.strip_prefix(' ').unwrap_or(&body);
        let decoded = decode(body).unwrap().into_owned();
        prop_assert_eq!(decoded, text.clone());
        for line in field.split("\r\n") {
            prop_assert!(line.len() <= 76 || !line.contains("=?"), "{:?}", field);
        }
    }

    /// The tokens of any input cover it exactly.
    #[test]
    fn tokens_cover_input(input in "[ a=?QB_\\-\"()<>,:;@\r\n\t]{0,60}", c in 0usize..4, lenient in any::<bool>()) {
        let context = [Context::Unstructured, Context::Structured, Context::AddressList, Context::Phrase][c];
        let base = if lenient { DecodeOptions::LENIENT } else { DecodeOptions::STRICT };
        let opts = base.with_context(context);
        let mut joined = String::new();
        let mut end = 0;
        for token in tokens(&input, &opts) {
            let Ok(token) = token else { break };
            prop_assert_eq!(token.offset(), end);
            end = token.end();
            joined.push_str(token.as_str());
        }
        if decode_with(&input, &opts).is_ok() {
            prop_assert_eq!(joined, input);
        }
    }

    /// With a field name before the first word, every line still fits in
    /// 76 characters (RFC 2047 §2).
    #[test]
    fn first_line_offset(text in "\\PC{0,200}", offset in 0usize..90, b in any::<bool>()) {
        let opts = EncodeOptions::new()
            .with_encoding(if b { Encoding::B } else { Encoding::Q })
            .with_first_line_offset(offset);
        let enc = match encode_with(&text, &opts) {
            Ok(enc) => enc,
            Err(e) => {
                // Only without white space of the text's own to fold at.
                prop_assert_eq!(e.kind(), utilify_rfc2047::ErrorKind::NoRoom);
                prop_assert!(!text.starts_with([' ', '\t']) || text.chars().count() == 1, "{:?}", text);
                return Ok(());
            }
        };
        let mut lines = enc.split("\r\n");
        let first = lines.next().unwrap();
        // Lines holding encoded-words (RFC 2047 §2); "\\PC" runs without
        // white space are never long enough to stand literally past 76.
        prop_assert!(!first.contains("=?") || offset + first.len() <= 76, "{}", enc);
        prop_assert!(lines.all(|line| line.len() <= 76 || !line.contains("=?")), "{}", enc);
        // Exact: folds only use white space of the text's own.
        prop_assert_eq!(decode(&enc).unwrap().into_owned(), text);
    }

    #[test]
    fn any_text_round_trip(text in any::<String>()) {
        prop_assert_eq!(decode(&encode(&text)).unwrap().into_owned(), text);
    }

    /// Every charset: text made of characters it can encode round-trips.
    #[test]
    fn charset_round_trip(cs in charsets(), chars in proptest::collection::vec(any::<char>(), 0..40), b in any::<bool>()) {
        let text: String = chars.into_iter().filter(|c| cs.encode(&c.to_string()).is_ok()).collect();
        let opts = EncodeOptions::new().with_encoding(if b { Encoding::B } else { Encoding::Q });
        // Characters fine alone can fail in sequence for stateful pages.
        if let Ok(enc) = Encoder::new(cs).with_options(opts).encode(&text) {
            let dec = decode(enc.as_bytes()).unwrap();
            // Some legacy tables map several characters to one octet
            // sequence (encoding is not injective); then the decoded text
            // must re-encode to the same octets.
            if dec != text {
                prop_assert_eq!(cs.encode(&dec).unwrap(), cs.encode(&text).unwrap());
            }
        }
    }

    /// Stateful charsets: whatever encodes, ends in ASCII and decodes
    /// strictly with `Charset::decode`.
    #[test]
    fn stateful_encoders_end_in_ascii(k in 0usize..6, text in "[a-z~+¥あ가中é\\-]{0,20}") {
        let name = ["ISO-2022-JP", "CP50220", "ISO-2022-KR", "HZ-GB-2312", "UTF-7", "UNICODE-1-1-UTF-7"][k];
        let cs = Charset::from_name(name).unwrap();
        if let Ok(bytes) = cs.encode(&text) {
            let decoded = cs.decode(&bytes).unwrap();
            if decoded != text {
                prop_assert_eq!(cs.encode(&decoded).unwrap(), bytes);
            }
        }
    }

    /// Text interleaved with encoded-words: the words decode, the text stays.
    #[test]
    fn mixed_text(parts in proptest::collection::vec(("[a-zA-Z0-9 ,.:<>@]{0,10}", "\\PC{0,20}"), 0..6)) {
        let mut header = String::new();
        let mut expected = String::new();
        for (plain, word) in &parts {
            let plain = plain.trim();
            if !plain.is_empty() {
                header.push_str(plain);
                header.push(' ');
                expected.push_str(plain);
                expected.push(' ');
            }
            let enc = encode_with(word, &EncodeOptions::new().with_mode(EncodeMode::Always)).unwrap();
            if !enc.is_empty() {
                header.push_str(&enc);
                header.push(' ');
                expected.push_str(word);
                expected.push(' ');
            }
        }
        // Adjacent words lose the space between them.
        let got = decode(header.as_bytes()).unwrap();
        prop_assert_eq!(got.replace(' ', ""), expected.replace(' ', ""));
    }

    #[test]
    fn never_panics(input in proptest::collection::vec(any::<u8>(), 0..200)) {
        let _ = decode(&input);
        let _ = decode_with(&input, &DecodeOptions::LENIENT);
        for context in [Context::Structured, Context::AddressList, Context::Phrase] {
            let _ = decode_with(&input, &DecodeOptions::STRICT.with_context(context));
            prop_assert!(decode_with(&input, &DecodeOptions::LENIENT.with_context(context)).is_ok());
        }
    }

    #[test]
    fn never_panics_word_shaped(
        cs in "[A-Za-z0-9_*.-]{0,12}", enc in "[BQbqX]{0,2}", text in "[A-Za-z0-9+/=_?. \\-]{0,30}",
        pre in "[ (a\"]{0,2}", post in "[ )a=?]{0,2}",
    ) {
        let input = format!("{pre}=?{cs}?{enc}?{text}?={post}");
        let _ = decode(input.as_bytes());
        prop_assert!(decode_with(input.as_bytes(), &DecodeOptions::LENIENT).is_ok());
        let _ = utilify_rfc2047::EncodedWord::parse(&input);
    }

    #[test]
    fn lenient_keeps_plain_text(text in "[ -~]{0,80}") {
        // Without "=?" there is nothing to decode.
        prop_assume!(!text.contains("=?"));
        prop_assert_eq!(decode_with(text.as_bytes(), &DecodeOptions::LENIENT).unwrap(), text.clone());
        prop_assert_eq!(decode(&text).unwrap().into_owned(), text);
    }
}
