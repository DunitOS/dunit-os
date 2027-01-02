//! Positive coverage of exact firmware-only physical pages, never a proof
//! that a hole is safe RAM or that the boot map is complete.
use super::MemRegion;
const PAGE:u64=4096;
const LIMIT:u64=1<<52;
/// Restrict this diagnostic to a single explicit ACPI reclaimable/NVS
/// region. Entire rounded page span must be covered and have no overlap
/// with a conflicting or malformed known region; never infer from a hole.
pub(super) fn covers(regions:&[MemRegion],physical:u64,bytes:usize)->bool{
    if physical==0||bytes==0{return false;}
    let start=physical&!(PAGE-1);
    let Some(end)=physical.checked_add(bytes as u64).and_then(|e|e.checked_next_multiple_of(PAGE))else{return false;};
    if end>LIMIT||end<=start{return false;}
    let mut covering=0;
    for r in regions {
        let Some(rend)=r.base.checked_add(r.length)else{return false;};
        if r.length==0||rend>LIMIT{return false;}
        if start<rend&&r.base<end {
            if !matches!(r.region_type,2|3)||r.base>start||rend<end{return false;}
            covering+=1;
        }
    }
    covering==1
}
