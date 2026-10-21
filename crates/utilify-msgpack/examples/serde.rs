//! Serde: structs as maps or arrays, enums, borrowed strings, timestamps.
//!
//! `cargo run --example serde --features serde`

use serde::{Deserialize, Serialize};
use utilify_msgpack::{EncodeOptions, Timestamp, from_slice, to_vec, to_vec_with};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum Level {
    Info,
    Warn { code: u16 },
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Log<'a> {
    #[serde(borrow)]
    message: &'a str,
    level: Level,
    at: Timestamp,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let log = Log {
        message: "disk almost full",
        level: Level::Warn { code: 507 },
        at: Timestamp::from_seconds(1_700_000_000),
    };
    let named = to_vec(&log)?;
    let compact = to_vec_with(&log, &EncodeOptions::COMPACT)?;
    println!("named:   {} bytes {named:02x?}", named.len());
    println!("compact: {} bytes {compact:02x?}", compact.len());
    let back: Log = from_slice(&named)?;
    assert_eq!(back, log);
    assert_eq!(from_slice::<Log>(&compact)?, log);
    let _ = Level::Info;
    println!("{back:?}");
    Ok(())
}
