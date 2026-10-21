//! Streaming decoders agree with the slice decoders on any input: values,
//! consumed lengths, errors and offsets, for any read size; the codec
//! agrees in any chunking; readers never read past a value. The async
//! readers (`read_value`, `read_message`) agree too, also with lossy UTF-8.
#![no_main]

use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use libfuzzer_sys::fuzz_target;
use tokio_util::codec::Decoder;
use utilify_amf::{DecodeOptions, ErrorKind, amf0, amf3};

struct Trickle<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.chunk).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

impl tokio::io::AsyncRead for Trickle<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let n = buf.remaining().min(self.chunk).min(self.data.len());
        buf.put_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Poll::Ready(Ok(()))
    }
}

fn block_on<T>(f: impl Future<Output = T>) -> T {
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
    }
}

fn check_async(data: &[u8], chunk: usize, opts: &DecodeOptions) {
    let slice = amf3::decode_prefix(data, opts);
    let mut r = amf3::tokio::Reader::new(Trickle { data, chunk }, opts);
    match (&slice, block_on(r.read_value())) {
        (Ok((v, used)), Ok(Some(w))) => {
            assert_eq!(amf3::encode(v).unwrap(), amf3::encode(&w).unwrap());
            assert_eq!(r.get_ref().data.len(), data.len() - used);
        }
        (Err(a), Err(b)) => assert_eq!(a, &b),
        (Err(a), Ok(None)) => assert!(data.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }
    let mut r = amf3::tokio::Reader::new(Trickle { data, chunk }, opts);
    match (&slice, block_on(r.read_message())) {
        (Ok((_, used)), Ok(Some(bytes))) => assert_eq!(&bytes[..], &data[..*used]),
        (Err(a), Err(b)) => assert_eq!(a, &b),
        (Err(a), Ok(None)) => assert!(data.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }

    let slice = amf0::decode_prefix(data, opts);
    let mut r = amf0::tokio::Reader::new(Trickle { data, chunk }, opts);
    match (&slice, block_on(r.read_value())) {
        (Ok((v, used)), Ok(Some(w))) => {
            assert_eq!(amf0::encode(v).unwrap(), amf0::encode(&w).unwrap());
            assert_eq!(r.get_ref().data.len(), data.len() - used);
        }
        (Err(a), Err(b)) => assert_eq!(a, &b),
        (Err(a), Ok(None)) => assert!(data.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }
    let mut r = amf0::tokio::Reader::new(Trickle { data, chunk }, opts);
    match (&slice, block_on(r.read_message())) {
        (Ok((_, used)), Ok(Some(bytes))) => assert_eq!(&bytes[..], &data[..*used]),
        (Err(a), Err(b)) => assert_eq!(a, &b),
        (Err(a), Ok(None)) => assert!(data.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }
}

fuzz_target!(|input: &[u8]| {
    let Some((&first, data)) = input.split_first() else {
        return;
    };
    let chunk = usize::from(first % 7) + 1;
    let opts = DecodeOptions::FLEX.max_depth(64);
    check_async(data, chunk, &opts);
    check_async(data, chunk, &opts.clone().lossy_utf8(true));
    // Lossy text read in pieces converts exactly like the slice path.
    let lossy = opts.clone().lossy_utf8(true);
    let mut r = Trickle { data, chunk };
    match (
        amf0::decode_prefix(data, &lossy),
        amf0::read_value(&mut r, &lossy),
    ) {
        (Ok((v, _)), Ok(Some(w))) => {
            assert_eq!(amf0::encode(&v).unwrap(), amf0::encode(&w).unwrap())
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        (Err(a), Ok(None)) => assert!(data.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }

    let slice = amf3::decode_prefix(data, &opts);
    let mut r = Trickle { data, chunk };
    match (slice, amf3::read_value(&mut r, &opts)) {
        (Ok((v, used)), Ok(Some(w))) => {
            assert_eq!(amf3::encode(&v).unwrap(), amf3::encode(&w).unwrap());
            assert_eq!(r.data.len(), data.len() - used);
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        (Err(a), Ok(None)) => assert!(data.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }

    let slice = amf0::decode_prefix(data, &opts);
    let mut r = Trickle { data, chunk };
    match (slice, amf0::read_value(&mut r, &opts)) {
        (Ok((v, used)), Ok(Some(w))) => {
            assert_eq!(amf0::encode(&v).unwrap(), amf0::encode(&w).unwrap());
            assert_eq!(r.data.len(), data.len() - used);
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        (Err(a), Ok(None)) => assert!(data.is_empty() && a.is_eof()),
        (a, b) => panic!("{a:?} vs {b:?}"),
    }

    // The codecs, fed `chunk` bytes at a time, find the same first value.
    check_codec3(data, chunk, &opts);
    check_codec0(data, chunk, &opts);
});

/// The first frame a codec finds in `data` fed `chunk` bytes at a time
/// (`None` if it is still incomplete), and how many bytes it had been given.
fn first<D: Decoder<Error = utilify_amf::Error>>(
    codec: &mut D,
    data: &[u8],
    chunk: usize,
) -> Option<(Result<D::Item, utilify_amf::Error>, usize)> {
    let mut buf = bytes::BytesMut::new();
    let mut fed = 0;
    for piece in data.chunks(chunk) {
        buf.extend_from_slice(piece);
        fed += piece.len();
        match codec.decode(&mut buf) {
            Ok(Some(v)) => return Some((Ok(v), fed)),
            Ok(None) => {}
            Err(e) => return Some((Err(e), fed)),
        }
    }
    None
}

macro_rules! codec_check {
    ($name:ident, $v:ident) => {
        fn $name(data: &[u8], chunk: usize, opts: &DecodeOptions) {
            let slice = $v::decode_prefix(data, opts);
            // With the frame limit out of the way, the codec agrees with
            // the slice decoder exactly.
            let mut raised =
                $v::Codec::new(opts.clone(), Default::default()).max_frame_len(usize::MAX);
            if let Some((got, _)) = first(&mut raised, data, chunk) {
                match (got, &slice) {
                    (Ok(v), Ok((w, _))) => {
                        assert_eq!($v::encode(&v).unwrap(), $v::encode(w).unwrap())
                    }
                    (Err(a), Err(b)) => assert_eq!(&a, b),
                    (a, b) => panic!("raised limit: {a:?} vs {b:?}"),
                }
            }
            // With the default limit, it agrees too, except that it refuses
            // a frame past the limit as soon as it is sure. Then the bytes
            // it had been given must be an incomplete value or one longer
            // than the limit: never a complete frame within the limit, nor
            // an error it should have reported instead.
            let limit = utilify_amf::DEFAULT_MAX_FRAME_LEN;
            let mut codec = $v::Codec::new(opts.clone(), Default::default());
            if let Some((got, fed)) = first(&mut codec, data, chunk) {
                match (got, &slice) {
                    (Ok(v), Ok((w, _))) => {
                        assert_eq!($v::encode(&v).unwrap(), $v::encode(w).unwrap())
                    }
                    (Err(a), _) if matches!(a.kind(), ErrorKind::MessageTooLong { .. }) => {
                        match $v::decode_prefix(&data[..fed], opts) {
                            Ok((_, used)) => assert!(used > limit, "complete frame of {used}"),
                            // (An error past the limit is beyond what it may
                            // look at.)
                            Err(e) => assert!(
                                e.is_eof() || e.offset().is_some_and(|o| o as usize >= limit),
                                "{e:?} hidden by {a:?}"
                            ),
                        }
                    }
                    (Err(a), Err(b)) => assert_eq!(&a, b),
                    (a, b) => panic!("{a:?} vs {b:?}"),
                }
            }
        }
    };
}

codec_check!(check_codec3, amf3);
codec_check!(check_codec0, amf0);
