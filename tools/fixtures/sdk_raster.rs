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

mod raster_scene;
use raster_scene::{accumulate_checksum, raster, Scene, CHECKSUM_SEED, FIXED_CHECKSUM, FRAMES, HEIGHT, WIDTH};

const TRIALS: usize = 5;
const MIN_PARALLEL_PIXELS: usize = 128 * 1024;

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
) -> (Vec<u32>, bool) {
    if let Some(worker) = worker.filter(|_| top.len() + bottom.len() >= MIN_PARALLEL_PIXELS) {
        // Worker::render waits for the completion of the actual bottom half.
        (worker.render(scene, top, bottom), true)
    } else {
        raster(&scene, top, WIDTH, 0);
        raster(&scene, &mut bottom, WIDTH, top.len() / WIDTH);
        (bottom, false)
    }
}

fn trial(
    window: &mut Window,
    worker: Option<&Worker>,
    trial: usize,
    top: &mut [u32],
    mut bottom: Vec<u32>,
) -> dunit::Result<Vec<u32>> {
    let mut scene = Scene::new();
    let (mut sim_ns, mut raster_ns, mut publish_ns) = (0, 0, 0);
    let mut hash = CHECKSUM_SEED;
    let mut worker_frames = 0;
    window.reset_metrics();
    for _ in 0..FRAMES {
        let start = Instant::now()?;
        scene.update();
        sim_ns += start.elapsed()?.as_nanos();
        let start = Instant::now()?;
        let (rendered, worker_frame) = render(scene, top, bottom, worker);
        bottom = rendered;
        raster_ns += start.elapsed()?.as_nanos();
        worker_frames += usize::from(worker_frame);
        hash = accumulate_checksum(accumulate_checksum(hash, top), &bottom);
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
    assert_eq!(worker_frames, if worker.is_some() { FRAMES } else { 0 });
    assert_eq!(hash, FIXED_CHECKSUM, "fixed scene pixels differ from the reference");
    // The compositor may apply the initial floating-window rule in warmup.
    // Measured trials must contain one submission per completed frame.
    if trial != 0 {
        assert_eq!(metrics.commits, metrics.completed_frames);
    }
    assert_eq!(metrics.frame_done.clock_failures, 0);
    dunit::println!(
        "[RASTER] lanes={} trial={trial} frames={FRAMES} sim_ns={sim_ns} raster_ns={raster_ns} publish_ns={publish_ns} frame_done_ns={} checksum={hash} submissions={} worker_frames={worker_frames}",
        if worker.is_some() { 2 } else { 1 },
        metrics.frame_done.total_ns,
        metrics.commits,
    )?;
    Ok(bottom)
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
    let (small_bottom, used_worker) = render(scene, &mut small, vec![0; WIDTH], Some(&work));
    assert!(!used_worker);
    assert_eq!(&reference[..WIDTH], &small);
    assert_eq!(&reference[WIDTH..2 * WIDTH], &small_bottom);
    drop(reference);
    for n in 0..=TRIALS {
        for worker in [None, Some(&work)] {
            bottom = trial(&mut window, worker, n, &mut top, bottom)?;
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
