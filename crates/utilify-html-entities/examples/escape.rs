//! Escaping text for the different places it can go in an HTML document.
//!
//! Run with `cargo run --example escape`.

use utilify_html_entities::{
    Context, DecodeOptions, EncodeOptions, EscapeSet, decode_report, decode_with, encode_display,
    encode_with,
};

fn main() {
    let title = "Fish & Chips <\"special\"> café";

    // Text content and attribute values, exactly as the HTML serializer does it.
    println!(
        "<p title=\"{}\">{}</p>",
        encode_display(title, &EncodeOptions::SERIALIZE_ATTRIBUTE),
        encode_display(title, &EncodeOptions::SERIALIZE_TEXT),
    );
    // Safe even in an unquoted attribute value.
    println!(
        "<input value={}>",
        encode_with(title, &EncodeOptions::UNQUOTED_ATTRIBUTE)
    );
    // ASCII-only output, and named-preferred ASCII output.
    println!("{}", encode_with(title, &EncodeOptions::ASCII_ONLY));
    println!("{}", encode_with(title, &EncodeOptions::NAMED));
    // A custom set: the minimal set plus `=`.
    let custom = EncodeOptions::DEFAULT.escape(EscapeSet::MINIMAL.with_ascii(b'='));
    println!("{}", encode_with("a=b&c", &custom));

    // Decoding: strict by default, or what a browser shows.
    let html = "&copy 2024 &#150; &notit; caf&eacute;";
    match decode_with(html, &DecodeOptions::STRICT) {
        Ok(text) => println!("{text}"),
        Err(e) => println!("strict: {e}"),
    }
    let (text, errors) = decode_report(html, Context::Text);
    println!("{text}");
    for e in errors {
        println!("  {e}");
    }
}
