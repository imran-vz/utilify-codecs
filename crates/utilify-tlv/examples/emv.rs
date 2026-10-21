//! Parse an EMV SELECT response (FCI template) and build one with the writer.
//!
//! Run with `cargo run --example emv`.

use utilify_tlv::ber::{self, BerOptions, BerWriter, Tag};

fn tag(hex: &str) -> Tag {
    hex.parse().expect("valid tag")
}

fn main() -> Result<(), utilify_tlv::Error> {
    // SELECT '2PAY.SYS.DDF01' response: 6F { 84 name, A5 { BF0C { 61 { 4F AID, 87 priority } } } }
    let mut w = BerWriter::new();
    w.begin(tag("6F"));
    w.primitive(tag("84"), b"2PAY.SYS.DDF01");
    w.begin(tag("A5"));
    w.begin(tag("BF0C"));
    w.begin(tag("61"));
    w.primitive(tag("4F"), &[0xA0, 0x00, 0x00, 0x00, 0x03, 0x10, 0x10]);
    w.primitive(tag("87"), &[0x01]);
    w.end()?;
    w.end()?;
    w.end()?;
    w.end()?;
    let fci = w.finish()?;

    // Whole-input parse into a flat tree.
    let tree = ber::parse(&fci, &BerOptions::EMV)?;
    for node in &tree {
        println!(
            "{:indent$}{} at {} ({} bytes)",
            "",
            node.tag(),
            node.offset(),
            node.length(),
            indent = node.depth() * 2
        );
    }
    let aid = tree.find(tag("4F")).expect("AID present");
    println!("AID: {:02X?}", aid.value());

    // The same lookup lazily, without allocating.
    let top = ber::iter(&fci, &BerOptions::EMV)
        .next()
        .expect("one object")?;
    let a5 = top.find(tag("A5"))?.expect("A5 present");
    println!(
        "A5 holds {} bytes at offset {}",
        a5.length(),
        a5.value_offset()
    );
    Ok(())
}
