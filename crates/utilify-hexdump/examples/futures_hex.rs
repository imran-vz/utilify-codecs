//! Plain hex and hex dumps over `futures-io`, with no runtime: encodes
//! bytes as colon-separated hex, decodes them back, then dumps them in
//! `xxd` format and parses the dump.
//!
//! `cargo run --example futures_hex --features futures-io`

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use futures_util::io::{AsyncReadExt, AsyncWriteExt, Cursor};
use utilify_hexdump::futures_io::{DumpReader, DumpWriter, hex};
use utilify_hexdump::hex::{Delimiter, EncodeOptions};
use utilify_hexdump::{Layout, ParseOptions};

/// Polls `f` to completion; the in-memory streams here never wait.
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
    block_on(async {
        let data = b"futures-io, no runtime needed";

        let mut w = hex::EncoderWriter::new(
            Cursor::new(Vec::new()),
            EncodeOptions::new(Delimiter::Colon),
        );
        w.write_all(data).await?;
        w.close().await?;
        let text = w.into_inner().into_inner();
        println!("{}", String::from_utf8_lossy(&text));

        let mut r = hex::DecoderReader::new(&text[..], None);
        let mut back = Vec::new();
        r.read_to_end(&mut back).await?;
        assert_eq!(back, data);

        let mut w = DumpWriter::new(Cursor::new(Vec::new()), Layout::xxd())?;
        w.write_all(data).await?;
        w.close().await?;
        let dump = w.into_inner().into_inner();
        print!("{}", String::from_utf8_lossy(&dump));

        let mut r = DumpReader::new(&dump[..], Layout::xxd(), ParseOptions::new())?;
        let mut back = Vec::new();
        r.read_to_end(&mut back).await?;
        assert_eq!(back, data);
        Ok(())
    })
}
