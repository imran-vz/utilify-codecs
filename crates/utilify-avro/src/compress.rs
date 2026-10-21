//! Block compression codecs (Avro 1.12 specification, "Required Codecs",
//! "Optional Codecs"), and the extension point for others.

use alloc::sync::Arc;
use core::fmt;

use crate::prelude::*;

/// A block compression codec (`avro.codec`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Codec {
    /// `"null"`: uncompressed (also when `avro.codec` is absent).
    Null,
    /// `"deflate"`: raw DEFLATE (RFC 1951) without a zlib header or checksum.
    Deflate,
    /// `"snappy"`: Snappy raw format followed by the big-endian CRC-32 of the
    /// uncompressed data (feature `snappy`).
    Snappy,
    /// `"zstandard"`: a Zstandard frame (RFC 8878; feature `zstandard`).
    Zstandard,
    /// `"bzip2"`: a bzip2 stream (feature `bzip2`).
    Bzip2,
    /// `"xz"`: an XZ stream (LZMA2; feature `xz`).
    Xz,
    /// An application codec from a [`CodecRegistry`]; its name is the
    /// container's `avro.codec`.
    Custom,
}

impl Codec {
    /// The `avro.codec` name (`"custom"` for [`Codec::Custom`], whose real
    /// name is in the metadata). O(1).
    pub fn name(self) -> &'static str {
        match self {
            Codec::Null => "null",
            Codec::Deflate => "deflate",
            Codec::Snappy => "snappy",
            Codec::Zstandard => "zstandard",
            Codec::Bzip2 => "bzip2",
            Codec::Xz => "xz",
            Codec::Custom => "custom",
        }
    }

    /// The built-in codec named `name` (whether or not its feature is
    /// enabled). O(name).
    pub fn from_name(name: &[u8]) -> Option<Codec> {
        Some(match name {
            b"null" => Codec::Null,
            b"deflate" => Codec::Deflate,
            b"snappy" => Codec::Snappy,
            b"zstandard" => Codec::Zstandard,
            b"bzip2" => Codec::Bzip2,
            b"xz" => Codec::Xz,
            _ => return None,
        })
    }

    /// Whether this build can compress and decompress with the codec
    /// (`null` and `deflate` always; the optional codecs with their
    /// features; `Custom` through a registry). O(1).
    pub fn is_supported(self) -> bool {
        match self {
            Codec::Null | Codec::Deflate => true,
            Codec::Snappy => cfg!(feature = "snappy"),
            Codec::Zstandard => cfg!(feature = "zstandard"),
            Codec::Bzip2 => cfg!(feature = "bzip2"),
            Codec::Xz => cfg!(feature = "xz"),
            Codec::Custom => false,
        }
    }
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Why a block could not be decompressed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecompressError {
    /// The output would exceed the limit passed to
    /// [`BlockCodec::decompress`].
    TooBig,
    /// The data is not valid for the codec (or its checksum is wrong).
    Invalid(String),
}

/// A block codec supplied by the application (the specification allows
/// codecs beyond the ones it names). Register it in a [`CodecRegistry`]
/// and pass that to the container reader or writer.
///
/// Each call processes a whole block; async readers and writers make it
/// one step of a poll, so its cost per block is the implementation's
/// (bound it with small blocks, `WriterOptions::block_size`, and the
/// reader's `max_block_size`).
pub trait BlockCodec: Send + Sync {
    /// The `avro.codec` name.
    fn name(&self) -> &str;

    /// Appends the compressed form of `data` to `out`.
    fn compress(&self, data: &[u8], out: &mut Vec<u8>) -> Result<(), String>;

    /// Appends the decompressed form of `data` to `out`, producing at most
    /// `limit` bytes: an implementation must stop (with
    /// [`DecompressError::TooBig`]) instead of allocating more.
    fn decompress(
        &self,
        data: &[u8],
        limit: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), DecompressError>;
}

/// A set of application codecs by name.
#[derive(Clone, Default)]
pub struct CodecRegistry {
    codecs: Vec<Arc<dyn BlockCodec>>,
}

impl fmt::Debug for CodecRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.codecs.iter().map(|c| c.name().to_owned()))
            .finish()
    }
}

impl CodecRegistry {
    /// An empty registry. O(1).
    pub fn new() -> CodecRegistry {
        CodecRegistry::default()
    }

    /// Adds a codec (replacing one of the same name). The built-in names
    /// cannot be replaced: the built-in codec is used for them.
    /// O(registered codecs).
    pub fn register(&mut self, codec: Arc<dyn BlockCodec>) -> &mut Self {
        self.codecs.retain(|c| c.name() != codec.name());
        self.codecs.push(codec);
        self
    }

    /// The codec named `name`. O(registered codecs × name).
    pub fn get(&self, name: &[u8]) -> Option<&Arc<dyn BlockCodec>> {
        self.codecs.iter().find(|c| c.name().as_bytes() == name)
    }
}

/// CRC-32 (ISO-HDLC / IEEE 802.3, reflected polynomial 0xEDB88320), used by
/// the snappy codec's block checksum.
#[cfg(feature = "snappy")]
fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xFFFF_FFFF, data) ^ 0xFFFF_FFFF
}

/// Feeds `data` into a running CRC-32 (start with all ones; invert at the
/// end), so long inputs can be checked in steps.
#[cfg(feature = "snappy")]
fn crc32_update(mut c: u32, data: &[u8]) -> u32 {
    const fn table() -> [u32; 256] {
        let mut t = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    }
    static TABLE: [u32; 256] = table();
    for &b in data {
        c = TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
    }
    c
}

/// Reads a snappy varint (at most 5 bytes, 32 bits) at `b[*at..]`.
#[cfg(feature = "snappy")]
fn snappy_varint(b: &[u8], at: &mut usize) -> Result<u64, DecompressError> {
    let mut v = 0u64;
    for i in 0..5 {
        let Some(&x) = b.get(*at) else {
            return Err(DecompressError::Invalid("truncated snappy length".into()));
        };
        *at += 1;
        v |= u64::from(x & 0x7f) << (7 * i);
        if x & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(DecompressError::Invalid("invalid snappy length".into()))
}

/// Inflates one raw DEFLATE stream (RFC 1951) from the start of `data`,
/// producing at most `limit` bytes. Returns the output and the number of
/// input bytes the stream used.
fn inflate(data: &[u8], limit: usize) -> Result<(Vec<u8>, usize), DecompressError> {
    use miniz_oxide::inflate::TINFLStatus;
    use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};
    let mut out = vec![0u8; data.len().saturating_mul(4).clamp(64, 1 << 20).min(limit)];
    let mut state = DecompressorOxide::new();
    let (mut in_pos, mut out_pos) = (0usize, 0usize);
    loop {
        let (status, read, written) = decompress(
            &mut state,
            &data[in_pos..],
            &mut out,
            out_pos,
            inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
        );
        in_pos += read;
        out_pos += written;
        match status {
            TINFLStatus::Done => {
                out.truncate(out_pos);
                return Ok((out, in_pos));
            }
            TINFLStatus::HasMoreOutput => {
                if out.len() >= limit {
                    return Err(DecompressError::TooBig);
                }
                let grown = out.len().saturating_mul(2).clamp(64, limit);
                out.resize(grown, 0);
            }
            TINFLStatus::FailedCannotMakeProgress | TINFLStatus::NeedsMoreInput => {
                return Err(DecompressError::Invalid("truncated stream".into()));
            }
            other => return Err(DecompressError::Invalid(format!("{other:?}"))),
        }
    }
}

/// Reads at most `limit` bytes from a decompressing reader: one more is
/// asked for, to tell "exactly the limit" from "more".
#[cfg(any(feature = "zstandard", feature = "bzip2", feature = "xz"))]
fn read_limited<R: std::io::Read>(r: R, limit: usize) -> Result<Vec<u8>, DecompressError> {
    use std::io::Read;
    let mut out = Vec::new();
    let cap = (limit as u64).saturating_add(1);
    r.take(cap)
        .read_to_end(&mut out)
        .map_err(|e| DecompressError::Invalid(e.to_string()))?;
    if out.len() > limit {
        return Err(DecompressError::TooBig);
    }
    Ok(out)
}

/// The outcome of decompressing a block.
pub(crate) struct Plain<'a> {
    pub(crate) data: Cow<'a, [u8]>,
    /// Input bytes after the end of the compressed stream (`deflate`,
    /// `bzip2`, `xz`; a `zstandard` block may hold several frames, and
    /// anything that is not a frame fails to decompress; 0 for the
    /// others).
    pub(crate) trailing: usize,
}

/// Decompresses one block with a built-in codec or `custom`, producing at
/// most `limit` bytes.
///
/// Cost: time linear in the input and output; memory at most `limit`
/// (plus the input for the read-based codecs' buffers).
pub(crate) fn decompress_whole<'a>(
    codec: Codec,
    custom: Option<&Arc<dyn BlockCodec>>,
    data: &'a [u8],
    limit: usize,
) -> Result<Plain<'a>, DecompressError> {
    let owned = |v: Vec<u8>| Plain {
        data: Cow::Owned(v),
        trailing: 0,
    };
    match codec {
        Codec::Null => {
            if data.len() > limit {
                return Err(DecompressError::TooBig);
            }
            Ok(Plain {
                data: Cow::Borrowed(data),
                trailing: 0,
            })
        }
        Codec::Deflate => {
            let (out, used) = inflate(data, limit)?;
            Ok(Plain {
                data: Cow::Owned(out),
                trailing: data.len() - used,
            })
        }
        #[cfg(feature = "snappy")]
        Codec::Snappy => {
            if data.len() < 4 {
                return Err(DecompressError::Invalid(
                    "snappy block is shorter than its checksum".into(),
                ));
            }
            let (body, sum) = data.split_at(data.len() - 4);
            let invalid =
                |e: snap::Error| DecompressError::Invalid(format!("invalid snappy data ({e})"));
            let n = snap::raw::decompress_len(body).map_err(invalid)?;
            if n > limit {
                return Err(DecompressError::TooBig);
            }
            let out = snap::raw::Decoder::new()
                .decompress_vec(body)
                .map_err(invalid)?;
            let expected = u32::from_be_bytes([sum[0], sum[1], sum[2], sum[3]]);
            if crc32(&out) != expected {
                return Err(DecompressError::Invalid(
                    "snappy block checksum mismatch".into(),
                ));
            }
            Ok(owned(out))
        }
        #[cfg(feature = "zstandard")]
        Codec::Zstandard => {
            let d = zstd::stream::read::Decoder::with_buffer(data)
                .map_err(|e| DecompressError::Invalid(e.to_string()))?;
            read_limited(d, limit).map(owned)
        }
        // One bzip2 stream: bytes after its end are trailing data.
        #[cfg(feature = "bzip2")]
        Codec::Bzip2 => {
            let mut d = bzip2::bufread::BzDecoder::new(data);
            let out = read_limited(&mut d, limit)?;
            Ok(Plain {
                data: Cow::Owned(out),
                trailing: d.into_inner().len(),
            })
        }
        // One XZ stream, optionally followed by stream padding (null bytes
        // in multiples of four, XZ format § 2.2); anything else is trailing
        // data.
        #[cfg(feature = "xz")]
        Codec::Xz => {
            let mut d = liblzma::bufread::XzDecoder::new(data);
            let out = read_limited(&mut d, limit)?;
            let rest = d.into_inner();
            let padding = rest.len() % 4 == 0 && rest.iter().all(|&b| b == 0);
            Ok(Plain {
                data: Cow::Owned(out),
                trailing: if padding { 0 } else { rest.len() },
            })
        }
        Codec::Custom => match custom {
            Some(c) => {
                let mut out = Vec::new();
                c.decompress(data, limit, &mut out)?;
                if out.len() > limit {
                    return Err(DecompressError::TooBig);
                }
                Ok(owned(out))
            }
            None => Err(DecompressError::Invalid("no codec".into())),
        },
        #[allow(unreachable_patterns)]
        other => Err(DecompressError::Invalid(format!(
            "codec {other} is not enabled in this build"
        ))),
    }
}

/// Decompresses a whole block at once (the stepped decompressor run to
/// the end).
#[cfg(test)]
pub(crate) fn decompress(
    codec: Codec,
    custom: Option<&Arc<dyn BlockCodec>>,
    data: &[u8],
    limit: usize,
) -> Result<Plain<'static>, DecompressError> {
    let mut d = Decompressor::new(
        codec,
        custom,
        data.to_vec(),
        limit,
        &crate::decode::DecodeOptions::SPEC,
    )?;
    let mut work = u64::MAX;
    while !d.step(&mut work)? {}
    let (out, trailing) = d.finish();
    Ok(Plain {
        data: Cow::Owned(out),
        trailing,
    })
}

/// Compresses one block. `level` is the codec's own level scale (deflate
/// 0–10, zstandard 1–22, bzip2 1–9, xz 0–9); `None` is the codec's default.
///
/// Cost: linear in the data (for the codecs' fixed-size windows).
pub(crate) fn compress(
    codec: Codec,
    custom: Option<&Arc<dyn BlockCodec>>,
    data: &[u8],
    level: Option<u32>,
) -> Result<Vec<u8>, String> {
    let _ = level;
    match codec {
        Codec::Null => Ok(data.to_vec()),
        Codec::Deflate => {
            let l = level.map_or(6, |l| l.min(10)) as u8;
            Ok(miniz_oxide::deflate::compress_to_vec(data, l))
        }
        #[cfg(feature = "snappy")]
        Codec::Snappy => {
            let mut out = snap::raw::Encoder::new()
                .compress_vec(data)
                .map_err(|e| e.to_string())?;
            out.extend_from_slice(&crc32(data).to_be_bytes());
            Ok(out)
        }
        #[cfg(feature = "zstandard")]
        Codec::Zstandard => {
            let l = level.map_or(3, |l| l.clamp(1, 22) as i32);
            zstd::stream::encode_all(data, l).map_err(|e| e.to_string())
        }
        #[cfg(feature = "bzip2")]
        Codec::Bzip2 => {
            use std::io::Read;
            let l = bzip2::Compression::new(level.map_or(9, |l| l.clamp(1, 9)));
            let mut out = Vec::new();
            bzip2::read::BzEncoder::new(data, l)
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?;
            Ok(out)
        }
        #[cfg(feature = "xz")]
        Codec::Xz => {
            use std::io::Read;
            let mut out = Vec::new();
            liblzma::read::XzEncoder::new(data, level.map_or(6, |l| l.min(9)))
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?;
            Ok(out)
        }
        Codec::Custom => match custom {
            Some(c) => {
                let mut out = Vec::new();
                c.compress(data, &mut out)?;
                Ok(out)
            }
            None => Err("no codec".into()),
        },
        #[allow(unreachable_patterns)]
        other => Err(format!("codec {other} is not enabled in this build")),
    }
}

/// Output produced per decompression or compression step: 64 KiB.
pub(crate) const STEP: usize = 64 << 10;

enum DecKind {
    Null,
    Deflate(Box<miniz_oxide::inflate::core::DecompressorOxide>),
    #[cfg(feature = "zstandard")]
    Zstd(zstd::stream::raw::Decoder<'static>, usize),
    #[cfg(feature = "bzip2")]
    Bzip2(Box<bzip2::Decompress>),
    #[cfg(feature = "xz")]
    Xz(Box<liblzma::stream::Stream>),
    /// After an xz stream: its padding, checked `chunk` bytes per step
    /// (`pos` is the cursor; `.0` where the padding starts).
    #[cfg(feature = "xz")]
    XzPad(usize),
    /// Codecs without a streaming interface here (snappy, application
    /// codecs): the whole block in one step.
    /// Snappy raw format, decoded element by element (never allocating
    /// the advertised length up front), the CRC-32 checked in steps.
    #[cfg(feature = "snappy")]
    Snappy {
        expected: usize,
        crc: u32,
        /// Bytes still to emit from the current element: a literal
        /// (`offset == 0`, copied from the input at `pos`) or a
        /// back-reference `offset` bytes behind the output's end. Each step
        /// emits at most `chunk` bytes, so a 4 GiB literal or copy is spread
        /// over many steps.
        pending: usize,
        offset: usize,
    },
    Whole(Codec, Option<Arc<dyn BlockCodec>>),
}

/// One block being decompressed in steps of at most [`STEP`] bytes of
/// output (and as much input as that takes), so async readers can yield
/// between steps; the whole-block codecs are one step.
pub(crate) struct Decompressor {
    kind: DecKind,
    input: Vec<u8>,
    pos: usize,
    out: Vec<u8>,
    /// Bytes of `out` that hold output (deflate decodes into `out` in place).
    filled: usize,
    limit: usize,
    trailing: usize,
    done: bool,
    /// Work units per KiB of output, and output bytes per step.
    weight: u64,
    chunk: usize,
}

impl Decompressor {
    /// Starts decompressing `input` (the block's stored data), producing at
    /// most `limit` bytes.
    pub(crate) fn new(
        codec: Codec,
        custom: Option<&Arc<dyn BlockCodec>>,
        input: Vec<u8>,
        limit: usize,
        options: &crate::decode::DecodeOptions,
    ) -> Result<Decompressor, DecompressError> {
        #[allow(unused_variables)]
        let memory = options.max_codec_memory;
        #[allow(unused_variables)]
        let invalid = |e: &dyn fmt::Display| DecompressError::Invalid(e.to_string());
        let kind = match codec {
            Codec::Null => {
                if input.len() > limit {
                    return Err(DecompressError::TooBig);
                }
                DecKind::Null
            }
            Codec::Deflate => DecKind::Deflate(Box::default()),
            #[cfg(feature = "zstandard")]
            Codec::Zstandard => DecKind::Zstd(
                {
                    let mut d = zstd::stream::raw::Decoder::new().map_err(|e| invalid(&e))?;
                    // The largest window a frame may ask for: within the
                    // memory limit.
                    let log = (63 - memory.max(1 << 10).leading_zeros()).clamp(10, 31);
                    d.set_parameter(zstd::stream::raw::DParameter::WindowLogMax(log))
                        .map_err(|e| invalid(&e))?;
                    d
                },
                1,
            ),
            #[cfg(feature = "bzip2")]
            Codec::Bzip2 => DecKind::Bzip2(Box::new(bzip2::Decompress::new(false))),
            #[cfg(feature = "xz")]
            Codec::Xz => DecKind::Xz(Box::new(
                liblzma::stream::Stream::new_stream_decoder(memory, 0).map_err(|e| invalid(&e))?,
            )),
            #[cfg(feature = "snappy")]
            Codec::Snappy => {
                if input.len() < 4 {
                    return Err(DecompressError::Invalid(
                        "snappy block is shorter than its checksum".into(),
                    ));
                }
                let mut at = 0;
                let expected = snappy_varint(&input[..input.len() - 4], &mut at)?;
                if expected > limit as u64 {
                    return Err(DecompressError::TooBig);
                }
                let mut d = Decompressor {
                    kind: DecKind::Snappy {
                        expected: expected as usize,
                        crc: 0xFFFF_FFFF,
                        pending: 0,
                        offset: 0,
                    },
                    input,
                    pos: at,
                    out: Vec::new(),
                    filled: 0,
                    limit,
                    trailing: 0,
                    done: false,
                    weight: decompress_weight(codec),
                    chunk: chunk_for(decompress_weight(codec)),
                };
                d.out.clear();
                return Ok(d);
            }
            c => DecKind::Whole(c, custom.cloned()),
        };
        Ok(Decompressor {
            kind,
            input,
            pos: 0,
            out: Vec::new(),
            filled: 0,
            limit,
            trailing: 0,
            done: false,
            weight: decompress_weight(codec),
            chunk: chunk_for(decompress_weight(codec)),
        })
    }

    /// Room for the next step's output: at most [`STEP`] more bytes, and
    /// one past the limit (to tell "exactly the limit" from "more").
    /// One step: `Ok(true)` when the block is complete. Charges `work` one
    /// unit plus one per 64 bytes of input and output.
    pub(crate) fn step(&mut self, work: &mut u64) -> Result<bool, DecompressError> {
        if self.done {
            return Ok(true);
        }
        let (in0, out0) = (self.pos, self.filled);
        let r = self.run();
        // Weighted by the codec's cost per byte of output (and input, for
        // streams that produce little).
        let moved = (self.pos - in0).max(self.filled.saturating_sub(out0)) as u64;
        *work = work.saturating_sub(1 + moved * self.weight / 1024);
        if self.filled > self.limit {
            return Err(DecompressError::TooBig);
        }
        r
    }

    fn run(&mut self) -> Result<bool, DecompressError> {
        #[allow(unused_variables)]
        let invalid = |e: &dyn fmt::Display| DecompressError::Invalid(e.to_string());
        match &mut self.kind {
            DecKind::Null => {
                self.out = core::mem::take(&mut self.input);
                self.filled = self.out.len();
                self.done = true;
            }
            DecKind::Deflate(state) => {
                use miniz_oxide::inflate::TINFLStatus;
                use miniz_oxide::inflate::core::{decompress, inflate_flags};
                let room = {
                    let want = (self.filled + self.chunk).min(self.limit.saturating_add(1));
                    if self.out.len() < want {
                        self.out.resize(want, 0);
                    }
                    want
                };
                let end = (self.pos + self.chunk).min(self.input.len());
                let more = if end < self.input.len() {
                    inflate_flags::TINFL_FLAG_HAS_MORE_INPUT
                } else {
                    0
                };
                let (status, read, written) = decompress(
                    state,
                    &self.input[self.pos..end],
                    &mut self.out[..room],
                    self.filled,
                    inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF | more,
                );
                self.pos += read;
                self.filled += written;
                match status {
                    TINFLStatus::Done => {
                        self.trailing = self.input.len() - self.pos;
                        self.done = true;
                    }
                    TINFLStatus::HasMoreOutput => {
                        if self.filled > self.limit {
                            return Err(DecompressError::TooBig);
                        }
                    }
                    // More input is given in the next step.
                    TINFLStatus::NeedsMoreInput if more != 0 => {}
                    TINFLStatus::FailedCannotMakeProgress | TINFLStatus::NeedsMoreInput => {
                        return Err(DecompressError::Invalid("truncated stream".into()));
                    }
                    other => return Err(DecompressError::Invalid(format!("{other:?}"))),
                }
            }
            #[cfg(feature = "zstandard")]
            DecKind::Zstd(d, remaining) => {
                use zstd::stream::raw::Operation;
                if self.pos == self.input.len() && *remaining == 0 {
                    self.done = true;
                } else {
                    let room = (self.filled + self.chunk).min(self.limit.saturating_add(1));
                    if self.out.len() < room {
                        self.out.resize(room, 0);
                    }
                    let st = d
                        .run_on_buffers(
                            &self.input[self.pos..(self.pos + self.chunk).min(self.input.len())],
                            &mut self.out[self.filled..room],
                        )
                        .map_err(|e| invalid(&e))?;
                    self.pos += st.bytes_read;
                    self.filled += st.bytes_written;
                    *remaining = st.remaining;
                    if self.pos == self.input.len() && st.bytes_written == 0 {
                        if st.remaining != 0 {
                            return Err(DecompressError::Invalid("truncated stream".into()));
                        }
                        self.done = true;
                    }
                }
            }
            #[cfg(feature = "bzip2")]
            DecKind::Bzip2(d) => {
                let room = (self.filled + self.chunk).min(self.limit.saturating_add(1));
                if self.out.len() < room {
                    self.out.resize(room, 0);
                }
                let (i0, o0) = (d.total_in(), d.total_out());
                let st = d
                    .decompress(
                        &self.input[self.pos..(self.pos + self.chunk).min(self.input.len())],
                        &mut self.out[self.filled..room],
                    )
                    .map_err(|e| invalid(&e))?;
                let read = (d.total_in() - i0) as usize;
                let written = (d.total_out() - o0) as usize;
                self.pos += read;
                self.filled += written;
                if matches!(st, bzip2::Status::StreamEnd) {
                    self.trailing = self.input.len() - self.pos;
                    self.done = true;
                } else if read == 0 && written == 0 {
                    return Err(DecompressError::Invalid("truncated stream".into()));
                }
            }
            #[cfg(feature = "xz")]
            DecKind::Xz(d) => {
                let room = (self.filled + self.chunk).min(self.limit.saturating_add(1));
                if self.out.len() < room {
                    self.out.resize(room, 0);
                }
                let (i0, o0) = (d.total_in(), d.total_out());
                let st = d
                    .process(
                        &self.input[self.pos..(self.pos + self.chunk).min(self.input.len())],
                        &mut self.out[self.filled..room],
                        liblzma::stream::Action::Run,
                    )
                    .map_err(|e| invalid(&e))?;
                let read = (d.total_in() - i0) as usize;
                let written = (d.total_out() - o0) as usize;
                self.pos += read;
                self.filled += written;
                if matches!(st, liblzma::stream::Status::StreamEnd) {
                    // Stream padding (zero bytes, a multiple of four) is
                    // checked by `XzPad` in pieces.
                    let rest = self.input.len() - self.pos;
                    if rest % 4 != 0 {
                        self.trailing = rest;
                        self.done = true;
                    } else {
                        self.kind = DecKind::XzPad(self.pos);
                    }
                } else if read == 0 && written == 0 {
                    return Err(DecompressError::Invalid("truncated stream".into()));
                }
            }
            #[cfg(feature = "xz")]
            DecKind::XzPad(start) => {
                let end = (self.pos + self.chunk).min(self.input.len());
                match self.input[self.pos..end].iter().position(|&b| b != 0) {
                    // Not padding: the rest is trailing data.
                    Some(_) => {
                        self.trailing = self.input.len() - *start;
                        self.done = true;
                    }
                    None => {
                        self.pos = end;
                        if end == self.input.len() {
                            self.done = true;
                        }
                    }
                }
            }
            #[cfg(feature = "snappy")]
            DecKind::Snappy {
                expected,
                crc,
                pending,
                offset,
            } => {
                let invalid =
                    |m: &str| DecompressError::Invalid(format!("invalid snappy data ({m})"));
                let body_end = self.input.len() - 4;
                let goal = self.out.len() + self.chunk;
                let start = self.out.len();
                loop {
                    if *pending > 0 {
                        let n = (*pending).min(goal - self.out.len());
                        if *offset == 0 {
                            self.out
                                .extend_from_slice(&self.input[self.pos..self.pos + n]);
                            self.pos += n;
                        } else {
                            let from = self.out.len() - *offset;
                            if *offset >= n {
                                self.out.extend_from_within(from..from + n);
                            } else {
                                for i in 0..n {
                                    let b = self.out[from + i];
                                    self.out.push(b);
                                }
                            }
                        }
                        *pending -= n;
                    }
                    if *pending > 0 || self.out.len() >= goal || self.pos >= body_end {
                        break;
                    }
                    let t = self.input[self.pos];
                    self.pos += 1;
                    let take = |pos: &mut usize, n: usize| -> Result<u64, DecompressError> {
                        let b = self
                            .input
                            .get(*pos..*pos + n)
                            .filter(|_| *pos + n <= body_end)
                            .ok_or_else(|| invalid("truncated element"))?;
                        *pos += n;
                        Ok(b.iter().rev().fold(0u64, |a, &x| (a << 8) | u64::from(x)))
                    };
                    let (len, off) = match t & 3 {
                        0 => {
                            let mut len = u64::from(t >> 2);
                            if len >= 60 {
                                len = take(&mut self.pos, (len - 59) as usize)?;
                            }
                            let len = len as usize + 1;
                            if self.pos + len > body_end {
                                return Err(invalid("truncated literal"));
                            }
                            (len, 0)
                        }
                        1 => {
                            let len = 4 + usize::from((t >> 2) & 7);
                            let off = (u64::from(t >> 5) << 8) | take(&mut self.pos, 1)?;
                            (len, off as usize)
                        }
                        2 => (1 + usize::from(t >> 2), take(&mut self.pos, 2)? as usize),
                        _ => (1 + usize::from(t >> 2), take(&mut self.pos, 4)? as usize),
                    };
                    if t & 3 != 0 && (off == 0 || off > self.out.len()) {
                        return Err(invalid("copy offset out of range"));
                    }
                    if self.out.len() + len > *expected {
                        return Err(invalid("more output than advertised"));
                    }
                    *pending = len;
                    *offset = off;
                }
                *crc = crc32_update(*crc, &self.out[start..]);
                self.filled = self.out.len();
                if self.pos >= body_end && *pending == 0 {
                    if self.out.len() != *expected {
                        return Err(invalid("less output than advertised"));
                    }
                    let sum = &self.input[body_end..];
                    let want = u32::from_be_bytes([sum[0], sum[1], sum[2], sum[3]]);
                    if *crc ^ 0xFFFF_FFFF != want {
                        return Err(DecompressError::Invalid(
                            "snappy block checksum mismatch".into(),
                        ));
                    }
                    self.done = true;
                }
            }
            DecKind::Whole(codec, custom) => {
                let p = decompress_whole(*codec, custom.as_ref(), &self.input, self.limit)?;
                self.trailing = p.trailing;
                self.out = p.data.into_owned();
                self.filled = self.out.len();
                self.done = true;
            }
        }
        Ok(self.done)
    }

    /// The output and the trailing input bytes, once done.
    pub(crate) fn finish(mut self) -> (Vec<u8>, usize) {
        self.out.truncate(self.filled);
        (self.out, self.trailing)
    }
}

enum ComKind {
    Null,
    Deflate(Box<miniz_oxide::deflate::core::CompressorOxide>),
    #[cfg(feature = "zstandard")]
    Zstd(zstd::stream::raw::Encoder<'static>, bool),
    #[cfg(feature = "bzip2")]
    Bzip2(Box<bzip2::Compress>),
    #[cfg(feature = "xz")]
    Xz(Box<liblzma::stream::Stream>),
    /// Codecs without a streaming interface here: one step.
    /// Snappy raw format: each 64 KiB of input compressed on its own and
    /// the element streams joined (an element only refers back within its
    /// own 64 KiB, so the joined stream decodes to the whole input).
    #[cfg(feature = "snappy")]
    Snappy {
        crc: u32,
        started: bool,
    },
    Whole(Codec, Option<Arc<dyn BlockCodec>>, Option<u32>),
}

/// One block being compressed in steps of at most [`STEP`] bytes of input
/// and output; the whole-block codecs are one step.
pub(crate) struct Compressor {
    kind: ComKind,
    input: Vec<u8>,
    pos: usize,
    out: Vec<u8>,
    done: bool,
    /// Work units per KiB of input, and input bytes per step.
    weight: u64,
    chunk: usize,
}

impl Compressor {
    /// Starts compressing `input`. `level` as in [`compress`].
    pub(crate) fn new(
        codec: Codec,
        custom: Option<&Arc<dyn BlockCodec>>,
        input: Vec<u8>,
        level: Option<u32>,
    ) -> Result<Compressor, String> {
        let kind = match codec {
            Codec::Null => ComKind::Null,
            Codec::Deflate => {
                use miniz_oxide::deflate::core::{
                    CompressorOxide, create_comp_flags_from_zip_params,
                };
                let l = level.map_or(6, |l| l.min(10)) as i32;
                ComKind::Deflate(Box::new(CompressorOxide::new(
                    create_comp_flags_from_zip_params(l, -15, 0),
                )))
            }
            #[cfg(feature = "zstandard")]
            Codec::Zstandard => {
                let l = level.map_or(3, |l| l.clamp(1, 22) as i32);
                ComKind::Zstd(
                    zstd::stream::raw::Encoder::new(l).map_err(|e| e.to_string())?,
                    false,
                )
            }
            #[cfg(feature = "bzip2")]
            Codec::Bzip2 => ComKind::Bzip2(Box::new(bzip2::Compress::new(
                bzip2::Compression::new(level.map_or(9, |l| l.clamp(1, 9))),
                30,
            ))),
            #[cfg(feature = "xz")]
            Codec::Xz => ComKind::Xz(Box::new(
                liblzma::stream::Stream::new_easy_encoder(
                    level.map_or(6, |l| l.min(9)),
                    liblzma::stream::Check::Crc64,
                )
                .map_err(|e| e.to_string())?,
            )),
            #[cfg(feature = "snappy")]
            Codec::Snappy => ComKind::Snappy {
                crc: 0xFFFF_FFFF,
                started: false,
            },
            c if c == Codec::Custom || c.is_supported() => {
                ComKind::Whole(c, custom.cloned(), level)
            }
            other => return Err(format!("codec {other} is not enabled in this build")),
        };
        let weight = compress_weight(codec, level);
        Ok(Compressor {
            kind,
            input,
            pos: 0,
            out: Vec::new(),
            done: false,
            weight,
            chunk: chunk_for(weight),
        })
    }

    /// One step: `Ok(true)` when complete. Charges `work` one unit plus one
    /// per 64 bytes of input and output.
    pub(crate) fn step(&mut self, work: &mut u64) -> Result<bool, String> {
        if self.done {
            return Ok(true);
        }
        let (i0, o0) = (self.pos, self.out.len());
        let r = self.run();
        // Finishing steps (no input) still do work: charge their output.
        let moved = (self.pos - i0).max(self.out.len().saturating_sub(o0)) as u64;
        *work = work.saturating_sub(1 + moved.max(1024) * self.weight / 1024);
        r
    }

    fn run(&mut self) -> Result<bool, String> {
        let chunk_end = (self.pos + self.chunk).min(self.input.len());
        let last = chunk_end == self.input.len();
        let mut buf = vec![0u8; STEP];
        match &mut self.kind {
            ComKind::Null => {
                self.out = core::mem::take(&mut self.input);
                self.done = true;
            }
            ComKind::Deflate(d) => {
                use miniz_oxide::deflate::core::{TDEFLFlush, TDEFLStatus, compress};
                let flush = if last {
                    TDEFLFlush::Finish
                } else {
                    TDEFLFlush::None
                };
                let (status, read, written) =
                    compress(d, &self.input[self.pos..chunk_end], &mut buf, flush);
                self.pos += read;
                self.out.extend_from_slice(&buf[..written]);
                match status {
                    TDEFLStatus::Done => self.done = true,
                    TDEFLStatus::Okay => {}
                    other => return Err(format!("deflate failed ({other:?})")),
                }
            }
            #[cfg(feature = "zstandard")]
            ComKind::Zstd(e, finishing) => {
                use zstd::stream::raw::{Operation, OutBuffer};
                if !*finishing {
                    let st = e
                        .run_on_buffers(&self.input[self.pos..chunk_end], &mut buf)
                        .map_err(|x| x.to_string())?;
                    self.pos += st.bytes_read;
                    self.out.extend_from_slice(&buf[..st.bytes_written]);
                    if self.pos == self.input.len() {
                        *finishing = true;
                    }
                } else {
                    let mut ob = OutBuffer::around(&mut buf[..]);
                    let left = e.finish(&mut ob, true).map_err(|x| x.to_string())?;
                    let n = ob.pos();
                    self.out.extend_from_slice(&buf[..n]);
                    if left == 0 {
                        self.done = true;
                    }
                }
            }
            #[cfg(feature = "bzip2")]
            ComKind::Bzip2(c) => {
                let action = if self.pos == self.input.len() {
                    bzip2::Action::Finish
                } else {
                    bzip2::Action::Run
                };
                let (i0, o0) = (c.total_in(), c.total_out());
                let st = c
                    .compress(&self.input[self.pos..chunk_end], &mut buf, action)
                    .map_err(|x| x.to_string())?;
                self.pos += (c.total_in() - i0) as usize;
                let n = (c.total_out() - o0) as usize;
                self.out.extend_from_slice(&buf[..n]);
                if matches!(st, bzip2::Status::StreamEnd) {
                    self.done = true;
                }
            }
            #[cfg(feature = "xz")]
            ComKind::Xz(c) => {
                let action = if self.pos == self.input.len() {
                    liblzma::stream::Action::Finish
                } else {
                    liblzma::stream::Action::Run
                };
                let (i0, o0) = (c.total_in(), c.total_out());
                let st = c
                    .process(&self.input[self.pos..chunk_end], &mut buf, action)
                    .map_err(|x| x.to_string())?;
                self.pos += (c.total_in() - i0) as usize;
                let n = (c.total_out() - o0) as usize;
                self.out.extend_from_slice(&buf[..n]);
                if matches!(st, liblzma::stream::Status::StreamEnd) {
                    self.done = true;
                }
            }
            #[cfg(feature = "snappy")]
            ComKind::Snappy { crc, started } => {
                if !*started {
                    *started = true;
                    let mut n = self.input.len() as u64;
                    while n >= 0x80 {
                        self.out.push((n as u8) | 0x80);
                        n >>= 7;
                    }
                    self.out.push(n as u8);
                }
                let chunk = &self.input[self.pos..chunk_end];
                if !chunk.is_empty() {
                    let z = snap::raw::Encoder::new()
                        .compress_vec(chunk)
                        .map_err(|e| e.to_string())?;
                    // Drop the chunk's own length preamble.
                    let mut at = 0;
                    while z.get(at).is_some_and(|b| b & 0x80 != 0) {
                        at += 1;
                    }
                    self.out.extend_from_slice(z.get(at + 1..).unwrap_or(&[]));
                    *crc = crc32_update(*crc, chunk);
                    self.pos = chunk_end;
                }
                if self.pos == self.input.len() {
                    self.out
                        .extend_from_slice(&(*crc ^ 0xFFFF_FFFF).to_be_bytes());
                    self.done = true;
                }
            }
            ComKind::Whole(codec, custom, level) => {
                self.out = compress(*codec, custom.as_ref(), &self.input, *level)?;
                self.done = true;
            }
        }
        Ok(self.done)
    }

    /// The compressed block, once done.
    pub(crate) fn finish(self) -> Vec<u8> {
        self.out
    }
}

/// The decoder memory a block written with `codec` at `level` needs
/// (`xz`: the preset's dictionary plus 1 MiB; `zstandard`: the level's
/// window), for writers to stay within their readers' codec memory limit.
pub(crate) fn decoder_memory(codec: Codec, level: Option<u32>) -> u64 {
    match codec {
        Codec::Xz => {
            const DICT: [u64; 10] = [
                256 << 10,
                1 << 20,
                2 << 20,
                4 << 20,
                4 << 20,
                8 << 20,
                8 << 20,
                16 << 20,
                32 << 20,
                64 << 20,
            ];
            DICT[level.map_or(6, |l| l.min(9)) as usize] + (1 << 20)
        }
        Codec::Zstandard => {
            // zstd's window logs per level for inputs of unknown size.
            const LOG: [u32; 23] = [
                21, 19, 20, 21, 21, 21, 21, 21, 22, 22, 22, 22, 22, 22, 22, 22, 22, 23, 23, 23, 25,
                26, 27,
            ];
            1u64 << LOG[level.map_or(3, |l| l.clamp(1, 22)) as usize]
        }
        _ => 0,
    }
}

/// Work units in one async poll: about 10 ms of codec work in an optimised
/// build at the costs below. (Re-exported as `POLL_WORK`.)
pub(crate) const POLL_WORK: u64 = 1 << 17;

/// Bytes per codec step for a codec costing `weight` units per KiB: a
/// quarter of a poll, between 1 KiB and 64 KiB.
fn chunk_for(weight: u64) -> usize {
    let kib = (POLL_WORK / 4 / weight.max(1)).clamp(1, 64) as usize;
    kib << 10
}

/// Work units per KiB of output when decompressing (measured throughput
/// in an optimised build, scaled so that `POLL_WORK` is about 10 ms).
fn decompress_weight(codec: Codec) -> u64 {
    match codec {
        Codec::Null => 16,
        Codec::Deflate => 48,
        Codec::Snappy => 40,
        Codec::Zstandard => 16,
        Codec::Bzip2 => 640,
        Codec::Xz => 256,
        Codec::Custom => 64,
    }
}

/// Work units per KiB of input when compressing at `level`.
fn compress_weight(codec: Codec, level: Option<u32>) -> u64 {
    match codec {
        Codec::Null => 16,
        Codec::Deflate => match level.unwrap_or(6) {
            0..=3 => 128,
            4..=6 => 512,
            _ => 2048,
        },
        Codec::Snappy => 32,
        Codec::Zstandard => match level.unwrap_or(3) {
            0..=3 => 64,
            4..=9 => 256,
            10..=15 => 1024,
            16..=19 => 8192,
            _ => 16384,
        },
        Codec::Bzip2 => 1024,
        Codec::Xz => match level.unwrap_or(6) {
            0..=3 => 2048,
            4..=6 => 8192,
            _ => 16384,
        },
        Codec::Custom => 64,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn every_enabled_codec_round_trips_within_limits() {
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        for c in [
            Codec::Null,
            Codec::Deflate,
            Codec::Snappy,
            Codec::Zstandard,
            Codec::Bzip2,
            Codec::Xz,
        ] {
            if !c.is_supported() {
                assert!(compress(c, None, &data, None).is_err());
                continue;
            }
            let z = compress(c, None, &data, None).unwrap();
            let p = decompress(c, None, &z, data.len()).unwrap();
            assert_eq!(&*p.data, &data[..], "{c}");
            assert_eq!(p.trailing, 0);
            assert!(matches!(
                decompress(c, None, &z, data.len() - 1),
                Err(DecompressError::TooBig)
            ));
            assert_eq!(Codec::from_name(c.name().as_bytes()), Some(c));
        }
    }
}
