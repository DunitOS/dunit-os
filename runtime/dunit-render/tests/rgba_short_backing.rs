//! Supplemental host-only test; not part of the production patch.
use dunit_render::Surface;

#[test]
fn rgba_truncated_destination_keeps_visible_prefix_and_stride_pad() {
    // At stride=3, a 2x2 surface has padding at pixel 2 and its final
    // logical pixel at 4. Supply only pixels 0..4, including that padding.
    let sentinel = 0x7d32_5487;
    let mut pixels = [sentinel; 4];
    let mut surface = Surface::new(&mut pixels, 2, 2);
    surface.stride = 3;
    surface.blit_image(0, 0, &[1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255], 2, 2);
    assert_eq!(pixels, [0xff01_0203, 0xff04_0506, sentinel, 0xff07_0809]);
}
