//! Dumps standard input to standard output as it arrives, like
//! `hexdump -C` (or `xxd` with the argument `xxd`).
//!
//! `cargo run --example dump -- xxd < file`

use std::io::{self, Read, Write};
use utilify_hexdump::{DumpWriter, Layout};

fn main() -> io::Result<()> {
    let layout = match std::env::args().nth(1).as_deref() {
        Some("xxd") => Layout::xxd(),
        _ => Layout::hexdump_canonical(),
    };
    let mut w = DumpWriter::new(io::stdout().lock(), layout)?;
    let mut input = io::stdin().lock();
    let mut buf = [0u8; 4096];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n])?;
        // Complete lines appear as soon as they are formatted.
        w.flush()?;
    }
    w.finish()?.flush()
}
