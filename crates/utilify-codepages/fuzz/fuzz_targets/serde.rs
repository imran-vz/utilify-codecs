//! The serde paths on arbitrary input: never panic; what deserializes
//! re-encodes and decodes back to the same text (50220 is not used: it
//! writes halfwidth katakana as fullwidth, by design).
#![no_main]

use libfuzzer_sys::fuzz_target;
use serde::de::IntoDeserializer;
use serde::de::value::{BytesDeserializer, Error as DeError, StrDeserializer};
use utilify_codepages::CodePage;
use utilify_codepages::serde::Encoded;

fuzz_target!(|data: &[u8]| {
    let Some((&sel, bytes)) = data.split_first() else {
        return;
    };
    // CodePage from an arbitrary string.
    let s = String::from_utf8_lossy(bytes);
    let de: StrDeserializer<'_, DeError> = s.as_ref().into_deserializer();
    let _ = <CodePage as serde::Deserialize>::deserialize(de);

    // Text stored as code-page bytes, for a few pages.
    let de: BytesDeserializer<'_, DeError> = BytesDeserializer::new(bytes);
    let text: Result<String, DeError> = match sel % 4 {
        0 => Encoded::<65000>::deserialize(de),
        1 => Encoded::<932>::deserialize(de),
        2 => Encoded::<50221>::deserialize(de),
        _ => Encoded::<57002>::deserialize(de),
    };
    if let Ok(text) = text {
        let cp = CodePage::new(match sel % 4 {
            0 => 65000,
            1 => 932,
            2 => 50221,
            _ => 57002,
        })
        .unwrap();
        // Strict decoding succeeded, so strict encoding of the text decodes
        // back to it.
        if let Ok(enc) = cp.encode(&text, &utilify_codepages::Options::STRICT) {
            assert_eq!(
                cp.decode(&enc, &utilify_codepages::Options::STRICT)
                    .unwrap(),
                text
            );
        }
    }
});
