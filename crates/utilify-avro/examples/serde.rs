//! Rust types to and from Avro with serde: a derived struct with an
//! optional field and an enum for a union.
//!
//! Run: `cargo run --example serde --features serde`

use serde::{Deserialize, Serialize};
use utilify_avro::Schema;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct User {
    name: String,
    favorite_number: Option<i32>,
    contact: Contact,
}

/// The union `["Email", "Phone"]`: variants are named after the branches.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum Contact {
    Email(Email),
    Phone(Phone),
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Email {
    address: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Phone {
    number: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let schema = Schema::parse(
        r#"{"type":"record","name":"User","fields":[
            {"name":"name","type":"string"},
            {"name":"favorite_number","type":["null","int"]},
            {"name":"contact","type":[
                {"type":"record","name":"Email","fields":[{"name":"address","type":"string"}]},
                {"type":"record","name":"Phone","fields":[{"name":"number","type":"string"}]}]}]}"#,
    )?;
    let user = User {
        name: "Ada".into(),
        favorite_number: Some(7),
        contact: Contact::Phone(Phone {
            number: "+1 555".into(),
        }),
    };
    let bytes = utilify_avro::serde::to_vec(&user, &schema)?;
    println!("binary: {bytes:02x?}");
    let back: User = utilify_avro::serde::from_slice(&bytes, &schema)?;
    assert_eq!(back, user);
    let datum = utilify_avro::serde::to_datum(&user, &schema)?;
    println!("JSON encoding: {}", utilify_avro::to_json(&schema, &datum)?);
    Ok(())
}
