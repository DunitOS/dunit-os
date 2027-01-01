//! Fixed compact-C source context for the opt-in protected installed fixture.
//! Ordinary workers never get network or managed write authority.
use super::{d,cap,digest,manifest,read_manifest,source_archive,source_live,verify_file,verify_tree,Handle,File,Result};
use alloc::{format,vec::Vec};
#[path="../../pbc_source_profile.rs"] mod profile;
use profile::{CONTEXT,MARKER,REVIEW_PIN,BUILD};
const SOURCE_PIN:&str="864a38714bcbc3bd96c2bb4e19aeb8682fad0da1a8b1e7abd52149a6f7b5420c";
const SRC:&str="/tmp/bzip2-src";
const BUILDER:&str="/system/libexec/pbc-tools/bzip2-build-guest";
const TOOLS:[(&str,u64,&str);4]=[
 ("/system/libexec/pbc-tools/clang",68510600,"92833b69842380f9c8dd0368ed230e67238c76e51b118949d246bd8bb7bdec20"),
 ("/system/libexec/pbc-tools/ld.lld",41485960,"089254bc755cdceffda157952251a126abef01ea27b59bac41eaf69171ad8273"),
 ("/system/libexec/pbc-tools/llvm-ar",8273928,"a7100803612c2ea99b91477fbaf84059b525cbbab5a724a3d945738bcbabf06e"),
 (BUILDER,61504,"4def21cbb9cd6fc6a5619d160e3495e9293159a1fb8bbc5d9483029eb0fc9612"),
];
fn asset(leaf:&str)->alloc::string::String{format!("{CONTEXT}/{leaf}")}
fn absent(path:&str)->Result<()> {
 let mut st=d::FileStat::default();let raw=d::stat(path,&mut st);
 if raw==d::ENOENT{Ok(())}else if raw>=0{Err("source candidate already exists")}else{Err(d::error_name(raw))}
}
fn immutable_context()->Result<()> {
 let f=Handle::open_read(profile::MARKER_PATH)?;
 let mut raw=[0;MARKER.len()];
 if f.regular_size()?!=raw.len() as u64||f.read_at(0,&mut raw)?!=raw.len()||raw!=MARKER{return Err("invalid installed source profile")}
 f.finish_read(raw.len()as u64)?;
 let raw=cap::open(CONTEXT,d::RIGHT_READ|d::RIGHT_WRITE);
 if raw>=0{drop(Handle::new(raw)?);return Err("installed compiler context is writable")}
 if raw!=d::EACCES{return Err("cannot establish immutable context")}
 Ok(())
}
fn verified_context()->Result<(Vec<u8>,Vec<u8>)>{
 if d::argc()!=2||super::live::target()!="x86_64"{return Err("installed source command context")}
 immutable_context()?;absent(SRC)?;absent(BUILD)?;
 let source=read_manifest(&asset("source-review.json"),&digest(SOURCE_PIN)?)?;
 manifest::parse_source(&source,manifest::SourceSdk::CompactC)?;
 let review=read_manifest(profile::REVIEW_PATH,&digest(REVIEW_PIN)?)?;
 manifest::parse(&review,super::live::target())?;
 let sdk=source_live::read_pin(&asset("sdk-inventory.json"),128*1024,&digest(manifest::SourceSdk::CompactC.pin())?)?;
 for (path,sha) in manifest::parse_sdk(&sdk,manifest::SourceSdk::CompactC)?{
  let h=Handle::open_read(&format!("{CONTEXT}{path}"))?;let size=h.regular_size()?;
  if size>16*1024*1024{return Err("SDK file size limit")};verify_file(&h,&File{size,sha})?;
 }
 for (path,size,pin) in TOOLS{verify_file(&Handle::open_read(path)?,&File{size,sha:digest(pin)?})?;}
 source_live::read_pin(&asset("native_witness.c"),8306,&digest("52862e28b9a977a296462a2a89c2ead9c6ebbb64eac7e79555bdfb4278da5dd8")?)?;
 d::println("[PBC-INSTALLED-SOURCE] immutable compact C context, 560 SDK entries and native tools verified");
 Ok((source,review))
}
pub(super) fn check()->Result<()>{verified_context().map(|_|())}
pub(super) fn prepare()->Result<()> {
 let (source,review)=verified_context()?;
 let mut sources=manifest::parse_source(&source,manifest::SourceSdk::CompactC)?;
 source_archive::extract(&sources,&asset("native_witness.c"),source_archive::Destination::Installed)?;
 sources.insert("native_witness.c",manifest::Node::File(File{size:8306,sha:digest("52862e28b9a977a296462a2a89c2ead9c6ebbb64eac7e79555bdfb4278da5dd8")?}));
 verify_tree(&Handle::open_read(SRC)?,&sources)?;
 let child=d::process::spawn_args_env(BUILDER,&["bzip2-build-guest"],&["BZIP=","BZIP2="]);
 if child<0{return Err(d::error_name(child))}
 if super::live::wait_child(child as u32,420_000_000_000)?!=0{return Err("native installed source build failed")}
 let checked=manifest::parse(&review,super::live::target())?;
 verify_tree(&Handle::open_read(BUILD)?,&checked.tree)?;
 d::println(&format!("[PBC-INSTALLED-SOURCE] native source candidate verified: {} files, {} bytes; no protected write",checked.files,checked.bytes));
 Ok(())
}
