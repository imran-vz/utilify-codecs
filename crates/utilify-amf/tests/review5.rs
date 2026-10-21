//! Regression tests for library review round 5: lossy UTF-8 converted as
//! long payloads arrive (matching `String::from_utf8_lossy` for every
//! split); malformed `$utilify_amf::Externalized` payloads rejected before
//! any byte or table entry; finished messages and tables freed in budgeted
//! pieces by the async readers, without losing results to cancellation.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use proptest::prelude::*;
use serde::Serialize;
use serde::ser::SerializeStruct;
use utilify_amf::{DecodeOptions, EncodeOptions, amf0, amf3};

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

/// A reader that delivers its data in the given piece sizes (cycled),
/// always ready.
struct Pieces {
    data: Vec<u8>,
    pos: usize,
    sizes: Vec<usize>,
    next: usize,
}

impl Pieces {
    fn new(data: Vec<u8>, sizes: Vec<usize>) -> Self {
        Pieces {
            data,
            pos: 0,
            sizes,
            next: 0,
        }
    }

    fn whole(data: Vec<u8>) -> Self {
        Pieces::new(data, vec![usize::MAX])
    }
}

impl tokio::io::AsyncRead for Pieces {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let size = if self.sizes.is_empty() {
            usize::MAX
        } else {
            self.sizes[self.next % self.sizes.len()].max(1)
        };
        self.next += 1;
        let n = buf.remaining().min(self.data.len() - self.pos).min(size);
        let pos = self.pos;
        buf.put_slice(&self.data[pos..pos + n]);
        self.pos += n;
        Poll::Ready(Ok(()))
    }
}

impl std::io::Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let size = if self.sizes.is_empty() {
            usize::MAX
        } else {
            self.sizes[self.next % self.sizes.len()].max(1)
        };
        self.next += 1;
        let n = buf.len().min(self.data.len() - self.pos).min(size);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn u29(n: u32, b: &mut Vec<u8>) {
    if n < 0x80 {
        b.push(n as u8);
    } else if n < 0x4000 {
        b.extend_from_slice(&[((n >> 7) as u8) | 0x80, (n & 0x7F) as u8]);
    } else if n < 0x20_0000 {
        b.extend_from_slice(&[
            ((n >> 14) as u8) | 0x80,
            ((n >> 7) as u8) | 0x80,
            (n & 0x7F) as u8,
        ]);
    } else {
        b.extend_from_slice(&[
            ((n >> 22) as u8) | 0x80,
            ((n >> 15) as u8) | 0x80,
            ((n >> 8) as u8) | 0x80,
            n as u8,
        ]);
    }
}

// ---------------------------------------------------------------------------
// HIGH: lossy UTF-8 converted piece by piece, exactly like the slice path.

/// Long (> 64 KiB, so read in pieces) text mixing valid and ill-formed
/// sequences, with `seed` choosing the mix.
fn messy_text(len: usize, seed: u64) -> Vec<u8> {
    const ATOMS: &[&[u8]] = &[
        b"a",
        "\u{e9}".as_bytes(),
        "\u{20ac}".as_bytes(),
        "\u{1f600}".as_bytes(),
        &[0xE2, 0x82],
        &[0xF0, 0x9F, 0x98],
        &[0xED, 0xA0, 0x80],
        &[0xC0, 0x80],
        &[0xF4, 0x90, 0x80, 0x80],
        &[0x80],
        &[0xFF],
    ];
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len + 4);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(ATOMS[(x % ATOMS.len() as u64) as usize]);
    }
    out.truncate(len);
    out
}

fn amf0_long_string(text: &[u8]) -> Vec<u8> {
    let mut b = vec![0x0C];
    b.extend_from_slice(&(text.len() as u32).to_be_bytes());
    b.extend_from_slice(text);
    b
}

fn amf3_string(text: &[u8]) -> Vec<u8> {
    let mut b = vec![0x06];
    u29(((text.len() as u32) << 1) | 1, &mut b);
    b.extend_from_slice(text);
    b
}

fn lossy() -> DecodeOptions {
    DecodeOptions::STRICT.lossy_utf8(true)
}

fn read0_async(bytes: Vec<u8>, sizes: Vec<usize>) -> amf0::Value {
    let opts = lossy();
    let mut r = amf0::tokio::Reader::new(Pieces::new(bytes, sizes), &opts);
    finish(Box::pin(r.read_value())).0.unwrap().unwrap()
}

fn read3_async(bytes: Vec<u8>, sizes: Vec<usize>) -> amf3::Value {
    let opts = lossy();
    let mut r = amf3::tokio::Reader::new(Pieces::new(bytes, sizes), &opts);
    finish(Box::pin(r.read_value())).0.unwrap().unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn lossy_long_payloads_match_from_utf8_lossy_for_any_split(
        seed in any::<u64>(),
        extra in 0usize..5000,
        sizes in prop::collection::vec(1usize..9000, 1..8),
    ) {
        let text = messy_text(70_000 + extra, seed);
        let want = String::from_utf8_lossy(&text).into_owned();

        let b0 = amf0_long_string(&text);
        prop_assert_eq!(&read0_async(b0.clone(), sizes.clone()), &amf0::Value::LongString(want.clone()));
        let sync = amf0::read_value(&mut Pieces::new(b0.clone(), sizes.clone()), &lossy()).unwrap();
        prop_assert_eq!(&sync, &Some(amf0::Value::LongString(want.clone())));
        prop_assert_eq!(&amf0::decode_with(&b0, &lossy()).unwrap(), &amf0::Value::LongString(want.clone()));

        let b3 = amf3_string(&text);
        let got = read3_async(b3.clone(), sizes.clone());
        prop_assert_eq!(&got, &amf3::Value::String(want.as_str().into()));
        prop_assert_eq!(&amf3::decode_with(&b3, &lossy()).unwrap(), &got);
    }
}

#[test]
fn lossy_payload_cut_at_every_offset_of_a_sequence() {
    // A long payload whose pieces end inside each kind of sequence.
    let mut text = vec![b'a'; 70_000];
    text.extend_from_slice(b"\xF0\x9F\x98\x80\xE2\x82\xAC\xF0\x9F\x98\xE2\x82\xFF\xC3");
    let want = String::from_utf8_lossy(&text).into_owned();
    for first in 69_995..70_014 {
        // The first piece takes the marker, length and `first` text bytes.
        let sizes = vec![5 + first, 1, 2, 3];
        assert_eq!(
            read0_async(amf0_long_string(&text), sizes),
            amf0::Value::LongString(want.clone()),
            "first piece of {first} text bytes"
        );
    }
}

#[test]
fn lossy_conversion_is_spread_over_polls() {
    // 8 MiB of invalid bytes: converted as it arrives, so the read takes
    // many polls and the last one only finishes up.
    let text = vec![0xFF; 8 << 20];
    let opts = lossy();
    let mut r = amf0::tokio::Reader::new(Pieces::whole(amf0_long_string(&text)), &opts);
    let (v, polls) = finish(Box::pin(r.read_value()));
    assert!(polls > 8, "{polls} polls");
    match v.unwrap().unwrap() {
        amf0::Value::LongString(s) => {
            assert_eq!(s.chars().count(), 8 << 20);
            assert!(s.chars().all(|c| c == char::REPLACEMENT_CHARACTER));
        }
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------------------
// MED: malformed Externalized payloads write nothing and make no entries.

/// A payload of the reserved newtype with the given (wrong or right)
/// fields.
struct Spoof(u8);

impl Serialize for Spoof {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        struct Payload(u8);
        impl Serialize for Payload {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let fields = if self.0 == 6 { 3 } else { 2 };
                let mut st = s.serialize_struct("Externalized", fields)?;
                match self.0 {
                    // Missing body.
                    0 => st.serialize_field("class_name", "C")?,
                    // Wrong second field.
                    1 => {
                        st.serialize_field("class_name", "C")?;
                        st.serialize_field("wrong", &())?;
                    }
                    // Class name not a string.
                    2 => {
                        st.serialize_field("class_name", &false)?;
                        st.serialize_field("body", &())?;
                    }
                    // A field after the body.
                    3 => {
                        st.serialize_field("class_name", "C")?;
                        st.serialize_field("body", &())?;
                        st.serialize_field("extra", &())?;
                    }
                    // Body first.
                    4 => {
                        st.serialize_field("body", &())?;
                        st.serialize_field("class_name", "C")?;
                    }
                    // Class name twice.
                    5 => {
                        st.serialize_field("class_name", "C")?;
                        st.serialize_field("class_name", "C")?;
                    }
                    // Three fields declared.
                    _ => {
                        st.serialize_field("class_name", "C")?;
                        st.serialize_field("body", &())?;
                    }
                }
                st.end()
            }
        }
        s.serialize_newtype_struct("$utilify_amf::Externalized", &Payload(self.0))
    }
}

/// A sequence holding the payload after other values (so a rejection
/// mid-sequence would show bytes and entries of the outer value).
#[derive(Serialize)]
struct After {
    c: &'static str,
}

#[test]
fn malformed_externalized_payloads_write_nothing_and_register_nothing() {
    for shape in 0..7 {
        let mut s = amf3::Serializer::new(Vec::new(), &EncodeOptions::DEFAULT);
        assert!(Spoof(shape).serialize(&mut s).is_err(), "shape {shape}");
        "C".serialize(&mut s).unwrap();
        After { c: "C" }.serialize(&mut s).unwrap();
        let mut fresh = amf3::Serializer::new(Vec::new(), &EncodeOptions::DEFAULT);
        "C".serialize(&mut fresh).unwrap();
        After { c: "C" }.serialize(&mut fresh).unwrap();
        assert_eq!(s.into_inner(), fresh.into_inner(), "AMF 3 shape {shape}");

        let mut s = amf0::Serializer::new(Vec::new(), &EncodeOptions::DEFAULT);
        assert!(Spoof(shape).serialize(&mut s).is_err(), "shape {shape}");
        "C".serialize(&mut s).unwrap();
        let mut fresh = amf0::Serializer::new(Vec::new(), &EncodeOptions::DEFAULT);
        "C".serialize(&mut fresh).unwrap();
        assert_eq!(s.into_inner(), fresh.into_inner(), "AMF 0 shape {shape}");

        assert!(amf3::to_vec(&Spoof(shape)).is_err());
        assert!(amf0::to_vec(&Spoof(shape)).is_err());
    }
}

#[test]
fn well_formed_externalized_payloads_still_encode() {
    const CLASS: &str = "flex.messaging.io.ArrayCollection";
    let e = amf3::Externalized {
        class_name: CLASS.into(),
        body: vec![1i32, 2],
    };
    let bytes = amf3::to_vec(&e).unwrap();
    // Object marker, U29O-traits-ext, class name, then the body.
    assert_eq!(&bytes[..3], &[0x0A, 0x07, ((CLASS.len() as u8) << 1) | 1]);
    assert_eq!(&bytes[3..3 + CLASS.len()], CLASS.as_bytes());
    let back: amf3::Externalized<Vec<i32>> =
        amf3::from_slice_with(&bytes, &DecodeOptions::FLEX).unwrap();
    assert_eq!(back, e);
    let bytes0 = amf0::to_vec(&e).unwrap();
    assert_eq!(bytes0[0], 0x11);
    assert_eq!(&bytes0[1..], &bytes[..]);
    // The class name is a table entry for what follows.
    let mut s = amf3::Serializer::new(Vec::new(), &EncodeOptions::DEFAULT);
    e.serialize(&mut s).unwrap();
    CLASS.serialize(&mut s).unwrap();
    let out = s.into_inner();
    assert_eq!(&out[out.len() - 2..], &[0x06, 0x00]);
}

// ---------------------------------------------------------------------------
// MED: read_message frees the value and tables in budgeted pieces.

/// An AMF 3 array of `n` one-letter strings (a string table of `n`
/// entries), optionally followed by an invalid marker inside the array.
fn many_strings(n: u32, broken: bool) -> Vec<u8> {
    let mut b = vec![0x09];
    u29((n << 1) | 1, &mut b);
    b.push(0x01);
    for i in 0..n {
        if broken && i == n - 1 {
            b.push(0xFF);
        } else {
            b.extend_from_slice(&[0x06, 0x05, b'x', b'0' + (i % 10) as u8]);
            // Distinct strings: vary the second byte too.
            let last = b.len() - 2;
            b[last] = b'a' + ((i / 10) % 26) as u8;
        }
    }
    b
}

#[test]
fn read_message_frees_the_message_over_several_polls() {
    let n = 200_000;
    let bytes = many_strings(n, false);
    let opts = DecodeOptions::STRICT;

    let mut r = amf3::tokio::Reader::new(Pieces::whole(bytes.clone()), &opts);
    let (v, value_polls) = finish(Box::pin(r.read_value()));
    assert!(v.unwrap().is_some());

    let mut r = amf3::tokio::Reader::new(Pieces::whole(bytes.clone()), &opts);
    let (m, message_polls) = finish(Box::pin(r.read_message()));
    assert_eq!(m.unwrap().unwrap(), bytes);
    // Freeing the 200 000 values and table entries takes polls of its own.
    assert!(
        message_polls > value_polls + 8,
        "read_message {message_polls} polls, read_value {value_polls}"
    );
    assert_eq!(finish(Box::pin(r.read_message())).0.unwrap(), None);
}

#[test]
fn results_survive_futures_dropped_while_freeing() {
    let opts = DecodeOptions::STRICT;
    for broken in [false, true] {
        let bytes = many_strings(50_000, broken);
        let mut r = amf3::tokio::Reader::new(Pieces::whole(bytes.clone()), &opts);
        // A new future for every poll: each one is dropped after one poll.
        let result = loop {
            let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(r.read_message());
            if let Poll::Ready(v) = poll_once(&mut f) {
                break v;
            }
        };
        if broken {
            assert!(result.is_err(), "the error is kept");
        } else {
            assert_eq!(result.unwrap().unwrap(), bytes);
            let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(r.read_message());
            assert!(matches!(poll_once(&mut f), Poll::Ready(Ok(None))));
        }
    }
}

#[test]
fn a_result_being_freed_belongs_to_its_method() {
    let opts = DecodeOptions::STRICT;
    let mut data = many_strings(50_000, false);
    data.push(0x01);
    let first = data.len() - 1;
    let mut r = amf3::tokio::Reader::new(Pieces::whole(data.clone()), &opts);
    // Poll read_message until the value is read but not yet freed: then
    // read_value must refuse, and read_message still returns the bytes.
    let mut polls = 0;
    loop {
        polls += 1;
        let mut f: Pin<Box<dyn Future<Output = _>>> = Box::pin(r.read_message());
        if let Poll::Ready(v) = poll_once(&mut f) {
            assert_eq!(v.unwrap().unwrap(), &data[..first]);
            break;
        }
        drop(f);
        if r.get_ref().pos == data.len() - 1 {
            // Everything read: the value may be complete and being freed.
            let mut g: Pin<Box<dyn Future<Output = _>>> = Box::pin(r.read_value());
            assert!(
                matches!(poll_once(&mut g), Poll::Ready(Err(_))),
                "poll {polls}"
            );
        }
    }
    assert_eq!(
        finish(Box::pin(r.read_value())).0.unwrap(),
        Some(amf3::Value::Null)
    );
}

#[test]
fn amf0_read_message_frees_avm_plus_values_in_pieces() {
    let n = 100_000;
    let mut bytes = vec![0x11];
    bytes.extend_from_slice(&many_strings(n, false));
    let opts = DecodeOptions::STRICT;
    let mut r = amf0::tokio::Reader::new(Pieces::whole(bytes.clone()), &opts);
    let (v, value_polls) = finish(Box::pin(r.read_value()));
    assert!(v.unwrap().is_some());
    let mut r = amf0::tokio::Reader::new(Pieces::whole(bytes.clone()), &opts);
    let (m, message_polls) = finish(Box::pin(r.read_message()));
    assert_eq!(m.unwrap().unwrap(), bytes);
    assert!(
        message_polls > value_polls,
        "{message_polls} vs {value_polls}"
    );
}

#[test]
fn deserialize_after_freeing_still_reads_each_value() {
    // Several values in a row through deserialize and read_message.
    let mut data = Vec::new();
    for i in 0..3u8 {
        data.extend_from_slice(&amf3::to_vec(&vec![format!("v{i}"); 1000]).unwrap());
    }
    let opts = DecodeOptions::STRICT;
    let mut r = amf3::tokio::Reader::new(Pieces::new(data, vec![7, 300, 1]), &opts);
    let a: Vec<String> = finish(Box::pin(r.deserialize())).0.unwrap();
    let b = finish(Box::pin(r.read_message())).0.unwrap().unwrap();
    let c: Vec<String> = finish(Box::pin(r.deserialize())).0.unwrap();
    assert_eq!(a, vec!["v0".to_string(); 1000]);
    assert_eq!(
        amf3::from_slice::<Vec<String>>(&b).unwrap(),
        vec!["v1"; 1000]
    );
    assert_eq!(c, vec!["v2".to_string(); 1000]);
    assert_eq!(finish(Box::pin(r.read_message())).0.unwrap(), None);
}
