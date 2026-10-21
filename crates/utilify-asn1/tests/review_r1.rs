//! Regression tests for library review round 1.
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

mod common;

use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::task::{Context, Poll};

use common::is_err;
use serde::{Deserialize, Serialize};
use utilify_asn1::serde::{
    Explicit, Implicit, RawElement, SetOf, from_slice, from_slice_with, to_vec,
};
use utilify_asn1::{
    DecodeOptions, EncodeOptions, Encoder, ErrorKind, Event, StreamReader, parse, read_element,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

/// Yields `01 01`, then is pending until `ready` is set, then yields `FF`.
struct Gate {
    first: bool,
    ready: bool,
    done: bool,
}

impl Gate {
    fn next_chunk(&mut self) -> Option<&'static [u8]> {
        if self.first {
            self.first = false;
            return Some(&[0x01, 0x01]);
        }
        if !self.ready {
            return None;
        }
        if self.done {
            return Some(&[]);
        }
        self.done = true;
        Some(&[0xff])
    }
}

impl tokio::io::AsyncRead for Gate {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.next_chunk() {
            Some(c) => {
                buf.put_slice(c);
                Poll::Ready(Ok(()))
            }
            None => Poll::Pending,
        }
    }
}

impl futures_io::AsyncRead for Gate {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.next_chunk() {
            Some(c) => {
                buf[..c.len()].copy_from_slice(c);
                Poll::Ready(Ok(c.len()))
            }
            None => Poll::Pending,
        }
    }
}

fn gate() -> Gate {
    Gate {
        first: true,
        ready: false,
        done: false,
    }
}

// Finding 1: a cancelled `next()` commits nothing.
#[test]
fn cancelled_next_commits_nothing() {
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut r = utilify_asn1::tokio::StreamReader::new(gate(), &DecodeOptions::der());
    for _ in 0..3 {
        let mut f = Box::pin(r.next());
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    r.get_mut().ready = true;
    let mut f = Box::pin(r.next());
    match f.as_mut().poll(&mut cx) {
        Poll::Ready(Ok(Some(Event::Primitive(_, c)))) => assert_eq!(c, [0xff]),
        other => panic!("{other:?}"),
    }
    drop(f);
    let mut r = utilify_asn1::futures::StreamReader::new(gate(), &DecodeOptions::der());
    for _ in 0..3 {
        let mut f = Box::pin(r.next());
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    r.get_mut().ready = true;
    let mut f = Box::pin(r.next());
    match f.as_mut().poll(&mut cx) {
        Poll::Ready(Ok(Some(Event::Primitive(_, c)))) => assert_eq!(c, [0xff]),
        other => panic!("{other:?}"),
    }
}

// Cooperative async: an always-ready reader still yields to the executor.
#[test]
fn async_read_element_yields() {
    let mut big = vec![0x04, 0x83, 0x10, 0x00, 0x00];
    big.extend(std::iter::repeat_n(0u8, 0x100000));
    struct OneByte<'a>(&'a [u8]);
    impl tokio::io::AsyncRead for OneByte<'_> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if let Some((&b, rest)) = self.0.split_first() {
                buf.put_slice(&[b]);
                self.0 = rest;
            }
            Poll::Ready(Ok(()))
        }
    }
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let mut rd = OneByte(&big);
    let mut sr = utilify_asn1::tokio::StreamReader::new(&mut rd, &DecodeOptions::der());
    let mut f = Box::pin(sr.read_element());
    let mut pendings = 0;
    let out = loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(r) => break r,
            Poll::Pending => pendings += 1,
        }
    };
    assert_eq!(out.unwrap().unwrap().len(), big.len());
    assert!(pendings > 100, "{pendings}");
}

// Finding 2: the codec limit holds however the input is split.
#[test]
fn codec_limit_independent_of_split() {
    use tokio_util::codec::Decoder;
    let b = [4u8, 4, 1, 2, 3, 4];
    for split in 0..=b.len() {
        let mut codec =
            utilify_asn1::codec::ElementCodec::new(DecodeOptions::der().max_element_len(4));
        let mut buf = bytes::BytesMut::from(&b[..split]);
        let first = codec.decode(&mut buf);
        let r = match first {
            Ok(None) => {
                buf.extend_from_slice(&b[split..]);
                codec.decode(&mut buf)
            }
            other => other,
        };
        assert!(
            is_err(&r, ErrorKind::LengthLimit, None),
            "split {split}: {r:?}"
        );
    }
}

struct Bytewise<'a> {
    input: &'a [u8],
}

impl Read for Bytewise<'_> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match (self.input.split_first(), b.first_mut()) {
            (Some((&x, rest)), Some(slot)) => {
                *slot = x;
                self.input = rest;
                Ok(1)
            }
            _ => Ok(0),
        }
    }
}

// Finding 3: byte-at-a-time reads do not re-initialise the buffer.
#[test]
fn bytewise_reads_allocate_linearly() {
    for n in [8192usize, 32768] {
        let mut enc = Encoder::new(EncodeOptions::der());
        enc.octet_string(&vec![0; n]).unwrap();
        let b = enc.finish().unwrap();
        let ((), stats) = utilify_alloc_counter::measure(|| {
            let mut r = StreamReader::new(Bytewise { input: &b }, &DecodeOptions::der());
            while r.next().unwrap().is_some() {}
        });
        assert!(stats.total < 8 * n + 64 * 1024, "stream {n}: {stats:?}");
        let (one, stats) = utilify_alloc_counter::measure(|| {
            read_element(&mut Bytewise { input: &b }, &DecodeOptions::der()).unwrap()
        });
        assert_eq!(one.unwrap().len(), b.len());
        assert!(
            stats.total < 8 * n + 64 * 1024,
            "read_element {n}: {stats:?}"
        );
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Inner(u8, Option<u8>);

#[derive(Debug, Serialize, Deserialize, PartialEq)]
enum Choice {
    A(Option<u8>),
    B(u8),
    C,
}

// Finding 4: absence is tracked per directly serialised value.
#[test]
fn optional_absence_does_not_leak() {
    let v = vec![Inner(1, None)];
    let der = to_vec(&v).unwrap();
    assert_eq!(from_slice::<Vec<Inner>>(&der).unwrap(), v);
    let v = SetOf(vec![Inner(1, None)]);
    assert_eq!(from_slice::<SetOf<Inner>>(&to_vec(&v).unwrap()).unwrap(), v);
    assert!(is_err(
        &to_vec(&vec![Explicit::<Option<u8>, 0>(None)]),
        ErrorKind::InvalidInput,
        None
    ));
    assert!(is_err(
        &to_vec(&vec![None::<u8>]),
        ErrorKind::InvalidInput,
        None
    ));
}

// Finding 5: SET OF order (11.6), with and without an implicit tag.
#[test]
fn set_of_order_enforced() {
    let r = from_slice::<SetOf<RawElement<'_>>>(&[0x31, 5, 0xa0, 0, 0x81, 1, 0]);
    assert!(is_err(&r, ErrorKind::NotCanonical, Some(4)));
    let r = from_slice::<Implicit<SetOf<u8>, 0>>(&[0xa0, 6, 2, 1, 2, 2, 1, 1]);
    assert!(is_err(&r, ErrorKind::NotCanonical, Some(5)));
    let ok = from_slice::<Implicit<SetOf<u8>, 0>>(&[0xa0, 6, 2, 1, 1, 2, 1, 2]).unwrap();
    assert_eq!(ok.0.0, [1, 2]);
    // BER has no order rule.
    let ber = from_slice_with::<Implicit<SetOf<u8>, 0>>(
        &[0xa0, 6, 2, 1, 2, 2, 1, 1],
        &DecodeOptions::ber(),
    );
    assert_eq!(ber.unwrap().0.0, [2, 1]);
}

fn cer_utf8(bytes_after: &[u8]) -> Vec<u8> {
    let mut cer = vec![0x2c, 0x80, 4, 0x82, 3, 0xe8];
    cer.extend(vec![b'a'; 1000]);
    cer.extend([4, bytes_after.len() as u8]);
    cer.extend(bytes_after);
    cer.extend([0, 0]);
    cer
}

// Finding 6: constructed CER strings are checked as a whole.
#[test]
fn cer_constructed_string_contents() {
    let bad = cer_utf8(&[0xff]);
    let good = cer_utf8(b"b");
    for opts in [DecodeOptions::cer(), DecodeOptions::ber()] {
        assert!(is_err(
            &parse(&bad, &opts),
            ErrorKind::InvalidValue,
            Some(0)
        ));
        assert!(parse(&good, &opts).is_ok());
        let mut s = StreamReader::new(Bytewise { input: &bad }, &opts);
        let r = loop {
            match s.next() {
                Ok(Some(_)) => {}
                Ok(None) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        assert!(is_err(&r, ErrorKind::InvalidValue, Some(0)));
    }
    // A UTF-8 sequence split across fragments is fine.
    let mut split = vec![0x2c, 0x80, 4, 0x82, 3, 0xe8];
    split.extend(vec![b'a'; 999]);
    split.extend([0xc3, 4, 1, 0xa9, 0, 0]);
    assert!(parse(&split, &DecodeOptions::cer()).is_ok());
}

// Finding 7: BER checks basic contents validity; leniency is opt-in.
#[test]
fn ber_basic_string_validity() {
    for bad in [
        &[0x0c, 1, 0xff][..],
        &[0x17, 1, b'x'],
        &[0x2c, 3, 4, 1, 0xff],
    ] {
        assert!(is_err(
            &parse(bad, &DecodeOptions::ber()),
            ErrorKind::InvalidValue,
            Some(0)
        ));
        assert!(parse(bad, &DecodeOptions::ber().allow_invalid_strings(true)).is_ok());
        // The canonical rules ignore the leniency.
        assert!(parse(bad, &DecodeOptions::der().allow_invalid_strings(true)).is_err());
    }
}

// Finding 8: an EXPLICIT tag wraps a complete encoding.
#[test]
fn explicit_needs_contents() {
    assert!(is_err(
        &to_vec(&Choice::A(None)),
        ErrorKind::InvalidInput,
        None
    ));
    assert!(is_err(
        &from_slice::<Choice>(&[0xa0, 0]),
        ErrorKind::InvalidValue,
        Some(0)
    ));
    assert!(is_err(
        &from_slice::<Explicit<Option<u8>, 0>>(&[0xa0, 0]),
        ErrorKind::InvalidValue,
        Some(0)
    ));
    assert!(is_err(
        &from_slice::<Explicit<Option<u8>, 0>>(&[]),
        ErrorKind::UnexpectedEnd,
        Some(0)
    ));
    assert!(is_err(&to_vec(&None::<u8>), ErrorKind::InvalidInput, None));
    let v = (Explicit::<Explicit<Option<u8>, 1>, 0>(Explicit(None)), 3u8);
    let der = to_vec(&v).unwrap();
    assert_eq!(der, [0x30, 3, 2, 1, 3]);
    assert_eq!(
        from_slice::<(Explicit<Explicit<Option<u8>, 1>, 0>, u8)>(&der).unwrap(),
        v
    );
}

// Finding 9: absence propagates through nested wrappers.
#[test]
fn nested_wrapper_absence() {
    type T = (Implicit<Implicit<Option<u8>, 1>, 0>, u8);
    let v: T = (Implicit(Implicit(None)), 3);
    let der = to_vec(&v).unwrap();
    assert_eq!(from_slice::<T>(&der).unwrap(), v);
    let v: T = (Implicit(Implicit(Some(7))), 3);
    let der = to_vec(&v).unwrap();
    assert_eq!(der, [0x30, 6, 0x80, 1, 7, 2, 1, 3]);
    assert_eq!(from_slice::<T>(&der).unwrap(), v);
}

// Finding 10: IMPLICIT is refused on every enum variant.
#[test]
fn implicit_enum_refused() {
    for c in [Choice::A(Some(1)), Choice::B(2), Choice::C] {
        assert!(is_err(
            &to_vec(&Implicit::<Choice, 4>(c)),
            ErrorKind::InvalidInput,
            None
        ));
    }
    assert!(from_slice::<Implicit<Choice, 4>>(&[0x84, 1, 2]).is_err());
    let e = utilify_asn1::serde::Enumerated(2);
    let der = to_vec(&Implicit::<_, 4>(e)).unwrap();
    assert_eq!(der, [0x84, 1, 2]);
    assert_eq!(
        from_slice::<Implicit<utilify_asn1::serde::Enumerated, 4>>(&der)
            .unwrap()
            .0,
        e
    );
}

// Finding 11: raw elements get the remaining depth budget.
#[test]
fn raw_respects_depth() {
    let mut enc = Encoder::new(EncodeOptions::der().max_depth(1));
    let r = enc.sequence(|e| e.raw(&[0x30, 2, 0x30, 0]));
    assert!(is_err(&r, ErrorKind::DepthLimit, None));
    let mut enc = Encoder::new(EncodeOptions::der().max_depth(1));
    enc.sequence(|e| e.raw(&[0x30, 0])).unwrap();
    let out = enc.finish().unwrap();
    assert!(parse(&out, &DecodeOptions::der().max_depth(1)).is_ok());
    #[derive(Serialize)]
    struct S<'a> {
        r: RawElement<'a>,
    }
    let deep = vec![0x30, 2, 0x30, 0];
    let r = utilify_asn1::serde::to_vec_with(
        &S {
            r: RawElement(deep.into()),
        },
        EncodeOptions::der().max_depth(1),
    );
    assert!(is_err(&r, ErrorKind::DepthLimit, None));
}
