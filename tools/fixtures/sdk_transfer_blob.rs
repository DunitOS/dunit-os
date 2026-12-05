//! Measures the XFR1 attachment transport used by clipboard and drag-and-drop.
extern crate alloc;
use alloc::{format, vec::Vec};
use dunit::{
    process::{self, Child},
    time::Instant,
};
use dunit_transfer::{
    self as transfer,
    transport::{self, Outbox, Packet},
    Kind, Message, OwnedHandle, MESSAGE_LEN,
};

const APP: &str = "/app/sdk_transfer_blob_fixture";
const SIZES: [usize; 3] = [4096, 65536, 1048576];
const ROUNDS: u64 = 16;
const TRIALS: u64 = 6;

fn native(error: transfer::Error) -> dunit::Error {
    dunit::Error(error.0)
}

fn send(peer: u32, sequence: u64, body: &[u8]) -> dunit::Result<()> {
    let message = Message {
        kind: Kind::Data,
        request: sequence,
        transfer: 17,
        arg0: 0x1234_abcd,
        arg1: 0x5678_ef01,
    };
    let mut outbox = Outbox::default();
    outbox
        .push(Packet::blob(peer, message, body).map_err(native)?)
        .map_err(native)?;
    assert!(outbox.flush().is_empty());
    assert!(outbox.is_empty());
    Ok(())
}

fn receive(peer: u32, sequence: u64, body: &[u8]) -> dunit::Result<()> {
    let mut bytes = [0; MESSAGE_LEN];
    let (mut sender, mut attachment) = (0, 0);
    let count = libdunit::ipc_recv_handle_blocking(&mut bytes, &mut sender, &mut attachment, 5000);
    assert_eq!(count, MESSAGE_LEN as isize);
    assert_eq!(sender, peer);
    assert_ne!(attachment, 0);
    let handle = unsafe { OwnedHandle::adopt(attachment) };
    assert_eq!(
        handle.rights().map_err(native)?,
        libdunit::RIGHT_READ | libdunit::RIGHT_MAP
    );
    let message = Message::decode(&bytes).unwrap();
    let (message, received) = transport::read_blob(message, Some(handle)).map_err(native)?;
    assert_eq!(message.kind, Kind::Data);
    assert_eq!((message.request, message.transfer), (sequence, 17));
    assert_eq!((message.arg0, message.arg1), (0x1234_abcd, 0x5678_ef01));
    assert!(received == body);
    Ok(())
}

fn exchanges(peer: u32, reply: bool) -> dunit::Result<()> {
    let mut sequence = 0;
    for size in SIZES {
        let body: Vec<u8> = (0..size)
            .map(|offset| ((offset ^ (offset >> 8) ^ (offset >> 16)) as u8).wrapping_mul(73))
            .collect();
        for trial in 0..TRIALS {
            let start = Instant::now()?;
            for _ in 0..ROUNDS {
                sequence += 1;
                if reply {
                    receive(peer, sequence, &body)?;
                    send(peer, sequence, &body)?;
                } else {
                    send(peer, sequence, &body)?;
                    receive(peer, sequence, &body)?;
                }
            }
            if !reply {
                dunit::println!(
                    "[XFR1-BLOB] size={size} trial={trial} round_trips={ROUNDS} ns={}",
                    start.elapsed()?.as_nanos()
                )?;
            }
        }
    }
    Ok(())
}

fn reject_empty_blob() {
    let message = Message {
        kind: Kind::Data,
        request: 1,
        transfer: 0,
        arg0: 0,
        arg1: 0,
    };
    assert!(matches!(
        Packet::blob(process::id(), message, &[]),
        Err(transfer::Error(libdunit::EINVAL))
    ));
}

#[dunit::main]
fn main() -> dunit::Result<()> {
    if let Some(parent) = dunit::env::var("XFR1_BLOB_PARENT")? {
        return exchanges(parent.parse().unwrap(), true);
    }
    reject_empty_blob();
    let mut child = Child::spawn_with_env(
        APP,
        &[APP],
        &[&format!("XFR1_BLOB_PARENT={}", process::id())],
    )?;
    let result = exchanges(child.id(), false);
    if result.is_err() {
        child.terminate_and_wait()?;
        return result;
    }
    assert!(child.wait()?.success());
    dunit::println!("[XFR1-BLOB] payloads, attachment rights and child exit verified")?;
    Ok(())
}
