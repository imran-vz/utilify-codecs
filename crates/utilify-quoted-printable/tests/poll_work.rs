//! Audit regressions: the work of one read or poll does not follow the size
//! of the caller's buffer. Held white space that turns out to be data
//! (lenient decoding) is expanded in pieces of at most 64 KiB, and a held
//! list of many SPACE/TAB alternations is handed out run by run.
#![cfg(any(feature = "tokio", feature = "futures-io"))]
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]

use std::task::{Context, Poll, Waker};

use utilify_quoted_printable::DecodeOptions;

const PIECE: usize = 64 * 1024;
const RUN: usize = 4 * 1024 * 1024;

/// A long SPACE run that turns out to be data.
fn long_run() -> (Vec<u8>, Vec<u8>) {
    let mut input = vec![b' '; RUN];
    input.push(b'x');
    (input.clone(), input)
}

/// White space alternating SPACE/TAB on every octet, then data.
fn alternating() -> (Vec<u8>, Vec<u8>, DecodeOptions) {
    let mut input = b" \t".repeat(RUN / 4);
    input.push(b'x');
    let options = DecodeOptions::LENIENT.max_whitespace_segments(RUN);
    (input.clone(), input, options)
}

fn cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

/// Reads to the end with `read`, checking every poll's output bound.
fn read_all(mut read: impl FnMut(&mut Context<'_>) -> Poll<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        match read(&mut cx()) {
            Poll::Pending => {}
            Poll::Ready(piece) => {
                assert!(piece.len() <= PIECE, "{} octets in one poll", piece.len());
                if piece.is_empty() {
                    return out;
                }
                out.extend_from_slice(&piece);
            }
        }
    }
}

#[cfg(feature = "tokio")]
mod with_tokio {
    use std::mem::MaybeUninit;
    use std::pin::Pin;
    use std::task::Poll;

    use tokio::io::{AsyncRead, ReadBuf};
    use utilify_quoted_printable::DecodeOptions;
    use utilify_quoted_printable::tokio::DecoderReader;

    use super::{PIECE, alternating, long_run, read_all};

    fn check(input: &[u8], options: DecodeOptions, want: &[u8]) {
        let mut r = DecoderReader::with_options(input, options);
        // A destination as large as the whole output, uninitialised: a poll
        // initialises (and fills) at most one piece of it.
        let mut dst = vec![MaybeUninit::<u8>::uninit(); want.len()];
        let got = read_all(|cx| {
            let mut rb = ReadBuf::uninit(&mut dst);
            match Pin::new(&mut r).poll_read(cx, &mut rb) {
                Poll::Ready(Ok(())) => {
                    assert!(rb.initialized().len() <= PIECE);
                    Poll::Ready(rb.filled().to_vec())
                }
                Poll::Ready(Err(e)) => panic!("{e}"),
                Poll::Pending => Poll::Pending,
            }
        });
        assert!(got == want);
    }

    #[test]
    fn long_run_is_expanded_in_pieces() {
        let (input, want) = long_run();
        check(&input, DecodeOptions::LENIENT, &want);
    }

    #[test]
    fn alternating_white_space_is_handed_out_in_pieces() {
        let (input, want, options) = alternating();
        check(&input, options, &want);
    }
}

#[cfg(feature = "futures-io")]
mod with_futures {
    use std::pin::Pin;
    use std::task::Poll;

    use futures_io::AsyncRead;
    use utilify_quoted_printable::DecodeOptions;
    use utilify_quoted_printable::futures_io::DecoderReader;

    use super::{alternating, long_run, read_all};

    fn check(input: &[u8], options: DecodeOptions, want: &[u8]) {
        let mut r = DecoderReader::with_options(input, options);
        let mut dst = vec![0; want.len()];
        let got = read_all(|cx| match Pin::new(&mut r).poll_read(cx, &mut dst) {
            Poll::Ready(Ok(n)) => Poll::Ready(dst[..n].to_vec()),
            Poll::Ready(Err(e)) => panic!("{e}"),
            Poll::Pending => Poll::Pending,
        });
        assert!(got == want);
    }

    #[test]
    fn long_run_is_expanded_in_pieces() {
        let (input, want) = long_run();
        check(&input, DecodeOptions::LENIENT, &want);
    }

    #[test]
    fn alternating_white_space_is_handed_out_in_pieces() {
        let (input, want, options) = alternating();
        check(&input, options, &want);
    }
}

#[test]
fn sync_reads_are_bounded_too() {
    use std::io::Read;

    let (input, want) = long_run();
    let mut r =
        utilify_quoted_printable::DecoderReader::with_options(&input[..], DecodeOptions::LENIENT);
    let mut dst = vec![0; want.len()];
    let mut got = Vec::new();
    loop {
        let n = r.read(&mut dst).unwrap();
        assert!(n <= PIECE);
        if n == 0 {
            break;
        }
        got.extend_from_slice(&dst[..n]);
    }
    assert!(got == want);
}
