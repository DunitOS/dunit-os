//! Production no-allocator ELF decoder tests. The main executable below also
//! verifies concrete cross-built utilities without executing target instructions.
#[path = "../kernel/src/elf/decoder.rs"]
mod decoder;
use decoder::{Architecture, ElfDecoder, StaticImagePlan, PAGE_SIZE};
use core::ops::Range;

const USER_START:usize=0x0020_0000;
const USER_END:usize=0x0000_8000_0000_0000;
const STACK_TOP:usize=USER_END-PAGE_SIZE;
const STACK_START:usize=STACK_TOP-0x10000;
const IMAGE_BUDGET:usize=32*1024*1024;
fn user()->Range<usize>{USER_START..USER_END}
fn stack()->Range<usize>{STACK_START..STACK_TOP}
fn plan(bytes:&[u8])->Result<StaticImagePlan<'_>,decoder::ElfError>{
    ElfDecoder::parse(bytes,Architecture::Aarch64)?
        .bounded_static_plan(user(),stack(),IMAGE_BUDGET)
}

#[cfg(not(test))]
fn main(){
    let mut files:Vec<std::path::PathBuf>=std::env::args_os().skip(1).map(Into::into).collect();
    assert!(!files.is_empty(),"expected the AArch64 Minimal directory or concrete private ELF paths");
    if files.len()==1&&files[0].is_dir(){
        let dir=files.pop().unwrap();
        files=["dsh","dufetch","calc","fsck_dunit"].iter().map(|name|dir.join(name)).collect();
    }
    for path in files{
        let app=path.file_name().unwrap().to_string_lossy();
        let bytes=std::fs::read(&path).expect("native AArch64 binary");
        assert!(ElfDecoder::parse(&bytes,Architecture::X86_64).is_err());
        let plan=plan(&bytes).unwrap_or_else(|e|panic!("{app}: {e:?}"));
        let headers=plan.program_headers();
        print!("{app} entry={:#x} PHDR={:#x} mapped={} stack={:#x}..{:#x} guard={:#x}",
            plan.entry(),headers.mapped_address.unwrap(),plan.mapped_image_bytes().unwrap(),
            plan.stack().start,plan.stack().end,plan.guard().start);
        let mut count=0;
        for result in plan.segments(){
            let seg=result.unwrap();
            print!(" LOAD[{:#x}..{:#x} flags={:#x} file={} mem={}]",
                seg.pages.start,seg.pages.end,seg.flags,seg.bytes.len(),seg.memory_size);
            count+=1;
        }
        assert!(count>=1);
        println!(" PASS");
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use decoder::*;
    const PHDR:usize=64;
    const PH_LEN:usize=56;
    fn put16(b:&mut[u8],i:usize,v:u16){b[i..i+2].copy_from_slice(&v.to_le_bytes());}
    fn put32(b:&mut[u8],i:usize,v:u32){b[i..i+4].copy_from_slice(&v.to_le_bytes());}
    fn put64(b:&mut[u8],i:usize,v:u64){b[i..i+8].copy_from_slice(&v.to_le_bytes());}
    fn slot(i:usize)->usize{PHDR+i*PH_LEN}
    fn image()->Vec<u8>{
        let mut b=vec![0;2*PAGE_SIZE];
        b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        put16(&mut b,16,ELF_TYPE_EXEC);
        put16(&mut b,18,ELF_MACHINE_AARCH64);
        put32(&mut b,20,1);
        put64(&mut b,24,(USER_START+0x200) as u64);
        put64(&mut b,32,PHDR as u64);
        put16(&mut b,52,64);put16(&mut b,54,PH_LEN as u16);put16(&mut b,56,3);
        // R-X LOAD maps headers plus instruction bytes. RW LOAD includes BSS.
        for (i,flags,off,va,fs,ms) in [
            (0,PF_R|PF_X,0,USER_START,PAGE_SIZE,PAGE_SIZE),
            (1,PF_R|PF_W,PAGE_SIZE,USER_START+PAGE_SIZE,32,128)
        ] {
            let at=slot(i);put32(&mut b,at,PT_LOAD);put32(&mut b,at+4,flags);
            put64(&mut b,at+8,off as u64);put64(&mut b,at+16,va as u64);
            put64(&mut b,at+32,fs as u64);put64(&mut b,at+40,ms as u64);
            put64(&mut b,at+48,PAGE_SIZE as u64);
        }
        put32(&mut b,slot(2),PT_GNU_STACK);
        put32(&mut b,slot(2)+4,PF_R|PF_W);
        b
    }
    #[test] fn exact_plan_preserves_file_bytes_and_bss_metadata_without_allocating(){
        let b=image();let p=plan(&b).unwrap();
        assert_eq!(p.entry(),USER_START+0x200);
        assert_eq!(p.program_headers().mapped_address,Some((USER_START+PHDR)as u64));
        assert_eq!(p.mapped_image_bytes(),Ok(2*PAGE_SIZE));
        assert_eq!(p.stack(),stack());
        assert_eq!(p.guard(),STACK_START-PAGE_SIZE..STACK_START);
        let seg=p.segments().collect::<Result<Vec<_>,_>>().unwrap();
        assert_eq!(seg.len(),2);
        assert_eq!(seg[0].pages,USER_START..USER_START+PAGE_SIZE);
        assert_eq!(seg[0].bytes,&b[..PAGE_SIZE]);
        assert_eq!(seg[1].bytes,&b[PAGE_SIZE..PAGE_SIZE+32]);
        assert_eq!(seg[1].memory_size,128);
    }
    #[test] fn selected_arch_and_identification_are_mandatory(){
        let b=image();
        assert!(matches!(ElfDecoder::parse(&b,Architecture::X86_64),Err(ElfError::InvalidArchitecture)));
        for (offset,value) in [(0,0),(4,1),(5,2),(6,2),(7,3),(8,1),(48,1)]{
            let mut bad=b.clone();bad[offset]=value;
            assert!(plan(&bad).is_err(),"offset={offset}");
        }
        let mut bad=b.clone();put64(&mut bad,24,(USER_START+0x201)as u64);
        assert!(plan(&bad).is_err());
    }
    #[test] fn malformed_headers_and_memory_arithmetic_fail_closed(){
        let b=image();
        for end in [0,63,64,PHDR+3*PH_LEN-1]{
            assert!(plan(&b[..end]).is_err(),"end={end}");
        }
        for off in [1,65,u64::MAX-7,u64::MAX]{
            let mut bad=b.clone();put64(&mut bad,32,off);
            assert!(plan(&bad).is_err());
        }
        for (field,val) in [(8,u64::MAX-31),(16,u64::MAX-0xfff),(32,u64::MAX),(40,u64::MAX)]{
            let mut bad=b.clone();put64(&mut bad,slot(1)+field,val);
            assert!(plan(&bad).is_err(),"field={field}");
        }
        let mut many=vec![0;64+257*56];many[..64].copy_from_slice(&b[..64]);put16(&mut many,56,257);
        assert!(matches!(ElfDecoder::parse(&many,Architecture::Aarch64),Err(ElfError::TooManyProgramHeaders)));
    }
    #[test] fn strict_arm_page_separation_and_permissions_are_required(){
        let b=image();
        for flags in [PF_R|PF_W|PF_X,PF_W,PF_R|0x80]{
            let mut bad=b.clone();put32(&mut bad,slot(1)+4,flags);
            assert!(plan(&bad).is_err());
        }
        for a in [3,0x10000]{
            let mut bad=b.clone();put64(&mut bad,slot(1)+48,a);
            assert!(plan(&bad).is_err());
        }
        let mut bad=b.clone();put64(&mut bad,slot(1)+8,(PAGE_SIZE+1)as u64);
        assert!(plan(&bad).is_err());
        for flags in [PF_R|PF_W,PF_R]{
            let mut bad=b.clone();put32(&mut bad,slot(1)+4,flags);
            put64(&mut bad,slot(1)+8,0x800);put64(&mut bad,slot(1)+16,(USER_START+0x800)as u64);
            assert!(plan(&bad).is_err(),"rounded overlapping page");
        }
    }
    #[test] fn entry_requires_one_complete_file_backed_instruction(){
        let b=image();
        for entry in [USER_START+PAGE_SIZE,USER_START+PAGE_SIZE+32,USER_START+2*PAGE_SIZE]{
            let mut bad=b.clone();put64(&mut bad,24,entry as u64);
            assert!(plan(&bad).is_err());
        }
        let mut valid=b.clone();put64(&mut valid,24,(USER_START+PAGE_SIZE-4)as u64);
        assert!(plan(&valid).is_ok());
        put64(&mut valid,slot(0)+32,(PAGE_SIZE-2)as u64);
        assert!(plan(&valid).is_err(),"instruction crosses file-backed range");
    }
    #[test] fn arm_stack_and_unsupported_program_types_reject(){
        let b=image();
        for kind in [PT_LOAD,PT_TLS,PT_DYNAMIC,PT_INTERP,0x6474_e552,0]{
            let mut bad=b.clone();put32(&mut bad,slot(2),kind);
            assert!(plan(&bad).is_err());
        }
        let mut bad=b.clone();put16(&mut bad,16,ELF_TYPE_DYN);
        assert!(matches!(plan(&bad),Err(ElfError::UnsupportedDynamicLinking)));
        for flags in [PF_R|PF_W|PF_X,PF_R,PF_W]{
            let mut bad=b.clone();put32(&mut bad,slot(2)+4,flags);
            assert!(plan(&bad).is_err());
        }
        let mut bad=b.clone();put64(&mut bad,slot(2)+40,4096);
        assert!(plan(&bad).is_err());
        // Remove the all-LOAD backing of the table while keeping executable
        // instruction bytes: static boot should not silently invent AT_PHDR.
        let mut bad=b.clone();put64(&mut bad,slot(0)+8,0x1000);
        put64(&mut bad,slot(0)+32,32);put64(&mut bad,slot(0)+40,32);
        put64(&mut bad,24,USER_START as u64);
        assert!(plan(&bad).is_err());
    }
    #[test] fn duplicate_stack_or_inconsistent_phdr_are_rejected(){
        let mut b=image();put16(&mut b,56,4);
        put32(&mut b,slot(3),PT_GNU_STACK);put32(&mut b,slot(3)+4,PF_R|PF_W);
        assert!(plan(&b).is_err());
        put32(&mut b,slot(3),PT_PHDR);put32(&mut b,slot(3)+4,PF_R);
        for (off,value) in [(8,PHDR as u64),(16,(USER_START+PHDR)as u64),
            (32,(4*PH_LEN)as u64),(40,(4*PH_LEN)as u64)]{put64(&mut b,slot(3)+off,value);}
        assert!(plan(&b).is_ok());
        put64(&mut b,slot(3)+16,(USER_START+PHDR+4)as u64);
        assert!(plan(&b).is_err());
    }
    #[test] fn stack_guard_user_limit_and_aggregate_budget_are_checked(){
        let b=image();
        let d=ElfDecoder::parse(&b,Architecture::Aarch64).unwrap();
        for bad in [STACK_START+1..USER_END, STACK_START..USER_END+PAGE_SIZE,
            USER_START..USER_START+PAGE_SIZE, USER_END..STACK_START,
            USER_END-2*1024*1024..USER_END]{
            assert!(d.bounded_static_plan(user(),bad,IMAGE_BUDGET).is_err());
        }
        assert!(d.bounded_static_plan(0..USER_END,stack(),IMAGE_BUDGET).is_err());
        assert!(d.bounded_static_plan(user(),stack(),PAGE_SIZE).is_err());
        for placement in [STACK_START-PAGE_SIZE,STACK_START]{
            let mut bad=b.clone();put64(&mut bad,slot(1)+16,placement as u64);
            assert!(plan(&bad).is_err());
        }
    }
}
