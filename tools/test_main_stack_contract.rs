#![allow(dead_code)]
#[path = "../kernel/src/exec_limits.rs"] mod exec_limits;
#[path = "../kernel/src/elf/decoder.rs"] mod decoder;
#[path = "../kernel/src/elf/initial_stack.rs"] mod initial_stack;
use decoder::*;
use initial_stack::*;
const TOP:usize=0x0000_7fff_ffff_f000;
const NOTE:usize=0x500;
const PH:usize=64;
const LEN:usize=56;
fn u16(b:&mut [u8],i:usize,v:u16){b[i..i+2].copy_from_slice(&v.to_le_bytes());}
fn u32(b:&mut [u8],i:usize,v:u32){b[i..i+4].copy_from_slice(&v.to_le_bytes());}
fn u64(b:&mut [u8],i:usize,v:u64){b[i..i+8].copy_from_slice(&v.to_le_bytes());}
fn note(b:&mut [u8],i:usize,size:usize) {
    u32(b,i,6);u32(b,i+4,16);u32(b,i+8,DUNIT_STACK_NOTE_TYPE);
    b[i+12..i+18].copy_from_slice(b"DUNIT\0");
    u32(b,i+20,1);u32(b,i+24,0);u64(b,i+28,size as u64);
}
fn image(request:Option<usize>)->Vec<u8>{
    let mut b=vec![0u8;PAGE_SIZE];
    b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    u16(&mut b,16,ELF_TYPE_EXEC);u16(&mut b,18,ELF_MACHINE_X86_64);
    u32(&mut b,20,1);u64(&mut b,24,0x400300);u64(&mut b,32,PH as u64);
    u16(&mut b,52,64);u16(&mut b,54,LEN as u16);u16(&mut b,56,3);
    u32(&mut b,PH,PT_LOAD);u32(&mut b,PH+4,PF_R|PF_X);
    u64(&mut b,PH+16,0x400000);u64(&mut b,PH+24,0x400000);
    u64(&mut b,PH+32,PAGE_SIZE as u64);u64(&mut b,PH+40,PAGE_SIZE as u64);u64(&mut b,PH+48,PAGE_SIZE as u64);
    let st=PH+LEN;u32(&mut b,st,PT_GNU_STACK);u32(&mut b,st+4,PF_R|PF_W);
    let nt=PH+2*LEN;u32(&mut b,nt,4);u32(&mut b,nt+4,PF_R);
    u64(&mut b,nt+8,NOTE as u64);u64(&mut b,nt+16,0x400000+NOTE as u64);u64(&mut b,nt+24,0x400000+NOTE as u64);
    u64(&mut b,nt+32,36);u64(&mut b,nt+40,36);u64(&mut b,nt+48,4);
    if let Some(size)=request{note(&mut b,NOTE,size);}
    else{note(&mut b,NOTE,DEFAULT_MAIN_STACK);u32(&mut b,NOTE+8,77);} // unknown note inert
    b
}
fn decode(b:&[u8])->ElfDecoder<'_>{ElfDecoder::parse(b,Architecture::X86_64).unwrap()}
#[test] fn default_and_explicit_sizes(){
    for req in [None,Some(64*1024),Some(256*1024),Some(MAX_MAIN_STACK)]{
        let b=image(req);let d=decode(&b);let size=req.unwrap_or(DEFAULT_MAIN_STACK);
        assert_eq!(d.main_stack_request(),Ok(req));
        assert_eq!(d.main_stack_range(TOP),Ok(TOP-size..TOP));
        let p=d.validated_image(0,PAGE_SIZE..TOP-size-PAGE_SIZE).unwrap();
        assert_eq!(p.main_stack_request(),req);
        assert!(!p.executable_stack());
    }
}
#[test] fn bounded_and_unique_requests(){
    for size in [0,1,PAGE_SIZE,DEFAULT_MAIN_STACK+1,MAX_MAIN_STACK+PAGE_SIZE]{
        let b=image(Some(size));assert_eq!(decode(&b).main_stack_request(),Err(ElfError::InvalidProgramHeader));
    }
    for (offset,val) in [(NOTE+20,2),(NOTE+24,1),(NOTE+4,12)]{
        let mut b=image(Some(256*1024));u32(&mut b,offset,val);
        assert_eq!(decode(&b).main_stack_request(),Err(ElfError::InvalidProgramHeader));
    }
    let mut b=image(Some(256*1024));note(&mut b,NOTE+36,256*1024);
    let nt=PH+2*LEN;u64(&mut b,nt+32,72);u64(&mut b,nt+40,72);
    assert_eq!(decode(&b).main_stack_request(),Err(ElfError::InvalidProgramHeader));
}
#[test] fn guard_and_nx_request_requirements(){
    let mut b=image(Some(256*1024));
    let guard=TOP-256*1024-PAGE_SIZE;
    // Validated LOAD must stay entirely below the reserved lower guard.
    u64(&mut b,PH+16,guard as u64);u64(&mut b,PH+24,guard as u64);u64(&mut b,24,(guard+0x300)as u64);
    assert!(matches!(decode(&b).validated_image(0,PAGE_SIZE..guard),Err(ElfError::InvalidProgramHeader)));
    let mut b=image(Some(256*1024));u32(&mut b,PH+LEN+4,PF_R|PF_W|PF_X);
    assert!(matches!(decode(&b).validated_image(0,PAGE_SIZE..guard),Err(ElfError::InvalidProgramHeader)));
}
#[test] fn marked_image_never_accepts_ambiguous_second_note_segment(){
    for req in [None,Some(256*1024)] {
        for (off,filesz,alignment) in [(0x700,65537,4),(0x5000,36,4),(0x700,36,16)] {
            let mut b=image(req);u16(&mut b,56,4);
            let at=PH+3*LEN;u32(&mut b,at,4);u32(&mut b,at+4,PF_R);
            u64(&mut b,at+8,off);u64(&mut b,at+32,filesz);u64(&mut b,at+40,filesz);u64(&mut b,at+48,alignment);
            let actual=decode(&b).main_stack_request();
            if req.is_some(){assert_eq!(actual,Err(ElfError::InvalidProgramHeader));}
            else{assert_eq!(actual,Ok(None));}
        }
    }
}
#[test] fn marked_arm_remains_unsupported(){
    let mut b=image(Some(256*1024));u16(&mut b,18,ELF_MACHINE_AARCH64);
    let d=ElfDecoder::parse(&b,Architecture::Aarch64).unwrap();
    assert_eq!(d.main_stack_request(),Err(ElfError::InvalidProgramHeader));
}
#[test] fn exact_verified_auxv_for_default_and_large_range(){
    for size in [DEFAULT_MAIN_STACK,256*1024]{
        let low=TOP-size;
        let args=[b"app".as_slice()];let env=[b"A=B".as_slice()];
        let headers=[0x55u8;56];let rnd=[0x44u8;16]; // host serializer only
        let image=StackImage{entry:0x400300,phent:56,phnum:1,mapped_phdr:Some(0x400040),header_bytes:&headers,interpreter_base:Some(0x20000000)};
        let p=plan_verified_x86_main(low..TOP,image,&args,&env,StackRandom::Trusted(&rnd)).unwrap();
        let mut sink=vec![0u8;size];
        let regs=p.write_to(&mut sink,|_,r|{assert!(r.start>=low&&r.end==TOP);Ok::<(),()>(())},|s,a,b|{
            let i=a-low;s[i..i+b.len()].copy_from_slice(b);Ok(())}).unwrap();
        let word=|a:usize|u64::from_le_bytes(sink[a-low..a-low+8].try_into().unwrap());
        let mut at=regs.envp+16;let mut aux=std::collections::BTreeMap::new();
        loop{let key=word(at);let val=word(at+8);at+=16;if key==0{assert_eq!(val,0);break;}assert!(aux.insert(key,val).is_none());}
        assert_eq!(aux.len(),12);assert_eq!(aux[&7],0x20000000);
        assert_eq!(aux[&AT_DUNIT_STACK_VERSION],1);
        assert_eq!(aux[&AT_DUNIT_STACK_BASE],low as u64);
        assert_eq!(aux[&AT_DUNIT_STACK_SIZE],size as u64);
        assert_eq!(aux[&AT_DUNIT_STACK_GUARD],PAGE_SIZE as u64);
        assert_eq!(regs.rsp%16,8);
    }
}
