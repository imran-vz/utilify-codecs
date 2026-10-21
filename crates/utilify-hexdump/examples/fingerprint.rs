//! Byte fields stored as hex strings in JSON with the serde helpers.
//!
//! `cargo run --example fingerprint --features serde`

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
struct Host {
    name: String,
    /// `aa:bb:...`, as `ssh-keygen -l` and certificate viewers show it.
    #[serde(with = "utilify_hexdump::serde::colon")]
    fingerprint: [u8; 16],
    /// `001122...`.
    #[serde(with = "utilify_hexdump::serde::hex")]
    token: Vec<u8>,
}

fn main() {
    let host = Host {
        name: "example".into(),
        fingerprint: *b"\x5d\x41\x40\x2a\xbc\x4b\x2a\x76\xb9\x71\x9d\x91\x10\x17\xc5\x92",
        token: vec![0x00, 0x11, 0x22],
    };
    let json = serde_json::to_string_pretty(&host).unwrap_or_default();
    println!("{json}");
    match serde_json::from_str::<Host>(&json.replace("5d:", "5g:")) {
        Ok(h) => println!("{h:?}"),
        Err(e) => println!("rejected: {e}"),
    }
}
