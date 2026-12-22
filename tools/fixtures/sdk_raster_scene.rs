//! Pure fixed software raster workload shared by the SDK guest and host oracle.

pub const WIDTH: usize = 1024;
pub const HEIGHT: usize = 576;
pub const FRAMES: usize = 16;
pub const FIXED_CHECKSUM: u64 = 3_693_560_208_944_190_779;
pub const CHECKSUM_SEED: u64 = 0xcbf29ce484222325;

#[derive(Clone, Copy)]
struct Ball {
    x: i32,
    y: i32,
    z: i32,
    radius: i32,
    velocity: (i32, i32),
    rgb: u32,
}

#[derive(Clone, Copy)]
pub struct Scene([Ball; 16]);

impl Scene {
    pub fn new() -> Self {
        Self(core::array::from_fn(|n| {
            let n = n as i32;
            Ball {
                x: 112 + n % 4 * 240 + n * 7,
                y: 100 + n / 4 * 116,
                z: n * 16,
                radius: 44 + n % 5 * 9,
                velocity: (if n % 2 == 0 { 4 } else { -5 }, n % 5 - 2),
                rgb: (0x5d713d * (n as u32 + 1)) & 0xffffff,
            }
        }))
    }

    pub fn update(&mut self) {
        for ball in &mut self.0 {
            ball.x += ball.velocity.0;
            ball.y += ball.velocity.1;
            if ball.x < ball.radius || ball.x >= WIDTH as i32 - ball.radius {
                ball.velocity.0 = -ball.velocity.0;
            }
            if ball.y < ball.radius || ball.y >= HEIGHT as i32 - ball.radius {
                ball.velocity.1 = -ball.velocity.1;
            }
        }
    }
}

pub fn raster(scene: &Scene, out: &mut [u32], width: usize, start_y: usize) {
    for (row, pixels) in out.chunks_exact_mut(width).enumerate() {
        let y = (row + start_y) as i32;
        for (x, pixel) in pixels.iter_mut().enumerate() {
            let x = x as i32;
            let board = ((x / 32 + y / 32) & 1) as u32;
            let mut color = 0xcc102440 + board * 0x000b0b0b;
            let mut depth = -1;
            for ball in &scene.0 {
                let (dx, dy) = (x - ball.x, y - ball.y);
                let height_sq = ball.radius * ball.radius - dx * dx - dy * dy;
                if height_sq <= 0 {
                    continue;
                }
                let height = (height_sq as u32).isqrt() as i32;
                if ball.z + height > depth {
                    depth = ball.z + height;
                    let light = (104 + 2 * height - dx - dy).clamp(0, 255) as u32;
                    color = 0xff000000;
                    for shift in [0, 8, 16] {
                        color |= ((((ball.rgb >> shift) & 255) * light) / 255) << shift;
                    }
                }
            }
            *pixel = color;
        }
    }
}

pub fn accumulate_checksum(mut checksum: u64, pixels: &[u32]) -> u64 {
    for &pixel in pixels {
        checksum = (checksum ^ u64::from(pixel)).wrapping_mul(0x100000001b3);
    }
    checksum
}
