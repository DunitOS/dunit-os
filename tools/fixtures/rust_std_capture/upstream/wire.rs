// Own fresh child-side endpoints through the native spawn call. The actual
// child-only dup actions run before inherited CLOEXEC descriptors close.
fn wire(a:&mut Actions,choice:Option<&Stdio>,default:&Stdio,target:i32,needs_stdin:bool)
    ->io::Result<(Option<ChildPipe>,Option<ChildPipe>)>{
    if target==0&&choice.is_none()&&!needs_stdin{
        let(r,w)=pipe::pipe()?;a.dup2(r.raw_fd(),0)?;drop(w);
        return Ok((None,Some(r))) // real EOF for output's default stdin
    }
    match choice.unwrap_or(default){
        Stdio::Inherit=>Ok((None,None)),
        Stdio::MakePipe=>{
            let(r,w)=pipe::pipe()?;let(parent,child)=if target==0{(w,r)}else{(r,w)};
            a.dup2(child.raw_fd(),target)?;Ok((Some(parent),Some(child)))
        },
        Stdio::ExistingPipe(p)=>{
            if p.is_reader()!=(target==0){return Err(invalid())}
            a.dup2(p.raw_fd(),target)?;Ok((None,None))
        },
        _=>unsupported(),
    }
}
