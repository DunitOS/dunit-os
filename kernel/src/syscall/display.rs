//! Display ABI adapters. User mapping validation precedes scanout ownership.
use super::*;
use crate::drivers::display::{self as driver, DisplayError};

#[repr(C)]
pub struct FbInfo {
    pub addr: u64,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
}

fn display_errno(error: DisplayError) -> i64 {
    match error {
        DisplayError::Unsupported => EOPNOTSUPP,
        DisplayError::InvalidMode | DisplayError::Unavailable => EINVAL,
        DisplayError::Io | DisplayError::DeviceLost => EIO,
        DisplayError::AccessDenied => EACCES,
    }
}

fn caller_pid() -> Result<u64, i64> {
    crate::process::with_current_process(|process| process.pid.0).ok_or(EINVAL)
}

pub(super) fn sys_handle_display_acquire() -> i64 {
    let Some(owner) = crate::process::with_current_process(|process| process.pid) else {
        return EINVAL;
    };
    if !driver::try_acquire(owner.0) {
        return handle_error_to_errno(crate::handle::HandleError::DisplayBusy);
    }
    if let Some(Some(handle)) = crate::process::with_current_process_mut(|process| {
        process.insert_display_handle(owner)
    }) {
        handle as i64
    } else {
        driver::release(owner.0);
        EINVAL
    }
}

pub(super) fn sys_get_framebuffer(info: *mut FbInfo) -> i64 {
    let pid = match caller_pid() {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    let framebuffer = match driver::get_framebuffer(pid) {
        Ok(framebuffer) => framebuffer,
        Err(error) => return display_errno(error),
    };
    // Preserve the 24-byte native record, initializing its trailing C padding.
    const _: () = {
        assert!(core::mem::size_of::<FbInfo>() == 24);
        assert!(core::mem::offset_of!(FbInfo, addr) == 0);
        assert!(core::mem::offset_of!(FbInfo, width) == 8);
        assert!(core::mem::offset_of!(FbInfo, height) == 12);
        assert!(core::mem::offset_of!(FbInfo, pitch) == 16);
    };
    let mut bytes = [0u8; 24];
    bytes[..8].copy_from_slice(&(framebuffer.address as u64).to_le_bytes());
    bytes[8..12].copy_from_slice(&framebuffer.width.to_le_bytes());
    bytes[12..16].copy_from_slice(&framebuffer.height.to_le_bytes());
    bytes[16..20].copy_from_slice(&framebuffer.pitch.to_le_bytes());
    copy_buffer_to_user(info as *mut u8, &bytes)
        .map(|()| 0)
        .unwrap_or_else(|error| error)
}

pub(super) fn sys_get_terminal_cursor(info: *mut TerminalCursorInfo) -> i64 {
    let Some(cursor) = crate::terminal::get_cursor_info() else {
        return EINVAL;
    };
    let user_info = TerminalCursorInfo {
        x: cursor.x,
        y: cursor.y,
        char_width: cursor.char_width,
        char_height: cursor.char_height,
    };
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &user_info as *const TerminalCursorInfo as *const u8,
            core::mem::size_of::<TerminalCursorInfo>(),
        )
    };
    if let Err(error) = copy_buffer_to_user(info as *mut u8, bytes) {
        return error;
    }
    0
}

pub(super) fn sys_draw_pixel(x: u32, y: u32, color: u32) -> i64 {
    let pid = match caller_pid() {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    driver::with_framebuffer_present(pid, Some((x, y, 1, 1)), |framebuffer| {
        if x < framebuffer.width && y < framebuffer.height {
            let offset = y as usize * (framebuffer.pitch as usize / 4) + x as usize;
            unsafe {
                (framebuffer.address as *mut u32)
                    .add(offset)
                    .write_volatile(color);
            }
        }
    })
    .map(|()| 0)
    .unwrap_or_else(display_errno)
}

pub(super) fn sys_draw_rect(x: u32, y: u32, width: u32, height: u32, color: u32) -> i64 {
    let pid = match caller_pid() {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    driver::with_framebuffer_present(pid, Some((x, y, width, height)), |framebuffer| {
        let width = width.min(framebuffer.width.saturating_sub(x));
        let height = height.min(framebuffer.height.saturating_sub(y));
        let stride = framebuffer.pitch as usize / 4;
        for row in 0..height as usize {
            let offset = (y as usize + row) * stride + x as usize;
            for column in 0..width as usize {
                unsafe {
                    (framebuffer.address as *mut u32)
                        .add(offset + column)
                        .write_volatile(color);
                }
            }
        }
    })
    .map(|()| 0)
    .unwrap_or_else(display_errno)
}

pub(super) fn sys_fb_present(
    src: *const u8,
    width: u32,
    height: u32,
    dst_x: u32,
    dst_y: u32,
) -> i64 {
    #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
    let irq_probe = (u64::from(width) * u64::from(height) >= 256 * 1024
        && !IRQ_PROBE_REPORTED.load(core::sync::atomic::Ordering::Relaxed))
        .then(crate::sync::irq_off_probe::Probe::begin)
        .flatten();
    let pid = match caller_pid() {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    if pid == 0 || driver::owner() != pid {
        return EACCES;
    }
    if driver::framebuffer_snapshot().is_none() {
        return EINVAL;
    }
    let (width, height) = (width as usize, height as usize);
    let Some(bytes) = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return EINVAL;
    };
    const MAX_FB_PRESENT: usize = 64 * 1024 * 1024;
    if bytes == 0 || bytes > MAX_FB_PRESENT {
        return EINVAL;
    }
    if !is_valid_user_pointer(src as u64, bytes) {
        return EFAULT;
    }
    #[cfg(feature = "boot-smoke-tests")]
    let mut probe = PresentProbe::new();
    let dirty_rect = Some((dst_x, dst_y, width as u32, height as u32));
    let result = driver::present(pid, dirty_rect, |framebuffer| {
        #[cfg(feature = "boot-smoke-tests")]
        { probe.start = crate::clock::pit_interrupts(); }
        // Preserve validation of the entire supplied image, including clipped
        // pixels. Each pin covers at most one source page, never a whole frame.
        let mut checked = 0;
        while checked < bytes {
            let address = src as u64 + checked as u64;
            let count = (4096 - (address as usize & 4095)).min(bytes - checked);
            user_memory::validate_user_pages(address, count, false)?;
            checked += count;
        }
        let (x, y) = (dst_x as usize, dst_y as usize);
        let copy_width = width.min((framebuffer.width as usize).saturating_sub(x));
        let copy_height = height.min((framebuffer.height as usize).saturating_sub(y));
        // Kernel-owned staging outlives each mapping guard. ACCESS keeps the
        // display lease and geometry stable without masking IRQs. A concurrent unmap
        // can return EFAULT after earlier chunks reached scanout; present does
        // not promise transactional frame contents.
        let mut staging = [0u32; 1024];
        for row in 0..copy_height {
            let mut column = 0;
            while column < copy_width {
                let count = staging.len().min(copy_width - column);
                let address = src as u64 + ((row * width + column) * 4) as u64;
                user_memory::with_mapping(address, count * 4, false, |mapping| {
                    unsafe {
                        mapping.copy_words_volatile(0, staging.as_mut_ptr(), count);
                    }
                    Ok(())
                })?;
                #[cfg(feature = "boot-smoke-tests")]
                probe.chunk(count * 4);
                let offset = (y + row) * framebuffer.pitch as usize + (x + column) * 4;
                let destination =
                    unsafe { (framebuffer.address as *mut u8).add(offset) } as *mut u32;
                let mut i = 0usize;
                if (destination as usize) & 3 == 0 {
                    if count > 0 && (destination as usize) & 7 != 0 {
                        unsafe {
                            destination.write_volatile(staging[0]);
                        }
                        i = 1;
                    }
                    while i + 1 < count {
                        let word = (staging[i] as u64) | ((staging[i + 1] as u64) << 32);
                        unsafe {
                            (destination.add(i) as *mut u64).write_volatile(word);
                        }
                        i += 2;
                    }
                    if i < count {
                        unsafe {
                            destination.add(i).write_volatile(staging[i]);
                        }
                    }
                } else {
                    for (index, pixel) in staging[..count].iter().enumerate() {
                        unsafe {
                            destination.add(index).write_volatile(*pixel);
                        }
                    }
                }
                column += count;
            }
        }
        Ok::<(), i64>(())
    })
    .map_err(display_errno)
    .and_then(|result| result)
    .map(|()| 0)
    .unwrap_or_else(|error| error);
    #[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
    if let Some(probe) = irq_probe {
        let (count, max_ns) = probe.finish();
        if result == 0
            && !IRQ_PROBE_REPORTED.swap(true, core::sync::atomic::Ordering::Relaxed)
        {
            let mut line = crate::FmtBuf::new();
            line.push_str("[FB-PRESENT-IRQ] rust_guards=");
            line.push_u64(count);
            line.push_str(" max_ns=");
            line.push_u64(max_ns);
            line.push_str("\r\n");
            crate::serial_write(line.as_str());
        }
    }
    #[cfg(feature = "boot-smoke-tests")]
    if result == 0 && bytes >= 1024 * 1024 {
        probe.report();
    }
    result
}

#[cfg(all(feature = "boot-smoke-tests", target_os = "none"))]
static IRQ_PROBE_REPORTED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

// Private feature-only evidence from real presents; no public ABI or hot-path
// output in production. Report only after all source/device guards have ended.
#[cfg(feature = "boot-smoke-tests")]
struct PresentProbe {
    start: u64,
    max_bytes: usize,
    enabled_chunks: usize,
    chunks: usize,
}
#[cfg(feature = "boot-smoke-tests")]
impl PresentProbe {
    fn new() -> Self {
        Self {
            start: crate::clock::pit_interrupts(),
            max_bytes: 0,
            enabled_chunks: 0,
            chunks: 0,
        }
    }
    fn chunk(&mut self, bytes: usize) {
        self.max_bytes = self.max_bytes.max(bytes);
        self.chunks += 1;
        if crate::sync::interrupts_enabled() {
            self.enabled_chunks += 1;
        }
    }
    fn report(self) {
        use core::sync::atomic::{AtomicBool, Ordering};
        static REPORTED: AtomicBool = AtomicBool::new(false);
        let ticks = crate::clock::pit_interrupts().wrapping_sub(self.start);
        if self.chunks == 0 || REPORTED.swap(true, Ordering::Relaxed) {
            return;
        }
        crate::serial_write("[FB-PRESENT] mapping_max_bytes=");
        crate::serial::write_dec(self.max_bytes as u64);
        crate::serial_write(" chunks=");
        crate::serial::write_dec(self.chunks as u64);
        crate::serial_write(" irq_enabled_chunks=");
        crate::serial::write_dec(self.enabled_chunks as u64);
        crate::serial_write(" pit_ticks=");
        crate::serial::write_dec(ticks);
        crate::serial_write("\r\n");
    }
}

pub(super) fn sys_set_video_mode(width: u32, height: u32) -> i64 {
    let pid = match caller_pid() {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    driver::set_mode(pid, width, height)
        .map(|()| 0)
        .unwrap_or_else(display_errno)
}

pub(super) fn sys_display_set_cursor(
    argb_ptr: *const u32,
    width: u32,
    height: u32,
    hot_x: i32,
    hot_y: i32,
) -> i64 {
    let pid = match caller_pid() {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    if argb_ptr.is_null() || width == 0 || height == 0 {
        return driver::set_cursor(pid, &[], 0, 0, 0, 0)
            .map(|()| 0)
            .unwrap_or_else(display_errno);
    }
    if width > 64 || height > 64 {
        return EINVAL;
    }
    let byte_len = (width as usize) * (height as usize) * 4;
    let raw = match copy_buffer_from_user(argb_ptr as *const u8, byte_len) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let mut pixels = alloc::vec::Vec::with_capacity((width as usize) * (height as usize));
    for chunk in raw.chunks_exact(4) {
        pixels.push(u32::from_le_bytes(chunk.try_into().unwrap()));
    }
    driver::set_cursor(pid, &pixels, width, height, hot_x, hot_y)
        .map(|()| 0)
        .unwrap_or_else(display_errno)
}

pub(super) fn sys_display_move_cursor(x: i32, y: i32, visible: u32) -> i64 {
    if visible > 1 {
        return EINVAL;
    }
    let pid = match caller_pid() {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    driver::move_cursor(pid, x, y, visible != 0)
        .map(|()| 0)
        .unwrap_or_else(display_errno)
}

pub(super) fn sys_display_present_shared(
    shared_handle: u32,
    width: u32,
    height: u32,
    rects_ptr: *const u32,
    rect_count: u32,
    fence_fd_out: *mut u32,
) -> i64 {
    if rect_count > 16 {
        return EINVAL;
    }
    let pid = match caller_pid() {
        Ok(pid) => pid,
        Err(error) => return error,
    };
    if pid == 0 || driver::owner() != pid {
        return EACCES;
    }
    if !fence_fd_out.is_null() {
        if let Err(e) = validate_user_mapping(fence_fd_out as u64, 4, true) {
            return e;
        }
    }
    let mut rects = alloc::vec::Vec::new();
    if rect_count > 0 {
        let raw = match copy_buffer_from_user(rects_ptr as *const u8, (rect_count as usize) * 16) {
            Ok(b) => b,
            Err(e) => return e,
        };
        for chunk in raw.chunks_exact(16) {
            rects.push((
                u32::from_le_bytes(chunk[0..4].try_into().unwrap()),
                u32::from_le_bytes(chunk[4..8].try_into().unwrap()),
                u32::from_le_bytes(chunk[8..12].try_into().unwrap()),
                u32::from_le_bytes(chunk[12..16].try_into().unwrap()),
            ));
        }
    }
    let (shared_id, backing) = match crate::process::with_current_process(|process| {
        process.pin_shared_frames(shared_handle)
    }) {
        Some(Ok(res)) => res,
        Some(Err(error)) => return handle_error_to_errno(error),
        None => return EINVAL,
    };

    let seq = match driver::present_shared(pid, shared_id, backing.frames(), width, height, &rects) {
        Ok(seq) => seq,
        Err(error) => return display_errno(error),
    };
    if !fence_fd_out.is_null() {
        let mut entry = crate::process::FdEntry::new(
            crate::process::FdTarget::DisplayFence { seq },
            1,
        );
        entry.cloexec = true;
        match crate::process::allocate_fd(entry) {
            Ok(fd) => {
                if let Err(e) = copy_buffer_to_user(fence_fd_out as *mut u8, &fd.to_le_bytes()) {
                    if let Ok(cleanup) = crate::process::drop_fd(fd) {
                        apply_fd_cleanup(cleanup);
                    }
                    return e;
                }
            }
            Err(error) => return process_error_to_errno(error),
        }
    }
    0
}


/// V1 is synchronous: requests contain no user output pointer, DMA address,
/// shared memory or token. Return only after a bounded terminal GPU operation.
pub(super) fn sys_display_gpu_op(op:u64, request:*const u8, size:usize)->i64 {
    use super::gpu_request::{self, Request};
    let pid=match caller_pid(){Ok(pid)=>pid,Err(e)=>return e};
    // Reject non-owners before reading their pointer. The driver checks
    // ownership again under show/display access locks for dispatch.
    if pid==0 || driver::owner()!=pid {return EACCES;}
    if !gpu_request::bounds(op,size){return EINVAL;}
    if op==gpu_request::GLASS {
        if let Err(e)=validate_user_mapping(request as u64,size,true){return e;}
    }
    let raw=match copy_buffer_from_user(request,size){Ok(bytes)=>bytes,Err(e)=>return e};
    if op==gpu_request::GLASS {
        let Some(g)=gpu_request::parse_glass(&raw) else {return EINVAL;};
        let pixels=(g.width as usize)*(g.height as usize);
        let mut source=alloc::vec::Vec::<u32>::new();
        let mut dest=alloc::vec::Vec::<u32>::new();
        if source.try_reserve_exact(pixels).is_err()||dest.try_reserve_exact(pixels).is_err(){return ENOMEM;}
        for p in raw[gpu_request::GLASS_HEADER_SIZE..].chunks_exact(4) {
            source.push(u32::from_le_bytes([p[0],p[1],p[2],p[3]])|0xff000000);
        }
        dest.resize(pixels,0);
        if let Err(e)=driver::gpu_glass(pid,g.width,g.height,g.params,&source,&mut dest){
            return display_errno(e);
        }
        // GPU work is terminal and all private resources retired. Failed
        // copyout cannot orphan DMA or expose unfinished GPU pixels.
        let mut output=raw;
        for (bytes,pixel) in output[gpu_request::GLASS_HEADER_SIZE..].chunks_exact_mut(4).zip(dest) {
            bytes.copy_from_slice(&(pixel|0xff000000).to_le_bytes());
        }
        return copy_buffer_to_user(request as *mut u8,&output)
            .map(|()|0).unwrap_or_else(|e|e);
    }
    match gpu_request::parse(op,&raw) {
        Some(Request::Query)=>{
            if op==gpu_request::GLASS_QUERY {
                return match driver::gpu_glass_limits(pid){
                    Ok((w,h))=>gpu_request::glass_limits(w,h).unwrap_or(EOPNOTSUPP),
                    Err(e)=>display_errno(e),
                };
            }
            match driver::gpu_limits(pid) {
                Ok((w,h))=>gpu_request::limits(w,h).unwrap_or(EOPNOTSUPP),
                Err(e)=>display_errno(e),
            }
        },
        Some(Request::Canary{width,height,xrgb})=>
            driver::gpu_canary(pid,width,height,xrgb).map(|()|0).unwrap_or_else(display_errno),
        None=>EINVAL,
    }
}
