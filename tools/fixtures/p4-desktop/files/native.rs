#![no_std]
#![no_main]

extern crate alloc;
use alloc::vec;
use dunit::{
    fs,
    time::Duration,
    transfer::{Action, File, FileKind, Format, Kind, Offer, Payload, Status, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE},
    ui::{Component, ComponentWindow, View},
    window::{WindowEvent, IN_KEY},
};

const DIRECTORY: &str = "/tmp/p4-typed-transfer";
const DISPLAY_PATH: &str = "/tmp/p4-typed-transfer/café #.bin";
const MOVED_PATH: &str = "/tmp/p4-typed-transfer/original.bin";
const CONTENT: &[u8] = b"\x00Dunit fixture\r\n\xff\x17\x00";
const REPLACEMENT: &[u8] = b"not the granted file";

struct Panel;
impl Component for Panel {
    type Message = ();
    fn update(&mut self, _: ()) {}
    fn view(&self) -> View<()> {
        View::text("endpoint", "Rust file endpoint: F5 publish, F6 accept round trip, F9 exit")
    }
}

fn native(error: dunit::transfer::Error) -> dunit::Error {
    dunit::Error(error.0)
}

fn files() -> Offer {
    Offer { formats: vec![Format::Files], actions: Action::Copy as u32, preferred: Action::Copy }
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    // Refuse to reuse a previous scene's fixture paths before writing anything.
    fs::create_dir(DIRECTORY)?;
    fs::write(DISPLAY_PATH, CONTENT)?;
    let mut ui = ComponentWindow::open_themed(430, 175, Panel)?;
    let (mut publish, mut snapshot, mut rejected, mut read, mut incoming) = (None, None, None, None, None);
    let (mut denied, mut received, mut finished, mut cleared) = (false, false, false, false);
    let mut clear = None;
    let mut clear_acked = false;
    dunit::println!("[P4TYPED] Rust ready")?;

    loop {
        match ui.next_event(Duration::from_millis(100))? {
            Some(WindowEvent::Input(input)) if input.kind == IN_KEY => match input.x {
                0x3f if publish.is_none() => {
                    let file = File::open(DISPLAY_PATH, false).map_err(native)?;
                    let payload = Payload::from_files(vec![file]).map_err(native)?;
                    publish = Some(ui.transfers()?.publish_clipboard(payload, Action::Copy as u32, Action::Copy).map_err(native)?);
                }
                0x40 if denied && read.is_none() => {
                    read = Some(ui.transfers()?.read_clipboard(files()).map_err(native)?);
                }
                0x43 => {
                    assert!(denied && received && finished && cleared);
                    assert_eq!(fs::read_bounded(DISPLAY_PATH, 64)?.as_slice(), REPLACEMENT);
                    assert_eq!(fs::read_bounded(MOVED_PATH, 64)?.as_slice(), CONTENT);
                    fs::remove_file(DISPLAY_PATH)?;
                    fs::remove_file(MOVED_PATH)?;
                    ui.close()?;
                    return Ok(());
                }
                _ => {}
            },
            Some(WindowEvent::Transfer(event)) => {
                let m = event.message;
                if event.source && m.kind == Kind::Result && publish == Some(m.request) {
                    assert_eq!(m.arg0, Status::Ok as u32);
                    assert!(m.transfer != 0 && snapshot.replace(m.transfer).is_none());
                    fs::rename(DISPLAY_PATH, MOVED_PATH)?;
                    fs::write(DISPLAY_PATH, REPLACEMENT)?;
                    dunit::println!("[P4TYPED] source renamed and path replaced after durable offer")?;
                }

                // The broker broadcasts this control notice to all peers, but
                // the runner still leaves focus on the C++ publisher here.
                if m.kind == Kind::ClipboardChanged && m.transfer != 0
                    && snapshot.is_some_and(|own| own != m.transfer) && rejected.is_none()
                {
                    rejected = Some(ui.transfers()?.read_clipboard(files()).map_err(native)?);
                }
                if Some(m.request) == rejected {
                    assert_eq!(m.kind, Kind::Result);
                    assert_eq!(m.arg0, Status::Denied as u32);
                    assert!(event.offer.is_none() && event.payload.is_none() && !denied);
                    denied = true;
                    dunit::println!("[P4TYPED] unfocused Rust clipboard read denied by broker")?;
                }

                if Some(m.request) == clear {
                    assert_eq!(m.kind, Kind::Result);
                    assert_eq!(m.arg0, Status::Ok as u32);
                    assert!(!clear_acked);
                    clear_acked = true;
                }
                if m.kind == Kind::ClipboardChanged && m.transfer == 0 && clear.is_some() {
                    assert!(clear_acked && !cleared && finished);
                    cleared = true;
                    dunit::println!("[P4TYPED] broker cleared copied snapshot after local closes")?;
                }
                if Some(m.request) != read { continue; }
                match m.kind {
                    Kind::Offer => {
                        assert!(m.transfer != 0 && incoming.replace(m.transfer).is_none());
                    }
                    Kind::Data => {
                        assert!(!received && incoming == Some(m.transfer));
                        let payload = event.payload.expect("typed file data");
                        assert_eq!(payload.bundle.representations.len(), 1);
                        assert_eq!(payload.bundle.representations[0].format, Format::Files);
                        assert_eq!(payload.files.len(), 1);
                        let file = &payload.files[0];
                        assert_eq!(file.path, DISPLAY_PATH);
                        assert_eq!(file.kind, FileKind::File);
                        assert_eq!(file.handle.rights().map_err(native)?, RIGHT_READ | RIGHT_TRANSFER);
                        let widened = file.handle.duplicate(RIGHT_READ | RIGHT_TRANSFER | RIGHT_WRITE);
                        assert_eq!(widened.err().map(|error| error.0), Some(dunit::errno::EPERM));
                        assert_eq!(file.read_all(64).map_err(native)?.as_slice(), CONTENT);
                        drop(payload);
                        ui.transfers()?.complete(m.transfer, Status::Ok).map_err(native)?;
                        received = true;
                    }
                    Kind::Finished => {
                        assert!(received && !finished && incoming == Some(m.transfer));
                        assert_eq!(m.arg0, Status::Ok as u32);
                        finished = true;
                        dunit::println!("[P4TYPED] Rust round trip read exact original through attenuated grant")?;
                        clear = Some(ui.transfers()?.clear().map_err(native)?);
                    }
                    Kind::Result => assert_eq!(m.arg0, Status::Ok as u32),
                    _ => {}
                }
            }
            Some(WindowEvent::CloseRequested) => return Err(dunit::Error(dunit::errno::EIO)),
            _ => {}
        }
    }
}
