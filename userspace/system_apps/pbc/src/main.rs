#![no_std]
#![no_main]
//! Native read-only verification of a previously reviewed, local PBC stage.
extern crate alloc;
mod manifest;
mod search;
mod search_cli;
mod ui;
mod fetch_source;
mod fetch_source_policy;
mod copy_stage;
mod generation;
mod managed_store;
mod live;
mod network_bundle;
mod source_live;
mod source_zlib_live;
mod zlib_archive;
mod zlib_tar;
mod source_installed;
mod source_archive;
mod source_request;

use alloc::{collections::BTreeMap, format, vec, vec::Vec};
use dunit_tls_core::crypto::{sha256, Sha256};
use libdunit::{self as d, file_cap as cap};
use manifest::{digest, File, Node, Result, Tree, MAX_MANIFEST};

struct Handle(u32);
impl Handle {
    fn new(raw: isize) -> Result<Self> {
        if raw < 0 { return Err(d::error_name(raw)); }
        u32::try_from(raw).map(Self).map_err(|_| "invalid capability")
    }
    fn open_read(path: &str) -> Result<Self> { Self::new(cap::open(path, d::RIGHT_READ)) }
    fn child(&self, name: &str) -> Result<Self> {
        Self::new(cap::open_child(self.0, name, d::RIGHT_READ))
    }
    fn stat(&self) -> Result<d::FileStat> {
        let mut metadata = d::FileStat::default();
        let raw = cap::stat(self.0, &mut metadata);
        if raw != 0 { return Err(d::error_name(raw)); }
        Ok(metadata)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let raw = cap::read_at(self.0, offset, buf);
        if raw < 0 { return Err(d::error_name(raw)); }
        let count = raw as usize;
        if count > buf.len() { return Err("invalid transfer count"); }
        Ok(count)
    }
    fn regular_size(&self) -> Result<u64> {
        let stat = self.stat()?;
        if stat.file_type != d::FILE_TYPE_FILE { return Err("not a regular file"); }
        Ok(stat.size as u64)
    }
    fn finish_read(&self, size: u64) -> Result<()> {
        let mut tail = [0; 1];
        if self.read_at(size, &mut tail)? != 0 || self.regular_size()? != size {
            return Err("file size changed");
        }
        Ok(())
    }
}
impl Drop for Handle {
    fn drop(&mut self) { d::handle_close(self.0); }
}

fn read_manifest(path: &str, expected: &[u8; 32]) -> Result<Vec<u8>> {
    let file = Handle::open_read(path)?;
    read_manifest_handle(&file, expected)
}

fn read_manifest_handle(file: &Handle, expected: &[u8; 32]) -> Result<Vec<u8>> {
    let len = file.regular_size()?;
    if len == 0 || len > MAX_MANIFEST as u64 { return Err("manifest size limit"); }
    let mut buffer = vec![0; len as usize];
    let mut offset = 0;
    while offset < buffer.len() {
        let end = (offset + 4096).min(buffer.len());
        let count = file.read_at(offset as u64, &mut buffer[offset..end])?;
        if count == 0 { return Err("short manifest"); }
        offset += count;
    }
    file.finish_read(len)?;
    if &sha256(&buffer) != expected { return Err("manifest pin mismatch"); }
    Ok(buffer)
}

fn verify_file(handle: &Handle, file: &File) -> Result<()> {
    if handle.regular_size()? != file.size { return Err("payload size mismatch"); }
    let mut hash = Sha256::new();
    let mut offset = 0u64;
    let mut buf = [0u8; 4096];
    while offset < file.size {
        let max = (file.size - offset).min(buf.len() as u64) as usize;
        let count = handle.read_at(offset, &mut buf[..max])?;
        if count == 0 { return Err("short payload"); }
        hash.update(&buf[..count]);
        offset += count as u64;
    }
    handle.finish_read(file.size)?;
    if hash.finalize() != file.sha { return Err("payload digest mismatch"); }
    Ok(())
}

fn listing(handle: &Handle, tree: &Tree<'_>) -> Result<()> {
    if handle.stat()?.file_type != d::FILE_TYPE_DIRECTORY { return Err("not a stage directory"); }
    let mut entries = vec![d::DirEntry::empty(); tree.len()];
    let count = cap::readdir(handle.0, &mut entries);
    if count < 0 { return Err(d::error_name(count)); }
    if count as usize != entries.len() { return Err("stage directory entry count mismatch"); }
    let mut remaining = BTreeMap::new();
    for (&name, node) in tree {
        let kind = match node { Node::Dir(_) => d::FILE_TYPE_DIRECTORY, Node::File(_) => d::FILE_TYPE_FILE };
        remaining.insert(name, kind);
    }
    for entry in &entries {
        if entry.name_len == 0 || entry.name_len > entry.name.len() {
            return Err("invalid directory entry");
        }
        let name = core::str::from_utf8(&entry.name[..entry.name_len])
            .map_err(|_| "invalid directory name")?;
        if remaining.remove(name) != Some(entry.file_type) {
            return Err("stage directory entries mismatch");
        }
    }
    if !remaining.is_empty() { return Err("missing stage directory entries"); }
    Ok(())
}

fn verify_tree(handle: &Handle, tree: &Tree<'_>) -> Result<()> {
    listing(handle, tree)?;
    for (&name, node) in tree {
        let child = handle.child(name)?;
        match node {
            Node::Dir(children) => verify_tree(&child, children)?,
            Node::File(file) => verify_file(&child, file)?,
        }
    }
    listing(handle, tree)
}

fn run() -> Result<(usize, u64, bool)> {
    let staging = match (d::arg(1), d::argc()) {
        (Some("--verify-stage"), 5) => false,
        (Some("--stage"), 6) => true,
        _ => return Err("usage: pbc --verify-stage ROOT MANIFEST PIN | --stage ROOT MANIFEST PIN /persist/pbc-stage-NAME"),
    };
    let root = d::arg(2).ok_or("missing root")?;
    let path = d::arg(3).ok_or("missing manifest")?;
    let expected = digest(d::arg(4).ok_or("missing manifest digest")?)?;
    let raw = read_manifest(path, &expected)?;
    #[cfg(target_arch = "x86_64")]
    let target = "x86_64";
    #[cfg(target_arch = "aarch64")]
    let target = "aarch64";
    let review = manifest::parse(&raw, target)?;
    let leaf = if staging {
        Some(copy_stage::destination_leaf(d::arg(5).ok_or("missing destination")?, &review.tree)?)
    } else { None };
    let source = Handle::open_read(root)?;
    verify_tree(&source, &review.tree)?;
    if let Some(leaf) = leaf {
        if let Err(reason) = copy_stage::copy_to_new(&source, &review.tree, &raw, expected, leaf) {
            d::println("[PBC] no activation; destination may contain incomplete candidate data");
            return Err(reason);
        }
    }
    Ok((review.files, review.bytes, staging))
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    d::println("[PBC] PANIC");
    d::exit(2)
}

#[no_mangle]
pub extern "C" fn _start(argc: usize, argv: d::RawArgv, envp: d::RawEnvp) -> ! {
    d::init_runtime(argc, argv, envp);
    if search_cli::handles(d::arg(1)) {
        match search_cli::run() {
            Ok(()) => d::exit(0),
            Err(reason) => {ui::line(ui::Tone::Error,&format!("pbc: {}",reason)); d::exit(1)}
        }
    }
    if cfg!(feature="release-discovery") {
        ui::line(ui::Tone::Error,"pbc: package changes unavailable in this image; no changes made");
        d::exit(1)
    }
    if d::arg(1)==Some("--managed-run"){
        match managed_store::run_selected(){Ok(code)=>d::exit(code),Err(e)=>{d::println(&format!("[PBC-MANAGED] refused: {}",e));d::exit(1)}}
    }
    if let Some(command @ ("--managed-once" | "--managed-current")) = d::arg(1) {
        let result=if command=="--managed-once" {managed_store::run()} else {managed_store::current_read_only()};
        match result {Ok(())=>d::exit(0),Err(e)=>{d::println(&format!("[PBC-MANAGED] refused: {}",e));d::exit(1)}}
    }
    if let Some(command @ ("--check-installed-source" | "--prepare-installed-source")) = d::arg(1) {
        let result=if command=="--check-installed-source" {source_installed::check()} else {source_installed::prepare()};
        match result{Ok(())=>d::exit(0),Err(e)=>{d::println(&format!("[PBC-INSTALLED-SOURCE] refused: {}",e));d::exit(1)}}
    }
    if let Some(command @ ("--check-installed-zlib-source" | "--prepare-installed-zlib-source")) = d::arg(1) {
        let result=if command=="--check-installed-zlib-source" {source_zlib_live::check_installed()} else {source_zlib_live::prepare_installed()};
        match result{Ok(())=>d::exit(0),Err(e)=>{d::println(&format!("[PBC-INSTALLED-ZLIB] refused: {}",e));d::exit(1)}}
    }
    if d::arg(1)==Some("--prepare-network-bundle") {
        match network_bundle::prepare(){Ok(())=>d::exit(0),Err(e)=>{d::println(&format!("[PBC-NET] refused: {}",e));d::exit(1)}}
    }
    if d::arg(1)==Some("--verify-network-bundle") {
        match network_bundle::verify(){Ok(())=>d::exit(0),Err(e)=>{d::println(&format!("[PBC-NET] refused: {}",e));d::exit(1)}}
    }
    if live::is_command(d::arg(1)) {
        match live::run() {
            Ok(code)=>d::exit(code),
            Err(reason)=>{d::println(&format!("[PBC-LIVE] refused: {}",reason));d::exit(1)}
        }
    }
    if generation::is_command(d::arg(1)) {
        match generation::run() {
            Ok(()) => d::exit(0),
            Err(reason) => {
                d::println(&format!("[PBC-GEN] refused: {}", reason));
                d::exit(1)
            }
        }
    }
    match run() {
        Ok((files, bytes, staging)) => {
            if staging {
                d::println(&format!("[PBC] fresh candidate synced and read back: {} files, {} bytes; no activation or persistence claim", files, bytes));
            } else {
                d::println(&format!("[PBC] pinned stage bytes verified: {} files, {} bytes; no install or ABI/mode claim", files, bytes));
            }
            d::exit(0)
        }
        Err(reason) => {
            d::println(&format!("[PBC] stage refused: {}", reason));
            d::exit(1)
        }
    }
}
