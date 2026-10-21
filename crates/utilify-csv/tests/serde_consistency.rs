//! A struct or map serializes the same through `Writer::serialize`, the
//! document `Serializer` on one value, and the document `Serializer` on a
//! sequence of values, with headers on and off; names count against the
//! record limit only when a header is written or checked.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use std::collections::BTreeMap;

use serde::Serialize;
use utilify_csv::{ErrorKind, Limit, Serializer, WriteOptions, Writer};

#[derive(Serialize)]
struct Row {
    longer_name: u8,
}

fn via_writer<T: Serialize>(v: &T, opts: &WriteOptions) -> Result<Vec<u8>, ErrorKind> {
    let mut w = Writer::new(Vec::new(), opts).unwrap();
    w.serialize(v).map_err(|e| e.into_kind())?;
    w.into_inner().map_err(|e| e.into_error().into_kind())
}

fn via_document<T: Serialize>(v: &T, opts: &WriteOptions) -> Result<Vec<u8>, ErrorKind> {
    let mut w = Writer::new(Vec::new(), opts).unwrap();
    v.serialize(Serializer::new(&mut w))
        .map_err(|e| e.into_kind())?;
    w.into_inner().map_err(|e| e.into_error().into_kind())
}

fn check<T: Serialize>(v: &T, opts: &WriteOptions) -> Result<Vec<u8>, ErrorKind> {
    let a = via_writer(v, opts);
    let b = via_document(v, opts);
    let c = via_document(&[v], opts);
    assert_eq!(a, b, "Writer::serialize vs document value");
    assert_eq!(a, c, "Writer::serialize vs document sequence");
    a
}

#[test]
fn struct_and_map_agree_everywhere() {
    let map = BTreeMap::from([("longer_name", 1u8)]);
    for headers in [false, true] {
        for l in [4usize, 16, 64 << 20] {
            let opts = WriteOptions::RFC4180.has_headers(headers).max_record_len(l);
            let s = check(&Row { longer_name: 1 }, &opts);
            let m = check(&map, &opts);
            assert_eq!(s, m, "headers {headers}, limit {l}");
            match (headers, l) {
                // Without a header the names are not written: 4 bytes fit
                // "1\r\n".
                (false, _) => assert_eq!(s.unwrap(), b"1\r\n"),
                // The header "longer_name\r\n" needs 13 bytes.
                (true, 4) => assert_eq!(
                    s.unwrap_err(),
                    ErrorKind::LimitExceeded {
                        limit: Limit::RecordLen,
                        max: 4
                    }
                ),
                (true, _) => assert_eq!(s.unwrap(), b"longer_name\r\n1\r\n"),
            }
        }
    }
}
