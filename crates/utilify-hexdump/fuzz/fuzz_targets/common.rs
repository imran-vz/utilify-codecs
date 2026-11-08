use utilify_hexdump::{CharColumn, Charset, Layout, Radix, Squeeze};

/// A layout chosen by one byte.
pub fn preset(sel: u8) -> Layout {
    let s = sel as usize;
    match s % 10 {
        0 => Layout::hexdump_canonical(),
        1 => Layout::hexdump_canonical().with_squeeze(Squeeze::Off),
        2 => Layout::xxd_with(1 + (s >> 3) % 24, (s >> 3) % 5, s & 0x80 != 0),
        3 => Layout::xxd().with_squeeze(Squeeze::XxdNul),
        4 => Layout::od(Some(
            [Radix::Hex, Radix::Octal, Radix::Decimal][(s >> 3) % 3],
        )),
        5 => Layout::od(None).with_squeeze(Squeeze::Off),
        6 => Layout::hexdump_canonical()
            .with_bytes_per_line(1 + (s >> 3) % 20)
            .with_gap(0, "")
            .with_uppercase(s & 0x80 != 0)
            .with_squeeze(Squeeze::Off)
            .with_trailing_newline(false),
        8 => Layout::text2pcap().with_bytes_per_line(1 + (s >> 4) % 20),
        9 => Layout::editor_010()
            .with_uppercase(s & 0x80 != 0)
            .with_chars(Some(
                CharColumn::new(" ; ", "", "")
                    .with_charset(
                        [Charset::Ascii, Charset::Latin1, Charset::Windows1252][(s >> 4) % 3],
                    )
                    .with_gap(if s & 0x40 != 0 { 8 } else { 0 }, " "),
            )),
        _ => Layout::xxd_with(1 + (s >> 3) % 24, (s >> 3) % 5, false).with_offset(Some(
            utilify_hexdump::OffsetFormat::new(Radix::Decimal, 8).with_suffix(":"),
        )),
    }
}
