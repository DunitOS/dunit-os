#![no_std]
#![no_main]
//! Ordinary existing single-surface XFR1 clipboard regression.
extern crate alloc;
use core::time::Duration;
use dunit::{time::Instant,Error,Result,window::{Window,WindowEvent,IN_KEY},transfer::{Action,Kind,Payload,Status}};
const TEXT:&str="Legacy XFR1 clipboard ✓";
fn check(ok:bool)->Result<()>{if ok{Ok(())}else{Err(Error(libdunit::EIO))}}
fn paint(w:&mut Window,color:u32,badge:u32)->Result<()> {
    for _ in 0..4 {
        let(x,y)=w.size();
        let mut pixels=alloc::vec![color;(x*y)as usize];
        for yy in 18..46.min(y){for xx in 18..46.min(x){pixels[(yy*x+xx)as usize]=badge;}}
        if w.present_pixels(x,y,x as usize,&pixels)?{return Ok(());}
    }
    Err(Error(libdunit::EAGAIN))
}
fn run()->Result<()>{
    let app=dunit::env::var("DUNIT_APP_ID")?.ok_or(Error(libdunit::EINVAL))?;
    let(name,color)=match app.as_str(){
        "legacy_xfr_source"=>("S",0xffd06538),
        "legacy_xfr_target"=>("T",0xff237fa9),
        _=>return Err(Error(libdunit::EINVAL)),
    };
    let mut w=Window::open(360,220)?;
    check(w.transfers().is_ok())?;
    dunit::println!("[LEGACY-XFR] hello {} XFR1 enabled pid={}",name,libdunit::get_pid())?;
    let mut badge=0xff252630;paint(&mut w,color,badge)?;
    dunit::println!("[LEGACY-XFR] ready {}",name)?;
    let start=Instant::now()?;
    let(mut pending,mut copied,mut pastes)=(None,false,0u32);
    while start.elapsed()?<Duration::from_secs(120){
        let Some(ev)=w.next_event(Duration::from_millis(150))? else{continue;};
        match ev{
            WindowEvent::Resized{..}=>paint(&mut w,color,badge)?,
            WindowEvent::Input(input) if input.kind==IN_KEY && input.y as u8&libdunit::KEYMOD_CTRL!=0=>{
                if name=="S"&&input.x==0x2e&&!copied&&pending.is_none(){
                    pending=Some(w.transfers()?.publish_clipboard(Payload::text(TEXT).map_err(|e|Error(e.0))?,1,Action::Copy).map_err(|e|Error(e.0))?);
                }else if name=="T"&&input.x==0x2f&&pending.is_none(){
                    pending=Some(w.transfers()?.read_clipboard(dunit::text_clipboard::preferences()).map_err(|e|Error(e.0))?);
                }
            }
            WindowEvent::Transfer(event)=>{
                if name=="S"&&event.source&&event.message.kind==Kind::Result&&pending==Some(event.message.request){
                    check(event.message.arg0==Status::Ok as u32)?;
                    pending=None;copied=true;badge=0xffe6f4a0;paint(&mut w,color,badge)?;
                    dunit::println!("[LEGACY-XFR] S copied exact UTF8")?;
                }else if name=="T"&&event.message.kind==Kind::Data&&pending==Some(event.message.request){
                    check(event.payload.as_ref().and_then(|p|p.text_value())==Some(TEXT))?;
                    w.transfers()?.complete(event.message.transfer,Status::Ok).map_err(|e|Error(e.0))?;
                    pending=None;pastes+=1;badge=if pastes==1{0xfffdfdfd}else{0xff8cff81};
                    paint(&mut w,color,badge)?;
                    dunit::println!("[LEGACY-XFR] T pasted exact UTF8 count={}",pastes)?;
                }
            }
            WindowEvent::CloseRequested=>{
                check(if name=="S"{copied}else{pastes==2})?;
                w.close()?;
                dunit::println!("[LEGACY-XFR] OK {}",name)?;
                return Ok(());
            }
            _=>{}
        }
    }
    Err(Error(libdunit::EAGAIN))
}
#[dunit::main]
fn main()->Result<()>{match run(){Ok(())=>Ok(()),Err(e)=>{dunit::println!("[LEGACY-XFR] FAIL {}",e)?;Err(e)}}}
