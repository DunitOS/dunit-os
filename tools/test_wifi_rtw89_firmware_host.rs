#[path = "../kernel/src/drivers/wifi/rtw89_firmware.rs"]
mod rtw89_firmware;

use rtw89_firmware::{Catalogue, ParseError, NORMAL, NORMAL_CE};

const WOWLAN: u8 = 3;
const LOGFMT: u8 = 255;

fn set_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn fixture(entries: &[(u8, u8, u8)]) -> Vec<u8> {
    assert!(!entries.is_empty() && entries.len() <= 255);
    let table_end = 16 + entries.len() * 16;
    let mut blob = vec![0u8; table_end + entries.len() * 8];
    blob[0] = 0xff;
    blob[1] = entries.len() as u8;
    blob[4..8].copy_from_slice(&[0, 29, 29, 8]);
    for (i, &(cut, kind, mp)) in entries.iter().enumerate() {
        let record = 16 + i * 16;
        blob[record..record + 3].copy_from_slice(&[cut, kind, mp]);
        set_u32(&mut blob, record + 4, (table_end + i * 8) as u32);
        set_u32(&mut blob, record + 8, 8);
        blob[table_end + 8 * i..table_end + 8 * (i + 1)].fill(i as u8 + 1);
    }
    blob
}

fn chosen(catalogue: &Catalogue<'_>, cut: Option<u8>) -> Option<(u8, u8, usize)> {
    catalogue.select_normal(cut).map(|entry| (entry.cut, entry.kind, entry.offset))
}

fn reject(blob: &[u8], error: ParseError) {
    assert_eq!(Catalogue::parse(blob).unwrap_err(), error);
}

#[test]
fn selects_ce_first_with_unsorted_cuts_and_no_mp() {
    let blob = fixture(&[
        (3, NORMAL, 0), (1, NORMAL_CE, 0), (3, NORMAL_CE, 1),
        (2, NORMAL_CE, 0), (1, NORMAL, 0), (3, WOWLAN, 0), (0, LOGFMT, 0),
    ]);
    let catalogue = Catalogue::parse(&blob).unwrap();
    let table_end = 16 + 7 * 16;
    assert_eq!(catalogue.version(), [0, 29, 29, 8]);
    assert_eq!(catalogue.count(), 7);
    assert_eq!(chosen(&catalogue, None), None);
    assert_eq!(chosen(&catalogue, Some(0)), None);
    assert_eq!(chosen(&catalogue, Some(1)), Some((1, NORMAL_CE, table_end + 8)));
    assert_eq!(chosen(&catalogue, Some(2)), Some((2, NORMAL_CE, table_end + 24)));
    assert_eq!(chosen(&catalogue, Some(3)), Some((2, NORMAL_CE, table_end + 24)));
    assert_eq!(chosen(&catalogue, Some(15)), Some((2, NORMAL_CE, table_end + 24)));
    assert_eq!(chosen(&catalogue, Some(16)), None);
    assert_eq!(chosen(&catalogue, Some(255)), None);
    let selected = catalogue.select_normal(Some(3)).unwrap();
    assert_eq!(selected.bytes, &[4; 8]);
    assert_eq!(selected.mp, 0);
    assert!(catalogue.entry(7).is_none());
    assert!(catalogue.entry(usize::MAX).is_none());
}

#[test]
fn normal_fallback_ignores_non_normal_and_incompatible_ce() {
    let blob = fixture(&[
        (2, NORMAL_CE, 0), (1, NORMAL, 0), (2, NORMAL, 0),
        (1, NORMAL_CE, 2), (0, WOWLAN, 0), (0, LOGFMT, 0), (0, 171, 0),
    ]);
    let catalogue = Catalogue::parse(&blob).unwrap();
    let table_end = 16 + 7 * 16;
    assert_eq!(chosen(&catalogue, Some(0)), None);
    assert_eq!(chosen(&catalogue, Some(1)), Some((1, NORMAL, table_end + 8)));
    assert_eq!(chosen(&catalogue, Some(2)), Some((2, NORMAL_CE, table_end)));
}

#[test]
fn normal_only_chooses_highest_eligible_cut() {
    let blob = fixture(&[(3, NORMAL, 0), (0, NORMAL, 0), (2, NORMAL, 0)]);
    let catalogue = Catalogue::parse(&blob).unwrap();
    assert_eq!(chosen(&catalogue, Some(0)), Some((0, NORMAL, 72)));
    assert_eq!(chosen(&catalogue, Some(1)), Some((0, NORMAL, 72)));
    assert_eq!(chosen(&catalogue, Some(2)), Some((2, NORMAL, 80)));
    assert_eq!(chosen(&catalogue, Some(3)), Some((3, NORMAL, 64)));
}

#[test]
fn accepts_disjoint_out_of_order_extents_and_trailing_elements() {
    let mut blob = fixture(&[(1, NORMAL, 0), (2, NORMAL, 0)]);
    // Reverse the extents independently of the records. The remainder is
    // opaque to the catalogue reader (upstream supports appended elements).
    set_u32(&mut blob, 20, 56);
    set_u32(&mut blob, 36, 48);
    blob.extend_from_slice(&[0xaa, 0xbb, 0xcc]);
    let catalogue = Catalogue::parse(&blob).unwrap();
    assert_eq!(chosen(&catalogue, Some(2)), Some((2, NORMAL, 48)));
    assert_eq!(catalogue.entry(0).unwrap().bytes, &[2;8]);
}

#[test]
fn rejects_empty_short_non_mfw_and_truncated_table() {
    let blob = fixture(&[(1, NORMAL, 0)]);
    for n in 0..16 {
        reject(&blob[..n], ParseError::HeaderTruncated);
    }
    let mut wrong = blob.clone();
    wrong[0] = 0;
    reject(&wrong, ParseError::UnsupportedFormat);
    let mut empty = blob.clone();
    empty[1] = 0;
    reject(&empty, ParseError::EmptyCatalogue);
    for n in 16..32 {
        reject(&blob[..n], ParseError::TableTruncated);
    }
}

#[test]
fn rejects_truncated_payload_overflow_and_header_alias() {
    let blob = fixture(&[(1, NORMAL, 0)]);
    for n in 32..40 {
        reject(&blob[..n], ParseError::ImageOutOfBounds);
    }
    let mut overflow = blob.clone();
    set_u32(&mut overflow, 20, u32::MAX - 2);
    reject(&overflow, ParseError::ImageOutOfBounds);
    let mut header_alias = blob.clone();
    set_u32(&mut header_alias, 20, 16);
    reject(&header_alias, ParseError::ImageBeforeTableEnd);
    let mut empty = blob;
    set_u32(&mut empty, 24, 0);
    reject(&empty, ParseError::ImageEmpty);
}

#[test]
fn rejects_overlap_even_in_non_selected_or_reversed_entries() {
    let blob = fixture(&[(1, NORMAL_CE, 0), (4, LOGFMT, 0)]);
    let mut alias = blob.clone();
    set_u32(&mut alias, 36, 48);
    reject(&alias, ParseError::OverlappingImages);
    let mut partial = blob.clone();
    set_u32(&mut partial, 36, 52);
    reject(&partial, ParseError::OverlappingImages);
    let mut reversed = blob;
    set_u32(&mut reversed, 20, 52);
    set_u32(&mut reversed, 36, 48);
    reject(&reversed, ParseError::OverlappingImages);
}

#[test]
fn rejects_duplicate_normal_or_ce_regardless_of_other_entries() {
    reject(
        &fixture(&[(1, NORMAL_CE, 0), (2, NORMAL, 0), (1, NORMAL_CE, 0)]),
        ParseError::DuplicateSelectableImage,
    );
    reject(
        &fixture(&[(1, NORMAL, 0), (1, NORMAL, 0)]),
        ParseError::DuplicateSelectableImage,
    );
    let blob = fixture(&[(1, NORMAL_CE, 1), (1, NORMAL_CE, 0), (1, NORMAL, 0)]);
    let catalogue = Catalogue::parse(&blob).unwrap();
    assert_eq!(chosen(&catalogue, Some(1)), Some((1, NORMAL_CE, 72)));
}

#[test]
fn count_is_bounded_and_all_records_validated() {
    let entries = vec![(0, LOGFMT, 0); 255];
    let blob = fixture(&entries);
    let catalogue = Catalogue::parse(&blob).unwrap();
    assert_eq!(catalogue.count(), 255);
    assert_eq!(catalogue.entry(254).unwrap().bytes, &[255; 8]);
    assert!(catalogue.entry(255).is_none());
    assert_eq!(chosen(&catalogue, Some(15)), None);
    let mut bad = blob;
    set_u32(&mut bad, 16 + 254 * 16 + 8, 0);
    reject(&bad, ParseError::ImageEmpty);
}

#[test]
fn deterministic_mutations_never_panic_or_expose_unchecked_extents() {
    let original = fixture(&[(1, NORMAL_CE, 0), (2, NORMAL_CE, 0), (0, LOGFMT, 0)]);
    // Exercise every possible byte replacement over the full header/table.
    for index in 0..64 {
        for replacement in 0u8..=255 {
            let mut mutated = original.clone();
            mutated[index] = replacement;
            if let Ok(catalogue) = Catalogue::parse(&mutated) {
                let table_end = 16 + catalogue.count() * 16;
                for i in 0..catalogue.count() {
                    let entry = catalogue.entry(i).expect("parsed record");
                    assert!(entry.offset >= table_end);
                    assert!(!entry.bytes.is_empty());
                    assert!(entry.offset + entry.bytes.len() <= mutated.len());
                }
                for cut in 0..=15 {
                    if let Some(entry) = catalogue.select_normal(Some(cut)) {
                        assert!(matches!(entry.kind, NORMAL | NORMAL_CE));
                        assert_eq!(entry.mp, 0);
                        assert!(entry.cut <= cut);
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "requires the exact official blob checked by test_wifi_rtw89_firmware.py"]
fn pinned_rtl8852be_mfw_catalogue() {
    let path = std::env::var_os("DUNIT_TEST_RTW89_FIRMWARE_FILE").expect("path to verified fixture");
    let blob = std::fs::read(path).expect("read pinned source");
    assert_eq!(blob.len(), 1_244_784);
    let catalogue = Catalogue::parse(&blob).unwrap();
    assert_eq!(catalogue.version(), [0, 29, 29, 8]);
    assert_eq!(catalogue.count(), 5);
    let expected = [
        (1, NORMAL_CE, 96, 325_560),
        (2, NORMAL_CE, 325_656, 325_480),
        (1, WOWLAN, 651_136, 270_520),
        (2, WOWLAN, 921_656, 270_440),
        (0, LOGFMT, 1_192_096, 52_688),
    ];
    for (i, &(cut, kind, offset, length)) in expected.iter().enumerate() {
        let entry = catalogue.entry(i).unwrap();
        assert_eq!((entry.cut, entry.kind, entry.mp, entry.offset, entry.bytes.len()),
            (cut, kind, 0, offset, length));
        assert_eq!(entry.bytes, &blob[offset..offset + length]);
    }
    assert_eq!(chosen(&catalogue, None), None);
    assert_eq!(chosen(&catalogue, Some(0)), None);
    assert_eq!(chosen(&catalogue, Some(1)), Some((1, NORMAL_CE, 96)));
    for cut in 2..=15 {
        assert_eq!(chosen(&catalogue, Some(cut)), Some((2, NORMAL_CE, 325_656)));
    }
    println!("Pinned Realtek MFW 0.29.29.8: 5 validated extents, cut 1 CE1 and cut 2+ CE2, unknown/cut 0 no selection");
}
