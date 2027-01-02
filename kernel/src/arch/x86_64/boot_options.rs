//! Heap-free x86 boot option and module selection policy. Host tests exercise
//! these same functions; no policy is embedded in the machine entry path.
use core::ffi::CStr;

const CMDLINE_LIMIT: usize = 4096;
fn separator(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// The historical HAL recognizes complete space/tab-separated arguments only.
/// A token ending at the 4096-byte bound is not complete unless its separator
/// was actually observed inside the bound.
pub(super) fn cmdline_has_token(line: &[u8], token: &[u8]) -> bool {
    if token.is_empty() {
        return false;
    }
    let prefix = &line[..line.len().min(CMDLINE_LIMIT)];
    let end = prefix.iter().position(|&b| b == 0).unwrap_or(prefix.len());
    let mut i = 0;
    while i < end {
        if separator(prefix[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < end && !separator(prefix[i]) {
            i += 1;
        }
        if &prefix[start..i] == token && (i < end || end < CMDLINE_LIMIT) {
            return true;
        }
    }
    false
}

/// Read no more than the protocol's existing private-option parser bound. A
/// null/empty line is supported, just as in the original C boot adapter.
/// SAFETY: the bootloader owns the readable NUL-terminated command line (or
/// `CMDLINE_LIMIT` bytes if no terminator is present in that prefix).
pub(super) unsafe fn bounded_cmdline<'a>(ptr: *const u8) -> &'a [u8] {
    if ptr.is_null() {
        return &[];
    }
    let mut len = 0;
    while len < CMDLINE_LIMIT && ptr.add(len).read() != 0 {
        len += 1;
    }
    core::slice::from_raw_parts(ptr, len)
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct BootOptions {
    pub installed_root: u8,
    pub network_irq_test: bool,
    pub wifi_gen2_probe: bool,
    pub wifi_gen2_scan: bool,
    pub smp_disabled: bool,
    pub bsp_pit_irq_masked: bool,
}
impl BootOptions {
    pub fn parse(line: &[u8]) -> Self {
        let token = |value: &[u8]| cmdline_has_token(line, value);
        Self {
            installed_root: if token(b"dunit.root=recovery")
                || ((token(b"dunit.root=live-volatile") || token(b"dunit.root=live-terminal"))
                    && [b"dunit.root=dwm-v1".as_slice(), b"dunit.root=session-v1", b"dunit.root=installed"].into_iter().any(token))
                || (token(b"dunit.root=live-terminal") && token(b"dunit.root=live-volatile")) {
                2
            } else if token(b"dunit.root=live-terminal") {
                6
            } else if token(b"dunit.root=live-volatile") {
                5
            } else if token(b"dunit.root=dwm-v1") {
                4
            } else if token(b"dunit.root=session-v1") {
                3
            } else if token(b"dunit.root=installed") {
                1
            } else {
                0
            },
            network_irq_test: token(b"net_irq_test=1"),
            wifi_gen2_probe: token(b"wifi_gen2_probe=1"),
            wifi_gen2_scan: token(b"wifi_gen2_scan=1"),
            smp_disabled: token(b"smp=off"),
            bsp_pit_irq_masked: token(b"bsp_pit_irq=off"),
        }
    }
    /// Immutable snapshot packed into one atomic and published by the BSP.
    pub fn bits(self) -> u32 {
        u32::from(self.installed_root)
            | (u32::from(self.network_irq_test) << 8)
            | (u32::from(self.wifi_gen2_probe) << 9)
            | (u32::from(self.wifi_gen2_scan) << 10)
            | (u32::from(self.smp_disabled) << 11)
            | (u32::from(self.bsp_pit_irq_masked) << 12)
    }
    pub fn from_bits(bits: u32) -> Self {
        Self {
            installed_root: (bits & 0xff) as u8,
            network_irq_test: bits & (1 << 8) != 0,
            wifi_gen2_probe: bits & (1 << 9) != 0,
            wifi_gen2_scan: bits & (1 << 10) != 0,
            smp_disabled: bits & (1 << 11) != 0,
            bsp_pit_irq_masked: bits & (1 << 12) != 0,
        }
    }
    /// Preserve the legacy substring check (it only forces terminal mode,
    /// never grants access to the privileged desktop supervisor).
    pub unsafe fn terminal_mode(self, cmdline: *const u8) -> bool {
        (self.installed_root != 0 && self.installed_root != 5)
            || (!cmdline.is_null()
                && CStr::from_ptr(cmdline.cast())
                    .to_bytes()
                    .windows(b"mode=terminal".len())
                    .any(|window| window == b"mode=terminal"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModuleRole {
    Installer,
    Bios,
    NamedArchive,
    Other,
}
pub(super) fn module_role(path: &[u8]) -> ModuleRole {
    match path
        .rsplit(|&c| c == b'/' || c == b'\\')
        .next()
        .unwrap_or(&[])
    {
        b"installer-esp.img" => ModuleRole::Installer,
        b"installer-bios.bin" => ModuleRole::Bios,
        b"root-archive.bin" | b"initrd.img" => ModuleRole::NamedArchive,
        _ => ModuleRole::Other,
    }
}

/// A named, signature-valid archive wins over any earlier anonymous match.
/// A named but invalid archive is retained for the existing error reporting.
/// The magic probe is lazy: installer payloads and ignored anonymous modules
/// must never be treated as archives or inspected for their signatures.
pub(super) struct ModuleSelection<T> {
    pub installer: Option<T>,
    pub bios: Option<T>,
    pub named_archive: Option<T>,
    pub archive: Option<T>,
}
impl<T: Copy> ModuleSelection<T> {
    pub const fn new() -> Self {
        Self {
            installer: None,
            bios: None,
            named_archive: None,
            archive: None,
        }
    }
    pub fn consider(&mut self, module: T, role: ModuleRole, magic: impl FnOnce() -> bool) {
        match role {
            ModuleRole::Installer => self.installer = Some(module),
            ModuleRole::Bios => self.bios = Some(module),
            ModuleRole::NamedArchive => {
                self.named_archive = Some(module);
                if magic() {
                    self.archive = Some(module);
                }
            }
            ModuleRole::Other => {
                if self.archive.is_none() && magic() {
                    self.archive = Some(module);
                }
            }
        }
    }
    pub fn initrd(&self) -> Option<T> {
        self.archive.or(self.named_archive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_and_bounded() {
        let token = b"net_irq_test=1";
        for valid in [
            b"net_irq_test=1".as_slice(),
            b"mode=terminal net_irq_test=1 other=0",
            b"\t net_irq_test=1\t",
        ] {
            assert!(cmdline_has_token(valid, token));
        }
        for invalid in [
            b"".as_slice(),
            b"no_net_irq_test=1",
            b"net_irq_test=10",
            b"net_irq_test=1suffix",
            b"x=net_irq_test=1",
        ] {
            assert!(!cmdline_has_token(invalid, token));
        }
        let mut line = [b'x'; CMDLINE_LIMIT + 1];
        let start = CMDLINE_LIMIT - token.len();
        line[start - 1] = b' ';
        line[start..CMDLINE_LIMIT].copy_from_slice(token);
        line[CMDLINE_LIMIT] = 0;
        assert!(!cmdline_has_token(&line, token));
        line.copy_within(start - 1..CMDLINE_LIMIT, start - 2);
        line[CMDLINE_LIMIT - 1] = b' ';
        assert!(cmdline_has_token(&line, token));
        unsafe {
            assert!(bounded_cmdline(core::ptr::null()).is_empty());
            assert_eq!(bounded_cmdline(b"a=1\0".as_ptr()), b"a=1");
        }
    }
    #[test]
    fn boot_root_priority_and_force_terminal() {
        let a =
            BootOptions::parse(b"dunit.root=installed dunit.root=dwm-v1 net_irq_test=1 smp=off");
        assert_eq!(a.installed_root, 4);
        assert!(a.smp_disabled && a.network_irq_test);
        assert_eq!(BootOptions::from_bits(a.bits()), a);
        assert_eq!(
            BootOptions::parse(b"dunit.root=recovery dunit.root=dwm-v1").installed_root,
            2
        );
        let live=BootOptions::parse(b"mode=gui dunit.root=live-volatile");
        assert_eq!(live.installed_root,5);assert_eq!(BootOptions::from_bits(live.bits()),live);
        for line in [b"dunit.root=live-volatile dunit.root=installed".as_slice(), b"dunit.root=installed dunit.root=live-volatile",
            b"dunit.root=live-volatile dunit.root=session-v1",b"dunit.root=session-v1 dunit.root=live-volatile",
            b"dunit.root=live-volatile dunit.root=dwm-v1",b"dunit.root=dwm-v1 dunit.root=live-volatile",
            b"dunit.root=live-volatile dunit.root=recovery",b"dunit.root=recovery dunit.root=live-volatile"]{
            assert_eq!(BootOptions::parse(line).installed_root,2);
        }
        unsafe{assert!(!live.terminal_mode(core::ptr::null()));assert!(live.terminal_mode(b"mode=terminal\0".as_ptr()));}
        let terminal = BootOptions::parse(b"dunit.root=live-terminal");
        assert_eq!(terminal.installed_root, 6);
        assert_eq!(BootOptions::from_bits(terminal.bits()), terminal);
        unsafe { assert!(terminal.terminal_mode(core::ptr::null())); }
        for conflict in [b"dunit.root=live-volatile".as_slice(), b"dunit.root=installed",
                         b"dunit.root=dwm-v1", b"dunit.root=session-v1", b"dunit.root=recovery"] {
            let mut line = b"dunit.root=live-terminal ".to_vec();
            line.extend_from_slice(conflict);
            assert_eq!(BootOptions::parse(&line).installed_root, 2);
        }
        let plain = BootOptions::parse(b"dunit.root=installed-extra");
        assert_eq!(plain.installed_root, 0);
        unsafe {
            assert!(a.terminal_mode(core::ptr::null()));
            assert!(plain.terminal_mode(b"xmode=terminal\0".as_ptr()));
            assert!(!plain.terminal_mode(core::ptr::null()));
        }
    }
    #[test]
    fn archive_precedence_and_no_payload_probe() {
        let mut s = ModuleSelection::new();
        s.consider(1, module_role(b"/x/installer-esp.img"), || {
            panic!("ESP probed")
        });
        s.consider(2, module_role(b"\\x\\installer-bios.bin"), || {
            panic!("BIOS probed")
        });
        s.consider(3, module_role(b"/initrd.img"), || false);
        assert_eq!(s.initrd(), Some(3));
        s.consider(4, module_role(b"/renamed"), || true);
        s.consider(5, module_role(b"/other"), || {
            panic!("anonymous probed after match")
        });
        s.consider(6, module_role(b"/root-archive.bin"), || true);
        s.consider(7, module_role(b"/initrd.img"), || false);
        assert_eq!(
            (s.installer, s.bios, s.initrd(), s.named_archive),
            (Some(1), Some(2), Some(6), Some(7))
        );
    }
}
