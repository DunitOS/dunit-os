//! Fixed software game scene. Each ray sees the same immutable simulation
//! snapshot. Only the main thread owns the Window, IPC and frame publication.
extern crate alloc;
use alloc::{sync::Arc, vec, vec::Vec};
use dunit::{
    sync::{Condvar, Mutex},
    thread::{self, JoinHandle},
    time::Instant,
    window::{PixelFormat, Window},
};

const WIDTH: usize = 1024;
const HEIGHT: usize = 576;
const FRAMES: usize = 16;
const TRIALS: usize = 5;
const MIN_PARALLEL_PIXELS: usize = 128 * 1024;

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
struct Scene([Ball; 16]);

impl Scene {
    fn new() -> Self {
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

    fn update(&mut self) {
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

fn raster(scene: &Scene, out: &mut [u32], width: usize, start_y: usize) {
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

enum Work {
    Idle,
    Render(Scene, Vec<u32>),
    Complete(Vec<u32>),
    Stop,
}
struct Slot {
    work: Mutex<Work>,
    changed: Condvar,
}

struct Worker {
    slot: Arc<Slot>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    fn start() -> dunit::Result<Self> {
        let slot = Arc::new(Slot {
            work: Mutex::new(Work::Idle),
            changed: Condvar::new(),
        });
        let remote = slot.clone();
        let handle = thread::spawn(move || loop {
            let mut work = remote.changed.wait_while(remote.work.lock(), |w| {
                matches!(w, Work::Idle | Work::Complete(_))
            });
            match core::mem::replace(&mut *work, Work::Idle) {
                Work::Stop => return,
                Work::Render(scene, mut pixels) => {
                    drop(work);
                    raster(&scene, &mut pixels, WIDTH, HEIGHT / 2);
                    *remote.work.lock() = Work::Complete(pixels);
                    remote.changed.notify_all();
                }
                Work::Idle | Work::Complete(_) => unreachable!(),
            }
        })?;
        Ok(Self {
            slot,
            handle: Some(handle),
        })
    }

    fn render(&self, scene: Scene, top: &mut [u32], bottom: Vec<u32>) -> Vec<u32> {
        {
            let mut work = self.slot.work.lock();
            assert!(matches!(*work, Work::Idle));
            *work = Work::Render(scene, bottom);
        }
        self.slot.changed.notify_all();
        raster(&scene, top, WIDTH, 0);
        let mut work = self
            .slot
            .changed
            .wait_while(self.slot.work.lock(), |w| !matches!(w, Work::Complete(_)));
        let Work::Complete(pixels) = core::mem::replace(&mut *work, Work::Idle) else {
            unreachable!();
        };
        pixels
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        *self.slot.work.lock() = Work::Stop;
        self.slot.changed.notify_all();
        self.handle.take().unwrap().join().unwrap();
    }
}

fn render(
    scene: Scene,
    top: &mut [u32],
    mut bottom: Vec<u32>,
    worker: Option<&Worker>,
) -> Vec<u32> {
    if let Some(worker) = worker.filter(|_| top.len() + bottom.len() >= MIN_PARALLEL_PIXELS) {
        worker.render(scene, top, bottom)
    } else {
        raster(&scene, top, WIDTH, 0);
        raster(&scene, &mut bottom, WIDTH, top.len() / WIDTH);
        bottom
    }
}

fn trial(
    window: &mut Window,
    worker: Option<&Worker>,
    trial: usize,
    top: &mut [u32],
    mut bottom: Vec<u32>,
) -> dunit::Result<(Vec<u32>, u64)> {
    let mut scene = Scene::new();
    let (mut sim_ns, mut raster_ns, mut publish_ns) = (0, 0, 0);
    let mut hash = 0xcbf29ce484222325u64;
    window.reset_metrics();
    for _ in 0..FRAMES {
        let start = Instant::now()?;
        scene.update();
        sim_ns += start.elapsed()?.as_nanos();
        let start = Instant::now()?;
        bottom = render(scene, top, bottom, worker);
        raster_ns += start.elapsed()?.as_nanos();
        for &pixel in top.iter().chain(&bottom) {
            hash = (hash ^ u64::from(pixel)).wrapping_mul(0x100000001b3);
        }
        let start = Instant::now()?;
        window.draw(|frame| {
            assert_eq!(frame.size(), (WIDTH as u32, HEIGHT as u32));
            let (a, b) = frame.pixels_mut().split_at_mut(top.len());
            a.copy_from_slice(top);
            b.copy_from_slice(&bottom);
        })?;
        publish_ns += start.elapsed()?.as_nanos();
    }
    let metrics = window.metrics();
    assert_eq!(metrics.completed_frames, FRAMES as u64);
    // The compositor may apply the initial floating-window rule in warmup.
    // Measured trials must contain one submission per completed frame.
    if trial != 0 {
        assert_eq!(metrics.commits, metrics.completed_frames);
    }
    assert_eq!(metrics.frame_done.clock_failures, 0);
    dunit::println!(
        "[RASTER] lanes={} trial={trial} frames={FRAMES} sim_ns={sim_ns} raster_ns={raster_ns} publish_ns={publish_ns} frame_done_ns={} checksum={hash} submissions={}",
        if worker.is_some() { 2 } else { 1 },
        metrics.frame_done.total_ns,
        metrics.commits,
    )?;
    Ok((bottom, hash))
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    rss_checkpoint("start")?;
    let mut window = Window::open_format(WIDTH as u32, HEIGHT as u32, PixelFormat::Argb8888)?;
    // Establish the mapped geometry and finish startup CONFIGURE recovery
    // before measuring one accepted frame per simulation step.
    window.draw(|frame| frame.pixels_mut().fill(0xcc102440))?;
    rss_checkpoint("window")?;
    window.enable_metrics(true);
    let mut top = vec![0; WIDTH * HEIGHT / 2];
    let work = Worker::start()?;
    // Direct pixel equality tests the disjoint boundary and draw order before timing.
    let scene = Scene::new();
    let mut reference = vec![0; WIDTH * HEIGHT];
    raster(&scene, &mut reference, WIDTH, 0);
    let mut bottom = work.render(scene, &mut top, vec![0; WIDTH * HEIGHT / 2]);
    assert_eq!(&reference[..top.len()], &top);
    assert_eq!(&reference[top.len()..], &bottom);
    let mut small = vec![0; WIDTH];
    let small_bottom = render(scene, &mut small, vec![0; WIDTH], Some(&work));
    assert_eq!(&reference[..WIDTH], &small);
    assert_eq!(&reference[WIDTH..2 * WIDTH], &small_bottom);
    drop(reference);
    let mut expected = None;
    for n in 0..=TRIALS {
        for worker in [None, Some(&work)] {
            let (pixels, hash) = trial(&mut window, worker, n, &mut top, bottom)?;
            bottom = pixels;
            assert_eq!(hash, *expected.get_or_insert(hash));
        }
    }
    rss_checkpoint("live")?;
    drop(work);
    window.close()?;
    drop((top, bottom, small, small_bottom));
    rss_checkpoint("closed")?;
    dunit::println!("[RASTER] equal serial and parallel pixels, frames and cleanup OK")?;
    Ok(())
}

fn rss_checkpoint(stage: &str) -> dunit::Result<()> {
    const DEBUG_LOG_RSS: usize = 10;
    if RSS_PROFILE {
        dunit::println!("[RASTER-RSS] stage={stage}")?;
        assert_eq!(libdunit::debug_log(DEBUG_LOG_RSS), 0);
    }
    Ok(())
}
