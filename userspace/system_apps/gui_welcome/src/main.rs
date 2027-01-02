#![no_std]
#![no_main]
//! Native retained SDK welcome and guided disk installation. Privileged
//! operations travel only through the inherited private Live endpoint.
extern crate alloc;
use alloc::{format,string::String,sync::Arc,vec,vec::Vec};
use dunit::ui::{Component,ComponentWindow,InputOptions,RasterImage,View};
use dunit::{time::{Duration,Instant},window::WindowEvent};
use dunit_install_ui as wire;
use wire::{Kind,Request};
mod apply_wait;
// The whole disk transaction has per-I/O bounds but no absolute broker
// reply deadline. A lost/expired response is uncertain, never cancellation.
const APPLY_WAIT:Duration=Duration::from_secs(600);

const STYLE:&str=r#"
Column#main { padding: 22; gap: 12; background: $window-bg; }
Row#hero { padding: 2; gap: 12; height: 74; background: $window-bg; }
Image#logo { width: 58; height: 58; }
Column#headline { padding: 0; gap: 0; background: $window-bg; }
Text#title { font-size: 25; color: $text; padding: 0; }
Text#subtitle { color: $muted; font-size: 13; padding: 0; }
Text.section { font-size: 17; color: $text; padding: 2; }
Text.muted { color: $muted; font-size: 13; }
Text.warning { color: $accent; font-size: 14; }
Column.card { background: $surface; radius: $radius; border-width: $border; border-color: $line; padding: 14; gap: 8; }
Row.actions { padding: 0; gap: 10; background: $window-bg; }
Button { height: 38; }
Button.primary { background: $accent; color: $window-bg; height: 42; }
Button.primary:hover, Button.primary:focus { border-color: $text; }
Button#guide, Button#info { width: fill; }
Text#live { width: fill; }
Button.selected { border-color: $accent; color: $accent; }
Scroll#details { height: fill; border-width: $border; border-color: $line; background: $surface; padding: 8; }
Text.line { color: $text; font-size: 12; padding: 2; }
Input { height: 38; }
"#;
#[derive(Clone,Copy,PartialEq,Eq)]
enum Page{Home,Guide,Info,Disk,Review,Done}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Mode{Whole,Free,Partition}
#[derive(Clone)]
enum Message{
 Install,Guide,Info,Home,Close,Choose(String),Mode(Mode),Size(String),Partition(String),
 Preview,ConfirmText(String),Confirm,Cancel,Refresh,Reply(Kind,u32,String),Lost,
}
struct Model{
 fd:u32,logo:Option<Arc<RasterImage>>,page:Page,mode:Mode,device:String,
 size:String,partition:String,confirm:String,token:Option<u32>,pending_apply:Option<u32>,busy:bool,finished:bool,
 details:String,status:String,disks:Vec<(String,u64)>,unknown:bool,
}
impl Model{
 fn new(fd:u32)->Self{
  let logo=dunit_image::load_auto("/assets/images/logo.png").ok().and_then(|image|{
    let(w,h)=(image.width,image.height);
    if w==0||h==0||w>1024||h>1024{return None;}
    let v=image.rgba();
    let mut px=vec![0u8;56*56*4];
    // Box-filter the original high-resolution mark in premultiplied space,
    // preserving straight-alpha output for the SDK image control.
    for y in 0..56{for x in 0..56{
      let(x0,x1)=(x*w/56,((x+1)*w/56).max(x*w/56+1).min(w));
      let(y0,y1)=(y*h/56,((y+1)*h/56).max(y*h/56+1).min(h));
      let(mut r,mut g,mut b,mut a,mut n)=(0u32,0u32,0u32,0u32,0u32);
      for sy in y0..y1{for sx in x0..x1{let i=(sy*w+sx)*4;let alpha=v[i+3] as u32;
        r+=v[i] as u32*alpha;g+=v[i+1] as u32*alpha;b+=v[i+2] as u32*alpha;a+=alpha;n+=1;
      }}
      let i=(y*56+x)*4;
      if a>0{px[i]=(r/a)as u8;px[i+1]=(g/a)as u8;px[i+2]=(b/a)as u8;}
      if n>0{px[i+3]=(a/n)as u8;}
    }}
    RasterImage::new(56,56,px).map(Arc::new)
  });
  Self{fd,logo,page:Page::Home,mode:Mode::Free,device:String::new(),size:"10240".into(),partition:String::new(),
   confirm:String::new(),token:None,pending_apply:None,busy:false,finished:false,details:String::new(),status:String::new(),disks:Vec::new(),unknown:false}
 }
 fn send(&mut self,req:Request<'_>){
  let bytes=wire::encode(req);let n=libdunit::write(self.fd as usize,bytes.as_bytes());
  if n==bytes.len() as isize{self.busy=true;self.status="Working…".into();}
  else{self.busy=false;self.status="The private installer endpoint is unavailable.".into();}
 }
 fn parse_disks(&mut self){
  self.disks.clear();
  for line in self.details.lines(){
   let mut words=line.split_whitespace();
   let Some(name)=words.next() else{continue};let _=words.next();
   let Some(bytes)=words.next().and_then(|s|s.parse::<u64>().ok())else{continue};
   if words.next()==Some("disk")&&wire::device_name(name){self.disks.push((name.into(),bytes));}
  }
 }
 fn header(&self,title:&str,subtitle:&str)->View<Message>{
  let mut children=Vec::new();
  if let Some(logo)=&self.logo{children.push(View::image("logo","Dunit logo",logo.clone()));}
  children.push(View::column("headline",vec![View::text("title",title),View::text("subtitle",subtitle)]));
  View::row("hero",children)
 }
 fn detail_lines(&self)->View<Message>{
  let lines=self.details.lines().take(80).enumerate().map(|(i,l)|View::text(format!("line{i}"),l).class("line")).collect();
  View::scroll("details","Installer details",lines)
 }
 fn expected(&self)->&'static str{if self.mode==Mode::Whole{"ERASE"}else{"INSTALL"}}
 fn home(&self)->Vec<View<Message>>{vec![
  self.header("Welcome to Dunit","DunitOS • Live desktop"),
  View::column("intro",vec![View::text("intro-title","Make yourself at home").class("section"),
   View::text("intro-body","Explore Dunit in the live session, or install it to a disk when you are ready.").class("muted")]).class("card"),
  View::column("install-card",vec![View::text("install-title","Install DunitOS").class("section"),
   View::text("install-body","Choose unused space, replace a partition, or erase a disk.").class("muted"),
   View::text("install-detail","Review the exact plan before any changes are made.").class("muted"),
   View::button("install","Launch installer",Message::Install).class("primary")]).class("card"),
  View::row("tools",vec![View::button("guide","Installation guide",Message::Guide),View::button("info","System information",Message::Info)]).class("actions"),
  View::row("footer",vec![View::text("live","Live session • Nothing has been installed").class("muted"),View::button("try","Continue exploring",Message::Close)]).class("actions")
 ]}
 fn disk(&self)->Vec<View<Message>>{
  let mut v=vec![self.header("Disk installer","Step 1 of 2 • Choose a target")];
  let devices=self.disks.iter().enumerate().map(|(i,(name,size))|{
    let button=View::button(format!("disk{i}"),format!("{}  —  {:.1} GiB",name,*size as f64/1073741824.0),Message::Choose(name.clone())).disabled(self.busy);
    if name==&self.device{button.class("selected")}else{button}
  }).collect();
  v.push(View::column("disk-list",devices).class("card"));
  v.push(View::row("modes",vec![
   View::toggle_button("free","Free space",self.mode==Mode::Free,Message::Mode(Mode::Free)),
   View::toggle_button("part","Replace partition",self.mode==Mode::Partition,Message::Mode(Mode::Partition)),
   View::toggle_button("whole","Erase disk",self.mode==Mode::Whole,Message::Mode(Mode::Whole))
  ]).class("actions"));
  match self.mode{
   Mode::Free=>v.push(View::input("size","Size in MiB",self.size.clone(),Message::Size,InputOptions::default())),
   Mode::Partition=>v.push(View::input("partition","GPT partition number",self.partition.clone(),Message::Partition,InputOptions::default())),
   Mode::Whole=>v.push(View::text("erase-warning","WARNING: All partitions and files on the selected disk will be lost.").class("warning")),
  }
  v.push(self.detail_lines());
  v.push(View::text("status",self.status.clone()).class("muted"));
  v.push(View::row("actions",vec![View::button("back","Back",Message::Home).disabled(self.busy),
   View::button("refresh","Refresh disks",Message::Refresh).disabled(self.busy),
   View::button("preview","Review installation plan",Message::Preview).class("primary").disabled(self.busy||self.device.is_empty())]).class("actions"));v
 }
 fn review(&self)->Vec<View<Message>>{vec![
  self.header("Review your installation","Step 2 of 2 • Confirm the exact disk plan"),
  View::text("warning",match self.mode{Mode::Whole=>"This will erase the entire selected disk.",Mode::Partition=>"This will erase all contents of the selected partition.",Mode::Free=>"Only previously unallocated space will be used."}).class("warning"),
  self.detail_lines(),
  View::text("confirm-label",format!("Type {} to approve this plan.",self.expected())).class("section"),
  View::input("confirm","Confirmation",self.confirm.clone(),Message::ConfirmText,InputOptions::default()).disabled(self.busy),
  View::text("status",self.status.clone()).class("muted"),
  View::row("actions",vec![View::button("cancel","Cancel",Message::Cancel).disabled(self.busy),
   View::button("commit","Install now",Message::Confirm).class("primary").disabled(self.busy||self.token.is_none()||self.confirm!=self.expected())]).class("actions")
 ]}
}
impl Component for Model{
 type Message=Message;
 fn update(&mut self,m:Message){
  match m{
   Message::Install=>{self.page=Page::Disk;self.send(Request::List);}
   Message::Guide=>self.page=Page::Guide,
   Message::Info=>self.page=Page::Info,
   Message::Home if !self.busy=>{self.page=Page::Home;self.status.clear();}
   Message::Close if !self.busy=>self.finished=true,
   Message::Choose(d) if !self.busy=>self.device=d,
   Message::Mode(m) if !self.busy=>self.mode=m,
   Message::Size(s) if !self.busy=>self.size=s,
   Message::Partition(s) if !self.busy=>self.partition=s,
   Message::ConfirmText(s) if !self.busy=>self.confirm=s,
   Message::Refresh if !self.busy=>self.send(Request::List),
   Message::Preview if !self.busy=>{
    let dev=self.device.clone();
    if !wire::device_name(&dev){self.status="Select a disk first.".into();return;}
    let req=match self.mode{
     Mode::Whole=>Request::Whole(&dev),
     Mode::Free=>match self.size.parse::<u64>(){Ok(n) if n>0&&n<=1_048_576=>Request::Free(&dev,n),_=>{self.status="Enter a valid size in MiB.".into();return;}},
     Mode::Partition=>match self.partition.parse::<u32>(){Ok(n) if (1..=128).contains(&n)=>Request::Partition(&dev,n),_=>{self.status="Enter a GPT partition number from 1 to 128.".into();return;}},
    };self.send(req);
   }
   Message::Confirm if !self.busy&&self.confirm==self.expected()=>{
    if let Some(token)=self.token.take(){
     // Dispatching this input also redraws the busy frame. The private
     // synchronous installer must not start until that draw has succeeded.
     self.pending_apply=Some(token);self.busy=true;self.status="Working…".into();
    }
   }
   Message::Cancel if !self.busy=>{self.token=None;self.send(Request::Cancel);}
   Message::Reply(kind,token,body)=>{
    self.busy=false;self.pending_apply=None;
    match kind{
     Kind::List=>{self.details=body;self.parse_disks();let _=dunit::println!("[WELCOME] disks loaded count={}",self.disks.len());self.status=if self.disks.is_empty(){"No supported disk found.".into()}else{"Select a disk and installation mode.".into()};}
     Kind::Plan=>{let _=dunit::println!("[WELCOME] exact plan preview received token={}",token);self.details=body;self.token=Some(token);self.confirm.clear();self.page=Page::Review;self.status="No changes have been made.".into();}
     Kind::Success=>{self.details=body;self.page=Page::Done;self.unknown=false;self.status="Installation completed. Restart and select the installed disk in firmware.".into();}
     Kind::Unknown=>{let _=dunit::println!("[WELCOME] installation outcome uncertain");self.details=body;self.page=Page::Done;self.unknown=true;self.status="The installation outcome could not be verified. Do not retry blindly.".into();}
     Kind::Error=>{self.status=body;if self.page==Page::Review&&self.token.is_none(){self.page=Page::Done;self.unknown=true;self.details=self.status.clone();}}
     Kind::Cancelled=>{let _=dunit::println!("[WELCOME] installer plan cancelled");self.page=Page::Disk;self.token=None;self.confirm.clear();self.send(Request::List);}
    }
   }
   Message::Lost=>{self.busy=false;self.pending_apply=None;self.token=None;self.page=Page::Done;self.unknown=true;self.status="The installer response is unavailable or timed out. Inspect the disk before retrying.".into();}
   _=>{}
  }
 }
 fn view(&self)->View<Message>{
  let children=match self.page{
   Page::Home=>self.home(),Page::Disk=>self.disk(),Page::Review=>self.review(),
   Page::Guide=>vec![self.header("Installation guide","Choose the right mode for your machine"),
    View::column("guide-card",vec![View::text("g1","Free space").class("section"),View::text("g2","Uses already unallocated space. No occupied partitions are shrunk."),
     View::text("g3","Replace partition").class("section"),View::text("g4","Destroys the chosen partition's contents; other partitions are preserved."),
     View::text("g5","Erase disk").class("section"),View::text("g6","Replaces the entire selected disk. Back up files first.")]).class("card"),
    View::button("back","Back to Welcome",Message::Home)],
   Page::Info=>{let stats=dunit::system::stats().ok();let disp=dunit::system::display_info();
    vec![self.header("System information","Live DunitOS session"),
      View::column("sys-card",vec![View::text("arch","Architecture: x86_64"),
       View::text("display",disp.map_or("Display information unavailable".into(),|d|format!("Display: {} × {}",d.width,d.height))),
       View::text("ram",stats.as_ref().map_or("Memory information unavailable".into(),|s|format!("Memory: {} MiB total, {} MiB free",s.pmm_total_bytes/1048576,s.pmm_free_bytes/1048576))),
       View::text("processes",stats.as_ref().map_or("Process count unavailable".into(),|s|format!("Processes: {}",s.process_total))),
       View::text("session","Session: Dunit-WM Live")]).class("card"),View::button("back","Back to Welcome",Message::Home)]}
   Page::Done=>vec![self.header(if self.unknown{"Installation status"}else{"Installation complete"},"DunitOS disk installer"),
    View::text("result",self.status.clone()).class("section"),self.detail_lines(),View::button("close","Close",Message::Close)],
  };
  View::column("main",children)
 }
}

#[dunit::main]
fn main()->dunit::Result<()>{
 let args=dunit::args::args()?;
 let fd=args.get(1).and_then(|v|v.strip_prefix("--installer-fd=")).and_then(|v|v.parse::<u32>().ok()).filter(|v|*v>=3)
  .ok_or(dunit::Error(dunit::errno::EACCES))?;
 // Never let an app launched from this UI inherit the private endpoint.
 if libdunit::syscall3(libdunit::SYSCALL_FCNTL,fd as usize,1,1)<0{
  return Err(dunit::Error(dunit::errno::EACCES));
 }
 // Verify the ordinary GUI process is not privileged: even a read-only
 // installer preview must be refused outside the private endpoint.
 let mut deny=[0u8;128];
 if libdunit::terminal_diag("install.dunit nvme0n1 --plan-free 10240",&mut deny)!=libdunit::EPERM{
  return Err(dunit::Error(dunit::errno::EACCES));
 }
 let mut ui=ComponentWindow::open_themed_with_style(720,540,Model::new(fd),STYLE)?;
 dunit::println!("[WELCOME] native SDK window presented; direct installer denied")?;
 let mut buf=[0u8;wire::MAX_PACKET];
 loop{
  if let Some(token)=ui.component().pending_apply{
   // next_event returned only after presenting the disabled busy controls.
   // The broker's terminal diagnostic is synchronous: drawing or polling
   // window transactions during APPLY can exhaust the SDK's compositor
   // deadline and permanently fail the window before the real result arrives.
   // Send exactly once, then wait on only this inherited private endpoint.
   let deadline=Instant::now().ok().and_then(|now|now.checked_add(APPLY_WAIT));
   let reply=deadline.and_then(|deadline|apply_wait::once(
    ||Instant::now().is_ok_and(|now|now<deadline),
    ||{let bytes=wire::encode(Request::Apply(token));
       libdunit::write(fd as usize,bytes.as_bytes())==bytes.len() as isize},
    ||{
     let n=libdunit::read(fd as usize,&mut buf);
     if n==libdunit::EAGAIN{return apply_wait::Poll::Pending;}
     if n<=0||n as usize>buf.len(){return apply_wait::Poll::Lost;}
     match wire::parse_reply(&buf[..n as usize]){
      Some((kind,received,body)) if matches!(kind,Kind::Success|Kind::Unknown|Kind::Error)
       && (received==token||(kind==Kind::Error&&received==0))=>
       apply_wait::Poll::Reply(Message::Reply(kind,received,body.into())),
      _=>apply_wait::Poll::Lost,
     }
    },
    ||{
     let Ok(now)=Instant::now() else{return false;};
     let remaining=deadline.saturating_duration_since(now);
     !remaining.is_zero()&&dunit::time::sleep(remaining.min(Duration::from_millis(40))).is_ok()
    },
   )).unwrap_or(Message::Lost);
   let success=matches!(&reply,Message::Reply(Kind::Success,_,_));
   ui.update(reply)?;
   // This strict marker describes the successful redraw, not merely a
   // received result or a disk transaction that might have committed.
   if success{dunit::println!("[WELCOME] installation success rendered")?;}
   continue;
  }
  match ui.next_event(Duration::from_millis(40))?{
   Some(WindowEvent::CloseRequested) if !ui.component().busy=>break,
   _=>{}
  }
  if ui.component().finished{break;}
  if ui.component().pending_apply.is_some(){continue;}
  if ui.component().busy{
   let n=libdunit::read(fd as usize,&mut buf);
   if n>0&&n as usize<=buf.len(){
    match wire::parse_reply(&buf[..n as usize]){
     Some((kind,token,body))=>ui.update(Message::Reply(kind,token,body.into()))?,
     None=>ui.update(Message::Lost)?,
    }
   }else if n!=libdunit::EAGAIN{ui.update(Message::Lost)?;}
  }
 }
 let _=libdunit::close(fd as usize);
 ui.close()
}
