//! Whole-input `Read` / `Write` helpers with a bounded input size.
//!
//! `echo -n hello | cargo run -p utilify-base62 --example io_helpers`

use std::io::{self, Read};

use utilify_base62::Options;

fn main() -> io::Result<()> {
    // Accept at most 4 KiB of raw input from stdin. `max_input_len` limits
    // Base62 text, so the raw cap is enforced on the reader and the text
    // limit is derived from it with `max_encoded_len`; encoder and decoder
    // share that text limit, so whatever is encoded also decodes.
    let raw_limit: usize = 4096;
    let text_limit = Options::new()
        .max_encoded_len(raw_limit)
        .unwrap_or(usize::MAX);
    let opts = Options::new().with_max_input_len(text_limit);

    let mut input = Vec::new();
    io::stdin()
        .take(u64::try_from(raw_limit).unwrap_or(u64::MAX))
        .read_to_end(&mut input)?;
    let text = opts.encode_from_reader(&input[..])?;
    println!("{text}");
    let mut back = Vec::new();
    opts.decode_to_writer(&text, &mut back)?;
    assert_eq!(back, input);
    Ok(())
}
