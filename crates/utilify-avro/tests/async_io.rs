//! Async readers and writers produce and accept the same bytes as the sync
//! ones; the single-object codec frames messages split anywhere.
#![cfg(any(feature = "tokio", feature = "futures-io", feature = "tokio-util"))]
#![allow(clippy::unwrap_used, clippy::panic)]

use utilify_avro::{
    Codec, Datum, DecodeOptions, Schema, WriterOptions, read_container, write_container,
};

fn records() -> (Schema, Vec<Datum>) {
    let schema = Schema::parse(r#"{"type":"record","name":"R","fields":[{"name":"i","type":"long"},{"name":"s","type":"string"}]}"#).unwrap();
    let records = (0..500)
        .map(|i| {
            Datum::Record(vec![
                Datum::Long(i),
                Datum::String("x".repeat(i as usize % 17)),
            ])
        })
        .collect();
    (schema, records)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_reader_and_writer() {
    use utilify_avro::tokio::{ContainerReader, ContainerWriter};
    let (schema, recs) = records();
    for codec in [Codec::Null, Codec::Deflate] {
        let opts = WriterOptions::new().codec(codec).block_size(256);
        let mut w = ContainerWriter::new(Vec::new(), &schema, &opts).unwrap();
        for r in &recs {
            w.append(r).await.unwrap();
        }
        let file = w.finish().await.unwrap();
        let c = read_container(&file, &DecodeOptions::SPEC).unwrap();
        assert_eq!(c.records, recs);
        // The same bytes as the sync writer with the same sync marker.
        let sync = write_container(&schema, &recs, &opts.clone().sync_marker(c.sync)).unwrap();
        assert_eq!(sync, file);
        // Read back through a reader that returns a few bytes at a time.
        let (client, mut server) = tokio::io::duplex(7);
        let feed = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            server.write_all(&file).await.unwrap();
        });
        let mut r = ContainerReader::new(client, DecodeOptions::SPEC)
            .await
            .unwrap();
        assert_eq!(r.codec(), codec);
        let mut got = Vec::new();
        while let Some(x) = r.next_record().await {
            got.push(x.unwrap());
        }
        feed.await.unwrap();
        assert_eq!(got, recs);
        assert!(r.blocks() > 1);
    }
    // Errors are the sync reader's.
    let file = write_container(&schema, &recs, &WriterOptions::new()).unwrap();
    let cut = file[..file.len() - 3].to_vec();
    let mut r = ContainerReader::new(&cut[..], DecodeOptions::SPEC)
        .await
        .unwrap();
    let mut last = None;
    while let Some(x) = r.next_record().await {
        last = Some(x);
    }
    assert!(matches!(
        last,
        Some(Err(utilify_avro::Error::UnexpectedEof { .. }))
    ));
}

#[cfg(feature = "futures-io")]
#[test]
fn futures_reader_and_writer() {
    use utilify_avro::futures_io::{ContainerReader, ContainerWriter};
    let (schema, recs) = records();
    futures::executor::block_on(async {
        let mut w = ContainerWriter::new(
            futures::io::Cursor::new(Vec::new()),
            &schema,
            &WriterOptions::new().block_size(100),
        )
        .unwrap();
        for r in &recs {
            w.append(r).await.unwrap();
        }
        let file = w.finish().await.unwrap().into_inner();
        assert_eq!(
            read_container(&file, &DecodeOptions::SPEC).unwrap().records,
            recs
        );
        let mut r = ContainerReader::new(futures::io::Cursor::new(file), DecodeOptions::SPEC)
            .await
            .unwrap();
        let mut got = Vec::new();
        while let Some(x) = r.next_record().await {
            got.push(x.unwrap());
        }
        assert_eq!(got, recs);
    });
}

#[cfg(feature = "tokio-util")]
#[test]
fn single_object_codec_splits_anywhere() {
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};
    use utilify_avro::codec::SingleObjectCodec;
    let (schema, recs) = records();
    let other = Schema::parse(r#""int""#).unwrap();
    let mut c = SingleObjectCodec::new(schema.clone()).unwrap();
    let mut all = BytesMut::new();
    for r in &recs[..20] {
        c.encode(r, &mut all).unwrap();
    }
    let all = all.freeze();
    for step in [1, 2, 3, 7, 64, all.len()] {
        let mut d = SingleObjectCodec::with_schemas([other.clone(), schema.clone()]).unwrap();
        let mut buf = BytesMut::new();
        let mut got = Vec::new();
        for chunk in all.chunks(step) {
            buf.extend_from_slice(chunk);
            while let Some(x) = d.decode(&mut buf).unwrap() {
                got.push(x);
            }
        }
        assert_eq!(d.decode_eof(&mut buf).unwrap(), None);
        assert_eq!(got, recs[..20]);
        assert_eq!(d.last_fingerprint(), Some(schema.fingerprint64().unwrap()));
    }
    // A cut message is an error at the end of the input.
    let mut d = SingleObjectCodec::new(schema.clone()).unwrap();
    let mut buf = BytesMut::from(&all[..all.len() - 1]);
    while d.decode(&mut buf).unwrap().is_some() {}
    assert!(d.decode_eof(&mut buf).is_err());
    // An unknown fingerprint, and a bad marker.
    let mut d = SingleObjectCodec::new(other).unwrap();
    assert!(matches!(
        d.decode(&mut BytesMut::from(&all[..])),
        Err(utilify_avro::Error::FingerprintMismatch { .. })
    ));
    assert!(matches!(
        d.decode(&mut BytesMut::from(&b"\x00\x01"[..])),
        Err(utilify_avro::Error::BadMagic)
    ));
    // The message limit.
    let big = Schema::parse(r#""bytes""#).unwrap();
    let mut c = SingleObjectCodec::new(big.clone())
        .unwrap()
        .max_message_len(100);
    let mut enc = BytesMut::new();
    // The encoder refuses what its decoder would reject, before writing.
    assert!(matches!(
        c.encode(Datum::Bytes(vec![0; 500]), &mut enc),
        Err(utilify_avro::Error::OutputLimitExceeded { limit: 100 })
    ));
    assert!(enc.is_empty());
    c.encode(Datum::Bytes(vec![0; 88]), &mut enc).unwrap(); // 10 + 2 + 88
    assert_eq!(enc.len(), 100);
    assert!(c.decode(&mut enc).unwrap().is_some());
    let mut unlimited = SingleObjectCodec::new(big.clone()).unwrap();
    unlimited
        .encode(Datum::Bytes(vec![0; 500]), &mut enc)
        .unwrap();
    let mut part = BytesMut::from(&enc[..200]);
    assert!(matches!(
        c.decode(&mut part),
        Err(utilify_avro::Error::LimitExceeded { .. })
    ));
    // Limits below the header length admit nothing, without panicking.
    let null = Schema::parse(r#""null""#).unwrap();
    let mut msg = BytesMut::new();
    SingleObjectCodec::new(null.clone())
        .unwrap()
        .encode(Datum::Null, &mut msg)
        .unwrap();
    for limit in 0..10 {
        let mut c = SingleObjectCodec::new(null.clone())
            .unwrap()
            .max_message_len(limit);
        assert!(c.decode(&mut msg.clone()).is_err());
        assert!(c.encode(Datum::Null, &mut BytesMut::new()).is_err());
    }
    let mut c = SingleObjectCodec::new(null).unwrap().max_message_len(10);
    assert_eq!(c.decode(&mut msg.clone()).unwrap(), Some(Datum::Null));
}
