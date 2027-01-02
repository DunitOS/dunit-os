pub struct Process{pid:i32,status:Option<ExitStatus>}
impl Process{
    pub fn id(&self)->u32{self.pid as u32}
    pub fn kill(&mut self)->io::Result<()>{
        // Already reaped is a legitimate no-op; an active child is not
        // signal-qualified by this stage. No stale PID operation.
        if self.status.is_some(){Ok(())}else{unsupported()}
    }
    fn collect(&mut self,options:i32)->io::Result<Option<ExitStatus>>{
        if let Some(s)=self.status{return Ok(Some(s))}
        loop {
            let mut status=0;
            let r=unsafe{waitpid(self.pid,&mut status,options)};
            if r<0{
                let e=errno();if e.raw_os_error()==Some(4){continue}return Err(e)
            }
            if r==0{if options==1{return Ok(None)}return Err(eio())}
            if r!=self.pid{return Err(eio())}
            // The pinned waitpid emits normal 8-bit exits or signal values.
            if !((0..=0xff00).contains(&status)&&status&0xff==0 || (1..=126).contains(&status)){
                return Err(eio())
            }
            let s=ExitStatus(status);self.status=Some(s);return Ok(Some(s))
        }
    }
    pub fn wait(&mut self)->io::Result<ExitStatus>{self.collect(0)?.ok_or_else(eio)}
    pub fn try_wait(&mut self)->io::Result<Option<ExitStatus>>{self.collect(1)}
}

