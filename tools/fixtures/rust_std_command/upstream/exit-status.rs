#[derive(PartialEq,Eq,Clone,Copy,Debug,Default)]
pub struct ExitStatus(i32);
impl ExitStatus{
    pub fn exit_ok(&self)->Result<(),ExitStatusError>{
        match NonZero::new(self.0){Some(n)=>Err(ExitStatusError(n)),None=>Ok(())}
    }
    pub fn code(&self)->Option<i32>{(self.0&0x7f==0).then_some((self.0>>8)&0xff)}
    pub fn exit_code(self)->Option<ExitCode>{self.code().map(|n|ExitCode(n as u8))}
}
impl fmt::Display for ExitStatus{
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{
        if let Some(n)=self.code(){write!(f,"exit status: {n}")}else{write!(f,"signal: {}",self.0&0x7f)}
    }
}
#[derive(Copy,Clone,Debug,Eq,PartialEq)]
pub struct ExitStatusError(NonZero<i32>);
impl Into<ExitStatus> for ExitStatusError{
    fn into(self)->ExitStatus{ExitStatus(self.0.get())}
}
impl ExitStatusError{
    pub fn code(self)->Option<NonZero<i32>>{ExitStatus(self.0.get()).code().and_then(NonZero::new)}
}

