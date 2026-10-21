//! Typed URI state with serde: a struct as O-Rison in a query string.
//!
//! Run with `cargo run --example serde --features serde`.

use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sort {
    Newest,
    Score { min: u32 },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Search<'a> {
    q: &'a str,
    page: u32,
    tags: Vec<String>,
    sort: Sort,
    #[serde(default)]
    debug: Option<bool>,
}

fn main() -> Result<(), utilify_rison::Error> {
    let s = Search {
        q: "rust serde",
        page: 2,
        tags: vec!["lang".into(), "-1".into()],
        sort: Sort::Score { min: 10 },
        debug: None,
    };

    // Rison with sorted keys, as the specification asks.
    let rison = utilify_rison::to_string(&s)?;
    println!("rison:    {rison}");

    // O-Rison, percent-encoded for a query string.
    let opts = utilify_rison::EncodeOptions::SPEC
        .form(utilify_rison::Form::ORison)
        .uri(true);
    let query = utilify_rison::to_string_with(&s, &opts)?;
    println!("query:    ?s={query}");

    // And back: decode the percent-encoding, then deserialise. `q` borrows
    // from the decoded text.
    let text = utilify_rison::uri_decode(&query)?;
    let back: Search<'_> = utilify_rison::from_str_object(&text)?;
    assert_eq!(back, s);

    // Errors carry positions.
    if let Err(err) = utilify_rison::from_str::<Search<'_>>("(q:x,page:-1)") {
        println!("error:    {err}");
    }
    Ok(())
}
