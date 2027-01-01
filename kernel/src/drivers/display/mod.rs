//! Display ownership, scanout geometry and backend programming.
//! Display policy stays in userspace. ACCESS serializes pixel access, leases and
//! modesets. STATE protects metadata; never take a task/VM lock under STATE.
//! No callback may retain a framebuffer pointer.

use crate::sync::SpinLock;
use crate::memory::pmm::PhysicalAddress;

pub mod bochs;
mod drm;
mod edid;
mod scanout;
use scanout::RetiredPins;
pub mod virtio_gpu;

#[derive(Clone, Copy)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayError {
    Unsupported,
    InvalidMode,
    Io,
    AccessDenied,
    Unavailable,
    DeviceLost,
}

#[derive(Default)]
struct SharedPins {
    retained: bool,
    retired: RetiredPins,
}

/// Kernel mapping descriptor. Copying it grants no pixel access; use the
/// scoped callbacks below while its owner and geometry are locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Framebuffer {
    pub address: usize,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
}

impl Framebuffer {
    pub(super) fn byte_len(self) -> Option<usize> {
        crate::display_geometry::Geometry::new(self.address, u64::from(self.width),
            u64::from(self.height), u64::from(self.pitch)).map(|geometry| geometry.byte_len())
    }
}

/// Hardware-agnostic scanout backend contract (Limine fixed GOP, Bochs VBE, or future GPU).
trait DisplayBackend {
    fn query_modes(&self, framebuffer: Option<Framebuffer>, out: &mut [Mode]) -> usize;
    fn set_mode(&mut self, width: u32, height: u32) -> Result<Framebuffer, DisplayError>;
    fn present(&mut self, rect: Option<(u32, u32, u32, u32)>) -> Result<(), DisplayError>;
    fn set_cursor(
        &mut self,
        _pixels: &[u32],
        _width: u32,
        _height: u32,
        _hot_x: i32,
        _hot_y: i32,
    ) -> Result<(), DisplayError> {
        Err(DisplayError::Unsupported)
    }
    fn move_cursor(&mut self, _x: i32, _y: i32, _visible: bool) -> Result<(), DisplayError> {
        Err(DisplayError::Unsupported)
    }
    fn present_shared(
        &mut self,
        _shared_id: u64,
        _pages: &[PhysicalAddress],
        _width: u32,
        _height: u32,
        _rects: &[(u32, u32, u32, u32)],
        _pins: &mut SharedPins,
    ) -> Result<u64, DisplayError> {
        Err(DisplayError::Unsupported)
    }
    fn release_shared_slots(&mut self) -> RetiredPins {
        RetiredPins::default()
    }
    fn fence_completed(&self, _seq: u64) -> bool {
        true
    }
}

enum Backend {
    Limine,
    Bochs(bochs::BochsVbe),
    VirtioGpu(virtio_gpu::VirtioGpu),
}

impl DisplayBackend for Backend {
    fn query_modes(&self, framebuffer: Option<Framebuffer>, out: &mut [Mode]) -> usize {
        match self {
            Backend::Limine => {
                let Some(framebuffer) = framebuffer else {
                    return 0;
                };
                if out.is_empty() {
                    return 0;
                }
                out[0] = Mode {
                    width: framebuffer.width,
                    height: framebuffer.height,
                };
                1
            }
            Backend::Bochs(device) => device.query_modes(out),
            Backend::VirtioGpu(device) => device.query_modes(out),
        }
    }

    fn set_mode(&mut self, width: u32, height: u32) -> Result<Framebuffer, DisplayError> {
        match self {
            Backend::Limine => Err(DisplayError::Unsupported),
            Backend::Bochs(device) => device
                .set_mode(width, height)
                .map(|()| device.framebuffer(width, height)),
            Backend::VirtioGpu(device) => device
                .set_mode(width, height)
                .map(|()| device.current_framebuffer()),
        }
    }

    fn present(&mut self, rect: Option<(u32, u32, u32, u32)>) -> Result<(), DisplayError> {
        match self {
            Backend::Limine => Ok(()),
            Backend::Bochs(device) => device.present(rect),
            Backend::VirtioGpu(device) => device.present(rect),
        }
    }

    fn set_cursor(
        &mut self,
        pixels: &[u32],
        width: u32,
        height: u32,
        hot_x: i32,
        hot_y: i32,
    ) -> Result<(), DisplayError> {
        match self {
            Backend::VirtioGpu(device) => device.set_cursor(pixels, width, height, hot_x, hot_y),
            _ => Err(DisplayError::Unsupported),
        }
    }

    fn move_cursor(&mut self, x: i32, y: i32, visible: bool) -> Result<(), DisplayError> {
        match self {
            Backend::VirtioGpu(device) => device.move_cursor(x, y, visible),
            _ => Err(DisplayError::Unsupported),
        }
    }

    fn present_shared(
        &mut self,
        shared_id: u64,
        pages: &[PhysicalAddress],
        width: u32,
        height: u32,
        rects: &[(u32, u32, u32, u32)],
        pins: &mut SharedPins,
    ) -> Result<u64, DisplayError> {
        match self {
            Backend::VirtioGpu(device) => {
                device.present_shared(shared_id, pages, width, height, rects, pins)
            }
            _ => Err(DisplayError::Unsupported),
        }
    }

    fn release_shared_slots(&mut self) -> RetiredPins {
        match self {
            Backend::VirtioGpu(device) => device.release_shared_slots(),
            _ => RetiredPins::default(),
        }
    }

    fn fence_completed(&self, seq: u64) -> bool {
        match self {
            Backend::VirtioGpu(device) => device.fence_completed(seq),
            _ => true,
        }
    }
}

struct DisplayState {
    owner: u64,
    leases: usize,
    backend_initialized: bool,
    framebuffer: Option<Framebuffer>,
    backend: Backend,
}

// IRQ handlers never acquire this lock, and timer preemption only switches
// CPL3. Kernel console rendering can therefore leave interrupts enabled.
// ACCESS may enter bounded user mapping scopes with STATE unlocked. Never
// take ACCESS while holding a task or address-space lock.
// No IRQ/NMI path renders, changes leases or modesets; CPL0 timer IRQs return
// without dispatch. Panic/exception diagnostics use serial, never ACCESS.
static ACCESS: SpinLock<()> = SpinLock::new(());

static STATE: SpinLock<DisplayState> = SpinLock::new(DisplayState {
    owner: 0,
    leases: 0,
    backend_initialized: false,
    framebuffer: None,
    backend: Backend::Limine,
});

/// # Safety
/// The boot mapping must remain writable for the kernel lifetime. Call once
/// before device initialization, AP work or application dispatch.
pub unsafe fn init_boot(address: usize, width: u32, height: u32, pitch: u32) -> bool {
    let Some(geometry) = crate::display_geometry::Geometry::new(address,
        u64::from(width), u64::from(height), u64::from(pitch)) else { return false; };
    let framebuffer = Framebuffer {
        address: geometry.address(), width: geometry.width(), height: geometry.height(),
        pitch: geometry.pitch(),
    };
    let mut state = STATE.lock();
    assert!(
        state.framebuffer.is_none(),
        "boot framebuffer initialized twice"
    );
    state.framebuffer = Some(framebuffer);
    true
}

/// Device detection and full-VRAM mapping happen once, before userspace. The
/// selected backend owns its MMIO mapping for the entire published lifetime.
pub fn init() {
    #[cfg(not(test))]
    drm::discover();
    let boot = {
        let mut state = STATE.lock();
        assert!(
            !state.backend_initialized,
            "display backend initialized twice"
        );
        state.backend_initialized = true;
        state.framebuffer
    };
    let Some(boot) = boot else {
        crate::serial_write("[DISPLAY] no boot framebuffer — backend: none\r\n");
        return;
    };
    if let Some(device) = virtio_gpu::VirtioGpu::detect(boot) {
        let framebuffer = device.usable_framebuffer();
        let mut state = STATE.lock();
        state.framebuffer = framebuffer;
        state.backend = Backend::VirtioGpu(device);
        drop(state);
        crate::serial_write("[DISPLAY] backend: virtio-gpu\r\n");
    } else if let Some(device) = bochs::BochsVbe::detect(boot) {
        let framebuffer = device.boot_framebuffer(boot);
        let mut state = STATE.lock();
        state.framebuffer = Some(framebuffer);
        state.backend = Backend::Bochs(device);
        drop(state);
        crate::serial_write("[DISPLAY] backend: bochs-vbe\r\n");
    } else {
        crate::serial_write("[DISPLAY] backend: limine (fixed)\r\n");
    }
}

pub fn owner() -> u64 {
    STATE.lock().owner
}

pub fn try_acquire(pid: u64) -> bool {
    if pid == 0 {
        return false;
    }
    let _access = ACCESS.lock();
    let mut state = STATE.lock();
    if state.owner != 0 && state.owner != pid {
        return false;
    }
    let Some(leases) = state.leases.checked_add(1) else {
        return false;
    };
    state.leases = leases;
    state.owner = pid;
    true
}

pub fn release(pid: u64) {
    let retired = {
        let _access = ACCESS.lock();
        let mut state = STATE.lock();
        if pid != 0 && state.owner == pid {
            state.leases -= 1;
            if state.leases == 0 {
                state.owner = 0;
                state.backend.release_shared_slots()
            } else {
                RetiredPins::default()
            }
        } else {
            RetiredPins::default()
        }
    };
    if !retired.is_empty() {
        crate::process::unpin_shared_frames(retired.as_slice());
    }
}

pub(crate) fn framebuffer_snapshot() -> Option<Framebuffer> {
    STATE.lock().framebuffer
}

pub(crate) fn get_framebuffer(pid: u64) -> Result<Framebuffer, DisplayError> {
    with_framebuffer(pid, |framebuffer| *framebuffer)
}

pub(crate) fn with_framebuffer<R>(
    pid: u64,
    op: impl FnOnce(&Framebuffer) -> R,
) -> Result<R, DisplayError> {
    let _access = ACCESS.lock();
    let state = STATE.lock();
    if pid == 0 || state.owner != pid {
        return Err(DisplayError::AccessDenied);
    }
    Ok(op(state
        .framebuffer
        .as_ref()
        .ok_or(DisplayError::Unavailable)?))
}

pub(crate) fn with_framebuffer_present<R>(
    pid: u64,
    rect: Option<(u32, u32, u32, u32)>,
    op: impl FnOnce(&Framebuffer) -> R,
) -> Result<R, DisplayError> {
    let _access = ACCESS.lock();
    let mut state = STATE.lock();
    if pid == 0 || state.owner != pid {
        return Err(DisplayError::AccessDenied);
    }
    let framebuffer = state.framebuffer.ok_or(DisplayError::Unavailable)?;
    let result = op(&framebuffer);
    let clipped = clip_rect(rect, framebuffer);
    state.backend.present(clipped)?;
    Ok(result)
}

pub(crate) fn with_console_framebuffer(op: impl FnOnce(&Framebuffer)) {
    let _access = ACCESS.lock();
    let state = STATE.lock();
    if state.owner != 0 {
        return;
    }
    if let Some(framebuffer) = state.framebuffer.as_ref() {
        op(framebuffer);
    }
}

pub(crate) fn present_console(rect: Option<(u32, u32, u32, u32)>) {
    let _access = ACCESS.lock();
    let mut state = STATE.lock();
    if state.owner != 0 {
        return;
    }
    let Some(framebuffer) = state.framebuffer else {
        return;
    };
    let clipped = clip_rect(rect, framebuffer);
    let _ = state.backend.present(clipped);
}

pub fn query_modes(out: &mut [Mode]) -> usize {
    let state = STATE.lock();
    state.backend.query_modes(state.framebuffer, out)
}

pub fn set_mode(pid: u64, width: u32, height: u32) -> Result<(), DisplayError> {
    // ACCESS and STATE serialize modeset and publication while keeping IRQs
    // enabled across hardware/virtio-gpu polling; mouse bounds uses a leaf lock.
    let (backend_name, retired) = {
        let _access = ACCESS.lock();
        let mut state = STATE.lock();
        if pid == 0 || state.owner != pid {
            return Err(DisplayError::AccessDenied);
        }
        let retired = state.backend.release_shared_slots();
        let result = state.backend.set_mode(width, height);
        match result {
            Ok(framebuffer) => {
                state.framebuffer = Some(framebuffer);
                crate::input::set_mouse_bounds(width as usize, height as usize);
            }
            Err(DisplayError::DeviceLost) => {
                // Failed rollback leaves hardware geometry unknown. Retain the
                // device mapping, refuse all pixel access until a valid modeset.
                state.framebuffer = None;
                crate::input::set_mouse_bounds(0, 0);
                drop(state);
                drop(_access);
                if !retired.is_empty() {
                    crate::process::unpin_shared_frames(retired.as_slice());
                }
                return Err(DisplayError::DeviceLost);
            }
            Err(error) => {
                drop(state);
                drop(_access);
                if !retired.is_empty() {
                    crate::process::unpin_shared_frames(retired.as_slice());
                }
                return Err(error);
            }
        }
        (
            match &state.backend {
                Backend::Limine => "limine",
                Backend::Bochs(_) => "bochs",
                Backend::VirtioGpu(_) => "virtio-gpu",
            },
            retired,
        )
    };
    if !retired.is_empty() {
        crate::process::unpin_shared_frames(retired.as_slice());
    }
    let mut line = crate::FmtBuf::new();
    line.push_str("[DISPLAY] ");
    line.push_str(backend_name);
    line.push_str(" set_mode ");
    crate::serial_write(line.as_str());
    crate::serial::write_dec(width as u64);
    crate::serial_write("x");
    crate::serial::write_dec(height as u64);
    crate::serial_write("\r\n");
    Ok(())
}

/// ACCESS retains owner/geometry through staging, pixel writes and publication.
/// The callback may take bounded user mapping scopes while STATE is unlocked.
/// It must release each mapping before writing scanout, and retain no pointers.
pub(crate) fn present<R>(
    pid: u64,
    rect: Option<(u32, u32, u32, u32)>,
    copy: impl FnOnce(&Framebuffer) -> R,
) -> Result<R, DisplayError> {
    let _access = ACCESS.lock();
    let framebuffer = {
        let state = STATE.lock();
        if pid == 0 || state.owner != pid {
            return Err(DisplayError::AccessDenied);
        }
        state.framebuffer.ok_or(DisplayError::Unavailable)?
    };
    let result = copy(&framebuffer);
    let clipped = clip_rect(rect, framebuffer);
    let mut state = STATE.lock();
    state.backend.present(clipped)?;
    Ok(result)
}

pub(crate) fn set_cursor(
    pid: u64,
    pixels: &[u32],
    width: u32,
    height: u32,
    hot_x: i32,
    hot_y: i32,
) -> Result<(), DisplayError> {
    let _access = ACCESS.lock();
    let mut state = STATE.lock();
    if pid == 0 || state.owner != pid {
        return Err(DisplayError::AccessDenied);
    }
    state.backend.set_cursor(pixels, width, height, hot_x, hot_y)
}

pub(crate) fn move_cursor(pid: u64, x: i32, y: i32, visible: bool) -> Result<(), DisplayError> {
    let _access = ACCESS.lock();
    let mut state = STATE.lock();
    if pid == 0 || state.owner != pid {
        return Err(DisplayError::AccessDenied);
    }
    state.backend.move_cursor(x, y, visible)
}

/// Consumes the caller's pin, releasing it on rejection or cache reuse.
pub(crate) fn present_shared(
    pid: u64,
    shared_id: u64,
    pages: &[PhysicalAddress],
    width: u32,
    height: u32,
    rects: &[(u32, u32, u32, u32)],
) -> Result<u64, DisplayError> {
    let mut pins = SharedPins::default();
    let result = {
        let _access = ACCESS.lock();
        let mut state = STATE.lock();
        if pid == 0 || state.owner != pid {
            Err(DisplayError::AccessDenied)
        } else {
            let result = state.backend.present_shared(shared_id, pages, width, height, rects, &mut pins);
            if result == Err(DisplayError::DeviceLost) {
                pins.retired.extend(state.backend.release_shared_slots());
            }
            result
        }
    };
    if !pins.retained {
        crate::process::unpin_shared_frames(&[shared_id]);
    }
    if !pins.retired.is_empty() {
        crate::process::unpin_shared_frames(pins.retired.as_slice());
    }
    result
}

pub(crate) fn fence_completed(seq: u64) -> bool {
    STATE.lock().backend.fence_completed(seq)
}

fn clip_rect(
    rect: Option<(u32, u32, u32, u32)>,
    framebuffer: Framebuffer,
) -> Option<(u32, u32, u32, u32)> {
    rect.and_then(|(rx, ry, rw, rh)| {
        let x = rx.min(framebuffer.width);
        let y = ry.min(framebuffer.height);
        let cw = rw.min(framebuffer.width.saturating_sub(x));
        let ch = rh.min(framebuffer.height.saturating_sub(y));
        (cw > 0 && ch > 0).then_some((x, y, cw, ch))
    })
}


/// Secure first G3 slice. ACCESS spans the entire synchronous request, so mode
/// changes, lease transfer and owner exit cannot race the private resource.
pub(crate) fn gpu_limits(pid:u64)->Result<(u32,u32), DisplayError> {
    let _access=ACCESS.lock();
    let state=STATE.lock();
    if pid==0 || state.owner!=pid {return Err(DisplayError::AccessDenied);}
    match &state.backend {
        Backend::VirtioGpu(device)=>device.g3_limits().ok_or(DisplayError::Unsupported),
        _=>Err(DisplayError::Unsupported),
    }
}
// A G3 request may reset the whole VirtIO device. Restore ordinary 2D
// only after acknowledged reset; release old scanout pins after locks drop.
// Return original DeviceLost to the optical caller, never claim that the
// failed GPU operation was completed by the recovered 2D backend.
fn gpu_operation(
    pid:u64,
    op:impl FnOnce(&mut virtio_gpu::VirtioGpu)->Result<(),DisplayError>
)->Result<(),DisplayError>{
    let (result,retired)={
        let _access=ACCESS.lock();
        let mut state=STATE.lock();
        if pid==0||state.owner!=pid{return Err(DisplayError::AccessDenied);}
        let (result,retired,recovered) = match &mut state.backend {
            Backend::VirtioGpu(device)=>{
                let result=op(device);
                if result==Err(DisplayError::DeviceLost) && device.g3_reset_acknowledged() {
                    let retired=device.release_shared_slots();
                    let recovered=device.g3_recover_display().ok();
                    (result,retired,recovered)
                } else {
                    (result,RetiredPins::default(),None)
                }
            },
            _=>(Err(DisplayError::Unsupported),RetiredPins::default(),None),
        };
        if result == Err(DisplayError::DeviceLost) {
            // Never hand the CPU or compositor an old quarantined DMA
            // pointer. Only a verified recovered scanout gets published.
            state.framebuffer = recovered;
            if let Some(fb)=recovered {
                crate::input::set_mouse_bounds(fb.width as usize,fb.height as usize);
            } else {
                crate::input::set_mouse_bounds(0,0);
                crate::serial_write("[G3-RECOVERY] no qualified scanout; framebuffer withdrawn\r\n");
            }
        }
        (result,retired)
    };
    if !retired.is_empty(){crate::process::unpin_shared_frames(retired.as_slice());}
    result
}
pub(crate) fn gpu_canary(pid:u64,width:u32,height:u32,xrgb:u32)->Result<(),DisplayError> {
    if width==0||height==0||width>64||height>64||xrgb&0xff000000!=0 {
        return Err(DisplayError::InvalidMode);
    }
    gpu_operation(pid,|device|{
        let (w,h)=device.g3_limits().ok_or(DisplayError::Unsupported)?;
        if width>w || height>h {return Err(DisplayError::InvalidMode);}
        device.g3_canary(width,height,xrgb)
    })
}

pub(crate) fn gpu_glass_limits(pid:u64)->Result<(u32,u32),DisplayError> {
    let _access=ACCESS.lock();
    let state=STATE.lock();
    if pid==0||state.owner!=pid{return Err(DisplayError::AccessDenied);}
    match &state.backend {
        Backend::VirtioGpu(device)=>device.g3_glass_limits().ok_or(DisplayError::Unsupported),
        _=>Err(DisplayError::Unsupported),
    }
}
pub(crate) fn gpu_glass(pid:u64,width:u32,height:u32,params:[u32;4],
    source:&[u32],dest:&mut[u32])->Result<(),DisplayError> {
    if width==0||height==0||width>127||height>127||params[0]>64||
        params[0]>width.min(height)/2||params[1]>8||params[2]>16{return Err(DisplayError::InvalidMode);}
    let n=width as usize*height as usize;
    if source.len()!=n||dest.len()!=n{return Err(DisplayError::InvalidMode);}
    gpu_operation(pid,|device|{
        let (w,h)=device.g3_glass_limits().ok_or(DisplayError::Unsupported)?;
        if width>w||height>h{return Err(DisplayError::InvalidMode);}
        device.g3_glass(width,height,params,source,dest)
    })
}
