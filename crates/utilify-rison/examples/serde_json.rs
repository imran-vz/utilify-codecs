//! Converting between JSON and Rison through `serde_json::Value`.
//!
//! Run with `cargo run --example serde_json --features serde,serde_json`.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let json: serde_json::Value = serde_json::from_str(
        r#"{"filters": {"status": ["open", "closed"]}, "q": "a b", "n": 1e21}"#,
    )?;

    // Through serde: any Serialize type works.
    let rison = utilify_rison::to_string(&json)?;
    println!("{rison}");

    // Through the Value type and `From`.
    let value = utilify_rison::Value::from(json.clone());
    assert_eq!(value.to_string(), rison);

    // Rison back to serde_json.
    let back: serde_json::Value = utilify_rison::from_str(&rison)?;
    assert_eq!(back, json);
    println!(
        "{}",
        serde_json::Value::try_from(utilify_rison::decode(&rison)?)?
    );
    Ok(())
}
