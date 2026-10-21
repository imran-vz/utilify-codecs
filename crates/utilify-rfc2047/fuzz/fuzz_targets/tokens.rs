#![no_main]
//! Tokens cover the input exactly, in order; words are syntactically valid
//! encoded-words; decoding through the tokens by hand gives what the
//! decoder gives.
use libfuzzer_sys::fuzz_target;
use utilify_rfc2047::{
    CodePages, Context, DecodeOptions, Decoder, EncodedWord, Strictness, TokenKind, tokens, unfold,
};

fuzz_target!(|data: (u8, bool, &str)| {
    let (c, lenient, text) = data;
    let contexts = [
        Context::Unstructured,
        Context::Structured,
        Context::AddressList,
        Context::Phrase,
        Context::Literal,
    ];
    let context = contexts[usize::from(c) % contexts.len()];
    let base = if lenient {
        DecodeOptions::LENIENT.with_join_adjacent(false)
    } else {
        DecodeOptions::STRICT
    };
    let opts = base.with_context(context);
    let mut end = 0;
    let mut failed = false;
    let mut out = String::new();
    let mut prev_word = false;
    let mut space: Option<&str> = None;
    // Whether the previous token is a word (decoded or not).
    let mut after_word_token = false;
    for token in tokens(text, &opts) {
        let token = match token {
            Ok(t) => t,
            Err(_) => {
                failed = true;
                break;
            }
        };
        assert_eq!(token.offset(), end);
        assert!(!token.as_str().is_empty());
        end = token.end();
        let is_word = matches!(token.kind(), TokenKind::Word { .. });
        if matches!(token.kind(), TokenKind::Space) {
            // Only between two words.
            assert!(after_word_token);
        }
        after_word_token = is_word;
        match token.kind() {
            TokenKind::Word { word, placement } => {
                if !lenient {
                    assert_eq!(EncodedWord::parse(word.as_str()).ok(), Some(word));
                }
                let mut decoded = String::new();
                let strictness = if lenient {
                    Strictness::Lenient
                } else {
                    Strictness::Strict
                };
                match word.decode_into(&CodePages, strictness, placement, &mut decoded) {
                    Ok(()) => {
                        if let Some(sp) = space.take() {
                            if !prev_word {
                                out.push_str(&unfold_mode(sp, lenient));
                            }
                        }
                        out.push_str(&decoded);
                        prev_word = true;
                    }
                    Err(_) if lenient => {
                        if let Some(sp) = space.take() {
                            out.push_str(&unfold_mode(sp, lenient));
                        }
                        out.push_str(word.as_str());
                        prev_word = false;
                    }
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
            TokenKind::Space => space = Some(token.as_str()),
            _ => {
                out.push_str(&unfold_mode(token.as_str(), lenient));
                prev_word = false;
            }
        }
    }
    let decoded = Decoder::new(CodePages, opts).decode(text);
    if failed {
        assert!(decoded.is_err());
    } else {
        assert_eq!(end, text.len());
        assert_eq!(decoded.expect("tokens succeeded"), out);
    }
});

/// The decoder's unfolding: CRLF before WSP is removed; leniently also a
/// bare LF before WSP.
fn unfold_mode(s: &str, lenient: bool) -> String {
    if !lenient {
        return unfold(s).into_owned();
    }
    let b = s.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        let wsp = |k: usize| matches!(b.get(k), Some(b' ' | b'\t'));
        let skip = if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') && wsp(i + 2) {
            2
        } else if b[i] == b'\n' && wsp(i + 1) {
            1
        } else {
            0
        };
        if skip > 0 {
            out.push_str(&s[last..i]);
            i += skip;
            last = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&s[last..]);
    out
}
