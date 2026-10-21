//! Regression tests for the library review: buffers unchanged on error,
//! UTF-7 rejection units, encoder flush, the I/O trait contracts, serde in
//! compact formats, cooperative async.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use std::io::{self, Write};

use utilify_codepages::{CodePage, EncodeWriter, Error, OnError, Options};

fn cp(n: u32) -> CodePage {
    CodePage::new(n).unwrap()
}

#[test]
fn errors_leave_caller_buffers_unchanged() {
    let mut s = String::from("before");
    assert!(
        cp(65001)
            .decode_into(b"ok\xFF", &mut s, &Options::STRICT)
            .is_err()
    );
    assert_eq!(s, "before");
    let mut v = b"before".to_vec();
    assert!(
        cp(20127)
            .encode_into("ok\u{e9}", &mut v, &Options::STRICT)
            .is_err()
    );
    assert_eq!(v, b"before");
    // Streaming: the failing call leaves the output as it found it; earlier
    // calls' text stays.
    let mut d = cp(65001).decoder(Options::STRICT);
    let mut out = String::new();
    d.decode_to_string(b"one ", &mut out, false).unwrap();
    assert!(d.decode_to_string(b"two\xFF", &mut out, false).is_err());
    assert_eq!(out, "one ");
}

/// UTF-7: each rejection unit is bounded (the base64 characters carrying an
/// unpaired surrogate, or the leftover padding bits); strict reports the
/// first, replacement writes one U+FFFD per unit, in place.
#[test]
fn utf7_rejection_units() {
    let utf7 = cp(65000);
    let lossy = Options::REPLACE;
    // "+AEEB-": U+0041, then 8 leftover bits ("EB", offsets 3-4).
    assert_eq!(
        utf7.decode(b"+AEEB-", &Options::STRICT),
        Err(Error::Undecodable {
            code_page: 65000,
            position: 3,
            length: 2
        })
    );
    assert_eq!(utf7.decode(b"+AEEB-", &lossy).unwrap(), "A\u{FFFD}");
    // Non-zero padding bits in the last character: that character.
    assert_eq!(
        utf7.decode(b"+AOl-", &Options::STRICT),
        Err(Error::Undecodable {
            code_page: 65000,
            position: 3,
            length: 1
        })
    );
    // "+AEHYAA-": U+0041, then U+D800 unpaired (bits 16-31, carried by
    // "HYAA", offsets 3-6), then zero padding: one error for the surrogate.
    assert_eq!(utf7.decode(b"+AEHYAA-", &lossy).unwrap(), "A\u{FFFD}");
    assert_eq!(
        utf7.decode(b"+AEHYAA-", &Options::STRICT),
        Err(Error::Undecodable {
            code_page: 65000,
            position: 3,
            length: 4
        })
    );
    // A lone low surrogate in the middle; the next unit decodes on its own.
    assert_eq!(
        utf7.decode(b"+3ABBAA-", &lossy).unwrap(),
        "\u{FFFD}\u{4100}"
    );
    // "+" with no base64 character after it: the "+".
    assert_eq!(utf7.decode(b"a+!", &lossy).unwrap(), "a\u{FFFD}!");
    assert_eq!(
        utf7.decode(b"a+!", &Options::STRICT),
        Err(Error::Undecodable {
            code_page: 65000,
            position: 1,
            length: 1
        })
    );
    // Every rejection unit is at most 4 bytes, except "+" runs with no code
    // unit, which are the "+" and its base64 characters.
    for bytes in [&b"+2D3eAA-+2D0-+AOl-+3AA-"[..], b"+AEHYANgA-", b"+AAAA+"] {
        let mut d = utf7.decoder(Options::STRICT);
        let mut out = String::new();
        if let Err(Error::Undecodable { length, .. }) = d.decode_to_string(bytes, &mut out, true) {
            assert!(length <= 4, "{bytes:?}");
        }
    }
}

/// `Encoder::flush` writes what the encoder holds back while keeping the
/// shift state: the output so far decodes to the text so far, and the rest
/// of the stream still decodes.
#[test]
fn encoder_flush_emits_held_characters() {
    let text = "hello 한 अक्ष ☺ ~中 日本";
    for page in CodePage::all() {
        let opts = Options::REPLACE;
        let mut e = page.encoder(opts);
        let mut out = Vec::new();
        let mut decoded_prefixes = Vec::new();
        for (k, ch) in text.char_indices() {
            let s = &text[k..k + ch.len_utf8()];
            e.encode_to_vec(s, &mut out, false).unwrap();
            e.flush(&mut out).unwrap();
            let so_far = page
                .decode(&out, &Options::REPLACE.with_accept_unterminated(true))
                .unwrap()
                .into_owned();
            decoded_prefixes.push(so_far);
        }
        e.encode_to_vec("", &mut out, true).unwrap();
        let all = page.decode(&out, &Options::STRICT).unwrap();
        let want = page
            .decode(&page.encode(text, &opts).unwrap(), &Options::STRICT)
            .unwrap()
            .into_owned();
        assert_eq!(all, want, "{page}");
        // Each prefix of the output decodes to a prefix of the final text.
        for p in &decoded_prefixes {
            assert!(
                want.starts_with(p.as_str()),
                "{page}: {p:?} not a prefix of {want:?}"
            );
        }
        // After the last flush, everything written so far decodes to it all.
        assert_eq!(decoded_prefixes.last().unwrap(), &want, "{page}");
    }
}

#[test]
fn writer_flush_pushes_held_text() {
    for (n, text) in [(50225, "hello"), (57002, "अ"), (65000, "a\u{263A}")] {
        let mut w = EncodeWriter::new(Vec::new(), cp(n).encoder(Options::STRICT));
        w.write_all(text.as_bytes()).unwrap();
        w.flush().unwrap();
        let written = w.get_ref().clone();
        assert!(!written.is_empty(), "{n}");
        assert_eq!(
            cp(n).decode(&written, &Options::STRICT).unwrap(),
            text,
            "{n}"
        );
    }
}

/// A failing `write` accepts none of its bytes: good text before the bad
/// character is accepted and the error comes with the next call.
#[test]
fn write_contract() {
    let mut w = EncodeWriter::new(Vec::new(), cp(20127).encoder(Options::STRICT));
    assert_eq!(w.write("a\u{e9}".as_bytes()).unwrap(), 1);
    let e = w.write("\u{e9}".as_bytes()).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    // Nothing of the failed call was taken; the writer keeps working.
    w.write_all(b"b").unwrap();
    assert_eq!(w.finish().unwrap(), b"ab");
    // Invalid UTF-8 after good text.
    let mut w = EncodeWriter::new(Vec::new(), cp(20127).encoder(Options::STRICT));
    assert_eq!(w.write(b"ab\xFF").unwrap(), 2);
    assert!(w.write(b"\xFF").is_err());
    // A carried partial character completed by the call, then a bad one.
    let mut w = EncodeWriter::new(Vec::new(), cp(28591).encoder(Options::STRICT));
    assert_eq!(w.write(b"\xC3").unwrap(), 1);
    assert_eq!(
        w.write("\u{A9}\u{20AC}".as_bytes()[1..].as_ref()).unwrap(),
        1
    );
    assert!(w.write("\u{20AC}".as_bytes()).is_err());
    assert_eq!(w.finish().unwrap(), b"\xE9");
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn async_finalisation_is_sticky() {
    use tokio::io::AsyncWriteExt;
    use utilify_codepages::tokio::EncodeWriter;

    let mut w = EncodeWriter::new(Vec::new(), cp(65001).encoder(Options::STRICT));
    w.write_all(b"abc\xC3").await.unwrap();
    let e1 = w.shutdown().await.unwrap_err();
    let e2 = w.shutdown().await.unwrap_err();
    assert_eq!(e1.kind(), io::ErrorKind::InvalidData);
    assert_eq!(e2.kind(), e1.kind());
    assert!(
        w.write_all(b"x").await.is_err(),
        "writes after finishing began"
    );
    // Flushing writes held-back characters.
    let mut w = EncodeWriter::new(Vec::new(), cp(57002).encoder(Options::STRICT));
    w.write_all("अ".as_bytes()).await.unwrap();
    w.flush().await.unwrap();
    assert!(!w.get_ref().is_empty());
}

/// Input that decodes to nothing (HZ line continuations) does not keep an
/// async reader busy: `poll_fill_buf` yields after a bounded number of reads,
/// waking the task.
#[cfg(feature = "futures-io")]
#[test]
fn async_reader_is_cooperative() {
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake, Waker};

    use futures_io::AsyncBufRead;
    use utilify_codepages::futures_io::DecodeReader;

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let input = b"~\n".repeat(100_000);
    let mut r = DecodeReader::with_capacity(16, &input[..], cp(52936).decoder(Options::STRICT));
    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let mut pendings = 0;
    loop {
        match Pin::new(&mut r).poll_fill_buf(&mut cx) {
            Poll::Pending => pendings += 1,
            Poll::Ready(Ok(b)) => {
                assert!(b.is_empty());
                break;
            }
            Poll::Ready(Err(e)) => panic!("{e}"),
        }
    }
    assert!(pendings > 100);
    assert_eq!(count.0.load(Ordering::SeqCst), pendings);
}

/// `CodePage` round-trips through a compact (not self-describing) format.
#[cfg(feature = "serde")]
#[test]
fn serde_compact_formats() {
    use serde::Deserialize;
    use serde::de::{self, Deserializer, Visitor};

    /// A compact deserializer holding one u16 (like bincode: no
    /// `deserialize_any`).
    struct Compact(u16);
    impl<'de> Deserializer<'de> for Compact {
        type Error = de::value::Error;
        fn is_human_readable(&self) -> bool {
            false
        }
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("deserialize_any not supported"))
        }
        fn deserialize_u16<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            v.visit_u16(self.0)
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u32 u64 u128 f32 f64 char str string bytes
            byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct
            map struct enum identifier ignored_any
        }
    }
    assert_eq!(CodePage::deserialize(Compact(1252)).unwrap().number(), 1252);
    assert!(CodePage::deserialize(Compact(7)).is_err());
}

#[test]
fn iso_2022_jp_minus_sign_is_unencodable() {
    #[cfg(feature = "cjk")]
    for n in [50220, 50221, 50222] {
        assert!(cp(n).encode("\u{2212}", &Options::STRICT).is_err(), "{n}");
        let refs = Options::new().with_on_error(OnError::CharRef);
        assert_eq!(
            &*cp(n).encode("\u{2212}", &refs).unwrap(),
            b"&#8722;",
            "{n}"
        );
    }
}
