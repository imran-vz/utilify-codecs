//! Regression tests for review findings: JSON expansion budgets, shared
//! string and traits references, externalizable objects with dynamic
//! members, and reference/marker compatibility (Adobe *AMF 3
//! Specification*, January 2013, §2.2, §3.12).

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

#[allow(unused_imports)]
use common::{err, kinds};
#[allow(unused_imports)]
use utilify_amf::ErrorKind;

use std::sync::Arc;

#[cfg(feature = "utilify-js-json")]
use utilify_amf::amf3::Vector;
use utilify_amf::amf3::{self, Traits};
#[cfg(feature = "utilify-js-json")]
use utilify_amf::json::{self, ToJsonOptions};
use utilify_amf::{DecodeOptions, amf0};
#[cfg(feature = "utilify-js-json")]
use utilify_amf::{Format, JsonOptions, decode_to_json};

fn h(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

#[cfg(feature = "utilify-js-json")]
fn values(n: usize) -> ToJsonOptions {
    ToJsonOptions::DEFAULT.max_values(n)
}

// ---------------------------------------------------------------------------
// JSON budgets: byte arrays and numeric vectors charge every element.

#[cfg(feature = "utilify-js-json")]
#[test]
fn byte_array_elements_count_against_max_values() {
    let v = amf3::Value::ByteArray(vec![1, 2, 3]);
    // [1,2,3] is 4 JSON values.
    for n in 0..4 {
        assert_eq!(
            json::amf3_to_json_with(&v, &values(n)),
            Err(err(ErrorKind::ExpansionLimitExceeded { limit: n }, None))
        );
    }
    assert_eq!(
        json::amf3_to_json_with(&v, &values(4)).unwrap().to_string(),
        "[1,2,3]"
    );
}

#[cfg(feature = "utilify-js-json")]
#[test]
fn numeric_vector_elements_count_against_max_values() {
    let cases = [
        amf3::Value::VectorInt(Vector {
            fixed: false,
            items: vec![1, 2, 3],
        }),
        amf3::Value::VectorUint(Vector {
            fixed: false,
            items: vec![1, 2, 3],
        }),
        amf3::Value::VectorDouble(Vector {
            fixed: false,
            items: vec![1.0, 2.0, 3.0],
        }),
    ];
    for v in &cases {
        assert_eq!(
            json::amf3_to_json_with(v, &values(3)),
            Err(err(ErrorKind::ExpansionLimitExceeded { limit: 3 }, None))
        );
        assert_eq!(
            json::amf3_to_json_with(v, &values(4)).unwrap().to_string(),
            "[1,2,3]"
        );
    }
}

#[cfg(feature = "utilify-js-json")]
#[test]
fn referenced_byte_array_is_charged_per_expansion() {
    // [ByteArray[1,2,3], ref 1, ref 1]: 12 bytes, 13 JSON values.
    let input = h("09 07 01 0C 07 010203 0C 02 0C 02");
    let v = amf3::decode(&input).unwrap();
    assert_eq!(
        json::amf3_to_json_with(&v, &values(4)),
        Err(err(ErrorKind::ExpansionLimitExceeded { limit: 4 }, None))
    );
    assert_eq!(
        json::amf3_to_json_with(&v, &values(12)),
        Err(err(ErrorKind::ExpansionLimitExceeded { limit: 12 }, None))
    );
    assert_eq!(
        json::amf3_to_json_with(&v, &values(13))
            .unwrap()
            .to_string(),
        "[[1,2,3],[1,2,3],[1,2,3]]"
    );
}

#[cfg(feature = "utilify-js-json")]
#[test]
fn string_bytes_are_charged_per_expansion() {
    // ["abcd", ref "abcd", ref "abcd"]: 12 string bytes.
    let input = h("09 07 01 06 09 61626364 06 00 06 00");
    let bytes = |n| ToJsonOptions::DEFAULT.max_string_bytes(n);
    let v = amf3::decode(&input).unwrap();
    assert_eq!(
        json::amf3_to_json_with(&v, &bytes(11)),
        Err(err(
            ErrorKind::StringExpansionLimitExceeded { limit: 11 },
            None
        ))
    );
    assert_eq!(
        json::amf3_to_json_with(&v, &bytes(12)).unwrap().to_string(),
        r#"["abcd","abcd","abcd"]"#
    );
    // Object keys count too: AMF 0 [{"abc": 1}, ref, ref] has 9 key bytes.
    let input0 = h("0A 00000003 03 0003 616263 00 3FF0000000000000 000009 07 0001 07 0001");
    let v0 = amf0::decode(&input0).unwrap();
    assert_eq!(
        json::amf0_to_json_with(&v0, &bytes(8)),
        Err(err(
            ErrorKind::StringExpansionLimitExceeded { limit: 8 },
            None
        ))
    );
    assert!(json::amf0_to_json_with(&v0, &bytes(9)).is_ok());
    // The workbench entry point applies the same budget.
    let opts = JsonOptions::new(Format::Amf3).to_json_options(bytes(11));
    assert_eq!(
        decode_to_json(&input, &opts),
        Err(err(
            ErrorKind::StringExpansionLimitExceeded { limit: 11 },
            None
        ))
    );
}

// ---------------------------------------------------------------------------
// Decoding: string and traits references share their table entry.

/// A dense array of an `len`-byte string followed by `refs` references to
/// it (AMF 3 §1.3.2 `U29S-ref`).
fn repeated_string(len: usize, refs: usize) -> Vec<u8> {
    let mut out = vec![0x09];
    write_u29(&mut out, (((refs + 1) as u32) << 1) | 1);
    out.push(0x01);
    out.push(0x06);
    write_u29(&mut out, ((len as u32) << 1) | 1);
    out.extend(std::iter::repeat_n(b'x', len));
    for _ in 0..refs {
        out.extend_from_slice(&[0x06, 0x00]);
    }
    out
}

fn write_u29(out: &mut Vec<u8>, v: u32) {
    if v < 0x80 {
        out.push(v as u8);
    } else if v < 0x4000 {
        out.extend_from_slice(&[(v >> 7) as u8 | 0x80, (v & 0x7F) as u8]);
    } else {
        assert!(v < 0x20_0000);
        out.extend_from_slice(&[
            (v >> 14) as u8 | 0x80,
            (v >> 7) as u8 | 0x80,
            (v & 0x7F) as u8,
        ]);
    }
}

#[test]
fn string_references_share_the_decoded_string() {
    // 24,585 input bytes; copying each reference would retain 64 MiB.
    let input = repeated_string(8192, 8192);
    assert_eq!(input.len(), 24_585);
    let v = amf3::decode(&input).unwrap();
    let amf3::Value::Array(a) = &v else {
        panic!("not an array")
    };
    assert_eq!(a.dense.len(), 8193);
    let amf3::Value::String(first) = &a.dense[0] else {
        panic!("not a string")
    };
    assert_eq!(first.len(), 8192);
    for item in &a.dense {
        let amf3::Value::String(s) = item else {
            panic!("not a string")
        };
        assert!(Arc::ptr_eq(s, first));
    }
    #[cfg(feature = "utilify-js-json")]
    {
        // Converting to JSON copies the strings, within the string budget.
        let opts =
            JsonOptions::AMF3.to_json_options(ToJsonOptions::DEFAULT.max_string_bytes(1 << 20));
        assert_eq!(
            decode_to_json(&input, &opts),
            Err(err(
                ErrorKind::StringExpansionLimitExceeded { limit: 1 << 20 },
                None
            ))
        );
    }
}

#[test]
fn keys_and_names_share_the_decoded_string() {
    // An anonymous object with dynamic members "key" = 1, then a second
    // object with the same traits (U29O-traits-ref 0x01) and the member
    // name sent as U29S-ref 0 ("key" is string-table entry 0; the empty
    // class name is never in the table).
    let input = h("09 05 01 0A 0B 01 07 6B6579 04 01 01 0A 01 00 04 02 01");
    let v = amf3::decode(&input).unwrap();
    let amf3::Value::Array(a) = &v else {
        panic!("not an array")
    };
    let (amf3::Value::Object(x), amf3::Value::Object(y)) = (&a.dense[0], &a.dense[1]) else {
        panic!("not objects")
    };
    assert!(Arc::ptr_eq(&x.traits, &y.traits));
    assert!(Arc::ptr_eq(&x.dynamic[0].0, &y.dynamic[0].0));
    assert_eq!(&*y.dynamic[0].0, "key");
}

#[test]
fn sealed_traits_references_share_the_traits() {
    // Two Point objects; the second uses U29O-traits-ref 0 (AMF 3 §3.12).
    let input = h("09 05 01 0A 23 0B 506F696E74 03 78 03 79 04 01 04 02 0A 01 04 03 04 04");
    let v = amf3::decode(&input).unwrap();
    let amf3::Value::Array(a) = &v else {
        panic!("not an array")
    };
    let (amf3::Value::Object(p), amf3::Value::Object(q)) = (&a.dense[0], &a.dense[1]) else {
        panic!("not objects")
    };
    assert!(Arc::ptr_eq(&p.traits, &q.traits));
    assert_eq!(&*q.traits.class_name, "Point");
}

// ---------------------------------------------------------------------------
// Encoding: externalizable objects cannot carry dynamic members (§3.12).

fn external(traits: Traits, dynamic: Vec<(Arc<str>, amf3::Value)>) -> amf3::Value {
    amf3::Value::Object(amf3::Object {
        traits: traits.into(),
        sealed: vec![],
        dynamic,
        external: Some(vec![amf3::ExternalPart::Value(amf3::Value::Integer(1))]),
    })
}

#[test]
fn externalizable_with_dynamic_members_is_unencodable() {
    let ext_dynamic = Traits {
        class_name: "flex.messaging.io.ArrayCollection".into(),
        sealed_names: vec![],
        dynamic: true,
        externalizable: true,
    };
    // Dynamic members on an externalizable object were silently dropped.
    let v = external(
        ext_dynamic.clone(),
        vec![("lost".into(), amf3::Value::Integer(2))],
    );
    assert_eq!(
        amf3::encode(&v),
        Err(err(
            ErrorKind::Unencodable {
                reason: "dynamic members on an externalizable object"
            },
            None
        ))
    );
    // Dynamic externalizable traits cannot be expressed by U29O-traits-ext
    // (they would decode as non-dynamic), even without members.
    assert_eq!(
        amf3::encode(&external(ext_dynamic, vec![])),
        Err(err(
            ErrorKind::Unencodable {
                reason: "externalizable traits that are dynamic"
            },
            None
        ))
    );
    // Externalizable without dynamic members still round-trips.
    let ok = external(
        Traits {
            class_name: "flex.messaging.io.ArrayCollection".into(),
            externalizable: true,
            ..Traits::default()
        },
        vec![],
    );
    let bytes = amf3::encode(&ok).unwrap();
    assert_eq!(amf3::decode_with(&bytes, &DecodeOptions::FLEX).unwrap(), ok);
}

// ---------------------------------------------------------------------------
// Decoding: a reference's marker must match its target's (§2.2).

#[test]
fn reference_to_a_value_of_another_type_is_rejected() {
    // [ByteArray "a", Date ref 1]: the date reference points to a byte array.
    let input = h("09 05 01 0C 03 61 08 02");
    let error = err(
        ErrorKind::ReferenceTypeMismatch {
            marker: 0x08,
            target_marker: 0x0C,
            index: 1,
        },
        7,
    );
    let expected = Err(error.clone());
    assert_eq!(amf3::decode(&input), expected);
    assert_eq!(amf3::decode_with(&input, &DecodeOptions::FLEX), expected);
    assert_eq!(error.offset(), Some(7));
    // With the matching marker it decodes, and re-encodes unchanged.
    let good = h("09 05 01 0C 03 61 0C 02");
    assert_eq!(amf3::encode(&amf3::decode(&good).unwrap()).unwrap(), good);
}

#[test]
fn reference_marker_checks_cover_every_referenceable_type() {
    // An array that contains an object reference to itself.
    assert_eq!(
        amf3::decode(&h("09 03 01 0A 00")),
        Err(err(
            ErrorKind::ReferenceTypeMismatch {
                marker: 0x0A,
                target_marker: 0x09,
                index: 0
            },
            4
        ))
    );
    // ... and with the array marker (a cycle) it is fine.
    assert_eq!(
        amf3::decode(&h("09 03 01 09 00")).unwrap(),
        amf3::Value::Array(amf3::Array {
            associative: vec![],
            dense: vec![amf3::Value::Reference(0)],
        })
    );
    // XMLDocument (0x07) and XML (0x0B) are different types.
    assert!(matches!(
        kinds(amf3::decode(&h("09 05 01 07 03 61 0B 02"))),
        Err(ErrorKind::ReferenceTypeMismatch {
            marker: 0x0B,
            target_marker: 0x07,
            ..
        })
    ));
    // Each vector type is its own type.
    assert!(matches!(
        kinds(amf3::decode(&h("09 05 01 0D 01 00 0E 02"))),
        Err(ErrorKind::ReferenceTypeMismatch {
            marker: 0x0E,
            target_marker: 0x0D,
            ..
        })
    ));
    // A dictionary reference to an object.
    assert!(matches!(
        kinds(amf3::decode(&h("09 05 01 0A 0B 01 01 11 02"))),
        Err(ErrorKind::ReferenceTypeMismatch {
            marker: 0x11,
            target_marker: 0x0A,
            ..
        })
    ));
    // The tables are shared across AVM+ values in one AMF 0 decode.
    assert!(matches!(
        kinds(amf0::decode(&h("0A 00000002 11 0C 03 61 11 08 00"))),
        Err(ErrorKind::ReferenceTypeMismatch {
            marker: 0x08,
            target_marker: 0x0C,
            ..
        })
    ));
}

// ---------------------------------------------------------------------------
// JSON budgets: keys the conversion synthesises are charged too.

#[cfg(feature = "utilify-js-json")]
#[test]
fn dictionary_keys_are_charged_as_strings() {
    // Dictionary {1: null}: the key becomes the 1-byte string "1".
    let v = amf3::decode(&h("11 03 00 04 01 01")).unwrap();
    let bytes = |n| ToJsonOptions::DEFAULT.max_string_bytes(n);
    assert_eq!(
        json::amf3_to_json_with(&v, &bytes(0)),
        Err(err(
            ErrorKind::StringExpansionLimitExceeded { limit: 0 },
            None
        ))
    );
    assert_eq!(
        json::amf3_to_json_with(&v, &bytes(1)).unwrap().to_string(),
        r#"{"1":null}"#
    );
    // A string key is charged as a value and again as the key.
    let v = amf3::decode(&h("11 03 00 06 05 6162 01")).unwrap();
    assert_eq!(
        json::amf3_to_json_with(&v, &bytes(3)),
        Err(err(
            ErrorKind::StringExpansionLimitExceeded { limit: 3 },
            None
        ))
    );
    assert!(json::amf3_to_json_with(&v, &bytes(4)).is_ok());
}

#[cfg(feature = "utilify-js-json")]
#[test]
fn dictionary_keys_are_charged_per_expansion() {
    // [Dictionary {1: null}, ref 1, ref 1]: three "1" keys.
    let v = amf3::decode(&h("09 07 01 11 03 00 04 01 01 11 02 11 02")).unwrap();
    let bytes = |n| ToJsonOptions::DEFAULT.max_string_bytes(n);
    assert_eq!(
        json::amf3_to_json_with(&v, &bytes(2)),
        Err(err(
            ErrorKind::StringExpansionLimitExceeded { limit: 2 },
            None
        ))
    );
    assert!(json::amf3_to_json_with(&v, &bytes(3)).is_ok());
}

#[cfg(feature = "utilify-js-json")]
#[test]
fn dense_index_keys_of_mixed_arrays_are_charged() {
    // Array {a: null; [null]}: keys "a" and "0", 2 bytes.
    let v = amf3::decode(&h("09 03 03 61 01 01 01")).unwrap();
    let bytes = |n| ToJsonOptions::DEFAULT.max_string_bytes(n);
    assert_eq!(
        json::amf3_to_json_with(&v, &bytes(1)),
        Err(err(
            ErrorKind::StringExpansionLimitExceeded { limit: 1 },
            None
        ))
    );
    assert_eq!(
        json::amf3_to_json_with(&v, &bytes(2)).unwrap().to_string(),
        r#"{"0":null,"a":null}"#
    );
    // Purely dense arrays become JSON arrays: no keys to charge.
    let v = amf3::decode(&h("09 03 01 01")).unwrap();
    assert!(json::amf3_to_json_with(&v, &bytes(0)).is_ok());
}

// ---------------------------------------------------------------------------
// JSON budgets: dates are charged the length of the string they become.

#[cfg(feature = "utilify-js-json")]
#[test]
fn dates_are_charged_their_iso_length() {
    let bytes = |n| ToJsonOptions::DEFAULT.max_string_bytes(n);
    let amf0_date = |ms: f64| {
        amf0::Value::Date(amf0::Date {
            millis: ms,
            time_zone: 0,
        })
    };
    // (time value, bytes of its JSON string)
    let cases = [
        (0.0, 24),                   // 1970-01-01T00:00:00.000Z
        (253_402_300_800_000.0, 27), // +010000-01-01T00:00:00.000Z
        (-62_167_219_200_001.0, 27), // -000001-12-31T23:59:59.999Z
    ];
    for (ms, len) in cases {
        let a3 = amf3::Value::Date(ms);
        let a0 = amf0_date(ms);
        assert_eq!(
            json::amf3_to_json_with(&a3, &bytes(len - 1)),
            Err(err(
                ErrorKind::StringExpansionLimitExceeded { limit: len - 1 },
                None
            ))
        );
        assert_eq!(
            json::amf0_to_json_with(&a0, &bytes(len - 1)),
            Err(err(
                ErrorKind::StringExpansionLimitExceeded { limit: len - 1 },
                None
            ))
        );
        let j = json::amf3_to_json_with(&a3, &bytes(len)).unwrap();
        assert_eq!(j.to_string().len(), len + 2, "{ms}");
        assert!(json::amf0_to_json_with(&a0, &bytes(len)).is_ok());
    }
    // Invalid dates become null and cost no string bytes.
    for ms in [f64::NAN, f64::INFINITY, -f64::INFINITY, 9e15] {
        assert_eq!(
            json::amf3_to_json_with(&amf3::Value::Date(ms), &bytes(0))
                .unwrap()
                .to_string(),
            "null"
        );
        assert_eq!(
            json::amf0_to_json_with(&amf0_date(ms), &bytes(0))
                .unwrap()
                .to_string(),
            "null"
        );
    }
}
