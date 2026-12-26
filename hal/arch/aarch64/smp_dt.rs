//! Bounded firmware CPU topology and PSCI 0.2+ discovery. This does not
//! allocate scheduler slots or infer that any secondary is already online.
use fdt::node::FdtNode;

pub(super) const MAX_CPUS: usize = 8;
pub(super) const AFFINITY_MASK: u64 = 0x0000_00ff_00ff_ffff;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Conduit {
    Hvc,
    Smc,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    InvalidFdt,
    MissingCpus,
    InvalidCpu,
    DuplicateCpu,
    TooManyCpus,
    BootCpuAbsent,
    UnsupportedEnableMethod,
    MissingPsci,
    InvalidPsci,
}
#[derive(Clone, Copy)]
pub(super) struct Topology {
    ids: [u64; MAX_CPUS],
    count: usize,
    pub(super) boot: u64,
    pub(super) conduit: Option<Conduit>,
}
impl Topology {
    pub(super) fn count(self) -> usize {
        self.count
    }
    pub(super) fn ids(&self) -> &[u64] {
        &self.ids[..self.count]
    }
    #[cfg(feature = "arm-secondary-probe")]
    pub(super) fn secondaries(self) -> impl Iterator<Item = u64> {
        self.ids
            .into_iter()
            .take(self.count)
            .filter(move |id| *id != self.boot)
    }
}
fn enabled(node: FdtNode<'_, '_>) -> bool {
    node.property("status")
        .is_none_or(|s| matches!(s.value, b"okay\0" | b"ok\0"))
}
fn cell(node: FdtNode<'_, '_>, name: &str) -> Option<u32> {
    Some(u32::from_be_bytes(
        node.property(name)?.value.try_into().ok()?,
    ))
}
fn decode_affinity(raw: &[u8], cells: u32) -> Option<u64> {
    let id = match cells {
        1 => u32::from_be_bytes(raw.try_into().ok()?) as u64,
        2 => u64::from_be_bytes(raw.try_into().ok()?),
        _ => return None,
    };
    (id & !AFFINITY_MASK == 0).then_some(id)
}
fn conduit(node: FdtNode<'_, '_>) -> Option<Conduit> {
    let compat = node.property("compatible")?.value;
    if !compat.ends_with(&[0])
        || !compat
            .split(|b| *b == 0)
            .any(|s| s == b"arm,psci-0.2" || s == b"arm,psci-1.0")
    {
        return None;
    }
    match node.property("method")?.value {
        b"hvc\0" => Some(Conduit::Hvc),
        b"smc\0" => Some(Conduit::Smc),
        _ => None,
    }
}

/// The early caller has already checked the complete FDT extent and strict
/// FDT structure. Only direct /cpus CPU entries and a root PSCI node qualify.
pub(super) fn discover(blob: &[u8], boot_mpidr: u64) -> Result<Topology, Error> {
    let fdt = fdt::Fdt::new(blob).map_err(|_| Error::InvalidFdt)?;
    let root = fdt.find_node("/").ok_or(Error::InvalidFdt)?;
    let mut cpus = None;
    let mut psci = None;
    for child in root.children() {
        if !enabled(child) {
            continue;
        }
        if child.name == "cpus" {
            if cpus.replace(child).is_some() {
                return Err(Error::MissingCpus);
            }
        } else if child.name == "psci" {
            if psci.replace(child).is_some() {
                return Err(Error::InvalidPsci);
            }
        }
    }
    let cpus = cpus.ok_or(Error::MissingCpus)?;
    let cells = cell(cpus, "#address-cells")
        .filter(|n| matches!(n, 1 | 2))
        .ok_or(Error::InvalidCpu)?;
    if cell(cpus, "#size-cells") != Some(0) {
        return Err(Error::InvalidCpu);
    }
    let boot = boot_mpidr & AFFINITY_MASK;
    let mut ids = [0; MAX_CPUS];
    let mut count = 0;
    for node in cpus.children() {
        if !enabled(node) {
            continue;
        }
        let cpu_type = node
            .property("device_type")
            .is_some_and(|p| p.value == b"cpu\0");
        if !node.name.starts_with("cpu@") {
            if cpu_type {
                return Err(Error::InvalidCpu);
            }
            continue;
        }
        if !cpu_type {
            return Err(Error::InvalidCpu);
        }
        let id = decode_affinity(node.property("reg").ok_or(Error::InvalidCpu)?.value, cells)
            .ok_or(Error::InvalidCpu)?;
        if ids[..count].contains(&id) {
            return Err(Error::DuplicateCpu);
        }
        if count == MAX_CPUS {
            return Err(Error::TooManyCpus);
        }
        if id != boot
            && node
                .property("enable-method")
                .is_none_or(|p| p.value != b"psci\0")
        {
            return Err(Error::UnsupportedEnableMethod);
        }
        ids[count] = id;
        count += 1;
    }
    if !ids[..count].contains(&boot) {
        return Err(Error::BootCpuAbsent);
    }
    let conduit = match psci {
        Some(node) => Some(conduit(node).ok_or(Error::InvalidPsci)?),
        None if count == 1 => None,
        None => return Err(Error::MissingPsci),
    };
    Ok(Topology {
        ids,
        count,
        boot,
        conduit,
    })
}

/// CPU_ON is asynchronous. A stale OFF immediately after acceptance is
/// not evidence that the submitted physical context may be recycled.
#[cfg(any(test, feature = "arm-secondary-probe"))]
#[derive(Default)]
pub(super) struct PowerTransition {
    pub(super) observed_up: bool,
}
#[cfg(any(test, feature = "arm-secondary-probe"))]
impl PowerTransition {
    pub(super) fn observe(&mut self, state: i32) -> Result<bool, ()> {
        match state {
            0 | 2 => {
                self.observed_up = true;
                Ok(false)
            }
            1 => Ok(self.observed_up),
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Clone, Copy)]
    struct Cpu {
        id: u64,
        enable: &'static [u8],
        disabled: bool,
        cpu_type: bool,
    }
    fn cpu(id: u64) -> Cpu {
        Cpu {
            id,
            enable: b"psci\0",
            disabled: false,
            cpu_type: true,
        }
    }
    fn be(v: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn align(out: &mut Vec<u8>) {
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    fn node(name: &str, out: &mut Vec<u8>) {
        be(1, out);
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        align(out);
    }
    fn prop(name: &str, value: &[u8], out: &mut Vec<u8>, strings: &mut Vec<u8>) {
        let off = strings.len();
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
        be(3, out);
        be(value.len() as u32, out);
        be(off as u32, out);
        out.extend_from_slice(value);
        align(out);
    }
    fn fdt(cells: u32, cpus: &[Cpu], psci: Option<(&[u8], &[u8])>) -> Vec<u8> {
        let mut st = Vec::new();
        let mut strings = Vec::new();
        node("", &mut st);
        node("cpus", &mut st);
        prop(
            "#address-cells",
            &cells.to_be_bytes(),
            &mut st,
            &mut strings,
        );
        prop("#size-cells", &0u32.to_be_bytes(), &mut st, &mut strings);
        for (i, cpu) in cpus.iter().enumerate() {
            node(&format!("cpu@{i:x}"), &mut st);
            let reg = cpu.id.to_be_bytes();
            prop(
                "reg",
                if cells == 1 { &reg[4..] } else { &reg },
                &mut st,
                &mut strings,
            );
            if cpu.cpu_type {
                prop("device_type", b"cpu\0", &mut st, &mut strings);
            }
            prop("enable-method", cpu.enable, &mut st, &mut strings);
            if cpu.disabled {
                prop("status", b"disabled\0", &mut st, &mut strings);
            }
            be(2, &mut st);
        }
        be(2, &mut st);
        if let Some((method, compat)) = psci {
            node("psci", &mut st);
            prop("method", method, &mut st, &mut strings);
            prop("compatible", compat, &mut st, &mut strings);
            be(2, &mut st);
        }
        be(2, &mut st);
        be(9, &mut st);
        let st_off = 56;
        let strings_off = st_off + st.len();
        let size = strings_off + strings.len();
        let mut b = Vec::new();
        for v in [
            0xd00dfeed,
            size as u32,
            st_off as u32,
            strings_off as u32,
            40,
            17,
            16,
            0,
            strings.len() as u32,
            st.len() as u32,
        ] {
            be(v, &mut b);
        }
        b.extend_from_slice(&[0; 16]);
        b.extend_from_slice(&st);
        b.extend_from_slice(&strings);
        b
    }
    const HVC: Option<(&[u8], &[u8])> = Some((b"hvc\0", b"arm,psci-1.0\0arm,psci-0.2\0"));
    #[test]
    fn actual_decoder_rejects_bad_topology_and_conduit() {
        let mut mixed = [cpu(0), cpu(1), cpu(2), cpu(0)];
        mixed[3].disabled = true;
        let ok = discover(&fdt(1, &mixed, HVC), 1 << 31).unwrap();
        assert_eq!(ok.ids(), &[0, 1, 2]);
        #[cfg(feature = "arm-secondary-probe")]
        assert_eq!(ok.secondaries().collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(ok.conduit, Some(Conduit::Hvc));
        assert_eq!(ok.boot, 0);
        let smc = discover(
            &fdt(
                2,
                &[cpu(0), cpu(0x5_00030201)],
                Some((b"smc\0", b"arm,psci-0.2\0")),
            ),
            0,
        )
        .unwrap();
        assert_eq!(smc.ids(), &[0, 0x5_00030201]);
        assert_eq!(smc.conduit, Some(Conduit::Smc));
        for (blob, want) in [
            (fdt(1, &[cpu(0), cpu(0)], HVC), Error::DuplicateCpu),
            (fdt(1, &[cpu(1)], HVC), Error::BootCpuAbsent),
            (fdt(1, &[cpu(0), cpu(0x1000000)], HVC), Error::InvalidCpu),
            (fdt(1, &[cpu(0), cpu(1)], None), Error::MissingPsci),
            (
                fdt(1, &[cpu(0), cpu(1)], Some((b"bad\0", b"arm,psci-1.0\0"))),
                Error::InvalidPsci,
            ),
            (
                fdt(1, &[cpu(0), cpu(1)], Some((b"hvc\0", b"arm,psci\0"))),
                Error::InvalidPsci,
            ),
        ] {
            assert_eq!(discover(&blob, 0).err(), Some(want));
        }
        let mut bad = cpu(1);
        bad.enable = b"spin-table\0";
        assert_eq!(
            discover(&fdt(1, &[cpu(0), bad], HVC), 0).err(),
            Some(Error::UnsupportedEnableMethod)
        );
        let mut bad = cpu(1);
        bad.cpu_type = false;
        assert_eq!(
            discover(&fdt(1, &[cpu(0), bad], HVC), 0).err(),
            Some(Error::InvalidCpu)
        );
        let many = (0..9).map(cpu).collect::<Vec<_>>();
        assert_eq!(
            discover(&fdt(1, &many, HVC), 0).err(),
            Some(Error::TooManyCpus)
        );
        let up = discover(&fdt(1, &[cpu(0)], None), 0).unwrap();
        assert_eq!(up.count(), 1);
        assert_eq!(up.conduit, None);
    }
    #[test]
    fn stale_off_never_retires_submitted_context() {
        let mut t = PowerTransition::default();
        assert_eq!(t.observe(1), Ok(false));
        assert_eq!(t.observe(1), Ok(false));
        assert_eq!(t.observe(2), Ok(false));
        assert_eq!(t.observe(0), Ok(false));
        assert_eq!(t.observe(1), Ok(true));
        let mut missing = PowerTransition::default();
        assert_eq!(missing.observe(-2), Err(()));
        assert!(!missing.observed_up);
    }
    #[test]
    fn affinity_width_and_reserved_bits() {
        assert_eq!(decode_affinity(&[0, 0, 1, 2], 1), Some(0x102));
        assert_eq!(
            decode_affinity(&[0, 0, 0, 5, 0, 3, 2, 1], 2),
            Some(0x5_00030201)
        );
        assert_eq!(decode_affinity(&[1, 0, 0, 0], 1), None);
        assert_eq!(decode_affinity(&[0, 0, 0, 0, 1, 0, 0, 0], 2), None);
        assert_eq!(decode_affinity(&[0, 0, 0, 1], 2), None);
        assert_eq!(decode_affinity(&[0, 0, 0, 1], 3), None);
    }
}
