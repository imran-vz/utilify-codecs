//! Regression tests for library review round 4: retained tables and value
//! traversal within the buffer budget (no thread-local lending); bounded
//! decoder work per poll, including zero-input parts and long payloads;
//! `max_message_len` and `read_message`; externalizable handlers asked once
//! per part on every serde entry point; the reserved
//! `$utilify_amf::Externalized` newtype and its payload checks.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use serde::Serialize;
use serde::ser::{SerializeSeq, SerializeStruct};
use utilify_amf::{
    DecodeOptions, EncodeOptions, ErrorKind, Externalizable, ExternalizableRegistry, PartKind,
    Parts, amf0, amf3,
};

#[global_allocator]
static ALLOC: utilify_alloc_counter::Counting = utilify_alloc_counter::Counting;

fn poll_once<T>(f: &mut Pin<Box<dyn Future<Output = T> + '_>>) -> Poll<T> {
    f.as_mut().poll(&mut Context::from_waker(Waker::noop()))
}

fn finish<T>(mut f: Pin<Box<dyn Future<Output = T> + '_>>) -> (T, usize) {
    let mut polls = 0;
    loop {
        polls += 1;
        if let Poll::Ready(v) = poll_once(&mut f) {
            return (v, polls);
        }
    }
}

/// An always-ready reader.
struct Source {
    data: Vec<u8>,
    pos: usize,
}

impl tokio::io::AsyncRead for Source {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let n = buf.remaining().min(self.data.len() - self.pos);
        let pos = self.pos;
        buf.put_slice(&self.data[pos..pos + n]);
        self.pos += n;
        Poll::Ready(Ok(()))
    }
}

// ---------------------------------------------------------------------------
// 1. Retained tables and value traversal.

struct Distinct(usize);

impl Serialize for Distinct {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.0))?;
        for i in 0..self.0 {
            seq.serialize_element(&format!("s{i}"))?;
        }
        seq.end()
    }
}

#[test]
fn retained_tables_stay_within_the_budget() {
    let opts = EncodeOptions::DEFAULT.max_buffered_bytes(128);
    // Strings past the budget are sent inline instead of kept.
    let (r, stats) = utilify_alloc_counter::measure(|| {
        amf3::to_writer_with(std::io::sink(), &Distinct(100_000), &opts)
    });
    r.unwrap();
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    let bytes = amf3::to_vec_with(&Distinct(1000), &opts).unwrap();
    let back: Vec<String> = amf3::from_slice(&bytes).unwrap();
    assert_eq!(back[999], "s999");
    // The public serialiser carries its own budget (no lending).
    let mut ser = amf3::Serializer::new(std::io::sink(), &opts);
    let (r, stats) = utilify_alloc_counter::measure(|| Distinct(100_000).serialize(&mut ser));
    r.unwrap();
    assert!(stats.peak < 64 * 1024, "{stats:?}");
    // A value with one reference far into it remembers one target.
    let mut items = vec![amf3::Value::Integer(0); 100_000];
    items.push(amf3::Value::from(vec![amf3::Value::Integer(1)]));
    items.push(amf3::Value::Reference(1));
    let v = amf3::Value::from(items);
    let mut ser = amf3::Serializer::new(std::io::sink(), &opts);
    let (r, stats) = utilify_alloc_counter::measure(|| v.serialize(&mut ser));
    r.unwrap();
    assert!(stats.peak < 64 * 1024, "{stats:?}");
}

// ---------------------------------------------------------------------------
// 2. Decoder work is bounded per poll.

static PARTS: AtomicUsize = AtomicUsize::new(0);

/// 500,000 empty byte parts, then the end.
struct Empties;

impl Externalizable for Empties {
    fn next_part(&self, _: &str, parts: &Parts<'_>) -> utilify_amf::Result<PartKind> {
        PARTS.fetch_add(1, Ordering::Relaxed);
        Ok(if parts.len() < 500_000 {
            PartKind::Bytes(0)
        } else {
            PartKind::End
        })
    }
}

#[test]
fn decoding_work_is_bounded_per_poll() {
    let opts =
        DecodeOptions::STRICT.externalizable(ExternalizableRegistry::new().with("E", Empties));
    let mut src = Source {
        data: vec![0x0A, 0x07, 0x03, b'E'],
        pos: 0,
    };
    let mut reader = amf3::tokio::Reader::new(&mut src, &opts);
    let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(reader.read_value());
    PARTS.store(0, Ordering::Relaxed);
    assert!(poll_once(&mut f).is_pending());
    assert!(
        PARTS.load(Ordering::Relaxed) < 100_000,
        "{}",
        PARTS.load(Ordering::Relaxed)
    );
    let (v, polls) = finish(f);
    assert_eq!(
        v.unwrap()
            .unwrap()
            .as_object()
            .unwrap()
            .external
            .as_ref()
            .unwrap()
            .len(),
        500_000
    );
    assert!(polls > 5, "{polls}");
    // A long string arrives and is validated in pieces.
    let s = amf3::encode(&amf3::Value::from("é".repeat(4 << 20))).unwrap();
    let mut src = Source {
        data: s.clone(),
        pos: 0,
    };
    let opts = DecodeOptions::STRICT;
    let (v, polls) = finish(Box::pin(async {
        amf3::tokio::Reader::new(&mut src, &opts).read_value().await
    }));
    assert_eq!(v.unwrap().unwrap().as_str().unwrap().len(), 8 << 20);
    assert!(polls >= s.len() / (64 * 8 * 1024), "{polls}");
    // AMF 0 with an AVM+ value full of tokens pauses too.
    let v0 = amf0::Value::AvmPlus(Box::new(amf3::Value::from(vec![
        amf3::Value::Null;
        200_000
    ])));
    let mut src = Source {
        data: amf0::encode(&v0).unwrap(),
        pos: 0,
    };
    let (v, polls) = finish(Box::pin(async {
        amf0::tokio::Reader::new(&mut src, &opts).read_value().await
    }));
    assert_eq!(v.unwrap().unwrap(), v0);
    assert!(polls > 3, "{polls}");
    // Invalid UTF-8 in a long string is found at its exact offset.
    let mut bad = amf3::encode(&amf3::Value::from("a".repeat(100_000))).unwrap();
    let at = bad.len() - 10;
    bad[at] = 0xFF;
    let mut src = Source {
        data: bad.clone(),
        pos: 0,
    };
    let (r, _) = finish(Box::pin(async {
        amf3::tokio::Reader::new(&mut src, &opts).read_value().await
    }));
    let e = r.unwrap_err();
    assert_eq!(e, amf3::decode(&bad).unwrap_err());
    assert_eq!(e.offset(), Some(at as u64));
}

// ---------------------------------------------------------------------------
// 3. Messages buffered whole are bounded; read_message frames only.

#[test]
fn messages_are_bounded_and_can_be_framed_alone() {
    let v = amf3::Value::from(vec![amf3::Value::from("x"); 1000]);
    let bytes = amf3::encode(&v).unwrap();
    let opts = DecodeOptions::STRICT.max_message_len(100);
    let mut src = Source {
        data: bytes.clone(),
        pos: 0,
    };
    let (r, _) = finish(Box::pin(async {
        amf3::tokio::Reader::new(&mut src, &opts)
            .deserialize::<Vec<String>>()
            .await
    }));
    assert_eq!(
        r.unwrap_err().kind(),
        &ErrorKind::MessageTooLong { limit: 100 }
    );
    assert_eq!(
        amf3::from_reader_with::<_, Vec<String>>(bytes.as_slice(), &opts)
            .unwrap_err()
            .kind(),
        &ErrorKind::MessageTooLong { limit: 100 }
    );
    // read_value does not hold the bytes.
    let mut src = Source {
        data: bytes.clone(),
        pos: 0,
    };
    let (r, _) = finish(Box::pin(async {
        amf3::tokio::Reader::new(&mut src, &opts).read_value().await
    }));
    assert_eq!(r.unwrap().unwrap(), v);
    let mut src = Source {
        data: bytes.clone(),
        pos: 0,
    };
    let opts = DecodeOptions::STRICT;
    let (r, _) = finish(Box::pin(async {
        amf3::tokio::Reader::new(&mut src, &opts)
            .read_message()
            .await
    }));
    assert_eq!(r.unwrap().unwrap(), bytes);
}

// ---------------------------------------------------------------------------
// 4. Handlers are asked once per part on every entry point.

static STATE: Mutex<usize> = Mutex::new(0);

/// `Bytes(3)` on its first call, then `End`.
struct Stateful;

impl Externalizable for Stateful {
    fn next_part(&self, _: &str, _: &Parts<'_>) -> utilify_amf::Result<PartKind> {
        let mut calls = STATE.lock().unwrap();
        *calls += 1;
        Ok(if *calls % 2 == 1 {
            PartKind::Bytes(3)
        } else {
            PartKind::End
        })
    }
}

fn calls() -> usize {
    std::mem::take(&mut *STATE.lock().unwrap())
}

#[test]
fn handlers_are_asked_once_per_part_on_every_entry_point() {
    let opts =
        DecodeOptions::STRICT.externalizable(ExternalizableRegistry::new().with("S", Stateful));
    // [ext S "abc", reference to it].
    let bytes = b"\x09\x05\x01\x0A\x07\x03Sabc\x0A\x02".to_vec();
    calls();
    let v: Vec<serde_bytes::ByteBuf> = serde_like(amf3::from_slice_with::<
        Vec<Vec<serde_bytes::ByteBuf>>,
    >(&bytes, &opts));
    assert_eq!(v.len(), 2);
    assert_eq!(calls(), 2);
    let r = amf3::from_reader_with::<_, Vec<Vec<serde_bytes::ByteBuf>>>(bytes.as_slice(), &opts);
    assert_eq!(r.unwrap().len(), 2);
    assert_eq!(calls(), 2);
    let mut src = Source {
        data: bytes.clone(),
        pos: 0,
    };
    let (r, _) = finish(Box::pin(async {
        amf3::tokio::Reader::new(&mut src, &opts)
            .deserialize::<Vec<Vec<serde_bytes::ByteBuf>>>()
            .await
    }));
    assert_eq!(r.unwrap().len(), 2);
    assert_eq!(calls(), 2);
}

fn serde_like(r: utilify_amf::Result<Vec<Vec<serde_bytes::ByteBuf>>>) -> Vec<serde_bytes::ByteBuf> {
    r.unwrap()
        .into_iter()
        .map(|mut parts| parts.remove(0))
        .collect()
}

// ---------------------------------------------------------------------------
// 5. The reserved newtype and its payload checks.

/// Sends the reserved name with a payload of the wrong shape.
struct Spoof(u8);

impl Serialize for Spoof {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        struct Payload(u8);
        impl Serialize for Payload {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                match self.0 {
                    0 => {
                        let mut st = s.serialize_struct("Externalized", 1)?;
                        st.serialize_field("class_name", "C")?;
                        st.end()
                    }
                    1 => {
                        let mut st = s.serialize_struct("Externalized", 3)?;
                        st.serialize_field("class_name", "C")?;
                        st.serialize_field("body", &())?;
                        st.serialize_field("body", &())?;
                        st.end()
                    }
                    2 => {
                        let mut st = s.serialize_struct("Externalized", 2)?;
                        st.serialize_field("class_name", &1.5)?;
                        st.serialize_field("body", &())?;
                        st.end()
                    }
                    _ => s.serialize_str("not a struct"),
                }
            }
        }
        s.serialize_newtype_struct("$utilify_amf::Externalized", &Payload(self.0))
    }
}

#[derive(Serialize, serde::Deserialize, Debug, PartialEq)]
struct Row {
    x: i32,
}

#[test]
fn the_reserved_newtype_checks_its_payload() {
    for shape in 0..4 {
        assert!(amf3::to_vec(&Spoof(shape)).is_err(), "{shape}");
        assert!(amf0::to_vec(&Spoof(shape)).is_err(), "{shape}");
    }
    // A rejected payload leaves the public serialiser usable.
    let opts = EncodeOptions::DEFAULT.serde_max_depth(1);
    let mut ser = amf3::Serializer::new(Vec::new(), &opts);
    assert!(Spoof(2).serialize(&mut ser).is_err());
    let mut ser = amf3::Serializer::new(Vec::new(), &opts);
    Row { x: 1 }.serialize(&mut ser).unwrap();
    assert_eq!(
        amf3::from_slice::<Row>(&ser.into_inner()).unwrap(),
        Row { x: 1 }
    );
    // Foreign formats see the ordinary struct.
    let e = amf3::Externalized {
        class_name: "C".to_string(),
        body: Row { x: 7 },
    };
    let j = serde_json::to_value(&e).unwrap();
    assert_eq!(j, serde_json::json!({"class_name": "C", "body": {"x": 7}}));
    assert_eq!(
        serde_json::from_value::<amf3::Externalized<Row>>(j).unwrap(),
        e
    );
    // And ours the externalizable object.
    let opts = DecodeOptions::STRICT
        .externalizable(ExternalizableRegistry::new().with("C", utilify_amf::SingleValue));
    let b = amf3::to_vec(&e).unwrap();
    assert_eq!(
        amf3::from_slice_with::<amf3::Externalized<Row>>(&b, &opts).unwrap(),
        e
    );
    let b0 = amf0::to_vec(&e).unwrap();
    assert_eq!(b0[0], 0x11);
    assert_eq!(
        amf0::from_slice_with::<amf3::Externalized<Row>>(&b0, &opts).unwrap(),
        e
    );
}
