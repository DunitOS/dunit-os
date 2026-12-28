//! Shared little-endian ELF64 decoder and pre-publication image planning.
//! No allocator, VMM, scheduler, architecture registers or device access.
//! The existing x86-64 loader collects its legacy plans into Vec; AArch64
//! early boot may instead consume a fully validated, bounded borrowed plan.
use core::ops::Range;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ElfHeader {
    pub magic: [u8; 4],
    pub class: u8,
    pub data: u8,
    pub version: u8,
    pub os_abi: u8,
    pub abi_version: u8,
    pub padding: [u8; 7],
    pub elf_type: u16,
    pub machine: u16,
    pub version2: u32,
    pub entry: u64,
    pub phoff: u64,
    pub shoff: u64,
    pub flags: u32,
    pub ehsize: u16,
    pub phentsize: u16,
    pub phnum: u16,
    pub shentsize: u16,
    pub shnum: u16,
    pub shstrndx: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ProgramHeader {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_paddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

pub const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
pub const ELF_CLASS_64: u8 = 2;
pub const ELF_DATA_LSB: u8 = 1;
pub const ELF_MACHINE_X86_64: u16 = 0x3E;
pub const ELF_MACHINE_AARCH64: u16 = 183;
pub const ELF_TYPE_EXEC: u16 = 2;
pub const ELF_TYPE_DYN: u16 = 3;
pub const PT_LOAD: u32 = 1;
pub const PT_DYNAMIC: u32 = 2;
pub const PT_INTERP: u32 = 3;
pub const PT_PHDR: u32 = 6;
pub const PT_TLS: u32 = 7;
pub const PT_GNU_STACK: u32 = 0x6474_e551;
pub const PF_X: u32 = 0x1;
pub const PF_W: u32 = 0x2;
pub const PF_R: u32 = 0x4;
pub const PAGE_SIZE: usize = 4096;
// Versioned Dunit main-stack request note. Separate from PT_GNU_STACK's
// standard flags/worker-stack hint; the note grants no extra authority.
pub const DEFAULT_MAIN_STACK: usize = 64 * 1024;
pub const MAX_MAIN_STACK: usize = 1024 * 1024;
pub const DUNIT_STACK_NOTE_TYPE: u32 = 0x4453_544b;
const DUNIT_STACK_NOTE_NAME: &[u8] = b"DUNIT\0";
const DUNIT_STACK_NOTE_VERSION: u32 = 1;
const MAX_STACK_NOTE_SEGMENT: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    InvalidMagic,
    InvalidClass,
    InvalidArchitecture,
    InvalidType,
    UnsupportedDynamicLinking,
    InvalidProgramHeader,
    TooManyProgramHeaders,
    OutOfMemory,
}


const ELF_HEADER_LEN: usize = 64;
const PH_LEN: usize = 56;
const MAX_PROGRAM_HEADERS: usize = 256;
const USER_CEILING: usize = 1 << 47;
const MAX_EARLY_STACK: usize = 1024 * 1024;
const PT_NULL: u32 = 0;
const PT_NOTE: u32 = 4;
const PT_GNU_EH_FRAME: u32 = 0x6474_e550;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Architecture {
    X86_64,
    Aarch64,
}
impl Architecture {
    pub fn machine(self) -> u16 {
        match self { Self::X86_64 => ELF_MACHINE_X86_64, Self::Aarch64 => ELF_MACHINE_AARCH64 }
    }
}

#[derive(Clone, Copy)]
pub struct ElfDecoder<'a> {
    data: &'a [u8],
    header: ElfHeader,
    architecture: Architecture,
}

fn u16_at(b:&[u8], i:usize)->u16 { u16::from_le_bytes([b[i],b[i+1]]) }
fn u32_at(b:&[u8], i:usize)->u32 { u32::from_le_bytes([b[i],b[i+1],b[i+2],b[i+3]]) }
fn u64_at(b:&[u8], i:usize)->u64 {
    u64::from_le_bytes([b[i],b[i+1],b[i+2],b[i+3],b[i+4],b[i+5],b[i+6],b[i+7]])
}

/// Immutable plan metadata; each LOAD can be iterated again without allocation.
/// The input archive is borrowed and must remain immutable until loading ends.
#[derive(Clone, Copy, Debug)]
pub struct AuxProgramHeaders<'a> {
    pub mapped_address: Option<u64>,
    pub bytes: &'a [u8],
}

#[derive(Clone, Debug)]
pub struct LoadSegment<'a> {
    pub start: usize,
    pub pages: Range<usize>,
    pub bytes: &'a [u8],
    pub flags: u32,
    pub memory_size: usize,
}

#[derive(Clone)]
pub struct ValidatedImage<'a> {
    decoder: ElfDecoder<'a>,
    bias: usize,
    allowed: Range<usize>,
    entry: usize,
    headers: AuxProgramHeaders<'a>,
    executable_stack: bool,
    main_stack_request: Option<usize>,
    mapped_bytes: Option<usize>,
}
impl<'a> ValidatedImage<'a> {
    pub fn entry(&self)->usize { self.entry }
    pub fn program_headers(&self)->AuxProgramHeaders<'a> { self.headers }
    pub fn executable_stack(&self)->bool { self.executable_stack }
    pub fn main_stack_request(&self)->Option<usize> { self.main_stack_request }
    pub fn mapped_bytes(&self)->Result<usize,ElfError> {
        self.mapped_bytes.ok_or(ElfError::InvalidProgramHeader)
    }
    /// The input and bounds are sealed by construction. The iterator invokes
    /// the identical checked segment decoder used during complete validation.
    /// No consumer should map before a plan was returned successfully.
    pub fn segments(&self)->impl Iterator<Item=Result<LoadSegment<'a>,ElfError>> + '_ {
        let entries=ProgramHeaderIterator{entries:self.headers.bytes.chunks_exact(PH_LEN)};
        entries.filter_map(|ph| match self.decoder.load_segment(&ph,self.bias,&self.allowed) {
            Ok(Some(segment))=>Some(Ok(segment)),Ok(None)=>None,Err(e)=>Some(Err(e)),
        })
    }
}

/// Early static process bounds; stack is caller-selected, page aligned and
/// NX, with a separate guard page immediately below it. Nothing here maps it.
pub struct StaticImagePlan<'a> {
    image: ValidatedImage<'a>,
    stack: Range<usize>,
    guard: Range<usize>,
}
impl<'a> StaticImagePlan<'a> {
    pub fn entry(&self)->usize { self.image.entry() }
    pub fn stack(&self)->Range<usize> { self.stack.clone() }
    pub fn guard(&self)->Range<usize> { self.guard.clone() }
    pub fn program_headers(&self)->AuxProgramHeaders<'a> { self.image.program_headers() }
    pub fn mapped_image_bytes(&self)->Result<usize,ElfError> { self.image.mapped_bytes() }
    pub fn segments(&self)->impl Iterator<Item=Result<LoadSegment<'a>,ElfError>> + '_ {
        self.image.segments()
    }
}

impl<'a> ElfDecoder<'a> {
    pub fn parse(data:&'a [u8], architecture:Architecture)->Result<Self,ElfError> {
        // Use exact ELF little-endian byte offsets rather than host ABI
        // pointer casts. Reading a truncated or unaligned module stays safe.
        if data.len()<ELF_HEADER_LEN { return Err(ElfError::InvalidMagic); }
        let mut magic=[0;4]; magic.copy_from_slice(&data[..4]);
        let mut padding=[0;7];padding.copy_from_slice(&data[9..16]);
        let header=ElfHeader{
            magic,class:data[4],data:data[5],version:data[6],os_abi:data[7],
            abi_version:data[8],padding,elf_type:u16_at(data,16),machine:u16_at(data,18),
            version2:u32_at(data,20),entry:u64_at(data,24),phoff:u64_at(data,32),
            shoff:u64_at(data,40),flags:u32_at(data,48),ehsize:u16_at(data,52),
            phentsize:u16_at(data,54),phnum:u16_at(data,56),shentsize:u16_at(data,58),
            shnum:u16_at(data,60),shstrndx:u16_at(data,62),
        };
        // Preserve the established x86 parser's error ordering and policy.
        if header.magic!=ELF_MAGIC {return Err(ElfError::InvalidMagic);}
        if header.class!=ELF_CLASS_64 {return Err(ElfError::InvalidClass);}
        if header.machine!=architecture.machine() {return Err(ElfError::InvalidArchitecture);}
        if !matches!(header.elf_type,ELF_TYPE_EXEC|ELF_TYPE_DYN){return Err(ElfError::InvalidType);}
        if header.data!=ELF_DATA_LSB||header.version!=1||header.version2!=1
            ||header.ehsize as usize!=ELF_HEADER_LEN {
            return Err(ElfError::InvalidProgramHeader);
        }
        // New ARM ABI profile is deliberately narrower, not a Linux ELF loader.
        if architecture==Architecture::Aarch64 &&
            (header.os_abi!=0||header.abi_version!=0||header.flags!=0||header.entry%4!=0) {
            return Err(ElfError::InvalidProgramHeader);
        }
        let parser=Self{data,header,architecture};
        parser.program_header_bytes()?;
        Ok(parser)
    }

    pub fn header(&self)->&ElfHeader {&self.header}
    pub fn data(&self)->&'a [u8] {self.data}
    pub fn entry_point(&self)->u64 {self.header.entry}
    pub fn linker_requirement(&self) -> Result<(bool, Option<&'a str>), ElfError> {
        let mut dynamic = self.header.elf_type == ELF_TYPE_DYN;
        let mut interpreter = None;
        for ph in self.program_headers()? {
            match ph.p_type {
                PT_DYNAMIC => dynamic = true,
                PT_INTERP => {
                    if interpreter.is_some() {
                        return Err(ElfError::InvalidProgramHeader);
                    }
                    let bytes = self.file_bytes(&ph)?;
                    let path = bytes
                        .strip_suffix(&[0])
                        .ok_or(ElfError::InvalidProgramHeader)?;
                    if !path.starts_with(b"/")
                        || path.len() <= 1
                        || path.contains(&0)
                    {
                        return Err(ElfError::InvalidProgramHeader);
                    }
                    interpreter = Some(core::str::from_utf8(path)
                        .map_err(|_| ElfError::InvalidProgramHeader)?);
                }
                _ => {}
            }
        }
        Ok((dynamic, interpreter))
    }

    fn program_header_bytes(&self) -> Result<&'a [u8], ElfError> {
        let phoff =
            usize::try_from(self.header.phoff).map_err(|_| ElfError::InvalidProgramHeader)?;
        let phnum = self.header.phnum as usize;
        let phentsize = self.header.phentsize as usize;

        if phentsize != PH_LEN || phoff % 8 != 0 {
            return Err(ElfError::InvalidProgramHeader);
        }
        let end = phnum
            .checked_mul(phentsize)
            .and_then(|size| phoff.checked_add(size))
            .ok_or(ElfError::InvalidProgramHeader)?;
        let bytes = self
            .data
            .get(phoff..end)
            .ok_or(ElfError::InvalidProgramHeader)?;
        if phnum > MAX_PROGRAM_HEADERS {
            return Err(ElfError::TooManyProgramHeaders);
        }
        Ok(bytes)
    }

    pub fn program_headers(&self) -> Result<ProgramHeaderIterator<'a>, ElfError> {
        Ok(ProgramHeaderIterator {
            entries: self
                .program_header_bytes()?
                .chunks_exact(PH_LEN),
        })
    }

    fn file_bytes(&self, ph: &ProgramHeader) -> Result<&'a [u8], ElfError> {
        let start = usize::try_from(ph.p_offset).map_err(|_| ElfError::InvalidProgramHeader)?;
        let size = usize::try_from(ph.p_filesz).map_err(|_| ElfError::InvalidProgramHeader)?;
        let end = start.checked_add(size).ok_or(ElfError::InvalidProgramHeader)?;
        self.data.get(start..end).ok_or(ElfError::InvalidProgramHeader)
    }


    /// Scan ordinary bounded ELF note segments for the explicit Dunit v1
    /// request. Unknown legacy notes remain inert. Malformed recognized
    /// requests never enlarge the mapping; at most one request is legal.
    pub fn main_stack_request(&self) -> Result<Option<usize>, ElfError> {
        let mut request = None;
        let mut ambiguous = false;
        for ph in self.program_headers()?.filter(|ph| ph.p_type == PT_NOTE) {
            // Existing legacy ELF loaders did not interpret arbitrary notes.
            // An unmarked image can retain inert unknown notes; an image
            // asking for a larger stack must have fully scanned note metadata
            // so that no second request can be concealed in another segment.
            if ph.p_filesz > MAX_STACK_NOTE_SEGMENT as u64 { ambiguous = true; continue; }
            let Ok(bytes) = self.file_bytes(&ph) else { ambiguous = true; continue; };
            let alignment = match ph.p_align {
                0 | 1 | 2 | 4 => 4,
                8 => 8,
                _ => { ambiguous = true; 4 }
            };
            let align = |n: usize| n.checked_add(alignment - 1).map(|v| v & !(alignment - 1));
            let mut cursor = 0usize;
            while let Some(header) = bytes.get(cursor..).and_then(|b| b.get(..12)) {
                let name_len = u32_at(header, 0) as usize;
                let desc_len = u32_at(header, 4) as usize;
                let kind = u32_at(header, 8);
                let name_start = cursor + 12;
                let Some(name_end) = name_start.checked_add(name_len) else { ambiguous = true; break; };
                let Some(name) = bytes.get(name_start..name_end) else { ambiguous = true; break; };
                let recognized = kind == DUNIT_STACK_NOTE_TYPE && name == DUNIT_STACK_NOTE_NAME;
                let Some(desc_start) = align(name_end) else {
                    if recognized { return Err(ElfError::InvalidProgramHeader); } else { ambiguous = true; break; }
                };
                let Some(desc_end) = desc_start.checked_add(desc_len) else {
                    if recognized { return Err(ElfError::InvalidProgramHeader); } else { ambiguous = true; break; }
                };
                let Some(desc) = bytes.get(desc_start..desc_end) else {
                    if recognized { return Err(ElfError::InvalidProgramHeader); } else { ambiguous = true; break; }
                };
                let Some(next) = align(desc_end).filter(|n| *n <= bytes.len()) else {
                    if recognized { return Err(ElfError::InvalidProgramHeader); } else { ambiguous = true; break; }
                };
                if recognized {
                    // ABI v1 uses a four-byte aligned note, a zero reserved
                    // field and an exact page-multiple byte count.
                    if request.is_some() || ph.p_align != 4 || ph.p_offset % 4 != 0
                        || ph.p_filesz != ph.p_memsz || desc.len() != 16
                        || u32_at(desc, 0) != DUNIT_STACK_NOTE_VERSION || u32_at(desc, 4) != 0
                    {
                        return Err(ElfError::InvalidProgramHeader);
                    }
                    let size = usize::try_from(u64_at(desc, 8))
                        .map_err(|_| ElfError::InvalidProgramHeader)?;
                    if size < DEFAULT_MAIN_STACK || size > MAX_MAIN_STACK || size % PAGE_SIZE != 0 {
                        return Err(ElfError::InvalidProgramHeader);
                    }
                    request = Some(size);
                }
                cursor = next;
            }
            if bytes[cursor..].iter().any(|&byte|byte != 0) { ambiguous = true; }
        }
        // ARM's early private ELF path does not implement the v1 request yet.
        if request.is_some() && (ambiguous || self.architecture == Architecture::Aarch64) {
            return Err(ElfError::InvalidProgramHeader);
        }
        Ok(request)
    }

    /// The caller-owned high stack must have an unmapped lower guard page.
    /// This bound is exclusive for all image LOADs (including interpreter).
    pub fn main_stack_range(&self, top: usize) -> Result<Range<usize>, ElfError> {
        let size = self.main_stack_request()?.unwrap_or(DEFAULT_MAIN_STACK);
        let start = top.checked_sub(size).ok_or(ElfError::InvalidProgramHeader)?;
        if top % PAGE_SIZE != 0 || top > USER_CEILING || start < PAGE_SIZE * 2 {
            return Err(ElfError::InvalidProgramHeader);
        }
        Ok(start..top)
    }

    fn rebase(&self, address:u64,bias:usize)->Result<usize,ElfError>{
        usize::try_from(address).ok().and_then(|a|bias.checked_add(a))
            .ok_or(ElfError::InvalidProgramHeader)
    }

    fn load_segment(&self,ph:&ProgramHeader,bias:usize,allowed:&Range<usize>)
        ->Result<Option<LoadSegment<'a>>,ElfError>{
        if ph.p_type!=PT_LOAD{return Ok(None);}
        // This is the one common mapping predicate, extracted from the former
        // x86 load_plan. ARM additionally enforces its explicit 4K profile.
        if ph.p_filesz>ph.p_memsz||ph.p_flags&(PF_W|PF_X)==(PF_W|PF_X)
            ||(ph.p_align>1&&(!ph.p_align.is_power_of_two()
                ||ph.p_vaddr%ph.p_align!=ph.p_offset%ph.p_align
                ||bias as u64%ph.p_align!=0)){
            return Err(ElfError::InvalidProgramHeader);
        }
        if self.architecture==Architecture::Aarch64 &&
            (ph.p_align>PAGE_SIZE as u64||ph.p_vaddr%PAGE_SIZE as u64!=ph.p_offset%PAGE_SIZE as u64
                ||ph.p_flags&!(PF_R|PF_W|PF_X)!=0||ph.p_flags&PF_R==0){
            return Err(ElfError::InvalidProgramHeader);
        }
        let bytes=self.file_bytes(ph)?;
        if ph.p_memsz==0{return Ok(None);}
        let start=self.rebase(ph.p_vaddr,bias)?;
        let size=usize::try_from(ph.p_memsz).map_err(|_|ElfError::InvalidProgramHeader)?;
        let end=start.checked_add(size).and_then(|end|end.checked_add(PAGE_SIZE-1))
            .ok_or(ElfError::InvalidProgramHeader)?;
        let pages=(start&!(PAGE_SIZE-1))..(end&!(PAGE_SIZE-1));
        if pages.start<allowed.start||pages.end>allowed.end{return Err(ElfError::InvalidProgramHeader);}
        Ok(Some(LoadSegment{start,pages,bytes,flags:ph.p_flags,memory_size:size}))
    }

    /// Validate every segment before exposing plan metadata, without
    /// allocating. Legacy x86 ET_EXEC sharing and ET_DYN rebasing are retained;
    /// the AArch64 bring-up profile accepts only static page-separated LOADs.
    pub fn validated_image(&self,bias:usize,allowed:Range<usize>)
        ->Result<ValidatedImage<'a>,ElfError>{
        if bias%PAGE_SIZE!=0||(self.header.elf_type==ELF_TYPE_EXEC&&bias!=0){
            return Err(ElfError::InvalidProgramHeader);
        }
        let main_stack_request = self.main_stack_request()?;
        let strict=self.architecture==Architecture::Aarch64;
        if strict{
            let (dynamic,interp)=self.linker_requirement()?;
            if dynamic||interp.is_some(){return Err(ElfError::UnsupportedDynamicLinking);}
        }
        let entry=self.rebase(self.entry_point(),bias)?;
        let entry_page=entry&!(PAGE_SIZE-1);
        let mut entry_exec=false;let mut entry_writable=false;
        let mut executable_stack=false;let mut stack_headers=0usize;
        let mut mapped_bytes=Some(0usize);
        for (i,ph) in self.program_headers()?.enumerate(){
            if ph.p_type==PT_GNU_STACK{
                stack_headers+=1;
                executable_stack|=ph.p_flags&PF_X!=0;
                if strict&&(ph.p_flags!=(PF_R|PF_W)||ph.p_filesz!=0||ph.p_memsz!=0){
                    return Err(ElfError::InvalidProgramHeader);
                }
            }
            // Inert metadata present in the generated static Rust ELFs can
            // remain unmapped as independent regions. TLS/RELRO/unknown
            // program semantics are not supported by this early ARM plan.
            if strict{
                match ph.p_type{
                    PT_NULL|PT_LOAD|PT_GNU_STACK=>{},
                    PT_NOTE|PT_PHDR|PT_GNU_EH_FRAME=>{self.file_bytes(&ph)?;},
                    _=>return Err(ElfError::InvalidProgramHeader),
                }
            }
            let Some(segment)=self.load_segment(&ph,bias,&allowed)? else{continue};
            if strict{
                // At most 256 records, bounded quadratic scan, no scratch Vec.
                // Disallow overlapping rounded pages; ARM early mapper never
                // has to merge attributes or let one LOAD overwrite another.
                for previous in self.program_headers()?.take(i){
                    if let Some(other)=self.load_segment(&previous,bias,&allowed)?{
                        if other.pages.start<segment.pages.end&&segment.pages.start<other.pages.end{
                            return Err(ElfError::InvalidProgramHeader);
                        }
                    }
                }
            }
            let end=segment.start.checked_add(segment.bytes.len()).ok_or(ElfError::InvalidProgramHeader)?;
            let backed=if strict{entry>=segment.start&&entry.checked_add(4).is_some_and(|e|e<=end)}
                else{(segment.start..end).contains(&entry)};
            entry_exec|=segment.flags&PF_X!=0&&backed;
            entry_writable|=segment.flags&PF_W!=0&&segment.pages.contains(&entry_page);
            // Do not change legacy unbounded x86 policy if an aggregate sum
            // overflows. Consumers asking for a budget get a checked error.
            mapped_bytes=mapped_bytes.and_then(|total|total.checked_add(segment.pages.len()));
        }
        if !entry_exec||(self.header.elf_type==ELF_TYPE_DYN&&entry_writable)
            ||(strict&&(stack_headers!=1||executable_stack))
            ||(main_stack_request.is_some()&&executable_stack){
            return Err(ElfError::InvalidProgramHeader);
        }
        let mut headers=self.aux_program_headers()?;
        // Until ARM builds a copied-auxiliary-table stack variant, its entry
        // ABI requires AT_PHDR to refer to the validated mapped LOAD bytes.
        // Generated native Minimal ELFs all provide a mapped table.
        if strict&&headers.mapped_address.is_none(){
            return Err(ElfError::InvalidProgramHeader);
        }
        if let Some(address)=headers.mapped_address{
            headers.mapped_address=Some(self.rebase(address,bias)? as u64);
        }
        Ok(ValidatedImage{decoder:*self,bias,allowed,entry,headers,executable_stack,main_stack_request,mapped_bytes})
    }

    /// A bounded static image and reserved non-executable stack. The caller
    /// supplies its approved user VA range and stack location. One unmapped
    /// guard page is reserved below the usable stack. No address is mapped,
    /// committed or dereferenced by this decoder.
    pub fn bounded_static_plan(&self,user:Range<usize>,stack:Range<usize>,max_image_bytes:usize)
        ->Result<StaticImagePlan<'a>,ElfError>{
        let (dynamic,interp)=self.linker_requirement()?;
        if dynamic||interp.is_some(){return Err(ElfError::UnsupportedDynamicLinking);}
        if user.start<PAGE_SIZE||user.start>=user.end||user.end>USER_CEILING
            ||user.start%PAGE_SIZE!=0||user.end%PAGE_SIZE!=0
            ||stack.start%PAGE_SIZE!=0||stack.end%PAGE_SIZE!=0
            ||stack.start>=stack.end||stack.end>user.end||stack.end-stack.start>MAX_EARLY_STACK{
            return Err(ElfError::InvalidProgramHeader);
        }
        let guard_start=stack.start.checked_sub(PAGE_SIZE).ok_or(ElfError::InvalidProgramHeader)?;
        if guard_start<user.start{return Err(ElfError::InvalidProgramHeader);}
        let guard=guard_start..stack.start;
        let image=self.validated_image(0,user)?;
        if image.executable_stack()||image.mapped_bytes()?>max_image_bytes{
            return Err(ElfError::InvalidProgramHeader);
        }
        for r in image.segments(){
            let segment=r?;
            if segment.pages.start<stack.end&&guard.start<segment.pages.end{
                return Err(ElfError::InvalidProgramHeader);
            }
        }
        Ok(StaticImagePlan{image,stack,guard})
    }
    pub fn aux_program_headers(&self) -> Result<AuxProgramHeaders<'a>, ElfError> {
        let bytes = self.program_header_bytes()?;
        let table_start = self.header.phoff;
        let table_end = table_start
            .checked_add(bytes.len() as u64)
            .ok_or(ElfError::InvalidProgramHeader)?;
        let mut mapped = None;
        let mut declared = None;
        for ph in self.program_headers()? {
            if ph.p_type == PT_PHDR {
                if declared.replace(ph.p_vaddr).is_some()
                    || ph.p_offset != table_start
                    || ph.p_filesz != bytes.len() as u64
                    || ph.p_memsz != ph.p_filesz
                {
                    return Err(ElfError::InvalidProgramHeader);
                }
            }
            if ph.p_type != PT_LOAD || ph.p_offset > table_start {
                continue;
            }
            let file_end = ph
                .p_offset
                .checked_add(ph.p_filesz)
                .ok_or(ElfError::InvalidProgramHeader)?;
            if file_end < table_end {
                continue;
            }
            let address = ph
                .p_vaddr
                .checked_add(table_start - ph.p_offset)
                .ok_or(ElfError::InvalidProgramHeader)?;
            address
                .checked_add(bytes.len() as u64)
                .ok_or(ElfError::InvalidProgramHeader)?;
            if mapped
                .replace(address)
                .is_some_and(|previous| previous != address)
            {
                return Err(ElfError::InvalidProgramHeader);
            }
        }
        if declared.is_some() && declared != mapped {
            return Err(ElfError::InvalidProgramHeader);
        }
        Ok(AuxProgramHeaders {
            mapped_address: mapped,
            bytes,
        })
    }
}

pub struct ProgramHeaderIterator<'a> {
    entries: core::slice::ChunksExact<'a,u8>,
}
impl<'a> Iterator for ProgramHeaderIterator<'a>{
    type Item=ProgramHeader;
    fn next(&mut self)->Option<Self::Item>{
        let b=self.entries.next()?;
        Some(ProgramHeader{
            p_type:u32_at(b,0),p_flags:u32_at(b,4),p_offset:u64_at(b,8),
            p_vaddr:u64_at(b,16),p_paddr:u64_at(b,24),p_filesz:u64_at(b,32),
            p_memsz:u64_at(b,40),p_align:u64_at(b,48),
        })
    }
}
