//! IEEE 802.11 infrastructure station protocols for a frame transport.
#![no_std]

mod ccmp;
mod frame;
mod managed;
mod scan;
mod station;
mod wpa2;

pub use managed::{FrameTransport, ManagedError, ManagedEvent, ManagedStation};
pub use scan::{AccessPoint, ScanCache, Security, Ssid};
pub use station::{Credentials, Event, JoinAck, Link, Station};

pub type Address = [u8; 6];
pub const MAX_ETHERNET_BYTES: usize = 1514;
pub const MAX_MPDU_BYTES: usize = 26 + 8 + MAX_ETHERNET_BYTES - 14 + 8 + 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Malformed,
    Unsupported,
    Invalid,
    BufferTooSmall,
    Replay,
    Integrity,
    State,
    Timeout,
    Rejected(u16),
}

fn unicast(address: Address) -> bool {
    address != [0; 6] && address[0] & 1 == 0
}
