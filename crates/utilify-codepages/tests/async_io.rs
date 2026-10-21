//! The tokio and futures-io adapters.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(any(feature = "tokio", feature = "futures-io"))]

const TEXT: &str = "Grüße, 日本語 ｱ 한국어 + ~ 😀\n";

#[cfg(feature = "tokio")]
mod with_tokio {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    use utilify_codepages::tokio::{DecodeReader, EncodeWriter};
    use utilify_codepages::{CodePage, Error, Options};

    use super::TEXT;

    #[tokio::test]
    async fn round_trip_every_page() {
        for cp in CodePage::all() {
            let want = cp.encode(TEXT, &Options::REPLACE).unwrap().into_owned();
            let mut w = EncodeWriter::with_capacity(16, Vec::new(), cp.encoder(Options::REPLACE));
            for chunk in TEXT.as_bytes().chunks(3) {
                w.write_all(chunk).await.unwrap();
            }
            w.shutdown().await.unwrap();
            let bytes = w.into_inner();
            assert_eq!(bytes, want, "{cp}");
            let mut text = String::new();
            DecodeReader::with_capacity(16, &bytes[..], cp.decoder(Options::STRICT))
                .read_to_string(&mut text)
                .await
                .unwrap();
            assert_eq!(text, cp.decode(&bytes, &Options::STRICT).unwrap(), "{cp}");
        }
    }

    #[tokio::test]
    async fn errors_and_lines() {
        let cp = CodePage::new(65001).unwrap();
        let mut r = DecodeReader::new(&b"ok\xFF"[..], cp.decoder(Options::STRICT));
        let mut text = String::new();
        let e = r.read_to_string(&mut text).await.unwrap_err();
        assert!(
            e.get_ref()
                .and_then(|i| i.downcast_ref::<Error>())
                .is_some()
        );
        let r = DecodeReader::new(&b"a\nb"[..], cp.decoder(Options::STRICT));
        let mut lines = r.lines();
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("a"));
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("b"));
        assert_eq!(lines.next_line().await.unwrap(), None);
    }
}

#[cfg(feature = "futures-io")]
mod with_futures {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use futures_util::io::{AsyncReadExt, AsyncWriteExt, Cursor};
    use utilify_codepages::futures_io::{DecodeReader, EncodeWriter};
    use utilify_codepages::{CodePage, Options};

    use super::TEXT;

    fn block_on<F: Future>(f: F) -> F::Output {
        let mut f = pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    #[test]
    fn round_trip_every_page() {
        for cp in CodePage::all() {
            let want = cp.encode(TEXT, &Options::REPLACE).unwrap().into_owned();
            let bytes = block_on(async {
                let mut w = EncodeWriter::with_capacity(
                    16,
                    Cursor::new(Vec::new()),
                    cp.encoder(Options::REPLACE),
                );
                for chunk in TEXT.as_bytes().chunks(5) {
                    w.write_all(chunk).await.unwrap();
                }
                w.close().await.unwrap();
                w.into_inner().into_inner()
            });
            assert_eq!(bytes, want, "{cp}");
            let text = block_on(async {
                let mut text = String::new();
                DecodeReader::with_capacity(16, &bytes[..], cp.decoder(Options::STRICT))
                    .read_to_string(&mut text)
                    .await
                    .unwrap();
                text
            });
            assert_eq!(text, cp.decode(&bytes, &Options::STRICT).unwrap(), "{cp}");
        }
    }
}
