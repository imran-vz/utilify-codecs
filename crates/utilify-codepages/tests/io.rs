//! The std::io adapters.
#![allow(clippy::panic, clippy::unwrap_used, missing_docs)]
#![cfg(feature = "std")]

use std::io::{self, BufRead, Read, Write};

use utilify_codepages::{CodePage, DecodeReader, EncodeWriter, Error, OnError, Options};

/// Hands out at most `n` bytes per read, and `Interrupted` every other call.
struct Trickle<'a> {
    data: &'a [u8],
    n: usize,
    flip: bool,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.flip = !self.flip;
        if self.flip {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let k = self.n.min(buf.len()).min(self.data.len());
        buf[..k].copy_from_slice(&self.data[..k]);
        self.data = &self.data[k..];
        Ok(k)
    }
}

/// Accepts at most `n` bytes per write, and `Interrupted` every other call.
struct Short {
    data: Vec<u8>,
    n: usize,
    flip: bool,
}

impl Write for Short {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.flip = !self.flip;
        if self.flip {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let k = self.n.min(buf.len());
        self.data.extend_from_slice(&buf[..k]);
        Ok(k)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const TEXT: &str = "Grüße, 日本語 テキスト ｱ 한국어 中文 + ~ 😀\nline two\r\n";

#[test]
fn reader_matches_one_shot_for_every_page() {
    for cp in CodePage::all() {
        let bytes = cp.encode(TEXT, &Options::REPLACE).unwrap().into_owned();
        let want = cp.decode(&bytes, &Options::STRICT).unwrap().into_owned();
        for n in [1, 2, 3, 7, 100] {
            let src = Trickle {
                data: &bytes,
                n,
                flip: false,
            };
            let mut r = DecodeReader::with_capacity(16, src, cp.decoder(Options::STRICT));
            let mut got = String::new();
            loop {
                match r.read_to_string(&mut got) {
                    Ok(_) => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => panic!("{cp}: {e}"),
                }
            }
            assert_eq!(got, want, "{cp} n={n}");
        }
    }
}

#[test]
fn writer_matches_one_shot_for_every_page() {
    for cp in CodePage::all() {
        let want = cp.encode(TEXT, &Options::REPLACE).unwrap().into_owned();
        for n in [1, 3, 64] {
            let mut w = EncodeWriter::with_capacity(
                16,
                Short {
                    data: Vec::new(),
                    n,
                    flip: false,
                },
                cp.encoder(Options::REPLACE),
            );
            // Split the UTF-8 anywhere, including inside characters.
            for chunk in TEXT.as_bytes().chunks(n) {
                let mut rest = chunk;
                while !rest.is_empty() {
                    match w.write(rest) {
                        Ok(k) => rest = &rest[k..],
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => panic!("{cp}: {e}"),
                    }
                }
            }
            let got = loop {
                // finish() consumes the writer; retry with flush first on Interrupted.
                match w.flush() {
                    Ok(()) => break w.finish().unwrap().data,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => panic!("{e}"),
                }
            };
            assert_eq!(got, want, "{cp} n={n}");
        }
    }
}

#[test]
fn reader_errors_after_the_text_before_them() {
    let cp = CodePage::new(65001).unwrap();
    let mut r = DecodeReader::new(&b"good\xFFrest"[..], cp.decoder(Options::STRICT));
    let mut buf = [0u8; 64];
    assert_eq!(r.read(&mut buf).unwrap(), 4);
    let e = r.read(&mut buf).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    let inner = e.get_ref().and_then(|i| i.downcast_ref::<Error>()).unwrap();
    assert_eq!(
        inner,
        &Error::Undecodable {
            code_page: 65001,
            position: 4,
            length: 1
        }
    );
    // Lines work through BufRead.
    let r = DecodeReader::new(&b"a\nb\n"[..], cp.decoder(Options::STRICT));
    assert_eq!(
        r.lines().map(Result::unwrap).collect::<Vec<_>>(),
        ["a", "b"]
    );
}

#[test]
fn writer_errors() {
    let ascii = CodePage::new(20127).unwrap();
    let mut w = EncodeWriter::new(Vec::new(), ascii.encoder(Options::STRICT));
    let e = w.write_all("aé".as_bytes()).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    assert!(
        e.get_ref()
            .and_then(|i| i.downcast_ref::<Error>())
            .is_some()
    );
    let mut w = EncodeWriter::new(Vec::new(), ascii.encoder(Options::STRICT));
    assert_eq!(
        w.write(b"\xFFabc").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    let mut w = EncodeWriter::new(Vec::new(), ascii.encoder(Options::STRICT));
    w.write_all(b"ok\xC3").unwrap();
    assert_eq!(w.finish().unwrap_err().kind(), io::ErrorKind::InvalidData);
    // fmt::Write and drop-finishing.
    let mut out = Vec::new();
    {
        let utf7 = CodePage::new(65000).unwrap();
        let mut w = EncodeWriter::new(
            &mut out,
            utf7.encoder(Options::new().with_on_error(OnError::Replace)),
        );
        std::fmt::Write::write_str(&mut w, "a\u{263A}").unwrap();
    }
    assert_eq!(out, b"a+Jjo-");
}
