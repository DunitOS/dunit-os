use dunit_text::lookup::{
    FontLookup, FontReadError, LookupEntry, LookupError, MAX_LOOKUP_ENTRIES, MAX_LOOKUP_FACES,
    MAX_LOOKUP_FILE_BYTES, MAX_LOOKUP_LEAF_BYTES, MAX_LOOKUP_QUERY_BYTES, MAX_LOOKUP_TOTAL_BYTES,
};

const SANS: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSans.ttf");
const MONO: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSansMono.ttf");

fn entry(name: &str) -> LookupEntry<'_> {
    LookupEntry { name, is_file: true }
}

#[test]
fn filters_snapshot_sorts_names_and_deduplicates_exact_bytes() {
    let entries = [
        entry("z-Copy.ttf"),
        entry("other.otf"),
        entry("b-Mono.TTF"),
        LookupEntry { name: "folder.ttf", is_file: false },
        entry("broken.ttf"),
        entry("a-Sans.ttf"),
        entry("missing.ttf"),
    ];
    let mut reads = Vec::new();
    let lookup = FontLookup::discover(&entries, |name, limit| {
        assert_eq!(limit, MAX_LOOKUP_FILE_BYTES);
        reads.push(name.to_owned());
        match name {
            "a-Sans.ttf" => Ok(SANS.to_vec()),
            "b-Mono.TTF" | "z-Copy.ttf" => Ok(MONO.to_vec()),
            "broken.ttf" => Ok(b"not a font".to_vec()),
            "missing.ttf" => Err(FontReadError::Unavailable),
            _ => panic!("read excluded entry: {name}"),
        }
    })
    .ok()
    .unwrap();
    assert_eq!(reads, ["a-Sans.ttf", "b-Mono.TTF", "broken.ttf", "missing.ttf", "z-Copy.ttf"]);
    assert_eq!(lookup.faces().iter().map(|f| f.name()).collect::<Vec<_>>(), ["a-Sans.ttf", "b-Mono.TTF"]);
    let default = lookup.select_for_scalars("abc", None).unwrap().unwrap();
    assert_eq!(default.name(), "a-Sans.ttf");
    assert_eq!(default.font().source_bytes(), SANS);
    let preferred = lookup.select_for_scalars("abc", Some("z-Copy.ttf")).unwrap().unwrap();
    assert_eq!(preferred.name(), "b-Mono.TTF");
    assert_eq!(preferred.font().source_bytes(), MONO);
    // Not all covered in the preferred Mono face; exact cmap coverage wins.
    let actual = lookup.select_for_scalars("Aٮ", Some("b-Mono.TTF")).unwrap().unwrap();
    assert_eq!(actual.name(), "a-Sans.ttf");
    assert_ne!(actual.font().glyph_index('ٮ').0, 0);
    assert_eq!(preferred.font().glyph_index('ٮ').0, 0);
}

#[test]
fn unsafe_duplicate_and_excess_entries_fail_before_any_byte_read() {
    let long = "x".repeat(MAX_LOOKUP_LEAF_BYTES) + ".ttf";
    for invalid in ["../bad.ttf", "nested/font.ttf", "\\root.ttf", "C:bad.ttf", "invalid\0.ttf", &long] {
        assert!(matches!(FontLookup::discover(&[entry(invalid)], |_, _| unreachable!()),
                         Err(LookupError::InvalidLeaf)), "{invalid:?}");
    }
    assert!(matches!(FontLookup::discover(&[entry("a.ttf"), entry("a.ttf")], |_, _| unreachable!()),
                     Err(LookupError::DuplicateLeaf)));
    let conflicting_kind = [entry("a.ttf"), LookupEntry { name: "a.ttf", is_file: false }];
    assert!(matches!(FontLookup::discover(&conflicting_kind, |_, _| unreachable!()),
                     Err(LookupError::DuplicateLeaf)));
    let names = (0..=MAX_LOOKUP_FACES).map(|i| format!("{i}.ttf")).collect::<Vec<_>>();
    let candidates = names.iter().map(|name| entry(name)).collect::<Vec<_>>();
    assert!(matches!(FontLookup::discover(&candidates, |_, _| unreachable!()),
                     Err(LookupError::CandidateLimit)));
    let ignored = vec![entry("not-a-font.txt"); MAX_LOOKUP_ENTRIES + 1];
    assert!(matches!(FontLookup::discover(&ignored, |_, _| unreachable!()),
                     Err(LookupError::EntryLimit)));
}

#[test]
fn malformed_and_oversized_font_inputs_are_distinct() {
    assert!(matches!(FontLookup::discover(&[entry("broken.ttf")], |_, _| Ok(b"bad".to_vec())),
                     Err(LookupError::NoFaces)));
    assert!(matches!(FontLookup::discover(&[entry("huge.ttf")], |_, _| Err(FontReadError::TooLarge)),
                     Err(LookupError::ByteLimit)));
    assert!(matches!(FontLookup::discover(&[entry("overshooting.ttf")], |_, limit| Ok(vec![0; limit + 1])),
                     Err(LookupError::ByteLimit)));
    let names = ["0.ttf", "1.ttf", "2.ttf", "3.ttf", "4.ttf"];
    let mut reads = 0;
    let result = FontLookup::discover(&names.map(entry), |_, limit| {
        reads += 1;
        assert_eq!(limit, MAX_LOOKUP_FILE_BYTES);
        Ok(vec![0; limit]) // malformed bytes still consume the aggregate budget
    });
    assert!(matches!(result, Err(LookupError::ByteLimit)));
    assert_eq!(reads * MAX_LOOKUP_FILE_BYTES, MAX_LOOKUP_TOTAL_BYTES);
}

#[test]
fn stock_emoji_is_an_outline_not_a_sequence_or_colour_claim() {
    let lookup = FontLookup::discover(&[entry("mono.ttf"), entry("sans.ttf")], |name, _| {
        Ok(if name == "sans.ttf" { SANS } else { MONO }.to_vec())
    }).ok().unwrap();
    let face = lookup.select_for_scalars("😀", Some("mono.ttf")).unwrap().unwrap();
    assert_eq!(face.name(), "sans.ttf");
    let glyph = face.font().glyph_index('😀');
    let mask = face.font().rasterize(glyph, 21.).unwrap();
    let nonzero = mask.coverage.iter().filter(|&&a| a > 0).count();
    assert_eq!((glyph.0, mask.width, mask.height, nonzero), (5857, 22, 21, 246));
    assert_eq!(lookup.faces()[0].font().glyph_index('😀').0, 0);
    for f in lookup.faces() {
        assert_eq!(f.font().glyph_index('👩').0, 0);
        assert_eq!(f.font().glyph_index('💻').0, 0);
        let sfnt = dunit_text::parse::Sfnt::parse(f.font().source_bytes()).unwrap();
        assert!(sfnt.table(b"glyf").is_some());
        for tag in [b"COLR", b"CPAL", b"CBDT", b"CBLC", b"sbix", b"SVG "] {
            assert!(sfnt.table(tag).is_none());
        }
    }
    println!("stock monochrome emoji gid={} mask={}x{} nonzero={} woman={} computer={}",
             glyph.0, mask.width, mask.height, nonzero,
             face.font().glyph_index('👩').0, face.font().glyph_index('💻').0);
    assert!(matches!(lookup.select_for_scalars("👩‍💻", None), Err(LookupError::InvalidQuery)));
    assert!(matches!(lookup.select_for_scalars("☺\u{fe0f}", None), Err(LookupError::InvalidQuery)));
    assert!(matches!(lookup.select_for_scalars("", None), Err(LookupError::InvalidQuery)));
    assert!(matches!(lookup.select_for_scalars(&"A".repeat(MAX_LOOKUP_QUERY_BYTES + 1), None),
                     Err(LookupError::QueryLimit)));
    assert!(lookup.select_for_scalars("\u{10ffff}", None).unwrap().is_none());
}

#[test]
fn cmap_index_outside_declared_glyph_count_never_satisfies_lookup() {
    // The portable selector must not treat a nonzero cmap record alone as
    // usable coverage. Keep the actual stock cmap, but shorten this test
    // face's maxp glyph count in a synthetic in-memory metadata copy.
    let mut font = SANS.to_vec();
    let count = u16::from_be_bytes([font[4], font[5]]) as usize;
    let rec = (12..12 + 16 * count).step_by(16)
        .find(|&at| &font[at..at + 4] == b"maxp").unwrap();
    let at = u32::from_be_bytes(font[rec + 8..rec + 12].try_into().unwrap()) as usize + 4;
    font[at..at + 2].copy_from_slice(&2u16.to_be_bytes());
    let lookup = FontLookup::discover(&[entry("short.ttf")], |_, _| Ok(font.clone())).ok().unwrap();
    let face = lookup.faces()[0].font();
    assert!(face.glyph_index('A').0 >= face.num_glyphs());
    assert!(lookup.select_for_scalars("A", None).unwrap().is_none());
}
