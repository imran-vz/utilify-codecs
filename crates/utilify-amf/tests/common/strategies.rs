//! proptest strategies for AMF values.

use std::sync::Arc;

use proptest::prelude::*;
use utilify_amf::amf0::{self, EcmaArray, StrictArray};
use utilify_amf::amf3::{self, Dictionary, ObjectVector, Traits, Vector};

pub fn text() -> BoxedStrategy<String> {
    prop_oneof![
        3 => "[a-c]{0,3}",
        1 => any::<String>(),
        1 => Just("é😀\u{0}".to_string()),
    ]
    .boxed()
}

pub fn key() -> BoxedStrategy<String> {
    text()
        .prop_map(|s| if s.is_empty() { "k".into() } else { s })
        .boxed()
}

/// [`text`] as a shared AMF 3 string.
pub fn atext() -> BoxedStrategy<Arc<str>> {
    text().prop_map(Arc::from).boxed()
}

/// [`key`] as a shared AMF 3 string.
pub fn akey() -> BoxedStrategy<Arc<str>> {
    key().prop_map(Arc::from).boxed()
}

/// Finite doubles (equality round trips; NaN is covered byte-wise).
pub fn double() -> impl Strategy<Value = f64> {
    prop_oneof![
        any::<f64>().prop_filter("not NaN", |d| !d.is_nan()),
        Just(0.0),
        Just(-0.0),
        Just(f64::INFINITY),
        -1e6f64..1e6,
    ]
}

pub fn amf3_leaf() -> impl Strategy<Value = amf3::Value> {
    prop_oneof![
        Just(amf3::Value::Undefined),
        Just(amf3::Value::Null),
        any::<bool>().prop_map(amf3::Value::Boolean),
        (-(1i32 << 28)..(1 << 28)).prop_map(amf3::Value::Integer),
        double().prop_map(amf3::Value::Double),
        atext().prop_map(amf3::Value::String),
        text().prop_map(amf3::Value::XmlDocument),
        text().prop_map(amf3::Value::Xml),
        double().prop_map(amf3::Value::Date),
        proptest::collection::vec(any::<u8>(), 0..6).prop_map(amf3::Value::ByteArray),
        (any::<bool>(), proptest::collection::vec(any::<i32>(), 0..4))
            .prop_map(|(fixed, items)| amf3::Value::VectorInt(Vector { fixed, items })),
        (any::<bool>(), proptest::collection::vec(any::<u32>(), 0..4))
            .prop_map(|(fixed, items)| amf3::Value::VectorUint(Vector { fixed, items })),
        (any::<bool>(), proptest::collection::vec(double(), 0..4))
            .prop_map(|(fixed, items)| amf3::Value::VectorDouble(Vector { fixed, items })),
        (0u32..4).prop_map(amf3::Value::Reference),
    ]
}

pub fn amf3_value() -> impl Strategy<Value = amf3::Value> {
    amf3_leaf().prop_recursive(4, 48, 5, |inner| {
        let members = proptest::collection::vec((akey(), inner.clone()), 0..4);
        prop_oneof![
            (
                members.clone(),
                proptest::collection::vec(inner.clone(), 0..4)
            )
                .prop_map(|(associative, dense)| amf3::Value::Array(amf3::Array {
                    associative,
                    dense
                })),
            members
                .clone()
                .prop_map(|m| amf3::Value::Object(amf3::Object::anonymous(m))),
            (
                prop_oneof![Just(Arc::from("")), Just(Arc::from("Point")), atext()],
                proptest::collection::vec((atext(), inner.clone()), 0..3),
                any::<bool>(),
                members,
            )
                .prop_map(|(class_name, sealed, dynamic, extra)| {
                    let (sealed_names, sealed) = sealed.into_iter().unzip();
                    amf3::Value::Object(amf3::Object {
                        traits: Traits {
                            class_name,
                            sealed_names,
                            dynamic,
                            externalizable: false,
                        }
                        .into(),
                        sealed,
                        dynamic: if dynamic { extra } else { Vec::new() },
                        external: None,
                    })
                }),
            inner
                .clone()
                .prop_map(|body| amf3::Value::Object(amf3::Object {
                    traits: Traits {
                        class_name: "flex.messaging.io.ArrayCollection".into(),
                        externalizable: true,
                        ..Traits::default()
                    }
                    .into(),
                    sealed: Vec::new(),
                    dynamic: Vec::new(),
                    external: Some(vec![amf3::ExternalPart::Value(body)]),
                })),
            (
                any::<bool>(),
                atext(),
                proptest::collection::vec(inner.clone(), 0..4)
            )
                .prop_map(|(fixed, type_name, items)| amf3::Value::VectorObject(
                    ObjectVector {
                        fixed,
                        type_name,
                        items
                    }
                )),
            (
                any::<bool>(),
                proptest::collection::vec((inner.clone(), inner), 0..3)
            )
                .prop_map(|(weak_keys, entries)| amf3::Value::Dictionary(Dictionary {
                    weak_keys,
                    entries
                })),
        ]
    })
}

pub fn amf0_value() -> impl Strategy<Value = amf0::Value> {
    let leaf = prop_oneof![
        double().prop_map(amf0::Value::Number),
        any::<bool>().prop_map(amf0::Value::Boolean),
        text().prop_map(amf0::Value::String),
        Just(amf0::Value::Null),
        Just(amf0::Value::Undefined),
        (0u16..4).prop_map(amf0::Value::Reference),
        (double(), any::<i16>())
            .prop_map(|(millis, time_zone)| amf0::Value::Date(amf0::Date { millis, time_zone })),
        text().prop_map(amf0::Value::LongString),
        Just(amf0::Value::Unsupported),
        text().prop_map(amf0::Value::XmlDocument),
        amf3_value().prop_map(|v| amf0::Value::AvmPlus(Box::new(v))),
    ];
    leaf.prop_recursive(4, 48, 5, |inner| {
        let props = proptest::collection::vec((text(), inner.clone()), 0..4);
        prop_oneof![
            (proptest::option::of(text()), props.clone()).prop_map(|(class_name, properties)| {
                amf0::Value::Object(amf0::Object {
                    class_name,
                    properties,
                })
            }),
            (any::<u32>(), props).prop_map(|(count, properties)| amf0::Value::EcmaArray(
                EcmaArray { count, properties }
            )),
            proptest::collection::vec(inner, 0..5)
                .prop_map(|v| amf0::Value::StrictArray(StrictArray::from(v))),
        ]
    })
}
