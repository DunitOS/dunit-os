use dunit::{
    time::{self, Duration, Instant},
    window::{Window, WindowEvent, IN_KEY},
    Error, Result,
};

const FRAMES: u32 = 240;
const FRAME_PAUSE: Duration = Duration::from_millis(20);

#[dunit::main]
fn main() -> Result<()> {
    let mut window = Window::open(320, 200)?;
    window.draw(|frame| frame.pixels_mut().fill(0xff102000))?;
    dunit::println!("[OP5-GUI-PEER] ready")?;

    let started = Instant::now()?;
    loop {
        if started.elapsed()? >= Duration::from_secs(30) {
            return Err(Error(dunit::errno::EAGAIN));
        }
        match window.next_event(Duration::from_millis(200))? {
            Some(WindowEvent::Input(event))
                if event.kind == IN_KEY && event.value == u32::from(b'b') =>
            {
                break;
            }
            Some(WindowEvent::CloseRequested) => return Err(Error(dunit::errno::EPIPE)),
            _ => {}
        }
    }

    for count in 1..=FRAMES {
        // draw returns after FRAME_DONE for these changed pixels.
        window.draw(|frame| frame.pixels_mut().fill(0xff102000 | count))?;
        if count == 1 || count % 8 == 0 {
            dunit::println!("[OP5-GUI-PEER] published={:03}", count)?;
        }
        if count != FRAMES {
            time::sleep(FRAME_PAUSE)?;
        }
    }
    window.close()?;
    dunit::println!("[OP5-GUI-PEER] completed frames={}", FRAMES)
}
