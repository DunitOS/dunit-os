#![no_std]
#![no_main]
//! Ordinary public SDK popup and transient fixture, using the existing native QMP witness.
extern crate alloc;
use core::time::Duration;
use dunit::{time::Instant,Error,Result,window::{PixelFormat,ProtocolEvent as Event,multi::{MultiWindowConnection,MultiEvent,SurfaceId,PresentOutcome,RelatedRole}}};
use gui_protocol_v1::wire::SurfaceGeometry;
const TOTAL:Duration=Duration::from_secs(120);
fn check(ok:bool)->Result<()>{if ok{Ok(())}else{Err(Error(libdunit::EIO))}}
struct Surface{
    id:SurfaceId,name:&'static str,color:u32,w:u32,h:u32,click:bool,typed:bool,survivor:bool,
    focus:bool,mapped:bool,closed:bool,last_geom:Option<SurfaceGeometry>,
}
impl Surface{
    fn new(session:&mut MultiWindowConnection,name:&'static str,color:u32,w:u32,h:u32,parent:Option<(SurfaceId,RelatedRole,i32,i32)>)->Result<Self>{
        let id=match parent{
            Some((parent,role,x,y))=>session.create_related(parent,role,x,y,w,h)?,
            None=>session.create_top_level(w,h)?,
        };
        let(w,h)=session.size(id)?;
        session.set_title(id,name)?;
        Ok(Self{id,name,color,w,h,click:false,typed:false,survivor:false,focus:false,mapped:false,closed:false,last_geom:None})
    }
    fn paint(&mut self,session:&mut MultiWindowConnection)->Result<()>{
        for _ in 0..4 {
            (self.w,self.h)=session.size(self.id)?;
            let mut pixels=alloc::vec![self.color;(self.w*self.h)as usize];
            for y in 18..46.min(self.h){for x in 18..46.min(self.w){pixels[(y*self.w+x)as usize]=if self.click{0xffe6f4a0}else{0xff252630};}}
            for y in 18..46.min(self.h){for x in 54..82.min(self.w){pixels[(y*self.w+x)as usize]=if self.typed{0xfffdfdfd}else{0xff252630};}}
            for y in 18..46.min(self.h){for x in 90..118.min(self.w){pixels[(y*self.w+x)as usize]=if self.survivor{0xff8cff81}else{0xff252630};}}
            match session.present_pixels(self.id,self.w,self.h,self.w as usize,&pixels)?{
                PresentOutcome::Presented=>{
                    dunit::println!("[RELATED-WITNESS] frame {} id={} {}x{} click={} typed={} survivor={}",self.name,self.id.raw(),self.w,self.h,self.click as u8,self.typed as u8,self.survivor as u8)?;
                    return Ok(());
                }
                PresentOutcome::NeedsResize=>continue,
                PresentOutcome::Retired=>return Err(Error(libdunit::EIO)),
            }
        }
        Err(Error(libdunit::EAGAIN))
    }
    fn close(&mut self,session:&mut MultiWindowConnection)->Result<()>{
        check(!self.closed)?;
        session.destroy(self.id)?;
        check(session.surface_id(self.id.raw()).is_none())?;
        self.closed=true;self.focus=false;self.mapped=false;
        dunit::println!("[RELATED-WITNESS] closed {} id={}",self.name,self.id.raw())?;Ok(())
    }
}
fn witness()->Result<()> {
    let mut session=MultiWindowConnection::connect_with_related(PixelFormat::Xrgb8888)?;
    check(session.supports_related()&&session.negotiated_features()==112)?;
    dunit::println!("[RELATED-WITNESS] hello exact features={} pid={}",session.negotiated_features(),libdunit::get_pid())?;
    let mut parent=Surface::new(&mut session,"P",0xffe05030,440,300,None)?;
    parent.paint(&mut session)?;
    let mut popup=Surface::new(&mut session,"C",0xff198fbc,220,130,Some((parent.id,RelatedRole::Popup,96,70)))?;
    popup.paint(&mut session)?;
    check(session.destroy(parent.id).err().is_some_and(|e|e.0==libdunit::EBUSY))?;
    check(session.surface_id(parent.id.raw())==Some(parent.id))?;
    dunit::println!("[SDK-RELATED] child-first local parent destroy refused")?;
    dunit::println!("[RELATED-WITNESS] both parent={} popup={} pid={}",parent.id.raw(),popup.id.raw(),libdunit::get_pid())?;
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
        let Some(packet)=session.next_event(Duration::from_millis(150))? else{continue;};
        let (id,event)=match packet{
            MultiEvent::Screen(info)=>{check(info.scale_milli==1000)?;continue;},
            MultiEvent::Resized{surface,width,height}=>{
                let target=if surface==parent.id{&mut parent}else if surface==popup.id{&mut popup}
                else if let Some(t)=transient.as_mut().filter(|s|s.id==surface){t}else{return Err(Error(libdunit::EIO));};
                if (width,height)!=(target.w,target.h){target.paint(&mut session)?;}
                continue;
            },
            MultiEvent::Surface{surface,event}=>(surface,event),
        };
        let popup_closed=popup.closed;
        let transient_closed=transient.as_ref().is_some_and(|s|s.closed);
        let transient_exists=transient.is_some();
        let mut open_transient=false;
        let target=if id==parent.id{&mut parent}else if id==popup.id{&mut popup}
            else if let Some(t)=transient.as_mut().filter(|s|s.id==id){t}else{return Err(Error(libdunit::EIO));};
        if target.closed{
            check(matches!(event,Event::KeyLeave|Event::PointerLeave|Event::SurfaceGeometry(SurfaceGeometry{mapped:false,..})))?;
            continue;
        }
        match event{
            Event::SurfaceGeometry(g)=>{
                check(g.valid())?;target.mapped=g.mapped;target.last_geom=Some(g);
                dunit::println!("[RELATED-WITNESS] geometry {} id={} {} {} {} {} mapped={}",target.name,target.id.raw(),g.content.x,g.content.y,g.content.w,g.content.h,g.mapped as u8)?;
                if g.mapped {
                    if target.name=="P"{
                        if let Some(first)=initial_parent{if g.content!=first{parent_moved=true;}}
                        else{initial_parent=Some(g.content);}
                    }else if target.name=="C"&&initial_popup.is_none(){initial_popup=Some(g.content);}
                    else if target.name=="T"&&transient_initial.is_none(){transient_initial=Some(g.content);}
                }
            }
            Event::KeyEnter{..}=>{target.focus=true;dunit::println!("[RELATED-WITNESS] focus {} id={}",target.name,target.id.raw())?;}
            Event::KeyLeave=>{target.focus=false;dunit::println!("[RELATED-WITNESS] blur {} id={}",target.name,target.id.raw())?;}
            Event::PointerButton{button:1,pressed:1,..}=>{
                check(target.name=="C" || popup_closed)?;
                if target.name=="C"{check(popup_followed)?;}
                if target.name=="P"&&transient_exists&&!transient_closed{
                    check(transient_followed)?;
                    transient_parent_outside=true;
                    dunit::println!("[RELATED-EXT] ordinary parent click while transient mapped")?;
                }
                target.click=true;target.paint(&mut session)?;
                dunit::println!("[RELATED-WITNESS] click {} id={}",target.name,target.id.raw())?;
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
                    if !popup_refused{popup_refused=true;dunit::println!("[RELATED-EXT] popup advisory close refused id={}",target.id.raw())?;continue;}
                    check(popup_responded)?;
                    dunit::println!("[RELATED-WITNESS] scoped popup dismissal id={}",target.id.raw())?;
                }else if target.name=="T"{
                    check(popup_closed&&transient_followed&&transient_parent_outside&&target.click&&target.typed)?;
                    dunit::println!("[RELATED-EXT] scoped transient close id={}",target.id.raw())?;
                }else{check(popup_closed&&transient_closed&&parent_survived_transient&&target.click&&target.typed)?;}
                target.close(&mut session)?;
            }
            Event::PointerEnter{..}|Event::PointerLeave|Event::PointerMotion{..}|Event::PointerButton{..}|Event::PointerAxis{..}|Event::Key{..}|Event::TextInput{..}=>{}
            _=>return Err(Error(libdunit::EIO)),
        }
        if open_transient{
            let geom=parent.last_geom.ok_or(Error(libdunit::EIO))?;
            check(geom.mapped)?;transient_origin=Some(geom.content);
            let mut t=Surface::new(&mut session,"T",0xff5aab62,240,150,Some((parent.id,RelatedRole::Transient,100,100)))?;
            t.paint(&mut session)?;
            dunit::println!("[RELATED-EXT] transient mapped request parent={} child={}",parent.id.raw(),t.id.raw())?;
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
            session.disconnect()?;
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
