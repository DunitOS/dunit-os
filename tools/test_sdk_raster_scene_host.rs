//! Reproduce the pinned reference entirely from the pure, shared SDK raster code.
#[path = "fixtures/sdk_raster_scene.rs"]
mod raster_scene;

use raster_scene::{
    accumulate_checksum, raster, Scene, CHECKSUM_SEED, FIXED_CHECKSUM, FRAMES, HEIGHT, WIDTH,
};

#[test]
fn production_raster_scene_reproduces_its_fixed_reference() {
    let mut scene = Scene::new();
    let mut pixels = vec![0; WIDTH * HEIGHT];
    let mut checksum = CHECKSUM_SEED;
    for _ in 0..FRAMES {
        scene.update();
        raster(&scene, &mut pixels, WIDTH, 0);
        checksum = accumulate_checksum(checksum, &pixels);
    }
    assert_eq!(checksum, FIXED_CHECKSUM);
}
