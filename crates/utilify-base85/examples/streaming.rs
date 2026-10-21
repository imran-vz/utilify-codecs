//! Encode stdin to Ascii85 (`<~ … ~>`, 76-column lines) on stdout, or decode
//! with `--decode`, in constant memory.
//!
//! ```sh
//! echo hello | cargo run --example streaming | cargo run --example streaming -- --decode
//! ```

use std::io::{self, Read, Write};

use utilify_base85::{DecoderReader, EncoderWriter, Error, Options};

fn main() -> io::Result<()> {
    let decode = std::env::args().any(|a| a == "--decode");
    let stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    if decode {
        let mut r = DecoderReader::new(stdin, Options::ADOBE)?;
        if let Err(e) = io::copy(&mut r, &mut stdout) {
            // Codec errors carry the offset in the input.
            return match Error::try_from(e) {
                Ok(codec) => Err(io::Error::other(format!("bad input: {codec}"))),
                Err(io) => Err(io),
            };
        }
    } else {
        let mut w = EncoderWriter::new(&mut stdout, Options::ADOBE.line_width(76))?;
        let mut input = stdin;
        let mut buf = [0u8; 8192];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
        }
        w.finish()?;
        writeln!(stdout)?;
    }
    Ok(())
}
