#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec;
use dunit::{
    time::Duration,
    transfer::{Action, File, FileKind, Kind, Payload, Status, RIGHT_READ, RIGHT_TRANSFER},
    ui::{Component, ComponentWindow, View},
    window::{WindowEvent, IN_KEY},
};

const DIRECTORY: &str = "/assets/p4-font-lookup/candidates";

struct Panel;
impl Component for Panel {
    type Message = ();
    fn update(&mut self, _: ()) {}
    fn view(&self) -> View<()> {
        View::text("endpoint", "Font lookup source: F5 publish the staged directory, F9 exit")
    }
}

fn native(error: dunit::transfer::Error) -> dunit::Error {
    dunit::Error(error.0)
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    let mut ui = ComponentWindow::open_themed(430, 175, Panel)?;
    let mut publication = None;
    let mut published = false;
    dunit::println!("[P4-FONT-LOOKUP] source ready")?;
    loop {
        match ui.next_event(Duration::from_millis(100))? {
            Some(WindowEvent::Input(input)) if input.kind == IN_KEY => match input.x {
                0x3f if publication.is_none() => {
                    let root = File::open(DIRECTORY, false).map_err(native)?;
                    assert_eq!(root.kind, FileKind::Directory);
                    assert_eq!(root.handle.rights().map_err(native)?, RIGHT_READ | RIGHT_TRANSFER);
                    let payload = Payload::from_files(vec![root]).map_err(native)?;
                    publication = Some(ui.transfers()?.publish_clipboard(
                        payload, Action::Copy as u32, Action::Copy,
                    ).map_err(native)?);
                }
                0x43 => {
                    assert!(published);
                    ui.close()?;
                    return Ok(());
                }
                _ => {}
            },
            Some(WindowEvent::Transfer(event)) => {
                let m = event.message;
                if event.source && m.kind == Kind::Result && Some(m.request) == publication {
                    assert_eq!(m.arg0, Status::Ok as u32);
                    assert!(m.transfer != 0 && !published);
                    published = true;
                    dunit::println!("[P4-FONT-LOOKUP] read-only directory publication durable")?;
                }
            }
            Some(WindowEvent::CloseRequested) => return Err(dunit::Error(dunit::errno::EIO)),
            _ => {}
        }
    }
}
