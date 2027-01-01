//! Opt-in, volatile second closed source recipe. The sealed profile may
//! request a fixed external worker; PBC itself has no network or protected
//! write authority. The package has no executable.
use super::{cap,copy_stage,d,digest,manifest,read_manifest,source_live,verify_file,verify_tree,File,Handle,Result};
use alloc::format;
const CONTEXT:&str="/assets/pbc-live";
const SOURCE:&str="/zlib-src";
const BUILD:&str="/tmp/pbc-build-zlib";
const WORK:&str="/tmp/pbc-zlib-work";
const STORE:&str="/tmp/pbc-live-store";
const MARKER:&[u8]=b"DUNIT-PBC-ZLIB-SOURCE-LIVE-V1\n";
const SEALED_MARKER:&[u8]=b"DUNIT-PBC-ZLIB-SOURCE-NET-LIVE-V1\n";
const FETCH_POLICY:&[u8]=include_bytes!("../../pbc_zlib_fetch.policy");
const SOURCE_PIN:&str="9910e77f3e7788eb2fe4beb90262b3f039762217e1cf47d6eb8db69e421dc4aa";
const REVIEW_PIN:&str="a7cd265be4021cd8eaed90f96cc57889b10fd71fff5624efe8fdf86e1c675026";
const BUILDER:&str="/app/zlib-build-guest";
const TOOLS:[(&str,u64,&str);3]=[
    ("/app/clang",68510600,"92833b69842380f9c8dd0368ed230e67238c76e51b118949d246bd8bb7bdec20"),
    ("/app/ld.lld",41485960,"089254bc755cdceffda157952251a126abef01ea27b59bac41eaf69171ad8273"),
    ("/app/llvm-ar",8273928,"a7100803612c2ea99b91477fbaf84059b525cbbab5a724a3d945738bcbabf06e"),
];
fn absent(path:&str)->Result<()> {
    let mut stat=d::FileStat::default();
    let raw=d::stat(path,&mut stat);
    if raw==d::ENOENT{Ok(())}else if raw>=0{Err("zlib source candidate already exists")}else{Err(d::error_name(raw))}
}
pub(super) fn install()->Result<i32>{
    let context=super::live::context_root()?;
    let sealed=context==super::live::SEALED_CONTEXT;
    if d::argc()!=3||super::live::target()!="x86_64"||(!sealed&&context!=CONTEXT){
        return Err("zlib source install requires a dedicated volatile profile; no binary fallback")
    }
    let marker=Handle::open_read(&format!("{context}/zlib-source-profile.v1"))?;
    let expected=if sealed{SEALED_MARKER}else{MARKER};
    let mut bytes=[0;64];
    if marker.regular_size()?!=expected.len() as u64||marker.read_at(0,&mut bytes[..expected.len()])?!=expected.len()
        ||&bytes[..expected.len()]!=expected{
        return Err("invalid zlib source profile")
    }
    marker.finish_read(expected.len() as u64)?;
    absent(BUILD)?;absent(WORK)?;absent(STORE)?;
    if sealed{
        // This profile can request only the exact fixed test archive; it
        // does not inherit the fetcher's network handle or select a URL.
        let writable=cap::open(context,d::RIGHT_READ|d::RIGHT_WRITE);
        if writable>=0{drop(Handle::new(writable)?);return Err("sealed zlib context writable")}
        if writable!=d::EACCES{return Err("cannot establish sealed zlib context")}
        if !super::source_request::enabled()?{return Err("sealed zlib request policy absent")}
        let policy=Handle::open_read("/system/boot-services/pbc-fetch.v1")?;
        let mut raw=[0;256];
        if policy.regular_size()?!=FETCH_POLICY.len() as u64||
            policy.read_at(0,&mut raw[..FETCH_POLICY.len()])?!=FETCH_POLICY.len()||
            &raw[..FETCH_POLICY.len()]!=FETCH_POLICY{return Err("invalid zlib fetch policy")}
        policy.finish_read(FETCH_POLICY.len() as u64)?;
        absent(SOURCE)?;absent("/tmp/pbc-net-inbox")?;absent("/tmp/pbc-source-request")?;
    }
    let source=read_manifest(&format!("{context}/zlib-source-review.json"),&digest(SOURCE_PIN)?)?;
    let sources=manifest::parse_zlib_source(&source)?;
    if !sealed{verify_tree(&Handle::open_read(SOURCE)?,&sources)?;}
    let pin=digest(REVIEW_PIN)?;
    let raw=read_manifest(&format!("{context}/zlib-review.json"),&pin)?;
    let review=manifest::parse(&raw,super::live::target())?;
    if review.files!=5||!review.executables.is_empty(){return Err("unexpected zlib package declarations")}
    copy_stage::check_destination_leaf("pbc-stage-zlib","tmp/pbc-live-store".len(),&review.tree)?;
    let sdk=source_live::read_pin(&format!("{context}/sdk-inventory.json"),128*1024,&digest(manifest::SourceSdk::CompactC.pin())?)?;
    for (path,sha) in manifest::parse_sdk(&sdk,manifest::SourceSdk::CompactC)?{
        let physical=if sealed{format!("{context}{path}")}else{format!("{path}")};
        let h=Handle::open_read(&physical)?;let size=h.regular_size()?;
        if size>16*1024*1024{return Err("SDK file size limit")}
        verify_file(&h,&File{size,sha})?;
    }
    for (path,size,hash) in TOOLS{
        let physical=if sealed{format!("/system/libexec/pbc-tools/{}",path.strip_prefix("/app/").ok_or("tool path")?)}else{format!("{path}")};
        verify_file(&Handle::open_read(&physical)?,&File{size,sha:digest(hash)?})?;
    }
    let (builder,builder_pin)=if sealed{
        ("/system/libexec/pbc-tools/zlib-build-guest","396b68d68393db2c000c9846c26a2560d2b808554ab5625a9786273929d37580")
    }else{(BUILDER,"d5f89a29669ebe29b01f2764f7785818e8b3141dc6ba0e1bbae55a08054aa8da")};
    verify_file(&Handle::open_read(builder)?,&File{size:60728,sha:digest(builder_pin)?})?;
    if sealed{
        d::println("[PBC-ZLIB] sealed 560 SDK entries and native tools verified before fetch");
        super::source_request::fetch()?;
        super::zlib_archive::extract(&sources)?;
        verify_tree(&Handle::open_read(SOURCE)?,&sources)?;
    }
    d::println("[PBC-ZLIB] exact 29 source files, 560 SDK entries and native tools verified");
    let child=d::process::spawn_args_env(builder,&["zlib-build-guest"],&[]);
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
