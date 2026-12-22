#![no_std]
#![no_main]

extern crate alloc;
use alloc::{string::String, vec};
use dunit::{
    canvas::{discover_fonts, FontLookup, LookupError},
    time::Duration,
    transfer::{
        Action, File, FileKind, Format, Kind, Offer, Payload, Status, RIGHT_READ, RIGHT_TRANSFER,
        RIGHT_WRITE,
    },
    ui::{Component, ComponentWindow, View},
    window::{WindowEvent, IN_KEY},
};

const DIRECTORY: &str = "/assets/p4-font-lookup/candidates";
const DECOY_DISPLAY: &str = "/assets/p4-font-lookup/not-a-real-display-path";
const MONO: &str = "10-Mono.ttf";
const MONO_ALIAS: &str = "20-Mono-alias.TTF";
const SANS: &str = "00-Sans.ttf";

struct Panel;
impl Component for Panel {
    type Message = ();
    fn update(&mut self, _: ()) {}
    fn view(&self) -> View<()> {
        View::text("endpoint", "Font lookup probe: F6 accept staged directory, F9 exit")
    }
}

fn native(error: dunit::transfer::Error) -> dunit::Error {
    dunit::Error(error.0)
}

fn files() -> Offer {
    Offer { formats: vec![Format::Files], actions: Action::Copy as u32, preferred: Action::Copy }
}

fn verify(mut payload: Payload) -> dunit::Result<()> {
    assert_eq!(payload.bundle.representations.len(), 1);
    assert_eq!(payload.bundle.representations[0].format, Format::Files);
    assert_eq!(payload.files.len(), 1);
    let mut directory = payload.files.pop().expect("authenticated directory grant");
    assert_eq!(directory.path, DIRECTORY);
    assert_eq!(directory.kind, FileKind::Directory);
    assert_eq!(directory.handle.rights().map_err(native)?, RIGHT_READ | RIGHT_TRANSFER);
    assert!(matches!(
        directory.handle.duplicate(RIGHT_READ | RIGHT_TRANSFER | RIGHT_WRITE),
        Err(dunit::transfer::Error(code)) if code == dunit::errno::EPERM
    ));
    // Lookup must not recover authority from the display path. Test both a
    // real read grant and a read-denied view of the very same directory.
    directory.path = String::from(DECOY_DISPLAY);
    let no_read = File {
        handle: directory.handle.duplicate(RIGHT_TRANSFER).map_err(native)?,
        path: directory.path.clone(),
        kind: directory.kind,
    };
    assert_eq!(no_read.handle.rights().map_err(native)?, RIGHT_TRANSFER);
    assert!(matches!(discover_fonts(&no_read), Err(dunit::Error(code)) if code == dunit::errno::EPERM));
    drop(no_read);
    dunit::println!("[P4-FONT-LOOKUP] kernel denied read on transfer-only directory")?;

    let lookup = discover_fonts(&directory)?;
    drop(directory);
    assert!(lookup.faces().iter().map(|f| f.name()).eq([SANS, MONO]));
    let select = |lookup: &FontLookup, text, preferred, name| {
        assert_eq!(lookup.select_for_scalars(text, preferred).unwrap().map(|f| f.name()), name);
    };
    select(&lookup, "ABC", None, Some(SANS));
    select(&lookup, "ABC", Some(MONO), Some(MONO));
    select(&lookup, "ABC", Some(MONO_ALIAS), Some(MONO));
    select(&lookup, "Aٮ", Some(MONO_ALIAS), Some(SANS));
    select(&lookup, "\u{10ffff}", None, None);
    assert!(matches!(lookup.select_for_scalars("👩‍💻", None), Err(LookupError::InvalidQuery)));

    let face = lookup.select_for_scalars("😀", Some(MONO_ALIAS)).unwrap().unwrap();
    assert_eq!(face.name(), SANS);
    let glyph = face.font().glyph_index('😀');
    let mask = face.font().rasterize(glyph, 21.).expect("stock monochrome glyph");
    assert_eq!(
        (glyph.0, mask.width, mask.height, mask.coverage.iter().filter(|&&p| p > 0).count()),
        (5857, 22, 21, 246)
    );
    dunit::println!("[P4-FONT-LOOKUP] capability discovery aliases cmap and monochrome mask passed")?;
    Ok(())
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    let mut ui = ComponentWindow::open_themed(430, 175, Panel)?;
    let (mut rejected, mut read, mut offered, mut clear) = (None, None, None, None);
    let (mut denied, mut processed, mut finished) = (false, false, false);
    let (mut clear_ack, mut clear_notice, mut complete) = (false, false, false);
    dunit::println!("[P4-FONT-LOOKUP] probe ready")?;
    loop {
        match ui.next_event(Duration::from_millis(100))? {
            Some(WindowEvent::Input(input)) if input.kind == IN_KEY => match input.x {
                0x40 if denied && read.is_none() => {
                    read = Some(ui.transfers()?.read_clipboard(files()).map_err(native)?);
                }
                0x43 => {
                    assert!(complete);
                    ui.close()?;
                    return Ok(());
                }
                _ => {}
            },
            Some(WindowEvent::Transfer(event)) => {
                let m = event.message;
                if m.kind == Kind::ClipboardChanged && m.transfer != 0 && rejected.is_none() {
                    // The harness keeps the sender focused until this correlated
                    // native read is denied; the probe has never opened the path.
                    rejected = Some(ui.transfers()?.read_clipboard(files()).map_err(native)?);
                }
                if Some(m.request) == rejected {
                    assert_eq!(m.kind, Kind::Result);
                    assert_eq!(m.arg0, Status::Denied as u32);
                    assert!(!denied && event.offer.is_none() && event.payload.is_none());
                    denied = true;
                    dunit::println!("[P4-FONT-LOOKUP] unfocused read denied with no directory grant")?;
                }
                if Some(m.request) == clear {
                    assert_eq!(m.kind, Kind::Result);
                    assert_eq!(m.arg0, Status::Ok as u32);
                    clear_ack = true;
                }
                if m.kind == Kind::ClipboardChanged && m.transfer == 0 && clear.is_some() {
                    clear_notice = true;
                }
                if clear_ack && clear_notice && !complete {
                    assert!(finished && processed && denied);
                    complete = true;
                    dunit::println!("[P4-FONT-LOOKUP] broker snapshot cleared after capability close")?;
                }
                if Some(m.request) != read {
                    continue;
                }
                match m.kind {
                    Kind::Offer => {
                        assert!(m.transfer != 0 && offered.replace(m.transfer).is_none());
                    }
                    Kind::Data => {
                        assert!(!processed && offered == Some(m.transfer));
                        verify(event.payload.expect("typed capability payload"))?;
                        ui.transfers()?.complete(m.transfer, Status::Ok).map_err(native)?;
                        processed = true;
                    }
                    Kind::Finished => {
                        assert!(processed && !finished && offered == Some(m.transfer));
                        assert_eq!(m.arg0, Status::Ok as u32);
                        clear = Some(ui.transfers()?.clear().map_err(native)?);
                        finished = true;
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
