//! serde: arbitrary JSON into tags and records never panics; whatever is
//! accepted serialises and deserialises back to the same value.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_tlv::ber::{self, Tag};
use utilify_tlv::fixed;

fuzz_target!(|data: &[u8]| {
    if let Ok(tag) = serde_json::from_slice::<Tag>(data) {
        let json = serde_json::to_vec(&tag).expect("serialises");
        assert_eq!(
            serde_json::from_slice::<Tag>(&json).expect("round trip"),
            tag
        );
        assert_eq!(tag.to_string().parse::<Tag>(), Ok(tag));
    }
    if let Ok(rec) = serde_json::from_slice::<ber::Record>(data) {
        let json = serde_json::to_vec(&rec).expect("serialises");
        assert_eq!(
            serde_json::from_slice::<ber::Record>(&json).expect("round trip"),
            rec
        );
        // The encoding parses back to the same record.
        let bytes = rec.to_vec();
        let opts = ber::BerOptions::STRICT
            .require_minimal_tag(false)
            .allow_ff_tags(true)
            .max_tag_len(4)
            .max_length_bytes(8)
            .parse_constructed(false)
            .max_value_len(usize::MAX);
        let back = ber::iter(&bytes, &opts)
            .next()
            .expect("one object")
            .expect("valid");
        assert_eq!((back.tag(), back.value()), (rec.tag, rec.value.as_slice()));
    }
    if let Ok(rec) = serde_json::from_slice::<fixed::Record>(data) {
        let json = serde_json::to_vec(&rec).expect("serialises");
        assert_eq!(
            serde_json::from_slice::<fixed::Record>(&json).expect("round trip"),
            rec
        );
    }
});
