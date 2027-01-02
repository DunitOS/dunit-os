// Keep native dup sources above fd 2 and alive until the spawn transaction
// returns. File duplicates are CLOEXEC; child-only dup2 clears the target flag.
enum SpawnEndpoint {
    Pipe { _owner: ChildPipe },
    File { _owner: File },
}

fn wire(a:&mut Actions,choice:Option<&Stdio>,default:&Stdio,target:i32,needs_stdin:bool)
    ->io::Result<(Option<ChildPipe>,Option<SpawnEndpoint>)>{
    if target==0&&choice.is_none()&&!needs_stdin{
        let(r,w)=pipe::pipe()?;a.dup2(r.raw_fd(),0)?;drop(w);
        return Ok((None,Some(SpawnEndpoint::Pipe{_owner:r})))
    }
    match choice.unwrap_or(default){
        Stdio::Inherit=>Ok((None,None)),
        Stdio::MakePipe=>{
            let(r,w)=pipe::pipe()?;let(parent,child)=if target==0{(w,r)}else{(r,w)};
            a.dup2(child.raw_fd(),target)?;
            Ok((Some(parent),Some(SpawnEndpoint::Pipe{_owner:child})))
        },
        Stdio::ExistingPipe(p)=>{
            if p.is_reader()!=(target==0){return Err(invalid())}
            a.dup2(p.raw_fd(),target)?;Ok((None,None))
        },
        Stdio::Null=>{
            a.open_null(target)?;Ok((None,None))
        },
        Stdio::InheritFile(file)=>{
            let copy=file.duplicate_for_spawn()?;
            a.dup2(copy.raw_fd(),target)?;
            Ok((None,Some(SpawnEndpoint::File{_owner:copy})))
        },
        Stdio::ParentStdout|Stdio::ParentStderr=>unsupported(),
    }
}
