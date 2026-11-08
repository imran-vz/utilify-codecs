//! BER-TLV: no panic; the tree, the lazy walk and `validate` agree;
//! re-encoding is stable and parses to the same tree.
#![no_main]
use libfuzzer_sys::fuzz_target;
use utilify_tlv::ber::{self, BerOptions, Padding, Tag};

type Shape = Vec<(usize, Tag, usize, usize, bool)>;

fn options(cfg: u8, cfg2: u8) -> BerOptions {
    BerOptions::default()
        .max_depth(usize::from(cfg & 0x0F) * 8)
        .max_tag_len(1 + usize::from(cfg >> 4 & 3))
        .require_minimal_tag(cfg & 0x40 != 0)
        .padding(match cfg >> 6 {
            0 => Padding::None,
            1 => Padding::Zero,
            _ => Padding::ZeroAndFf,
        })
        .padding_in_constructed(cfg2 & 1 != 0)
        .require_minimal_length(cfg2 & 2 != 0)
        .parse_constructed(cfg2 & 4 == 0)
        .max_length_bytes([1, 2, 3, 4, 8, 9, 33, 126][usize::from(cfg2 >> 3 & 7)])
        .max_value_len(if cfg2 & 0x40 != 0 { 32 } else { usize::MAX })
        .allow_ff_tags(cfg2 & 0x80 != 0)
        .emv_length_limits(cfg2 & 0x20 != 0)
}

fn lazy(data: &[u8], opts: &BerOptions) -> Result<Shape, utilify_tlv::Error> {
    let mut out = Vec::new();
    let mut stack = vec![ber::iter(data, opts)];
    while let Some(top) = stack.last_mut() {
        match top.next() {
            None => {
                stack.pop();
            }
            Some(Err(e)) => return Err(e),
            Some(Ok(t)) => {
                let descend = t.is_constructed() && opts.parse_constructed;
                out.push((t.offset(), t.tag(), t.depth(), t.length(), descend));
                if descend {
                    stack.push(t.children());
                }
            }
        }
    }
    Ok(out)
}

fuzz_target!(|data: &[u8]| {
    let [cfg, cfg2, data @ ..] = data else {
        return;
    };
    let opts = options(*cfg, *cfg2);
    let tree = ber::parse(data, &opts);
    assert_eq!(
        ber::validate(data, &opts).err(),
        tree.as_ref().err().cloned()
    );
    let shape = tree.as_ref().map(|t| {
        t.iter()
            .map(|n| {
                (
                    n.offset(),
                    n.tag(),
                    n.depth(),
                    n.length(),
                    n.has_parsed_children(),
                )
            })
            .collect::<Shape>()
    });
    assert_eq!(lazy(data, &opts), shape.map_err(|e| e.clone()));
    if let Ok(tree) = tree {
        for n in tree.iter() {
            assert!(n.depth() < opts.max_depth);
            assert!(n.length() <= opts.max_value_len);
            assert_eq!(n.raw().len(), n.header_len() + n.length());
        }
        let again = tree.reencode();
        let lenient = opts
            .padding(Padding::None)
            .require_minimal_length(true)
            .max_length_bytes(8)
            .emv_length_limits(false)
            .max_value_len(usize::MAX);
        let t2 = ber::parse(&again, &lenient).expect("re-encoding parses");
        assert_eq!(t2.len(), tree.len());
        for (a, b) in tree.iter().zip(t2.iter()) {
            assert_eq!(a.tag(), b.tag());
            assert_eq!(a.depth(), b.depth());
            if !a.has_parsed_children() {
                assert_eq!(a.value(), b.value());
            }
        }
        assert_eq!(t2.reencode(), again);
    }
});
