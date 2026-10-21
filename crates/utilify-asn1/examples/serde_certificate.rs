//! Deserialize an X.509 certificate (RFC 5280 4.1) into Rust structs.
//!
//!     cargo run --example serde_certificate --features serde -- cert.der
use serde::Deserialize;
use utilify_asn1::serde::{Explicit, Implicit, RawElement, SetOf, from_slice};
use utilify_asn1::{BitString, CharString, Integer, Oid, Time};

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct Certificate<'a> {
    #[serde(borrow)]
    tbs: TbsCertificate<'a>,
    signature_algorithm: AlgorithmIdentifier<'a>,
    signature: BitString<'a>,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct TbsCertificate<'a> {
    version: Explicit<Option<i64>, 0>,
    serial: Integer<'a>,
    #[serde(borrow)]
    signature: AlgorithmIdentifier<'a>,
    issuer: Vec<SetOf<Attribute<'a>>>,
    validity: (Time<'a>, Time<'a>),
    subject: Vec<SetOf<Attribute<'a>>>,
    subject_public_key_info: RawElement<'a>,
    issuer_unique_id: Implicit<Option<BitString<'a>>, 1>,
    subject_unique_id: Implicit<Option<BitString<'a>>, 2>,
    extensions: Explicit<Option<RawElement<'a>>, 3>,
}

#[derive(Deserialize, Debug)]
#[allow(dead_code)]
struct AlgorithmIdentifier<'a> {
    #[serde(borrow)]
    algorithm: Oid<'a>,
    parameters: Option<RawElement<'a>>,
}

#[derive(Deserialize, Debug)]
struct Attribute<'a> {
    #[serde(borrow)]
    kind: Oid<'a>,
    value: CharString<'a>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: serde_certificate <cert.der>")?;
    let der = std::fs::read(path)?;
    let cert: Certificate = from_slice(&der)?;
    println!("serial:    {}", cert.tbs.serial);
    println!("algorithm: {}", cert.signature_algorithm.algorithm);
    println!(
        "valid:     {} .. {}",
        cert.tbs.validity.0, cert.tbs.validity.1
    );
    for rdn in &cert.tbs.subject {
        for a in &rdn.0 {
            let name = a.kind.name().unwrap_or("?");
            println!("subject:   {name} = {}", a.value);
        }
    }
    Ok(())
}
