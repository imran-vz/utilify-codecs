//! The async adapters' budget covers all their work, not just inner calls:
//! rendering long lines, expanding `*` repeats, parsing a long line and
//! the inner flush or shutdown. Each poll is checked for the bytes it moves
//! and, with a counting allocator, for the memory it takes.
#![cfg(all(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use utilify_alloc_counter::{Counting, Stats, measure};
use utilify_hexdump::hex::{Delimiter, EncodeOptions};
use utilify_hexdump::{
    Error, ErrorKind, Layout, LayoutLimits, OffsetFormat, ParseOptions, Squeeze,
};

#[global_allocator]
static A: Counting = Counting;

/// One poll's budget.
const BUDGET: usize = 64 << 10;
/// What one poll may allocate: its pending output and a unit of a line.
const POLL_MEMORY: usize = 4 * BUDGET;

/// An always-ready writer taking at most `step` bytes per call, or
/// `Pending` while `blocked`; counts every call (flush and shutdown too)
/// and remembers the largest write offered.
#[derive(Debug, Default)]
struct Sink {
    out: Vec<u8>,
    step: usize,
    blocked: bool,
    calls: usize,
    max_offer: usize,
}

impl Sink {
    fn new(step: usize) -> Self {
        Sink {
            step,
            ..Sink::default()
        }
    }

    fn write(&mut self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.calls += 1;
        if self.blocked {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        self.max_offer = self.max_offer.max(buf.len());
        let k = self.step.min(buf.len());
        self.out.extend_from_slice(&buf[..k]);
        Poll::Ready(Ok(k))
    }

    fn other(&mut self) -> Poll<io::Result<()>> {
        self.calls += 1;
        Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(cx, b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().other()
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().other()
    }
}

impl futures_io::AsyncWrite for Sink {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.get_mut().write(cx, b)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().other()
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().other()
    }
}

/// An always-ready buffered reader handing out everything it has.
#[derive(Debug)]
struct Source<'a> {
    data: &'a [u8],
    consumed: usize,
}

impl tokio::io::AsyncRead for Source<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        unreachable!("the adapters use poll_fill_buf")
    }
}

impl tokio::io::AsyncBufRead for Source<'_> {
    fn poll_fill_buf(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        Poll::Ready(Ok(self.get_mut().data))
    }
    fn consume(self: Pin<&mut Self>, n: usize) {
        let this = self.get_mut();
        this.data = &this.data[n..];
        this.consumed += n;
    }
}

impl futures_io::AsyncRead for Source<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        unreachable!("the adapters use poll_fill_buf")
    }
}

impl futures_io::AsyncBufRead for Source<'_> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        tokio::io::AsyncBufRead::poll_fill_buf(self, cx)
    }
    fn consume(self: Pin<&mut Self>, n: usize) {
        tokio::io::AsyncBufRead::consume(self, n);
    }
}

fn source(text: &str) -> Source<'_> {
    Source {
        data: text.as_bytes(),
        consumed: 0,
    }
}

/// The two runtimes' writers and readers behind one interface.
trait Writer {
    fn sink(&mut self) -> &mut Sink;
    fn write(&mut self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>>;
    fn flush(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>>;
    fn close(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>>;
}

macro_rules! writer {
    ($t:ty, $close:ident) => {
        impl Writer for $t {
            fn sink(&mut self) -> &mut Sink {
                self.get_mut()
            }
            fn write(&mut self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
                AsyncWrite::poll_write(Pin::new(self), cx, buf)
            }
            fn flush(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                AsyncWrite::poll_flush(Pin::new(self), cx)
            }
            fn close(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                AsyncWrite::$close(Pin::new(self), cx)
            }
        }
    };
}

mod tokio_impls {
    use super::*;
    use tokio::io::AsyncWrite;
    writer!(utilify_hexdump::tokio::DumpWriter<Sink>, poll_shutdown);
    writer!(
        utilify_hexdump::tokio::hex::EncoderWriter<Sink>,
        poll_shutdown
    );
}

mod futures_impls {
    use super::*;
    use futures_io::AsyncWrite;
    writer!(utilify_hexdump::futures_io::DumpWriter<Sink>, poll_close);
    writer!(
        utilify_hexdump::futures_io::hex::EncoderWriter<Sink>,
        poll_close
    );
}

trait Reader<'a> {
    fn source(&self) -> &Source<'a>;
    fn read(&mut self, cx: &mut Context<'_>, buf: &mut [u8]) -> Poll<io::Result<usize>>;
}

impl<'a> Reader<'a> for utilify_hexdump::tokio::DumpReader<Source<'a>> {
    fn source(&self) -> &Source<'a> {
        self.get_ref()
    }
    fn read(&mut self, cx: &mut Context<'_>, buf: &mut [u8]) -> Poll<io::Result<usize>> {
        let mut rb = tokio::io::ReadBuf::new(buf);
        match tokio::io::AsyncRead::poll_read(Pin::new(self), cx, &mut rb) {
            Poll::Ready(Ok(())) => Poll::Ready(Ok(rb.filled().len())),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<'a> Reader<'a> for utilify_hexdump::futures_io::DumpReader<Source<'a>> {
    fn source(&self) -> &Source<'a> {
        self.get_ref()
    }
    fn read(&mut self, cx: &mut Context<'_>, buf: &mut [u8]) -> Poll<io::Result<usize>> {
        futures_io::AsyncRead::poll_read(Pin::new(self), cx, buf)
    }
}

/// One poll, measured: its result, the bytes the sink took, its calls and
/// its allocations.
fn poll_once<W: Writer, T>(
    w: &mut W,
    f: impl FnOnce(&mut W, &mut Context<'_>) -> Poll<T>,
) -> (Poll<T>, usize, usize, Stats) {
    let (bytes, calls) = (w.sink().out.len(), w.sink().calls);
    // Room for a poll's output, so that only the adapter's memory counts.
    w.sink().out.reserve(BUDGET);
    let mut cx = Context::from_waker(Waker::noop());
    let (p, stats) = measure(|| f(w, &mut cx));
    (p, w.sink().out.len() - bytes, w.sink().calls - calls, stats)
}

/// Polls until ready, checking every poll's output, calls and memory.
fn drive<W: Writer, T>(
    w: &mut W,
    mut f: impl FnMut(&mut W, &mut Context<'_>) -> Poll<T>,
) -> (T, usize) {
    let mut polls = 0;
    loop {
        let (p, bytes, calls, stats) = poll_once(w, &mut f);
        polls += 1;
        assert!(bytes <= BUDGET, "{bytes} bytes in one poll");
        assert!(calls <= BUDGET / 256, "{calls} calls in one poll");
        assert!(stats.peak <= POLL_MEMORY, "{stats:?}");
        if let Poll::Ready(v) = p {
            return (v, polls);
        }
    }
}

/// Writes all of `data` and shuts down, a poll at a time; returns the
/// polls the writes took.
fn write_all<W: Writer>(w: &mut W, data: &[u8]) -> usize {
    let mut rest = data;
    let mut polls = 0;
    while !rest.is_empty() {
        let (n, p) = drive(w, |w, cx| w.write(cx, rest));
        polls += p;
        let n = n.unwrap();
        assert!(n > 0);
        rest = &rest[n..];
    }
    drive(w, |w, cx| w.close(cx)).0.unwrap();
    assert!(w.sink().max_offer <= BUDGET, "{}", w.sink().max_offer);
    polls
}

/// One byte per line with the widest offsets allowed (64 digits): a poll
/// takes what it can render within its budget (not a whole 8 KiB chunk),
/// writes no more than the budget, and the dump is still exact.
#[test]
fn wide_offsets_render_within_the_budget() {
    let l = Layout::xxd().with_bytes_per_line(1).with_offset(Some(
        OffsetFormat::hex(Layout::MAX_OFFSET_WIDTH).with_suffix(":"),
    ));
    let d: Vec<u8> = (0..65_536u32).map(|i| (i * 7) as u8).collect();
    let want = l.format(&d).unwrap();
    assert!(want.len() > 4 << 20);

    let mut w = utilify_hexdump::tokio::DumpWriter::new(Sink::new(usize::MAX), l.clone()).unwrap();
    let (p, bytes, _, stats) = poll_once(&mut w, |w, cx| w.write(cx, &d));
    let n = match p {
        Poll::Ready(Ok(n)) => n,
        p => panic!("{p:?}"),
    };
    assert!((1..=1024).contains(&n), "{n}");
    assert!(bytes > 0 && bytes <= BUDGET, "{bytes}");
    assert!(stats.peak <= POLL_MEMORY, "{stats:?}");
    let polls = write_all(&mut w, &d[n..]);
    assert!(polls > want.len() / BUDGET, "{polls}");
    assert!(w.get_ref().out == want.as_bytes());

    let mut w =
        utilify_hexdump::futures_io::DumpWriter::new(Sink::new(usize::MAX), l.clone()).unwrap();
    write_all(&mut w, &d);
    assert!(w.get_ref().out == want.as_bytes());
}

/// Layouts over the size limits (the offset width, a line's length) are
/// refused by every constructor, before anything is written or read; one
/// at the limits works.
#[test]
fn oversized_layouts_are_refused() {
    let wide = |w| {
        Layout::xxd()
            .with_bytes_per_line(1)
            .with_offset(Some(OffsetFormat::hex(w).with_suffix(":")))
    };
    let long_prefix = Layout::xxd()
        .with_bytes_per_line(Layout::MAX_BYTES_PER_LINE)
        .with_byte_prefix("0x".repeat(8));
    let bad = [
        wide(8 << 20),
        wide(Layout::MAX_OFFSET_WIDTH + 1),
        long_prefix,
        Layout::xxd().with_offset_separator(" ".repeat(Layout::MAX_LINE_LEN)),
        // Four-byte replacement characters count four bytes each.
        Layout::hexdump_canonical()
            .with_chars(Some(
                utilify_hexdump::CharColumn::hexdump().with_replacement('\u{1F600}'),
            ))
            .with_bytes_per_line(Layout::MAX_BYTES_PER_LINE)
            .with_byte_prefix("0x".repeat(5)),
    ];
    Layout::hexdump_canonical()
        .with_bytes_per_line(Layout::MAX_BYTES_PER_LINE)
        .with_byte_prefix("0x".repeat(5))
        .validate()
        .unwrap();
    let refused = |e: Error| assert!(matches!(e.kind(), ErrorKind::InvalidLayout { .. }), "{e:?}");
    for l in bad {
        refused(l.validate().unwrap_err());
        refused(l.format(b"a").unwrap_err());
        refused(l.parse("").unwrap_err());
        refused(utilify_hexdump::DumpParser::new(l.clone(), ParseOptions::new()).unwrap_err());
        refused(
            utilify_hexdump::DumpReader::new(&b""[..], l.clone(), ParseOptions::new()).unwrap_err(),
        );
        refused(utilify_hexdump::DumpWriter::new(Vec::new(), l.clone()).unwrap_err());
        refused(utilify_hexdump::tokio::DumpWriter::new(Sink::new(1), l.clone()).unwrap_err());
        refused(utilify_hexdump::futures_io::DumpWriter::new(Sink::new(1), l.clone()).unwrap_err());
        refused(
            utilify_hexdump::tokio::DumpReader::new(source(""), l.clone(), ParseOptions::new())
                .unwrap_err(),
        );
        refused(
            utilify_hexdump::futures_io::DumpReader::new(
                source(""),
                l.clone(),
                ParseOptions::new(),
            )
            .unwrap_err(),
        );
    }
    // At the limits.
    let ok = wide(Layout::MAX_OFFSET_WIDTH);
    assert_eq!(ok.parse(&ok.format(b"ab").unwrap()).unwrap(), b"ab");
    assert_eq!(
        Layout::xxd()
            .with_bytes_per_line(usize::MAX)
            .bytes_per_line(),
        Layout::MAX_BYTES_PER_LINE
    );
    // Texts a line never holds are not counted: no grouping, no gap.
    let ungrouped = Layout::xxd()
        .with_bytes_per_line(Layout::MAX_BYTES_PER_LINE)
        .with_grouping(0, " ".repeat(1 << 20))
        .with_gap(0, " ".repeat(1 << 20));
    ungrouped.validate().unwrap();
}

/// A write takes at most 8 KiB, whatever the line width: the
/// `bytes_per_line(65536)` layout (clamped to 4,096) and a 100,000-byte
/// input, sync and async.
#[test]
fn writes_take_at_most_a_chunk() {
    use std::io::Write;
    let l = Layout::xxd().with_bytes_per_line(65_536);
    assert_eq!(l.bytes_per_line(), Layout::MAX_BYTES_PER_LINE);
    let d = vec![1u8; 100_000];
    let mut w = utilify_hexdump::DumpWriter::new(io::sink(), l.clone()).unwrap();
    let n = w.write(&d).unwrap();
    assert!((1..=8192).contains(&n), "{n}");
    let mut w = utilify_hexdump::tokio::DumpWriter::new(Sink::new(usize::MAX), l.clone()).unwrap();
    let (p, _, _, _) = poll_once(&mut w, |w, cx| w.write(cx, &d));
    assert!(
        matches!(p, Poll::Ready(Ok(n)) if (1..=8192).contains(&n)),
        "{p:?}"
    );
    let mut w =
        utilify_hexdump::futures_io::DumpWriter::new(Sink::new(usize::MAX), l.clone()).unwrap();
    let (p, _, _, _) = poll_once(&mut w, |w, cx| w.write(cx, &d));
    assert!(
        matches!(p, Poll::Ready(Ok(n)) if (1..=8192).contains(&n)),
        "{p:?}"
    );
    // And the dump is exact.
    let want = l.format(&d).unwrap();
    let mut w = utilify_hexdump::tokio::DumpWriter::new(Sink::new(usize::MAX), l.clone()).unwrap();
    write_all(&mut w, &d);
    assert!(w.get_ref().out == want.as_bytes());
}

/// Lines close to [`Layout::MAX_LINE_LEN`] (4,096 bytes with a long byte
/// prefix, about 60 KiB a line) are rendered and written a piece at a
/// time, in every layout shape, over sinks taking any amount.
#[test]
fn long_lines_render_a_piece_at_a_time() {
    let base = [
        Layout::hexdump_canonical(),
        Layout::xxd(),
        Layout::xxd().with_squeeze(Squeeze::XxdNul),
        Layout::od(None),
    ];
    let d: Vec<u8> = (0..20_000u32)
        .map(|i| if i < 12_288 { 0 } else { (i * 13) as u8 })
        .collect();
    for l in base {
        let l = l.with_bytes_per_line(4096).with_byte_prefix("0x".repeat(5));
        assert!(l.format(&[0; 4096]).unwrap().len() > 48 << 10);
        let want = l.format(&d).unwrap();
        for step in [usize::MAX, 10_000, 4093] {
            let mut w =
                utilify_hexdump::tokio::DumpWriter::new(Sink::new(step), l.clone()).unwrap();
            write_all(&mut w, &d);
            assert!(w.get_ref().out == want.as_bytes(), "{l:?} {step}");
            let mut w =
                utilify_hexdump::futures_io::DumpWriter::new(Sink::new(step), l.clone()).unwrap();
            write_all(&mut w, &d);
            assert!(w.get_ref().out == want.as_bytes(), "{l:?} {step}");
        }
    }
}

/// The hex writers take no more input than half a budget renders.
#[test]
fn hex_writers_render_within_the_budget() {
    let d: Vec<u8> = (0..100_000u32).map(|i| i as u8).collect();
    for delim in Delimiter::ALL {
        let opts = EncodeOptions::new(delim).bytes_per_line(7);
        let want = utilify_hexdump::hex::encode(&d, &opts);
        let mut w = utilify_hexdump::tokio::hex::EncoderWriter::new(Sink::new(usize::MAX), opts);
        write_all(&mut w, &d);
        assert!(w.get_ref().out == want.as_bytes(), "{delim:?}");
        let mut w =
            utilify_hexdump::futures_io::hex::EncoderWriter::new(Sink::new(usize::MAX), opts);
        write_all(&mut w, &d);
        assert!(w.get_ref().out == want.as_bytes(), "{delim:?}");
    }
}

/// Output written while the sink was blocked, then a sink taking a byte at
/// a time: the inner flush or shutdown is a call like any other, so a
/// poll whose writes spent the budget yields before it.
#[test]
fn flush_and_shutdown_calls_are_charged() {
    fn check<W: Writer>(mut w: W, close: bool) {
        w.sink().blocked = true;
        let (p, _, _, _) = poll_once(&mut w, |w, cx| w.write(cx, &[1; 128]));
        assert!(matches!(p, Poll::Ready(Ok(128))), "{p:?}");
        w.sink().blocked = false;
        let (r, polls) = if close {
            drive(&mut w, |w, cx| w.close(cx))
        } else {
            drive(&mut w, |w, cx| w.flush(cx))
        };
        r.unwrap();
        assert_eq!(polls, 2);
        assert_eq!(w.sink().out, "01".repeat(128).as_bytes());
    }
    let opts = EncodeOptions::new(Delimiter::Bare);
    for close in [false, true] {
        check(
            utilify_hexdump::tokio::hex::EncoderWriter::new(Sink::new(1), opts),
            close,
        );
        check(
            utilify_hexdump::futures_io::hex::EncoderWriter::new(Sink::new(1), opts),
            close,
        );
    }
}

/// A 4,096-byte line written while the sink was blocked, then drained 33
/// bytes a call by the next write: the drain's calls leave little of the
/// budget, and the write takes only what half of the rest renders (here
/// 249 calls leave 1,792, so 896 bytes), not the whole line.
#[test]
fn writes_after_a_drain_take_what_the_budget_has_left() {
    fn check<W: Writer>(mut w: W, l: &Layout) {
        let first = [7u8; 4096];
        let second = [8u8; 4096];
        w.sink().blocked = true;
        let (p, _, _, _) = poll_once(&mut w, |w, cx| w.write(cx, &first));
        assert!(matches!(p, Poll::Ready(Ok(4096))), "{p:?}");
        w.sink().blocked = false;
        let (p, _, calls, _) = poll_once(&mut w, |w, cx| w.write(cx, &second));
        let n = match p {
            Poll::Ready(Ok(n)) => n,
            p => panic!("{p:?}"),
        };
        // Every drain call moved fewer than 256 bytes, so each costs 256.
        let line = l.format(&first).unwrap().len();
        assert_eq!(calls, line.div_ceil(w.sink().step));
        assert_eq!(n, (BUDGET - calls * 256).div_ceil(2));
        assert_eq!((calls, n), (249, 896));
        drive(&mut w, |w, cx| w.close(cx)).0.unwrap();
        let mut want = first.to_vec();
        want.extend_from_slice(&second[..n]);
        assert!(w.sink().out == l.format(&want).unwrap().as_bytes());
    }
    let l = Layout::xxd()
        .with_bytes_per_line(4096)
        .with_grouping(0, "")
        .with_chars(None);
    check(
        utilify_hexdump::tokio::DumpWriter::new(Sink::new(33), l.clone()).unwrap(),
        &l,
    );
    check(
        utilify_hexdump::futures_io::DumpWriter::new(Sink::new(33), l.clone()).unwrap(),
        &l,
    );
}

/// Reads `r` to the end a poll at a time into `buf`, checking that each
/// poll copies out and consumes no more than a budget and allocates
/// little; returns the bytes read or the error.
fn read_all<'a, R: Reader<'a>>(r: &mut R, buf: &mut [u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        let before = r.source().consumed;
        let (p, stats) = measure(|| r.read(&mut cx, buf));
        let consumed = r.source().consumed - before;
        assert!(consumed <= BUDGET, "{consumed}");
        match p {
            Poll::Pending => {}
            Poll::Ready(Ok(0)) => return Ok(out),
            Poll::Ready(Ok(n)) => {
                assert!(n <= BUDGET, "{n} bytes in one poll");
                assert!(stats.peak <= POLL_MEMORY, "{stats:?}");
                out.extend_from_slice(&buf[..n]);
            }
            Poll::Ready(Err(e)) => {
                assert!(stats.peak <= POLL_MEMORY, "{stats:?}");
                return Err(Error::from(e));
            }
        }
    }
}

/// A squeezed dump describing 16 MiB, read into a 16 MiB buffer: each poll
/// copies out no more than its budget.
#[test]
fn repeats_expand_within_the_budget() {
    let l = Layout::hexdump_canonical().with_bytes_per_line(1);
    let text = l
        .format(&[0; 2])
        .unwrap()
        .replace("00000002\n", "01000000\n");
    let mut buf = vec![0xffu8; 16 << 20];
    let mut r =
        utilify_hexdump::tokio::DumpReader::new(source(&text), l.clone(), ParseOptions::new())
            .unwrap();
    let out = read_all(&mut r, &mut buf).unwrap();
    assert!(out.len() == 16 << 20 && out.iter().all(|&b| b == 0));
    let mut r =
        utilify_hexdump::futures_io::DumpReader::new(source(&text), l.clone(), ParseOptions::new())
            .unwrap();
    let out = read_all(&mut r, &mut buf).unwrap();
    assert!(out.len() == 16 << 20 && out.iter().all(|&b| b == 0));
}

/// Long lines under a 16 MiB line limit: they are scanned as they arrive,
/// so the poll that completes one (or ends the input) parses no more of it
/// than a line of the layout can have and allocates little.
#[test]
fn long_lines_parse_within_the_budget() {
    let big = 8 << 20;
    let opts = ParseOptions::new().max_line_len(16 << 20);
    let line = Layout::xxd().format(b"Hello").unwrap();
    let cases = [
        // Invalid at the first character, terminated or not.
        (
            format!("{}\n", "z".repeat(big)),
            opts,
            Err(ErrorKind::InvalidOffset),
        ),
        ("z".repeat(big), opts, Err(ErrorKind::InvalidOffset)),
        // An offset of 8 Mi zeros.
        (
            format!("{}{}", "0".repeat(big), &line[8..]),
            opts,
            Err(ErrorKind::UnexpectedChar {
                expected: Some(':'),
                found: Some('0'),
            }),
        ),
        // A valid line with 8 MiB of trailing whitespace.
        (
            line.replace('\n', &format!("{}\n", " \t".repeat(big / 2))),
            opts.ignore_trailing_whitespace(true),
            Ok(b"Hello".to_vec()),
        ),
        // Or 8 MiB of anything after the hex when characters are not checked.
        (
            line.replace('\n', &format!("{}\n", "é".repeat(big / 2))),
            opts.verify_chars(false),
            Ok(b"Hello".to_vec()),
        ),
        // A long line ending in a multi-byte character.
        (
            format!("{}\u{e9}", "z".repeat(big)),
            opts,
            Err(ErrorKind::InvalidOffset),
        ),
    ];
    let mut buf = [0u8; 4096];
    for (text, opts, want) in cases {
        let batch = Layout::xxd().parse_with(&text, &opts).map(|p| p.data);
        let mut r =
            utilify_hexdump::tokio::DumpReader::new(source(&text), Layout::xxd(), opts).unwrap();
        let got = read_all(&mut r, &mut buf);
        assert_eq!(
            got.as_ref().map_err(Error::kind),
            want.as_ref().map_err(|k| *k)
        );
        assert_eq!(got, batch);
        let mut r =
            utilify_hexdump::futures_io::DumpReader::new(source(&text), Layout::xxd(), opts)
                .unwrap();
        assert_eq!(read_all(&mut r, &mut buf), batch);
    }

    // Bytes that are not UTF-8, far into a long line.
    let mut text = "z".repeat(big).into_bytes();
    text.extend_from_slice(b"\xff\n");
    let text = text;
    let mut r = utilify_hexdump::tokio::DumpReader::new(
        Source {
            data: &text,
            consumed: 0,
        },
        Layout::xxd(),
        opts,
    )
    .unwrap();
    let e = read_all(&mut r, &mut buf).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidUtf8);
    assert_eq!((e.column(), e.offset()), (Some(big + 1), Some(big as u64)));
}

/// One read poll of either runtime's reader.
type ReadFn<'a> = dyn FnMut(&mut Context<'_>, &mut [u8]) -> Poll<io::Result<usize>> + 'a;

/// The widest layout allowed (64-digit offsets, 4,096 bytes a line, a long
/// byte prefix: lines of almost [`Layout::MAX_LINE_LEN`]) under a 16 MiB
/// line limit: the poll completing a line parses it as one bounded unit,
/// in little memory, valid or not. (Before the limits, an 8 Mi-digit
/// offset made one poll take 88 MiB and 700 ms.)
#[test]
fn widest_layout_parses_within_bounds() {
    let l = Layout::xxd()
        .with_bytes_per_line(Layout::MAX_BYTES_PER_LINE)
        .with_byte_prefix("0x".repeat(5))
        .with_offset(Some(
            OffsetFormat::hex(Layout::MAX_OFFSET_WIDTH).with_suffix(":"),
        ));
    let d: Vec<u8> = (0..10_000u32).map(|i| (i * 31) as u8).collect();
    let text = l.format(&d).unwrap();
    assert!(text.lines().next().unwrap().len() > 54 << 10);
    let opts = ParseOptions::new().max_line_len(16 << 20);
    // The text, the text with its last hex digit wrong, and a long line of
    // zeros (an offset far wider than the layout's).
    let mut wrong = text.clone().into_bytes();
    let k = wrong.len() - 30;
    wrong[k] = b'g';
    let wrong = String::from_utf8(wrong).unwrap();
    let zeros = format!("{}:\n", "0".repeat(8 << 20));
    for (text, ok) in [(&text, true), (&wrong, false), (&zeros, false)] {
        let mut buf = [0u8; 4096];
        let mut run = |r: &mut ReadFn<'_>| {
            let mut out = Vec::new();
            let mut cx = Context::from_waker(Waker::noop());
            loop {
                let t = std::time::Instant::now();
                let (p, stats) = measure(|| r(&mut cx, &mut buf));
                assert!(stats.peak <= 2 << 20, "{stats:?}");
                assert!(t.elapsed() < std::time::Duration::from_millis(200));
                match p {
                    Poll::Pending => {}
                    Poll::Ready(Ok(0)) => return Ok(out),
                    Poll::Ready(Ok(n)) => out.extend_from_slice(&buf[..n]),
                    Poll::Ready(Err(e)) => return Err(Error::from(e)),
                }
            }
        };
        let mut r = utilify_hexdump::tokio::DumpReader::new(source(text), l.clone(), opts).unwrap();
        let got = run(&mut |cx, b| Reader::read(&mut r, cx, b));
        assert_eq!(got.is_ok(), ok);
        if ok {
            assert!(got.unwrap() == d);
        }
        let mut r =
            utilify_hexdump::futures_io::DumpReader::new(source(text), l.clone(), opts).unwrap();
        let got2 = run(&mut |cx, b| Reader::read(&mut r, cx, b));
        assert_eq!(got2.is_ok(), ok);
    }
}

/// A tokio read into a large uninitialised buffer initialises only a
/// bounded part of it, at the end of the input too, and an initialised
/// buffer is filled up to a budget.
#[test]
fn tokio_reads_initialise_a_bounded_part() {
    use std::mem::MaybeUninit;
    use tokio::io::{AsyncRead, ReadBuf};
    let mut cx = Context::from_waker(Waker::noop());
    let mut mem = vec![MaybeUninit::<u8>::uninit(); 64 << 20];
    let text = Layout::xxd().format(&[7; 100_000]).unwrap();
    let hex = "ab".repeat(100_000);
    for (input, dump) in [
        ("", true),
        ("", false),
        (&text[..], true),
        (&hex[..], false),
    ] {
        let mut dr = utilify_hexdump::tokio::DumpReader::new(
            input.as_bytes(),
            Layout::xxd(),
            ParseOptions::new(),
        )
        .unwrap();
        let mut hr = utilify_hexdump::tokio::hex::DecoderReader::new(input.as_bytes(), None);
        let mut rb = ReadBuf::uninit(&mut mem);
        loop {
            let (p, stats) = measure(|| {
                if dump {
                    Pin::new(&mut dr).poll_read(&mut cx, &mut rb)
                } else {
                    Pin::new(&mut hr).poll_read(&mut cx, &mut rb)
                }
            });
            assert!(stats.peak <= POLL_MEMORY, "{stats:?}");
            assert!(
                rb.initialized().len() <= 8 << 10,
                "{}",
                rb.initialized().len()
            );
            match p {
                Poll::Pending => {}
                Poll::Ready(r) => {
                    r.unwrap();
                    break;
                }
            }
        }
        assert!(rb.filled().len() <= 8 << 10);
        assert_eq!(rb.filled().is_empty(), input.is_empty());
    }
    // An initialised buffer: up to a budget at once (here the repeats of
    // a `*` line, after its first line).
    let mut init = vec![0u8; 1 << 20];
    let mut rb = ReadBuf::new(&mut init);
    let zeros = Layout::hexdump_canonical().format(&[0; 1 << 20]).unwrap();
    let mut r = utilify_hexdump::tokio::DumpReader::new(
        zeros.as_bytes(),
        Layout::hexdump_canonical(),
        ParseOptions::new(),
    )
    .unwrap();
    while rb.filled().len() <= 16 {
        while Pin::new(&mut r).poll_read(&mut cx, &mut rb).is_pending() {}
    }
    assert!(
        rb.filled().len() > 8 << 10 && rb.filled().len() <= BUDGET,
        "{}",
        rb.filled().len()
    );
}

/// 65,536 bytes a line under raised `LayoutLimits` (about 264 KiB a line):
/// writes still take at most 8 KiB and polls move at most a budget, and
/// a reader parses each line in the poll that completes it, in memory in
/// proportion to the line (not to the limits or the input), with the same
/// bytes as the sync parser, on both runtimes.
#[test]
fn raised_limits_stay_cooperative() {
    let limits = LayoutLimits::new()
        .with_max_bytes_per_line(65_536)
        .with_max_line_len(512 << 10);
    let l = Layout::hexdump_canonical()
        .with_limits(limits)
        .with_bytes_per_line(65_536);
    let d: Vec<u8> = (0..140_000u32).map(|i| (i * 13) as u8).collect();
    let text = l.format(&d).unwrap();
    let line = text.lines().next().unwrap().len();
    assert!(line > 256 << 10);

    let mut w = utilify_hexdump::tokio::DumpWriter::new(Sink::new(usize::MAX), l.clone()).unwrap();
    let (p, _, _, _) = poll_once(&mut w, |w, cx| w.write(cx, &d));
    assert!(
        matches!(p, Poll::Ready(Ok(n)) if (1..=8192).contains(&n)),
        "{p:?}"
    );
    let mut w = utilify_hexdump::tokio::DumpWriter::new(Sink::new(usize::MAX), l.clone()).unwrap();
    write_all(&mut w, &d);
    assert!(w.get_ref().out == text.as_bytes());
    let mut w =
        utilify_hexdump::futures_io::DumpWriter::new(Sink::new(usize::MAX), l.clone()).unwrap();
    write_all(&mut w, &d);
    assert!(w.get_ref().out == text.as_bytes());

    let opts = ParseOptions::new().max_line_len(limits.max_line_len);
    let mut buf = [0u8; 4096];
    let mut run = |r: &mut ReadFn<'_>| {
        let mut out = Vec::new();
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            let (p, stats) = measure(|| r(&mut cx, &mut buf));
            // The kept head (4 bytes a character), the expected rendering
            // and the parsed bytes: about 11 bytes per line byte measured.
            assert!(stats.peak <= 16 * line, "{stats:?}");
            match p {
                Poll::Pending => {}
                Poll::Ready(Ok(0)) => return out,
                Poll::Ready(Ok(n)) => out.extend_from_slice(&buf[..n]),
                Poll::Ready(Err(e)) => panic!("{e}"),
            }
        }
    };
    let mut r = utilify_hexdump::tokio::DumpReader::new(source(&text), l.clone(), opts).unwrap();
    assert!(run(&mut |cx, b| Reader::read(&mut r, cx, b)) == d);
    let mut r =
        utilify_hexdump::futures_io::DumpReader::new(source(&text), l.clone(), opts).unwrap();
    assert!(run(&mut |cx, b| Reader::read(&mut r, cx, b)) == d);
}
