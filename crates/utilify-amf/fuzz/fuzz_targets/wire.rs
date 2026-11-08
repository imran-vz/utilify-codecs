//! Wire-level reader: no panics on arbitrary input, it ends, and it
//! accepts exactly the values the value decoders accept (same length),
//! except externalizable objects it cannot read, where it stops instead.
#![no_main]

use libfuzzer_sys::fuzz_target;
use utilify_amf::wire::{Amf3Event, EventKind, Reader};
use utilify_amf::{DecodeOptions, ErrorKind, Format, amf0, amf3};

fn run(data: &[u8], options: &DecodeOptions, format: Format) {
    let mut reader = Reader::new(data, options, format);
    let mut events = 0usize;
    let mut failed = None;
    let mut opaque = false;
    for event in reader.by_ref() {
        events += 1;
        // At most one start/leaf per byte, plus one `End` per start.
        assert!(events <= 2 * data.len() + 2);
        match event {
            Ok(e) => {
                assert!(!opaque, "events after an opaque externalizable object");
                assert!(e.offset <= e.end && e.end <= data.len());
                opaque = matches!(
                    e.kind,
                    EventKind::Amf3(Amf3Event::OpaqueExternalizable { .. })
                );
            }
            Err(e) => failed = Some(e),
        }
    }
    assert_eq!(opaque, reader.is_stopped());
    let decoded = match format {
        Format::Amf0 => amf0::decode_prefix(data, options).map(|(_, n)| n),
        Format::Amf3 => amf3::decode_prefix(data, options).map(|(_, n)| n),
    };
    match decoded {
        Ok(n) => {
            assert!(failed.is_none() && !reader.is_stopped());
            assert_eq!(reader.position(), n);
        }
        Err(e) if matches!(e.kind(), ErrorKind::Externalizable { .. }) => {
            assert!(reader.is_stopped());
        }
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::ValueSizeLimitExceeded { .. } | ErrorKind::NodeLimitExceeded { .. }
            ) => {}
        Err(e) => {
            let got = failed.expect("the reader fails too");
            // The decoders validate long payloads as they arrive.
            if !(got.kind() == &ErrorKind::UnexpectedEof && e.kind() == &ErrorKind::InvalidUtf8) {
                assert_eq!(got, e);
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    for options in [
        DecodeOptions::STRICT,
        DecodeOptions::FLEX.lossy_utf8(true).max_depth(64),
        DecodeOptions::FLEX.max_depth(2),
    ] {
        run(data, &options, Format::Amf0);
        run(data, &options, Format::Amf3);
    }
    // Sequences end too.
    let _ = Reader::amf0(data, &DecodeOptions::FLEX)
        .sequence(true)
        .count();
});
