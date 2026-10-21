//! Runtime-agnostic framing over `futures_io::AsyncRead` / `AsyncWrite`.
//! Any executor works; this example polls the futures with a tiny
//! `block_on` built on `std` only.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use utilify_cobs::Options;
use utilify_cobs::futures_io::{FrameReader, FrameWriter};

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => thread::park(),
        }
    }
}

fn main() -> Result<(), utilify_cobs::Error> {
    block_on(async {
        let mut writer = FrameWriter::new(Vec::new(), Options::STANDARD);
        writer.write_frame(b"one").await?;
        writer.write_frame(b"two\x00").await?;
        writer.close().await?;
        let wire = writer.into_inner();

        let mut reader = FrameReader::new(&wire[..], Options::STANDARD);
        while let Some(frame) = reader.read_frame().await? {
            println!("frame: {frame:02x?}");
        }
        Ok(())
    })
}
