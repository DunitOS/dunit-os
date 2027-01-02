//! Shared actual native MT7921 register and DMA geometry checks.
//! These functions never touch configuration space or device addresses.
pub(super) const BAR_BYTES:usize=0x10_0000;
pub(super) const DMA_LIMIT:usize=1<<32;
pub(super) const WFDMA:usize=0xd4000;
pub(super) const TX_PORTS:[u8;9]=[0,1,2,3,4,5,6,16,17];
pub(super) const RX_PORTS:[u8;5]=[0,2,3,4,5];
const PAGE:usize=4096;

pub(super) fn bar_extent(base:u64,size:u64)->bool{
    size>=BAR_BYTES as u64 && size.is_power_of_two() && base>=PAGE as u64
        && base&(size-1)==0 && base.checked_add(size).is_some_and(|end|end<=1<<52)
}

pub(super) fn span_fits(base:usize,size:usize)->bool{
    base!=0 && base%PAGE==0 && size!=0
        && size.checked_add(PAGE-1).map(|x|x&!(PAGE-1))
            .and_then(|bytes|base.checked_add(bytes)).is_some_and(|end|end<=DMA_LIMIT)
}

pub(super) fn entry_offset(count:u16,index:u16,stride:usize,len:usize)->Option<usize>{
    if index>=count || len==0 || len>stride{return None;}
    let offset=usize::from(index).checked_mul(stride)?;
    let total=usize::from(count).checked_mul(stride)?;
    (offset.checked_add(len)?<=total).then_some(offset)
}

pub(super) fn tx_regs(id:u8)->usize{
    assert!(TX_PORTS.contains(&id));
    WFDMA+0x300+usize::from(id)*16
}
pub(super) fn rx_regs(id:u8)->usize{
    assert!(RX_PORTS.contains(&id));
    WFDMA+0x500+usize::from(id)*16
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn mt7921_native_bar_and_dma_spans_are_bounded(){
        assert!(!bar_extent(0x100000,0x80000));
        assert!(!bar_extent(0x180000,0x100000));
        assert!(!bar_extent(0,0x100000));
        assert!(!bar_extent(1<<52,0x100000));
        assert!(!bar_extent(u64::MAX,0x100000));
        assert!(bar_extent(0x100000,0x100000));
        assert!(bar_extent((1<<52)-0x100000,0x100000));
        assert!(span_fits(DMA_LIMIT-PAGE,128));
        assert!(span_fits(DMA_LIMIT-16*PAGE,16*PAGE));
        assert!(!span_fits(DMA_LIMIT-PAGE,4097));
        assert!(!span_fits(0,4096));
        assert!(!span_fits(4095,4096));
        assert!(!span_fits(PAGE,usize::MAX));
    }
    #[test]
    fn mt7921_native_ring_geometry_and_register_offsets(){
        assert_eq!(tx_regs(0),0xd4300);
        assert_eq!(tx_regs(16),0xd4400);
        assert_eq!(tx_regs(17),0xd4410);
        assert_eq!(rx_regs(0),0xd4500);
        assert_eq!(rx_regs(2),0xd4520);
        assert_eq!(rx_regs(4),0xd4540);
        for id in TX_PORTS {assert!(tx_regs(id)+16<=BAR_BYTES);}
        for id in RX_PORTS {assert!(rx_regs(id)+16<=BAR_BYTES);}
        assert_eq!(entry_offset(128,127,4096,4096),Some(127*4096));
        assert_eq!(entry_offset(1536,1535,2048,2048),Some(1535*2048));
        assert_eq!(entry_offset(512,511,16,16),Some(511*16));
        assert_eq!(entry_offset(8,8,2048,1),None);
        assert_eq!(entry_offset(8,1,2048,2049),None);
        assert_eq!(entry_offset(8,0,2048,0),None);
        assert_eq!(entry_offset(8,7,usize::MAX,1),None);
    }
}
