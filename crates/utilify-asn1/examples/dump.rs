//! Dump a DER/BER file.
//!
//!     cargo run --example dump -- path/to/file.der [ber|cer]
use utilify_asn1::{DecodeOptions, DumpOptions, dump_bytes};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: dump <file> [ber|cer]");
        std::process::exit(2);
    };
    let bytes = std::fs::read(path)?;
    let opts = if args.iter().any(|a| a == "ber") {
        DecodeOptions::ber()
    } else if args.iter().any(|a| a == "cer") {
        DecodeOptions::cer()
    } else {
        DecodeOptions::der()
    };
    print!(
        "{}",
        dump_bytes(
            &bytes,
            &opts.detect_encapsulated(true),
            &DumpOptions::default()
        )?
    );
    Ok(())
}
