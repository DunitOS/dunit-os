extern crate alloc;
use alloc::{format, sync::Arc, vec::Vec};
use core::{
    hint::black_box,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use dunit::{
    thread,
    time::{Duration, Instant},
    ui::{Component, ComponentWindow, View},
    window::{WindowEvent, IN_KEY},
    Error, Result,
};

const WORKERS: usize = 6;
const EVENTS: u32 = 125;
const WORK: u64 = 65_536;

struct Counter(u32);

struct StopOnExit(Arc<AtomicBool>);

impl Drop for StopOnExit {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Component for Counter {
    type Message = u32;

    fn update(&mut self, count: u32) {
        self.0 = count;
    }

    fn view(&self) -> View<u32> {
        View::text("counter", format!("Published keystrokes: {}", self.0))
    }
}

#[dunit::main]
fn main() -> Result<()> {
    let mut window = ComponentWindow::open_themed(640, 360, Counter(0))?;
    let stop = Arc::new(AtomicBool::new(false));
    let batches = Arc::new(core::array::from_fn::<_, WORKERS, _>(|_| AtomicU64::new(0)));
    let mut jobs = Vec::new();
    let _stop_on_exit = StopOnExit(stop.clone());
    for index in 0..WORKERS {
        let stop = stop.clone();
        let batches = batches.clone();
        jobs.push(thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let mut sum = 0;
                for item in 0..WORK {
                    sum += black_box(item);
                }
                assert_eq!(sum, WORK * (WORK - 1) / 2);
                batches[index].fetch_add(1, Ordering::Relaxed);
            }
        })?);
    }
    let counts = || core::array::from_fn::<_, WORKERS, _>(|i| batches[i].load(Ordering::Relaxed));
    let deadline = Instant::now()?;
    let before = loop {
        let observed = counts();
        if observed.iter().all(|&count| count != 0) {
            break observed;
        }
        if deadline.elapsed()?.as_secs() >= 5 {
            return Err(Error(dunit::errno::EAGAIN));
        }
        thread::yield_now()?;
    };
    dunit::println!("[OP5-GUI] ready workers={}", WORKERS)?;
    let mut count = 0;
    while count < EVENTS {
        if let Some(WindowEvent::Input(event)) = window.next_event(Duration::from_millis(200))? {
            if event.kind == IN_KEY && event.value == u32::from(b'a') {
                count += 1;
                // update draws the changed view and waits for FRAME_DONE.
                window.update(count)?;
                dunit::println!("[OP5-GUI] published={:03}", count)?;
            }
        }
    }
    let after = counts();
    stop.store(true, Ordering::Relaxed);
    for job in jobs {
        job.join().map_err(|_| Error(dunit::errno::EIO))?;
    }
    if after
        .iter()
        .zip(before)
        .any(|(after, before)| *after <= before)
    {
        return Err(Error(dunit::errno::EIO));
    }
    window.close()?;
    dunit::println!("[OP5-GUI] completed keys={} background={:?}", count, after)
}
