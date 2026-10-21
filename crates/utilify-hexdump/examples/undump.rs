//! Turns a hex dump on standard input back into bytes on standard output.
//!
//! With a layout argument (`hexdump`, `xxd`) the dump is streamed line by
//! line; without one, the text is read (up to 64 MiB) and its format
//! detected.
//!
//! `xxd file | cargo run --example undump -- xxd > copy`

use std::io::{self, BufReader, Read, Write};
use utilify_hexdump::{DumpReader, Error, Layout, ParseOptions, parse_auto_with};

fn main() -> Result<(), Error> {
    // A stream expands `*` repeats lazily, so it needs no output limit; the
    // detected path builds the bytes in memory and keeps one (1 GiB).
    let stream_opts = ParseOptions::new()
        .max_len(usize::MAX)
        .any_start_offset(true);
    let opts = stream_opts.max_len(1 << 30);
    let mut out = io::stdout().lock();
    let layout = match std::env::args().nth(1).as_deref() {
        Some("xxd") => Some(Layout::xxd()),
        Some("hexdump") => Some(Layout::hexdump_canonical()),
        _ => None,
    };
    match layout {
        Some(l) => {
            let mut r = DumpReader::new(BufReader::new(io::stdin().lock()), l, stream_opts)?;
            io::copy(&mut r, &mut out)?;
        }
        None => {
            let mut text = String::new();
            io::stdin()
                .lock()
                .take(64 << 20)
                .read_to_string(&mut text)?;
            out.write_all(&parse_auto_with(&text, &opts)?.data)?;
        }
    }
    out.flush()?;
    Ok(())
}
