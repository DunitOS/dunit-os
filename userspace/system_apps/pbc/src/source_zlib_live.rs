//! Opt-in, volatile second closed source recipe. No network or protected
//! storage authority is granted here; the package has no executable.
use super::{cap,copy_stage,d,digest,manifest,read_manifest,source_live,verify_file,verify_tree,File,Handle,Result};
use alloc::format;
const CONTEXT:&str="/assets/pbc-live";
const SOURCE:&str="/zlib-src";
const BUILD:&str="/tmp/pbc-build-zlib";
const WORK:&str="/tmp/pbc-zlib-work";
const STORE:&str="/tmp/pbc-live-store";
const MARKER:&[u8]=b"DUNIT-PBC-ZLIB-SOURCE-LIVE-V1\n";
const SOURCE_PIN:&str="9910e77f3e7788eb2fe4beb90262b3f039762217e1cf47d6eb8db69e421dc4aa";
const REVIEW_PIN:&str="a7cd265be4021cd8eaed90f96cc57889b10fd71fff5624efe8fdf86e1c675026";
const BUILDER:&str="/app/zlib-build-guest";
const TOOLS:[(&str,u64,&str);4]=[
    ("/app/clang",68510600,"92833b69842380f9c8dd0368ed230e67238c76e51b118949d246bd8bb7bdec20"),
    ("/app/ld.lld",41485960,"089254bc755cdceffda157952251a126abef01ea27b59bac41eaf69171ad8273"),
    ("/app/llvm-ar",8273928,"a7100803612c2ea99b91477fbaf84059b525cbbab5a724a3d945738bcbabf06e"),
    (BUILDER,60728,"d5f89a29669ebe29b01f2764f7785818e8b3141dc6ba0e1bbae55a08054aa8da"),
];
fn absent(path:&str)->Result<()> {
    let mut stat=d::FileStat::default();
    let raw=d::stat(path,&mut stat);
    if raw==d::ENOENT{Ok(())}else if raw>=0{Err("zlib source candidate already exists")}else{Err(d::error_name(raw))}
}
pub(super) fn install()->Result<i32>{
    if d::argc()!=3||super::live::target()!="x86_64"||super::live::context_root()?!=CONTEXT{
        return Err("zlib source install requires a dedicated volatile profile; no binary fallback")
    }
    let marker=Handle::open_read(&format!("{CONTEXT}/zlib-source-profile.v1"))?;
    let mut bytes=[0;MARKER.len()];
    if marker.regular_size()?!=bytes.len() as u64||marker.read_at(0,&mut bytes)?!=bytes.len()||bytes!=MARKER{
        return Err("invalid zlib source profile")
    }
    marker.finish_read(bytes.len() as u64)?;
    absent(BUILD)?;absent(WORK)?;absent(STORE)?;
    let source=read_manifest(&format!("{CONTEXT}/zlib-source-review.json"),&digest(SOURCE_PIN)?)?;
    let sources=manifest::parse_zlib_source(&source)?;
    verify_tree(&Handle::open_read(SOURCE)?,&sources)?;
    let pin=digest(REVIEW_PIN)?;
    let raw=read_manifest(&format!("{CONTEXT}/zlib-review.json"),&pin)?;
    let review=manifest::parse(&raw,super::live::target())?;
    if review.files!=5||!review.executables.is_empty(){return Err("unexpected zlib package declarations")}
    copy_stage::check_destination_leaf("pbc-stage-zlib","tmp/pbc-live-store".len(),&review.tree)?;
    let sdk=source_live::read_pin(&format!("{CONTEXT}/sdk-inventory.json"),128*1024,&digest(manifest::SourceSdk::CompactC.pin())?)?;
    for (path,sha) in manifest::parse_sdk(&sdk,manifest::SourceSdk::CompactC)?{
        let h=Handle::open_read(path)?;let size=h.regular_size()?;
        if size>16*1024*1024{return Err("SDK file size limit")}
        verify_file(&h,&File{size,sha})?;
    }
    for (path,size,hash) in TOOLS{verify_file(&Handle::open_read(path)?,&File{size,sha:digest(hash)?})?;}
    d::println("[PBC-ZLIB] exact 29 source files, 560 SDK entries and native tools verified");
    let child=d::process::spawn_args_env(BUILDER,&["zlib-build-guest"],&[]);
    if child<0{return Err(d::error_name(child))}
    if super::live::wait_child(child as u32,420_000_000_000)?!=0{return Err("native zlib source build failed")}
    let input=Handle::open_read(BUILD)?;
    verify_tree(&input,&review.tree)?;
    let tmp=Handle::new(cap::open("/tmp",d::RIGHT_READ|d::RIGHT_WRITE))?;
    let parent=copy_stage::create(&tmp,"pbc-live-store",d::FILE_TYPE_DIRECTORY)?;
    copy_stage::copy_to_new_at(&parent,&input,&review.tree,&raw,pin,"pbc-stage-zlib")?;
    d::println(&format!("[PBC-LIVE] native source-built zlib, {} files, {} bytes; volatile only",review.files,review.bytes));
    Ok(0)
}
