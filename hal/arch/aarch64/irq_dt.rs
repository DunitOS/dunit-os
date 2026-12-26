//! Strict root-bus GIC and architected timer discovery for the early, single
//! boot CPU. Other buses, interrupt-map translations and multiple GIC
//! redistributor regions must be handled by the later platform device layer.
use crate::boot_frames::PAGE_SIZE;
use fdt::node::FdtNode;

pub(super) const DIST: usize = 0x20000;
pub(super) const LOCAL: usize = 0x21000;
pub(super) const SGI: usize = 0x22000;
pub(super) const DIST_ID: usize = 0x23000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    V2,
    V3,
}

#[derive(Clone, Copy)]
pub(crate) struct Config {
    pub(super) kind: Kind,
    pub(super) timer_intid: u32,
    dist: usize,
    local: usize,
    #[cfg(feature = "arm-secondary-probe")]
    local_size: usize,
    #[cfg(feature = "arm-secondary-probe")]
    redistributor_stride: usize,
}

#[cfg(feature = "arm-secondary-probe")]
#[derive(Clone, Copy)]
pub(crate) struct SecondaryGic {
    pub(crate) kind: u32,
    pub(crate) timer_intid: u32,
    pub(crate) dist: usize,
    #[cfg(feature = "arm-secondary-mmu-probe")]
    pub(crate) dist_va: usize,
    pub(crate) local: usize,
    pub(crate) local_size: usize,
    pub(crate) redistributor_stride: usize,
}

impl Config {
    #[cfg(feature = "arm-secondary-probe")]
    pub(crate) fn secondary_info(self) -> SecondaryGic {
        SecondaryGic { kind: if self.kind==Kind::V2 {2} else {3}, timer_intid:self.timer_intid, dist:self.dist, #[cfg(feature = "arm-secondary-mmu-probe")] dist_va:DIST, local:self.local, local_size:self.local_size, redistributor_stride:self.redistributor_stride }
    }
    /// Exact pages, not an assumed identity mapping or the whole redistributor
    /// region. On GICv3 the first redistributor must later match MPIDR_EL1.
    pub(crate) fn pages(self) -> impl Iterator<Item = (usize, usize)> {
        [
            Some((DIST, self.dist)),
            Some((LOCAL, self.local)),
            (self.kind == Kind::V3).then_some((SGI, self.local + 0x10000)),
            (self.kind == Kind::V3).then_some((DIST_ID, self.dist + 0xf000)),
        ]
        .into_iter()
        .flatten()
    }
}

fn cell(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}
fn prop(node: FdtNode<'_, '_>, name: &str) -> Option<u32> {
    cell(node.property(name)?.value)
}
fn enabled(node: FdtNode<'_, '_>) -> bool {
    node.property("status")
        .is_none_or(|s| s.value == b"okay\0" || s.value == b"ok\0")
}

pub(crate) fn discover(blob: &[u8]) -> Option<Config> {
    let fdt = fdt::Fdt::new(blob).ok()?;
    let root = fdt.find_node("/")?;
    let mut timer = None;
    for child in root.children() {
        if enabled(child)
            && child
                .compatible()
                .is_some_and(|ids| ids.all().any(|id| id == "arm,armv8-timer"))
        {
            if timer.replace(child).is_some() {
                return None;
            }
        }
    }
    let timer = timer?;
    if timer.property("interrupts-extended").is_some() {
        return None;
    }
    let parent = match timer.property("interrupt-parent") {
        Some(p) => cell(p.value)?,
        None => prop(root, "interrupt-parent")?,
    };
    if parent == 0 {
        return None;
    }
    let mut controller = None;
    for child in root.children() {
        if !enabled(child) {
            continue;
        }
        let phandle = prop(child, "phandle").or_else(|| prop(child, "linux,phandle"));
        if phandle == Some(parent) {
            if controller.replace(child).is_some() {
                return None;
            }
        }
    }
    let controller = controller?;
    if controller.property("interrupt-controller").is_none()
        || prop(controller, "#interrupt-cells") != Some(3)
    {
        return None;
    }
    let compatible = controller.compatible()?;
    let kind = if compatible.all().any(|id| id == "arm,gic-v3") {
        Kind::V3
    } else if compatible
        .all()
        .any(|id| id == "arm,cortex-a15-gic" || id == "arm,gic-400")
    {
        Kind::V2
    } else {
        return None;
    };
    if kind == Kind::V3
        && (controller.property("#redistributor-regions").is_some()
            && prop(controller, "#redistributor-regions") != Some(1))
    {
        return None;
    }
    let mut regs = controller.reg()?;
    let first = regs.next()?;
    let second = regs.next()?;
    let dist = first.starting_address as usize;
    let local = second.starting_address as usize;
    let (dist_min, local_min) = match kind {
        Kind::V2 => (PAGE_SIZE, PAGE_SIZE),
        Kind::V3 => (0x10000, 0x20000),
    };
    if dist == 0
        || local == 0
        || dist % PAGE_SIZE != 0
        || local % PAGE_SIZE != 0
        || first.size? < dist_min
        || second.size? < local_min
        || dist.checked_add(dist_min)? > 1usize << 48
        || local.checked_add(local_min)? > 1usize << 48
        || (dist < local.checked_add(local_min)? && local < dist.checked_add(dist_min)?)
    {
        return None;
    }
    // arm,armv8-timer binding: secure/nonsecure physical, virtual, and
    // optional hypervisor timer. Use *only* its virtual timer PPI.
    let spec = timer.property("interrupts")?.value;
    if spec.len() != 36 && spec.len() != 48 {
        return None;
    }
    let entry = &spec[24..36];
    let ty = cell(&entry[0..4])?;
    let ppi = cell(&entry[4..8])?;
    let flags = cell(&entry[8..12])?;
    if ty != 1 || ppi >= 16 || flags & 0xf != 4 || flags & !0xff0f != 0 {
        return None;
    }
    #[cfg(feature = "arm-secondary-probe")]
    let redistributor_stride = if kind == Kind::V3 {
        match controller.property("redistributor-stride") {
            Some(p) => usize::try_from(u64::from_be_bytes(p.value.try_into().ok()?)).ok()?,
            None => 0x20000,
        }
    } else { 0 };
    #[cfg(feature = "arm-secondary-probe")]
    if kind==Kind::V3 && (redistributor_stride < 0x20000 || redistributor_stride % 0x10000 != 0) { return None; }
    Some(Config {
        kind,
        timer_intid: 16 + ppi,
        dist,
        local,
        #[cfg(feature = "arm-secondary-probe")]
        local_size: second.size?,
        #[cfg(feature = "arm-secondary-probe")]
        redistributor_stride,
    })
}
