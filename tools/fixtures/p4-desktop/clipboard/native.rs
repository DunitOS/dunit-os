#![no_std]
#![no_main]
extern crate alloc;
use alloc::{string::String, vec};
use dunit::{
    text_clipboard::{Command, Context, Session},
    time::Duration,
    transfer::{Action, Kind, Payload, Status},
    ui::{Component, ComponentWindow, InputOptions, View},
    window::{WindowEvent, IN_KEY},
};

const OUTBOUND: &str = "native→C++: Привет 👩‍💻 e\u{301}";
const INBOUND: &str = "C++→native: こんにちは 🚀 a\u{301}";

#[derive(Clone)]
enum Message {
    Text(String),
}
#[derive(Default)]
struct Display {
    text: String,
    edits: usize,
}
impl Component for Display {
    type Message = Message;
    fn update(&mut self, message: Message) {
        let Message::Text(text) = message;
        self.text = text;
        self.edits += 1;
    }
    fn view(&self) -> View<Message> {
        View::column("panel", vec![
            View::text("label", "Rust clipboard endpoint: F5 publish, F6 rapid test, F9 exit"),
            View::input("input", "Normal paste", self.text.clone(), Message::Text, InputOptions::default()),
        ])
    }
}
struct Snapshot(u8);
impl Context for Snapshot {
    fn selected_text(&self) -> Option<&str> { None }
    fn writable(&self) -> bool { true }
}

fn native(error: dunit::transfer::Error) -> dunit::Error { dunit::Error(error.0) }

#[dunit::main]
fn main() -> dunit::Result<()> {
    let mut ui = ComponentWindow::open_themed(430, 175, Display::default())?;
    let mut adapter = Session::default();
    let mut publication = None;
    let mut published = false;
    let mut reading = false;
    let mut edited = false;
    let mut offered = [0; 2];
    let mut offers = 0;
    let mut finished = [false; 2];
    let mut widget_pasted = false;
    dunit::println!("[P4XCLIP] native ready")?;
    loop {
        match ui.next_event(Duration::from_millis(100))? {
            Some(WindowEvent::Input(input)) if input.kind == IN_KEY => match input.x {
                0x3f if publication.is_none() => {
                    publication = Some(ui.transfers()?.publish_clipboard(
                        Payload::text(OUTBOUND).map_err(native)?, Action::Copy as u32, Action::Copy,
                    ).map_err(native)?);
                }
                0x40 if published && !reading => {
                    // Enqueue both requests before the SDK pump can deliver either reply.
                    adapter.command(ui.transfers()?, Command::Paste, Snapshot(1))?;
                    adapter.command(ui.transfers()?, Command::Paste, Snapshot(2))?;
                    reading = true;
                }
                0x43 => {
                    assert!(published && edited && finished == [true, true] && widget_pasted);
                    ui.close()?;
                    return Ok(());
                }
                _ => {}
            },
            Some(WindowEvent::Transfer(event)) => {
                let m = event.message;
                if m.kind == Kind::Result && event.source && publication == Some(m.request) {
                    assert_eq!(m.arg0, Status::Ok as u32);
                    published = true;
                    dunit::println!("[P4XCLIP] native UTF-8 publication durable")?;
                }
                if reading && finished != [true, true] && m.kind == Kind::Offer {
                    assert!(offers < 2);
                    offered[offers] = m.transfer;
                    offers += 1;
                }
                if adapter.event(ui.transfers()?, &event, |snapshot, text| {
                    assert_eq!(snapshot.0, 2);
                    assert_eq!(text, INBOUND);
                    assert!(!edited);
                    edited = true;
                    Ok(true)
                })? {
                    dunit::println!("[P4XCLIP] native read exact C++ UTF-8 with latest context")?;
                }
                if reading && finished != [true, true] && m.kind == Kind::Finished {
                    let index = offered.iter().position(|&id| id == m.transfer).unwrap();
                    let expected = [Status::Cancelled, Status::Ok][index];
                    assert_eq!(m.arg0, expected as u32);
                    assert!(!finished[index]);
                    finished[index] = true;
                    if finished == [true, true] {
                        dunit::println!("[P4XCLIP] broker finished superseded native paste Cancelled and latest Ok")?;
                    }
                }
            }
            Some(WindowEvent::CloseRequested) => return Err(dunit::Error(dunit::errno::EIO)),
            _ => {}
        }
        if ui.component().edits != 0 && !widget_pasted {
            assert!(edited && finished == [true, true]);
            assert_eq!(ui.component().edits, 1);
            assert_eq!(ui.component().text, INBOUND);
            widget_pasted = true;
            dunit::println!("[P4XCLIP] native default Ctrl+V inserted exact C++ text into real widget")?;
        }
    }
}
