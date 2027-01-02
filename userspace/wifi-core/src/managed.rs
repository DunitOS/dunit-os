//! Coordinate an actual frame transport with the station protocol. Submission
//! is not TX acknowledgement; the radio must report completion separately.
use crate::{AccessPoint, Address, Credentials, Error, Event, JoinAck, Link, Station};

/// Internal radio boundary, not a kernel ABI. RX callers supply only complete
/// FCS-validated MPDUs. A successful submit copies the entire frame; it does
/// not imply RF transmission, acknowledgement, or an open data port. The
/// backend owns and retires (or quarantines) its resources on drop.
pub trait FrameTransport {
    type Error;
    fn tune(&mut self, channel:u8, bssid:Address)->Result<(),Self::Error>;
    fn associate(&mut self, link:Link)->Result<(),Self::Error>;
    fn submit(&mut self, ticket:u64, mpdu:&[u8])->Result<(),Self::Error>;
    fn clear(&mut self)->Result<(),Self::Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedError<E> { Protocol(Error), Radio(E), Busy }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedEvent {
    Ignored, Submitted(u64), Connected(Link),
    Ethernet{bytes:usize}, Disconnected{reason:u16},
    TxDelivered(u64), TxFailed(u64),
}

#[derive(Clone,Copy)]
struct Pending{ticket:u64,join:Option<JoinAck>,deadline_ms:u64}
// One bounded legacy-station transport lifetime, measured by the same
// monotonic clock as join/receive. Expiry is a context fence, not ACK.
const TX_COMPLETION_TIMEOUT_MS:u64=5_000;
const OUTSTANDING:usize=8;

pub struct ManagedStation<R:FrameTransport> {
    station:Station,
    radio:R,
    configured:Option<Link>,
    pending:[Option<Pending>;OUTSTANDING],
    next_ticket:u64,
    active:bool,
    uncertain:bool,
}
impl<R:FrameTransport> ManagedStation<R>{
    pub fn new(mac:Address, radio:R)->Result<Self,Error>{
        Ok(Self{station:Station::new(mac)?,radio,configured:None,pending:[None;OUTSTANDING],
            next_ticket:1,active:false,uncertain:false})
    }
    pub fn association(&self)->Option<Link>{
        self.station.association().filter(|link|Some(*link)==self.configured)
    }
    pub fn link(&self)->Option<Link>{
        self.station.link().filter(|link|Some(*link)==self.configured && !self.uncertain)
    }
    pub fn radio(&self)->&R{&self.radio}
    /// Always discard protocol keys and pending tickets, even if the radio
    /// cannot confirm a clean context. A failed reset fences the next join.
    pub fn clear(&mut self)->Result<(),ManagedError<R::Error>>{
        self.station.cancel();
        self.configured=None;
        self.pending.fill(None);
        self.active=false;
        self.uncertain=true;
        self.radio.clear().map_err(ManagedError::Radio)?;
        self.uncertain=false;
        Ok(())
    }
    fn radio_error(&mut self,error:R::Error)->ManagedError<R::Error>{
        let _=self.clear();
        ManagedError::Radio(error)
    }
    fn submit(&mut self,frame:&[u8],join:Option<JoinAck>,now_ms:u64)->Result<u64,ManagedError<R::Error>>{
        let slot=self.pending.iter().position(Option::is_none).ok_or(ManagedError::Busy)?;
        let ticket=self.next_ticket;
        let Some(next)=ticket.checked_add(1)else{
            self.clear()?;
            return Err(ManagedError::Protocol(Error::State))
        };
        self.next_ticket=next;
        if let Err(e)=self.radio.submit(ticket,frame){return Err(self.radio_error(e))}
        self.pending[slot]=Some(Pending{ticket,join,deadline_ms:now_ms.saturating_add(TX_COMPLETION_TIMEOUT_MS)});
        Ok(ticket)
    }
    pub fn begin(&mut self,ap:&AccessPoint,credentials:Credentials<'_>,now_ms:u64,
        out:&mut[u8])->Result<u64,ManagedError<R::Error>>
    {
        if self.active || self.uncertain {return Err(ManagedError::Protocol(Error::State))}
        let count=self.station.begin(ap,credentials,now_ms,out).map_err(ManagedError::Protocol)?;
        self.active=true;
        if let Err(e)=self.radio.tune(ap.channel,ap.bssid){return Err(self.radio_error(e))}
        self.submit(&out[..count],None,now_ms)
    }
    pub fn expire(&mut self,now_ms:u64)->Result<(),ManagedError<R::Error>>{
        if let Err(e)=self.station.expire(now_ms){
            self.clear()?;
            return Err(ManagedError::Protocol(e))
        }
        // An unknown transport completion must never be treated as a reusable
        // descriptor or successful frame. Ask the backend to verify retirement
        // of the entire context, including all pending tickets and keys.
        if self.pending.iter().flatten().any(|p|now_ms>=p.deadline_ms){
            self.clear()?;
            return Err(ManagedError::Protocol(Error::Timeout))
        }
        Ok(())
    }
    pub fn receive(&mut self,channel:u8,mpdu:&[u8],now_ms:u64,out:&mut[u8])
        ->Result<ManagedEvent,ManagedError<R::Error>>
    {
        self.expire(now_ms)?;
        if !self.active || self.uncertain{return Ok(ManagedEvent::Ignored)}
        let event=match self.station.receive(channel,mpdu,now_ms,out){
            Ok(e)=>e,
            Err(e)=>{
                // Invalid unrelated input does not tear down the association.
                // A rejected join has already retired the station session.
                if matches!(e,Error::Rejected(_)|Error::Timeout){self.clear()?;}
                return Err(ManagedError::Protocol(e))
            }
        };
        if let Some(link)=self.station.association(){
            if self.configured!=Some(link){
                if let Err(e)=self.radio.associate(link){return Err(self.radio_error(e))}
                self.configured=Some(link);
            }
        }
        match event{
            Event::Ignored=>Ok(ManagedEvent::Ignored),
            Event::Connected(link)=>Ok(ManagedEvent::Connected(link)),
            Event::Ethernet{bytes}=>if self.link().is_some(){
                Ok(ManagedEvent::Ethernet{bytes})
            }else{Err(ManagedError::Protocol(Error::State))},
            Event::Disconnected{reason}=>{
                self.clear()?;
                Ok(ManagedEvent::Disconnected{reason})
            }
            Event::Transmit{bytes,join}=>{
                // Only one M4 can be awaited at once. If it is not ACKed,
                // a later retransmitted M3 can submit another M4; never
                // authorize from an enqueue or a mismatched completion.
                if join.is_some() && self.pending.iter().flatten().any(|p|p.join.is_some()){
                    return Ok(ManagedEvent::Ignored)
                }
                match self.submit(&out[..bytes],join,now_ms){
                    Ok(ticket)=>Ok(ManagedEvent::Submitted(ticket)),
                    Err(ManagedError::Busy)=>{self.clear()?;Err(ManagedError::Busy)}
                    Err(e)=>Err(e),
                }
            }
        }
    }
    pub fn complete_tx(&mut self,ticket:u64,acknowledged:bool,now_ms:u64)
        ->Result<ManagedEvent,ManagedError<R::Error>>
    {
        self.expire(now_ms)?;
        let Some(slot)=self.pending.iter_mut().find(|p|p.is_some_and(|p|p.ticket==ticket))
            else{return Ok(ManagedEvent::Ignored)};
        let p=slot.take().unwrap();
        if !acknowledged{return Ok(ManagedEvent::TxFailed(ticket))}
        if let Some(ack)=p.join{
            if self.link().is_none(){
                let link=match self.station.confirm_join(ack,now_ms){
                    Ok(link)=>link,Err(e)=>{self.clear()?;return Err(ManagedError::Protocol(e))}
                };
                if self.configured!=Some(link) || self.uncertain{
                    self.clear()?;
                    return Err(ManagedError::Protocol(Error::State))
                }
                return Ok(ManagedEvent::Connected(link))
            }
        }
        Ok(ManagedEvent::TxDelivered(ticket))
    }
    /// now_ms must use the same monotonic timebase as begin/receive/completion.
    /// The caller also calls expire when the transport is otherwise idle.
    pub fn transmit_ethernet(&mut self,ethernet:&[u8],now_ms:u64,out:&mut[u8])
        ->Result<u64,ManagedError<R::Error>>
    {
        self.expire(now_ms)?;
        if self.link().is_none(){return Err(ManagedError::Protocol(Error::State))}
        // Keep one completion slot for control traffic such as group rekey.
        if self.pending.iter().filter(|p|p.is_some()).count()>=OUTSTANDING-1{
            return Err(ManagedError::Busy)
        }
        let bytes=self.station.transmit_ethernet(ethernet,out).map_err(ManagedError::Protocol)?;
        self.submit(&out[..bytes],None,now_ms)
    }
}
