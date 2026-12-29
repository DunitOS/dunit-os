//! Dunit native musl allocator. No dependence on host malloc or a Linux target.
use core::{alloc::Layout, ffi::c_void, ptr};
unsafe extern "C" {
    fn posix_memalign(out: *mut *mut c_void, align: usize, size: usize) -> i32;
    fn free(ptr: *mut c_void);
}
#[inline]
pub unsafe fn alloc(layout: Layout) -> *mut u8 {
    let mut out = ptr::null_mut();
    let alignment = layout.align().max(size_of::<usize>());
    if unsafe { posix_memalign(&mut out, alignment, layout.size().max(1)) } != 0 {
        return ptr::null_mut();
    }
    out.cast()
}
#[inline]
pub unsafe fn alloc_zeroed(layout: Layout) -> *mut u8 {
    let p = unsafe { alloc(layout) };
    if !p.is_null() {
        unsafe { p.write_bytes(0, layout.size()) };
    }
    p
}
#[inline]
pub unsafe fn dealloc(p: *mut u8, _layout: Layout) {
    unsafe { free(p.cast()) };
}
/// Allocate/copy before releasing the old block. Retain the old allocation
/// on failure, including when a requested size cannot form a valid Layout.
#[inline]
pub unsafe fn realloc(p: *mut u8, old: Layout, new_size: usize) -> *mut u8 {
    let Ok(new) = Layout::from_size_align(new_size, old.align()) else {
        return ptr::null_mut();
    };
    let q = unsafe { alloc(new) };
    if !q.is_null() {
        unsafe {
            ptr::copy_nonoverlapping(p, q, old.size().min(new_size));
            dealloc(p, old);
        }
    }
    q
}
