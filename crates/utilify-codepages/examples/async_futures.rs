//! Async adapters over futures-io (runtime-agnostic), driven here by a tiny
//! executor: decode KOI8-R from an in-memory stream.
//!
//! `cargo run --example async_futures --features futures-io`

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use futures_util::io::AsyncReadExt;
use utilify_codepages::futures_io::DecodeReader;
use utilify_codepages::{CodePage, Options};

/// Polls a future that never waits (in-memory I/O) to completion.
fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

fn main() -> std::io::Result<()> {
    let koi8r = CodePage::from_name("KOI8-R").ok_or(std::io::ErrorKind::NotFound)?;
    let input: &[u8] = b"\xf0\xd2\xc9\xd7\xc5\xd4";
    let text = block_on(async {
        let mut text = String::new();
        DecodeReader::new(input, koi8r.decoder(Options::STRICT))
            .read_to_string(&mut text)
            .await
            .map(|_| text)
    })?;
    println!("{text}");
    Ok(())
}
