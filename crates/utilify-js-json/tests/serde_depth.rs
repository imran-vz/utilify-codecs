//! serde recursion is bounded by `SERDE_MAX_DEPTH`: values at the limit
//! (de)serialise on a 512 KiB stack, deeper ones give an error instead of
//! overflowing it.
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use serde::Deserialize;
use serde::de::value::Error as DeError;
use serde::de::{DeserializeSeed, SeqAccess, Visitor};
use utilify_js_json::{Array, Object, ParseOptions, SERDE_MAX_DEPTH, Value, stringify};

fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

/// A deserializer for `[[[…null…]]]` nested `n` deep that never ends
/// recursion on its own.
struct Nested(usize);
struct One(Option<Nested>);

impl<'de> SeqAccess<'de> for One {
    type Error = DeError;
    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, DeError> {
        self.0.take().map(|d| seed.deserialize(d)).transpose()
    }
}

impl<'de> serde::Deserializer<'de> for Nested {
    type Error = DeError;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        if self.0 == 0 {
            visitor.visit_unit()
        } else {
            visitor.visit_seq(One(Some(Nested(self.0 - 1))))
        }
    }
    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option
        unit unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier
        ignored_any
    }
}

fn nested_arrays(n: usize) -> Value {
    ParseOptions::JSON_PARSE
        .max_depth(usize::MAX)
        .parse(&("[".repeat(n) + "0" + &"]".repeat(n)))
        .unwrap()
}

fn nested_objects(n: usize) -> Value {
    ParseOptions::JSON_PARSE
        .max_depth(usize::MAX)
        .parse(&("{\"k\":".repeat(n) + "0" + &"}".repeat(n)))
        .unwrap()
}

#[test]
fn deserialize_stops_at_the_limit() {
    on_small_stack(|| {
        let v = Value::deserialize(Nested(SERDE_MAX_DEPTH)).unwrap();
        assert_eq!(stringify(&v).len(), 2 * SERDE_MAX_DEPTH + 4);
        for n in [SERDE_MAX_DEPTH + 1, 1024, 10_000, 1_000_000] {
            let err = Value::deserialize(Nested(n)).unwrap_err();
            assert!(err.to_string().contains("SERDE_MAX_DEPTH"), "{err}");
            assert!(Array::deserialize(Nested(n)).is_err());
        }
    });
}

#[test]
fn deserialize_through_serde_json_at_the_limit() {
    on_small_stack(|| {
        // serde_json stops at its own limit (about 128), so stay below it.
        let d = 100;
        let text = "[".repeat(d) + "{\"a\":1}" + &"]".repeat(d);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(stringify(&v), text);
        let o: Object = serde_json::from_str(r#"{"x":[1,{"y":null}]}"#).unwrap();
        assert_eq!(o.len(), 1);
    });
}

#[test]
fn serialize_stops_at_the_limit() {
    let ok = nested_arrays(SERDE_MAX_DEPTH);
    let ok_objects = nested_objects(SERDE_MAX_DEPTH);
    let deep: Vec<Value> = [SERDE_MAX_DEPTH + 1, 1024, 10_000, 200_000]
        .into_iter()
        .flat_map(|n| [nested_arrays(n), nested_objects(n)])
        .collect();
    on_small_stack(move || {
        let text = serde_json::to_string(&ok).unwrap();
        assert_eq!(text, stringify(&ok));
        assert_eq!(
            serde_json::to_string(&ok_objects).unwrap(),
            stringify(&ok_objects)
        );
        // Array and Object serialise at depth 1 themselves.
        serde_json::to_string(ok.as_array().unwrap()).unwrap();
        serde_json::to_string(ok_objects.as_object().unwrap()).unwrap();
        for v in &deep {
            let err = serde_json::to_writer(std::io::sink(), v).unwrap_err();
            assert!(err.to_string().contains("SERDE_MAX_DEPTH"), "{err}");
        }
        drop(deep);
    });
}

/// A deserializer nesting `remaining` levels, choosing the kind of each
/// level from `kinds` in turn: 0 array, 1 map, 2 `Some`, 3 newtype.
#[derive(Clone, Copy)]
struct Mixed {
    remaining: usize,
    kinds: &'static [u8],
}

impl Mixed {
    fn inner(self) -> Mixed {
        Mixed {
            remaining: self.remaining - 1,
            kinds: self.kinds,
        }
    }
}

struct MixedSeq(Option<Mixed>);

impl<'de> SeqAccess<'de> for MixedSeq {
    type Error = DeError;
    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, DeError> {
        self.0.take().map(|d| seed.deserialize(d)).transpose()
    }
}

struct MixedMap(Option<Mixed>);

impl<'de> serde::de::MapAccess<'de> for MixedMap {
    type Error = DeError;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, DeError> {
        use serde::de::IntoDeserializer;
        match self.0 {
            Some(_) => seed.deserialize("k".into_deserializer()).map(Some),
            None => Ok(None),
        }
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, DeError> {
        match self.0.take() {
            Some(d) => seed.deserialize(d),
            None => Err(serde::de::Error::custom("no value")),
        }
    }
}

impl<'de> serde::Deserializer<'de> for Mixed {
    type Error = DeError;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        if self.remaining == 0 {
            return visitor.visit_unit();
        }
        let kind = self.kinds[self.remaining % self.kinds.len()];
        match kind {
            0 => visitor.visit_seq(MixedSeq(Some(self.inner()))),
            1 => visitor.visit_map(MixedMap(Some(self.inner()))),
            2 => visitor.visit_some(self.inner()),
            _ => visitor.visit_newtype_struct(self.inner()),
        }
    }
    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option
        unit unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier
        ignored_any
    }
}

/// `Some` and newtype wrappers count against the depth budget, alone and
/// mixed with arrays and maps.
#[test]
fn wrappers_count_as_levels() {
    const KINDS: [&[u8]; 5] = [&[2], &[3], &[0, 2], &[1, 3], &[0, 1, 2, 3]];
    on_small_stack(|| {
        for kinds in KINDS {
            let at = Mixed {
                remaining: SERDE_MAX_DEPTH,
                kinds,
            };
            Value::deserialize(at).unwrap_or_else(|e| panic!("{kinds:?}: {e}"));
            for n in [SERDE_MAX_DEPTH + 1, 10_000, 1_000_000] {
                let err = Value::deserialize(Mixed {
                    remaining: n,
                    kinds,
                })
                .unwrap_err();
                assert!(
                    err.to_string().contains("SERDE_MAX_DEPTH"),
                    "{kinds:?} {n}: {err}"
                );
            }
        }
        // Wrappers alone unwrap to the inner value.
        let v = Value::deserialize(Mixed {
            remaining: 5,
            kinds: &[2, 3],
        })
        .unwrap();
        assert_eq!(v, Value::Null);
    });
}
