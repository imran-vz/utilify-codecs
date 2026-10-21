//! Rust types to and from AMF with serde.

use serde::{Deserialize, Serialize};
use utilify_amf::{Date, amf0, amf3};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Player {
    name: String,
    score: u32,
    joined: Date,
    #[serde(with = "serde_bytes")]
    avatar: Vec<u8>,
    tags: Vec<String>,
}

fn main() -> Result<(), utilify_amf::Error> {
    let players = vec![
        Player {
            name: "ada".into(),
            score: 10,
            joined: Date::from_millis(1.7e12),
            avatar: vec![1, 2, 3],
            tags: vec!["admin".into()],
        },
        Player {
            name: "bob".into(),
            score: 7,
            joined: Date::from_millis(1.71e12),
            avatar: vec![],
            tags: vec!["admin".into(), "new".into()],
        },
    ];

    // AMF 3: structs are objects with sealed traits; the second player
    // reuses them by reference, and "admin" is sent once.
    let bytes = amf3::to_vec(&players)?;
    println!("AMF 3: {} bytes", bytes.len());
    let back: Vec<Player> = amf3::from_slice(&bytes)?;
    assert_eq!(back, players);

    // AMF 0: anonymous objects, numbers as doubles.
    let bytes = amf0::to_vec(&players)?;
    println!("AMF 0: {} bytes", bytes.len());
    assert_eq!(amf0::from_slice::<Vec<Player>>(&bytes)?, players);

    // The value model shows what was sent.
    println!("{:#?}", amf3::to_value(&players[0])?);
    Ok(())
}
