use dunit::{
    errno,
    time::Duration,
    window::{DamageRect, Window, WindowEvent, IN_MOVE, IN_SCROLL},
    Error, Result,
};

const WINDOWED: (u32, u32) = (800, 600);
const FULL: (u32, u32) = (1920, 1080);
const PATCH: DamageRect = DamageRect {
    x: 800,
    y: 400,
    w: 160,
    h: 100,
};
const COLORS: [u32; 4] = [0xff244466, 0xff286b3d, 0xff6a3828, 0xff523878];

fn render(window: &mut Window, scrolled: bool, patch_only: bool) -> Result<()> {
    window.try_draw_damage(|frame| {
        let (width, height) = frame.size();
        for (index, pixel) in frame.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (index as u32 % width, index as u32 / width);
            *pixel = if scrolled
                && (PATCH.x as u32..(PATCH.x as u32 + PATCH.w)).contains(&x)
                && (PATCH.y as u32..(PATCH.y as u32 + PATCH.h)).contains(&y)
            {
                0xffdbac32
            } else {
                COLORS[usize::from(x >= width / 2) + 2 * usize::from(y >= height / 2)]
            };
        }
        Ok(Some(if patch_only && (width, height) == FULL {
            PATCH
        } else {
            DamageRect {
                x: 0,
                y: 0,
                w: width,
                h: height,
            }
        }))
    })
}

#[dunit::main]
fn main() -> Result<()> {
    let mut window = Window::open(WINDOWED.0, WINDOWED.1)?;
    render(&mut window, false, false)?;
    if window.size() != WINDOWED {
        return Err(Error(errno::EIO));
    }
    dunit::println!("[SCANOUT-SCENE] ready 800x600")?;
    let mut full = false;
    let mut restored = false;
    let mut moved = false;
    let mut scrolled = false;
    let mut moves = 0u32;
    loop {
        match window.next_event(Duration::from_secs(30))? {
            Some(WindowEvent::Resized { width, height }) if (width, height) == FULL && !full => {
                render(&mut window, false, false)?;
                full = true;
                dunit::println!("[SCANOUT-SCENE] fullscreen 1920x1080")?;
            }
            Some(WindowEvent::Resized { width, height })
                if (width, height) == WINDOWED && scrolled && !restored =>
            {
                render(&mut window, false, false)?;
                restored = true;
                dunit::println!("[SCANOUT-SCENE] restored 800x600")?;
            }
            Some(WindowEvent::Resized { width, height })
                if (width, height) == WINDOWED && !full => {}
            Some(WindowEvent::Resized { .. }) => return Err(Error(errno::EIO)),
            Some(WindowEvent::Input(input)) if full && !restored && input.kind == IN_MOVE => {
                // Receipt for genuine foreground cursor delivery. Never publish from this branch.
                if (200..540).contains(&input.x) && (240..360).contains(&input.y) {
                    moves += 1;
                    if moves == 12 {
                        moved = true;
                        dunit::println!("[SCANOUT-SCENE] 12 pointer moves without client draw")?;
                    }
                }
            }
            Some(WindowEvent::Input(input))
                if full && moved && !restored && !scrolled && input.kind == IN_SCROLL =>
            {
                render(&mut window, true, true)?;
                scrolled = true;
                dunit::println!("[SCANOUT-SCENE] scroll patch presented")?;
            }
            Some(WindowEvent::CloseRequested) => break,
            _ => {}
        }
    }
    if !full || !moved || !scrolled || !restored {
        return Err(Error(errno::EIO));
    }
    window.close()?;
    dunit::println!("[SCANOUT-SCENE] close OK")?;
    Ok(())
}
