#![no_std]
#![no_main]
//! Ordinary same-user clipboard Copy/Paste between two installed native apps.
//! Distinct authenticated connections; no host clipboard or legacy XFR1.
extern crate alloc;
use core::time::Duration;
use dunit::{time::Instant,Error,Result,window::{PixelFormat,ProtocolEvent as Event,multi::{MultiWindowConnection,MultiEvent,SurfaceId,PresentOutcome}}};
const TEXT:&str="Dunit clipboard ✓\nscoped";
fn check(ok:bool)->Result<()>{if ok{Ok(())}else{Err(Error(libdunit::EIO))}}
fn paint(s:&mut MultiWindowConnection,id:SurfaceId,color:u32,badge:u32)->Result<()> {
    for _ in 0..4 {
        let(w,h)=s.size(id)?;
        let mut pixels=alloc::vec![color;(w*h)as usize];
        for y in 18..46.min(h){for x in 18..46.min(w){pixels[(y*w+x)as usize]=badge;}}
        match s.present_pixels(id,w,h,w as usize,&pixels)?{
            PresentOutcome::Presented=>return Ok(()),
            PresentOutcome::NeedsResize=>continue,
            PresentOutcome::Retired=>return Err(Error(libdunit::EIO)),
        }
    }
    Err(Error(libdunit::EAGAIN))
}
fn run()->Result<()>{
    let app=dunit::env::var("DUNIT_APP_ID")?.ok_or(Error(libdunit::EINVAL))?;
    let(name,color)=match app.as_str(){
        "scoped_clipboard_source"=>("S",0xffd06538),
        "scoped_clipboard_target"=>("T",0xff237fa9),
        _=>return Err(Error(libdunit::EINVAL)),
    };
    let mut s=MultiWindowConnection::connect_with_clipboard(PixelFormat::Xrgb8888)?;
    check(s.supports_clipboard()&&s.negotiated_features()==496)?;
    dunit::println!("[CLIP-WITNESS] hello {} features=496 pid={}",name,libdunit::get_pid())?;
    let id=s.create_top_level(360,220)?;
    s.set_title(id,if name=="S"{"Clipboard Source"}else{"Clipboard Target"})?;
    let mut badge=0xff252630;
    paint(&mut s,id,color,badge)?;
    let start=Instant::now()?;
    let(mut copied,mut pasted,mut cleared,mut focus)=(false,false,false,false);
    while start.elapsed()?<Duration::from_secs(120){
        let Some(ev)=s.next_event(Duration::from_millis(150))? else{continue;};
        match ev{
            MultiEvent::Screen(_)=>{}
            MultiEvent::Resized{surface,..}=>{check(surface==id)?;paint(&mut s,id,color,badge)?;}
            MultiEvent::Surface{surface,event}=>{
                check(surface==id)?;
                match event{
                    Event::SurfaceGeometry(g) if g.mapped=>dunit::println!("[CLIP-WITNESS] geometry {} id={} {} {} {} {} mapped=1",name,id.raw(),g.content.x,g.content.y,g.content.w,g.content.h)?,
                    Event::KeyEnter{..}=>{focus=true;dunit::println!("[CLIP-WITNESS] focus {}",name)?;}
                    Event::KeyLeave=>{focus=false;dunit::println!("[CLIP-WITNESS] blur {}",name)?;}
                    Event::Key{usage:6,pressed:1,repeat:0,modifiers,..} if name=="S"&&modifiers&libdunit::KEYMOD_CTRL as u32!=0=>{
                        check(focus&&!copied)?;
                        // Ordinary local SDK length refusal: no oversized wire packet.
                        let long="x".repeat(193);
                        check(s.set_clipboard_text(id,&long)==Err(Error(libdunit::EFBIG)))?;
                        s.set_clipboard_text(id,TEXT)?;
                        copied=true;badge=0xffe6f4a0;paint(&mut s,id,color,badge)?;
                        dunit::println!("[CLIP-WITNESS] S copied exact UTF8 bytes={} bound=EFBIG",TEXT.len())?;
                    }
                    Event::Key{usage:25,pressed:1,repeat:0,modifiers,..} if name=="T"&&modifiers&libdunit::KEYMOD_CTRL as u32!=0=>{
                        check(focus)?;
                        let text=s.clipboard_text(id)?;
                        if !pasted{
                            check(text.as_deref()==Some(TEXT))?;
                            pasted=true;badge=0xfffdfdfd;
                            dunit::println!("[CLIP-WITNESS] T pasted exact UTF8 bytes={}",TEXT.len())?;
                        }else{
                            check(text.is_none())?;
                            cleared=true;badge=0xff8cff81;
                            dunit::println!("[CLIP-WITNESS] T empty after source disconnect")?;
                        }
                        paint(&mut s,id,color,badge)?;
                    }
                    Event::RequestClose=>{
                        check(if name=="S"{copied}else{pasted&&cleared})?;
                        s.destroy(id)?;s.disconnect()?;
                        dunit::println!("[CLIP-WITNESS] OK {}",name)?;
                        return Ok(());
                    }
                    _=>{}
                }
            }
        }
    }
    Err(Error(libdunit::EAGAIN))
}
#[dunit::main]
fn main()->Result<()>{match run(){Ok(())=>Ok(()),Err(e)=>{dunit::println!("[CLIP-WITNESS] FAIL {}",e)?;Err(e)}}}
