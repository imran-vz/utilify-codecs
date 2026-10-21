//! Decoding and encoding Rison with the `Value` type.
//!
//! Run with `cargo run --example basic`.

use utilify_rison::{Value, decode, decode_object, encode, encode_uri};

fn main() -> Result<(), utilify_rison::Error> {
    let v: Value = decode("(id:!n,type:/common/document,tags:!(a,'b c'))")?;
    println!("type = {}", v["type"]);
    println!("tags = {}", v["tags"]);
    println!("rison  {}", encode(&v)?);
    println!("uri    {}", encode_uri(&v)?);

    let page = decode_object("q:'*',start:10,count:10")?;
    println!("start = {:?}", page["start"].as_u64());

    match decode("(a:1,b)") {
        Ok(_) => unreachable!(),
        Err(e) => println!("error: {e}"),
    }
    Ok(())
}
