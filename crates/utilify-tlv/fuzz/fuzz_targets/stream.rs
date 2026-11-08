//! Streaming paths: `io::BerReader` / `io::FixedReader` over a reader with
//! fuzzer-chosen chunking (including `Interrupted` and `WouldBlock`) and the
//! `tokio-util` codecs fed in chunks must agree with the slice parsers,
//! record by record and on the first error.
#![no_main]
use bytes::BytesMut;
use libfuzzer_sys::fuzz_target;
use std::io::{self, Read};
use tokio_util::codec::Decoder;
use utilify_tlv::ber::{self, BerOptions, Padding};
use utilify_tlv::codec::{BerCodec, FixedCodec};
use utilify_tlv::fixed::{self, Endian, FixedOptions, LengthEncoding};
use utilify_tlv::io::{BerReader, FixedReader};

struct Chunked<'a> {
    data: &'a [u8],
    chunks: &'a [u8],
    i: usize,
    errored: bool,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let c = self
            .chunks
            .get(self.i % self.chunks.len().max(1))
            .copied()
            .unwrap_or(7);
        self.i += 1;
        // An error is never returned twice in a row, so the reader always
        // makes progress (a source that is interrupted forever never ends).
        let errored = std::mem::replace(&mut self.errored, false);
        match c {
            0 if !errored => {
                self.errored = true;
                return Err(io::ErrorKind::Interrupted.into());
            }
            1 if !errored => {
                self.errored = true;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            _ => {}
        }
        let n = usize::from(c % 16)
            .max(1)
            .min(buf.len())
            .min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Reads until end or a format error, retrying `WouldBlock`.
fn drain<T>(
    mut next: impl FnMut() -> Result<Option<T>, utilify_tlv::Error>,
) -> Result<Vec<T>, utilify_tlv::Error> {
    let mut out = Vec::new();
    loop {
        match next() {
            Ok(Some(r)) => out.push(r),
            Ok(None) => return Ok(out),
            Err(e) if e.kind() == utilify_tlv::ErrorKind::Io(io::ErrorKind::WouldBlock) => {}
            Err(e) => return Err(e),
        }
    }
}

fn run<D: Decoder>(codec: &mut D, data: &[u8], chunks: &[u8]) -> Result<Vec<D::Item>, D::Error> {
    let mut buf = BytesMut::new();
    let mut out = Vec::new();
    let mut rest = data;
    let mut i = 0;
    loop {
        while let Some(r) = codec.decode(&mut buf)? {
            out.push(r);
        }
        if rest.is_empty() {
            break;
        }
        let c = chunks.get(i % chunks.len().max(1)).copied().unwrap_or(5);
        i += 1;
        let n = usize::from(c % 16).clamp(1, rest.len());
        buf.extend_from_slice(&rest[..n]);
        rest = &rest[n..];
    }
    while let Some(r) = codec.decode_eof(&mut buf)? {
        out.push(r);
    }
    Ok(out)
}

fuzz_target!(|input: &[u8]| {
    let [cfg, cfg2, nchunks, rest @ ..] = input else {
        return;
    };
    let split = usize::from(*nchunks % 8).min(rest.len());
    let (chunks, data) = rest.split_at(split);
    if cfg2 & 0x80 == 0 {
        let opts = BerOptions::default()
            .max_depth(usize::from(cfg & 7))
            .max_tag_len(1 + usize::from(cfg >> 3 & 3))
            .require_minimal_tag(cfg & 0x20 != 0)
            .padding(match cfg >> 6 {
                0 => Padding::None,
                1 => Padding::Zero,
                _ => Padding::ZeroAndFf,
            })
            .padding_in_constructed(cfg2 & 1 != 0)
            .require_minimal_length(cfg2 & 2 != 0)
            .parse_constructed(cfg2 & 4 == 0)
            .max_length_bytes([1, 2, 3, 4, 8, 9, 33, 126][usize::from(cfg2 >> 3 & 7)])
            .max_value_len(if cfg2 & 0x40 != 0 { 16 } else { usize::MAX })
            .allow_ff_tags(cfg & 0x20 == 0 && cfg2 & 0x20 != 0)
            .emv_length_limits(cfg2 & 0x20 != 0);
        let want = ber::parse(data, &opts)
            .map(|t| t.roots().map(|n| n.tlv().to_record()).collect::<Vec<_>>());
        let mut reader = BerReader::new(
            Chunked {
                data,
                chunks,
                i: 0,
                errored: false,
            },
            &opts,
        );
        let got = drain(|| reader.read_record());
        assert_eq!(got, want);
        let got = run(
            &mut BerCodec::new(&opts)
                .max_padding_run(usize::MAX)
                .max_frame_len(usize::MAX),
            data,
            chunks,
        )
        .map(|v| {
            v.into_iter()
                .map(|r| r.map_value(|b| b.to_vec()))
                .collect::<Vec<_>>()
        });
        assert_eq!(got, want);
        // Every decoded record re-encodes under the same options (unless
        // it is over the codec's frame limit, when nothing is written), and
        // the encoder's output decodes to it.
        if let Ok(recs) = &want {
            let frame = if nchunks & 0x80 != 0 { 24 } else { usize::MAX };
            let mut codec = BerCodec::new(&opts)
                .max_padding_run(usize::MAX)
                .max_frame_len(frame);
            for r in recs {
                let mut dst = BytesMut::new();
                let res =
                    tokio_util::codec::Encoder::encode(&mut codec, (r.tag, &r.value[..]), &mut dst);
                if r.encoded_len() > frame {
                    assert!(matches!(
                        res.map_err(|e| e.kind()),
                        Err(utilify_tlv::ErrorKind::FrameLimit { .. })
                    ));
                    assert!(dst.is_empty());
                    continue;
                }
                res.expect("decoded record encodes");
                let back = codec
                    .decode_eof(&mut dst)
                    .expect("decodes")
                    .expect("one record");
                assert_eq!((back.tag, &back.value[..]), (r.tag, &r.value[..]));
            }
        }
    } else {
        // cfg2 bits: 1 BER length, 2 minimal lengths, 4 no tag, 8 wide fields.
        let wide = if cfg2 & 8 != 0 { 8 } else { 0 };
        let ts = if cfg2 & 4 != 0 {
            0
        } else {
            usize::from(cfg & 3) + 1 + wide
        };
        let opts = FixedOptions::new(ts, usize::from(cfg >> 2 & 3) + 1 + wide)
            .length_includes_header(cfg & 0x10 != 0)
            .length_encoding(if cfg2 & 1 != 0 {
                LengthEncoding::Ber
            } else {
                LengthEncoding::Fixed
            })
            .require_minimal_length(cfg2 & 2 != 0)
            .endian(if cfg & 0x40 != 0 {
                Endian::Little
            } else {
                Endian::Big
            })
            .max_value_len(if cfg & 0x20 != 0 { 16 } else { usize::MAX });
        let want =
            fixed::parse(data, &opts).map(|v| v.iter().map(|t| t.to_record()).collect::<Vec<_>>());
        let mut reader = FixedReader::new(
            Chunked {
                data,
                chunks,
                i: 0,
                errored: false,
            },
            &opts,
        );
        let got = drain(|| reader.read_record());
        assert_eq!(got, want);
        let got = run(&mut FixedCodec::new(&opts), data, chunks).map(|v| {
            v.into_iter()
                .map(|r| r.map_value(|b| b.to_vec()))
                .collect::<Vec<_>>()
        });
        assert_eq!(got, want);
    }
});
