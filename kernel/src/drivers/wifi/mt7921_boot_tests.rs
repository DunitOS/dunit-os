use super::*;
use super::super::{rx::{BootIo,Posted,RING_COUNT,RX_BYTES},tx::{TxIo,Frame,RingLayout}};
use std::vec::Vec;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum Fault { Io }

struct Model {
    time:u64,
    ready:u32,
    ready_reads:usize,
    patch_acquire:u8,
    patch_finish:u8,
    patch_release:u8,
    hold_fw:bool,
    auto_reply:bool,
    enabled:bool,
    stopped:bool,
    wm:[u16;2],
    fw:[u16;2],
    control:Vec<Vec<u8>>,
    payload:Vec<u8>,
    staged_tx:Option<(tx::Queue,Vec<u8>)>,
    desc:[[u8;16];8],
    posted:[bool;8],
    stage:[bool;8],
    rx_buf:[Vec<u8>;8],
    rx_prod:u8,
    rx_dma:u8,
    rx_pub:usize,
    rx_copy:usize,
    bad_rx_init:bool,
    fail_rx_publish:bool,
    start_on_alternate:bool,
    alternate:Vec<Vec<u8>>,
    cap_reply:bool,
}

impl Model {
    fn new()->Self {
        Self {time:0,ready:0,ready_reads:0,patch_acquire:2,patch_finish:0,patch_release:3,hold_fw:false,auto_reply:true,enabled:false,stopped:false,
            wm:[0;2],fw:[0;2],control:Vec::new(),payload:Vec::new(),staged_tx:None,
            desc:[[0;16];8],posted:[false;8],stage:[false;8],
            rx_buf:core::array::from_fn(|_|Vec::new()),rx_prod:0,rx_dma:0,rx_pub:0,rx_copy:0,
            bad_rx_init:false,fail_rx_publish:false,start_on_alternate:false,alternate:Vec::new(),cap_reply:true}
    }

    fn ring(&mut self, q:tx::Queue)->&mut [u16;2] {match q{tx::Queue::Wm=>&mut self.wm,tx::Queue::Firmware=>&mut self.fw}}

    fn inject(&mut self, bytes:&[u8]) {
        let i=usize::from(self.rx_dma);
        assert!(self.posted[i]);
        assert_eq!(u32::from_le_bytes(self.desc[i][4..8].try_into().unwrap())>>31,0);
        self.rx_buf[i].extend_from_slice(bytes);
        let ctrl=(1u32<<31)|(1<<30)|((bytes.len() as u32)<<16);
        self.desc[i][4..8].copy_from_slice(&ctrl.to_le_bytes());
        self.rx_dma=(self.rx_dma+1)%RING_COUNT;
    }

    fn cmd_reply(&mut self, seq:u8,cid:u8,body:&[u8]) {
        if cid==0x8a {if self.cap_reply{self.alternate.push(super::super::capability::tests::fixture(seq));}return;}
        let (eid,status)=match cid {
            0x10 if body[0]==1=>(4,self.patch_acquire),
            0x10=>(4,self.patch_release),
            0x07=>(6,self.patch_finish),
            1|5|2=>(1,0),
            _=>panic!("unsupported fixture command"),
        };
        if cid==2&&self.start_on_alternate{self.alternate.push(event(eid,seq,status).to_vec());}else{self.inject(&event(eid,seq,status));}
    }
}

fn event(eid:u8,seq:u8,status:u8)->[u8;36] {
    let mut b=[0;36];
    b[..4].copy_from_slice(&((7u32<<27)|36).to_le_bytes());
    b[24..26].copy_from_slice(&12u16.to_le_bytes());
    b[28]=eid;b[29]=seq;b[32]=status;b
}

impl TxIo for Model {
    type Error=Fault;
    fn initialize(&mut self,ring:&RingLayout)->Result<(u32,u32),Fault> {
        assert!(!self.enabled);assert_ne!(ring.descriptor_base(),0);assert_ne!(ring.buffer_base(),0);
        assert_eq!(ring.queue.ring_id(),if ring.queue==tx::Queue::Wm{17}else{16});
        Ok((0,0))
    }
    fn stage(&mut self,frame:&Frame,bytes:&[u8])->Result<(),Fault> {
        assert!(self.enabled);
        assert_eq!(frame.index,self.ring(frame.queue)[0]);
        assert!(self.staged_tx.is_none());
        assert_ne!(frame.descriptor_address,0);
        assert_eq!(u32::from_le_bytes(frame.descriptor[..4].try_into().unwrap()),frame.buffer);
        self.staged_tx=Some((frame.queue,bytes.to_vec()));Ok(())
    }
    fn publish(&mut self,q:tx::Queue,producer:u16)->Result<(),Fault> {
        let (which,bytes)=self.staged_tx.take().unwrap();assert_eq!(q,which);
        let hold=self.hold_fw && q==tx::Queue::Firmware;
        let ring=self.ring(q);assert_eq!(producer,(ring[0]+1)%q.descriptors());
        ring[0]=producer;if !hold {ring[1]=producer;}
        if q==tx::Queue::Wm {
            let cid=bytes[36];let seq=bytes[39];
            if cid==0x8a{assert_eq!(bytes.len(),64);assert_eq!(bytes[38],1);}else{assert!(bytes.len()>=68 && bytes.len()<=76);}
            assert_eq!(bytes[37],0xa0);
            if self.auto_reply {self.cmd_reply(seq,cid,&bytes[64..]);}
            self.control.push(bytes);
        } else {
            assert!(!bytes.is_empty() && bytes.len()<=4096);
            self.payload.extend(bytes);
        }
        Ok(())
    }
    fn consumed(&mut self,q:tx::Queue)->Result<u32,Fault>{Ok(self.ring(q)[1].into())}
    fn stop_and_verify(&mut self)->Result<(),Fault>{self.enabled=false;self.stopped=true;Ok(())}
}

impl BootIo for Model {
    fn initialize_rx(&mut self,layout:&rx::Layout)->Result<(u32,u32),Fault>{
        assert!(!self.enabled);assert_ne!(layout.descriptor_base(),0);assert_ne!(layout.buffer_base(),0);
        Ok((0,u32::from(self.bad_rx_init)))
    }
    fn stage_rx(&mut self,desc:&Posted)->Result<(),Fault>{
        let i=usize::from(desc.index);assert!(!self.posted[i]);
        assert_eq!(desc.address,0x50_0000+u32::from(desc.index)*RX_BYTES as u32);
        assert_eq!(desc.descriptor_address,0x60_0000+u32::from(desc.index)*16);
        assert_eq!(&desc.bytes[..4],&desc.address.to_le_bytes());
        assert_eq!(&desc.bytes[4..8],&((RX_BYTES as u32)<<16).to_le_bytes());
        assert_eq!(&desc.bytes[8..],&[0;8]);
        self.desc[i]=desc.bytes;self.stage[i]=true;Ok(())
    }
    fn publish_rx(&mut self,producer:u8)->Result<(),Fault>{
        while self.rx_prod!=producer {
            let i=usize::from(self.rx_prod);assert!(self.stage[i]);assert!(!self.posted[i]);
            self.stage[i]=false;self.posted[i]=true;self.rx_prod=(self.rx_prod+1)%RING_COUNT;
        }
        self.rx_pub+=1;
        if self.fail_rx_publish {Err(Fault::Io)}else{Ok(())}
    }
    fn begin_boot_dma(&mut self)->Result<(),Fault>{
        assert!(!self.enabled);assert_eq!(self.rx_prod,7);assert!(!self.posted[7]);
        self.enabled=true;Ok(())
    }
    fn read_rx_desc(&mut self,index:u8)->Result<[u8;16],Fault>{
        assert!(self.posted[usize::from(index)]);Ok(self.desc[usize::from(index)])
    }
    fn copy_rx(&mut self,index:u8,out:&mut[u8])->Result<(),Fault>{
        let i=usize::from(index);assert!(self.posted[i]);
        assert_eq!(self.rx_buf[i].len(),out.len());
        out.copy_from_slice(&self.rx_buf[i]);self.rx_buf[i].clear();
        self.posted[i]=false;self.rx_copy+=1;Ok(())
    }
    fn poll_alternate_mcu(&mut self,out:&mut[u8;RX_BYTES])->Result<Option<usize>,Fault>{
        if self.alternate.is_empty(){return Ok(None);}let b=self.alternate.remove(0);assert!(b.len()<=out.len());out[..b.len()].copy_from_slice(&b);Ok(Some(b.len()))
    }
    fn now_ms(&self)->u64{self.time}
    fn conn_on_misc(&mut self)->Result<u32,Fault>{self.ready_reads+=1;Ok(self.ready)}
}

fn tx_layout()->tx::Layout{tx::Layout::new(0x10_0000,0x20_0000,0x30_0000,0x40_0000).unwrap()}
fn boot<'a>(patch:&'a[u8],wm:&'a[u8],model:Model)->Boot<'a,Model>{
    Boot::new(patch,wm,tx_layout(),0x60_0000,0x50_0000,model).ok().unwrap()
}

fn step_to_wait_ready(b:&mut Boot<'_,Model>,limit:usize) {
    for _ in 0..limit {
        if b.phase==Phase::AwaitReady{return;}
        b.transport.backend().time+=1;
        assert_ne!(b.step().unwrap(),Progress::ReadyObserved);
    }
    panic!("boot fixture did not reach READY poll");
}

fn close(mut b:Boot<'_,Model>)->Model {
    b.retire().unwrap();
    assert_eq!(b.retire(),Err(Error::State));
    let (_,io)=b.into_retired().ok().unwrap();
    assert!(io.stopped);io
}

#[test]
fn mt7921_boot_wire_golden_and_envelope_gate() {
    let (frame,len)=control_frame(0x10,3,&1u32.to_le_bytes());
    assert_eq!(len,68);
    assert_eq!(&frame[..8],&[68,0,0,0x41,0,0,1,0x80]);
    assert!(frame[8..32].iter().all(|x|*x==0));
    assert_eq!(&frame[32..40],&[36,0,0,0x80,0x10,0xa0,3,3]);
    assert!(frame[40..64].iter().all(|x|*x==0));
    assert_eq!(&frame[64..68],&[1,0,0,0]);
    let e=event(4,3,2);
    for n in 0..36 {
        assert_eq!(response(&e[..n],Command::Acquire,3),Err(()));
    }
    assert_eq!(response(&e,Command::Acquire,3),Ok(Some(2)));
    for (eid,seq) in [(0,3),(1,3),(4,2),(4,0),(7,3)] {
        assert_eq!(response(&event(eid,seq,2),Command::Acquire,3),Ok(None));
    }
    let mut e=e;e[30]=4;
    assert_eq!(response(&e,Command::Acquire,3),Ok(None));
    e=event(4,3,2);e[2]=1;
    assert_eq!(response(&e,Command::Acquire,3),Ok(None));
    assert_eq!(response(&event(6,5,0),Command::Finish,5),Ok(Some(0)));
    assert_eq!(response(&event(1,5,0x87),Command::Init,5),Ok(None));
}

#[test]
fn mt7921_boot_rx_layout_and_faults_keep_session_closed() {
    assert!(rx::Layout::new(&tx_layout(),0x20_0000,0x50_0000).is_none());
    assert!(rx::Layout::new(&tx_layout(),0x60_0000,0x4f_f000).is_none());
    assert!(rx::Layout::new(&tx_layout(),0x50_0000,0x50_0000).is_none());
    assert!(rx::Layout::new(&tx_layout(),0x60_0000,0xffff_d000).is_none());
    let p=super::super::tests::patch();let w=super::super::tests::wm();
    let mut m=Model::new();m.bad_rx_init=true;
    let mut b=boot(&p,&w,m);
    assert_eq!(b.initialize(),Err(Error::Rx(rx::Error::InitialIndex)));
    assert_eq!(b.step(),Err(Error::State));close(b);
    for fault in 0..4 {
        let mut b=boot(&p,&w,Model::new());b.initialize().unwrap();b.step().unwrap();
        let m=b.transport.backend();
        match fault {
            0=>m.desc[0][0]^=1,
            1=>m.desc[0][7]&=!0x40, // multi-fragment
            2=>m.desc[0][7]|=0x20, // lengths above RX slot
            3=>m.desc[0][5]|=0x40, // dropped
            _=>unreachable!(),
        }
        let result=b.step();
        assert_eq!(result,Err(Error::Rx(rx::Error::Descriptor)),"case {fault}");
        assert_eq!(b.transport.backend().rx_copy,0);
        assert_eq!(b.step(),Err(Error::State));close(b);
    }
    let mut b=boot(&p,&w,Model::new());b.initialize().unwrap();b.step().unwrap();
    b.transport.backend().fail_rx_publish=true;
    assert_eq!(b.step(),Err(Error::Rx(rx::Error::Io(Fault::Io))));
    assert_eq!(b.transport.backend().rx_copy,1);
    assert_eq!(b.step(),Err(Error::State));close(b);
}

#[test]
fn mt7921_boot_rejects_spurious_and_delayed_rx_before_scatter() {
    let p=super::super::tests::patch();let w=super::super::tests::wm();
    let mut m=Model::new();m.auto_reply=false;
    let mut b=boot(&p,&w,m);b.initialize().unwrap();b.step().unwrap();
    // Ring has posted buffers but no DDONE: never touch their payload.
    assert_eq!(b.step(),Ok(Progress::Waiting));
    assert_eq!(b.transport.backend().rx_copy,0);
    for (eid,seq) in [(4,2),(1,1),(4,0)] {
        b.transport.backend().inject(&event(eid,seq,2));
        assert_eq!(b.step(),Ok(Progress::Waiting));
        assert!(b.transport.backend().payload.is_empty());
    }
    b.transport.backend().inject(&event(4,1,2));
    assert_eq!(b.step(),Ok(Progress::Advanced));assert_eq!(b.phase,Phase::Patch);
    assert_eq!(b.step(),Ok(Progress::Advanced));
    assert_eq!(b.pending.as_ref().unwrap().sequence,2);
    // Duplicate semaphore reply cannot match init even if sequence matches.
    b.transport.backend().inject(&event(4,2,2));
    assert_eq!(b.step(),Ok(Progress::Waiting));assert!(b.transport.backend().payload.is_empty());
    b.transport.backend().inject(&event(1,2,0));
    assert_eq!(b.step(),Ok(Progress::Advanced));assert!(b.transport.backend().payload.is_empty());
    assert_eq!(b.step(),Ok(Progress::Advanced));
    assert_eq!(b.transport.backend().payload.len(),4);
    close(b);
}

#[test]
fn mt7921_boot_patch_lifecycle_and_ready_requires_fresh_register() {
    let p=super::super::tests::patch();let w=super::super::tests::wm();
    for acquire in [1,2] {
        let mut m=Model::new();m.patch_acquire=acquire;
        let mut b=boot(&p,&w,m);b.initialize().unwrap();step_to_wait_ready(&mut b,80);
        // Actual readiness in the fixture needs the register mock; neither
        // TX completion nor MCU FW_START ack advances on its own.
        for value in [0,1,2] {
            b.transport.backend().ready=value;
            assert_eq!(b.step(),Ok(Progress::Waiting));
        }
        b.transport.backend().ready=3;
        assert_eq!(b.step(),Ok(Progress::ReadyObserved));
        assert_eq!(b.step(),Err(Error::State));
        let m=close(b);
        let ids=m.control.iter().map(|b|b[36]).collect::<Vec<_>>();
        let seq=m.control.iter().map(|b|b[39]).collect::<Vec<_>>();
        assert_eq!(seq,(1..=ids.len() as u8).collect::<Vec<_>>());
        if acquire==2 {
            assert_eq!(ids,[0x10,1,1,7,0x10,1,2]);
            assert_eq!(m.payload.len(),16);
        }else {
            assert_eq!(ids,[0x10,1,2]);assert_eq!(m.payload.len(),4);
        }
        assert_eq!(m.ready_reads,6);
    }
}

#[test]
fn mt7921_boot_status_timeout_and_stale_ready_are_terminal() {
    let p=super::super::tests::patch();let w=super::super::tests::wm();
    let mut m=Model::new();m.ready=3;
    let mut b=boot(&p,&w,m);
    assert_eq!(b.initialize(),Err(Error::StaleReady));
    assert!(!b.transport.backend().enabled);
    assert!(b.transport.backend().control.is_empty());close(b);

    let mut m=Model::new();m.patch_acquire=0;
    let mut b=boot(&p,&w,m);b.initialize().unwrap();b.step().unwrap();
    assert_eq!(b.step(),Err(Error::Status(0)));assert!(b.transport.backend().payload.is_empty());close(b);

    let mut m=Model::new();m.auto_reply=false;
    let mut b=boot(&p,&w,m);b.initialize().unwrap();b.step().unwrap();
    b.transport.backend().time=3000;
    assert_eq!(b.step(),Err(Error::Timeout));close(b);
    let mut b=boot(&p,&w,Model::new());b.initialize().unwrap();
    step_to_wait_ready(&mut b,80);
    b.transport.backend().time+=1500;
    assert_eq!(b.step(),Err(Error::Timeout));close(b);

    let mut b=boot(&p,&w,Model::new());b.initialize().unwrap();
    while b.phase!=Phase::Start {b.step().unwrap();}
    b.transport.backend().ready=3;
    assert_eq!(b.step(),Err(Error::StaleReady));close(b);
    let mut b=boot(&p,&w,Model::new());b.initialize().unwrap();
    step_to_wait_ready(&mut b,80);b.transport.backend().ready=u32::MAX;
    assert_eq!(b.step(),Err(Error::Register));close(b);
}

#[test]
fn mt7921_boot_waits_for_dma_reclaim_and_refuses_bad_patch_lifecycle() {
    let p=super::super::tests::patch();let w=super::super::tests::wm();
    let mut m=Model::new();m.hold_fw=true;
    let mut b=boot(&p,&w,m);b.initialize().unwrap();
    for _ in 0..5 {assert_eq!(b.step(),Ok(Progress::Advanced));}
    assert_eq!(b.transport.occupied(tx::Queue::Firmware),1);
    let controls=b.transport.backend().control.len();
    assert_eq!(controls,2);
    for _ in 0..3 {
        assert_eq!(b.step(),Ok(Progress::Waiting));
        assert_eq!(b.transport.backend().control.len(),controls);
    }
    let fw=b.transport.backend().fw[0];
    b.transport.backend().fw[1]=fw;
    b.transport.backend().hold_fw=false;
    assert_eq!(b.step(),Ok(Progress::Advanced));
    assert_eq!(b.step(),Ok(Progress::Advanced));
    assert_eq!(b.transport.backend().control.len(),controls+1);
    close(b);

    for finish_fault in [true,false]{
        let mut m=Model::new();
        if finish_fault {m.patch_finish=1;}else{m.patch_release=0;}
        let mut b=boot(&p,&w,m);b.initialize().unwrap();
        let err=(0..60).find_map(|_|b.step().err()).expect("fixture failure");
        assert_eq!(err,Error::Status(u8::from(finish_fault)));
        let m=close(b);
        assert!(m.control.iter().all(|c|c[36]!=2)); // no WM start
        assert_eq!(m.payload.len(),12); // no WM payload
    }
}

#[test]
fn mt7921_boot_sequence_capacity_and_frozen_clock_are_bounded() {
    // More than 15 commands would wrap the ROM response sequence. Reject
    // even a structurally valid patch before any device initialization.
    const N:usize=12;
    let header=96;let table=header+N*64;
    let mut p=std::vec![0;table+N];
    p[44..48].copy_from_slice(&(N as u32).to_be_bytes());
    for i in 0..N {
        let r=&mut p[header+i*64..][..64];
        for (off,value) in [(0,2u32),(4,(table+i) as u32),(8,1),(12,0x1000+i as u32),(16,1)] {
            r[off..off+4].copy_from_slice(&value.to_be_bytes());
        }
    }
    let w=super::super::tests::wm();
    assert!(matches!(Boot::new(&p,&w,tx_layout(),0x60_0000,0x50_0000,Model::new()),
        Err(BuildError::SequenceCapacity)));
    let p=super::super::tests::patch();
    let mut m=Model::new();m.auto_reply=false;
    let mut b=boot(&p,&w,m);b.initialize().unwrap();b.step().unwrap();
    // Even if monotonic time stalls, bounded polling terminates the session.
    for _ in 0..WAIT_POLLS {assert_eq!(b.step(),Ok(Progress::Waiting));}
    assert_eq!(b.step(),Err(Error::Timeout));close(b);
}

/// Invoked by the existing separately pinned firmware-pair test. The model
/// supplies explicit synthetic RX and register observations, never a claim
/// of real device READY. Compare all official bytes and full command order.
pub(crate) fn exact_pair(patch:&[u8],wm:&[u8]) {
    let mut b=boot(patch,wm,Model::new());b.initialize().unwrap();
    step_to_wait_ready(&mut b,350);
    assert_eq!(b.step(),Ok(Progress::Waiting));
    b.transport.backend().ready=3;
    assert_eq!(b.step(),Ok(Progress::ReadyObserved));
    let m=close(b);
    assert_eq!(m.control.iter().map(|b|b[36]).collect::<Vec<_>>(),
        [0x10,5,7,0x10,1,1,1,1,2]);
    assert_eq!(m.control.iter().map(|b|b[39]).collect::<Vec<_>>(),(1..=9).collect::<Vec<_>>());
    assert_eq!(m.control[0][64..68],[1,0,0,0]);
    assert_eq!(m.control[3][64..68],[0,0,0,0]);
    assert_eq!(m.control[8][64..72],[1,0,0,0,0,0x50,0x91,0]);
    assert_eq!(m.payload.len(),794880);
    assert_eq!(&m.payload[..92032],&patch[160..92192]);
    assert_eq!(&m.payload[92032..],&wm[..702848]);
    assert_eq!(m.rx_copy,9);
    assert_eq!(m.rx_pub,10); // initial ring + 9 replies, wrap
}

#[test]
fn actual_state_requires_ready_then_one_read_only_capability_request(){
    let patch=super::super::tests::patch();let wm=super::super::tests::wm();let mut m=Model::new();m.start_on_alternate=true;
    let mut b=boot(&patch,&wm,m);assert_eq!(b.request_capabilities(),Err(Error::State));b.initialize().unwrap();step_to_wait_ready(&mut b,1000);
    assert_eq!(b.request_capabilities(),Err(Error::State));b.transport.backend().ready=3;assert_eq!(b.step(),Ok(Progress::ReadyObserved));
    b.request_capabilities().unwrap();assert_eq!(b.request_capabilities(),Err(Error::State));let seq=b.cap_seq.unwrap();
    assert_eq!(b.transport.backend().control.last().unwrap()[36],0x8a);assert_eq!(b.transport.backend().control.last().unwrap()[39],seq);
    let cap=b.poll_capabilities().unwrap().unwrap();assert_eq!(cap.mac,[2,3,4,5,6,7]);assert!(cap.band_2g&&cap.band_5g&&cap.band_6g);assert_eq!(b.poll_capabilities(),Err(Error::State));let m=close(b);assert!(m.alternate.is_empty());
}
#[test]
fn capability_timeout_or_ready_loss_quarantines_and_never_retries(){
    let patch=super::super::tests::patch();let wm=super::super::tests::wm();
    for lose in [false,true]{let mut m=Model::new();m.cap_reply=false;let mut b=boot(&patch,&wm,m);b.initialize().unwrap();step_to_wait_ready(&mut b,1000);b.transport.backend().ready=3;assert_eq!(b.step(),Ok(Progress::ReadyObserved));b.request_capabilities().unwrap();
        if lose{b.transport.backend().ready=0;assert_eq!(b.poll_capabilities(),Err(Error::StaleReady));}
        else{assert_eq!(b.poll_capabilities(),Ok(None));b.transport.backend().time+=PHASE_MS;assert_eq!(b.poll_capabilities(),Err(Error::Timeout));}
        assert_eq!(b.request_capabilities(),Err(Error::State));assert_eq!(b.poll_capabilities(),Err(Error::State));let m=close(b);assert_eq!(m.control.iter().filter(|x|x[36]==0x8a).count(),1);
    }
}

/// Exact official 7922 image bytes with explicit synthetic transport; no real ASIC proof.
pub(crate) fn exact_7922_pair(patch:&[u8],wm:&[u8]){
    let mut m=Model::new();m.start_on_alternate=true;let mut b=boot(patch,wm,m);b.initialize().unwrap();step_to_wait_ready(&mut b,500);assert_eq!(b.step(),Ok(Progress::Waiting));b.transport.backend().ready=3;assert_eq!(b.step(),Ok(Progress::ReadyObserved));b.request_capabilities().unwrap();assert!(b.poll_capabilities().unwrap().is_some());let m=close(b);
    assert_eq!(m.control.iter().map(|b|b[36]).collect::<Vec<_>>(),[0x10,5,7,0x10,1,1,1,1,1,2,0x8a]);assert_eq!(m.control.iter().map(|b|b[39]).collect::<Vec<_>>(),(1..=11).collect::<Vec<_>>());assert_eq!(m.control[9][64..72],[1,0,0,0,0,0xb0,0x91,0]);assert_eq!(m.control[10].len(),64);assert_eq!(m.payload.len(),908496);assert_eq!(&m.payload[..137472],&patch[160..137632]);assert_eq!(&m.payload[137472..],&wm[..771024]);assert!(m.alternate.is_empty());
}
