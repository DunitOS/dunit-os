//! Feature-only private status exchange for the exact sealed DWM-owned Wing UI.
//! No descriptor, executable path, grant, scope or process-control authority is
//! serialized. Integers are explicit little-endian metadata on the dedicated
//! owner-bound typed packet pair; callers enforce direction and actual ownership.

pub const CATALOG: &str = "/system/boot-services/native-wing-dwm-cohort.conf";
pub const DWM: &str = "/system/libexec/wing-native-dwm";
pub const UI: &str = "/system/libexec/wing-native-ui";
pub const WEB: &str = "/system/libexec/wing-native-web";
pub const NETWORK: &str = "/system/libexec/wing-native-network";
#[cfg(not(feature="private-wing-dwm-web-replacement"))]
pub const DWM_ARG: &str = "--dunit-private-wing-dwm";
#[cfg(feature="private-wing-dwm-web-replacement")]
pub const DWM_ARG: &str = "--dunit-private-wing-dwm-one-transition";
pub const UI_ARG: &str = "--dunit-private-cohort";
pub const APP_ID: &str = "wing";
#[cfg(not(feature="private-wing-dwm-web-replacement"))]
pub const UI_SOURCES: [u32; 3] = [30, 31, 32];
#[cfg(feature="private-wing-dwm-web-replacement")]
pub const UI_SOURCES: [u32; 4] = [30, 31, 32, 34];
pub const REPORT_FD: u32 = 33;
pub const FRAME_LEN: usize = 32;
pub const MAGIC: &[u8; 4] = b"WGD1";
pub const VERSION: u16 = 1;
pub const READY: u16 = 1;
pub const SPAWNED: u16 = 2;
pub const BOOTSTRAPPED: u16 = 3;
pub const REAPED: u16 = 4;
pub const FAILURE: u16 = 5;
pub const CANCEL: u16 = 6;
pub const VERIFIED: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub op: u16,
    pub pid: u32,
    pub kind: i32,
    pub code: i32,
    pub flags: u32,
}

impl Frame {
    pub const fn new(op: u16, pid: u32, kind: i32, code: i32, flags: u32) -> Self {
        Self { op, pid, kind, code, flags }
    }

    pub fn encode(self) -> [u8; FRAME_LEN] {
        let mut b = [0; FRAME_LEN];
        b[..4].copy_from_slice(MAGIC);
        b[4..6].copy_from_slice(&VERSION.to_le_bytes());
        b[6..8].copy_from_slice(&self.op.to_le_bytes());
        b[8..12].copy_from_slice(&self.pid.to_le_bytes());
        b[12..16].copy_from_slice(&self.kind.to_le_bytes());
        b[16..20].copy_from_slice(&self.code.to_le_bytes());
        b[20..24].copy_from_slice(&self.flags.to_le_bytes());
        b
    }

    /// Parse only exact shapes; a valid PID here is consistency metadata, not
    /// authorization to attach, signal or wait. Reply direction/state and PID
    /// equality are checked by the actual private channel owners.
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != FRAME_LEN || &b[..4] != MAGIC
            || u16::from_le_bytes(b[4..6].try_into().ok()?) != VERSION
            || b[24..].iter().any(|&v| v != 0) { return None; }
        let frame = Self {
            op: u16::from_le_bytes(b[6..8].try_into().ok()?),
            pid: u32::from_le_bytes(b[8..12].try_into().ok()?),
            kind: i32::from_le_bytes(b[12..16].try_into().ok()?),
            code: i32::from_le_bytes(b[16..20].try_into().ok()?),
            flags: u32::from_le_bytes(b[20..24].try_into().ok()?),
        };
        let child = frame.pid > 1 && frame.pid != u32::MAX;
        let empty = frame.kind == 0 && frame.code == 0 && frame.flags == 0;
        let valid = match frame.op {
            READY | SPAWNED => child && empty,
            BOOTSTRAPPED => child && frame.kind == 0 && frame.code == 0 && frame.flags == VERIFIED,
            // Actual wait status: normal exit or a fault, or an observed
            // never-run prepared child that was really removed by wait.
            REAPED => child && frame.flags == VERIFIED
                && (frame.kind >= 0 || (frame.kind == -2 && frame.code == 0)),
            FAILURE => (child || frame.pid == 0) && frame.kind == 0
                && (-4095..0).contains(&frame.code) && frame.flags == 0,
            CANCEL => (child || frame.pid == 0) && empty,
            _ => false,
        };
        valid.then_some(frame)
    }
}
