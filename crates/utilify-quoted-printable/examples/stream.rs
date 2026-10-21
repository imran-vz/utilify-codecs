//! Encodes standard input as Quoted-Printable to standard output, or
//! decodes it with `--decode` (add `--lenient` for lenient decoding).
//!
//! `cargo run --example stream < message.txt`

use std::io::{self, Write};

use utilify_quoted_printable::{DecodeOptions, DecoderReader, EncoderWriter};

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    if args.iter().any(|a| a == "--decode") {
        let options = if args.iter().any(|a| a == "--lenient") {
            DecodeOptions::LENIENT
        } else {
            DecodeOptions::STRICT
        };
        io::copy(
            &mut DecoderReader::with_options(stdin, options),
            &mut stdout,
        )?;
    } else {
        let mut writer = EncoderWriter::new(&mut stdout);
        io::copy(&mut io::BufReader::new(stdin), &mut writer)?;
        writer.finish()?;
    }
    stdout.flush()
}
