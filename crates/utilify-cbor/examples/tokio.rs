//! Async CBOR sequences over a tokio duplex pipe, with serde.
use serde::{Deserialize, Serialize};
use utilify_cbor::EncodeOptions;
use utilify_cbor::tokio::{SequenceReader, SequenceWriter};

#[derive(Serialize, Deserialize, Debug)]
struct Msg {
    seq: u32,
    text: String,
}

fn main() -> Result<(), utilify_cbor::Error> {
    let rt = tokio::runtime::Builder::new_current_thread().build()?;
    rt.block_on(async {
        let (a, b) = tokio::io::duplex(64);
        let send = async move {
            let mut w = SequenceWriter::new(a, EncodeOptions::PREFERRED);
            for seq in 0..3 {
                w.serialize(&Msg {
                    seq,
                    text: format!("hello {seq}"),
                })
                .await?;
            }
            w.flush().await
        };
        let recv = async move {
            let mut r = SequenceReader::new(b);
            while let Some(m) = r.deserialize::<Msg>().await? {
                println!("{m:?}");
            }
            Ok::<_, utilify_cbor::Error>(())
        };
        let (s, r) = tokio::join!(send, recv);
        s.and(r)
    })
}
