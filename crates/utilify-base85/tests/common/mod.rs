//! Shared test helpers: corpora and chunking mock streams.

#![allow(dead_code, clippy::unwrap_used)]

use utilify_base85::Options;

pub const PRESETS: [Options; 8] = [
    Options::ASCII85_BARE,
    Options::ASCII85,
    Options::ADOBE,
    Options::BTOA,
    Options::Z85,
    Options::Z85_PADDED,
    Options::RFC1924,
    Options::ADOBE.line_width(7),
];

/// Deterministic data with zero and space groups.
pub fn sample(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| match (i / 4) % 5 {
            0 => 0,
            1 => b' ',
            _ => (i as u32).wrapping_mul(2_654_435_761).to_be_bytes()[0],
        })
        .collect()
}

/// Inputs that exercise every decoder error.
pub const BAD_INPUTS: [&[u8]; 14] = [
    b"87cUv",
    b"!!z!!",
    b"s8W-\"",
    b"87cUR8",
    b"<~87cURD]i",
    b"<~87cU~RD]i~>",
    b"<~87cURD]i~>x",
    b"<~87cURD]i~",
    b"HelloWor",
    b"Hello World",
    b"\xFF",
    b"uu",
    b"<x",
    b"  <~zz~>  y",
];

/// A reader that hands out at most `chunk` bytes per call.
pub struct Chunked<'a> {
    pub data: &'a [u8],
    pub chunk: usize,
    /// For async: return `Pending` on every other poll.
    pub pend: bool,
    pub flip: bool,
}

impl<'a> Chunked<'a> {
    pub fn new(data: &'a [u8], chunk: usize) -> Self {
        Chunked {
            data,
            chunk: chunk.max(1),
            pend: false,
            flip: false,
        }
    }
    pub fn pending(mut self) -> Self {
        self.pend = true;
        self
    }
    fn take(&mut self, out: &mut [u8]) -> usize {
        let n = self.chunk.min(out.len()).min(self.data.len());
        out[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        n
    }
    /// For async: whether this poll should be `Pending`.
    pub fn should_pend(&mut self) -> bool {
        if !self.pend {
            return false;
        }
        self.flip = !self.flip;
        self.flip
    }
}

impl std::io::Read for Chunked<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        Ok(self.take(out))
    }
}

/// A writer that accepts at most `chunk` bytes per call.
pub struct ChunkedSink {
    pub data: Vec<u8>,
    pub chunk: usize,
    pub pend: bool,
    pub flip: bool,
    pub closed: bool,
}

impl ChunkedSink {
    pub fn new(chunk: usize) -> Self {
        ChunkedSink {
            data: Vec::new(),
            chunk: chunk.max(1),
            pend: false,
            flip: false,
            closed: false,
        }
    }
    pub fn pending(mut self) -> Self {
        self.pend = true;
        self
    }
    pub fn should_pend(&mut self) -> bool {
        if !self.pend {
            return false;
        }
        self.flip = !self.flip;
        self.flip
    }
    pub fn put(&mut self, buf: &[u8]) -> usize {
        let n = self.chunk.min(buf.len());
        self.data.extend_from_slice(&buf[..n]);
        n
    }
}

impl std::io::Write for ChunkedSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(self.put(buf))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A lazily generated stream of `n` copies of `byte`.
pub struct Repeat {
    pub byte: u8,
    pub left: usize,
}

impl std::io::Read for Repeat {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = out.len().min(self.left);
        out[..n].fill(self.byte);
        self.left -= n;
        Ok(n)
    }
}

/// Runs a future to completion on this thread with a no-op waker (the test
/// streams wake immediately).
pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}
