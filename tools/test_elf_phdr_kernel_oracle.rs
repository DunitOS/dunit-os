//! Host oracle for the real, unmodified x86-64 kernel ELF decoder.
//! Reads an ELF from stdin and checks metadata only. Never executes it.
//! Scope: program-header table/aux mapping and main image plan, not actual
//! interpreter file loading, page commitment, TLS initialization or execution.
#![allow(dead_code)]
#[path = "../kernel/src/elf/decoder.rs"]
mod decoder;
use decoder::{Architecture, ElfDecoder, ElfError, ELF_TYPE_DYN, PAGE_SIZE};
use std::io::Read;

fn plan(data: &[u8]) -> Result<(Option<u64>, usize), ElfError> {
    let parser = ElfDecoder::parse(data, Architecture::X86_64)?;
    let aux = parser.aux_program_headers()?;
    let (_, interp) = parser.linker_requirement()?;
    // Same mapped-main-AT_PHDR requirement as interpreted_load_plan.
    if interp.is_some() && aux.mapped_address.is_none() {
        return Err(ElfError::InvalidProgramHeader);
    }
    let stack = parser.main_stack_range(0x00007fff_fffff000)?;
    let bias = if parser.header().elf_type == ELF_TYPE_DYN {
        0x40_0000
    } else {
        0
    };
    let image = parser.validated_image(bias, PAGE_SIZE..stack.start - PAGE_SIZE)?;
    Ok((aux.mapped_address, image.mapped_bytes()?))
}

fn main() {
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes).unwrap();
    match plan(&bytes) {
        Ok((mapped, pages)) => {
            println!("KERNEL_DECODER_AUX_AND_IMAGE_PLAN_PASS mapped={mapped:?} LOAD_bytes={pages}");
        }
        Err(error) => {
            eprintln!("KERNEL_DECODER_REJECT {error:?}");
            std::process::exit(1);
        }
    }
}
