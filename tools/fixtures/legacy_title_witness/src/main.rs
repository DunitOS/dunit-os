#![no_std]
#![no_main]
//! Ordinary native legacy title metadata witness; one surface, no feature bits.
extern crate alloc;
use alloc::{collections::VecDeque, string::String};
use core::time::Duration;
use dunit::{time::Instant, Error, Result};
use gui_protocol_v1::{control::{Bootstrap,Capability,Input}, wire::*};
const FEATURE: u64 = 0;
const WAIT: Duration = Duration::from_secs(8);
const MAX_PENDING: usize = 128;
fn check(ok: bool) -> Result<()> { if ok {Ok(())} else {Err(Error(libdunit::EIO))} }
fn value(n:isize)->Result<usize>{if n<0{Err(Error(n))}else{Ok(n as usize)}}

struct Session {
    peer:u32, sent:u64, received:u64, next_object:u64,
    deferred:VecDeque<(Header,Event)>,
}
impl Session {
    fn connect()->Result<Self>{
        let start=Instant::now()?;
        let mut bytes=[0;MAX_PACKET];
        let peer=loop{
            check(start.elapsed()? < WAIT)?;
            let(mut sender,mut attached)=(0,0);
            let n=libdunit::ipc_recv_handle_blocking(&mut bytes,&mut sender,&mut attached,100);
            if n==libdunit::EAGAIN {continue;}
            let n=value(n)?;
            if attached!=0 {libdunit::handle_close(attached);return Err(Error(libdunit::EIO));}
            if let Some(b)=Bootstrap::decode(&bytes[..n]){
                check(sender!=0 && sender==b.compositor)?;
                break sender;
            }
        };
        let mut session=Self{peer,sent:0,received:0,next_object:1,deferred:VecDeque::new()};
        let serial=session.send(0,Request::Hello{min_minor:0,max_minor:0,offered_features:FEATURE,required_features:FEATURE})?;
        let (_,reply)=session.wait(|h,e|h.object==0&&matches!(e,Event::Welcome{request,..} if *request==serial))?;
        check(matches!(reply,Event::Welcome{features,formats,..} if features==FEATURE && formats&FORMATS_XRGB8888!=0))?;
        dunit::println!("[LEGACY-TITLE] hello exact features={} pid={}",FEATURE,libdunit::get_pid())?;
        Ok(session)
    }
    fn object(&mut self)->Result<u64>{
        let id=self.next_object;self.next_object=id.checked_add(1).ok_or(Error(libdunit::EFBIG))?;Ok(id)
    }
    fn send(&mut self,object:u64,req:Request)->Result<u64>{
        self.sent=self.sent.checked_add(1).ok_or(Error(libdunit::EFBIG))?;
        value(libdunit::ipc_send(self.peer,&req.encode(object,self.sent)))?;
        Ok(self.sent)
    }
    fn receive(&mut self,timeout:Duration)->Result<Option<(Header,Event)>>{
        let start=Instant::now()?;
        let mut bytes=[0;MAX_PACKET];
        loop {
            let elapsed=start.elapsed()?;
            if elapsed>=timeout{return Ok(None);}
            let(mut sender,mut attached)=(0,0);
            let n=libdunit::ipc_recv_handle_blocking(&mut bytes,&mut sender,&mut attached,100);
            if n==libdunit::EAGAIN {continue;}
            let n=value(n)?;
            if attached!=0 {libdunit::handle_close(attached);return Err(Error(libdunit::EIO));}
            if sender!=self.peer {continue;}
            if Input::decode_for_features(&bytes[..n],FEATURE).is_some(){continue;}
            let header=Header::decode(&bytes[..n]).map_err(|_|Error(libdunit::EIO))?;
            check(header.major==VERSION_MAJOR&&header.minor==VERSION_MINOR&&header.serial>self.received)?;
            self.received=header.serial;
            let opcode=Opcode::from_u16(header.opcode_raw).ok_or(Error(libdunit::EIO))?;
            let event=Event::decode(opcode,&bytes[HEADER_LEN..n]).map_err(|_|Error(libdunit::EIO))?;
            if let Event::Error{request,code,fatal}=event{
                dunit::println!("[LEGACY-TITLE] FAIL protocol object={} request={} code={} fatal={}",header.object,request,code,fatal)?;
                return Err(Error(libdunit::EIO));
            }
            return Ok(Some((header,event)));
        }
    }
    fn wait(&mut self,predicate:impl Fn(&Header,&Event)->bool)->Result<(Header,Event)>{
        if let Some(index)=self.deferred.iter().position(|(h,e)|predicate(h,e)){
            return self.deferred.remove(index).ok_or(Error(libdunit::EIO));
        }
        let start=Instant::now()?;
        loop{
            let elapsed=start.elapsed()?;
            if elapsed>=WAIT{return Err(Error(libdunit::EAGAIN));}
            if let Some((h,e))=self.receive(WAIT-elapsed)?{
                if predicate(&h,&e){return Ok((h,e));}
                check(self.deferred.len()<MAX_PENDING)?;
                self.deferred.push_back((h,e));
            }
        }
    }
    fn request(&mut self,object:u64,req:Request)->Result<u64>{
        let serial=self.send(object,req)?;
        self.wait(|h,e|h.object==object&&matches!(e,Event::Result{request} if *request==serial))?;
        Ok(serial)
    }
}

struct Backing {
    id:u64, handle:u32, address:usize, bytes:usize, commit:u64,
}
impl Backing{
    fn allocated(id:u64,w:u32,h:u32)->Result<Self>{
        check(w>0 && w<=DIM_MAX && h>0 && h<=DIM_MAX)?;
        let bytes=(w as usize).checked_mul(h as usize).and_then(|n|n.checked_mul(4)).ok_or(Error(libdunit::EFBIG))?;
        let handle=value(libdunit::handle_create_shared(bytes))? as u32;
        let mut b=Self{id,handle,address:0,bytes,commit:0};
        b.address=value(libdunit::handle_map(handle,0,bytes))?;
        check(b.address!=0)?;
        Ok(b)
    }
    fn upload(&mut self,session:&mut Session,w:u32,h:u32)->Result<()>{
        // Native SDK's existing attenuated duplicate/transfer + CAP1 announcement.
        // Our private mapping is immutable from this point until release.
        let duplicate=value(libdunit::handle_dup(self.handle,libdunit::RIGHT_READ|libdunit::RIGHT_MAP|libdunit::RIGHT_TRANSFER))? as u32;
        let transferred=libdunit::handle_transfer(duplicate,session.peer);
        if transferred<0{libdunit::handle_close(duplicate);return Err(Error(transferred));}
        let object=u32::try_from(self.id).map_err(|_|Error(libdunit::EFBIG))?;
        let advertised_bytes=u32::try_from(self.bytes).map_err(|_|Error(libdunit::EFBIG))?;
        let announcement=Capability{handle:transferred as u32,advertised_bytes,object}.encode();
        value(libdunit::ipc_send(session.peer,&announcement))?;
        session.request(self.id,Request::ImportBuffer{width:w,height:h,stride:w*4,format:FORMAT_XRGB8888,offset:0})?;
        Ok(())
    }
    fn retire(self,session:&mut Session)->Result<()>{
        session.wait(|h,e|h.object==self.id&&matches!(e,Event::BufferRelease{commit} if *commit==self.commit))?;
        session.request(self.id,Request::DestroyBuffer)?;
        // Drop releases the local mapping and capability, independently.
        Ok(())
    }
}
impl Drop for Backing{
    fn drop(&mut self){let _=libdunit::shared_buffer::release(self.handle,self.address,self.bytes);}
}


fn witness()->Result<()> {
    let mut session=Session::connect()?;
    let id=session.object()?;
    let(w,h)=(440,260);
    session.request(id,Request::CreateSurface{role:ROLE_TOPLEVEL,width:w,height:h,format:FORMAT_XRGB8888})?;
    let (header,event)=session.wait(|hdr,e|hdr.object==id&&matches!(e,Event::Configure{..}))?;
    check(matches!(event,Event::Configure{width,height,scale:1,..} if (width,height)==(w,h)))?;
    session.request(id,Request::AckConfigure{configure:header.serial})?;
    let mut frame=Backing::allocated(session.object()?,w,h)?;
    let pixels=unsafe{core::slice::from_raw_parts_mut(frame.address as *mut u32,frame.bytes/4)};
    pixels.fill(0xff315db9);
    frame.upload(&mut session,w,h)?;
    session.request(id,Request::AttachBuffer{buffer:frame.id,damage:alloc::vec![]})?;
    frame.commit=session.request(id,Request::Commit{configure:header.serial,frame_callback:1})?;
    let(_,done)=session.wait(|hdr,e|hdr.object==id&&matches!(e,Event::FrameDone{commit,..} if *commit==frame.commit))?;
    check(matches!(done,Event::FrameDone{status:0,..}))?;
    dunit::println!("[LEGACY-TITLE] ready initial manifest fallback")?;
    for (title,marker) in [("IIII","title changed I without commit"),("WWWWWW","title changed W without commit"),("","title cleared fallback without commit")] {
        dunit::time::sleep(Duration::from_secs(5))?;
        session.request(id,Request::SetTitle(String::from(title)))?;
        dunit::println!("[LEGACY-TITLE] {}",marker)?;
    }
    dunit::time::sleep(Duration::from_secs(5))?;
    session.request(id,Request::DestroySurface)?;
    frame.retire(&mut session)?;
    session.request(0,Request::Disconnect)?;
    dunit::println!("[LEGACY-TITLE] OK single legacy surface")?;
    Ok(())
}
#[dunit::main]
fn main()->Result<()>{match witness(){Ok(())=>Ok(()),Err(e)=>{dunit::println!("[LEGACY-TITLE] FAIL {}",e)?;Err(e)}}}
