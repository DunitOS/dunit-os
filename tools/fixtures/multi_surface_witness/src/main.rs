#![no_std]
#![no_main]
//! Ordinary native two-toplevel protocol witness. No related surfaces, privileged
//! calls, private service, fabricated events or direct framebuffer access.
extern crate alloc;
use alloc::{collections::VecDeque, string::String};
use core::time::Duration;
use dunit::{time::Instant, Error, Result};
use gui_protocol_v1::{control::{Bootstrap,Capability}, wire::*};
const FEATURE: u64 = FEATURE_MULTI_SURFACE_V1;
const WAIT: Duration = Duration::from_secs(8);
const TOTAL: Duration = Duration::from_secs(120);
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
        dunit::println!("[MULTI-WITNESS] hello exact features={} pid={}",FEATURE,libdunit::get_pid())?;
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
            let header=Header::decode(&bytes[..n]).map_err(|_|Error(libdunit::EIO))?;
            check(header.major==VERSION_MAJOR&&header.minor==VERSION_MINOR&&header.serial>self.received)?;
            self.received=header.serial;
            let opcode=Opcode::from_u16(header.opcode_raw).ok_or(Error(libdunit::EIO))?;
            let event=Event::decode(opcode,&bytes[HEADER_LEN..n]).map_err(|_|Error(libdunit::EIO))?;
            if let Event::Error{request,code,fatal}=event{
                dunit::println!("[MULTI-WITNESS] FAIL protocol object={} request={} code={} fatal={}",header.object,request,code,fatal)?;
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
    fn next(&mut self)->Result<Option<(Header,Event)>>{
        if let Some(ev)=self.deferred.pop_front(){Ok(Some(ev))}
        else{self.receive(Duration::from_millis(150))}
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

struct Surface{
    id:u64, name:&'static str, color:u32, w:u32,h:u32,cfg:u64,
    frame:Option<Backing>, click:bool, typed:bool, survivor:bool, resized:bool,
    focus:bool, mapped:bool, closed:bool, ignored_close:bool, refusal_response:bool,
}
impl Surface{
    fn new(session:&mut Session,name:&'static str,color:u32,w:u32,h:u32)->Result<Self>{
        let id=session.object()?;
        session.request(id,Request::CreateSurface{role:ROLE_TOPLEVEL,width:w,height:h,format:FORMAT_XRGB8888})?;
        let (header,event)=session.wait(|header,event|header.object==id&&matches!(event,Event::Configure{..}))?;
        let mut surface=Self{id,name,color,w,h,cfg:0,frame:None,click:false,typed:false,survivor:false,resized:false,focus:false,mapped:false,closed:false,ignored_close:false,refusal_response:false};
        surface.configure(session,header,event)?;
        session.request(id,Request::SetTitle(String::from(name)))?;
        Ok(surface)
    }
    fn configure(&mut self,session:&mut Session,header:Header,event:Event)->Result<()>{
        let Event::Configure{width,height,scale,..}=event else{return Err(Error(libdunit::EIO));};
        check(scale==1 && width>0&&width<=DIM_MAX&&height>0&&height<=DIM_MAX)?;
        session.request(self.id,Request::AckConfigure{configure:header.serial})?;
        let changed=self.frame.is_some() && (self.w,self.h)!=(width,height);
        self.w=width;self.h=height;self.cfg=header.serial;
        if changed{self.resized=true;self.paint(session)?;dunit::println!("[MULTI-WITNESS] resize {} id={} {}x{}",self.name,self.id,self.w,self.h)?;}
        Ok(())
    }
    fn paint(&mut self,session:&mut Session)->Result<()>{
        let mut b=Backing::allocated(session.object()?,self.w,self.h)?;
        // Real private mapped XRGB pixels. Distinct solid content and three
        // small badges; only authenticated visible events set the badges.
        let pixels=unsafe{core::slice::from_raw_parts_mut(b.address as *mut u32,b.bytes/4)};
        pixels.fill(self.color);
        for y in 18..46.min(self.h){for x in 18..46.min(self.w){pixels[(y*self.w+x)as usize]=if self.click{0xffe6f4a0}else{0xff252630};}}
        for y in 18..46.min(self.h){for x in 54..82.min(self.w){pixels[(y*self.w+x)as usize]=if self.typed{0xfffdfdfd}else{0xff252630};}}
        for y in 18..46.min(self.h){for x in 90..118.min(self.w){pixels[(y*self.w+x)as usize]=if self.survivor{0xff8cff81}else{0xff252630};}}
        for y in 18..46.min(self.h){for x in 126..154.min(self.w){pixels[(y*self.w+x)as usize]=if self.refusal_response{0xfff9db67}else{0xff252630};}}
        b.upload(session,self.w,self.h)?;
        session.request(self.id,Request::AttachBuffer{buffer:b.id,damage:alloc::vec![]})?;
        b.commit=session.request(self.id,Request::Commit{configure:self.cfg,frame_callback:1})?;
        let (_,done)=session.wait(|h,e|h.object==self.id&&matches!(e,Event::FrameDone{commit,..} if *commit==b.commit))?;
        check(matches!(done,Event::FrameDone{status:0,..}))?;
        if let Some(old)=self.frame.take(){old.retire(session)?;}
        self.frame=Some(b);
        dunit::println!("[MULTI-WITNESS] frame {} id={} {}x{} click={} typed={} survivor={}",self.name,self.id,self.w,self.h,self.click as u8,self.typed as u8,self.survivor as u8)?;
        Ok(())
    }
    fn close(&mut self,session:&mut Session)->Result<()>{
        check(!self.closed)?;
        session.request(self.id,Request::DestroySurface)?;
        if let Some(b)=self.frame.take(){b.retire(session)?;}
        self.closed=true;self.mapped=false;self.focus=false;
        dunit::println!("[MULTI-WITNESS] closed {} id={}",self.name,self.id)?;
        Ok(())
    }
}

fn witness()->Result<()>{
    let mut session=Session::connect()?;
    // Only top-level resources, same authenticated session and process.
    let mut a=Surface::new(&mut session,"A",0xffe05030,400,280)?;
    a.paint(&mut session)?;
    let mut b=Surface::new(&mut session,"B",0xff198fbc,360,240)?;
    b.paint(&mut session)?;
    dunit::println!("[MULTI-WITNESS] both id_a={} id_b={} pid={}",a.id,b.id,libdunit::get_pid())?;
    let mut right_held=false;
    let mut right_completed=false;
    let mut last_grab_motion=None;
    let start=Instant::now()?;
    while start.elapsed()?<TOTAL{
        let Some((header,event))=session.next()? else{continue;};
        let sibling_closed=a.closed;
        let target=if header.object==a.id{&mut a}else if header.object==b.id{&mut b}else{return Err(Error(libdunit::EIO));};
        if target.closed{
            // The one scoped destroy transaction may have deferred its normal
            // leave/unmapped geometry; never accept input or close for it.
            check(matches!(event,Event::KeyLeave|Event::PointerLeave|Event::SurfaceGeometry(SurfaceGeometry{mapped:false,..})))?;
            continue;
        }
        match event{
            Event::Configure{..}=>target.configure(&mut session,header,event)?,
            Event::SurfaceGeometry(g)=>{
                check(g.valid())?;target.mapped=g.mapped;
                dunit::println!("[MULTI-WITNESS] geometry {} id={} {} {} {} {} mapped={}",target.name,target.id,g.content.x,g.content.y,g.content.w,g.content.h,g.mapped as u8)?;
            }
            Event::KeyEnter{..}=>{target.focus=true;dunit::println!("[MULTI-WITNESS] focus {} id={}",target.name,target.id)?;}
            Event::KeyLeave=>{target.focus=false;dunit::println!("[MULTI-WITNESS] blur {} id={}",target.name,target.id)?;}
            Event::PointerButton{button:2,pressed:1,..}=>{
                check(target.name=="A" && !right_held && !right_completed)?;
                right_held=true;last_grab_motion=None;
                dunit::println!("[MULTI-REVIEW] right-down A id={}",target.id)?;
            }
            Event::PointerMotion{x,y,..} if right_held=>{
                check(target.name=="A")?;last_grab_motion=Some((x,y));
                dunit::println!("[MULTI-REVIEW] grab-motion A x={} y={}",x,y)?;
            }
            Event::PointerButton{button:2,pressed:0,..}=>{
                check(target.name=="A" && right_held)?;
                let (x,y)=last_grab_motion.ok_or(Error(libdunit::EIO))?;
                check(x<0 || y<0 || x>=i32::try_from(target.w).map_err(|_|Error(libdunit::EIO))?*256 || y>=i32::try_from(target.h).map_err(|_|Error(libdunit::EIO))?*256)?;
                right_held=false;right_completed=true;
                dunit::println!("[MULTI-REVIEW] right-up A x={} y={}",x,y)?;
            }
            Event::PointerEnter{..}|Event::PointerLeave if right_held=>{check(target.name=="A")?;}
            Event::PointerButton{button:1,pressed:1,..}=>{
                dunit::println!("[MULTI-WITNESS] pointer-down {} id={}",target.name,target.id)?;
                if !target.click{target.click=true;target.paint(&mut session)?;dunit::println!("[MULTI-WITNESS] click {} id={}",target.name,target.id)?;}
            }
            Event::Key{usage,pressed:1,repeat:0,..}=>{
                check(target.focus)?;
                match usage {
                    4=>check(target.name=="A" && !sibling_closed)?,
                    5=>check(target.name=="B" && !sibling_closed)?,
                    6=>check(target.name=="B" && sibling_closed)?,
                    7=>check(target.name=="A" && target.ignored_close && !sibling_closed)?,
                    _=>{}
                }
                if usage==if target.name=="A"{4}else{5}{
                    target.typed=true;target.paint(&mut session)?;dunit::println!("[MULTI-WITNESS] key {} usage={}",target.name,usage)?;
                }else if target.name=="B" && sibling_closed && usage==6{
                    target.survivor=true;target.paint(&mut session)?;dunit::println!("[MULTI-WITNESS] survivor B usage=6")?;
                }else if target.name=="A" && target.ignored_close && usage==7{
                    target.refusal_response=true;target.paint(&mut session)?;dunit::println!("[MULTI-REVIEW] A responsive after refusal usage=7")?;
                }
            }
            Event::RequestClose=>{
                if target.name=="A"{
                    check(target.click&&target.typed&&target.resized&&right_completed&&!right_held)?;
                    if !target.ignored_close{
                        target.ignored_close=true;
                        dunit::println!("[MULTI-REVIEW] A advisory close refused id={}",target.id)?;
                        continue;
                    }
                    check(target.refusal_response)?;
                }else{check(sibling_closed&&target.click&&target.typed&&target.survivor)?;}
                target.close(&mut session)?;
            }
            Event::PointerEnter{..}|Event::PointerLeave|Event::PointerMotion{..}|Event::PointerButton{..}|Event::PointerAxis{..}|Event::Key{..}|Event::TextInput{..}=>{}
            _=>return Err(Error(libdunit::EIO)),
        }
        if a.closed && b.closed{
            session.request(0,Request::Disconnect)?;
            dunit::println!("[MULTI-REVIEW] OK right-grab local motion and advisory close refusal")?;
            dunit::println!("[MULTI-WITNESS] OK distinct top-level focus input resize scoped close")?;
            return Ok(());
        }
    }
    Err(Error(libdunit::EAGAIN))
}
#[dunit::main]
fn main()->Result<()>{
    match witness(){
        Ok(())=>Ok(()),
        Err(e)=>{dunit::println!("[MULTI-WITNESS] FAIL {}",e)?;Err(e)}
    }
}
