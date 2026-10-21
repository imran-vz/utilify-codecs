//! Stores binary fields as Quoted-Printable strings in JSON.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Part {
    #[serde(with = "utilify_quoted_printable::serde")]
    body: Vec<u8>,
    #[serde(with = "utilify_quoted_printable::serde::q")]
    filename: Vec<u8>,
}

fn main() -> Result<(), serde_json::Error> {
    let part = Part {
        body: "Grüße = greetings\r\n".as_bytes().to_vec(),
        filename: b"r\xE9sum\xE9.txt".to_vec(),
    };
    let json = serde_json::to_string_pretty(&part)?;
    println!("{json}");
    assert_eq!(serde_json::from_str::<Part>(&json)?, part);
    Ok(())
}
