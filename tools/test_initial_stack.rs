#![allow(dead_code)]
#[path = "../kernel/src/exec_limits.rs"] mod exec_limits;
#[path = "../kernel/src/elf/decoder.rs"] mod decoder;
#[path = "../kernel/src/elf/initial_stack.rs"] mod initial_stack;
use core::ops::Range;
#[cfg(not(test))]
use decoder::{Architecture, ElfDecoder};
use initial_stack::{InitialStack, StackAbi, StackImage, StackPlan, StackRandom};
const TOP: usize = 0x0000_7fff_ffff_f000;
const LOW: usize = TOP - 65536;
const HEADERS: [u8; 112] = [0x53;112];
// Deterministic host comparison only; never supplied to a running guest.
const TEST_RANDOM: [u8;16] = *b"test-stack-bytes";

struct Sink { base:usize, bytes: Vec<u8>, writes: usize, reject:bool, fail_after:Option<usize> }
impl Sink {
    fn new() -> Self { Self {base:LOW,bytes:vec![0;TOP-LOW],writes:0,reject:false,fail_after:None} }
    fn preflight(&mut self, r:Range<usize>)->Result<(),()> {
        if self.reject || r.start<self.base || r.end>self.base + self.bytes.len() {Err(())} else {Ok(())}
    }
    fn write(&mut self, at:usize, bytes:&[u8])->Result<(),()> {
        if self.fail_after==Some(self.writes) { return Err(()); }
        self.writes+=1;
        let start=at.checked_sub(self.base).ok_or(())?;
        let dst=self.bytes.get_mut(start..start.checked_add(bytes.len()).ok_or(())?).ok_or(())?;
        dst.copy_from_slice(bytes);
        Ok(())
    }
    fn word(&self, at:usize)->u64 {
        u64::from_le_bytes(self.bytes[at-self.base..at-self.base+8].try_into().unwrap())
    }
    fn value(&self, at:usize)->&[u8] {
        let b=&self.bytes[at-self.base..]; &b[..b.iter().position(|&x|x==0).unwrap()]
    }
}
fn image(mapped:bool,interp:Option<usize>)->StackImage<'static> {
    StackImage{entry:0x201100,phent:56,phnum:2,mapped_phdr:mapped.then_some(0x200040),
        header_bytes:&HEADERS,interpreter_base:interp}
}
fn write(plan:&StackPlan<'_>, sink:&mut Sink)->Result<InitialStack,()> {
    plan.write_to(sink,Sink::preflight,Sink::write)
}

fn readback(sink:&Sink, regs:InitialStack, args:&[&[u8]], env:&[&[u8]]) -> Vec<(u64,u64)> {
    assert_eq!(regs.argc,args.len());
    assert_eq!(sink.word(regs.rsp),args.len() as u64);
    assert_eq!(regs.argv,regs.rsp+8);
    assert_eq!(regs.envp,regs.argv+(args.len()+1)*8);
    for (i,arg) in args.iter().enumerate() {assert_eq!(sink.value(sink.word(regs.argv+i*8) as usize),*arg);}
    assert_eq!(sink.word(regs.argv+args.len()*8),0);
    for (i,arg) in env.iter().enumerate() {assert_eq!(sink.value(sink.word(regs.envp+i*8) as usize),*arg);}
    assert_eq!(sink.word(regs.envp+env.len()*8),0);
    let mut at=regs.envp+(env.len()+1)*8;
    let mut aux=Vec::new();
    loop {
        let key=sink.word(at);
        let value=sink.word(at+8);
        at+=16;
        if key==0 {assert_eq!(value,0);break;}
        assert!(aux.len()<8);
        assert!(!aux.iter().any(|&(old,_)|old==key));
        aux.push((key,value));
    }
    aux
}
fn item(aux:&[(u64,u64)],k:u64)->Option<u64> {
    aux.iter().find(|&(key,_)|*key==k).map(|&(_,v)|v)
}

/// Frozen pre-refactor x86 algorithm, independent test oracle. Flat RAM is
/// initially zero; compare full 64KiB including all unused alignment bytes.
fn legacy(args:&[&[u8]],env:&[&[u8]],mapped:bool,interp:Option<usize>)->(InitialStack,Sink) {
    let mut sink=Sink::new();
    let mut sp=TOP;
    let strings=|sink:&mut Sink,sp:&mut usize,items:&[&[u8]]| {
        let mut ptrs=vec![0;items.len()];
        for (i,b) in items.iter().enumerate().rev() {
            *sp-=b.len()+1;
            sink.write(*sp,b).unwrap();
            sink.write(*sp+b.len(),&[0]).unwrap();
            ptrs[i]=*sp;
        }
        ptrs
    };
    let argv=strings(&mut sink,&mut sp,args);
    let ep=strings(&mut sink,&mut sp,env);
    sp=(sp-TEST_RANDOM.len())&!15;
    sink.write(sp,&TEST_RANDOM).unwrap();
    let rand=sp;
    let phdr=if mapped {0x200040} else {
        sp=(sp-HEADERS.len())&!15;
        sink.write(sp,&HEADERS).unwrap();
        sp
    };
    let aux=[(3,phdr),(4,56),(5,2),(9,0x201100),(6,4096),(23,0),(25,rand)];
    sp &= !15;
    if (argv.len()+ep.len()+3)%2==0 {sp-=8;sink.write(sp,&[0;8]).unwrap();}
    let push=|sink:&mut Sink,sp:&mut usize,value:usize| {*sp-=8;sink.write(*sp,&(value as u64).to_le_bytes()).unwrap();};
    push(&mut sink,&mut sp,0);push(&mut sink,&mut sp,0);
    if let Some(base)=interp {push(&mut sink,&mut sp,base);push(&mut sink,&mut sp,7);}
    for &(k,v) in aux.iter().rev(){push(&mut sink,&mut sp,v);push(&mut sink,&mut sp,k);}
    push(&mut sink,&mut sp,0);
    for &p in ep.iter().rev(){push(&mut sink,&mut sp,p);}
    let envp=sp;
    push(&mut sink,&mut sp,0);
    for &p in argv.iter().rev(){push(&mut sink,&mut sp,p);}
    let argv_address=sp;
    push(&mut sink,&mut sp,argv.len());
    (InitialStack{rsp:sp,argc:argv.len(),argv:argv_address,envp},sink)
}

#[test]
fn legacy_x86_is_byte_identical_in_64_combinations() {
    let args=[b"app".as_slice(),b"",b"arg-2",b"four"];
    let env=[b"FOO=baz".as_slice(),b"ZERO=",b"OTHER=ok"];
    for n in 1..=4 {for e in 0..=3 {for mapped in [true,false] {for interp in [None,Some(0x20000000)] {
        let a=&args[..n];let env=&env[..e];
        let plan=initial_stack::plan(LOW..TOP,StackAbi::X86_64,image(mapped,interp),a,env,StackRandom::Trusted(&TEST_RANDOM)).unwrap();
        let mut sink=Sink::new();let regs=write(&plan,&mut sink).unwrap();
        let (old_regs,old)=legacy(a,env,mapped,interp);
        assert_eq!(regs,old_regs);
        assert_eq!(sink.bytes,old.bytes);
        assert_eq!(regs.rsp%16,8);
        let aux=readback(&sink,regs,a,env);
        assert_eq!(item(&aux,7),interp.map(|v|v as u64));
        let at=item(&aux,25).unwrap() as usize;
        assert_eq!(&sink.bytes[at-LOW..at-LOW+16],&TEST_RANDOM);
    }}}}
}

#[test]
fn untrusted_bootstrap_preserves_existing_x86_layout_only() {
    let args=[b"app".as_slice()]; let env=[b"KEY=val".as_slice()];
    let rand=StackRandom::BootstrapUntrusted(&TEST_RANDOM);
    let plan=initial_stack::plan(LOW..TOP,StackAbi::X86_64,image(true,None),&args,&env,rand).unwrap();
    let mut sink=Sink::new(); let regs=write(&plan,&mut sink).unwrap();
    let (old_regs, old)=legacy(&args,&env,true,None);
    assert_eq!(regs,old_regs); assert_eq!(sink.bytes,old.bytes);
    let rejected=initial_stack::plan(LOW..TOP,StackAbi::Aarch64,image(true,None),&args,&env,StackRandom::BootstrapUntrusted(&TEST_RANDOM));
    assert_eq!(rejected.err(),Some(initial_stack::StackError::InvalidArgument));
}

#[test]
fn arm_stack_alignment_actual_registers_and_optional_entropy() {
    let all=[b"app".as_slice(),b"arg",b""];
    let env=[b"KEY=val".as_slice(),b"ZERO="];
    for n in 1..=3 {for e in 0..=2 {for entropy in [true,false] {
        let random=if entropy{StackRandom::Trusted(&TEST_RANDOM)}else{StackRandom::EarlyStaticNoLibc};
        let plan=initial_stack::plan(LOW..TOP,StackAbi::Aarch64,image(true,None),&all[..n],&env[..e],random).unwrap();
        let mut sink=Sink::new();let regs=write(&plan,&mut sink).unwrap();
        let aux=readback(&sink,regs,&all[..n],&env[..e]);
        assert_eq!(regs.rsp%16,0);
        assert_eq!(item(&aux,3),Some(0x200040));
        assert_eq!(item(&aux,4),Some(56));assert_eq!(item(&aux,5),Some(2));
        assert_eq!(item(&aux,9),Some(0x201100));assert_eq!(item(&aux,6),Some(4096));
        assert_eq!(item(&aux,23),Some(0));
        assert_eq!(item(&aux,25).is_some(),entropy);
        assert_eq!(item(&aux,7),None);
    }}}
}

#[test]
fn maximum_args_cross_pages_without_overflow() {
    let item=[b'X';exec_limits::MAX_ITEM_BYTES];let args=[item.as_slice();exec_limits::MAX_ITEMS];
    for abi in [StackAbi::X86_64,StackAbi::Aarch64] {
        let plan=initial_stack::plan(LOW..TOP,abi,image(true,None),&args,&args,StackRandom::Trusted(&TEST_RANDOM)).unwrap();
        assert!(plan.written_range().len()>4096);
        let mut sink=Sink::new();let regs=write(&plan,&mut sink).unwrap();
        readback(&sink,regs,&args,&args);
    }
}

#[test]
fn malformed_input_rejected_before_any_sink_exists() {
    let empty:[&[u8];0]=[];let args=[b"app".as_slice()];
    use initial_stack::StackError;
    let build=|range,abi,image,argv:&[&[u8]],env:&[&[u8]]|initial_stack::plan(range,abi,image,argv,env,StackRandom::Trusted(&TEST_RANDOM)).err();
    assert_eq!(build(LOW..TOP,StackAbi::X86_64,image(true,None),&empty,&empty),Some(StackError::InvalidArgument));
    let many=[b"x".as_slice();17];
    assert_eq!(build(LOW..TOP,StackAbi::X86_64,image(true,None),&many,&empty),Some(StackError::InvalidArgument));
    assert_eq!(build(LOW..TOP,StackAbi::X86_64,image(true,None),&args,&many),Some(StackError::InvalidArgument));
    let too_long=[b'a';129];let long=[too_long.as_slice()];
    assert_eq!(build(LOW..TOP,StackAbi::X86_64,image(true,None),&long,&empty),Some(StackError::InvalidArgument));
    assert_eq!(build(LOW..TOP,StackAbi::Aarch64,image(true,None),&args,&[b"a\0b"]),Some(StackError::InvalidArgument));
    assert_eq!(build(TOP..LOW,StackAbi::Aarch64,image(true,None),&args,&empty),Some(StackError::InvalidBounds));
    assert_eq!(build(LOW+1..TOP,StackAbi::Aarch64,image(true,None),&args,&empty),Some(StackError::InvalidBounds));
    assert_eq!(build(LOW..TOP+0x2000,StackAbi::Aarch64,image(true,None),&args,&empty),Some(StackError::InvalidBounds));
    let mut i=image(true,None);i.mapped_phdr=Some((TOP-56) as u64);
    assert_eq!(build(LOW..TOP,StackAbi::Aarch64,i,&args,&empty),Some(StackError::InvalidHeaders));
    let mut i=image(true,None);i.mapped_phdr=Some(u64::MAX-8);
    assert_eq!(build(LOW..TOP,StackAbi::Aarch64,i,&args,&empty),Some(StackError::InvalidHeaders));
    let mut i=image(true,None);i.phnum=3;
    assert_eq!(build(LOW..TOP,StackAbi::Aarch64,i,&args,&empty),Some(StackError::InvalidHeaders));
    let mut i=image(true,None);i.entry+=1;
    assert_eq!(build(LOW..TOP,StackAbi::Aarch64,i,&args,&empty),Some(StackError::InvalidHeaders));
    assert_eq!(build(LOW..TOP,StackAbi::Aarch64,image(false,None),&args,&empty),Some(StackError::InvalidHeaders));
    assert_eq!(build(LOW..TOP,StackAbi::Aarch64,image(true,Some(0x20000000)),&args,&empty),Some(StackError::InvalidHeaders));
    let max=[b'X';128];let max_args=[max.as_slice();16];
    assert_eq!(build(TOP-4096..TOP,StackAbi::X86_64,image(true,None),&max_args,&max_args),Some(StackError::Exhausted));
    assert_eq!(initial_stack::plan(LOW..TOP,StackAbi::X86_64,image(true,None),&args,&empty,StackRandom::EarlyStaticNoLibc).err(),Some(StackError::MissingEntropy));
}

#[test]
fn rejected_preflight_writes_zero_bytes_failed_sink_returns_no_context() {
    let args=[b"app".as_slice()];let env=[b"KEY=ok".as_slice()];
    let plan=initial_stack::plan(LOW..TOP,StackAbi::Aarch64,image(true,None),&args,&env,StackRandom::EarlyStaticNoLibc).unwrap();
    let mut sink=Sink::new();sink.reject=true;
    assert_eq!(write(&plan,&mut sink),Err(()));
    assert_eq!(sink.writes,0);assert!(sink.bytes.iter().all(|&b|b==0));
    // A physical sink failure aborts the detached image. Do not retry or use
    // partial content as a runnable process.
    sink.reject=false;sink.fail_after=Some(3);
    assert_eq!(write(&plan,&mut sink),Err(()));assert_eq!(sink.writes,3);
}

#[cfg(not(test))]
fn main() {
    let args=[b"el0-stack".as_slice(),b"alpha",b""];
    let env=[b"DUNIT_PROOF=stack".as_slice()];
    for file in std::env::args().skip(1) {
        let data=std::fs::read(&file).unwrap();
        let d=ElfDecoder::parse(&data,Architecture::Aarch64).unwrap();
        let image=d.bounded_static_plan(0x200000..0x0000_8000_0000_0000,LOW..TOP,32*1024*1024).unwrap();
        let p=initial_stack::plan(image.stack(),StackAbi::Aarch64,StackImage {
            entry:image.entry(),phent:d.header().phentsize,phnum:d.header().phnum,
            mapped_phdr:image.program_headers().mapped_address,header_bytes:image.program_headers().bytes,
            interpreter_base:None,
        },&args,&env,StackRandom::EarlyStaticNoLibc).unwrap();
        let mut sink=Sink::new();let regs=write(&p,&mut sink).unwrap();
        let aux=readback(&sink,regs,&args,&env);
        assert_eq!(regs.rsp%16,0);assert_eq!(item(&aux,25),None);
        assert_eq!(item(&aux,3),image.program_headers().mapped_address);
        assert_eq!(item(&aux,9),Some(image.entry() as u64));
        assert_eq!(item(&aux,5),Some(d.header().phnum as u64));
        println!("{file}: ARM real ELF stack readback: SP=0x{:x}, X0={}, X1=0x{:x}, X2=0x{:x}, entry=0x{:x}, phdr=0x{:x} AT_RANDOM absent (early no-libc proof)",regs.rsp,regs.argc,regs.argv,regs.envp,image.entry(),item(&aux,3).unwrap());
    }
}
