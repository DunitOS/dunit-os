#![no_std]
#![no_main]
//! Ordinary native SDK multi-window witness. Uses only public SDK APIs.
extern crate alloc;
use core::time::Duration;
use dunit::{time::Instant,Error,Result,window::{PixelFormat,ProtocolEvent as Event,multi::{MultiWindowConnection,MultiEvent,SurfaceId,PresentOutcome}}};
use gui_protocol_v1::wire::SurfaceGeometry;
const TOTAL:Duration=Duration::from_secs(120);
fn check(ok:bool)->Result<()>{if ok{Ok(())}else{Err(Error(libdunit::EIO))}}
struct Surface{
    id:SurfaceId,name:&'static str,color:u32,w:u32,h:u32,click:bool,typed:bool,survivor:bool,resized:bool,
    focus:bool,mapped:bool,closed:bool,
}
impl Surface{
    fn new(session:&mut MultiWindowConnection,name:&'static str,color:u32,w:u32,h:u32)->Result<Self>{
        let id=session.create_top_level(w,h)?;
        let (w,h)=session.size(id)?;
        session.set_title(id,name)?;
        Ok(Self{id,name,color,w,h,click:false,typed:false,survivor:false,resized:false,focus:false,mapped:false,closed:false})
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
                    dunit::println!("[MULTI-WITNESS] frame {} id={} {}x{} click={} typed={} survivor={}",self.name,self.id.raw(),self.w,self.h,self.click as u8,self.typed as u8,self.survivor as u8)?;
                    return Ok(());
                }
                PresentOutcome::NeedsResize=>{self.resized=true;continue;}
                PresentOutcome::Retired=>return Err(Error(libdunit::EIO)),
            }
        }
        Err(Error(libdunit::EAGAIN))
    }
    fn close(&mut self,session:&mut MultiWindowConnection)->Result<()>{
        session.destroy(self.id)?;
        self.closed=true;self.focus=false;self.mapped=false;
        dunit::println!("[MULTI-WITNESS] closed {} id={}",self.name,self.id.raw())?;Ok(())
    }
}
fn witness()->Result<()>{
    let mut session=MultiWindowConnection::connect(PixelFormat::Xrgb8888)?;
    let screen=session.screen_info().ok_or(Error(libdunit::EIO))?;
    check(screen.scale_milli==1000)?;
    dunit::println!("[MULTI-WITNESS] hello exact features={} pid={}",session.negotiated_features(),libdunit::get_pid())?;
    // Only top-level resources, same authenticated session and process.
    let mut a=Surface::new(&mut session,"A",0xffe05030,400,280)?;
    a.paint(&mut session)?;
    let mut b=Surface::new(&mut session,"B",0xff198fbc,360,240)?;
    b.paint(&mut session)?;
    dunit::println!("[MULTI-WITNESS] both id_a={} id_b={} pid={}",a.id.raw(),b.id.raw(),libdunit::get_pid())?;
    let start=Instant::now()?;
    while start.elapsed()?<TOTAL{
        let Some(event)=session.next_event(Duration::from_millis(150))? else{continue;};
        let sibling_closed=a.closed;
        let (id,event)=match event{
            MultiEvent::Screen(info)=>{check(info.scale_milli==1000)?;continue;}
            MultiEvent::Resized{surface,width,height}=>{
                let target=if surface==a.id{&mut a}else if surface==b.id{&mut b}else{return Err(Error(libdunit::EIO));};
                let changed=(target.w,target.h)!=(width,height);
                target.w=width;target.h=height;
                if changed{target.resized=true;target.paint(&mut session)?;dunit::println!("[MULTI-WITNESS] resize {} id={} {}x{}",target.name,target.id.raw(),target.w,target.h)?;}
                continue;
            }
            MultiEvent::Surface{surface,event}=>(surface,event),
        };
        let target=if id==a.id{&mut a}else if id==b.id{&mut b}else{return Err(Error(libdunit::EIO));};
        if target.closed{
            // The one scoped destroy transaction may have deferred its normal
            // leave/unmapped geometry; never accept input or close for it.
            check(matches!(event,Event::KeyLeave|Event::PointerLeave|Event::SurfaceGeometry(SurfaceGeometry{mapped:false,..})))?;
            continue;
        }
        match event{
            Event::SurfaceGeometry(g)=>{
                check(g.valid())?;target.mapped=g.mapped;
                dunit::println!("[MULTI-WITNESS] geometry {} id={} {} {} {} {} mapped={}",target.name,target.id.raw(),g.content.x,g.content.y,g.content.w,g.content.h,g.mapped as u8)?;
            }
            Event::KeyEnter{..}=>{target.focus=true;dunit::println!("[MULTI-WITNESS] focus {} id={}",target.name,target.id.raw())?;}
            Event::KeyLeave=>{target.focus=false;dunit::println!("[MULTI-WITNESS] blur {} id={}",target.name,target.id.raw())?;}
            Event::PointerButton{button:1,pressed:1,..}=>{
                dunit::println!("[MULTI-WITNESS] pointer-down {} id={}",target.name,target.id.raw())?;
                if !target.click{target.click=true;target.paint(&mut session)?;dunit::println!("[MULTI-WITNESS] click {} id={}",target.name,target.id.raw())?;}
            }
            Event::Key{usage,pressed:1,repeat:0,..}=>{
                check(target.focus)?;
                match usage {
                    4=>check(target.name=="A" && !sibling_closed)?,
                    5=>check(target.name=="B" && !sibling_closed)?,
                    6=>check(target.name=="B" && sibling_closed)?,
                    _=>{}
                }
                if usage==if target.name=="A"{4}else{5}{
                    target.typed=true;target.paint(&mut session)?;dunit::println!("[MULTI-WITNESS] key {} usage={}",target.name,usage)?;
                }else if target.name=="B" && sibling_closed && usage==6{
                    target.survivor=true;target.paint(&mut session)?;dunit::println!("[MULTI-WITNESS] survivor B usage=6")?;
                }
            }
            Event::RequestClose=>{
                if target.name=="A"{check(target.click&&target.typed&&target.resized)?;}
                else{check(sibling_closed&&target.click&&target.typed&&target.survivor)?;}
                target.close(&mut session)?;
            }
            Event::PointerEnter{..}|Event::PointerLeave|Event::PointerMotion{..}|Event::PointerButton{..}|Event::PointerAxis{..}|Event::Key{..}|Event::TextInput{..}=>{}
            _=>return Err(Error(libdunit::EIO)),
        }
        if a.closed && b.closed{
            session.disconnect()?;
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
