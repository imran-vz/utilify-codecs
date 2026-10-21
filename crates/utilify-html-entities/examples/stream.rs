//! Decoding a large HTML text file in bounded memory with `std::io`.
//!
//! Run with `cargo run --example stream < file.html`; reads standard input and
//! writes the decoded text to standard output.

use std::io::{self, Write};
use utilify_html_entities::{DecodeOptions, io::DecoderReader};

fn main() -> io::Result<()> {
    let stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    // Recover like a browser; use DecodeOptions::STRICT to stop at the first
    // parse error (it surfaces as io::ErrorKind::InvalidData).
    let mut reader = DecoderReader::new(stdin, DecodeOptions::RECOVER);
    io::copy(&mut reader, &mut stdout)?;
    stdout.flush()
}
