//! Heap-free boot-time frame arithmetic shared by both architecture entries.
//! Inputs are firmware physical ranges; only whole pages in *one* usable
//! range may back an allocation. A hole between two ranges is not free RAM.
pub const PAGE_SIZE: usize = 4096;
pub const MEMMAP_USABLE: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemRegion {
    pub base: u64,
    pub length: u64,
    pub region_type: u32,
    pub _pad: u32,
}

pub fn aligned_pages(base: u64, length: u64) -> Option<(usize, usize)> {
    let end = usize::try_from(base.checked_add(length)?).ok()? & !(PAGE_SIZE - 1);
    let start = usize::try_from(base).ok()?.checked_add(PAGE_SIZE - 1)? & !(PAGE_SIZE - 1);
    (start < end).then_some((start, end))
}

fn usable(region: MemRegion) -> Option<(usize, usize)> {
    (region.region_type == MEMMAP_USABLE).then_some(())?;
    aligned_pages(region.base, region.length)
}

pub fn pool_bounds(regions: impl Iterator<Item = MemRegion>) -> Option<(usize, usize)> {
    regions
        .filter_map(usable)
        .reduce(|(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
}

pub fn first_fit(
    regions: impl Iterator<Item = MemRegion> + Clone,
    bounds: (usize, usize),
    pages: usize,
) -> Option<(usize, usize)> {
    if pages == 0 {
        return None;
    }
    let bytes = pages.checked_mul(PAGE_SIZE)?;
    // Preserve the established preference for >=1 MiB and never hand out page 0.
    for floor in [0x10_0000, PAGE_SIZE] {
        for (start, end) in regions.clone().filter_map(usable) {
            let start = start
                .max(bounds.0)
                .max(floor)
                .checked_next_multiple_of(PAGE_SIZE)?;
            if start
                .checked_add(bytes)
                .is_some_and(|last| last <= end.min(bounds.1))
            {
                return Some((start, pages));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ram(base: u64, length: u64) -> MemRegion {
        MemRegion {
            base,
            length,
            region_type: 0,
            _pad: 0,
        }
    }
    #[test]
    fn rejects_wrapped_and_empty_ranges() {
        assert_eq!(aligned_pages(u64::MAX - 299, 1000), None);
        assert_eq!(aligned_pages(4095, 4000), None);
        assert_eq!(aligned_pages(1, 8191), Some((4096, 8192)));
    }
    #[test]
    fn does_not_allocate_reserved_or_span_holes() {
        let map = [
            ram(0, 3 * 4096),
            MemRegion {
                region_type: 1,
                ..ram(0x10_0000, 8192)
            },
            ram(0x20_0000, 4096),
        ];
        let entries = map.into_iter();
        let bounds = pool_bounds(entries.clone()).unwrap();
        assert_eq!(first_fit(entries.clone(), bounds, 1), Some((0x20_0000, 1)));
        assert_eq!(first_fit(entries.clone(), bounds, 2), Some((4096, 2)));
        assert_eq!(first_fit(entries.clone(), bounds, 3), None);
        assert_eq!(first_fit(entries, bounds, 0), None);
    }
}
