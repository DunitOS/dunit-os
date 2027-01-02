//! Test-gated MT7921 PCIe ROM/WM boot coordinator.
//! No physical backend or device call site. Firmware plans, DMA ownership,
//! MCU acknowledgements and observed READY all remain distinct.

use super::{transfer::{PendingInit, Plan, Scatter}, tx, rx, capability};

const TXD_BYTES: usize = 64;
const PHASE_MS: u64 = 3000; // MT7921 PCI MCU response window
const READY_MS: u64 = 1500;
const BOOT_MS: u64 = 30_000;
const WAIT_POLLS: u32 = 65_536;
const READY_BITS: u32 = 3;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum Command { Acquire, Init, Finish, Release, Start }

/// Legacy connac2 WM command TXD, unlike raw FWDL scatter. Only the boot
/// commands are constructed by this module; no arbitrary runtime command API.
fn control_frame(id: u8, seq: u8, body:&[u8]) -> ([u8;TXD_BYTES+12],usize) {
    // All callers use fixed-size body (4/8/12) and a nonzero 4-bit seq.
    let mut bytes=[0;TXD_BYTES+12];
    let len=TXD_BYTES+body.len();
    let dw0=(len as u32)|(2<<23)|(0x20<<25); // command format, MCU port RX Q0
    let dw1=(1u32<<31)|(1<<16); // long format, command header
    bytes[..4].copy_from_slice(&dw0.to_le_bytes());
    bytes[4..8].copy_from_slice(&dw1.to_le_bytes());
    bytes[32..34].copy_from_slice(&((len-32) as u16).to_le_bytes());
    bytes[34..36].copy_from_slice(&0x8000u16.to_le_bytes()); // MCU_PQ_ID(1,0x20) = 0x8000
    bytes[36]=id; bytes[37]=0xa0; bytes[38]=3; bytes[39]=seq;
    // s2d_index H2N, ext cid/ack and all reserved fields are zero.
    bytes[TXD_BYTES..len].copy_from_slice(body);
    (bytes,len)
}

/// Demultiplex the current boot RX ring. DMA descriptor length is the actual
/// copied extent. Unknown EID/seq and unsolicited/non-MCU packets cannot
/// complete a pending request. Never read header bytes outside that extent.
fn response(packet:&[u8],kind:Command,seq:u8)->Result<Option<u8>,()> {
    if packet.len()<4 {return Err(());}
    let dw0=u32::from_le_bytes(packet[..4].try_into().unwrap());
    if dw0>>27!=7 || (dw0>>16)&15==1 {return Ok(None);}
    if packet.len()<36 {return Err(());}
    let eid=packet[28];let event_seq=packet[29];let option=packet[30];
    if option&4!=0 || event_seq==0 || event_seq!=seq {return Ok(None);}
    if eid!=6 && packet[32]==0x87 {return Ok(None);} // RATE_REPORT
    // Upstream identifies EID 1 as generic/init/start and EID 4 as patch
    // semaphore; 6 is the separately solicited branch in mt7921_mcu_rx_event.
    // Conservative boot envelope gate, not a claim of all firmware variants.
    let accepted=match kind {
        Command::Acquire|Command::Release=>eid==4,
        Command::Init|Command::Start=>eid==1,
        Command::Finish=>matches!(eid,1|6),
    };
    if !accepted {return Ok(None);}
    Ok(Some(match kind {Command::Acquire|Command::Release|Command::Finish=>packet[32],_=>0}))
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum Phase { Fresh, Acquire, Patch, Finish, Release, Wm, Start, AwaitReady, Ready, CapPending, CapComplete, Failed, Retired }

struct Pending<'a> {
    kind: Command,
    sequence: u8,
    init: Option<PendingInit<'a>>,
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum Progress { Advanced, Waiting, ReadyObserved }

#[derive(Debug,Eq,PartialEq)]
pub(crate) enum BuildError { Firmware(super::Error), Layout, SequenceCapacity }

#[derive(Debug,Eq,PartialEq)]
pub(crate) enum Error<E> {
    State,
    Tx(tx::Error<E>),
    Rx(rx::Error<E>),
    Io(E),
    Sequence,
    Envelope,
    Status(u8),
    Timeout,
    StaleReady,
    Register,
    Capability(capability::Error),
}

/// Own both validated image plans and the single exclusive DMA adapter.
/// One bounded operation per step. No synthetic evidence or implicit
/// retry/re-use after a fault. A failed session only permits retirement.
pub(crate) struct Boot<'a,B:rx::BootIo> {
    transport: tx::Transport<B>,
    rx: rx::Ring,
    patch: Plan<'a>,
    wm: Plan<'a>,
    phase: Phase,
    next_seq: u8,
    region: usize,
    pending: Option<Pending<'a>>,
    scatter: Option<Scatter<'a>>,
    began: u64,
    progress_at: u64,
    last_time: u64,
    waits: u32,
    cap_seq: Option<u8>,
}

impl<'a,B:rx::BootIo> Boot<'a,B> {
    pub(crate) fn new(patch:&'a [u8],wm:&'a [u8],tx_layout:tx::Layout,
        rx_desc:u64,rx_buf:u64,io:B)->Result<Self,BuildError> {
        let patch=Plan::patch(patch).map_err(BuildError::Firmware)?;
        let wm=Plan::wm(wm).map_err(BuildError::Firmware)?;
        let rx_layout=rx::Layout::new(&tx_layout,rx_desc,rx_buf).ok_or(BuildError::Layout)?;
        // Do not wrap a 4-bit sequence in boot: delayed duplicates from the
        // same session must not match a later command. Exact official pair
        // needs 9 commands. Larger candidate plans fail before device setup.
        if patch.regions().len()+wm.regions().len()+4>15 {
            return Err(BuildError::SequenceCapacity);
        }
        Ok(Self {transport:tx::Transport::new(tx_layout,io),rx:rx::Ring::new(rx_layout),
            patch,wm,phase:Phase::Fresh,next_seq:1,region:0,pending:None,scatter:None,
            began:0,progress_at:0,last_time:0,waits:0,cap_seq:None})
    }

    fn fail(&mut self) {
        self.phase=Phase::Failed;
        self.pending=None;
        self.scatter=None;self.cap_seq=None;
        self.transport.quarantine();
    }

    pub(crate) fn initialize(&mut self)->Result<(),Error<B::Error>> {
        if self.phase!=Phase::Fresh {return Err(Error::State);}
        let result=(||{
            self.transport.initialize().map_err(Error::Tx)?;
            // The owned device must not already report a prior WM READY.
            // Recheck immediately before the new FW_START command as well.
            if self.ready_word()? {return Err(Error::StaleReady);}
            self.rx.initialize(self.transport.backend()).map_err(Error::Rx)?;
            self.transport.backend().begin_boot_dma().map_err(Error::Io)?;
            let now=self.transport.backend().now_ms();
            self.began=now;self.progress_at=now;self.last_time=now;
            self.phase=Phase::Acquire;
            Ok(())
        })();
        if result.is_err(){self.fail();}
        result
    }

    fn enqueue(&mut self,id:u8,sequence:u8,body:&[u8])->Result<(),Error<B::Error>> {
        if sequence!=self.next_seq || !(1..=15).contains(&sequence) {return Err(Error::Sequence);}
        let (bytes,len)=control_frame(id,sequence,body);
        self.transport.submit(tx::Queue::Wm,&bytes[..len]).map_err(Error::Tx)
    }

    fn control(&mut self,kind:Command,id:u8,body:&[u8])->Result<Progress,Error<B::Error>> {
        let seq=self.next_seq;
        match self.enqueue(id,seq,body) {
            Ok(())=>{
                self.pending=Some(Pending {kind,sequence:seq,init:None});
                self.next_seq+=1;
                Ok(Progress::Advanced)
            }
            Err(Error::Tx(tx::Error::Backpressure))=>Ok(Progress::Waiting),
            Err(e)=>Err(e),
        }
    }

    fn handle_response(&mut self)->Result<Progress,Error<B::Error>> {
        let mut bytes=[0;rx::RX_BYTES];
        let len=match self.rx.poll(self.transport.backend(),&mut bytes).map_err(Error::Rx)? {
            Some(len)=>len,
            None if self.pending.as_ref().is_some_and(|p|p.kind==Command::Start)=>{
                // Firmware can move WM events to RX4 as FW_START completes.
                match self.transport.backend().poll_alternate_mcu(&mut bytes).map_err(Error::Io)?{
                    Some(n) if n<=bytes.len()=>n,Some(_)=>return Err(Error::Envelope),None=>return Ok(Progress::Waiting),
                }
            }
            None=>return Ok(Progress::Waiting),
        };
        let pending=self.pending.as_ref().ok_or(Error::State)?;
        let status=match response(&bytes[..len],pending.kind,pending.sequence).map_err(|_|Error::Envelope)? {
            None=>return Ok(Progress::Waiting),Some(status)=>status,
        };
        let pending=self.pending.take().ok_or(Error::State)?;
        match pending.kind {
            Command::Acquire=>match status {
                1=>self.phase=Phase::Wm, // patch already resident
                2=>self.phase=Phase::Patch,
                value=>return Err(Error::Status(value)),
            },
            Command::Init=>{
                let init=pending.init.ok_or(Error::State)?;
                self.scatter=Some(init.on_init_response(pending.sequence).map_err(|_|Error::Sequence)?);
            }
            Command::Finish=>{
                if status!=0 {return Err(Error::Status(status));}
                self.phase=Phase::Release;
            }
            Command::Release=>{
                if status!=3 {return Err(Error::Status(status));}
                self.phase=Phase::Wm;self.region=0;
            }
            Command::Start=>self.phase=Phase::AwaitReady,
        }
        Ok(Progress::Advanced)
    }

    fn regions(&mut self)->Result<Progress,Error<B::Error>> {
        let more=self.transport.reclaim(tx::Queue::Firmware).map_err(Error::Tx)?;
        if let Some(mut scatter)=self.scatter.take() {
            match scatter.try_queue(|data|self.transport.submit(tx::Queue::Firmware,data)) {
                Ok(true)=>{self.scatter=Some(scatter);return Ok(Progress::Advanced);}
                Ok(false)=>{
                    // A region's bytes cannot be re-used or the next init
                    // queued while its FWDL entries remain owned by DMA.
                    if self.transport.occupied(tx::Queue::Firmware)!=0 {
                        self.scatter=Some(scatter);
                        return Ok(if more==0 {Progress::Waiting}else{Progress::Advanced});
                    }
                    self.region+=1;
                    return Ok(Progress::Advanced);
                }
                Err(tx::Error::Backpressure)=>{
                    self.scatter=Some(scatter);
                    return Ok(if more==0 {Progress::Waiting}else{Progress::Advanced});
                }
                Err(e)=>return Err(Error::Tx(e)),
            }
        }
        let plan=if self.phase==Phase::Patch {&self.patch}else{&self.wm};
        let region=match plan.regions().get(self.region) {
            Some(region)=>*region,
            None=>{
                self.phase=if self.phase==Phase::Patch {Phase::Finish}else{Phase::Start};
                return Ok(Progress::Advanced);
            }
        };
        let seq=self.next_seq;
        let init=region.begin(seq).ok_or(Error::Sequence)?;
        match init.try_queue(|req| self.enqueue(req.command,req.sequence,&req.body)) {
            Ok(pending)=>{
                self.pending=Some(Pending {kind:Command::Init,sequence:seq,init:Some(pending)});
                self.next_seq+=1;
                Ok(Progress::Advanced)
            }
            Err((_,Error::Tx(tx::Error::Backpressure)))=>Ok(Progress::Waiting),
            Err((_,e))=>Err(e),
        }
    }

    fn ready_word(&mut self)->Result<bool,Error<B::Error>> {
        let word=self.transport.backend().conn_on_misc().map_err(Error::Io)?;
        if word==u32::MAX {return Err(Error::Register);}
        Ok(word&READY_BITS==READY_BITS)
    }

    fn advance(&mut self)->Result<Progress,Error<B::Error>> {
        self.transport.reclaim(tx::Queue::Wm).map_err(Error::Tx)?;
        if self.pending.is_some() {return self.handle_response();}
        match self.phase {
            Phase::Acquire=>self.control(Command::Acquire,0x10,&1u32.to_le_bytes()),
            Phase::Patch|Phase::Wm=>self.regions(),
            Phase::Finish=>self.control(Command::Finish,0x07,&[0;4]),
            Phase::Release=>self.control(Command::Release,0x10,&0u32.to_le_bytes()),
            Phase::Start=>{
                // READY must not be inherited from a stale previous boot.
                if self.ready_word()? {return Err(Error::StaleReady);}
                let addr=self.wm.wm_override.map_or(0,core::num::NonZeroU32::get);
                let mut body=[0;8];body[..4].copy_from_slice(&u32::from(addr!=0).to_le_bytes());
                body[4..].copy_from_slice(&addr.to_le_bytes());
                self.control(Command::Start,0x02,&body)
            }
            Phase::AwaitReady=>{
                if !self.ready_word()? {return Ok(Progress::Waiting);}
                self.phase=Phase::Ready;
                Ok(Progress::ReadyObserved)
            }
            _=>Err(Error::State),
        }
    }

    pub(crate) fn step(&mut self)->Result<Progress,Error<B::Error>> {
        if matches!(self.phase,Phase::Fresh|Phase::Ready|Phase::CapPending|Phase::CapComplete|Phase::Failed|Phase::Retired) {
            return Err(Error::State);
        }
        let now=self.transport.backend().now_ms();
        let limit=if self.phase==Phase::AwaitReady {READY_MS}else{PHASE_MS};
        if now<self.last_time || now.saturating_sub(self.began)>=BOOT_MS
            || now.saturating_sub(self.progress_at)>=limit || self.waits>=WAIT_POLLS {
            self.fail();return Err(Error::Timeout);
        }
        self.last_time=now;
        match self.advance() {
            Ok(progress)=>{
                if progress==Progress::Waiting {self.waits+=1;}
                else {self.progress_at=now;self.waits=0;}
                Ok(progress)
            }
            Err(e)=>{self.fail();Err(e)}
        }
    }

    /// Single exact vendor read-only NIC query. It requires the already
    /// observed fresh hardware READY and a never-reused sequence. No radio
    /// or country/channel command is available here.
    pub(crate) fn request_capabilities(&mut self)->Result<(),Error<B::Error>>{
        if self.phase!=Phase::Ready{return Err(Error::State);}
        let result=(||{
            if !self.ready_word()?{return Err(Error::StaleReady);}
            let seq=self.next_seq;let frame=capability::command(seq).ok_or(Error::Sequence)?;
            self.transport.reclaim(tx::Queue::Wm).map_err(Error::Tx)?;
            self.transport.submit(tx::Queue::Wm,&frame).map_err(Error::Tx)?;
            let now=self.transport.backend().now_ms();if now<self.last_time{return Err(Error::Timeout);}
            self.next_seq+=1;self.cap_seq=Some(seq);self.last_time=now;self.progress_at=now;self.waits=0;self.phase=Phase::CapPending;Ok(())
        })();if result.is_err(){self.fail();}result
    }
    pub(crate) fn poll_capabilities(&mut self)->Result<Option<capability::Capabilities>,Error<B::Error>>{
        if self.phase!=Phase::CapPending{return Err(Error::State);}
        let now=self.transport.backend().now_ms();if now<self.last_time||now.saturating_sub(self.progress_at)>=PHASE_MS||self.waits>=WAIT_POLLS{self.fail();return Err(Error::Timeout);}
        self.last_time=now;self.waits+=1;
        let result=(||{
            if !self.ready_word()?{return Err(Error::StaleReady);}
            let seq=self.cap_seq.ok_or(Error::State)?;
            self.transport.reclaim(tx::Queue::Wm).map_err(Error::Tx)?;
            let mut packet=[0;rx::RX_BYTES];
            // Post-firmware queue first (actual RX4); allow solicited reply
            // on old RX0 as well. Both queues belong to this same owner.
            if let Some(len)=self.transport.backend().poll_alternate_mcu(&mut packet).map_err(Error::Io)?{
                if len>packet.len(){return Err(Error::Envelope);}
                if let Some(c)=capability::response(&packet[..len],seq).map_err(Error::Capability)?{return Ok(Some(c));}
            }
            if let Some(len)=self.rx.poll(self.transport.backend(),&mut packet).map_err(Error::Rx)?{
                if let Some(c)=capability::response(&packet[..len],seq).map_err(Error::Capability)?{return Ok(Some(c));}
            }
            Ok(None)
        })();
        match result{
            Ok(Some(c))=>match self.ready_word(){
                Ok(true)=>{self.cap_seq=None;self.phase=Phase::CapComplete;Ok(Some(c))},
                Ok(false)=>{self.fail();Err(Error::StaleReady)},
                Err(e)=>{self.fail();Err(e)},
            },
            Ok(None)=>Ok(None),Err(e)=>{self.fail();Err(e)},
        }
    }

    /// Stop proof is the existing device-wide TX/RX allocation guard. Failure
    /// keeps the adapter quarantined; it cannot reenter boot.
    pub(crate) fn retire(&mut self)->Result<(),Error<B::Error>> {
        if self.phase==Phase::Retired {return Err(Error::State);}
        self.phase=Phase::Failed;self.pending=None;self.scatter=None;self.cap_seq=None;
        self.transport.retire().map_err(Error::Tx)?;
        self.phase=Phase::Retired;
        Ok(())
    }

    pub(crate) fn into_retired(self)->Result<(tx::Layout,B),Self> {
        if self.phase!=Phase::Retired {return Err(self);}
        // This is the only path which can return a retired adapter.
        Ok(self.transport.into_retired().ok().expect("verified retirement"))
    }
}

#[cfg(test)]
#[path = "mt7921_boot_tests.rs"]
pub(crate) mod tests;
