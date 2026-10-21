//! Arbitrary bytes through every reader (slice, `io::Read` with chunk
//! sizes taken from the input, the tokio-util codec): the same records and
//! the same errors at the same positions, within the limits.
#![no_main]

use bytes::BytesMut;
use libfuzzer_sys::fuzz_target;
use tokio_util::codec::Decoder;
use utilify_csv::codec::CsvCodec;
use utilify_csv::{ByteRecord, Error, ReadOptions, Reader, SliceReader, Terminator, WriteOptions};

struct Chunks<'a> {
    data: &'a [u8],
    size: usize,
}

impl std::io::Read for Chunks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.size.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn slice(data: &[u8], opts: &ReadOptions, text: bool) -> Result<Vec<ByteRecord>, Error> {
    let mut r = SliceReader::new(data, opts)?;
    let mut out = Vec::new();
    if text {
        let mut rec = utilify_csv::StringRecord::new();
        while r.read_record(&mut rec)? {
            out.push(rec.clone().into_byte_record());
        }
    } else {
        let mut rec = ByteRecord::new();
        while r.read_byte_record(&mut rec)? {
            out.push(rec.clone());
        }
    }
    Ok(out)
}

fn streamed(
    data: &[u8],
    size: usize,
    opts: &ReadOptions,
    text: bool,
) -> Result<Vec<ByteRecord>, Error> {
    let mut r = Reader::new(Chunks { data, size }, opts)?;
    let mut out = Vec::new();
    if text {
        let mut rec = utilify_csv::StringRecord::new();
        while r.read_record(&mut rec)? {
            out.push(rec.clone().into_byte_record());
        }
    } else {
        let mut rec = ByteRecord::new();
        while r.read_byte_record(&mut rec)? {
            out.push(rec.clone());
        }
    }
    Ok(out)
}

fn codec(data: &[u8], size: usize, opts: &ReadOptions) -> Result<Vec<ByteRecord>, Error> {
    // The writer's line ending must end a record for the reader.
    let ending = match opts.record_terminator() {
        Terminator::Char(c) => utilify_csv::LineEnding::Char(c),
        _ => utilify_csv::LineEnding::CrLf,
    };
    let mut c = CsvCodec::new(opts, &WriteOptions::RFC4180.line_ending(ending))?;
    let mut buf = BytesMut::new();
    let mut out = Vec::new();
    for chunk in data.chunks(size) {
        buf.extend_from_slice(chunk);
        while let Some(r) = c.decode(&mut buf)? {
            out.push(r.into_byte_record());
        }
    }
    while let Some(r) = c.decode_eof(&mut buf)? {
        out.push(r.into_byte_record());
    }
    Ok(out)
}

fuzz_target!(|data: &[u8]| {
    let Some((&[a, b], data)) = data.split_first_chunk::<2>() else {
        return;
    };
    let opts = ReadOptions::RFC4180
        .has_headers(false)
        .delimiters(&[[',', ';', '\t', 'é'][usize::from(a % 4)]])
        .quote([Some('"'), Some('\''), None][usize::from((a >> 2) % 3)])
        .terminator(match (a >> 4) % 3 {
            0 => Terminator::CrLf,
            1 => Terminator::Any,
            _ => Terminator::Char('#'),
        })
        .comment(if a & 0x80 != 0 { Some('!') } else { None })
        .flexible(b & 1 != 0)
        .lenient_quotes(b & 2 != 0)
        .strip_bom(b & 4 != 0)
        .ascii_only(b & 8 != 0)
        .skip_empty_lines(b & 16 != 0)
        .allow_control_chars(b & 32 != 0)
        .max_record_len(if b & 64 != 0 { 16 } else { 1 << 20 })
        .max_fields(if b & 128 != 0 { 3 } else { 1 << 20 });
    if opts.validate().is_err() {
        return;
    }
    let size = usize::from(b % 7) + 1;
    for text in [false, true] {
        let want = slice(data, &opts, text);
        assert_eq!(streamed(data, size, &opts, text), want);
        if text {
            assert_eq!(codec(data, size, &opts), want);
        }
        if let Ok(records) = &want {
            for r in records {
                assert!(r.as_slice().len() <= opts.record_len_limit());
                assert!(r.len() <= opts.fields_limit().max(1));
            }
        }
    }
});
