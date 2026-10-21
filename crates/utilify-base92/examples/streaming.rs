//! Encode stdin to stdout, or decode with `--decode`, in bounded memory.
//!
//! ```text
//! echo -n 'hello world' | cargo run --example streaming
//! echo -n 'Fc_$aOTdKnsM*k' | cargo run --example streaming -- --decode
//! ```

use std::io::{self, Write};

use utilify_base92::{DecoderReader, EncoderWriter, Options};

fn main() -> io::Result<()> {
    let decode = std::env::args().any(|a| a == "--decode");
    let stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    if decode {
        // Tolerate the trailing newline a shell adds.
        let opts = Options::SPEC.ignore_whitespace(true);
        io::copy(&mut DecoderReader::with_options(stdin, opts), &mut stdout)?;
    } else {
        let mut enc = EncoderWriter::new(stdout);
        io::copy(&mut { stdin }, &mut enc)?;
        let mut stdout = enc.finish()?;
        writeln!(stdout)?;
    }
    Ok(())
}
