        if !matches!(&default,Stdio::Inherit)||!needs_stdin||
            [&self.stdin,&self.stdout,&self.stderr].iter().any(|s|!matches!(s,None|Some(Stdio::Inherit))){
            return unsupported()
        }
        // Native spawnp uses the parent PATH, not the supplied child envp.
        // Require an explicit absolute path rather than silently selecting it.
        if !Path::new(&self.program).is_absolute(){return unsupported()}
        if self.args.is_empty()||self.args.len()>16{return Err(too_big())}
        let argv:Vec<CString>=self.args.iter().map(|s|spawn_item(s.as_encoded_bytes())).collect::<io::Result<_>>()?;
        if argv[0].as_bytes().is_empty(){return Err(invalid())}
        for(k,_)in self.env.iter(){env_key(k)?;}
        let resolved=self.env.capture();
        if resolved.len()>16{return Err(too_big())}
        let env:Vec<CString>=resolved.iter().map(|(k,v)|env_line(k,v)).collect::<io::Result<_>>()?;
        let ap=pointers(&argv);let ep=pointers(&env);
        let mut actions=if let Some(cwd)=&self.cwd{
            let mut a=Actions::new()?;a.chdir(Path::new(cwd))?;Some(a)
        }else{None};
        let fa=actions.as_mut().map_or(ptr::null(),|a|a.0.as_mut_ptr().cast_const());
        let mut pid=-1;
        pstatus(unsafe{posix_spawn(&mut pid,argv[0].as_ptr(),fa,ptr::null(),ap.as_ptr(),ep.as_ptr())})?;
        if pid<=0{rtabort!("Dunit spawn returned invalid PID")}
        Ok((Process{pid,status:None},StdioPipes{stdin:None,stdout:None,stderr:None}))
