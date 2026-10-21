//! Writing YAML from events: anchors, aliases, tags, styles and a
//! multi-document stream, straight to standard output.
//!
//!     cargo run -p utilify-yaml-emit --example events

use utilify_yaml_emit::{
    Collection, CollectionStyle, Emitter, Event, Options, Scalar, ScalarStyle, Tag,
};

fn main() -> Result<(), utilify_yaml_emit::Error> {
    let stdout = std::io::stdout();
    let mut e = Emitter::from_io(stdout.lock(), Options::YAML_1_2.explicit_start(true));

    e.emit(Event::MappingStart(Collection::new()))?;
    e.emit(Scalar::str("defaults"))?;
    e.emit(Event::MappingStart(Collection::new().anchor("base")))?;
    e.emit(Scalar::str("retries"))?;
    e.emit(Scalar::int(3))?;
    e.emit(Scalar::str("hosts"))?;
    e.emit(Event::SequenceStart(
        Collection::new().style(CollectionStyle::Flow),
    ))?;
    e.emit(Scalar::str("a.example"))?;
    e.emit(Scalar::str("b.example"))?;
    e.emit(Event::SequenceEnd)?;
    e.emit(Event::MappingEnd)?;
    e.emit(Scalar::str("production"))?;
    e.emit(Event::Alias("base"))?;
    e.emit(Scalar::str("script"))?;
    e.emit(Scalar::str("set -e\nmake test\n").style(ScalarStyle::Literal))?;
    e.emit(Scalar::str("point"))?;
    e.emit(Event::SequenceStart(
        Collection::new()
            .tag(Tag::Verbatim("tag:example.com,2026:point"))
            .style(CollectionStyle::Flow),
    ))?;
    e.emit(Scalar::float(1.0))?;
    e.emit(Scalar::float(-0.5))?;
    e.emit(Event::SequenceEnd)?;
    e.emit(Event::MappingEnd)?;

    // A second document.
    e.emit(Scalar::str("done"))?;
    e.finish()?;
    Ok(())
}
