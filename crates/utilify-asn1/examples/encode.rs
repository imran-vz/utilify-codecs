//! Encode the same value under DER, CER and BER and show the bytes.
//!
//!     cargo run --example encode
use utilify_asn1::{EncodeOptions, Encoder, Oid, Tag, TimeFields};

fn build(opts: EncodeOptions) -> utilify_asn1::Result<Vec<u8>> {
    let mut e = Encoder::new(opts);
    e.sequence(|e| {
        e.integer(42)?;
        e.oid(&"1.2.840.113549.1.1.11".parse::<Oid>()?)?;
        e.explicit(Tag::context(0, true), |e| e.utf8_string("hello"))?;
        e.generalized_time(&TimeFields::utc(2024, 1, 2, 3, 4, 5))?;
        e.set_of(|e| {
            e.integer(300)?;
            e.integer(5)
        })
    })?;
    e.finish()
}

fn main() -> utilify_asn1::Result<()> {
    for (name, opts) in [
        ("DER", EncodeOptions::der()),
        ("CER", EncodeOptions::cer()),
        (
            "BER (indefinite)",
            EncodeOptions::ber().indefinite_length(true),
        ),
    ] {
        let bytes = build(opts)?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        println!("{name}: {hex}");
    }
    Ok(())
}
