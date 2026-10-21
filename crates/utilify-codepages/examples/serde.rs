//! serde: a code page in configuration, and a text field stored as bytes
//! in a code page.
//!
//! `cargo run --example serde --features serde`

use serde::{Deserialize, Serialize};
use utilify_codepages::{CodePage, Options};

#[derive(Serialize, Deserialize, Debug)]
struct Config {
    /// A number or a name in the input; serialized as the number.
    code_page: CodePage,
    options: Options,
    /// Stored as Windows-1252 bytes.
    #[serde(with = "utilify_codepages::serde::Encoded::<1252>")]
    title: String,
}

fn main() -> Result<(), serde_json::Error> {
    let config: Config = serde_json::from_str(
        r#"{"code_page": "IBM437", "options": {"on_error": "Replace"}, "title": [99, 97, 102, 233]}"#,
    )?;
    println!("{config:?}");
    println!("{}", serde_json::to_string(&config)?);
    Ok(())
}
