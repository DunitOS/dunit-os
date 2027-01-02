use super::*;
use std::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure { Init, Stage, Publish, Consumer, Stop }

struct ModelRing {
    slots: Vec<Option<Vec<u8>>>,
    desc: Vec<[u8;16]>,
    producer: u16,
    dma: u16,
    publications: usize,
}

impl ModelRing {
    fn new(queue: Queue) -> Self {
        Self {
            slots: (0..queue.descriptors()).map(|_|None).collect(),
            desc: (0..queue.descriptors()).map(|_|[0;16]).collect(),
            producer: 0, dma: 0, publications: 0,
        }
    }

    fn consume(&mut self, n: u16) -> Vec<u8> {
        let mut bytes=Vec::new();
        for _ in 0..n {
            assert_ne!(self.dma,self.producer);
            bytes.extend(self.slots[usize::from(self.dma)].take().unwrap());
            self.dma=(self.dma+1) % (self.slots.len() as u16);
        }
        bytes
    }
}

struct Model {
    fw: ModelRing,
    wm: ModelRing,
    fail: Option<Failure>,
    bad_init: bool,
    bad_consumer: Option<u32>,
    stops: usize,
    initialized: Vec<Queue>,
    dropped: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
}

impl Model {
    fn new() -> Self {
        Self { fw:ModelRing::new(Queue::Firmware), wm:ModelRing::new(Queue::Wm),
               fail:None, bad_init:false, bad_consumer:None, stops:0, initialized:Vec::new(), dropped:None }
    }

    fn ring(&mut self, queue:Queue) -> &mut ModelRing {
        match queue {Queue::Firmware=>&mut self.fw,Queue::Wm=>&mut self.wm}
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        if let Some(counter)=&self.dropped {
            counter.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
        }
    }
}

impl TxIo for Model {
    type Error=Failure;

    fn initialize(&mut self, ring:&RingLayout) -> Result<(u32,u32),Failure> {
        self.initialized.push(ring.queue);
        if self.fail==Some(Failure::Init) {return Err(Failure::Init);}
        let q=self.ring(ring.queue);
        assert!(q.slots.iter().all(Option::is_none));
        for d in &mut q.desc {d[4..8].copy_from_slice(&0x80000000u32.to_le_bytes());}
        Ok((0,u32::from(self.bad_init)))
    }

    fn stage(&mut self, frame:&Frame, data:&[u8]) -> Result<(),Failure> {
        let fail=self.fail==Some(Failure::Stage);
        let q=self.ring(frame.queue);
        assert_eq!(frame.index,q.producer);
        let i=usize::from(frame.index);
        assert!(q.slots[i].is_none());
        if fail {
            // Partial staging without publication is still host-owned.
            q.desc[i]=[0xff;16];
            return Err(Failure::Stage);
        }
        assert_eq!(&frame.descriptor[..4],&frame.buffer.to_le_bytes());
        assert_eq!(u32::from_le_bytes(frame.descriptor[4..8].try_into().unwrap()),
                   0x40000000 | ((data.len() as u32)<<16));
        assert_eq!(&frame.descriptor[8..],&[0;8]);
        q.slots[i]=Some(data.to_vec());
        q.desc[i]=frame.descriptor;
        Ok(())
    }

    fn publish(&mut self, queue:Queue, next:u16) -> Result<(),Failure> {
        let q=self.ring(queue);
        assert!(q.slots[usize::from(q.producer)].is_some());
        assert_eq!(next,(q.producer+1)%(q.slots.len() as u16));
        q.producer=next;
        q.publications+=1;
        // Ambiguous failure: model it as already visible to the device.
        if self.fail==Some(Failure::Publish) {return Err(Failure::Publish);}
        Ok(())
    }

    fn consumed(&mut self, queue:Queue) -> Result<u32,Failure> {
        if self.fail==Some(Failure::Consumer) {return Err(Failure::Consumer);}
        Ok(self.bad_consumer.unwrap_or_else(||self.ring(queue).dma.into()))
    }

    fn stop_and_verify(&mut self) -> Result<(),Failure> {
        self.stops+=1;
        if self.fail==Some(Failure::Stop) {return Err(Failure::Stop);}
        Ok(())
    }
}

fn layout() -> Layout {Layout::new(0x10_0000,0x20_0000,0x30_0000,0x40_0000).unwrap()}
fn working() -> Transport<Model> {
    let mut t=Transport::new(layout(),Model::new());
    t.initialize().unwrap();t
}

#[test]
fn mt7921_tx_descriptor_single_buffer_golden_and_layout_boundaries() {
    let l=layout();
    let fw=l.ring(Queue::Firmware);
    let wm=l.ring(Queue::Wm);
    assert_eq!((fw.queue.ring_id(),wm.queue.ring_id()),(16,17));
    assert_eq!((fw.queue.descriptors(),wm.queue.descriptors()),(128,256));
    let frame=fw.frame(127,4096);
    assert_eq!(frame.descriptor_address,0x10_07f0);
    assert_eq!(frame.descriptor,[0,0xf0,0x27,0,0,0,0,0x50,0,0,0,0,0,0,0,0]);
    let frame=wm.frame(255,1);
    assert_eq!(frame.descriptor_address,0x30_0ff0);
    assert_eq!(frame.descriptor,[0,0xf0,0x4f,0,0,0,1,0x40,0,0,0,0,0,0,0,0]);

    for args in [(0,0x20_0000,0x30_0000,0x40_0000),
                 (1,0x20_0000,0x30_0000,0x40_0000),
                 (0x20_0000,0x20_0000,0x30_0000,0x40_0000),
                 (0x10_0000,0x20_0000,0x27_0000,0x40_0000),
                 (0x10_0000,0x20_0000,0x30_0000,0x27_f000),
                 (1u64<<32,0x20_0000,0x30_0000,0x40_0000),
                 (0x10_0000,0xfffc_0000,0x30_0000,0x40_0000),
                 (u64::MAX-4095,0x20_0000,0x30_0000,0x40_0000)] {
        assert!(Layout::new(args.0,args.1,args.2,args.3).is_none());
    }
    let top=Layout::new(0x10_0000,0xfff8_0000,0x30_0000,0x400000).unwrap();
    assert_eq!(top.ring(Queue::Firmware).frame(127,4096).buffer,0xfffff000);
}

#[test]
fn mt7921_tx_requires_fresh_indices_and_keeps_failures_unpublished() {
    let mut t=Transport::new(layout(),Model::new());
    assert_eq!(t.submit(Queue::Firmware,b"x"),Err(Error::Stopped));
    t.backend().bad_init=true;
    assert_eq!(t.initialize(),Err(Error::InitialState));
    assert_eq!(t.submit(Queue::Firmware,b"x"),Err(Error::Quarantined));
    assert_eq!(t.backend().fw.publications,0);
    assert_eq!(t.initialize(),Err(Error::InitialState));
    t.retire().unwrap();

    let mut broken=Transport::new(layout(),Model::new());
    broken.backend().fail=Some(Failure::Init);
    assert_eq!(broken.initialize(),Err(Error::Initialization(Failure::Init)));
    assert_eq!(broken.submit(Queue::Wm,b"x"),Err(Error::Quarantined));
    broken.backend().fail=None;
    broken.retire().unwrap();

    let mut t=working();
    assert_eq!(t.backend().initialized,[Queue::Firmware,Queue::Wm]);
    assert_eq!(t.submit(Queue::Firmware,b""),Err(Error::Length));
    assert_eq!(t.submit(Queue::Wm,&[0;4097]),Err(Error::Length));
    t.backend().fail=Some(Failure::Stage);
    assert_eq!(t.submit(Queue::Firmware,b"x"),Err(Error::Stage(Failure::Stage)));
    assert_eq!(t.occupied(Queue::Firmware),0);
    assert_eq!(t.backend().fw.publications,0);
    assert_eq!(t.backend().fw.desc[0],[0xff;16]);
    t.backend().fail=None;
    t.submit(Queue::Firmware,b"retry").unwrap();
    assert_eq!(t.occupied(Queue::Firmware),1);
    assert_eq!(t.backend().fw.consume(1),b"retry");
    assert_eq!(t.reclaim(Queue::Firmware),Ok(1));
    t.retire().unwrap();
}

#[test]
fn mt7921_tx_ring_capacity_wrap_and_independent_control_use() {
    let mut t=working();
    for x in 0..126u8 {t.submit(Queue::Firmware,&[x]).unwrap();}
    assert_eq!(t.occupied(Queue::Firmware),126);
    assert_eq!(t.submit(Queue::Firmware,b"full"),Err(Error::Backpressure));
    // WM remains independent, with its own 254 outstanding descriptor limit.
    for _ in 0..254 {t.submit(Queue::Wm,b"cmd").unwrap();}
    assert_eq!(t.submit(Queue::Wm,b"full"),Err(Error::Backpressure));
    assert_eq!(t.reclaim(Queue::Firmware),Ok(0));
    assert_eq!(t.backend().fw.consume(64),(0..64u8).collect::<Vec<_>>());
    assert_eq!(t.reclaim(Queue::Firmware),Ok(64));
    for _ in 0..64 {t.submit(Queue::Firmware,b"new").unwrap();}
    assert_eq!(t.occupied(Queue::Firmware),126);
    let got=t.backend().fw.consume(126);
    assert_eq!(&got[..62],&(64..126u8).collect::<Vec<_>>());
    assert!(got[62..].chunks_exact(3).all(|x|x==b"new"));
    assert_eq!(t.reclaim(Queue::Firmware),Ok(126));
    assert_eq!(t.reclaim(Queue::Firmware),Ok(0));
    assert_eq!(t.occupied(Queue::Firmware),0);
    assert_eq!(t.occupied(Queue::Wm),254);
    let got=t.backend().wm.consume(254);
    assert_eq!(got.len(),254*3);
    assert!(got.chunks_exact(3).all(|x|x==b"cmd"));
    assert_eq!(t.reclaim(Queue::Wm),Ok(254));
    t.retire().unwrap();
}

#[test]
fn mt7921_tx_invalid_consumer_quarantines_all_and_never_reuses() {
    for index in [2,127,128,u32::MAX] {
        let mut t=working();
        t.submit(Queue::Firmware,b"x").unwrap();
        t.backend().bad_consumer=Some(index);
        assert_eq!(t.reclaim(Queue::Firmware),Err(Error::InvalidConsumer));
        assert_eq!(t.occupied(Queue::Firmware),1);
        assert_eq!(t.submit(Queue::Wm,b"control"),Err(Error::Quarantined));
        assert_eq!(t.reclaim(Queue::Wm),Err(Error::Quarantined));
        assert_eq!(t.backend().wm.publications,0);
        t.retire().unwrap();
    }
    let mut t=working();
    t.submit(Queue::Firmware,b"x").unwrap();
    t.backend().fw.consume(1);
    t.reclaim(Queue::Firmware).unwrap();
    t.submit(Queue::Firmware,b"y").unwrap();
    t.backend().bad_consumer=Some(0); // stale backward index
    assert_eq!(t.reclaim(Queue::Firmware),Err(Error::InvalidConsumer));
    assert_eq!(t.occupied(Queue::Firmware),1);
    t.retire().unwrap();
    let mut t=working();
    t.backend().fail=Some(Failure::Consumer);
    assert_eq!(t.reclaim(Queue::Firmware),Err(Error::Consumer(Failure::Consumer)));
    assert_eq!(t.submit(Queue::Wm,b"x"),Err(Error::Quarantined));
    t.backend().fail=None;
    t.retire().unwrap();
}

#[test]
fn mt7921_tx_ambiguous_publication_stop_failure_and_retirement() {
    let mut t=working();
    t.backend().fail=Some(Failure::Publish);
    assert_eq!(t.submit(Queue::Firmware,b"maybe"),Err(Error::UncertainPublication(Failure::Publish)));
    assert_eq!(t.occupied(Queue::Firmware),1);
    assert_eq!(t.backend().fw.publications,1);
    assert_eq!(t.submit(Queue::Wm,b"no"),Err(Error::Quarantined));
    assert_eq!(t.reclaim(Queue::Firmware),Err(Error::Quarantined));
    t=t.into_retired().err().unwrap();
    t.backend().fail=Some(Failure::Stop);
    assert_eq!(t.retire(),Err(Error::Stop(Failure::Stop)));
    t=t.into_retired().err().unwrap();
    assert_eq!(t.backend().fw.slots[0].as_deref(),Some(&b"maybe"[..]));
    t.backend().fail=None;
    t.retire().unwrap();
    assert_eq!(t.submit(Queue::Firmware,b"no"),Err(Error::Stopped));
    assert_eq!(t.initialize(),Err(Error::InitialState));
    let (l,io)=t.into_retired().ok().unwrap();
    assert_eq!(l,layout());
    assert_eq!(io.stops,2);
}

#[test]
fn mt7921_tx_drop_retains_unverified_backend_and_releases_retired() {
    use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
    let drops=Arc::new(AtomicUsize::new(0));
    // Fresh, never initialized backend can drop normally.
    let mut fresh=Model::new();fresh.dropped=Some(drops.clone());
    drop(Transport::new(layout(),fresh));
    assert_eq!(drops.load(Ordering::SeqCst),1);
    let mut t=working();
    t.backend().dropped=Some(drops.clone());
    t.submit(Queue::Firmware,b"in flight").unwrap();
    t.backend().fail=Some(Failure::Stop);
    assert_eq!(t.retire(),Err(Error::Stop(Failure::Stop)));
    drop(t);
    assert_eq!(drops.load(Ordering::SeqCst),1);
    let mut t=working();
    t.backend().dropped=Some(drops.clone());
    t.retire().unwrap();
    drop(t);
    assert_eq!(drops.load(Ordering::SeqCst),2);
}

/// Called by the pinned official-pair runner, which validates image hashes.
/// Witness actual scatter slices through the same bounded queue abstraction.
/// This is an in-memory adapter, not DMA or a chip response.
pub(crate) fn exact_pair(patch:&[u8],wm:&[u8]) {
    use super::super::transfer::Plan;
    let patch_plan=Plan::patch(patch).unwrap();
    let wm_plan=Plan::wm(wm).unwrap();
    let mut t=working();
    let mut got=Vec::new();
    for plan in [&patch_plan,&wm_plan] {
        for r in plan.regions() {
            // Previous host-only region submission primitive provides the
            // validated scatter cursor. ACK here is a test witness only.
            let p=r.begin(1).unwrap().try_queue(|_|Ok::<_,()>(())).ok().unwrap();
            let mut s=p.on_init_response(1).ok().unwrap();
            loop {
                match s.try_queue(|data|t.submit(Queue::Firmware,data)) {
                    Ok(true)=>{},
                    Ok(false)=>break,
                    Err(Error::Backpressure)=>{
                        assert_eq!(t.occupied(Queue::Firmware),126);
                        got.extend(t.backend().fw.consume(64));
                        assert_eq!(t.reclaim(Queue::Firmware),Ok(64));
                    }
                    Err(e)=>panic!("unexpected fixture result {e:?}"),
                }
            }
        }
    }
    let tail=t.occupied(Queue::Firmware);
    got.extend(t.backend().fw.consume(tail));
    assert_eq!(t.reclaim(Queue::Firmware),Ok(tail));
    assert_eq!(t.occupied(Queue::Firmware),0);
    assert_eq!(t.backend().fw.publications,196);
    assert_eq!(got.len(),92032+702848);
    assert_eq!(&got[..92032],&patch[160..92192]);
    assert_eq!(&got[92032..],&wm[..702848]);
    t.retire().unwrap();
    assert!(t.into_retired().is_ok());
}
