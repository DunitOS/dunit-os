//! Post-firmware MCU RX ring 4, independent from boot event ring 0.
//! Ownership arithmetic only. Native backend owns the actual DMA memory.
const COUNT:u16=512;
const BYTES:usize=2048;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum Error{Index,Descriptor,State}
pub(super) struct Cursor{producer:u16,consumer:u16}
pub(super) struct Completed{consumer:u16,spare:u16,len:usize}
impl Completed{
    pub(super) fn consumer(&self)->u16{self.consumer}
    pub(super) fn spare(&self)->u16{self.spare}
    pub(super) fn length(&self)->usize{self.len}
    pub(super) fn next_producer(&self)->u16{next(self.spare)}
}
fn next(index:u16)->u16{(index+1)%COUNT}
impl Cursor{
    pub(super) fn new()->Self{Self{producer:COUNT-1,consumer:0}}
    pub(super) fn consumer(&self)->u16{self.consumer}
    pub(super) fn complete(&self,cpu:u32,dma:u32,raw:[u8;16],expected:u32)->Result<Option<Completed>,Error>{
        if cpu!=u32::from(self.producer)||dma>=u32::from(COUNT)||self.consumer==self.producer{return Err(Error::Index);}
        let ctrl=u32::from_le_bytes(raw[4..8].try_into().unwrap());
        // Both DMA consumer advancement and DDONE are device observations.
        // A transient disagreement cannot yield data and is bounded by the
        // surrounding MCU request deadline; no cursor/pointer is consumed.
        if dma==u32::from(self.consumer)||ctrl&(1<<31)==0{return Ok(None);}
        let len=((ctrl>>16)&0x3fff)as usize;
        if expected==0||raw[..4]!=expected.to_le_bytes()||!(1..=BYTES).contains(&len)
            ||ctrl&(1<<30)==0||ctrl&((1<<12)|(1<<14))!=0{return Err(Error::Descriptor);}
        Ok(Some(Completed{consumer:self.consumer,spare:self.producer,len}))
    }
    /// Call only after CPU copy, spare descriptor publication and actual
    /// readback of its new producer; ambiguous I/O quarantines the owner.
    pub(super) fn commit(&mut self,completed:Completed)->Result<(),Error>{
        if (completed.consumer,completed.spare)!=(self.consumer,self.producer){return Err(Error::State);}
        self.consumer=next(self.consumer);self.producer=next(self.producer);Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn desc(address:u32,len:usize)->[u8;16]{let mut d=[0;16];d[..4].copy_from_slice(&address.to_le_bytes());d[4..8].copy_from_slice(&((3u32<<30)|((len as u32)<<16)).to_le_bytes());d}
    #[test]fn runtime_mcu_requires_both_observations_and_exact_slot(){
        let c=Cursor::new();let d=desc(0x1000,36);
        assert!(c.complete(511,0,d,0x1000).unwrap().is_none());
        assert!(c.complete(511,1,[0;16],0x1000).unwrap().is_none());
        for (cpu,dma) in [(0,1),(511,512)]{assert!(matches!(c.complete(cpu,dma,d,0x1000),Err(Error::Index)));}
        assert!(matches!(c.complete(511,1,d,0x2000),Err(Error::Descriptor)));
        for len in [0,2049,16383]{assert!(matches!(c.complete(511,1,desc(0x1000,len),0x1000),Err(Error::Descriptor)));}
        for bad in [1<<12,1<<14,1<<30]{let mut v=d;let x=u32::from_le_bytes(v[4..8].try_into().unwrap())^bad;v[4..8].copy_from_slice(&x.to_le_bytes());assert!(matches!(c.complete(511,1,v,0x1000),Err(Error::Descriptor)));}
    }
    #[test]fn runtime_mcu_owns_spare_and_wraps_only_after_commit(){
        let mut c=Cursor::new();
        for i in 0..1025{let consumer=(i%512)as u16;let spare=(consumer+511)%512;assert_eq!(c.consumer(),consumer);let t=c.complete(spare.into(),u32::from(next(consumer)),desc(0x1000,36),0x1000).unwrap().unwrap();assert_eq!((t.consumer(),t.spare(),t.length(),t.next_producer()),(consumer,spare,36,next(spare)));c.commit(t).unwrap();}
        let bad=Completed{consumer:2,spare:0,len:36};assert_eq!(c.commit(bad),Err(Error::State));
    }
}
