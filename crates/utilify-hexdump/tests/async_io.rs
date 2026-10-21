//! The tokio and futures-io adapters give the same results as the `std::io`
//! ones, over inner readers and writers that return `Pending` every other
//! call and move a few bytes at a time.
#![cfg(all(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::io;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, Waker};

use utilify_hexdump::hex::{self, Delimiter, EncodeOptions};
use utilify_hexdump::{Error, ErrorKind, Layout, ParseOptions, Radix, Squeeze};

/// Returns `Pending` (after waking) on every other poll, and moves at most
/// `step` bytes per call.
struct Stutter<T> {
    inner: T,
    step: usize,
    flip: bool,
}

impl<T> Stutter<T> {
    fn new(inner: T, step: usize) -> Self {
        Stutter {
            inner,
            step,
            flip: false,
        }
    }
    fn pause(&mut self, cx: &mut Context<'_>) -> bool {
        self.flip = !self.flip;
        if self.flip {
            cx.waker().wake_by_ref();
        }
        self.flip
    }
}

/// A `&[u8]` reader (both runtimes' `AsyncBufRead`).
struct Bytes<'a>(&'a [u8]);

impl tokio::io::AsyncRead for Stutter<Bytes<'_>> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        unreachable!("the adapters use poll_fill_buf")
    }
}

impl tokio::io::AsyncBufRead for Stutter<Bytes<'_>> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        let this = self.get_mut();
        if this.pause(cx) {
            return Poll::Pending;
        }
        let k = this.step.min(this.inner.0.len());
        Poll::Ready(Ok(&this.inner.0[..k]))
    }
    fn consume(self: Pin<&mut Self>, amt: usize) {
        let this = self.get_mut();
        this.inner.0 = &this.inner.0[amt..];
    }
}

impl futures_io::AsyncRead for Stutter<Bytes<'_>> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        unreachable!("the adapters use poll_fill_buf")
    }
}

impl futures_io::AsyncBufRead for Stutter<Bytes<'_>> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        tokio::io::AsyncBufRead::poll_fill_buf(self, cx)
    }
    fn consume(self: Pin<&mut Self>, amt: usize) {
        tokio::io::AsyncBufRead::consume(self, amt)
    }
}

impl tokio::io::AsyncWrite for Stutter<Vec<u8>> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.pause(cx) {
            return Poll::Pending;
        }
        let k = this.step.min(buf.len());
        this.inner.extend_from_slice(&buf[..k]);
        Poll::Ready(Ok(k))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.get_mut().pause(cx) {
            return Poll::Pending;
        }
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_flush(cx)
    }
}

impl futures_io::AsyncWrite for Stutter<Vec<u8>> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        tokio::io::AsyncWrite::poll_write(self, cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        tokio::io::AsyncWrite::poll_flush(self, cx)
    }
    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        tokio::io::AsyncWrite::poll_flush(self, cx)
    }
}

/// Polls to completion (the test streams wake themselves).
fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

fn layouts() -> Vec<Layout> {
    vec![
        Layout::hexdump_canonical(),
        Layout::xxd(),
        Layout::xxd_with(7, 3, true).with_squeeze(Squeeze::XxdNul),
        Layout::od(Some(Radix::Octal)),
    ]
}

fn samples() -> Vec<Vec<u8>> {
    vec![
        Vec::new(),
        b"x".to_vec(),
        (0..=255u8).collect(),
        [vec![0u8; 100], b"tail".to_vec()].concat(),
        vec![b'A'; 64],
    ]
}

#[test]
fn tokio_writers_match() {
    use tokio::io::AsyncWriteExt;
    for l in layouts() {
        for d in samples() {
            for step in [1, 5, 64] {
                let out = block_on(async {
                    let mut w = utilify_hexdump::tokio::DumpWriter::new(
                        Stutter::new(Vec::new(), step),
                        l.clone(),
                    )
                    .unwrap()
                    .with_start(3);
                    for c in d.chunks(step + 2) {
                        w.write_all(c).await.unwrap();
                    }
                    w.flush().await.unwrap();
                    w.shutdown().await.unwrap();
                    assert!(w.write(b"x").await.is_err());
                    w.into_inner().inner
                });
                assert_eq!(out, l.format_at(&d, 3).unwrap().as_bytes());
            }
        }
    }
    let opts = EncodeOptions::new(Delimiter::ZeroXComma).bytes_per_line(5);
    let d: Vec<u8> = (0..100).collect();
    let out = block_on(async {
        let mut w =
            utilify_hexdump::tokio::hex::EncoderWriter::new(Stutter::new(Vec::new(), 3), opts);
        w.write_all(&d).await.unwrap();
        w.shutdown().await.unwrap();
        w.into_inner().inner
    });
    assert_eq!(out, hex::encode(&d, &opts).as_bytes());
}

#[test]
fn futures_writers_match() {
    use futures_util::io::AsyncWriteExt;
    for l in layouts() {
        for d in samples() {
            for step in [1, 5, 64] {
                let out = block_on(async {
                    let mut w = utilify_hexdump::futures_io::DumpWriter::new(
                        Stutter::new(Vec::new(), step),
                        l.clone(),
                    )
                    .unwrap();
                    for c in d.chunks(step + 2) {
                        w.write_all(c).await.unwrap();
                    }
                    w.close().await.unwrap();
                    w.into_inner().inner
                });
                assert_eq!(out, l.format(&d).unwrap().as_bytes());
            }
        }
    }
    let opts = EncodeOptions::new(Delimiter::Space).uppercase(true);
    let out = block_on(async {
        let mut w =
            utilify_hexdump::futures_io::hex::EncoderWriter::new(Stutter::new(Vec::new(), 2), opts);
        w.write_all(b"\xab\xcd").await.unwrap();
        w.close().await.unwrap();
        w.into_inner().inner
    });
    assert_eq!(out, b"AB CD");
}

/// A reading of `text`: the bytes, or the error converted back.
fn tokio_read(text: &str, l: &Layout, opts: ParseOptions, step: usize) -> Result<Vec<u8>, Error> {
    use tokio::io::AsyncReadExt;
    block_on(async {
        let mut r = utilify_hexdump::tokio::DumpReader::new(
            Stutter::new(Bytes(text.as_bytes()), step),
            l.clone(),
            opts,
        )
        .unwrap();
        let mut out = Vec::new();
        r.read_to_end(&mut out).await.map_err(Error::from)?;
        Ok(out)
    })
}

fn futures_read(text: &str, l: &Layout, opts: ParseOptions, step: usize) -> Result<Vec<u8>, Error> {
    use futures_util::io::AsyncReadExt;
    block_on(async {
        let mut r = utilify_hexdump::futures_io::DumpReader::new(
            Stutter::new(Bytes(text.as_bytes()), step),
            l.clone(),
            opts,
        )
        .unwrap();
        let mut out = Vec::new();
        r.read_to_end(&mut out).await.map_err(Error::from)?;
        Ok(out)
    })
}

fn sync_read(text: &str, l: &Layout, opts: ParseOptions) -> Result<Vec<u8>, Error> {
    use std::io::Read;
    let mut r = utilify_hexdump::DumpReader::new(text.as_bytes(), l.clone(), opts).unwrap();
    let mut out = Vec::new();
    r.read_to_end(&mut out).map_err(Error::from)?;
    Ok(out)
}

#[test]
fn readers_match() {
    let opts = ParseOptions::new();
    for l in layouts() {
        for d in samples() {
            let text = l.format(&d).unwrap();
            let mut texts = vec![text.clone(), text.replacen('0', "g", 3)];
            if text.len() > 20 {
                texts.push(text[..text.len() - 20].to_string());
            }
            for t in texts {
                let want = sync_read(&t, &l, opts);
                for step in [1, 3, 100] {
                    assert_eq!(tokio_read(&t, &l, opts, step), want, "{t:?}");
                    assert_eq!(futures_read(&t, &l, opts, step), want, "{t:?}");
                }
            }
        }
    }
    // Limits carry over.
    let text = Layout::hexdump_canonical().format(&[0; 4096]).unwrap();
    let small = ParseOptions::new().max_len(100);
    let e = tokio_read(&text, &Layout::hexdump_canonical(), small, 7).unwrap_err();
    assert_eq!((e.kind(), e.line()), (ErrorKind::TooLarge, Some(3)));
    let e = futures_read(
        "0".repeat(200).as_str(),
        &Layout::xxd(),
        ParseOptions::new().max_line_len(50),
        9,
    )
    .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::LineTooLong);
}

#[test]
fn hex_readers_match() {
    for text in [
        "48 65\n6c 6c 6f\n",
        "0x48,0x69",
        "48 6",
        "%41%4",
        "",
        "\n",
        "zz",
    ] {
        let want = hex::decode(text, None);
        let t = block_on(async {
            use tokio::io::AsyncReadExt;
            let mut r = utilify_hexdump::tokio::hex::DecoderReader::new(
                Stutter::new(Bytes(text.as_bytes()), 1),
                None,
            );
            let mut out = Vec::new();
            r.read_to_end(&mut out).await.map_err(Error::from)?;
            Ok::<_, Error>(out)
        });
        let f = block_on(async {
            use futures_util::io::AsyncReadExt;
            let mut r = utilify_hexdump::futures_io::hex::DecoderReader::new(
                Stutter::new(Bytes(text.as_bytes()), 2),
                None,
            );
            let mut out = Vec::new();
            r.read_to_end(&mut out).await.map_err(Error::from)?;
            Ok::<_, Error>(out)
        });
        assert_eq!(t, want, "{text:?}");
        assert_eq!(f, want, "{text:?}");
    }
}

#[tokio::test]
async fn on_a_tokio_runtime() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (a, b) = tokio::io::duplex(64);
    let writer = tokio::spawn(async move {
        let mut w = utilify_hexdump::tokio::DumpWriter::new(a, Layout::xxd()).unwrap();
        w.write_all(&[0x5a; 1000]).await.unwrap();
        w.shutdown().await.unwrap();
    });
    let mut r = utilify_hexdump::tokio::DumpReader::new(
        tokio::io::BufReader::new(b),
        Layout::xxd(),
        ParseOptions::new(),
    )
    .unwrap();
    let mut out = Vec::new();
    r.read_to_end(&mut out).await.unwrap();
    writer.await.unwrap();
    assert_eq!(out, [0x5a; 1000]);
    assert_eq!(r.start(), Some(0));
}

/// The adapters are `Send` and `Sync` when their inner streams are.
#[test]
fn adapters_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<utilify_hexdump::tokio::DumpWriter<Vec<u8>>>();
    check::<utilify_hexdump::tokio::DumpReader<&[u8]>>();
    check::<utilify_hexdump::futures_io::hex::EncoderWriter<Vec<u8>>>();
    check::<utilify_hexdump::futures_io::hex::DecoderReader<&[u8]>>();
    check::<utilify_hexdump::DumpWriter<Vec<u8>>>();
    check::<utilify_hexdump::DumpReader<&[u8]>>();
    check::<utilify_hexdump::Dumper>();
    check::<utilify_hexdump::DumpParser>();
    check::<Error>();
}

#[test]
fn line_limit_excludes_the_terminator() {
    let d: Vec<u8> = (0..100).collect();
    let l = Layout::xxd();
    let crlf = Layout::xxd().with_line_ending(utilify_hexdump::LineEnding::CrLf);
    for (l, text) in [
        (l.clone(), l.format(&d).unwrap()),
        (l.clone(), l.format(&d).unwrap().replace('\n', "\r\n")),
        (crlf.clone(), crlf.format(&d).unwrap()),
    ] {
        // Every line has the same length (xxd pads the last one).
        let max = text.find('\n').unwrap() - usize::from(text.contains('\r'));
        let at = ParseOptions::new().max_line_len(max);
        let under = ParseOptions::new().max_line_len(max - 1);
        for step in [1, 2, 3, max, max + 1, max + 2, 1000] {
            assert_eq!(tokio_read(&text, &l, at, step).unwrap(), d, "{step}");
            assert_eq!(futures_read(&text, &l, at, step).unwrap(), d, "{step}");
            for e in [
                tokio_read(&text, &l, under, step).unwrap_err(),
                futures_read(&text, &l, under, step).unwrap_err(),
            ] {
                assert_eq!((e.kind(), e.line()), (ErrorKind::LineTooLong, Some(1)));
            }
        }
    }
    // At the default limit.
    let max = ParseOptions::DEFAULT_MAX_LINE_LEN;
    for (len, kind) in [
        (max, ErrorKind::InvalidOffset),
        (max + 1, ErrorKind::LineTooLong),
    ] {
        let text = format!("{}\r\n", "g".repeat(len));
        for step in [1, 7, max + 1, max + 2] {
            let opts = ParseOptions::new();
            assert_eq!(tokio_read(&text, &l, opts, step).unwrap_err().kind(), kind);
            assert_eq!(
                futures_read(&text, &l, opts, step).unwrap_err().kind(),
                kind
            );
        }
    }
}

/// An always-ready reader handing out one byte per fill, counting fills.
struct Drip<'a> {
    data: &'a [u8],
    fills: usize,
}

impl tokio::io::AsyncRead for Drip<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        unreachable!("the adapters use poll_fill_buf")
    }
}

impl tokio::io::AsyncBufRead for Drip<'_> {
    fn poll_fill_buf(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        let this = self.get_mut();
        this.fills += 1;
        let k = this.data.len().min(1);
        Poll::Ready(Ok(&this.data[..k]))
    }
    fn consume(self: Pin<&mut Self>, amt: usize) {
        let this = self.get_mut();
        this.data = &this.data[amt..];
    }
}

impl futures_io::AsyncRead for Drip<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        unreachable!("the adapters use poll_fill_buf")
    }
}

impl futures_io::AsyncBufRead for Drip<'_> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        tokio::io::AsyncBufRead::poll_fill_buf(self, cx)
    }
    fn consume(self: Pin<&mut Self>, amt: usize) {
        tokio::io::AsyncBufRead::consume(self, amt)
    }
}

/// A waker counting its wakes.
struct Count(std::sync::atomic::AtomicUsize);

impl std::task::Wake for Count {
    fn wake(self: std::sync::Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Polls `poll` until ready; returns the result, the number of `Pending`s
/// and the wakes.
fn drive<T>(mut poll: impl FnMut(&mut Context<'_>) -> Poll<T>) -> (T, usize, usize) {
    let count = std::sync::Arc::new(Count(0.into()));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let mut pending = 0;
    loop {
        match poll(&mut cx) {
            Poll::Ready(v) => {
                return (
                    v,
                    pending,
                    count.0.load(std::sync::atomic::Ordering::Relaxed),
                );
            }
            Poll::Pending => pending += 1,
        }
    }
}

#[test]
fn readers_yield_on_long_input_without_output() {
    // A long line fed a byte at a time produces nothing until it ends.
    let len = 1 << 20;
    let mut text = Layout::xxd().format(b"x").unwrap();
    text.push_str(&"g".repeat(len));
    let opts = ParseOptions::new().max_line_len(2 * len);
    let l = Layout::xxd();
    let mut buf = [0u8; 64];
    // Every `Pending` woke the task, and each poll took at most one budget
    // (64 KiB) of fills.
    let check = |pending: usize, wakes: usize, fills: usize| {
        assert_eq!(pending, wakes);
        assert!(pending >= len / (64 << 10), "{pending} {fills}");
        assert!(
            fills <= (pending + 1) * (64 << 10) + 100,
            "{pending} {fills}"
        );
    };
    {
        let mut r = utilify_hexdump::tokio::DumpReader::new(
            Drip {
                data: text.as_bytes(),
                fills: 0,
            },
            l.clone(),
            opts,
        )
        .unwrap();
        // The first line's byte, then the error after the long line.
        let mut rb = tokio::io::ReadBuf::new(&mut buf);
        let (res, _, _) =
            drive(|cx| tokio::io::AsyncRead::poll_read(Pin::new(&mut r), cx, &mut rb));
        res.unwrap();
        assert_eq!(rb.filled(), b"x");
        let mut rb = tokio::io::ReadBuf::new(&mut buf);
        let (res, pending, wakes) =
            drive(|cx| tokio::io::AsyncRead::poll_read(Pin::new(&mut r), cx, &mut rb));
        let e = Error::from(res.unwrap_err());
        assert_eq!(e.kind(), ErrorKind::InvalidOffset);
        let fills = r.get_ref().fills;
        check(pending, wakes, fills);
    }
    {
        let mut r = utilify_hexdump::futures_io::DumpReader::new(
            Drip {
                data: text.as_bytes(),
                fills: 0,
            },
            l,
            opts,
        )
        .unwrap();
        let (res, _, _) =
            drive(|cx| futures_io::AsyncRead::poll_read(Pin::new(&mut r), cx, &mut buf));
        assert_eq!(res.unwrap(), 1);
        let (res, pending, wakes) =
            drive(|cx| futures_io::AsyncRead::poll_read(Pin::new(&mut r), cx, &mut buf));
        assert_eq!(
            Error::from(res.unwrap_err()).kind(),
            ErrorKind::InvalidOffset
        );
        let fills = r.get_ref().fills;
        check(pending, wakes, fills);
    }
}
