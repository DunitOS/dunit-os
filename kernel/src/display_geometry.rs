//! Checked geometry shared by the boot framebuffer and display publication.
//! All current scanout writers use little-endian 32-bit XRGB words. Validation
//! proves bounds arithmetic, not mapping lifetime: the caller still owns the
//! firmware or device mapping and may access it only while it is writable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Geometry {
    address: usize,
    width: u32,
    height: u32,
    pitch: u32,
    byte_len: usize,
}

impl Geometry {
    pub(crate) fn new(address: usize, width: u64, height: u64, pitch: u64) -> Option<Self> {
        let width = u32::try_from(width).ok()?;
        let height = u32::try_from(height).ok()?;
        let pitch = u32::try_from(pitch).ok()?;
        if address == 0
            || address & 3 != 0
            || pitch & 3 != 0
            || width == 0
            || height == 0
            || width.checked_mul(4)? > pitch
        {
            return None;
        }
        let byte_len = (pitch as usize).checked_mul(height as usize)?;
        // Pointer offsets must fit isize; checking the exclusive end also
        // excludes wrapping the virtual address space.
        if byte_len > isize::MAX as usize {
            return None;
        }
        let end = address.checked_add(byte_len)?;
        // Green Tea's x86 VMM uses 48-bit canonical virtual addresses. Never
        // accept a span that crosses the unmapped noncanonical gap.
        #[cfg(target_arch = "x86_64")]
        if !(end <= 0x0000_8000_0000_0000 || address >= 0xffff_8000_0000_0000) {
            return None;
        }
        Some(Self {
            address,
            width,
            height,
            pitch,
            byte_len,
        })
    }

    pub(crate) fn address(self) -> usize {
        self.address
    }
    pub(crate) fn width(self) -> u32 {
        self.width
    }
    pub(crate) fn height(self) -> u32 {
        self.height
    }
    pub(crate) fn pitch(self) -> u32 {
        self.pitch
    }
    pub(crate) fn byte_len(self) -> usize {
        self.byte_len
    }

    /// Offset in XRGB words. Row padding is never treated as visible pixels.
    pub(crate) fn pixel_offset(self, x: usize, y: usize) -> Option<usize> {
        if x >= self.width as usize || y >= self.height as usize {
            return None;
        }
        Some(y * (self.pitch as usize / 4) + x)
    }

    /// The caller owns a valid writable mapping for this geometry throughout
    /// the operation. Coordinates outside the visible rectangle are clipped.
    pub(crate) unsafe fn write_pixel(self, x: usize, y: usize, color: u32) {
        if let Some(offset) = self.pixel_offset(x, y) {
            (self.address as *mut u32).add(offset).write_volatile(color);
        }
    }
}
