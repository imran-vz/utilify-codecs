//! A CBOR sequence (RFC 8742) written to and read from a file.
use std::fs::File;
use std::io::{BufReader, BufWriter};

use utilify_cbor::io::{SequenceReader, SequenceWriter};
use utilify_cbor::{DecodeOptions, EncodeOptions, Value};

fn main() -> Result<(), utilify_cbor::Error> {
    let path = std::env::temp_dir().join("utilify-cbor-example.cborseq");
    let mut w = SequenceWriter::new(
        BufWriter::new(File::create(&path)?),
        EncodeOptions::PREFERRED,
    );
    for i in 0..5u64 {
        w.write_value(&Value::from(vec![
            Value::from(i),
            Value::from(format!("item {i}")),
        ]))?;
    }
    w.flush()?;
    drop(w);

    let opts = DecodeOptions::STRICT.max_item_size(1 << 20);
    let r = SequenceReader::with_options(BufReader::new(File::open(&path)?), opts);
    for item in r {
        println!("{}", item?);
    }
    std::fs::remove_file(&path)?;
    Ok(())
}
