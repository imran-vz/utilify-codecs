//! Vectors from the specifications: Adobe *Action Message Format -- AMF 0*
//! (2006) and *AMF 3 Specification* (January 2013), cited by section. The
//! specifications give grammars rather than worked examples, so each vector
//! instantiates one production (and its boundaries).

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

#[allow(unused_imports)]
use common::{err, kinds};
#[allow(unused_imports)]
use utilify_amf::ErrorKind;

use utilify_amf::amf0::{self, Date, EcmaArray, StrictArray};
use utilify_amf::amf3::{self, Dictionary, ObjectVector, Traits, Vector};
#[cfg(feature = "utilify-js-json")]
use utilify_amf::json;
use utilify_amf::{DecodeOptions, EncodeOptions, TableKind};

fn h(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// Decodes `hex` to `value`, and encodes `value` back to `hex`.
fn both0(hex: &str, value: amf0::Value) {
    assert_eq!(amf0::decode(&h(hex)).unwrap(), value, "decode {hex}");
    assert_eq!(amf0::encode(&value).unwrap(), h(hex), "encode {hex}");
}

fn both3(hex: &str, value: amf3::Value) {
    assert_eq!(amf3::decode(&h(hex)).unwrap(), value, "decode {hex}");
    assert_eq!(amf3::encode(&value).unwrap(), h(hex), "encode {hex}");
}

fn s0(s: &str) -> amf0::Value {
    amf0::Value::String(s.into())
}

fn s3(s: &str) -> amf3::Value {
    amf3::Value::String(s.into())
}

fn obj0(props: Vec<(&str, amf0::Value)>) -> amf0::Value {
    amf0::Value::Object(amf0::Object {
        class_name: None,
        properties: props.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    })
}

fn arr3(dense: Vec<amf3::Value>) -> amf3::Value {
    amf3::Value::Array(amf3::Array {
        associative: vec![],
        dense,
    })
}

// ---------------------------------------------------------------------------
// AMF 0

#[test]
fn amf0_number_2_2() {
    both0("00 3FF0000000000000", amf0::Value::Number(1.0));
    both0("00 C00C000000000000", amf0::Value::Number(-3.5));
    both0("00 8000000000000000", amf0::Value::Number(-0.0));
    both0("00 7FF0000000000000", amf0::Value::Number(f64::INFINITY));
    // NaN payloads survive a round trip.
    let nan = h("00 7FF8000000000123");
    assert_eq!(amf0::encode(&amf0::decode(&nan).unwrap()).unwrap(), nan);
}

#[test]
fn amf0_boolean_2_3() {
    both0("01 00", amf0::Value::Boolean(false));
    both0("01 01", amf0::Value::Boolean(true));
    // "a non-zero byte value (typically 1) denotes true"
    assert_eq!(
        amf0::decode(&h("01 05")).unwrap(),
        amf0::Value::Boolean(true)
    );
}

#[test]
fn amf0_string_2_4_and_utf8_1_3_1() {
    both0("02 0000", s0(""));
    both0("02 0003 616263", s0("abc"));
    both0("02 0009 C3A9 E282AC F09F9880", s0("é€😀"));
    // U16 header up to 65535 bytes; more needs a long string (§2.14).
    let max = "a".repeat(0xFFFF);
    let enc = amf0::encode(&s0(&max)).unwrap();
    assert_eq!(&enc[..3], &[0x02, 0xFF, 0xFF]);
    let long = "a".repeat(0x10000);
    let enc = amf0::encode(&s0(&long)).unwrap();
    assert_eq!(&enc[..5], &[0x0C, 0x00, 0x01, 0x00, 0x00]);
    assert_eq!(amf0::decode(&enc).unwrap(), amf0::Value::LongString(long));
    // Invalid UTF-8 (RFC 3629) is an error at the first bad byte.
    assert_eq!(
        amf0::decode(&h("02 0003 61 C3 28")),
        Err(err(ErrorKind::InvalidUtf8, 4))
    );
    assert_eq!(
        amf0::decode(&h("02 0003 ED A080")),
        Err(err(ErrorKind::InvalidUtf8, 3))
    );
    let lossy = DecodeOptions::STRICT.lossy_utf8(true);
    assert_eq!(
        amf0::decode_with(&h("02 0002 61 FF"), &lossy).unwrap(),
        s0("a\u{FFFD}")
    );
}

#[test]
fn amf0_object_2_5_and_object_end_2_11() {
    both0("03 000009", obj0(vec![]));
    both0(
        "03 0001 61 05 0001 62 00 4000000000000000 000009",
        obj0(vec![
            ("a", amf0::Value::Null),
            ("b", amf0::Value::Number(2.0)),
        ]),
    );
    // object-property = (UTF-8 value-type): an empty name with a value.
    both0(
        "03 0000 01 01 000009",
        obj0(vec![("", amf0::Value::Boolean(true))]),
    );
    // The object-end marker only follows an empty name.
    assert_eq!(
        amf0::decode(&h("03 0001 61 09")),
        Err(err(ErrorKind::UnsupportedMarker { marker: 0x09 }, 4))
    );
    // ... and is not a value.
    assert_eq!(
        amf0::decode(&h("09")),
        Err(err(ErrorKind::UnsupportedMarker { marker: 0x09 }, 0))
    );
    assert_eq!(
        amf0::decode(&h("03 0001 61")),
        Err(err(ErrorKind::UnexpectedEof, 4))
    );
}

#[test]
fn amf0_reserved_markers_2_6_and_2_16() {
    assert_eq!(
        amf0::decode(&h("04")),
        Err(err(ErrorKind::UnsupportedMarker { marker: 0x04 }, 0))
    );
    assert_eq!(
        amf0::decode(&h("0A 00000001 0E")),
        Err(err(ErrorKind::UnsupportedMarker { marker: 0x0E }, 5))
    );
    assert_eq!(
        amf0::decode(&h("12")),
        Err(err(ErrorKind::UnknownMarker { marker: 0x12 }, 0))
    );
}

#[test]
fn amf0_null_undefined_unsupported_2_7_2_8_2_15() {
    both0("05", amf0::Value::Null);
    both0("06", amf0::Value::Undefined);
    both0("0D", amf0::Value::Unsupported);
}

#[test]
fn amf0_reference_2_9() {
    // Table: [0] the strict array, [1] the object; index 1 is the object.
    let v = amf0::Value::StrictArray(StrictArray::from(vec![
        obj0(vec![]),
        amf0::Value::Reference(1),
    ]));
    both0("0A 00000002 03 000009 07 0001", v.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(json::amf0_to_json(&v).unwrap().to_string(), "[{},{}]");
    // Index 0 is the array itself: valid AMF, but a cycle in JSON.
    #[cfg(feature = "utilify-js-json")]
    let cyclic = amf0::decode(&h("0A 00000001 07 0000")).unwrap();
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        json::amf0_to_json(&cyclic),
        Err(err(
            ErrorKind::CyclicReference {
                table: TableKind::Amf0Object,
                index: 0
            },
            None
        ))
    );
    // "Indices start at 0" and point to earlier complex objects only.
    assert_eq!(
        amf0::decode(&h("0A 00000001 07 0001")),
        Err(err(
            ErrorKind::InvalidReference {
                table: TableKind::Amf0Object,
                index: 1
            },
            Some(6)
        ))
    );
    // Dates and strings are not complex objects (§2.9).
    assert!(amf0::decode(&h("0A 00000002 0B 0000000000000000 0000 07 0001")).is_err());
    assert!(amf0::encode(&amf0::Value::Reference(0)).is_err());
}

#[test]
fn amf0_ecma_array_2_10() {
    let a = amf0::Value::EcmaArray(EcmaArray::new(vec![("x".into(), amf0::Value::Number(1.0))]));
    both0("08 00000001 0001 78 00 3FF0000000000000 000009", a.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(json::amf0_to_json(&a).unwrap().to_string(), r#"{"x":1}"#);
    // The count is a hint; the properties end at the object-end marker.
    let zero = amf0::decode(&h("08 00000000 0001 78 05 000009")).unwrap();
    assert_eq!(
        zero,
        amf0::Value::EcmaArray(EcmaArray {
            count: 0,
            properties: vec![("x".into(), amf0::Value::Null)],
        })
    );
    assert_eq!(
        amf0::encode(&zero).unwrap(),
        h("08 00000000 0001 78 05 000009")
    );
}

#[test]
fn amf0_strict_array_2_12() {
    both0(
        "0A 00000000",
        amf0::Value::StrictArray(StrictArray::default()),
    );
    // Sparse regions are serialised as undefined.
    both0(
        "0A 00000003 02 0001 61 06 05",
        amf0::Value::StrictArray(StrictArray::from(vec![
            s0("a"),
            amf0::Value::Undefined,
            amf0::Value::Null,
        ])),
    );
    // A count larger than the data is truncated input, not an allocation.
    assert_eq!(
        amf0::decode(&h("0A FFFFFFFF 05")),
        Err(err(ErrorKind::UnexpectedEof, 6))
    );
}

#[test]
fn amf0_date_2_13() {
    let d = amf0::Value::Date(Date {
        millis: 1_607_569_710_592.0,
        time_zone: 0,
    });
    both0("0B 427764A9F1E00000 0000", d.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        json::amf0_to_json(&d).unwrap().to_string(),
        r#""2020-12-10T03:08:30.592Z""#
    );
    // The reserved time-zone field is kept.
    both0(
        "0B 0000000000000000 FFC4",
        amf0::Value::Date(Date {
            millis: 0.0,
            time_zone: -60,
        }),
    );
}

#[test]
fn amf0_long_string_xml_2_14_2_17() {
    both0("0C 00000003 616263", amf0::Value::LongString("abc".into()));
    both0(
        "0F 00000004 3C612F3E",
        amf0::Value::XmlDocument("<a/>".into()),
    );
    assert_eq!(
        amf0::decode(&h("0C 00000004 616263")),
        Err(err(ErrorKind::UnexpectedEof, 5))
    );
}

#[test]
fn amf0_typed_object_2_18() {
    // §2.18 writes object-marker; the typed-object-marker is 0x10 (§2.1).
    let v = amf0::Value::Object(amf0::Object {
        class_name: Some("com.example.Point".into()),
        properties: vec![("x".into(), amf0::Value::Number(1.0))],
    });
    both0(
        "10 0011 636F6D2E6578616D706C652E506F696E74 0001 78 00 3FF0000000000000 000009",
        v.clone(),
    );
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(json::amf0_to_json(&v).unwrap().to_string(), r#"{"x":1}"#);
}

#[test]
fn amf0_avmplus_3_1() {
    both0(
        "11 04 05",
        amf0::Value::AvmPlus(Box::new(amf3::Value::Integer(5))),
    );
    // All AVM+ values of one message share the AMF 3 tables (AMF 3 §4.1).
    let v = amf0::Value::StrictArray(StrictArray::from(vec![
        amf0::Value::AvmPlus(Box::new(s3("abc"))),
        amf0::Value::AvmPlus(Box::new(s3("abc"))),
    ]));
    both0("0A 00000002 11 06 07 616263 11 06 00", v);
}

#[test]
fn amf0_framing() {
    assert_eq!(
        amf0::decode(&h("05 05")),
        Err(err(ErrorKind::TrailingBytes, 1))
    );
    assert_eq!(
        amf0::decode_prefix(&h("05 05"), &DecodeOptions::STRICT).unwrap(),
        (amf0::Value::Null, 1)
    );
    assert_eq!(amf0::decode(&[]), Err(err(ErrorKind::UnexpectedEof, 0)));
    assert_eq!(
        amf0::decode(&h("00 3FF0")),
        Err(err(ErrorKind::UnexpectedEof, 1))
    );
    let deep = h("0A00000001 0A00000001 0A00000001 05");
    let limited = DecodeOptions::STRICT.max_depth(2);
    assert_eq!(
        amf0::decode_with(&deep, &limited),
        Err(err(ErrorKind::DepthLimitExceeded { limit: 2 }, Some(10)))
    );
    assert!(amf0::decode_with(&deep, &DecodeOptions::STRICT.max_depth(3)).is_ok());
}

// ---------------------------------------------------------------------------
// AMF 3

#[test]
fn amf3_u29_1_3_1_and_integer_3_6() {
    // The ranges of the U29 table, through the integer type.
    for (value, hex) in [
        (0, "00"),
        (0x7F, "7F"),
        (0x80, "81 00"),
        (0x3FFF, "FF 7F"),
        (0x4000, "81 80 00"),
        (0x1F_FFFF, "FF FF 7F"),
        (0x20_0000, "80 C0 80 00"),
        (0x0FFF_FFFF, "BF FF FF FF"),
        // Signed: the 29-bit value is sign-extended.
        (-1, "FF FF FF FF"),
        (-0x1000_0000, "C0 80 80 00"),
        (-129, "FF FF FF 7F"),
    ] {
        both3(&format!("04 {hex}"), amf3::Value::Integer(value));
    }
    for out_of_range in [0x1000_0000, -0x1000_0001, i32::MAX] {
        assert!(matches!(
            kinds(amf3::encode(&amf3::Value::Integer(out_of_range))),
            Err(ErrorKind::Unencodable { .. })
        ));
    }
    assert_eq!(
        amf3::decode(&h("04 FF FF")),
        Err(err(ErrorKind::UnexpectedEof, 3))
    );
}

#[test]
fn amf3_simple_types_3_2_to_3_7() {
    both3("00", amf3::Value::Undefined);
    both3("01", amf3::Value::Null);
    both3("02", amf3::Value::Boolean(false));
    both3("03", amf3::Value::Boolean(true));
    both3(
        "05 400921FB54442D18",
        amf3::Value::Double(std::f64::consts::PI),
    );
    assert_eq!(
        amf3::decode(&h("12")),
        Err(err(ErrorKind::UnknownMarker { marker: 0x12 }, 0))
    );
}

#[test]
fn amf3_string_3_8_and_1_3_2() {
    both3("06 01", s3(""));
    both3("06 07 616263", s3("abc"));
    both3("06 05 C3A9", s3("é"));
    // U29S-ref: the second "abc" is index 0 of the string table; the empty
    // string is never sent by reference.
    both3(
        "09 09 01 06 07 616263 06 00 06 01 06 01",
        arr3(vec![s3("abc"), s3("abc"), s3(""), s3("")]),
    );
    assert_eq!(
        amf3::decode(&h("06 02")),
        Err(err(
            ErrorKind::InvalidReference {
                table: TableKind::Amf3String,
                index: 1
            },
            Some(1)
        ))
    );
    let no_refs = EncodeOptions::DEFAULT.string_references(false);
    assert_eq!(
        amf3::encode_with(&arr3(vec![s3("ab"), s3("ab")]), &no_refs).unwrap(),
        h("09 05 01 06 05 6162 06 05 6162")
    );
    assert_eq!(
        amf3::decode(&h("06 05 C328")),
        Err(err(ErrorKind::InvalidUtf8, 2))
    );
}

#[test]
fn amf3_xml_document_3_9_and_xml_3_13() {
    both3("07 09 3C612F3E", amf3::Value::XmlDocument("<a/>".into()));
    both3("0B 09 3C612F3E", amf3::Value::Xml("<a/>".into()));
    // Sent by reference to the object table (index 1: index 0 is the array).
    let v = arr3(vec![
        amf3::Value::Xml("<a/>".into()),
        amf3::Value::Reference(1),
    ]);
    both3("09 05 01 0B 09 3C612F3E 0B 02", v.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        json::amf3_to_json(&v).unwrap().to_string(),
        r#"["<a/>","<a/>"]"#
    );
}

#[test]
fn amf3_date_3_10() {
    let d = amf3::Value::Date(1_000.0);
    both3("08 01 408F400000000000", d.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        json::amf3_to_json(&d).unwrap().to_string(),
        r#""1970-01-01T00:00:01.000Z""#
    );
    both3(
        "09 05 01 08 01 408F400000000000 08 02",
        arr3(vec![d, amf3::Value::Reference(1)]),
    );
}

#[test]
fn amf3_array_3_11() {
    both3("09 01 01", arr3(vec![]));
    both3(
        "09 05 01 04 01 04 02",
        arr3(vec![amf3::Value::Integer(1), amf3::Value::Integer(2)]),
    );
    let mixed = amf3::Value::Array(amf3::Array {
        associative: vec![("k".into(), s3("v"))],
        dense: vec![amf3::Value::Null],
    });
    both3("09 03 03 6B 06 03 76 01 01", mixed.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        json::amf3_to_json(&mixed).unwrap().to_string(),
        r#"{"0":null,"k":"v"}"#
    );
    // An array containing a reference to itself.
    let cyclic = amf3::decode(&h("09 03 01 09 00")).unwrap();
    assert_eq!(cyclic, arr3(vec![amf3::Value::Reference(0)]));
    #[cfg(feature = "utilify-js-json")]
    assert!(matches!(
        kinds(json::amf3_to_json(&cyclic)),
        Err(ErrorKind::CyclicReference { .. })
    ));
    assert_eq!(
        amf3::decode(&h("09 02")),
        Err(err(
            ErrorKind::InvalidReference {
                table: TableKind::Amf3Object,
                index: 1
            },
            Some(1)
        ))
    );
    // An empty associative key cannot be encoded (it ends the list).
    let bad = amf3::Value::Array(amf3::Array {
        associative: vec![("".into(), amf3::Value::Null)],
        dense: vec![],
    });
    assert!(matches!(
        kinds(amf3::encode(&bad)),
        Err(ErrorKind::Unencodable { .. })
    ));
}

fn point(x: i32, y: i32) -> amf3::Value {
    amf3::Value::Object(amf3::Object {
        traits: Traits {
            class_name: "Point".into(),
            sealed_names: vec!["x".into(), "y".into()],
            dynamic: false,
            externalizable: false,
        }
        .into(),
        sealed: vec![amf3::Value::Integer(x), amf3::Value::Integer(y)],
        dynamic: vec![],
        external: None,
    })
}

#[test]
fn amf3_object_3_12() {
    // U29O-traits: anonymous, dynamic, no sealed members.
    let anon = amf3::Value::Object(amf3::Object::anonymous(vec![(
        "a".into(),
        amf3::Value::Integer(1),
    )]));
    both3("0A 0B 01 03 61 04 01 01", anon.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(json::amf3_to_json(&anon).unwrap().to_string(), r#"{"a":1}"#);
    // Typed, sealed: 0x23 = 2 sealed names, not dynamic.
    both3("0A 23 0B 506F696E74 03 78 03 79 04 01 04 02", point(1, 2));
    // U29O-traits-ref (0x01 = traits index 0) and string references for the
    // class name and member names.
    both3(
        "09 05 01 0A 23 0B 506F696E74 03 78 03 79 04 01 04 02 0A 01 04 03 04 04",
        arr3(vec![point(1, 2), point(3, 4)]),
    );
    let no_traits_refs = EncodeOptions::DEFAULT.traits_references(false);
    assert_eq!(
        amf3::encode_with(&arr3(vec![point(1, 2), point(3, 4)]), &no_traits_refs).unwrap(),
        h("09 05 01 0A 23 0B 506F696E74 03 78 03 79 04 01 04 02 0A 23 00 02 04 04 03 04 04")
    );
    // Sealed and dynamic members together: sealed values come first.
    let both = amf3::Value::Object(amf3::Object {
        traits: Traits {
            class_name: "".into(),
            sealed_names: vec!["s".into()],
            dynamic: true,
            externalizable: false,
        }
        .into(),
        sealed: vec![amf3::Value::Integer(1)],
        dynamic: vec![("d".into(), amf3::Value::Integer(2))],
        external: None,
    });
    both3("0A 1B 01 03 73 04 01 03 64 04 02 01", both.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        json::amf3_to_json(&both).unwrap().to_string(),
        r#"{"s":1,"d":2}"#
    );
    // U29O-ref.
    both3("09 05 01 0A 03 01 0A 02", {
        let empty_sealed = amf3::Value::Object(amf3::Object::default());
        arr3(vec![empty_sealed, amf3::Value::Reference(1)])
    });
    assert_eq!(
        amf3::decode(&h("0A 01")),
        Err(err(
            ErrorKind::InvalidReference {
                table: TableKind::Amf3Traits,
                index: 0
            },
            Some(1)
        ))
    );
    // Inconsistent objects cannot be encoded.
    let mut bad = point(1, 2);
    if let amf3::Value::Object(o) = &mut bad {
        o.sealed.pop();
    }
    assert!(matches!(
        kinds(amf3::encode(&bad)),
        Err(ErrorKind::Unencodable { .. })
    ));
}

#[test]
fn amf3_externalizable_3_12() {
    // U29O-traits-ext (0x07) with the class name; the body is private.
    let input = h(
        "0A 07 43 666C65782E6D6573736167696E672E696F2E4172726179436F6C6C656374696F6E 09 03 01 04 07",
    );
    assert_eq!(
        amf3::decode(&input),
        Err(err(
            ErrorKind::Externalizable {
                class_name: "flex.messaging.io.ArrayCollection".into()
            },
            0
        ))
    );
    let v = amf3::decode_with(&input, &DecodeOptions::FLEX).unwrap();
    let expected = amf3::Value::Object(amf3::Object {
        traits: Traits {
            class_name: "flex.messaging.io.ArrayCollection".into(),
            sealed_names: vec![],
            dynamic: false,
            externalizable: true,
        }
        .into(),
        sealed: vec![],
        dynamic: vec![],
        external: Some(vec![amf3::ExternalPart::Value(arr3(vec![
            amf3::Value::Integer(7),
        ]))]),
    });
    assert_eq!(v, expected);
    assert_eq!(amf3::encode(&v).unwrap(), input);
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(json::amf3_to_json(&v).unwrap().to_string(), "[7]");
}

#[test]
fn amf3_byte_array_3_14() {
    both3("0C 07 010203", amf3::Value::ByteArray(vec![1, 2, 3]));
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        json::amf3_to_json(&amf3::Value::ByteArray(vec![1, 255]))
            .unwrap()
            .to_string(),
        "[1,255]"
    );
    assert_eq!(
        amf3::decode(&h("0C 07 0102")),
        Err(err(ErrorKind::UnexpectedEof, 2))
    );
}

#[test]
fn amf3_vector_3_15() {
    both3(
        "0D 05 00 00000001 FFFFFFFF",
        amf3::Value::VectorInt(Vector {
            fixed: false,
            items: vec![1, -1],
        }),
    );
    both3(
        "0E 03 01 FFFFFFFF",
        amf3::Value::VectorUint(Vector {
            fixed: true,
            items: vec![u32::MAX],
        }),
    );
    both3(
        "0F 03 00 3FF8000000000000",
        amf3::Value::VectorDouble(Vector {
            fixed: false,
            items: vec![1.5],
        }),
    );
    // object-type-name "*" is the any type.
    both3(
        "10 05 00 03 2A 04 01 01",
        amf3::Value::VectorObject(ObjectVector {
            fixed: false,
            type_name: "*".into(),
            items: vec![amf3::Value::Integer(1), amf3::Value::Null],
        }),
    );
    // fixed-vector is 0x00 or 0x01.
    assert_eq!(
        amf3::decode(&h("0D 01 02")),
        Err(err(ErrorKind::InvalidFlag { value: 2 }, 2))
    );
}

#[test]
fn amf3_dictionary_3_16() {
    let d = amf3::Value::Dictionary(Dictionary {
        weak_keys: true,
        entries: vec![
            (s3("k"), amf3::Value::Integer(1)),
            (amf3::Value::Integer(2), s3("v")),
        ],
    });
    both3("11 05 01 06 03 6B 04 01 04 02 06 03 76", d.clone());
    #[cfg(feature = "utilify-js-json")]
    assert_eq!(
        json::amf3_to_json(&d).unwrap().to_string(),
        r#"{"2":"v","k":1}"#
    );
    assert_eq!(
        amf3::decode(&h("11 03 03")),
        Err(err(ErrorKind::InvalidFlag { value: 3 }, 2))
    );
}

#[test]
fn amf3_reference_tables_2_2() {
    // Three separate tables: string 0 is "a", object 0 the array, traits 0
    // the anonymous traits.
    let v = amf3::decode(&h("09 07 01 06 03 61 0A 0B 01 00 06 00 01 0A 01 01")).unwrap();
    let a = amf3::Value::Object(amf3::Object::anonymous(vec![("a".into(), s3("a"))]));
    let empty = amf3::Value::Object(amf3::Object::anonymous(vec![]));
    assert_eq!(v, arr3(vec![s3("a"), a, empty]));
}

// ---------------------------------------------------------------------------
// JSON conversion

#[cfg(feature = "utilify-js-json")]
#[test]
fn json_conversion() {
    let text = r#"{"b":[1,-2,1.5,268435456,-0],"a":"x","n":null,"t":true}"#;
    let j = utilify_js_json::parse(text).unwrap();
    let a3 = json::amf3_from_json(&j).unwrap();
    let o = match &a3 {
        amf3::Value::Object(o) => o,
        _ => panic!("object"),
    };
    let list = &o.dynamic[0].1;
    assert_eq!(
        list,
        &arr3(vec![
            amf3::Value::Integer(1),
            amf3::Value::Integer(-2),
            amf3::Value::Double(1.5),
            amf3::Value::Double(268_435_456.0),
            amf3::Value::Double(-0.0),
        ])
    );
    assert_eq!(json::amf3_to_json(&a3).unwrap(), j);
    let a0 = json::amf0_from_json(&j).unwrap();
    assert_eq!(json::amf0_to_json(&a0).unwrap(), j);
    // Lone surrogates have no UTF-8 form.
    let lone = utilify_js_json::parse(r#""\ud800""#).unwrap();
    assert_eq!(
        json::amf3_from_json(&lone),
        Err(err(ErrorKind::LoneSurrogate { index: 0 }, None))
    );
    // Dates: ISO 8601 like Date.prototype.toISOString, null when invalid.
    for (ms, iso) in [
        (0.0, r#""1970-01-01T00:00:00.000Z""#),
        (-1.0, r#""1969-12-31T23:59:59.999Z""#),
        (8.64e15, r#""+275760-09-13T00:00:00.000Z""#),
        (-62_198_755_200_000.0, r#""-000001-01-01T00:00:00.000Z""#),
        (253_402_300_800_000.0, r#""+010000-01-01T00:00:00.000Z""#),
        (8.64e15 + 1.0, "null"),
        (f64::NAN, "null"),
    ] {
        assert_eq!(
            json::amf3_to_json(&amf3::Value::Date(ms))
                .unwrap()
                .to_string(),
            iso,
            "{ms}"
        );
    }
    // References expand; the expansion is bounded.
    let mut items = vec![arr3((0..10).map(amf3::Value::Integer).collect())];
    items.extend((0..10).map(|_| amf3::Value::Reference(1)));
    let fan = arr3(items);
    assert_eq!(
        json::amf3_to_json(&fan).unwrap().as_array().unwrap().len(),
        11
    );
    let small = json::ToJsonOptions::DEFAULT.max_values(50);
    assert_eq!(
        json::amf3_to_json_with(&fan, &small),
        Err(err(ErrorKind::ExpansionLimitExceeded { limit: 50 }, None))
    );
}

#[cfg(feature = "utilify-js-json")]
#[test]
fn workbench_entry_points() {
    use utilify_amf::{Format, JsonOptions, decode_to_json, encode_from_json};
    let j = utilify_js_json::parse(r#"[1,"two",{"three":3}]"#).unwrap();
    for opts in [JsonOptions::AMF0, JsonOptions::AMF3] {
        let bytes = encode_from_json(&j, &opts).unwrap();
        assert_eq!(decode_to_json(&bytes, &opts).unwrap(), j);
    }
    assert_eq!(
        JsonOptions::new(Format::Amf0).format(),
        JsonOptions::AMF0.format()
    );
    assert_eq!(JsonOptions::AMF3.format(), Format::Amf3);
    // The whole input must be one value.
    let mut bytes = encode_from_json(&j, &JsonOptions::AMF0).unwrap();
    bytes.push(0x05);
    assert!(matches!(
        kinds(decode_to_json(&bytes, &JsonOptions::AMF0)),
        Err(ErrorKind::TrailingBytes)
    ));
    // The decoder options apply.
    let shallow = JsonOptions::AMF3.decode_options(DecodeOptions::STRICT.max_depth(0));
    let bytes = encode_from_json(&j, &shallow).unwrap();
    assert!(matches!(
        kinds(decode_to_json(&bytes, &shallow)),
        Err(ErrorKind::DepthLimitExceeded { .. })
    ));
}
