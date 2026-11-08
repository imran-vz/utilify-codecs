//! The wire-level reader (`utilify_amf::wire`): specification vectors for
//! each production (Adobe *AMF 0*, 2006; *AMF 3 Specification*, January
//! 2013), and a differential property test against the value decoders:
//! rebuilding a value from the events gives what `decode_prefix` gives,
//! with the same length, and the same error (kind and offset) on bad
//! input.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
use common::strategies::*;

use std::sync::Arc;

use proptest::prelude::*;
use utilify_amf::amf0::{self, EcmaArray, StrictArray};
use utilify_amf::amf3::{self, Dictionary, ExternalPart, ObjectVector, Vector};
use utilify_amf::wire::{
    Amf0Event, Amf3Event, Amf3String, Event, EventKind, Reader, StringValue, TraitsRef, VectorKind,
};
use utilify_amf::{
    DecodeOptions, EncodeOptions, Error, ErrorKind, ExternalizableRegistry, Format, TableKind,
};

/// Hex to bytes (leaked, so events can borrow them in a test).
fn h(s: &str) -> &'static [u8] {
    let s: String = s.split_whitespace().collect();
    let v: Vec<u8> = (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    v.leak()
}

fn events3(bytes: &[u8]) -> Vec<Event<'_>> {
    Reader::amf3(bytes, &DecodeOptions::STRICT)
        .collect::<Result<_, _>>()
        .unwrap()
}

fn events0(bytes: &[u8]) -> Vec<Event<'_>> {
    Reader::amf0(bytes, &DecodeOptions::STRICT)
        .collect::<Result<_, _>>()
        .unwrap()
}

fn k3<'a, 'b>(e: &'b Event<'a>) -> &'b Amf3Event<'a> {
    match &e.kind {
        EventKind::Amf3(k) => k,
        EventKind::Amf0(k) => panic!("AMF 0 event {k:?}"),
    }
}

fn k0<'a, 'b>(e: &'b Event<'a>) -> &'b Amf0Event<'a> {
    match &e.kind {
        EventKind::Amf0(k) => k,
        EventKind::Amf3(k) => panic!("AMF 3 event {k:?}"),
    }
}

fn first_error(r: Reader<'_>) -> Error {
    r.filter_map(Result::err).next().unwrap()
}

fn inline<'a>(s: &Amf3String<'a>) -> &'a str {
    s.inline_text().unwrap().to_str().unwrap()
}

// ---------------------------------------------------------------------------
// AMF 3.

#[test]
fn amf3_scalars_keep_raw_u29() {
    // §3.6: integer -1 is the U29 0x1FFFFFFF (FF FF FF FF).
    let e = events3(h("04 FF FF FF FF"));
    assert_eq!(
        k3(&e[0]),
        &Amf3Event::Integer {
            raw: 0x1FFF_FFFF,
            value: -1
        }
    );
    assert_eq!((e[0].offset, e[0].end, e[0].marker), (0, 5, Some(0x04)));
    for (hex, ev) in [
        ("00", Amf3Event::Undefined),
        ("01", Amf3Event::Null),
        ("02", Amf3Event::False),
        ("03", Amf3Event::True),
        ("05 3FF0000000000000", Amf3Event::Double(1.0)),
    ] {
        assert_eq!(k3(&events3(h(hex))[0]), &ev, "{hex}");
    }
}

#[test]
fn amf3_strings_inline_and_by_reference() {
    // §1.3.2: an array of "ab", "", "ab" (reference 0).
    let bytes = h("09 07 01 06 05 61 62 06 01 06 00");
    let e = events3(bytes);
    let strings: Vec<&Amf3String> = e
        .iter()
        .filter_map(|e| match k3(e) {
            Amf3Event::String(s) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(strings[0].offset, 4);
    assert_eq!(strings[0].header, 0x05);
    assert!(matches!(
        strings[0].value,
        StringValue::Inline { index: Some(0), .. }
    ));
    assert_eq!(inline(strings[0]), "ab");
    assert!(matches!(
        strings[1].value,
        StringValue::Inline { index: None, .. }
    ));
    assert_eq!(strings[2].value, StringValue::Reference(0));
    assert_eq!((strings[2].offset, strings[2].header), (10, 0));
    // The reader resolves on request.
    let mut r = Reader::amf3(bytes, &DecodeOptions::STRICT);
    while r.next().is_some() {}
    assert_eq!(r.string(0).unwrap().to_str(), Some("ab"));
    assert_eq!(r.position(), bytes.len());
}

#[test]
fn amf3_array_parts_in_wire_order() {
    // §3.11: dense count 1, associative {k: 1}, dense [true].
    let e = events3(h("09 03 03 6B 04 01 01 03"));
    assert_eq!(
        k3(&e[0]),
        &Amf3Event::ArrayStart {
            header: 0x03,
            index: 0,
            dense_count: 1
        }
    );
    let Amf3Event::Key(k) = k3(&e[1]) else {
        panic!()
    };
    assert_eq!((inline(k), e[1].depth), ("k", 1));
    assert_eq!(k3(&e[2]), &Amf3Event::Integer { raw: 1, value: 1 });
    assert_eq!(k3(&e[3]), &Amf3Event::KeyListEnd);
    assert_eq!((e[3].offset, e[3].end), (6, 7));
    assert_eq!(k3(&e[4]), &Amf3Event::True);
    assert_eq!(k3(&e[5]), &Amf3Event::End);
    assert_eq!((e[5].offset, e[5].end, e[5].depth), (8, 8, 0));
    assert_eq!(e.len(), 6);
}

#[test]
fn amf3_object_traits_inline_then_by_reference() {
    // §3.12: [Point{x: 1, y: 2} dynamic {z: 3}, Point by traits reference].
    let bytes = h("09 05 01
                   0A 2B 0B 50 6F 69 6E 74 03 78 03 79 04 01 04 02 03 7A 04 03 01
                   0A 01 04 04 04 05 01");
    let e = events3(bytes);
    assert_eq!(k3(&e[1]), &Amf3Event::KeyListEnd);
    let Amf3Event::ObjectStart {
        header,
        index,
        traits_ref,
        traits,
    } = k3(&e[2])
    else {
        panic!("{e:?}")
    };
    assert_eq!(
        (*header, *index, *traits_ref),
        (0x2B, 1, TraitsRef::Inline { index: 0 })
    );
    assert_eq!(inline(&traits.class_name), "Point");
    assert!(traits.dynamic && !traits.externalizable);
    let names: Vec<&str> = traits.sealed_names.iter().map(inline).collect();
    assert_eq!(names, ["x", "y"]);
    assert_eq!((e[2].offset, e[2].end, traits.offset), (3, 15, 4));
    // Sealed values, then the dynamic member and its terminator.
    assert_eq!(k3(&e[3]), &Amf3Event::Integer { raw: 1, value: 1 });
    assert_eq!(k3(&e[4]), &Amf3Event::Integer { raw: 2, value: 2 });
    assert!(matches!(k3(&e[5]), Amf3Event::Key(k) if inline(k) == "z"));
    assert_eq!(k3(&e[6]), &Amf3Event::Integer { raw: 3, value: 3 });
    assert_eq!(k3(&e[7]), &Amf3Event::KeyListEnd);
    assert_eq!(k3(&e[8]), &Amf3Event::End);
    // The second object: traits reference 0 (U29O 0b0001), still dynamic.
    let Amf3Event::ObjectStart {
        header,
        index,
        traits_ref,
        traits: t2,
    } = k3(&e[9])
    else {
        panic!()
    };
    assert_eq!(
        (*header, *index, *traits_ref),
        (0x01, 2, TraitsRef::Reference { index: 0 })
    );
    assert!(Arc::ptr_eq(traits, t2));
    assert_eq!(k3(&e[10]), &Amf3Event::Integer { raw: 4, value: 4 });
    assert_eq!(k3(&e[11]), &Amf3Event::Integer { raw: 5, value: 5 });
    assert_eq!(k3(&e[12]), &Amf3Event::KeyListEnd);
    assert_eq!(k3(&e[13]), &Amf3Event::End);
    assert_eq!(k3(&e[14]), &Amf3Event::End);
    assert_eq!(e.len(), 15);
}

#[test]
fn amf3_object_references_are_unresolved_and_checked() {
    // §2.2: an array holding a reference to itself (index 0), by the array
    // marker.
    let e = events3(h("09 03 01 09 00"));
    assert_eq!(
        k3(&e[2]),
        &Amf3Event::Reference {
            header: 0,
            index: 0
        }
    );
    assert_eq!(e[2].marker, Some(0x09));
    // A date reference to the array.
    let err = first_error(Reader::amf3(h("09 03 01 08 00"), &DecodeOptions::STRICT));
    assert_eq!(
        err.kind(),
        &ErrorKind::ReferenceTypeMismatch {
            marker: 0x08,
            target_marker: 0x09,
            index: 0
        }
    );
    assert_eq!(err.offset(), Some(4));
    // Missing string, traits and object entries.
    for (hex, table, index, offset) in [
        ("06 02", TableKind::Amf3String, 1, 1),
        ("0A 05", TableKind::Amf3Traits, 1, 1),
        ("0C 04", TableKind::Amf3Object, 2, 1),
    ] {
        let err = first_error(Reader::amf3(h(hex), &DecodeOptions::STRICT));
        assert_eq!(err.kind(), &ErrorKind::InvalidReference { table, index });
        assert_eq!(err.offset(), Some(offset), "{hex}");
    }
}

#[test]
fn amf3_leaves_with_headers() {
    let e = events3(h("0C 05 AA BB"));
    assert_eq!(
        k3(&e[0]),
        &Amf3Event::ByteArray {
            header: 5,
            index: 0,
            bytes: &[0xAA, 0xBB]
        }
    );
    let e = events3(h("08 01 0000000000000000"));
    assert_eq!(
        k3(&e[0]),
        &Amf3Event::Date {
            header: 1,
            index: 0,
            millis: 0.0
        }
    );
    for (marker, xml_doc) in [(0x07u8, true), (0x0B, false)] {
        let bytes = [marker, 0x03, b'x'];
        let e = events3(&bytes);
        match k3(&e[0]) {
            Amf3Event::XmlDocument { header, text, .. } if xml_doc => {
                assert_eq!((*header, text.to_str()), (3, Some("x")));
            }
            Amf3Event::Xml { header, text, .. } if !xml_doc => {
                assert_eq!((*header, text.to_str()), (3, Some("x")));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn amf3_vectors_kind_fixed_and_elements() {
    // §3.15: Vector.<int> fixed [1, -1].
    let e = events3(h("0D 05 01 00000001 FFFFFFFF"));
    assert_eq!(
        k3(&e[0]),
        &Amf3Event::VectorStart {
            header: 5,
            index: 0,
            kind: VectorKind::Int,
            count: 2,
            fixed: true,
            type_name: None
        }
    );
    assert_eq!(k3(&e[1]), &Amf3Event::IntElement(1));
    assert_eq!(k3(&e[2]), &Amf3Event::IntElement(-1));
    assert_eq!((e[2].offset, e[2].end, e[2].depth), (7, 11, 1));
    assert_eq!(k3(&e[3]), &Amf3Event::End);
    let e = events3(h("0E 03 00 FFFFFFFF"));
    assert_eq!(k3(&e[1]), &Amf3Event::UintElement(u32::MAX));
    let e = events3(h("0F 03 00 3FF0000000000000"));
    assert_eq!(k3(&e[1]), &Amf3Event::DoubleElement(1.0));
    // Vector.<*> not fixed [null].
    let e = events3(h("10 03 00 03 2A 01"));
    let Amf3Event::VectorStart {
        kind,
        fixed,
        type_name,
        ..
    } = k3(&e[0])
    else {
        panic!()
    };
    assert_eq!((*kind, *fixed), (VectorKind::Object, false));
    assert_eq!(inline(type_name.as_ref().unwrap()), "*");
    assert_eq!(k3(&e[1]), &Amf3Event::Null);
    // The fixed flag must be 0 or 1.
    let err = first_error(Reader::amf3(h("0D 01 02"), &DecodeOptions::STRICT));
    assert_eq!(err.kind(), &ErrorKind::InvalidFlag { value: 2 });
    assert_eq!(err.offset(), Some(2));
}

#[test]
fn amf3_dictionary() {
    // §3.16: weak keys, {1: true}.
    let e = events3(h("11 03 01 04 01 03"));
    assert_eq!(
        k3(&e[0]),
        &Amf3Event::DictionaryStart {
            header: 3,
            index: 0,
            count: 1,
            weak_keys: true
        }
    );
    assert_eq!(k3(&e[1]), &Amf3Event::Integer { raw: 1, value: 1 });
    assert_eq!(k3(&e[2]), &Amf3Event::True);
    assert_eq!(k3(&e[3]), &Amf3Event::End);
}

fn collection(class: &str) -> Vec<u8> {
    // object, U29O-traits-ext, class name, body: an empty dense array.
    let mut b = vec![0x0A, 0x07, (class.len() as u8) << 1 | 1];
    b.extend_from_slice(class.as_bytes());
    b.extend_from_slice(&[0x09, 0x01, 0x01]);
    b
}

#[test]
fn amf3_externalizable_without_handler_stops() {
    let bytes = collection("com.example.Opaque");
    let mut r = Reader::amf3(&bytes, &DecodeOptions::STRICT);
    let start = r.next().unwrap().unwrap();
    let Amf3Event::ObjectStart { header, traits, .. } = k3(&start) else {
        panic!()
    };
    assert_eq!(*header, 0x07);
    assert!(traits.externalizable && traits.sealed_names.is_empty());
    let stop = r.next().unwrap().unwrap();
    assert_eq!(
        k3(&stop),
        &Amf3Event::OpaqueExternalizable {
            class_name: r.string(0).unwrap(),
            rest: &[0x09, 0x01, 0x01]
        }
    );
    assert_eq!((stop.offset, stop.end, stop.depth), (21, 24, 1));
    assert!(r.next().is_none());
    assert!(r.is_stopped());
    assert_eq!(r.position(), 21);
}

#[test]
fn amf3_externalizable_with_handler_reads_body() {
    let bytes = collection("flex.messaging.io.ArrayCollection");
    let e: Vec<_> = Reader::amf3(&bytes, &DecodeOptions::FLEX)
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(matches!(k3(&e[1]), Amf3Event::ArrayStart { index: 1, .. }));
    assert_eq!(e[1].depth, 1);
    assert_eq!(k3(&e[2]), &Amf3Event::KeyListEnd);
    assert_eq!(k3(&e[3]), &Amf3Event::End);
    assert_eq!(k3(&e[4]), &Amf3Event::End);
    assert_eq!(e.len(), 5);

    // Byte parts, as a handler directs.
    struct TwoBytes;
    impl utilify_amf::Externalizable for TwoBytes {
        fn next_part(
            &self,
            _: &str,
            parts: &utilify_amf::Parts<'_>,
        ) -> utilify_amf::Result<utilify_amf::PartKind> {
            Ok(if parts.is_empty() {
                utilify_amf::PartKind::Bytes(2)
            } else {
                utilify_amf::PartKind::End
            })
        }
    }
    let options =
        DecodeOptions::STRICT.externalizable(ExternalizableRegistry::new().with("B", TwoBytes));
    let e: Vec<_> = Reader::amf3(h("0A 07 03 42 AA BB"), &options)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(k3(&e[1]), &Amf3Event::ExternalBytes(&[0xAA, 0xBB]));
    assert_eq!(k3(&e[2]), &Amf3Event::End);
}

#[test]
fn amf3_lossy_text_keeps_bytes() {
    let bytes = h("06 05 FF 61");
    let err = first_error(Reader::amf3(bytes, &DecodeOptions::STRICT));
    assert_eq!(
        (err.kind(), err.offset()),
        (&ErrorKind::InvalidUtf8, Some(2))
    );
    let e: Vec<_> = Reader::amf3(bytes, &DecodeOptions::STRICT.lossy_utf8(true))
        .collect::<Result<_, _>>()
        .unwrap();
    let Amf3Event::String(s) = k3(&e[0]) else {
        panic!()
    };
    let t = s.inline_text().unwrap();
    assert_eq!((t.as_bytes(), t.to_str()), (&[0xFF, b'a'][..], None));
    assert_eq!(t.to_string_lossy(), "\u{FFFD}a");
}

// ---------------------------------------------------------------------------
// AMF 0.

#[test]
fn amf0_object_ecma_strict_and_end_markers() {
    // §2.10: ECMA array declared count 7, {a: [null]} (§2.12 strict array).
    let e = events0(h("08 00000007 0001 61 0A 00000001 05 0000 09"));
    assert_eq!(
        k0(&e[0]),
        &Amf0Event::EcmaArrayStart {
            index: 0,
            declared_count: 7
        }
    );
    assert!(matches!(k0(&e[1]), Amf0Event::Key(k) if k.to_str() == Some("a")));
    assert_eq!(
        k0(&e[2]),
        &Amf0Event::StrictArrayStart { index: 1, count: 1 }
    );
    assert_eq!((k0(&e[3]), e[3].depth), (&Amf0Event::Null, 2));
    assert_eq!(k0(&e[4]), &Amf0Event::End);
    assert_eq!((e[4].offset, e[4].end, e[4].depth), (14, 14, 1));
    assert_eq!(k0(&e[5]), &Amf0Event::End);
    assert_eq!((e[5].offset, e[5].end, e[5].depth), (14, 17, 0));

    // §2.18: typed object, then a reference to it (§2.9) inside.
    let e = events0(h("10 0001 43 0001 72 07 0000 0000 09"));
    assert!(matches!(
        k0(&e[0]),
        Amf0Event::TypedObjectStart { index: 0, class_name } if class_name.to_str() == Some("C")
    ));
    assert_eq!(k0(&e[2]), &Amf0Event::Reference(0));
    assert_eq!(e[2].marker, Some(0x07));
    let err = first_error(Reader::amf0(h("07 0000"), &DecodeOptions::STRICT));
    assert_eq!(
        (err.kind(), err.offset()),
        (
            &ErrorKind::InvalidReference {
                table: TableKind::Amf0Object,
                index: 0
            },
            Some(1)
        )
    );
}

#[test]
fn amf0_leaves() {
    for (hex, ev) in [
        ("00 3FF0000000000000", Amf0Event::Number(1.0)),
        ("01 02", Amf0Event::Boolean(2)),
        ("05", Amf0Event::Null),
        ("06", Amf0Event::Undefined),
        ("0D", Amf0Event::Unsupported),
        (
            "0B 0000000000000000 FFFF",
            Amf0Event::Date {
                millis: 0.0,
                time_zone: -1,
            },
        ),
    ] {
        assert_eq!(k0(&events0(h(hex))[0]), &ev, "{hex}");
    }
    let e = events0(h("02 0001 61"));
    assert!(matches!(k0(&e[0]), Amf0Event::String(s) if s.to_str() == Some("a")));
    let e = events0(h("0C 00000001 61"));
    assert!(matches!(k0(&e[0]), Amf0Event::LongString(s) if s.to_str() == Some("a")));
    let e = events0(h("0F 00000001 61"));
    assert!(matches!(k0(&e[0]), Amf0Event::XmlDocument(s) if s.to_str() == Some("a")));
    for (hex, kind) in [
        ("04", ErrorKind::UnsupportedMarker { marker: 4 }),
        ("09", ErrorKind::UnsupportedMarker { marker: 9 }),
        ("12", ErrorKind::UnknownMarker { marker: 0x12 }),
    ] {
        let err = first_error(Reader::amf0(h(hex), &DecodeOptions::STRICT));
        assert_eq!((err.kind(), err.offset()), (&kind, Some(0)));
    }
}

#[test]
fn amf0_avm_plus_shares_amf3_tables_within_a_value() {
    // §3.1 / AMF 3 §4.1: strict array of two AVM+ strings, the second a
    // reference to the first.
    let e = events0(h("0A 00000002 11 06 05 61 62 11 06 00"));
    assert_eq!(k0(&e[1]), &Amf0Event::AvmPlus);
    assert_eq!((e[1].depth, e[2].depth), (1, 1));
    assert!(matches!(k3(&e[2]), Amf3Event::String(s) if inline(s) == "ab"));
    assert!(matches!(k3(&e[4]), Amf3Event::String(s) if s.reference() == Some(0)));
    assert_eq!(k0(&e[5]), &Amf0Event::End);
}

#[test]
fn sequence_mode_reads_until_the_end_with_fresh_tables() {
    // Two AMF 0 values: an AVM+ string "ab", then an AVM+ reference to
    // string 0, which does not exist in the second value's tables.
    let bytes = h("11 06 05 61 62 11 06 00");
    let r = Reader::amf0(bytes, &DecodeOptions::STRICT);
    assert_eq!(r.count(), 2);
    let mut r = Reader::amf0(bytes, &DecodeOptions::STRICT).sequence(true);
    assert!(r.next().unwrap().is_ok());
    assert!(r.next().unwrap().is_ok());
    assert!(r.next().unwrap().is_ok());
    let err = r.next().unwrap().unwrap_err();
    assert_eq!(err.offset(), Some(7));
    assert!(r.next().is_none());
    // Without a reference it reads both.
    let bytes = h("00 3FF0000000000000 05 06");
    let e: Vec<_> = Reader::new(bytes, &DecodeOptions::STRICT, Format::Amf0)
        .sequence(true)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(e.len(), 3);
    assert!(e.iter().all(|e| e.depth == 0));
}

#[test]
fn depth_limit_and_deep_input() {
    let mut deep = [0x09, 0x03, 0x01].repeat(10);
    deep.push(0x01);
    let options = DecodeOptions::STRICT.max_depth(10);
    assert!(
        Reader::amf3(&deep, &options)
            .collect::<Result<Vec<_>, _>>()
            .is_ok()
    );
    let err = first_error(Reader::amf3(&deep, &DecodeOptions::STRICT.max_depth(9)));
    assert_eq!(
        (err.kind(), err.offset()),
        (&ErrorKind::DepthLimitExceeded { limit: 9 }, Some(27))
    );
    // Far deeper than the default limit, on a small stack: an error, no
    // overflow.
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let deep = [0x09u8, 0x03, 0x01].repeat(100_000);
            let err = first_error(Reader::amf3(&deep, &DecodeOptions::STRICT));
            assert!(matches!(err.kind(), ErrorKind::DepthLimitExceeded { .. }));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn depth_is_checked_before_sealed_names() {
    // Found by the differential test: at the limit, an object with inline
    // traits fails at its marker after the class name, before its sealed
    // names are read (as in the value decoders), even if they are cut.
    let options = DecodeOptions::STRICT.max_depth(1);
    let bytes = h("09 03 01 0A 2B 0B 50 6F 69 6E 74");
    let err = first_error(Reader::amf3(bytes, &options));
    assert_eq!(
        (err.kind(), err.offset()),
        (&ErrorKind::DepthLimitExceeded { limit: 1 }, Some(3))
    );
    check3(bytes, &options);
}

#[test]
fn truncated_input_reports_position() {
    let err = first_error(Reader::amf0(h("02 0005 61"), &DecodeOptions::STRICT));
    assert_eq!(
        (err.kind(), err.offset()),
        (&ErrorKind::UnexpectedEof, Some(3))
    );
    let err = first_error(Reader::amf3(h("09 03"), &DecodeOptions::STRICT));
    assert_eq!(
        (err.kind(), err.offset()),
        (&ErrorKind::UnexpectedEof, Some(2))
    );
    let err = first_error(Reader::amf3(&[], &DecodeOptions::STRICT));
    assert_eq!(
        (err.kind(), err.offset()),
        (&ErrorKind::UnexpectedEof, Some(0))
    );
}

// ---------------------------------------------------------------------------
// Differential: rebuilding values from events.

enum Open {
    Avm,
    Obj0(amf0::Object, Option<String>),
    Ecma(EcmaArray, Option<String>),
    Strict(StrictArray),
    Arr(amf3::Array, Option<Arc<str>>),
    Obj3(amf3::Object, Option<Arc<str>>),
    VInt(Vector<i32>),
    VUint(Vector<u32>),
    VDouble(Vector<f64>),
    VObj(ObjectVector),
    Dict(Dictionary, Option<amf3::Value>),
}

enum Built {
    V0(amf0::Value),
    V3(amf3::Value),
}

fn text_of(r: &Reader<'_>, s: &Amf3String<'_>) -> Arc<str> {
    r.resolve(s).unwrap().to_string_lossy().into()
}

/// Rebuilds the values the events describe (resolving strings through the
/// reader), or the reader's error.
fn rebuild(mut r: Reader<'_>) -> (Result<Vec<Built>, Error>, usize, bool) {
    let mut stack: Vec<Open> = Vec::new();
    let mut out = Vec::new();
    loop {
        let e = match r.next() {
            None => break,
            Some(Err(e)) => return (Err(e), r.position(), false),
            Some(Ok(e)) => e,
        };
        let mut done: Option<Built> = None;
        match e.kind {
            EventKind::Amf0(k) => match k {
                Amf0Event::Number(n) => done = Some(Built::V0(amf0::Value::Number(n))),
                Amf0Event::Boolean(b) => done = Some(Built::V0(amf0::Value::Boolean(b != 0))),
                Amf0Event::String(s) => {
                    done = Some(Built::V0(amf0::Value::String(s.to_string_lossy().into())));
                }
                Amf0Event::LongString(s) => {
                    done = Some(Built::V0(amf0::Value::LongString(
                        s.to_string_lossy().into(),
                    )));
                }
                Amf0Event::XmlDocument(s) => {
                    done = Some(Built::V0(amf0::Value::XmlDocument(
                        s.to_string_lossy().into(),
                    )));
                }
                Amf0Event::ObjectStart { .. } => stack.push(Open::Obj0(
                    amf0::Object {
                        class_name: None,
                        properties: vec![],
                    },
                    None,
                )),
                Amf0Event::TypedObjectStart { class_name, .. } => stack.push(Open::Obj0(
                    amf0::Object {
                        class_name: Some(class_name.to_string_lossy().into()),
                        properties: vec![],
                    },
                    None,
                )),
                Amf0Event::EcmaArrayStart { declared_count, .. } => stack.push(Open::Ecma(
                    EcmaArray {
                        count: declared_count,
                        properties: vec![],
                    },
                    None,
                )),
                Amf0Event::StrictArrayStart { .. } => {
                    stack.push(Open::Strict(StrictArray::from(Vec::new())));
                }
                Amf0Event::Key(k) => match stack.last_mut() {
                    Some(Open::Obj0(_, key) | Open::Ecma(_, key)) => {
                        *key = Some(k.to_string_lossy().into());
                    }
                    _ => panic!("key outside an AMF 0 object"),
                },
                Amf0Event::Null => done = Some(Built::V0(amf0::Value::Null)),
                Amf0Event::Undefined => done = Some(Built::V0(amf0::Value::Undefined)),
                Amf0Event::Unsupported => done = Some(Built::V0(amf0::Value::Unsupported)),
                Amf0Event::Reference(i) => done = Some(Built::V0(amf0::Value::Reference(i))),
                Amf0Event::Date { millis, time_zone } => {
                    done = Some(Built::V0(amf0::Value::Date(amf0::Date {
                        millis,
                        time_zone,
                    })));
                }
                Amf0Event::AvmPlus => stack.push(Open::Avm),
                Amf0Event::End => {
                    done = Some(Built::V0(match stack.pop() {
                        Some(Open::Obj0(o, _)) => amf0::Value::Object(o),
                        Some(Open::Ecma(a, _)) => amf0::Value::EcmaArray(a),
                        Some(Open::Strict(a)) => amf0::Value::StrictArray(a),
                        _ => panic!("AMF 0 end"),
                    }));
                }
                other => panic!("{other:?}"),
            },
            EventKind::Amf3(k) => {
                let v3 = |v| Some(Built::V3(v));
                match k {
                    Amf3Event::Undefined => done = v3(amf3::Value::Undefined),
                    Amf3Event::Null => done = v3(amf3::Value::Null),
                    Amf3Event::False => done = v3(amf3::Value::Boolean(false)),
                    Amf3Event::True => done = v3(amf3::Value::Boolean(true)),
                    Amf3Event::Integer { value, .. } => done = v3(amf3::Value::Integer(value)),
                    Amf3Event::Double(d) => done = v3(amf3::Value::Double(d)),
                    Amf3Event::String(s) => done = v3(amf3::Value::String(text_of(&r, &s))),
                    Amf3Event::Reference { index, .. } => {
                        done = v3(amf3::Value::Reference(index));
                    }
                    Amf3Event::XmlDocument { text, .. } => {
                        done = v3(amf3::Value::XmlDocument(text.to_string_lossy().into()));
                    }
                    Amf3Event::Xml { text, .. } => {
                        done = v3(amf3::Value::Xml(text.to_string_lossy().into()));
                    }
                    Amf3Event::Date { millis, .. } => done = v3(amf3::Value::Date(millis)),
                    Amf3Event::ByteArray { bytes, .. } => {
                        done = v3(amf3::Value::ByteArray(bytes.to_vec()));
                    }
                    Amf3Event::ArrayStart { .. } => {
                        stack.push(Open::Arr(amf3::Array::default(), None));
                    }
                    Amf3Event::ObjectStart { traits, .. } => {
                        let t = amf3::Traits {
                            class_name: text_of(&r, &traits.class_name),
                            sealed_names: traits
                                .sealed_names
                                .iter()
                                .map(|s| text_of(&r, s))
                                .collect(),
                            dynamic: traits.dynamic,
                            externalizable: traits.externalizable,
                        };
                        stack.push(Open::Obj3(
                            amf3::Object {
                                traits: Arc::new(t),
                                sealed: vec![],
                                dynamic: vec![],
                                external: traits.externalizable.then(Vec::new),
                            },
                            None,
                        ));
                    }
                    Amf3Event::VectorStart {
                        kind,
                        fixed,
                        type_name,
                        ..
                    } => stack.push(match kind {
                        VectorKind::Int => Open::VInt(Vector {
                            fixed,
                            items: vec![],
                        }),
                        VectorKind::Uint => Open::VUint(Vector {
                            fixed,
                            items: vec![],
                        }),
                        VectorKind::Double => Open::VDouble(Vector {
                            fixed,
                            items: vec![],
                        }),
                        VectorKind::Object => Open::VObj(ObjectVector {
                            fixed,
                            type_name: text_of(&r, &type_name.unwrap()),
                            items: vec![],
                        }),
                    }),
                    Amf3Event::DictionaryStart { weak_keys, .. } => stack.push(Open::Dict(
                        Dictionary {
                            weak_keys,
                            entries: vec![],
                        },
                        None,
                    )),
                    Amf3Event::Key(s) => match stack.last_mut() {
                        Some(Open::Arr(_, key) | Open::Obj3(_, key)) => {
                            *key = Some(text_of(&r, &s));
                        }
                        _ => panic!("key"),
                    },
                    Amf3Event::KeyListEnd => {}
                    Amf3Event::IntElement(i) => match stack.last_mut() {
                        Some(Open::VInt(v)) => v.items.push(i),
                        _ => panic!(),
                    },
                    Amf3Event::UintElement(i) => match stack.last_mut() {
                        Some(Open::VUint(v)) => v.items.push(i),
                        _ => panic!(),
                    },
                    Amf3Event::DoubleElement(d) => match stack.last_mut() {
                        Some(Open::VDouble(v)) => v.items.push(d),
                        _ => panic!(),
                    },
                    Amf3Event::ExternalBytes(b) => match stack.last_mut() {
                        Some(Open::Obj3(o, _)) => o
                            .external
                            .get_or_insert_with(Vec::new)
                            .push(ExternalPart::Bytes(b.to_vec())),
                        _ => panic!(),
                    },
                    Amf3Event::OpaqueExternalizable { .. } => {
                        assert!(r.next().is_none());
                        return (Ok(out), r.position(), true);
                    }
                    Amf3Event::End => {
                        done = v3(match stack.pop() {
                            Some(Open::Arr(a, _)) => amf3::Value::Array(a),
                            Some(Open::Obj3(o, _)) => amf3::Value::Object(o),
                            Some(Open::VInt(v)) => amf3::Value::VectorInt(v),
                            Some(Open::VUint(v)) => amf3::Value::VectorUint(v),
                            Some(Open::VDouble(v)) => amf3::Value::VectorDouble(v),
                            Some(Open::VObj(v)) => amf3::Value::VectorObject(v),
                            Some(Open::Dict(d, _)) => amf3::Value::Dictionary(d),
                            _ => panic!("AMF 3 end"),
                        });
                    }
                    other => panic!("{other:?}"),
                }
            }
        }
        // Attach completed values upwards.
        while let Some(value) = done.take() {
            match (stack.last_mut(), value) {
                (None, v) => out.push(v),
                (Some(Open::Avm), Built::V3(v)) => {
                    stack.pop();
                    done = Some(Built::V0(amf0::Value::AvmPlus(Box::new(v))));
                }
                (Some(Open::Obj0(o, key)), Built::V0(v)) => {
                    o.properties.push((key.take().unwrap(), v));
                }
                (Some(Open::Ecma(a, key)), Built::V0(v)) => {
                    a.properties.push((key.take().unwrap(), v));
                }
                (Some(Open::Strict(a)), Built::V0(v)) => a.values.push(v),
                (Some(Open::Arr(a, key)), Built::V3(v)) => match key.take() {
                    Some(k) => a.associative.push((k, v)),
                    None => a.dense.push(v),
                },
                (Some(Open::Obj3(o, key)), Built::V3(v)) => {
                    if let Some(parts) = &mut o.external {
                        parts.push(ExternalPart::Value(v));
                    } else if o.sealed.len() < o.traits.sealed_names.len() {
                        o.sealed.push(v);
                    } else {
                        o.dynamic.push((key.take().unwrap(), v));
                    }
                }
                (Some(Open::VObj(vec)), Built::V3(v)) => vec.items.push(v),
                (Some(Open::Dict(d, key)), Built::V3(v)) => match key.take() {
                    Some(k) => d.entries.push((k, v)),
                    None => *key = Some(v),
                },
                _ => panic!("value of the wrong format"),
            }
        }
    }
    assert!(stack.is_empty());
    (Ok(out), r.position(), false)
}

/// Error kinds of the value decoders' memory limits, which the wire reader
/// (building nothing) does not have.
fn is_value_limit(kind: &ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::ValueSizeLimitExceeded { .. } | ErrorKind::NodeLimitExceeded { .. }
    )
}

/// The reader's error matches the decoder's. One difference is expected:
/// the decoders validate long payloads (AMF 0 long strings and XML, long
/// AMF 3 strings) as they arrive, so a truncated payload with invalid
/// UTF-8 before the cut is `InvalidUtf8` there and `UnexpectedEof` (at the
/// payload) in the reader, which validates a string once it has all of it.
fn same_error(bytes: &[u8], got: Option<Error>, want: Error) {
    let got = got.expect("the reader fails too");
    if got.kind() == &ErrorKind::UnexpectedEof && want.kind() == &ErrorKind::InvalidUtf8 {
        assert!(got.offset() <= want.offset(), "{got:?} / {want:?}");
        return;
    }
    assert_eq!(got, want, "input {bytes:02X?}");
}

fn check0(bytes: &[u8], options: &DecodeOptions) {
    let (got, pos, stopped) = rebuild(Reader::amf0(bytes, options));
    match amf0::decode_prefix(bytes, options) {
        Ok((v, n)) => {
            let got = got.unwrap();
            assert!(!stopped);
            assert_eq!(got.len(), 1);
            let Built::V0(g) = &got[0] else { panic!() };
            // (Through the encoder, so NaN compares equal.)
            assert_eq!(amf0::encode(g).unwrap(), amf0::encode(&v).unwrap());
            assert_eq!(pos, n);
        }
        Err(e) if matches!(e.kind(), ErrorKind::Externalizable { .. }) => assert!(stopped),
        Err(e) if is_value_limit(e.kind()) => assert!(got.is_err() || stopped),
        Err(e) => same_error(bytes, got.err(), e),
    }
}

fn check3(bytes: &[u8], options: &DecodeOptions) {
    let (got, pos, stopped) = rebuild(Reader::amf3(bytes, options));
    match amf3::decode_prefix(bytes, options) {
        Ok((v, n)) => {
            let got = got.unwrap();
            assert!(!stopped);
            assert_eq!(got.len(), 1);
            let Built::V3(g) = &got[0] else { panic!() };
            assert_eq!(amf3::encode(g).unwrap(), amf3::encode(&v).unwrap());
            assert_eq!(pos, n);
        }
        Err(e) if matches!(e.kind(), ErrorKind::Externalizable { .. }) => assert!(stopped),
        Err(e) if is_value_limit(e.kind()) => assert!(got.is_err() || stopped),
        Err(e) => same_error(bytes, got.err(), e),
    }
}

fn option_sets() -> [DecodeOptions; 3] {
    [
        DecodeOptions::STRICT,
        DecodeOptions::FLEX,
        DecodeOptions::FLEX.lossy_utf8(true).max_depth(3),
    ]
}

/// Corrupts `bytes`: flips bytes at the given positions, then truncates.
fn mutate(mut bytes: Vec<u8>, flips: &[(usize, u8)], cut: Option<usize>) -> Vec<u8> {
    if !bytes.is_empty() {
        for &(i, x) in flips {
            let n = bytes.len();
            bytes[i % n] ^= x;
        }
    }
    if let Some(c) = cut {
        bytes.truncate(c % (bytes.len() + 1));
    }
    bytes
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn amf3_matches_the_value_decoder(
        v in amf3_value(),
        refs in any::<bool>(),
        flips in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..3),
        cut in proptest::option::of(any::<usize>()),
    ) {
        let enc = EncodeOptions::DEFAULT.string_references(refs).traits_references(refs);
        let Ok(bytes) = amf3::encode_with(&v, &enc) else { return Ok(()) };
        for options in option_sets() {
            check3(&bytes, &options);
            check3(&mutate(bytes.clone(), &flips, cut), &options);
        }
    }

    #[test]
    fn amf0_matches_the_value_decoder(
        v in amf0_value(),
        flips in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..3),
        cut in proptest::option::of(any::<usize>()),
    ) {
        let Ok(bytes) = amf0::encode(&v) else { return Ok(()) };
        for options in option_sets() {
            check0(&bytes, &options);
            check0(&mutate(bytes.clone(), &flips, cut), &options);
        }
    }

    #[test]
    fn arbitrary_bytes_match_the_value_decoders(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        for options in option_sets() {
            check0(&bytes, &options);
            check3(&bytes, &options);
        }
    }
}
