#![no_std]
#![no_main]
//! Private native screen-info witness, launched by DWM in a disposable live test ISO.
use dunit::{window::{Window,PixelFormat,WindowEvent,ProtocolEvent}, time::{Duration,Instant}, Error, Result};

fn require(ok: bool) -> Result<()> { if ok {Ok(())} else {Err(Error(dunit::errno::EINVAL))} }
#[dunit::main]
fn main() -> Result<()> {
    let connection=Window::connect(PixelFormat::Xrgb8888)?;
    let first=connection.screen_info().ok_or(Error(dunit::errno::EOPNOTSUPP))?;
    require(first.valid() && first.scale_milli==1000 && first.screen.w>320 && first.screen.h>200)?;
    dunit::println!("[SCREEN-WITNESS] pre-surface {:?} work={:?} scale={}", first.screen,first.work_area,first.scale_milli)?;
    let mut window=connection.create(320,200)?;
    require(window.size()==(320,200)&&window.screen_info()==Some(first))?;
    window.draw(|frame|frame.pixels_mut().fill(0xff415d95))?;
    let mut settings=dwm_settings::load();
    settings.layout.panel_h += 16;
    require(dwm_settings::save(&settings))?;
    window.reload_desktop()?;
    let start=Instant::now()?;
    while start.elapsed()? < Duration::from_secs(25) {
        if let Some(WindowEvent::Protocol(ProtocolEvent::ScreenInfo(info)))=window.next_event(Duration::from_millis(100))? {
            require(info.valid() && info.screen==first.screen && info.work_area!=first.work_area
                && window.screen_info()==Some(info) && window.size()==(320,200))?;
            dunit::println!("[SCREEN-WITNESS] changed {:?} work={:?} scale={} cached=true window-unchanged",info.screen,info.work_area,info.scale_milli)?;
            // The disposable QEMU std-VGA backend supports this real mode change.
            // Re-entry must measure the new framebuffer, not the requested mode.
            let mut display=dwm_settings::load();
            display.display.width=1280;
            display.display.height=720;
            require(dwm_settings::save(&display))?;
            window.reload_desktop()?;
            let start=Instant::now()?;
            while start.elapsed()? < Duration::from_secs(25) {
                if let Some(WindowEvent::Protocol(ProtocolEvent::ScreenInfo(new)))=window.next_event(Duration::from_millis(100))? {
                    require(new.valid() && new.screen.w==1280 && new.screen.h==720
                        && new.work_area!=info.work_area && window.screen_info()==Some(new)
                        && window.size()==(320,200))?;
                    dunit::println!("[SCREEN-WITNESS] mode-changed {:?} work={:?} cached=true",new.screen,new.work_area)?;
                    dunit::println!("[SCREEN-WITNESS] OK")?;
                    window.close()?;
                    return Ok(());
                }
            }
            dunit::println!("[SCREEN-WITNESS] FAIL no mode change")?;
            return Err(Error(dunit::errno::EAGAIN));
        }
    }
    dunit::println!("[SCREEN-WITNESS] FAIL no change")?;
    Err(Error(dunit::errno::EAGAIN))
}
