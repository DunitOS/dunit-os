#![no_std]
#![no_main]
//! Ordinary native related-popup protocol witness. No privileged calls,
//! private service, fabricated events, or direct framebuffer access.
extern crate alloc;
use alloc::{collections::VecDeque, string::String};
use core::time::Duration;
use dunit::{time::Instant, Error, Result};
use gui_protocol_v1::{control::{Bootstrap,Capability}, wire::*};
const FEATURE: u64 = FEATURE_MULTI_SURFACE_V1 | FEATURE_RELATED_SURFACE_V1;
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
        dunit::println!("[RELATED-WITNESS] hello exact features={} pid={}",FEATURE,libdunit::get_pid())?;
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
                dunit::println!("[RELATED-WITNESS] FAIL protocol object={} request={} code={} fatal={}",header.object,request,code,fatal)?;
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
    focus:bool, mapped:bool, closed:bool, last_geom:Option<SurfaceGeometry>,
}
impl Surface{
    fn new(session:&mut Session,name:&'static str,color:u32,w:u32,h:u32,parent:Option<(u64,u32,i32,i32)>)->Result<Self>{
        let id=session.object()?;
        let create=match parent{
            None=>Request::CreateSurface{role:ROLE_TOPLEVEL,width:w,height:h,format:FORMAT_XRGB8888},
            Some((parent,role,x,y))=>Request::CreateRelatedSurface{role,parent,width:w,height:h,format:FORMAT_XRGB8888,x,y},
        };
        session.request(id,create)?;
        let (header,event)=session.wait(|header,event|header.object==id&&matches!(event,Event::Configure{..}))?;
        let mut surface=Self{id,name,color,w,h,cfg:0,frame:None,click:false,typed:false,survivor:false,resized:false,focus:false,mapped:false,closed:false,last_geom:None};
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
        if changed{self.resized=true;self.paint(session)?;dunit::println!("[RELATED-WITNESS] resize {} id={} {}x{}",self.name,self.id,self.w,self.h)?;}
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
        b.upload(session,self.w,self.h)?;
        session.request(self.id,Request::AttachBuffer{buffer:b.id,damage:alloc::vec![]})?;
        b.commit=session.request(self.id,Request::Commit{configure:self.cfg,frame_callback:1})?;
        let (_,done)=session.wait(|h,e|h.object==self.id&&matches!(e,Event::FrameDone{commit,..} if *commit==b.commit))?;
        check(matches!(done,Event::FrameDone{status:0,..}))?;
        if let Some(old)=self.frame.take(){old.retire(session)?;}
        self.frame=Some(b);
        dunit::println!("[RELATED-WITNESS] frame {} id={} {}x{} click={} typed={} survivor={}",self.name,self.id,self.w,self.h,self.click as u8,self.typed as u8,self.survivor as u8)?;
        Ok(())
    }
    fn close(&mut self,session:&mut Session)->Result<()>{
        check(!self.closed)?;
        session.request(self.id,Request::DestroySurface)?;
        if let Some(b)=self.frame.take(){b.retire(session)?;}
        self.closed=true;self.mapped=false;self.focus=false;
        dunit::println!("[RELATED-WITNESS] closed {} id={}",self.name,self.id)?;
        Ok(())
    }
}

fn witness()->Result<()> {
    let mut session=Session::connect()?;
    let mut parent=Surface::new(&mut session,"P",0xffe05030,440,300,None)?;
    parent.paint(&mut session)?;
    let mut popup=Surface::new(&mut session,"C",0xff198fbc,220,130,Some((parent.id,ROLE_POPUP,96,70)))?;
    popup.paint(&mut session)?;
    dunit::println!("[RELATED-WITNESS] both parent={} popup={} pid={}",parent.id,popup.id,libdunit::get_pid())?;
    let mut initial_parent=None;
    let mut initial_popup=None;
    let mut parent_moved=false;
    let mut popup_followed=false;
    let mut popup_refused=false;
    let mut popup_responded=false;
    let mut transient:Option<Surface>=None;
    let mut transient_origin=None;
    let mut transient_initial=None;
    let mut transient_followed=false;
    let mut transient_parent_outside=false;
    let mut parent_survived_transient=false;
    let start=Instant::now()?;
    while start.elapsed()?<TOTAL{
        let Some((header,event))=session.next()? else{continue;};
        let popup_closed=popup.closed;
        let transient_closed=transient.as_ref().is_some_and(|s|s.closed);
        let transient_exists=transient.is_some();
        let mut open_transient=false;
        let target=if header.object==parent.id{&mut parent}else if header.object==popup.id{&mut popup}
            else if let Some(t)=transient.as_mut().filter(|s|s.id==header.object){t}else{return Err(Error(libdunit::EIO));};
        if target.closed{
            check(matches!(event,Event::KeyLeave|Event::PointerLeave|Event::SurfaceGeometry(SurfaceGeometry{mapped:false,..})))?;
            continue;
        }
        match event{
            Event::Configure{..}=>target.configure(&mut session,header,event)?,
            Event::SurfaceGeometry(g)=>{
                check(g.valid())?;target.mapped=g.mapped;target.last_geom=Some(g);
                dunit::println!("[RELATED-WITNESS] geometry {} id={} {} {} {} {} mapped={}",target.name,target.id,g.content.x,g.content.y,g.content.w,g.content.h,g.mapped as u8)?;
                if g.mapped {
                    if target.name=="P"{
                        if let Some(first)=initial_parent{if g.content!=first{parent_moved=true;}}
                        else{initial_parent=Some(g.content);}
                    }else if target.name=="C"&&initial_popup.is_none(){initial_popup=Some(g.content);}
                    else if target.name=="T"&&transient_initial.is_none(){transient_initial=Some(g.content);}
                }
            }
            Event::KeyEnter{..}=>{target.focus=true;dunit::println!("[RELATED-WITNESS] focus {} id={}",target.name,target.id)?;}
            Event::KeyLeave=>{target.focus=false;dunit::println!("[RELATED-WITNESS] blur {} id={}",target.name,target.id)?;}
            Event::PointerButton{button:1,pressed:1,..}=>{
                check(target.name=="C" || popup_closed)?;
                if target.name=="C"{check(popup_followed)?;}
                if target.name=="P"&&transient_exists&&!transient_closed{
                    check(transient_followed)?;
                    transient_parent_outside=true;
                    dunit::println!("[RELATED-EXT] ordinary parent click while transient mapped")?;
                }
                target.click=true;target.paint(&mut session)?;
                dunit::println!("[RELATED-WITNESS] click {} id={}",target.name,target.id)?;
            }
            Event::Key{usage,pressed:1,repeat:0,..}=>{
                check(target.focus)?;
                match usage{
                    5=>check(target.name=="C" && target.click && !popup_closed && !popup_refused)?,
                    7=>check(target.name=="C" && target.click && popup_refused && !popup_closed)?,
                    4=>check(target.name=="P" && popup_closed && target.click && !transient_exists)?,
                    23=>check(target.name=="T" && target.click && transient_followed && transient_parent_outside)?,
                    8=>check(target.name=="P" && popup_closed && transient_closed && target.click)?,
                    _=>continue,
                }
                target.typed=true;
                if usage==7{popup_responded=true;target.survivor=true;}
                if usage==8{parent_survived_transient=true;target.survivor=true;}
                target.paint(&mut session)?;
                dunit::println!("[RELATED-WITNESS] key {} usage={}",target.name,usage)?;
                if usage==7{dunit::println!("[RELATED-EXT] popup responsive after refusal")?;}
                if usage==4{open_transient=true;}
                if usage==8{dunit::println!("[RELATED-EXT] parent responsive after transient close")?;}
            }
            Event::RequestClose=>{
                if target.name=="C"{
                    check(target.click&&target.typed&&popup_followed)?;
                    if !popup_refused{popup_refused=true;dunit::println!("[RELATED-EXT] popup advisory close refused id={}",target.id)?;continue;}
                    check(popup_responded)?;
                    dunit::println!("[RELATED-WITNESS] scoped popup dismissal id={}",target.id)?;
                }else if target.name=="T"{
                    check(popup_closed&&transient_followed&&transient_parent_outside&&target.click&&target.typed)?;
                    dunit::println!("[RELATED-EXT] scoped transient close id={}",target.id)?;
                }else{check(popup_closed&&transient_closed&&parent_survived_transient&&target.click&&target.typed)?;}
                target.close(&mut session)?;
            }
            Event::PointerEnter{..}|Event::PointerLeave|Event::PointerMotion{..}|Event::PointerButton{..}|Event::PointerAxis{..}|Event::Key{..}|Event::TextInput{..}=>{}
            _=>return Err(Error(libdunit::EIO)),
        }
        if open_transient{
            let geom=parent.last_geom.ok_or(Error(libdunit::EIO))?;
            check(geom.mapped)?;transient_origin=Some(geom.content);
            let mut t=Surface::new(&mut session,"T",0xff5aab62,240,150,Some((parent.id,ROLE_TRANSIENT,100,100)))?;
            t.paint(&mut session)?;
            dunit::println!("[RELATED-EXT] transient mapped request parent={} child={}",parent.id,t.id)?;
            transient=Some(t);
        }
        if let (Some(p0),Some(c0),Some(p1),Some(c1))=(initial_parent,initial_popup,parent.last_geom,popup.last_geom){
            check(c0.x==p0.x+96&&c0.y==p0.y+70&&c0.w==220&&c0.h==130)?;
            if parent_moved && !popup_followed && p1.mapped && c1.mapped && p1.content.x+96==c1.content.x && p1.content.y+70==c1.content.y{
                check(p1.content.w==440&&p1.content.h==300&&c1.content.w==220&&c1.content.h==130)?;
                popup_followed=true;
                dunit::println!("[RELATED-WITNESS] popup followed parent dx={} dy={}",p1.content.x-p0.x,p1.content.y-p0.y)?;
            }
        }
        if let (Some(p0),Some(t0),Some(p1),Some(t1))=(transient_origin,transient_initial,parent.last_geom,transient.as_ref().and_then(|t|t.last_geom)){
            check(t0.x==p0.x+100&&t0.y==p0.y+100&&t0.w==240&&t0.h==150)?;
            if !transient_followed && p1.mapped && t1.mapped && p1.content!=p0 && p1.content.x+100==t1.content.x && p1.content.y+100==t1.content.y{
                transient_followed=true;dunit::println!("[RELATED-EXT] transient followed parent dx={} dy={}",p1.content.x-p0.x,p1.content.y-p0.y)?;
            }
        }
        if parent.closed && popup.closed && transient.as_ref().is_some_and(|t|t.closed){
            session.request(0,Request::Disconnect)?;
            dunit::println!("[RELATED-EXT] OK popup refusal and decorated transient nonmodal scoped close")?;
            dunit::println!("[RELATED-WITNESS] OK parent move popup follow input scoped dismissal child first parent survives")?;
            return Ok(());
        }
    }
    Err(Error(libdunit::EAGAIN))
}
#[dunit::main]
fn main()->Result<()> {
    match witness(){Ok(())=>Ok(()),Err(e)=>{dunit::println!("[RELATED-WITNESS] FAIL {}",e)?;Err(e)}}
}
