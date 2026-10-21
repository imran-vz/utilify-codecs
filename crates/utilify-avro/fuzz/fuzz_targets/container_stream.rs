//! The streaming reader agrees with the slice reader on any input, read in
//! pieces of any size; written containers read back.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_avro::{
    ContainerReader, DecodeOptions, WriterOptions, read_container, write_container,
};

struct Trickle<'a>(&'a [u8], usize);

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(buf.len()).min(self.1);
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&step, file)) = data.split_first() else {
        return;
    };
    let opts = DecodeOptions::SPEC
        .max_zero_size_items(1 << 12)
        .max_block_size(1 << 20)
        // Same header limit for every reader, so they agree.
        .max_async_header_size(usize::MAX)
        .allow_truncated(step & 1 == 1);
    let slice = read_container(file, &opts);
    let streamed = ContainerReader::new(Trickle(file, usize::from(step) % 17 + 1), opts)
        .and_then(|r| r.collect::<Result<Vec<_>, _>>());
    // The async reader (stepped decoding, yielding between polls) agrees.
    let asynced = futures::executor::block_on(async {
        let mut r = utilify_avro::futures_io::ContainerReader::new(
            futures::io::Cursor::new(file.to_vec()),
            opts,
        )
        .await?;
        let mut v = Vec::new();
        while let Some(x) = r.next_record().await {
            v.push(x?);
        }
        Ok::<_, utilify_avro::Error>(v)
    });
    assert_eq!(asynced.is_ok(), streamed.is_ok());
    if let (Ok(a), Ok(b)) = (&asynced, &streamed) {
        assert!(a == b);
    }
    match (&slice, &streamed) {
        (Ok(c), Ok(records)) => {
            assert!(c.records == *records);
            // What was read writes and reads back.
            let again =
                write_container(&c.schema, &c.records, &WriterOptions::new()).expect("write");
            let back = read_container(&again, &opts).expect("read back");
            assert!(back.records == c.records);
        }
        (Err(_), Err(_)) => {}
        _ => panic!(
            "slice {:?} vs stream {:?}",
            slice.as_ref().err(),
            streamed.as_ref().err()
        ),
    }
});
