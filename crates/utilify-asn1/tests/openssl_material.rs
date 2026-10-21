//! Real certificates, keys, CSRs, CRLs, CMS and PKCS #12 files generated
//! with the local `openssl` (tools/asn1/gen-openssl.sh).
#![allow(clippy::unwrap_used, clippy::panic, missing_docs)]

use std::path::PathBuf;

mod common;

use common::is_err;
use utilify_asn1::{
    Content, DecodeOptions as Options, DumpOptions, Element, ErrorKind, Length, Value, dump, parse,
};

fn files() -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/openssl");
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    assert!(out.len() >= 30, "openssl fixtures missing");
    out
}

fn oids(e: &Element) -> Vec<String> {
    let mut v = Vec::new();
    e.walk(|e, _| {
        if let Some(Value::ObjectIdentifier(o)) = e.value() {
            v.push(o.to_dotted());
        }
    });
    v
}

#[test]
fn der_files_parse_strictly_and_round_trip() {
    for (name, bytes) in files() {
        if name.ends_with(".ber") || name.ends_with(".p12") {
            continue;
        }
        let e = parse(&bytes, &Options::der()).unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(e.to_vec(), bytes, "{name}: re-encoding differs");
        assert_eq!(e.encoded_len(), bytes.len());
        let enc = parse(&bytes, &Options::der().detect_encapsulated(true)).unwrap();
        assert_eq!(
            enc.to_vec(),
            bytes,
            "{name}: re-encoding with encapsulation differs"
        );
        assert!(!dump(&enc, &DumpOptions::default()).is_empty());
    }
}

#[test]
fn ber_files_parse_leniently() {
    for (name, bytes) in files() {
        let e = parse(&bytes, &Options::ber().detect_encapsulated(true))
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        // Definite-length files re-encode exactly; indefinite ones keep their form.
        let again = parse(
            common::lk(&e.to_vec()),
            &Options::ber().detect_encapsulated(true),
        )
        .unwrap();
        assert_eq!(again.to_vec(), e.to_vec(), "{name}");
    }
}

#[test]
fn certificate_structure() {
    let (_, bytes) = files()
        .into_iter()
        .find(|(n, _)| n == "rsa-cert.der")
        .unwrap();
    let cert = parse(&bytes, &Options::der().detect_encapsulated(true)).unwrap();
    // RFC 5280 4.1: Certificate ::= SEQUENCE { tbsCertificate, signatureAlgorithm, signatureValue }
    assert_eq!(cert.children().len(), 3);
    let tbs = &cert.children()[0];
    // version [0] EXPLICIT INTEGER 2 (v3).
    let version = &tbs.children()[0];
    assert_eq!(version.tag, utilify_asn1::Tag::context(0, true));
    assert!(
        matches!(version.children()[0].value(), Some(Value::Integer(i)) if i.to_i64() == Some(2))
    );
    let serial = &tbs.children()[1];
    assert!(
        matches!(serial.value(), Some(Value::Integer(i)) if i.to_decimal() == "5373003642731685151011")
    );
    let all = oids(&cert);
    for oid in [
        "1.2.840.113549.1.1.11",
        "1.2.840.113549.1.1.1",
        "2.5.4.3",
        "2.5.29.17",
        "2.5.29.19",
        "2.5.29.37",
    ] {
        assert!(all.iter().any(|o| o == oid), "missing {oid}");
    }
    let text = dump(&cert, &DumpOptions::default().offsets(false));
    for needle in [
        "OBJECT IDENTIFIER 2.5.29.17 (id-ce-subjectAltName)",
        "OCTET STRING (encapsulates)",
        "[2] (12 bytes) 746573742e6578616d706c65 \"test.example\"",
        "OBJECT IDENTIFIER 1.3.6.1.5.5.7.3.1 (id-kp-serverAuth)",
        "BIT STRING (encapsulates)",
        "UTF8String 'Utilify Test Org'",
        "IA5String 'test@example.com'",
    ] {
        assert!(text.contains(needle), "dump lacks {needle:?}:\n{text}");
    }
}

#[test]
fn cms_is_ber() {
    for name in ["cms-signed-stream.ber", "cms-enveloped-stream.ber"] {
        let (_, bytes) = files().into_iter().find(|(n, _)| n == name).unwrap();
        let e = parse(&bytes, &Options::ber()).unwrap();
        let mut indefinite = 0;
        e.walk(|e, _| indefinite += usize::from(e.length == Length::Indefinite));
        assert!(
            indefinite > 0,
            "{name}: streaming output should use indefinite lengths"
        );
        assert!(is_err(
            &parse(&bytes, &Options::der()),
            ErrorKind::NotCanonical,
            Some(0)
        ));
        assert_eq!(e.to_vec(), bytes, "{name}");
        assert!(dump(&e, &DumpOptions::default()).contains("(indefinite length)"));
    }
}

#[test]
fn encrypted_pkcs8_names() {
    let (_, bytes) = files()
        .into_iter()
        .find(|(n, _)| n == "rsa-pkcs8-encrypted.der")
        .unwrap();
    let e = parse(&bytes, &Options::der()).unwrap();
    let text = dump(&e, &DumpOptions::default().offsets(false));
    assert!(text.contains("(id-PBES2)"));
    assert!(text.contains("(id-PBKDF2)"));
    assert!(text.contains("(id-aes256-CBC)"));
    assert!(!matches!(e.content, Content::Primitive(_)));
}
