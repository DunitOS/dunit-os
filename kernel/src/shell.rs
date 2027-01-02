//! Built-in controls for the kernel terminal and hardware diagnostics exposed
//! to userspace shells via the gated terminal_diag syscall.

use alloc::string::String;
use alloc::vec::Vec;

use crate::drivers;
use crate::fs::vfs::{self, FileType, OpenFlags, VfsError};
use crate::memory;
use crate::process;

mod audio;
mod wifi_report;

/// Canonical command-name registry used by terminal discovery/autocomplete.
pub const COMMAND_NAMES: &[&str] = &[
    "help",
    "ls",
    "pwd",
    "cd",
    "mkdir",
    "touch",
    "cat",
    "echo",
    "rm",
    "tree",
    "clear",
    "exec",
    "devs",
    "blk",
    "lsblk",
    "blkread",
    "blkwrite",
    "ahci",
    "mkfs.dunit",
    "mount.dunit",
    "install.dunit",
    "lspci",
    "wifi-report",
    "usb",
    "audio",
    "touchpad",
    "i2c",
    "ps",
    "uname",
    "date",
    "whoami",
    "uptime",
    "free",
    "top",
    "exit",
    "reboot",
    "restart",
    "poweroff",
    "shutdown",
    "halt",
];

/// Output abstraction for command handlers. `write_str` is the only required
/// method; color hints are optional and default to no-ops (the GUI line sink
/// ignores them, the framebuffer console honours them).
pub trait ShellSink {
    fn write_str(&mut self, s: &str);
    fn set_fg_color(&mut self, _color: u32) {}
    fn reset_fg_color(&mut self) {}
}

/// `core::fmt::Write` adapter so handlers can `write!` formatted values into a
/// `ShellSink`.
pub struct SinkWriter<'a> {
    pub sink: &'a mut dyn ShellSink,
}

impl core::fmt::Write for SinkWriter<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.sink.write_str(s);
        Ok(())
    }
}

impl ShellSink for crate::terminal::Console {
    fn write_str(&mut self, s: &str) {
        crate::terminal::Console::write_str(self, s);
    }
    fn set_fg_color(&mut self, color: u32) {
        crate::terminal::Console::set_fg_color(self, color);
    }
    fn reset_fg_color(&mut self) {
        crate::terminal::Console::reset_fg_color(self);
    }
}

/// A `ShellSink` that captures output into an owned `String`. Used by the
/// `terminal_diag` syscall to run a diagnostic command in the kernel and hand
/// the rendered text back to a userspace shell (`dsh`), so `lspci`/`blk`/... has
/// exactly ONE implementation serving both the kernel terminal and the GUI one.
pub struct StringSink {
    pub buf: String,
}

impl StringSink {
    pub fn new() -> Self {
        StringSink { buf: String::new() }
    }
}

impl Default for StringSink {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellSink for StringSink {
    fn write_str(&mut self, s: &str) {
        self.buf.push_str(s);
    }
    // Color hints are ignored: diagnostics render as plain text.
}

/// Result of dispatching a command line. Pure-output commands return `Handled`;
/// commands whose effect depends on the terminal (clear/exec/exit) return a
/// variant the caller interprets.
pub enum ShellOutcome {
    Handled,
    NotFound,
    Clear,
    Exec(String),
    Exit,
}

// ---------------------------------------------------------------------------
// Number / formatting helpers
// ---------------------------------------------------------------------------

pub fn write_i32(out: &mut dyn ShellSink, value: i32) {
    if value < 0 {
        out.write_str("-");
        write_u32(out, value.wrapping_neg() as u32);
    } else {
        write_u32(out, value as u32);
    }
}

pub fn write_u32(out: &mut dyn ShellSink, mut value: u32) {
    let mut buf = [0u8; 10];
    let mut index = buf.len();
    if value == 0 {
        out.write_str("0");
        return;
    }
    while value > 0 {
        index -= 1;
        buf[index] = b'0' + (value % 10) as u8;
        value /= 10;
    }
    out.write_str(core::str::from_utf8(&buf[index..]).unwrap_or("?"));
}

pub fn write_u64(out: &mut dyn ShellSink, mut value: u64) {
    let mut buf = [0u8; 20];
    let mut index = buf.len();
    if value == 0 {
        out.write_str("0");
        return;
    }
    while value > 0 {
        index -= 1;
        buf[index] = b'0' + (value % 10) as u8;
        value /= 10;
    }
    out.write_str(core::str::from_utf8(&buf[index..]).unwrap_or("?"));
}

pub fn write_usize(out: &mut dyn ShellSink, value: usize) {
    write_u64(out, value as u64);
}

fn write_hex_fixed(out: &mut dyn ShellSink, value: u64, digits: usize) {
    out.write_str("0x");
    write_hex_digits(out, value, digits);
}

fn write_hex_digits(out: &mut dyn ShellSink, mut value: u64, digits: usize) {
    let mut buf = [0u8; 16];
    let count = digits.min(buf.len());
    let mut index = count;
    while index > 0 {
        index -= 1;
        let nibble = (value & 0xF) as u8;
        buf[index] = if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + nibble - 10
        };
        value >>= 4;
    }
    out.write_str(core::str::from_utf8(&buf[..count]).unwrap_or("?"));
}

pub fn write_vfs_error(out: &mut dyn ShellSink, command: &str, error: VfsError) {
    out.write_str(command);
    out.write_str(": ");
    out.write_str(vfs_error_str(error));
    out.write_str("\n");
}

fn vfs_error_str(error: VfsError) -> &'static str {
    match error {
        VfsError::NotFound => "file not found",
        VfsError::PermissionDenied => "permission denied",
        VfsError::InvalidDescriptor => "invalid descriptor",
        VfsError::AlreadyExists => "already exists",
        VfsError::NotADirectory => "not a directory",
        VfsError::IsADirectory => "is a directory",
        VfsError::InvalidPath => "invalid path",
        VfsError::Unsupported => "unsupported",
        VfsError::IoError => "I/O error",
        VfsError::DirectoryNotEmpty => "Directory not empty",
        VfsError::FileTooBig => "file too large",
        VfsError::InvalidInput => "invalid input",
        VfsError::Busy => "device busy",
        VfsError::WouldBlock => "operation would block",
        VfsError::OutOfMemory => "out of memory",
        VfsError::NoSpace => "no space left on device",
        VfsError::BrokenPipe => "broken pipe",
    }
}

// ---------------------------------------------------------------------------
// Diagnostics commands (PCI / USB / devices / block / processes / memory)
// ---------------------------------------------------------------------------

fn write_pci_addr(out: &mut dyn ShellSink, dev: drivers::pci::PciDevice) {
    write_hex_digits(out, dev.bus as u64, 2);
    out.write_str(":");
    write_hex_digits(out, dev.device as u64, 2);
    out.write_str(".");
    write_hex_digits(out, dev.function as u64, 1);
}

fn cmd_wifi_report(out: &mut dyn ShellSink) {
    wifi_report::run(out);
}

fn cmd_lspci(out: &mut dyn ShellSink) {
    let snapshot = drivers::pci::snapshot();
    out.write_str("PCI devices: ");
    write_usize(out, snapshot.total_devices);
    out.write_str(" stored=");
    write_usize(out, snapshot.stored_devices);
    out.write_str(" usb_controllers=");
    write_usize(out, snapshot.usb_controllers);
    out.write_str(" network_controllers=");
    write_usize(out, snapshot.network_controllers);
    out.write_str(" msi=");
    write_usize(out, snapshot.msi_devices);
    out.write_str(" msix=");
    write_usize(out, snapshot.msix_devices);
    out.write_str("\n");

    for entry in snapshot.devices.iter().take(snapshot.stored_devices) {
        let Some(dev) = entry else {
            continue;
        };
        write_pci_addr(out, *dev);
        out.write_str(" vendor=");
        write_hex_fixed(out, dev.vendor_id as u64, 4);
        out.write_str(" device=");
        write_hex_fixed(out, dev.device_id as u64, 4);
        out.write_str(" class=");
        write_hex_fixed(out, dev.class_code as u64, 2);
        out.write_str(" subclass=");
        write_hex_fixed(out, dev.subclass as u64, 2);
        out.write_str(" prog_if=");
        write_hex_fixed(out, dev.prog_if as u64, 2);
        out.write_str(" irq=");
        if dev.interrupt_line == 0xFF {
            out.write_str("none");
        } else {
            write_usize(out, dev.interrupt_line as usize);
        }
        out.write_str("/");
        write_usize(out, dev.interrupt_pin as usize);
        out.write_str(" caps=");
        write_usize(out, dev.capabilities.count as usize);
        if dev.capabilities.has_msi {
            out.write_str(" MSI");
        }
        if dev.capabilities.has_msix {
            out.write_str(" MSI-X");
        }
        if dev.class_code == 0x0C && dev.subclass == 0x03 {
            out.write_str(" USB");
        }
        if dev.class_code == 0x02 {
            out.write_str(" NETWORK");
        }
        out.write_str("\n");
    }
}

fn cmd_usb(out: &mut dyn ShellSink) {
    let status = drivers::usb::xhci::status();
    out.write_str("USB xHCI: found=");
    write_usize(out, status.found);
    out.write_str(" init=");
    write_usize(out, status.initialized);
    out.write_str(" ports=");
    write_usize(out, status.connected_ports);
    out.write_str(" sp=");
    write_usize(out, status.scratchpad_buffers);
    out.write_str(" mice=");
    write_usize(out, status.bound_mice);
    out.write_str(" kbd=");
    write_usize(out, status.bound_keyboards);
    out.write_str("\n");
    out.write_str("USB live: polls=");
    write_usize(out, status.poll_calls);
    out.write_str(" events=");
    write_usize(out, status.events_seen);
    out.write_str(" mouse_pkts=");
    write_usize(out, status.mouse_packets);
    out.write_str(" last_code=");
    write_usize(out, status.last_trb_code);
    if let Some(error) = status.last_error {
        out.write_str(" err=");
        out.write_str(error.as_str());
    }
    if let Some(error) = status.command_error {
        out.write_str(" cmd_err=");
        out.write_str(error.as_str());
    }
    out.write_str("\n");
    if status.last_mouse_len > 0 {
        out.write_str("Last mouse pkt (");
        write_usize(out, status.last_mouse_len);
        out.write_str("B):");
        let raw = status.last_mouse_pkt.to_le_bytes();
        for b in raw.iter().take(status.last_mouse_len.min(8)) {
            out.write_str(" ");
            write_hex_fixed(out, *b as u64, 2);
        }
        out.write_str("\n");
    }
    let (mx, my) = crate::input::mouse_position();
    let mb = crate::input::mouse_buttons();
    out.write_str("Input pos=(");
    write_i32(out, mx);
    out.write_str(",");
    write_i32(out, my);
    out.write_str(") btn=");
    write_usize(out, mb as usize);
    out.write_str("\n");

    let mut diag = [0u8; 4096];
    let n = drivers::usb::xhci::copy_diagnostics(&mut diag);
    if n > 0 {
        if let Ok(text) = core::str::from_utf8(&diag[..n]) {
            out.write_str("--- xHCI enum log ---\n");
            out.write_str(text);
            if !text.ends_with('\n') {
                out.write_str("\n");
            }
        }
    }
    out.write_str("Tip: move/scroll mouse and run 'usb' or 'usb poll' (3s live capture)\n");
}

fn cmd_usb_poll(out: &mut dyn ShellSink) {
    let before = drivers::usb::xhci::status();
    out.write_str("Polling xHCI for 3s — move & scroll mouse now");
    for _ in 0..3 {
        let step_end = crate::clock::monotonic_ns().saturating_add(1_000_000_000);
        while crate::clock::monotonic_ns() < step_end {
            drivers::usb::xhci::poll();
            let _ = crate::input::take_mouse_scroll_delta();
            core::hint::spin_loop();
        }
        out.write_str(".");
    }
    out.write_str("\n");
    let after = drivers::usb::xhci::status();
    out.write_str("Delta: events=+");
    write_usize(out, after.events_seen.saturating_sub(before.events_seen));
    out.write_str(" mouse_pkts=+");
    write_usize(out, after.mouse_packets.saturating_sub(before.mouse_packets));
    out.write_str(" last_code=");
    write_usize(out, after.last_trb_code);
    out.write_str("\n");
    if after.last_mouse_len > 0 {
        out.write_str("Last mouse pkt (");
        write_usize(out, after.last_mouse_len);
        out.write_str("B):");
        let raw = after.last_mouse_pkt.to_le_bytes();
        for b in raw.iter().take(after.last_mouse_len.min(8)) {
            out.write_str(" ");
            write_hex_fixed(out, *b as u64, 2);
        }
        out.write_str("\n");
    }
    let (mx, my) = crate::input::mouse_position();
    out.write_str("Input pos=(");
    write_i32(out, mx);
    out.write_str(",");
    write_i32(out, my);
    out.write_str(")\n");
}

fn cmd_touchpad(out: &mut dyn ShellSink) {
    let mut text = String::new();
    drivers::i2c::dump_status(&mut text);
    out.write_str(&text);
}

fn write_touchpad_position(out: &mut dyn ShellSink) {
    let (x, y) = crate::input::mouse_position();
    out.write_str(" pos=(");
    write_i32(out, x);
    out.write_str(",");
    write_i32(out, y);
    out.write_str(") btn=");
    write_usize(out, usize::from(crate::input::mouse_buttons()));
    out.write_str("\n");
}

fn cmd_touchpad_snapshot(out: &mut dyn ShellSink) {
    if !drivers::i2c::is_active() {
        return;
    }
    let (packets, errors) = drivers::i2c::poll_snapshot();
    out.write_str("pkts=");
    write_usize(out, packets as usize);
    out.write_str(" errs=");
    write_usize(out, errors as usize);
    write_touchpad_position(out);
}

fn cmd_touchpad_poll(out: &mut dyn ShellSink) {
    cmd_touchpad(out);
    if !drivers::i2c::is_active() {
        return;
    }

    let (before_pkts, before_errs) = drivers::i2c::poll_snapshot();
    out.write_str("Polling I2C-HID touchpad for 3s — touch/scroll now");
    for _ in 0..3 {
        let step_end = crate::clock::monotonic_ns().saturating_add(1_000_000_000);
        while crate::clock::monotonic_ns() < step_end {
            drivers::i2c::poll();
            core::hint::spin_loop();
        }
        out.write_str(".");
    }
    out.write_str("\n");
    let (after_pkts, after_errs) = drivers::i2c::poll_snapshot();
    out.write_str("Delta: pkts=+");
    write_usize(out, (after_pkts.saturating_sub(before_pkts)) as usize);
    out.write_str(" errs=+");
    write_usize(out, (after_errs.saturating_sub(before_errs)) as usize);
    write_touchpad_position(out);
}

fn cmd_ahci(out: &mut dyn ShellSink) {
    let status = drivers::ahci::status();
    out.write_str("AHCI: found=");
    write_usize(out, status.controllers_found);
    out.write_str(" initialized=");
    write_usize(out, status.controllers_initialized);
    out.write_str(" disks=");
    write_usize(out, status.disks);
    if let Some(error) = status.last_error {
        out.write_str(" last_error=");
        out.write_str(error.as_str());
    } else {
        out.write_str(" last_error=none");
    }
    out.write_str("\n");
}

fn cmd_devs(out: &mut dyn ShellSink) {
    let mut devices: [Option<drivers::registry::DeviceRegistration>; 32] = [None; 32];
    let count = drivers::registry::snapshot(&mut devices);

    out.write_str("DEVICE  CLASS           DRIVER\n");
    for entry in devices.iter().take(count) {
        let Some(device) = entry else {
            continue;
        };
        out.write_str(device.name);
        out.write_str("  ");
        out.write_str(drivers::registry::class_name(device.class));
        out.write_str("  ");
        out.write_str(device.driver);
        out.write_str("\n");
    }
}

fn cmd_blk(out: &mut dyn ShellSink) {
    let mut devices: [Option<drivers::block::BlockDeviceInfo>; 8] = [None; 8];
    let count = drivers::block::snapshot(&mut devices);

    out.write_str("DEVICE  DRIVER     BLOCKS  BLOCK_SIZE  BYTES  MODE\n");
    for entry in devices.iter().take(count) {
        let Some(device) = entry else {
            continue;
        };
        out.write_str(device.name);
        out.write_str("  ");
        out.write_str(device.driver);
        out.write_str("  ");
        write_u64(out, device.blocks);
        out.write_str("  ");
        write_usize(out, device.block_size);
        out.write_str("  ");
        write_u64(out, device.bytes());
        out.write_str("  ");
        out.write_str(if device.readonly { "ro" } else { "rw" });
        out.write_str("\n");
    }
}

fn cmd_lsblk(out: &mut dyn ShellSink) {
    let mut devices: [Option<drivers::block::BlockDeviceInfo>; 8] = [None; 8];
    let count = drivers::block::snapshot(&mut devices);

    out.write_str("NAME  BLOCKS  BYTES  TYPE  LABEL\n");
    for entry in devices.iter().take(count) {
        let Some(device) = entry else {
            continue;
        };
        out.write_str(device.name);
        out.write_str("  ");
        write_u64(out, device.blocks);
        out.write_str("  ");
        write_u64(out, device.bytes());
        out.write_str("  disk\n");

        match crate::storage::gpt::read(*device) {
            Ok(table) => {
                for partition in table.partitions.iter().flatten() {
                    out.write_str("  ");
                    out.write_str(device.name);
                    out.write_str("p");
                    write_u32(out, partition.index);
                    out.write_str("  ");
                    write_u64(out, partition.blocks());
                    out.write_str("  ");
                    write_u64(out, partition.blocks() * device.block_size as u64);
                    out.write_str("  part  ");
                    out.write_str(partition.name());
                    out.write_str("\n");
                }
            }
            Err(crate::storage::gpt::GptError::InvalidSignature)
            | Err(crate::storage::gpt::GptError::DiskTooSmall) => {}
            Err(error) => {
                out.write_str("  GPT error: ");
                out.write_str(gpt_error_str(error));
                out.write_str("\n");
            }
        }
    }
}

fn gpt_error_str(error: crate::storage::gpt::GptError) -> &'static str {
    use crate::storage::gpt::GptError;
    match error {
        GptError::UnsupportedBlockSize => "unsupported block size",
        GptError::DiskTooSmall => "disk too small",
        GptError::InvalidSignature => "not GPT",
        GptError::InvalidHeader => "invalid header",
        GptError::InvalidHeaderCrc => "header CRC mismatch",
        GptError::InvalidTableCrc => "table CRC mismatch",
        GptError::TooManyEntries => "too many entries",
        GptError::InvalidPartition => "invalid partition",
        GptError::Block(drivers::block::BlockError::NotFound) => "device not found",
        GptError::Block(drivers::block::BlockError::OutOfRange) => "LBA out of range",
        GptError::Block(drivers::block::BlockError::BufferTooSmall) => "buffer too small",
        GptError::Block(drivers::block::BlockError::Io) => "I/O error",
    }
}

fn find_block_device(name: &str) -> Option<drivers::block::BlockDeviceInfo> {
    let mut devices: [Option<drivers::block::BlockDeviceInfo>; 8] = [None; 8];
    let count = drivers::block::snapshot(&mut devices);
    devices[..count]
        .iter()
        .flatten()
        .copied()
        .find(|device| device.name == name)
}

fn find_gpt_partition(
    device: drivers::block::BlockDeviceInfo,
    index: u32,
) -> core::result::Result<crate::storage::gpt::Partition, &'static str> {
    let table = crate::storage::gpt::read(device).map_err(gpt_error_str)?;
    table
        .partitions
        .iter()
        .flatten()
        .copied()
        .find(|partition| partition.index == index)
        .ok_or("partition not found")
}

fn cmd_mkfs_dunit(out: &mut dyn ShellSink, args: &str) {
    let mut parts = args.split_whitespace();
    let Some(device_name) = parts.next() else {
        out.write_str("usage: mkfs.dunit <disk> <partition> --yes\n");
        return;
    };
    let Some(index) = parts.next().and_then(parse_u64) else {
        out.write_str("mkfs.dunit: invalid partition number\n");
        return;
    };
    if index > u32::MAX as u64 {
        out.write_str("mkfs.dunit: invalid partition number\n");
        return;
    }
    if parts.next() != Some("--yes") || parts.next().is_some() {
        out.write_str("mkfs.dunit: formatting requires explicit --yes\n");
        return;
    }
    let Some(device) = find_block_device(device_name) else {
        out.write_str("mkfs.dunit: device not found\n");
        return;
    };
    if device.readonly {
        out.write_str("mkfs.dunit: device is read-only\n");
        return;
    }
    let partition = match find_gpt_partition(device, index as u32) {
        Ok(partition) => partition,
        Err(error) => {
            out.write_str("mkfs.dunit: ");
            out.write_str(error);
            out.write_str("\n");
            return;
        }
    };
    match crate::fs::dunitfs::format(device, partition.first_lba, partition.blocks()) {
        Ok(()) => {
            out.write_str("formatted DunitFS on ");
            out.write_str(device.name);
            out.write_str(" partition ");
            write_u32(out, partition.index);
            out.write_str("\n");
        }
        Err(error) => {
            out.write_str("mkfs.dunit: ");
            out.write_str(error.as_str());
            out.write_str("\n");
        }
    }
}

fn cmd_mount_dunit(out: &mut dyn ShellSink, args: &str) {
    let mut parts = args.split_whitespace();
    let Some(device_name) = parts.next() else {
        out.write_str("usage: mount.dunit <disk> <partition>\n");
        return;
    };
    let Some(index) = parts.next().and_then(parse_u64) else {
        out.write_str("mount.dunit: invalid partition number\n");
        return;
    };
    if index > u32::MAX as u64 {
        out.write_str("mount.dunit: invalid partition number\n");
        return;
    }
    if parts.next().is_some() {
        out.write_str("usage: mount.dunit <disk> <partition>\n");
        return;
    }
    let Some(device) = find_block_device(device_name) else {
        out.write_str("mount.dunit: device not found\n");
        return;
    };
    let partition = match find_gpt_partition(device, index as u32) {
        Ok(partition) => partition,
        Err(error) => {
            out.write_str("mount.dunit: ");
            out.write_str(error);
            out.write_str("\n");
            return;
        }
    };
    let Some(mut vfs) = vfs::get_vfs() else {
        out.write_str("mount.dunit: VFS not initialized\n");
        return;
    };
    match crate::fs::dunitfs::mount_global(
        &mut vfs,
        "/persist",
        device,
        partition.first_lba,
        partition.blocks(),
    ) {
        Ok(()) => out.write_str("DunitFS mounted at /persist\n"),
        Err(error) => {
            out.write_str("mount.dunit: ");
            out.write_str(error.as_str());
            out.write_str("\n");
        }
    }
}

fn cmd_install_dunit(out: &mut dyn ShellSink, args: &str) {
    use crate::storage::installer::preserve as safe;
    let mut parts = args.split_whitespace();
    let Some(device_name) = parts.next() else {
        out.write_str("usage: install.dunit <disk> --yes | --plan-partition <index> | --plan-free <MiB> [start-LBA] | --apply-plan --yes\n");
        return;
    };
    let option = parts.next();
    if option == Some("--cancel-plan") {
        if parts.next().is_some() { out.write_str("install.dunit: unexpected argument\n"); return; }
        safe::cancel();
        out.write_str("Installer plan cancelled.\n");
        return;
    }
    if option == Some("--plan-whole") {
        safe::cancel();
        if parts.next().is_some() { out.write_str("install.dunit: unexpected argument\n"); return; }
        let Some(device)=find_block_device(device_name) else {out.write_str("install.dunit: device not found\n");return;};
        match safe::preview_whole(device) {
            Ok(plan)=>{
                out.write_str("WARNING: ALL partitions and files on ");out.write_str(device_name);out.write_str(" will be lost.\n");
                out.write_str("Disk sectors=");write_u64(out,plan.blocks);out.write_str("\nDUNIT-SYSTEM first-LBA=");
                write_u64(out,plan.root_start);out.write_str(" sectors=");write_u64(out,plan.root_blocks);
                if let Some((start,blocks))=plan.data {
                    out.write_str("\nProtected UEFI install: DUNIT-DATA first-LBA=");write_u64(out,start);
                    out.write_str(" sectors=");write_u64(out,blocks);
                }
                out.write_str("\nThis preview made no writes. To confirm this exact plan: install.dunit ");
                out.write_str(device_name);out.write_str(" --apply-whole --yes\n");
            }
            Err(error)=>{out.write_str("install.dunit: ");out.write_str(error.as_str());out.write_str("\n");}
        }
        return;
    }
    if option == Some("--apply-whole") {
        if parts.next()!=Some("--yes")||parts.next().is_some(){out.write_str("install.dunit: whole-disk installation requires explicit --yes after preview\n");return;}
        let Some(device)=find_block_device(device_name) else {safe::cancel();out.write_str("install.dunit: device not found\n");return;};
        let Some(mut vfs)=vfs::get_vfs() else {safe::cancel();out.write_str("install.dunit: VFS not initialized\n");return;};
        match safe::apply_whole(device,&mut vfs){
            Ok(false)=>out.write_str("Dunit OS installed successfully (whole disk)\nPersistent filesystem mounted at /persist\n"),
            Ok(true)=>out.write_str("Dunit OS protected session installed successfully (whole disk, UEFI)\nReboot from the new DUNIT-ESP; no live mount.\n"),
            Err(error)=>{out.write_str("install.dunit: ");out.write_str(error.as_str());out.write_str("\n");}
        }
        return;
    }
    if matches!(option, Some("--plan-partition" | "--plan-free")) {
        safe::cancel();
        let request = match option {
            Some("--plan-partition") => {
                let Some(index) = parts.next().and_then(parse_u64).and_then(|n| u32::try_from(n).ok()) else {
                    out.write_str("install.dunit: partition index required\n"); return;
                };
                if parts.next().is_some() { out.write_str("install.dunit: unexpected argument\n"); return; }
                safe::Request::Partition(index)
            }
            _ => {
                let Some(mib) = parts.next().and_then(parse_u64) else {
                    out.write_str("install.dunit: size in MiB required\n"); return;
                };
                let start = match parts.next() {
                    Some(text) => match parse_u64(text) {
                        Some(n) => Some(n),
                        None => { out.write_str("install.dunit: invalid start LBA\n"); return; }
                    },
                    None => None,
                };
                if parts.next().is_some() { out.write_str("install.dunit: unexpected argument\n"); return; }
                safe::Request::Free { mib, start }
            }
        };
        let Some(device) = find_block_device(device_name) else {
            out.write_str("install.dunit: device not found\n"); return;
        };
        match safe::preview(device, request) {
            Ok(plan) => {
                out.write_str("[INSTALL-PRESERVE] UEFI-only plan, disk ");
                out.write_str(device_name);
                out.write_str(" GUID=");
                for byte in plan.disk_guid { write_hex_digits(out, byte as u64, 2); }
                out.write_str("\nAuthorized extent first-LBA=");
                write_u64(out, plan.authorized_region.start);
                out.write_str(" last-LBA=");
                write_u64(out, plan.authorized_region.end - 1);
                out.write_str("\n");
                if let Some(old) = plan.replaced {
                    out.write_str("WARNING: all contents of selected partition ");
                    write_u64(out, u64::from(old.index));
                    out.write_str(" GUID=");
                    for byte in old.guid { write_hex_digits(out, byte as u64, 2); }
                    out.write_str(" will be lost.\n");
                } else {
                    out.write_str("Only previously unallocated disk space will be used.\n");
                }
                for entry in plan.entries() {
                    out.write_str(match entry.role {
                        crate::storage::preserve_plan::Role::Esp => "DUNIT-ESP",
                        crate::storage::preserve_plan::Role::System => "DUNIT-SYSTEM",
                        crate::storage::preserve_plan::Role::Data => "DUNIT-DATA",
                    });
                    out.write_str(" slot=");
                    write_u64(out, u64::from(entry.index));
                    out.write_str(" first-LBA=");
                    write_u64(out, entry.range.start);
                    out.write_str(" last-LBA=");
                    write_u64(out, entry.range.end - 1);
                    out.write_str(" new GUID=");
                    for byte in entry.guid { write_hex_digits(out, byte as u64, 2); }
                    out.write_str("\n");
                }
                if let Some(prefix) = plan.unused_prefix {
                    out.write_str("Unused alignment prefix sectors=");
                    write_u64(out, prefix.end - prefix.start);
                    out.write_str("\n");
                }
                out.write_str("Existing ESP and all neighboring partitions will be preserved.\n");
                out.write_str("This preview made no writes. To confirm this exact plan: install.dunit ");
                out.write_str(device_name);
                out.write_str(" --apply-plan --yes\n");
            }
            Err(error) => {
                out.write_str("install.dunit: "); out.write_str(error.as_str()); out.write_str("\n");
            }
        }
        return;
    }
    if option == Some("--apply-plan") {
        if parts.next() != Some("--yes") || parts.next().is_some() {
            out.write_str("install.dunit: preserving installation requires explicit --yes after preview\n");
            return;
        }
        let Some(device) = find_block_device(device_name) else {
            safe::cancel(); out.write_str("install.dunit: device not found\n"); return;
        };
        let Some(mut vfs) = vfs::get_vfs() else {
            safe::cancel(); out.write_str("install.dunit: VFS not initialized\n"); return;
        };
        match safe::apply(device, &mut vfs) {
            Ok(true) => {
                out.write_str("Dunit OS protected session installed successfully (preserving mode, UEFI)\n");
                out.write_str("Choose the new DUNIT-ESP in the UEFI boot menu; other EFI files were not changed. No live mount.\n");
            }
            Ok(false) => {
                out.write_str("Dunit OS installed successfully (preserving mode, UEFI)\n");
                out.write_str("Persistent filesystem mounted at /persist\n");
                out.write_str("Choose the new DUNIT-ESP in the UEFI boot menu; other EFI files were not changed.\n");
            }
            Err(error) => {
                out.write_str("install.dunit: "); out.write_str(error.as_str()); out.write_str("\n");
            }
        }
        return;
    }
    safe::cancel();
    if option != Some("--yes") || parts.next().is_some() {
        out.write_str("install.dunit: installation requires explicit --yes\n");
        return;
    }
    let Some(device) = find_block_device(device_name) else {
        out.write_str("install.dunit: device not found\n");
        return;
    };
    let Some(mut vfs) = vfs::get_vfs() else {
        out.write_str("install.dunit: VFS not initialized\n");
        return;
    };

    out.write_str("Installing Dunit OS to ");
    out.write_str(device.name);
    if let Ok(mode) = crate::storage::installer::boot_mode(device) {
        out.write_str(" (");
        out.write_str(mode.as_str());
        out.write_str(")");
    }
    out.write_str("...\n");
    match crate::storage::installer::install(device, &mut vfs) {
        Ok(()) => {
            out.write_str("Dunit OS installed successfully\n");
            out.write_str("Persistent filesystem mounted at /persist\n");
        }
        Err(error) => {
            out.write_str("install.dunit: ");
            out.write_str(error.as_str());
            out.write_str("\n");
        }
    }
}

fn parse_u64(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    let mut value = 0u64;
    for byte in text.bytes() {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?;
        value = value.checked_add((byte - b'0') as u64)?;
    }
    Some(value)
}

fn cmd_blkread(out: &mut dyn ShellSink, args: &str) {
    let mut parts = args.split_whitespace();
    let Some(device) = parts.next() else {
        out.write_str("blkread: missing device\n");
        return;
    };
    let Some(lba_text) = parts.next() else {
        out.write_str("blkread: missing lba\n");
        return;
    };
    let Some(lba) = parse_u64(lba_text) else {
        out.write_str("blkread: invalid lba\n");
        return;
    };

    let Some(info) = find_block_device(device) else {
        out.write_str("blkread: device not found\n");
        return;
    };
    let mut block = alloc::vec![0u8; info.block_size];
    match drivers::block::read_block(device, lba, &mut block) {
        Ok(bytes) => {
            out.write_str(device);
            out.write_str(" lba=");
            write_u64(out, lba);
            out.write_str(" bytes=");
            write_usize(out, bytes);
            out.write_str("\n");
            hex_dump(out, &block[..bytes.min(block.len()).min(64)]);
        }
        Err(error) => {
            out.write_str("blkread: ");
            out.write_str(match error {
                drivers::block::BlockError::NotFound => "device not found",
                drivers::block::BlockError::OutOfRange => "lba out of range",
                drivers::block::BlockError::BufferTooSmall => "buffer too small",
                drivers::block::BlockError::Io => "I/O error",
            });
            out.write_str("\n");
        }
    }
}

fn cmd_blkwrite(out: &mut dyn ShellSink, args: &str) {
    let mut parts = args.split_whitespace();
    let Some(device) = parts.next() else {
        out.write_str("blkwrite: missing device\n");
        return;
    };
    let Some(lba_text) = parts.next() else {
        out.write_str("blkwrite: missing lba\n");
        return;
    };
    let Some(lba) = parse_u64(lba_text) else {
        out.write_str("blkwrite: invalid lba\n");
        return;
    };

    let Some(info) = find_block_device(device) else {
        out.write_str("blkwrite: device not found\n");
        return;
    };
    let mut block = alloc::vec![0u8; info.block_size];
    let message = b"DUNIT-BLOCK-STORAGE-V1";
    block[..message.len()].copy_from_slice(message);
    let mut value = lba;
    let mut offset = 32usize;
    if value == 0 {
        block[offset] = b'0';
    } else {
        let mut digits = [0u8; 20];
        let mut index = digits.len();
        while value > 0 {
            index -= 1;
            digits[index] = b'0' + (value % 10) as u8;
            value /= 10;
        }
        for byte in &digits[index..] {
            block[offset] = *byte;
            offset += 1;
        }
    }

    match drivers::block::write_block(device, lba, &block) {
        Ok(bytes) => {
            out.write_str(device);
            out.write_str(" lba=");
            write_u64(out, lba);
            out.write_str(" written=");
            write_usize(out, bytes);
            out.write_str("\n");
        }
        Err(error) => {
            out.write_str("blkwrite: ");
            out.write_str(match error {
                drivers::block::BlockError::NotFound => "device not found",
                drivers::block::BlockError::OutOfRange => "lba out of range",
                drivers::block::BlockError::BufferTooSmall => "buffer too small",
                drivers::block::BlockError::Io => "I/O error",
            });
            out.write_str("\n");
        }
    }
}

fn hex_dump(out: &mut dyn ShellSink, data: &[u8]) {
    let mut offset = 0usize;
    while offset < data.len() {
        write_hex_digits(out, offset as u64, 4);
        out.write_str(": ");

        let mut index = 0usize;
        while index < 16 && offset + index < data.len() {
            write_hex_digits(out, data[offset + index] as u64, 2);
            out.write_str(" ");
            index += 1;
        }

        out.write_str(" ");
        index = 0;
        while index < 16 && offset + index < data.len() {
            let byte = data[offset + index];
            if byte.is_ascii_graphic() || byte == b' ' {
                let ch = [byte];
                if let Ok(text) = core::str::from_utf8(&ch) {
                    out.write_str(text);
                }
            } else {
                out.write_str(".");
            }
            index += 1;
        }

        out.write_str("\n");
        offset += 16;
    }
}

fn write_process_state(out: &mut dyn ShellSink, state: process::ProcessState) {
    out.write_str(match state {
        process::ProcessState::Prepared => "Prepared",
        process::ProcessState::Ready => "Ready",
        process::ProcessState::Running => "Running",
        process::ProcessState::Blocked => "Blocked",
        process::ProcessState::Dead => "Dead",
        process::ProcessState::Reaped => "Reaped",
    });
}

fn write_process_status(out: &mut dyn ShellSink, status: Option<process::ProcessExitStatus>) {
    match status {
        Some(process::ProcessExitStatus::Exited(code)) => {
            out.write_str("Exited(");
            write_i32(out, code);
            out.write_str(")");
        }
        Some(process::ProcessExitStatus::Fault(fault)) => {
            out.write_str("Fault(");
            out.write_str(fault.reason());
            out.write_str(")");
        }
        None => out.write_str("-"),
    }
}

fn cmd_ps(out: &mut dyn ShellSink, aux: bool) {
    let mut records = Vec::new();
    process::snapshot_processes(&mut records);

    if aux {
        out.write_str("PID  PPID  STATE     RUN WAIT STATUS      COMMAND\n");
    } else {
        out.write_str("PID  PPID  STATE     COMMAND\n");
    }

    for record in records.iter() {
        write_u64(out, record.pid.0);
        out.write_str("  ");
        match record.parent {
            Some(parent) => write_u64(out, parent.0),
            None => out.write_str("-"),
        }
        out.write_str("  ");
        write_process_state(out, record.state);
        if aux {
            out.write_str("  ");
            out.write_str(if record.has_run { "yes" } else { "no" });
            out.write_str("  ");
            out.write_str(if record.waitable { "yes" } else { "no" });
            out.write_str("  ");
            write_process_status(out, record.status);
        }
        out.write_str("  ");
        out.write_str(&record.path);
        out.write_str("\n");
    }
}

fn cmd_uptime(out: &mut dyn ShellSink) {
    let ticks = crate::interrupts::timer_ticks();
    let hz = crate::clock::TICKS_PER_SECOND;
    let total_secs = ticks / hz;
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;

    out.write_str("up ");
    write_u64(out, hours);
    out.write_str("h ");
    write_u64(out, minutes);
    out.write_str("m ");
    write_u64(out, seconds);
    out.write_str("s (");
    write_u64(out, ticks);
    out.write_str(" ticks @ ");
    write_u64(out, hz);
    out.write_str(" Hz)\n");
}

fn cmd_free(out: &mut dyn ShellSink) {
    if let Some(pmm) = memory::pmm::get_pmm() {
        let total_kib = pmm.total_memory() / 1024;
        let free_kib = pmm.available_memory() / 1024;
        let used_kib = total_kib.saturating_sub(free_kib);
        out.write_str("              total        used        free\n");
        out.write_str("PMM KiB:      ");
        write_usize(out, total_kib);
        out.write_str("        ");
        write_usize(out, used_kib);
        out.write_str("        ");
        write_usize(out, free_kib);
        out.write_str("\n");
        out.write_str("Heap: allocator stats unavailable\n");
        out.write_str("Swap: unavailable\n");
    } else {
        out.write_str("free: PMM unavailable\n");
    }
}

// ---------------------------------------------------------------------------
// Filesystem commands
// ---------------------------------------------------------------------------

fn write_file(out: &mut dyn ShellSink, cwd: &str, path: &str, text: &str, append: bool) {
    if path.is_empty() {
        out.write_str("echo: missing output file\n");
        return;
    }

    let Some(mut vfs) = vfs::get_vfs() else {
        out.write_str("echo: VFS not initialized\n");
        return;
    };

    match vfs.stat_at(cwd, path) {
        Ok(stat) if stat.file_type == FileType::Directory => {
            out.write_str("echo: is a directory\n");
            return;
        }
        Ok(_) => {}
        Err(VfsError::NotFound) => {
            if let Err(error) = vfs.create_at(cwd, path) {
                write_vfs_error(out, "echo", error);
                return;
            }
        }
        Err(error) => {
            write_vfs_error(out, "echo", error);
            return;
        }
    }

    if !append {
        if let Err(error) = vfs.truncate_at(cwd, path) {
            write_vfs_error(out, "echo", error);
            return;
        }
    }

    let flags = if append {
        OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::APPEND.bits())
    } else {
        OpenFlags::WRITE
    };

    match vfs.open_at(cwd, path, flags) {
        Ok(fd) => {
            let mut data = Vec::new();
            data.extend_from_slice(text.as_bytes());
            data.push(b'\n');
            if let Err(error) = vfs.write(fd, &data) {
                write_vfs_error(out, "echo", error);
            }
            let _ = vfs.close(fd);
        }
        Err(error) => write_vfs_error(out, "echo", error),
    }
}

fn tree_path(out: &mut dyn ShellSink, vfs: &mut vfs::VirtualFileSystem, path: &str, depth: usize) {
    if depth > 16 {
        return;
    }

    match vfs.readdir_at("/", path) {
        Ok(entries) => {
            for entry in entries {
                for _ in 0..depth {
                    out.write_str("  ");
                }
                out.write_str(entry.name());
                if entry.file_type == FileType::Directory {
                    out.write_str("/");
                }
                out.write_str("\n");

                if entry.file_type == FileType::Directory {
                    let mut child_path = String::from(path);
                    if !child_path.ends_with('/') {
                        child_path.push('/');
                    }
                    child_path.push_str(entry.name());
                    tree_path(out, vfs, &child_path, depth + 1);
                }
            }
        }
        Err(error) => write_vfs_error(out, "tree", error),
    }
}

/// Handle a filesystem command. Returns true if `trimmed` matched one.
fn handle_fs_command(out: &mut dyn ShellSink, cwd: &mut String, trimmed: &str) -> bool {
    if trimmed == "pwd" {
        out.write_str(cwd);
        out.write_str("\n");
        return true;
    }

    if trimmed == "ls" || trimmed.starts_with("ls ") {
        let path = trimmed.strip_prefix("ls").unwrap_or("").trim();
        let path = if path.is_empty() { "." } else { path };
        if let Some(mut vfs) = vfs::get_vfs() {
            match vfs.readdir_at(cwd, path) {
                Ok(entries) => {
                    for (idx, entry) in entries.iter().enumerate() {
                        if idx > 0 {
                            out.write_str("  ");
                        }
                        out.write_str(entry.name());
                    }
                    out.write_str("\n");
                }
                Err(error) => write_vfs_error(out, "ls", error),
            }
        } else {
            out.write_str("ls: VFS not initialized\n");
        }
        return true;
    }

    if trimmed == "cd" || trimmed.starts_with("cd ") {
        let path = trimmed.strip_prefix("cd").unwrap_or("").trim();
        let path = if path.is_empty() { "/" } else { path };
        if let Some(mut vfs) = vfs::get_vfs() {
            match vfs.stat_at(cwd, path) {
                Ok(stat) if stat.file_type == FileType::Directory => {
                    match vfs.normalize_at(cwd, path) {
                        Ok(new_cwd) => *cwd = new_cwd,
                        Err(error) => write_vfs_error(out, "cd", error),
                    }
                }
                Ok(_) => out.write_str("cd: not a directory\n"),
                Err(error) => write_vfs_error(out, "cd", error),
            }
        } else {
            out.write_str("cd: VFS not initialized\n");
        }
        return true;
    }

    if trimmed.starts_with("mkdir ") {
        let path = trimmed[6..].trim();
        if path.is_empty() {
            out.write_str("mkdir: missing operand\n");
        } else if let Some(mut vfs) = vfs::get_vfs() {
            if let Err(error) = vfs.mkdir_at(cwd, path) {
                write_vfs_error(out, "mkdir", error);
            }
        } else {
            out.write_str("mkdir: VFS not initialized\n");
        }
        return true;
    }

    if trimmed.starts_with("touch ") {
        let path = trimmed[6..].trim();
        if path.is_empty() {
            out.write_str("touch: missing operand\n");
        } else if let Some(mut vfs) = vfs::get_vfs() {
            match vfs.stat_at(cwd, path) {
                Ok(stat) if stat.file_type == FileType::File => {}
                Ok(_) => out.write_str("touch: not a file\n"),
                Err(VfsError::NotFound) => {
                    if let Err(error) = vfs.create_at(cwd, path) {
                        write_vfs_error(out, "touch", error);
                    }
                }
                Err(error) => write_vfs_error(out, "touch", error),
            }
        } else {
            out.write_str("touch: VFS not initialized\n");
        }
        return true;
    }

    if trimmed.starts_with("cat ") {
        let path = trimmed[4..].trim();
        if path.is_empty() {
            out.write_str("cat: missing operand\n");
        } else if let Some(mut vfs) = vfs::get_vfs() {
            match vfs.open_at(cwd, path, OpenFlags::READ) {
                Ok(fd) => {
                    let mut buf = [0u8; 512];
                    loop {
                        match vfs.read(fd, &mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                let text = core::str::from_utf8(&buf[..n]).unwrap_or("<binary>");
                                out.write_str(text);
                                if n < buf.len() {
                                    break;
                                }
                            }
                            Err(error) => {
                                write_vfs_error(out, "cat", error);
                                break;
                            }
                        }
                    }
                    let _ = vfs.close(fd);
                    out.write_str("\n");
                }
                Err(error) => write_vfs_error(out, "cat", error),
            }
        } else {
            out.write_str("cat: VFS not initialized\n");
        }
        return true;
    }

    if trimmed.starts_with("rm ") {
        let path = trimmed[3..].trim();
        if path.is_empty() {
            out.write_str("rm: missing operand\n");
        } else if let Some(mut vfs) = vfs::get_vfs() {
            if let Err(error) = vfs.remove_at(cwd, path) {
                write_vfs_error(out, "rm", error);
            }
        } else {
            out.write_str("rm: VFS not initialized\n");
        }
        return true;
    }

    if trimmed == "tree" || trimmed.starts_with("tree ") {
        let path = trimmed.strip_prefix("tree").unwrap_or("").trim();
        let path = if path.is_empty() { "." } else { path };
        if let Some(mut vfs) = vfs::get_vfs() {
            match vfs.normalize_at(cwd, path) {
                Ok(root) => {
                    out.write_str(&root);
                    out.write_str("\n");
                    tree_path(out, &mut vfs, &root, 1);
                }
                Err(error) => write_vfs_error(out, "tree", error),
            }
        } else {
            out.write_str("tree: VFS not initialized\n");
        }
        return true;
    }

    if trimmed == "echo" || trimmed.starts_with("echo ") {
        let text = trimmed.strip_prefix("echo").unwrap_or("").trim_start();
        if let Some(idx) = text.find(">>") {
            let value = text[..idx].trim_end();
            let path = text[idx + 2..].trim();
            write_file(out, cwd, path, value, true);
            return true;
        }
        if let Some(idx) = text.find('>') {
            let value = text[..idx].trim_end();
            let path = text[idx + 1..].trim();
            write_file(out, cwd, path, value, false);
            return true;
        }
        out.write_str(text);
        out.write_str("\n");
        return true;
    }

    false
}

fn cmd_help(out: &mut dyn ShellSink) {
    out.write_str("Available commands:\n");
    out.write_str("  help       - Show this help\n");
    out.write_str("  ls         - List files\n");
    out.write_str("  pwd        - Print working directory\n");
    out.write_str("  cd         - Change directory\n");
    out.write_str("  mkdir      - Create directory\n");
    out.write_str("  touch      - Create file\n");
    out.write_str("  cat        - Display file contents\n");
    out.write_str("  echo       - Print text (supports > and >>)\n");
    out.write_str("  rm         - Remove file\n");
    out.write_str("  tree       - Show directory tree\n");
    out.write_str("  clear      - Clear the screen\n");
    out.write_str("  exec <path> - Run a program by absolute path or ./relative-path\n");
    out.write_str("  devs       - Show registered devices\n");
    out.write_str("  blk        - Show block devices\n");
    out.write_str("  lsblk      - Show disks and GPT partitions\n");
    out.write_str("  blkread    - Read a block device sector\n");
    out.write_str("  blkwrite   - Write a test pattern to a block sector\n");
    out.write_str("  ahci       - Show SATA/AHCI driver status\n");
    out.write_str("  mkfs.dunit - Format a GPT partition as DunitFS\n");
    out.write_str("  mount.dunit- Mount DunitFS at /persist\n");
    out.write_str("  install.dunit - Whole disk or preview UEFI preserving partition/free-space install\n");
    out.write_str("  lspci      - Show PCI devices\n");
    out.write_str("  wifi-report - Read-only wireless PCI inventory (no scan or connection)\n");
    out.write_str("  usb        - Show USB/xHCI driver status\n");
    out.write_str("  touchpad   - Show I2C-HID status (poll to sample reports)\n");
    out.write_str("  audio      - Show HDA status, play a test tone or play a PCM file\n");
    out.write_str("  ps         - Show process table records\n");
    out.write_str("  ps aux     - Show detailed process table records\n");
    out.write_str("  uname      - System name (uname -a for details)\n");
    out.write_str("  date       - RTC status\n");
    out.write_str("  whoami     - Current user\n");
    out.write_str("  uptime     - Uptime status\n");
    out.write_str("  free       - Memory status\n");
    out.write_str("  top        - Scheduler status\n");
    out.write_str("  exit       - Exit the terminal\n");
    out.write_str("  reboot     - Restart the machine\n");
    out.write_str("  poweroff   - Power the machine off\n");
}

/// Gated dispatcher for the PRIVILEGED hardware/block/fs-admin diagnostics that
/// a userspace shell can't run itself (no PCI/AHCI/block access in userspace,
/// §10). ONLY the whitelisted verbs are accepted; anything else returns `false`
/// so the `terminal_diag` syscall rejects it — this is never a general
/// kernel-shell backdoor. Reuses the exact `cmd_*` formatters the kernel
/// terminal uses, so `dsh` and the kernel terminal render identical output.
pub fn run_terminal_diag(out: &mut dyn ShellSink, line: &str) -> bool {
    let trimmed = line.trim();
    let (cmd, rest) = match trimmed.find(char::is_whitespace) {
        Some(i) => (&trimmed[..i], trimmed[i..].trim_start()),
        None => (trimmed, ""),
    };
    if block_raw_disk_access(out, cmd) {
        return true;
    }
    match cmd {
        "lspci" => cmd_lspci(out),
        "wifi-report" if rest.is_empty() => cmd_wifi_report(out),
        "usb" => cmd_usb(out),
        "usb poll" | "usb test" => cmd_usb_poll(out),
        "touchpad" | "i2c" if rest.is_empty() => cmd_touchpad(out),
        // The PTY terminal waits between read-only snapshots in userspace.
        "touchpad" | "i2c" if rest == "snapshot" => cmd_touchpad_snapshot(out),
        "devs" => cmd_devs(out),
        "blk" => cmd_blk(out),
        "lsblk" => cmd_lsblk(out),
        "installer.status" if rest.is_empty() => {
            if crate::hal::installed_root_mode() == crate::hal::InstalledRootMode::Default
                && crate::storage::installer::payload_size() != 0
            { out.write_str("DUNIT-LIVE-INSTALLER-1 available\n"); }
            else { out.write_str("DUNIT-LIVE-INSTALLER-1 unavailable\n"); }
        },
        "ahci" => cmd_ahci(out),
        "audio" => audio::run(out, rest),
        "blkread" => cmd_blkread(out, rest),
        "blkwrite" => cmd_blkwrite(out, rest),
        "mkfs.dunit" => cmd_mkfs_dunit(out, rest),
        "mount.dunit" => cmd_mount_dunit(out, rest),
        "install.dunit" => cmd_install_dunit(out, rest),
        _ => return false,
    }
    true
}

fn is_storage_admin(command: &str) -> bool {
    matches!(command, "blkwrite" | "mkfs.dunit" | "mount.dunit" | "install.dunit")
}

fn is_raw_disk_command(command: &str) -> bool {
    command == "blkread" || is_storage_admin(command)
}

pub(crate) fn terminal_diag_is_raw_disk(line: &str) -> bool {
    is_raw_disk_command(line.split_whitespace().next().unwrap_or(""))
}

fn block_raw_disk_access(out: &mut dyn ShellSink, command: &str) -> bool {
    if is_raw_disk_command(command)
        && crate::hal::installed_root_mode() != crate::hal::InstalledRootMode::Default
    {
        out.write_str("Raw disk access requires a Live or default terminal\n");
        return true;
    }
    false
}

/// Terminal diagnostics that write to devices require system-control authority.
pub fn terminal_diag_is_mutating(line: &str) -> bool {
    let mut tokens = line.split_whitespace();
    let cmd = tokens.next().unwrap_or("");
    is_storage_admin(cmd) || (cmd == "audio" && matches!(tokens.next(), Some("test" | "play")))
}

/// Dispatch the kernel terminal's built-ins. The caller owns `cwd`; only
/// `exec` requests a program launch, with a path supplied by the caller.
pub fn run_command(out: &mut dyn ShellSink, cwd: &mut String, line: &str) -> ShellOutcome {
    let trimmed = line.trim();

    if trimmed.is_empty() || block_raw_disk_access(out, trimmed.split_whitespace().next().unwrap_or("")) {
        return ShellOutcome::Handled;
    }

    if trimmed == "clear" {
        return ShellOutcome::Clear;
    }

    if trimmed == "exit" {
        return ShellOutcome::Exit;
    }

    if trimmed == "exec" || trimmed.starts_with("exec ") {
        let args = trimmed.strip_prefix("exec").unwrap_or("").trim();
        return ShellOutcome::Exec(String::from(args));
    }

    if handle_fs_command(out, cwd, trimmed) {
        return ShellOutcome::Handled;
    }

    if trimmed.split_whitespace().next() == Some("audio") {
        run_terminal_diag(out, trimmed);
        return ShellOutcome::Handled;
    }

    match trimmed {
        "help" => cmd_help(out),
        "uname" => out.write_str("uname: system identity interface is not configured\n"),
        "uname -a" => out.write_str("uname: system identity interface is not configured\n"),
        "date" => out.write_str("date: RTC unavailable\n"),
        "whoami" => out.write_str("root (kernel terminal)\n"),
        "uptime" => cmd_uptime(out),
        "free" => cmd_free(out),
        "ps" => cmd_ps(out, false),
        "ps aux" => cmd_ps(out, true),
        "lspci" => cmd_lspci(out),
        "wifi-report" => cmd_wifi_report(out),
        _ if trimmed.split_whitespace().next() == Some("wifi-report") => out.write_str("Usage: wifi-report\n"),
        "devs" => cmd_devs(out),
        "blk" => cmd_blk(out),
        "lsblk" => cmd_lsblk(out),
        "ahci" => cmd_ahci(out),
        "mkfs.dunit" => cmd_mkfs_dunit(out, ""),
        _ if trimmed.starts_with("mkfs.dunit ") => {
            cmd_mkfs_dunit(out, &trimmed["mkfs.dunit ".len()..])
        }
        "mount.dunit" => cmd_mount_dunit(out, ""),
        _ if trimmed.starts_with("mount.dunit ") => {
            cmd_mount_dunit(out, &trimmed["mount.dunit ".len()..])
        }
        "install.dunit" => cmd_install_dunit(out, ""),
        _ if trimmed.starts_with("install.dunit ") => {
            cmd_install_dunit(out, &trimmed["install.dunit ".len()..])
        }
        "usb" => cmd_usb(out),
        "usb poll" | "usb test" => cmd_usb_poll(out),
        "touchpad" | "i2c" => cmd_touchpad(out),
        "touchpad poll" | "touchpad test" | "i2c poll" | "i2c test" => cmd_touchpad_poll(out),
        "top" => out.write_str("top unavailable: scheduler not active\n"),
        "poweroff" | "shutdown" | "halt" => {
            out.write_str("Powering off...\n");
            crate::power::poweroff();
            out.write_str("poweroff failed: no supported power-off mechanism on this platform\n");
        }
        "reboot" | "restart" => {
            out.write_str("Rebooting...\n");
            crate::power::reboot();
            out.write_str("reboot failed: no supported reset mechanism on this platform\n");
        }
        "blkread" => cmd_blkread(out, ""),
        _ if trimmed.starts_with("blkread ") => cmd_blkread(out, &trimmed["blkread ".len()..]),
        "blkwrite" => cmd_blkwrite(out, ""),
        _ if trimmed.starts_with("blkwrite ") => cmd_blkwrite(out, &trimmed["blkwrite ".len()..]),
        _ => return ShellOutcome::NotFound,
    }

    ShellOutcome::Handled
}
