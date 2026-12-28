//! Allocation-owning legacy x86 ELF API, backed by the common no-alloc decoder.
extern crate alloc;
use self::alloc::vec::Vec;
use core::ops::Range;
#[path = "decoder.rs"]
mod decoder;
pub use decoder::{ElfDecoder as ElfParser, ElfHeader, ProgramHeader, ProgramHeaderIterator,
    ElfError, ELF_MAGIC, ELF_CLASS_64, ELF_DATA_LSB, ELF_MACHINE_X86_64,
    ELF_TYPE_EXEC, PT_LOAD, PT_TLS, PT_GNU_STACK, PF_X, PF_W, PF_R};
pub(super) use decoder::{AuxProgramHeaders, LoadSegment, ELF_TYPE_DYN, PAGE_SIZE, DEFAULT_MAIN_STACK};
use decoder::{Architecture,ValidatedImage};
#[cfg(test)]
use decoder::{PT_DYNAMIC, PT_INTERP, PT_PHDR};

pub(super) struct ImageLoadPlan<'a> {
    pub entry: usize,
    pub program_headers: AuxProgramHeaders<'a>,
    pub segments: Vec<LoadSegment<'a>>,
    pub executable_stack: bool,
    pub main_stack_size: usize,
}
pub(super) struct InterpreterLoadPlan<'a> {
    pub image: ImageLoadPlan<'a>,
    pub base: usize,
}

impl<'a> ElfParser<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self, ElfError> {
        let parser = Self::parse_image(data)?;
        let (dynamic, path) = parser.linker_requirement()?;
        if dynamic || path.is_some() {
            return Err(ElfError::UnsupportedDynamicLinking);
        }
        Ok(parser)
    }

    pub(super) fn parse_image(data:&'a [u8])->Result<Self,ElfError>{
        Self::parse(data,Architecture::X86_64)
    }
    pub(super) fn interpreted_load_plan(
        &self,
        resolved_path: &str,
        interpreter_data: &'a [u8],
        main_bias: usize,
        interpreter_bias: usize,
        allowed: Range<usize>,
    ) -> Result<(ImageLoadPlan<'a>, InterpreterLoadPlan<'a>), ElfError> {
        if self.linker_requirement()?.1 != Some(resolved_path) {
            return Err(ElfError::InvalidProgramHeader);
        }
        let interpreter = Self::parse_image(interpreter_data)?;
        if interpreter.header().elf_type != ELF_TYPE_DYN
            || interpreter.linker_requirement()?.1.is_some()
            || interpreter_bias == 0
            || interpreter.main_stack_request()?.is_some()
        {
            return Err(ElfError::InvalidProgramHeader);
        }
        let main = self.load_plan(main_bias, allowed.clone())?;
        let image = interpreter.load_plan(interpreter_bias, allowed)?;
        if main.program_headers.mapped_address.is_none()
            || main.executable_stack
            || image.executable_stack
            || main.segments.iter().any(|segment| {
                segment.flags & PF_W != 0 && segment.pages.contains(&main.entry)
            })
            || main.segments.iter().any(|a| {
                image.segments.iter().any(|b| {
                    a.pages.start < b.pages.end && b.pages.start < a.pages.end
                })
            })
        {
            return Err(ElfError::InvalidProgramHeader);
        }
        Ok((main, InterpreterLoadPlan { image, base: interpreter_bias }))
    }


    pub(super) fn load_plan(&self, load_bias:usize, allowed:Range<usize>)
        ->Result<ImageLoadPlan<'a>,ElfError>{
        self.collect_plan(self.validated_image(load_bias,allowed)?)
    }

    fn collect_plan(&self,plan:ValidatedImage<'a>)->Result<ImageLoadPlan<'a>,ElfError>{
        let mut segments=Vec::new();
        segments.try_reserve_exact(self.header().phnum as usize)
            .map_err(|_|ElfError::OutOfMemory)?;
        for segment in plan.segments(){segments.push(segment?);}
        Ok(ImageLoadPlan{entry:plan.entry(),program_headers:plan.program_headers(),
            segments,executable_stack:plan.executable_stack(),
            main_stack_size:plan.main_stack_request().unwrap_or(DEFAULT_MAIN_STACK)})
    }

    pub(super) fn bounded_boot_plan(&self,allowed:Range<usize>,max_mapped:usize)
        ->Result<ImageLoadPlan<'a>,ElfError>{
        let plan=self.validated_image(0,allowed)?;
        if plan.mapped_bytes()?>max_mapped||plan.executable_stack(){
            return Err(ElfError::InvalidProgramHeader);
        }
        self.collect_plan(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(count: u16) -> Vec<u8> {
        let mut bytes = vec![0; 64 + count as usize * 56];
        bytes[..4].copy_from_slice(&ELF_MAGIC);
        bytes[4] = ELF_CLASS_64;
        bytes[5] = ELF_DATA_LSB;
        bytes[6] = 1;
        bytes[16..18].copy_from_slice(&ELF_TYPE_EXEC.to_le_bytes());
        bytes[18..20].copy_from_slice(&ELF_MACHINE_X86_64.to_le_bytes());
        bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
        bytes[24..32].copy_from_slice(&0x400000u64.to_le_bytes());
        bytes[32..40].copy_from_slice(&64u64.to_le_bytes());
        bytes[52..54].copy_from_slice(&64u16.to_le_bytes());
        bytes[54..56].copy_from_slice(&56u16.to_le_bytes());
        bytes[56..58].copy_from_slice(&count.to_le_bytes());
        for i in 0..count as usize {
            let offset = 64 + i * 56;
            bytes[offset..offset + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
            bytes[offset + 16..offset + 24]
                .copy_from_slice(&(0x400000 + i as u64 * 4096).to_le_bytes());
        }
        bytes
    }

    fn set_segment(bytes: &mut [u8], slot: usize, kind: u32, offset: u64, address: u64, size: u64) {
        let start = 64 + slot * 56;
        bytes[start..start + 4].copy_from_slice(&kind.to_le_bytes());
        for (field, value) in [(8, offset), (16, address), (32, size), (40, size)] {
            bytes[start + field..start + field + 8].copy_from_slice(&value.to_le_bytes());
        }
    }

    #[test]
    fn dynamic_segments_are_rejected_even_in_et_exec() {
        for kind in [PT_INTERP, PT_DYNAMIC] {
            for slot in [0, 1] {
                let mut bytes = image(2);
                let offset = bytes.len() as u64;
                let payload = b"/lib/ld-dunit.so\0";
                bytes.extend_from_slice(payload);
                set_segment(&mut bytes, slot, kind, offset, 0, payload.len() as u64);
                assert!(matches!(
                    ElfParser::new(&bytes),
                    Err(ElfError::UnsupportedDynamicLinking)
                ));
            }
        }
    }

    #[test]
    fn interpreter_path_is_bounded_unique_absolute_and_nul_terminated() {
        for path in [
            b"/lib/ld-dunit.so".as_slice(),
            b"lib/ld-dunit.so\0",
            b"/lib/\0ld.so\0",
            b"/\xff\0",
        ] {
            let mut bytes = image(2);
            let offset = bytes.len() as u64;
            bytes.extend_from_slice(path);
            set_segment(&mut bytes, 0, PT_INTERP, offset, 0, path.len() as u64);
            assert!(matches!(
                ElfParser::new(&bytes),
                Err(ElfError::InvalidProgramHeader)
            ));
        }
        let mut bytes = image(2);
        let offset = bytes.len() as u64;
        let path = b"/lib/ld-dunit.so\0";
        bytes.extend_from_slice(path);
        set_segment(&mut bytes, 0, PT_INTERP, u64::MAX, 0, path.len() as u64);
        assert!(matches!(ElfParser::new(&bytes), Err(ElfError::InvalidProgramHeader)));
        for slot in [0, 1] {
            set_segment(&mut bytes, slot, PT_INTERP, offset, 0, path.len() as u64);
        }
        assert!(matches!(ElfParser::new(&bytes), Err(ElfError::InvalidProgramHeader)));
    }

    #[test]
    fn position_independent_plan_rebases_entry_headers_and_segment_pages() {
        let mut bytes = image(2);
        bytes[16..18].copy_from_slice(&ELF_TYPE_DYN.to_le_bytes());
        bytes[24..32].copy_from_slice(&0xb0_u64.to_le_bytes());
        bytes.resize(PAGE_SIZE * 2, 0);
        set_segment(&mut bytes, 0, PT_LOAD, 0, 0, PAGE_SIZE as u64);
        bytes[68..72].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        set_segment(&mut bytes, 1, PT_LOAD, PAGE_SIZE as u64, 0x3000, PAGE_SIZE as u64);
        bytes[124..128].copy_from_slice(&(PF_R | PF_W).to_le_bytes());
        let bias = 0x200000;
        let parser = ElfParser::parse_image(&bytes).unwrap();
        let plan = parser.load_plan(bias, bias..bias + 0x4000).unwrap();
        assert_eq!(plan.entry, bias + 0xb0);
        assert_eq!(plan.program_headers.mapped_address, Some(bias as u64 + 64));
        assert_eq!(plan.segments[0].pages, bias..bias + 0x1000);
        assert_eq!(plan.segments[1].pages, bias + 0x3000..bias + 0x4000);
        assert!(parser.load_plan(bias + 1, bias..bias + 0x5000).is_err());
        assert!(parser.load_plan(bias, bias + PAGE_SIZE..bias + 0x4000).is_err());
        assert!(parser.load_plan(bias, bias..bias + 0x3000).is_err());
        assert!(matches!(ElfParser::new(&bytes), Err(ElfError::UnsupportedDynamicLinking)));
        set_segment(&mut bytes, 1, PT_LOAD, PAGE_SIZE as u64, 0x800, PAGE_SIZE as u64);
        let parser = ElfParser::parse_image(&bytes).unwrap();
        assert!(parser.load_plan(bias, bias..bias + 0x4000).is_err());
    }

    #[test]
    fn interpreter_pair_binds_path_and_keeps_main_aux_addresses() {
        let path = b"/tests/ld-dunit\0";
        let mut main = image(2);
        main.extend_from_slice(path);
        let file_len = main.len() as u64;
        let interp_off = file_len - path.len() as u64;
        set_segment(&mut main, 0, PT_LOAD, 0, 0x400000, file_len);
        set_segment(&mut main, 1, PT_INTERP, interp_off, 0x4000b0, path.len() as u64);
        main[68..72].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        main[24..32].copy_from_slice(&0x4000a0_u64.to_le_bytes());

        let mut interp = image(1);
        interp[16..18].copy_from_slice(&ELF_TYPE_DYN.to_le_bytes());
        interp[24..32].copy_from_slice(&0x40_u64.to_le_bytes());
        let interp_len = interp.len() as u64;
        set_segment(&mut interp, 0, PT_LOAD, 0, 0, interp_len);
        interp[68..72].copy_from_slice(&(PF_R | PF_X).to_le_bytes());

        let allowed = PAGE_SIZE..0x500000;
        let parser = ElfParser::parse_image(&main).unwrap();
        let (program, interpreter) = parser.interpreted_load_plan(
            "/tests/ld-dunit", &interp, 0, 0x200000, allowed.clone(),
        ).unwrap();
        assert_eq!(program.entry, 0x4000a0);
        assert_eq!(program.program_headers.mapped_address, Some(0x400040));
        assert_eq!(interpreter.base, 0x200000);
        assert_eq!(interpreter.image.entry, 0x200040);

        assert!(parser.interpreted_load_plan(
            "/tests/another", &interp, 0, 0x200000, allowed.clone(),
        ).is_err());
        assert!(parser.interpreted_load_plan(
            "/tests/ld-dunit", &interp, 0, 0x400000, allowed.clone(),
        ).is_err());
        assert!(parser.interpreted_load_plan(
            "/tests/ld-dunit", &main, 0, 0x200000, allowed.clone(),
        ).is_err());
        assert!(matches!(ElfParser::new(&main), Err(ElfError::UnsupportedDynamicLinking)));

        main[16..18].copy_from_slice(&ELF_TYPE_DYN.to_le_bytes());
        main[24..32].copy_from_slice(&0xa0_u64.to_le_bytes());
        set_segment(&mut main, 0, PT_LOAD, 0, 0, file_len);
        let parser = ElfParser::parse_image(&main).unwrap();
        let (program, _) = parser.interpreted_load_plan(
            "/tests/ld-dunit", &interp, 0x300000, 0x200000, allowed,
        ).unwrap();
        assert_eq!(program.entry, 0x3000a0);
        assert_eq!(program.program_headers.mapped_address, Some(0x300040));
    }

    #[test]
    fn preflight_rejects_invalid_static_segment_placement_and_entry() {
        let mut bytes = image(2);
        bytes.resize(PAGE_SIZE * 2, 0);
        set_segment(&mut bytes, 0, PT_LOAD, 0, 0x400000, PAGE_SIZE as u64);
        bytes[68..72].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        let check = |image: &[u8]| {
            ElfParser::new(image)
                .unwrap()
                .load_plan(0, PAGE_SIZE..0x402000)
                .is_ok()
        };
        assert!(check(&bytes));
        for (offset, address, size, flags) in [
            (0x2000, 0x401000, 1, PF_R),
            (0, 0, 1, PF_R),
            (0, 0x402000, 1, PF_R),
            (0, u64::MAX, 1, PF_R),
            (0, 0x401000, 1, PF_W | PF_X),
        ] {
            set_segment(&mut bytes, 1, PT_LOAD, offset, address, size);
            bytes[124..128].copy_from_slice(&flags.to_le_bytes());
            assert!(!check(&bytes), "invalid PT_LOAD {offset:x}/{address:x}/{size:x}/{flags:x}");
        }
        // The loader keeps its existing writable-wins merge for old static
        // images with several sections on the same page.
        set_segment(&mut bytes, 1, PT_LOAD, 0, 0x400800, 1);
        bytes[124..128].copy_from_slice(&(PF_R | PF_W).to_le_bytes());
        assert!(check(&bytes));
        set_segment(&mut bytes, 1, PT_LOAD, 0, 0x401000, 1);
        bytes[124..128].copy_from_slice(&PF_R.to_le_bytes());
        bytes[24..32].copy_from_slice(&0x401000_u64.to_le_bytes());
        assert!(!check(&bytes));
    }

    #[test]
    fn boot_plan_bounds_resident_pages_and_rejects_an_executable_stack() {
        let mut bytes = image(2);
        bytes.resize(PAGE_SIZE, 0);
        set_segment(&mut bytes, 0, PT_LOAD, 0, 0x400000, PAGE_SIZE as u64);
        bytes[68..72].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        set_segment(&mut bytes, 1, PT_GNU_STACK, 0, 0, 0);
        let allowed = PAGE_SIZE..0x60000000;
        let check = |data: &[u8]| {
            ElfParser::new(data).unwrap()
                .bounded_boot_plan(allowed.clone(), PAGE_SIZE * 2)
                .is_ok()
        };
        assert!(check(&bytes));
        // A small file must not ask the bootstrap loader to zero a huge BSS.
        bytes[104..112].copy_from_slice(&(33 * 1024 * 1024u64).to_le_bytes());
        assert!(!check(&bytes));
        bytes[104..112].copy_from_slice(&(PAGE_SIZE as u64).to_le_bytes());
        bytes[124..128].copy_from_slice(&(PF_R | PF_W | PF_X).to_le_bytes());
        assert!(!check(&bytes));
        bytes[124..128].copy_from_slice(&(PF_R | PF_W).to_le_bytes());
        assert!(check(&bytes));
    }

    #[test]
    fn aux_headers_locate_file_backing_and_preserve_the_static_stack_fallback() {
        let mut bytes = image(2);
        let headers = ElfParser::new(&bytes)
            .unwrap()
            .aux_program_headers()
            .unwrap();
        assert_eq!(headers.mapped_address, None);
        assert_eq!(headers.bytes, &bytes[64..]);

        let table_size = 2 * 56;
        set_segment(&mut bytes, 0, PT_LOAD, 0, 0x400000, 64 + table_size);
        set_segment(&mut bytes, 1, PT_PHDR, 64, 0x400040, table_size);
        let headers = ElfParser::new(&bytes)
            .unwrap()
            .aux_program_headers()
            .unwrap();
        assert_eq!(headers.mapped_address, Some(0x400040));
        assert_eq!(headers.bytes, &bytes[64..]);

        set_segment(&mut bytes, 1, PT_TLS, 0, 0, 0);
        let headers = ElfParser::new(&bytes)
            .unwrap()
            .aux_program_headers()
            .unwrap();
        assert_eq!(headers.mapped_address, Some(0x400040));
    }

    #[test]
    fn aux_headers_reject_inconsistent_declarations_and_ambiguous_or_wrapping_addresses() {
        let table_size = 2 * 56;
        let total = 64 + table_size;
        for (kind, offset, address, size) in [
            (PT_PHDR, 64, 0x401040, table_size),
            (PT_PHDR, 65, 0x400040, table_size),
            (PT_PHDR, 64, 0x400040, table_size - 1),
            (PT_LOAD, 0, 0x401000, total),
            (PT_LOAD, 0, u64::MAX - 64, total),
        ] {
            let mut bytes = image(2);
            set_segment(&mut bytes, 0, PT_LOAD, 0, 0x400000, total);
            set_segment(&mut bytes, 1, kind, offset, address, size);
            assert!(matches!(
                ElfParser::new(&bytes).unwrap().aux_program_headers(),
                Err(ElfError::InvalidProgramHeader)
            ));
        }
        let mut bytes = image(2);
        set_segment(&mut bytes, 0, PT_LOAD, 0, 0x400000, total - 1);
        set_segment(&mut bytes, 1, PT_PHDR, 64, 0x400040, table_size);
        assert!(matches!(
            ElfParser::new(&bytes).unwrap().aux_program_headers(),
            Err(ElfError::InvalidProgramHeader)
        ));
    }

    #[test]
    fn unaligned_image_preserves_header_and_all_records() {
        for count in [0, 1, 2, 16, 256] {
            for padding in 0..8 {
                let mut bytes = vec![0; padding];
                bytes.extend_from_slice(&image(count));
                let parser = ElfParser::new(&bytes[padding..]).unwrap();
                assert_eq!(parser.header().phnum, count);
                assert_eq!(parser.entry_point(), 0x400000);
                let mut headers = parser.program_headers().unwrap();
                for i in 0..count {
                    let header = headers.next().unwrap();
                    assert_eq!(header.p_type, PT_LOAD);
                    assert_eq!(header.p_vaddr, 0x400000 + i as u64 * 4096);
                }
                assert!(headers.next().is_none());
                assert!(headers.next().is_none());
            }
        }
    }

    #[test]
    fn bad_magic_class_encoding_and_ident_version_are_rejected() {
        let original = image(1);
        for offset in 0..7 {
            for byte in 0..=255 {
                if byte == original[offset] {
                    continue;
                }
                let mut bytes = original.clone();
                bytes[offset] = byte;
                assert!(
                    ElfParser::new(&bytes).is_err(),
                    "offset={offset} value={byte}"
                );
            }
        }
    }

    #[test]
    fn unsupported_machine_type_version_and_header_size_are_rejected() {
        for (offset, supported) in [(16, ELF_TYPE_EXEC), (18, ELF_MACHINE_X86_64), (52, 64)] {
            for value in 0..=u16::MAX {
                if value == supported {
                    continue;
                }
                let mut bytes = image(1);
                bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
                assert!(ElfParser::new(&bytes).is_err());
            }
        }
        for version in [0, 2, 256, u32::MAX] {
            let mut bytes = image(1);
            bytes[20..24].copy_from_slice(&version.to_le_bytes());
            assert!(ElfParser::new(&bytes).is_err());
        }
    }

    #[test]
    fn truncated_headers_and_overflowing_tables_are_rejected_before_loading() {
        let original = image(3);
        for length in 0..original.len() {
            assert!(ElfParser::new(&original[..length]).is_err());
        }
        for offset in [1, 63, 65, 128, u64::MAX - 7, u64::MAX] {
            let mut bytes = original.clone();
            bytes[32..40].copy_from_slice(&offset.to_le_bytes());
            assert!(ElfParser::new(&bytes).is_err());
        }
        for size in [0u16, 8, 55, 57, u16::MAX] {
            let mut bytes = original.clone();
            bytes[54..56].copy_from_slice(&size.to_le_bytes());
            assert!(ElfParser::new(&bytes).is_err());
        }
        assert!(matches!(
            ElfParser::new(&image(257)),
            Err(ElfError::TooManyProgramHeaders)
        ));
    }
}
