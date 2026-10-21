//! serde integration (run with `--features serde`).
#![cfg(feature = "alloc")]
#![cfg(feature = "serde")]
#![allow(clippy::unwrap_used, clippy::panic)] // test code

use serde::Deserialize;
use serde::de::IntoDeserializer;
use serde::de::value::{Error as DeError, MapDeserializer, SeqDeserializer};
use serde::ser::{self, Serialize};
use utilify_js_json::{JsString, Object, Value, parse};

/// A tiny serializer producing compact JSON-like text, enough to observe
/// what `Value::serialize` emits.
struct Text(String);

#[derive(Debug)]
struct SerError(String);
impl std::fmt::Display for SerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for SerError {}
impl ser::Error for SerError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        SerError(msg.to_string())
    }
}

macro_rules! unsupported {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)*) => {$(
        fn $name(self, $(_: $arg),*) -> Result<$ret, SerError> {
            Err(SerError(stringify!($name).into()))
        }
    )*};
}

struct Compound<'a> {
    out: &'a mut Text,
    first: bool,
}

impl<'a> ser::Serializer for &'a mut Text {
    type Ok = ();
    type Error = SerError;
    type SerializeSeq = Compound<'a>;
    type SerializeTuple = ser::Impossible<(), SerError>;
    type SerializeTupleStruct = ser::Impossible<(), SerError>;
    type SerializeTupleVariant = ser::Impossible<(), SerError>;
    type SerializeMap = Compound<'a>;
    type SerializeStruct = ser::Impossible<(), SerError>;
    type SerializeStructVariant = ser::Impossible<(), SerError>;

    fn serialize_bool(self, v: bool) -> Result<(), SerError> {
        self.0.push_str(if v { "true" } else { "false" });
        Ok(())
    }
    fn serialize_i64(self, v: i64) -> Result<(), SerError> {
        self.0.push_str(&format!("i{v}"));
        Ok(())
    }
    fn serialize_f64(self, v: f64) -> Result<(), SerError> {
        self.0.push_str(&format!("f{v:?}"));
        Ok(())
    }
    fn serialize_str(self, v: &str) -> Result<(), SerError> {
        self.0.push_str(&format!("{v:?}"));
        Ok(())
    }
    fn serialize_unit(self) -> Result<(), SerError> {
        self.0.push_str("null");
        Ok(())
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Compound<'a>, SerError> {
        self.0.push('[');
        Ok(Compound {
            out: self,
            first: true,
        })
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Compound<'a>, SerError> {
        self.0.push('{');
        Ok(Compound {
            out: self,
            first: true,
        })
    }
    unsupported! {
        serialize_i8(i8) -> ();
        serialize_i16(i16) -> ();
        serialize_i32(i32) -> ();
        serialize_u8(u8) -> ();
        serialize_u16(u16) -> ();
        serialize_u32(u32) -> ();
        serialize_u64(u64) -> ();
        serialize_f32(f32) -> ();
        serialize_char(char) -> ();
        serialize_bytes(&[u8]) -> ();
        serialize_none() -> ();
        serialize_unit_struct(&'static str) -> ();
        serialize_unit_variant(&'static str, u32, &'static str) -> ();
        serialize_tuple(usize) -> Self::SerializeTuple;
        serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
        serialize_tuple_variant(&'static str, u32, &'static str, usize) -> Self::SerializeTupleVariant;
        serialize_struct(&'static str, usize) -> Self::SerializeStruct;
        serialize_struct_variant(&'static str, u32, &'static str, usize) -> Self::SerializeStructVariant;
    }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<(), SerError> {
        Err(SerError("some".into()))
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<(), SerError> {
        Err(SerError("newtype".into()))
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), SerError> {
        Err(SerError("newtype variant".into()))
    }
}

impl ser::SerializeSeq for Compound<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<(), SerError> {
        if !self.first {
            self.out.0.push(',');
        }
        self.first = false;
        v.serialize(&mut *self.out)
    }
    fn end(self) -> Result<(), SerError> {
        self.out.0.push(']');
        Ok(())
    }
}

impl ser::SerializeMap for Compound<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, k: &T) -> Result<(), SerError> {
        if !self.first {
            self.out.0.push(',');
        }
        self.first = false;
        k.serialize(&mut *self.out)?;
        self.out.0.push(':');
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<(), SerError> {
        v.serialize(&mut *self.out)
    }
    fn end(self) -> Result<(), SerError> {
        self.out.0.push('}');
        Ok(())
    }
}

#[test]
fn serialize_value() {
    let v = parse(r#"{"b":[1,-0,1.5,1e300,"\ud800x"],"1":null,"a":true}"#).unwrap();
    let mut t = Text(String::new());
    v.serialize(&mut t).unwrap();
    assert_eq!(
        t.0,
        "{\"1\":null,\"b\":[i1,f-0.0,f1.5,f1e300,\"\u{fffd}x\"],\"a\":true}"
    );
}

#[test]
fn deserialize_value() {
    let d: SeqDeserializer<_, DeError> = SeqDeserializer::new(vec![1u64, 2, 3].into_iter());
    assert_eq!(Value::deserialize(d).unwrap(), parse("[1,2,3]").unwrap());

    let d: MapDeserializer<_, DeError> =
        MapDeserializer::new(vec![("b", 1i64), ("0", -2)].into_iter());
    let v = Value::deserialize(d).unwrap();
    assert_eq!(v.to_string(), r#"{"0":-2,"b":1}"#);

    let d: MapDeserializer<_, DeError> = MapDeserializer::new(vec![("k", "v")].into_iter());
    let o = Object::deserialize(d).unwrap();
    assert_eq!(o.get("k"), Some(&Value::from("v")));

    let s =
        JsString::deserialize(IntoDeserializer::<DeError>::into_deserializer("h\u{e9}")).unwrap();
    assert_eq!(s, "h\u{e9}");
    assert_eq!(
        Value::deserialize(IntoDeserializer::<DeError>::into_deserializer(2.5f64)).unwrap(),
        Value::from(2.5)
    );
    assert_eq!(
        Value::deserialize(IntoDeserializer::<DeError>::into_deserializer(true)).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        Value::deserialize(IntoDeserializer::<DeError>::into_deserializer(())).unwrap(),
        Value::Null
    );
    assert!(Object::deserialize(IntoDeserializer::<DeError>::into_deserializer(1u8)).is_err());
}

/// An ordinary object whose key happens to be serde_json's private
/// arbitrary-precision marker stays an object.
#[test]
fn private_number_key_is_an_ordinary_key() {
    let text = r#"{"$serde_json::private::Number":"123"}"#;
    let expected = parse(text).unwrap();
    let doc: Object = [("$serde_json::private::Number", Value::from("123"))]
        .into_iter()
        .collect();
    assert_eq!(expected, Value::Object(doc));
    let de: MapDeserializer<'_, _, DeError> =
        MapDeserializer::new([("$serde_json::private::Number", "123")].into_iter());
    assert_eq!(Value::deserialize(de).unwrap(), expected);
}
