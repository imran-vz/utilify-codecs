//! Records and tags through serde (here as JSON).
//!
//! Run with `cargo run --example serde_json --features serde`.

use utilify_tlv::ber::{self, BerOptions, Record};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data = [0x5F, 0x24, 0x03, 0x30, 0x12, 0x31, 0x9F, 0x02, 0x01, 0x00];
    let records: Vec<Record> = ber::iter(&data, &BerOptions::EMV)
        .map(|r| r.map(Record::from))
        .collect::<Result<_, _>>()?;
    let json = serde_json::to_string(&records)?;
    println!("{json}");
    // [{"tag":"5F24","value":[48,18,49],"offset":0},{"tag":"9F02","value":[0],"offset":6}]
    let back: Vec<Record> = serde_json::from_str(&json)?;
    assert_eq!(back, records);
    Ok(())
}
