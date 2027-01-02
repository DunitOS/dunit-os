#[repr(C)]
struct PollFd{fd:i32,events:i16,revents:i16}
const _:()={
    assert!(core::mem::size_of::<PollFd>()==8&&core::mem::align_of::<PollFd>()==4
        &&core::mem::offset_of!(PollFd,revents)==6);
};
unsafe extern "C"{fn poll(fds:*mut PollFd,count:usize,timeout:i32)->i32;}
const POLLIN:i16=1;
const POLLERR:i16=8;
const POLLHUP:i16=16;
const POLLNVAL:i16=32;
const MAX_STREAM:usize=8*1024*1024;
fn note(first:&mut Option<io::Error>,e:io::Error){if first.is_none(){*first=Some(e)}}
struct CaptureEnd{pipe:Option<ChildPipe>,saved:Option<i32>}
impl CaptureEnd{
    fn new(pipe:Option<ChildPipe>)->Self{Self{pipe,saved:None}}
    fn arm(&mut self)->io::Result<()>{
        if let Some(p)=&self.pipe{
            if !p.is_reader(){return Err(invalid())}
            let flags=p.flags()?;
            if flags&O_NONBLOCK==0{p.set_flags(flags|O_NONBLOCK)?;self.saved=Some(flags);}
        }Ok(())
    }
    fn row(&self)->PollFd{
        match &self.pipe{Some(p)=>PollFd{fd:p.raw_fd(),events:POLLIN,revents:0},None=>PollFd{fd:-1,events:0,revents:0}}
    }
    fn retire(&mut self,first:&mut Option<io::Error>){
        if let Some(p)=self.pipe.take(){
            if let Some(flags)=self.saved.take(){
                if let Err(e)=p.set_flags(flags){note(first,e)}
            }drop(p)
        }
    }
}
impl Drop for CaptureEnd{
    fn drop(&mut self){if let(Some(p),Some(flags))=(&self.pipe,self.saved){let _=p.set_flags(flags);}}
}
// Each stream is bounded at 8 MiB (16 MiB combined). On overflow or
// allocation failure consume/discard both finite streams to actual EOF
// before returning an error; never report a truncated successful output.
pub(crate) fn drain_output(out:Option<ChildPipe>,stdout:&mut Vec<u8>,err:Option<ChildPipe>,stderr:&mut Vec<u8>)->io::Result<()>{
    let mut ends=[CaptureEnd::new(out),CaptureEnd::new(err)];
    let mut first=None;
    if stdout.len()>MAX_STREAM||stderr.len()>MAX_STREAM{note(&mut first,io::Error::from_raw_os_error(27))}
    let mut dst=[stdout,stderr];
    for e in &mut ends{
        if let Err(error)=e.arm(){note(&mut first,error);e.retire(&mut first)}
    }
    let mut scratch=[0u8;4096];
    'drain: while ends.iter().any(|e|e.pipe.is_some()){
        let mut rows=[ends[0].row(),ends[1].row()];
        let r=unsafe{poll(rows.as_mut_ptr(),rows.len(),-1)};
        if r<0{let e=errno();if e.raw_os_error()==Some(4){continue}note(&mut first,e);break}
        if r==0||r as usize!=rows.iter().filter(|x|x.revents!=0).count(){note(&mut first,eio());break}
        for i in 0..2{
            let events=rows[i].revents;if events==0{continue}
            let Some(p)=ends[i].pipe.as_ref()else{note(&mut first,eio());break 'drain};
            if events&POLLNVAL!=0{note(&mut first,io::Error::from_raw_os_error(9));ends[i].retire(&mut first);continue}
            if events&!(POLLIN|POLLERR|POLLHUP)!=0{note(&mut first,eio());ends[i].retire(&mut first);continue}
            match p.read(&mut scratch){
                Ok(0)=>ends[i].retire(&mut first),
                Ok(n)=>if first.is_none(){
                    let needed=dst[i].len()+n;
                    if needed>MAX_STREAM{note(&mut first,io::Error::from_raw_os_error(27))}
                    else{
                        if needed>dst[i].capacity(){
                            let wanted=needed.next_power_of_two().min(MAX_STREAM)-dst[i].len();
                            if dst[i].try_reserve_exact(wanted).is_err(){note(&mut first,io::Error::from_raw_os_error(12))}
                        }
                        if first.is_none(){dst[i].extend_from_slice(&scratch[..n]);}
                    }
                },
                Err(e) if e.raw_os_error()==Some(4)=>{},
                Err(e) if e.raw_os_error()==Some(11)&&events&(POLLHUP|POLLERR)==0=>{},
                Err(e)=>{note(&mut first,e);ends[i].retire(&mut first)}
            }
        }
    }
    for e in &mut ends{e.retire(&mut first)}
    match first{Some(e)=>Err(e),None=>Ok(())}
}
