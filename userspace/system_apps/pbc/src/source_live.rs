//! Fixed source-first Live recipe, with independent context and output pins.
//! No downloaded scripts, user compiler flags, or fallback binaries.
use super::{cap,copy_stage,d,digest,manifest,read_manifest,verify_file,verify_tree,Handle,Result,File};
use alloc::{format,vec,vec::Vec};
use dunit_tls_core::crypto::sha256;
const SOURCE_MARKER:&[u8]=b"DUNIT-PBC-SOURCE-LIVE-V1\n";
const SOURCE_REVIEW_PIN:&str="a73fd10f4c5fdc5631d100c3555be80c494ef89b4c4cceaa651d8bcb1211fbe0";

const PIN:&str=super::network_bundle::PIN;
const BUILD:&str="/tmp/pbc-build-bzip2";
const BUILDER:&str="/app/bzip2-build-guest";
const TOOLS:[(&str,u64,&str);3]=[
    ("/app/clang",68510600,"92833b69842380f9c8dd0368ed230e67238c76e51b118949d246bd8bb7bdec20"),
    ("/app/ld.lld",41485960,"089254bc755cdceffda157952251a126abef01ea27b59bac41eaf69171ad8273"),
    ("/app/llvm-ar",8273928,"a7100803612c2ea99b91477fbaf84059b525cbbab5a724a3d945738bcbabf06e"),
];
pub(super) fn read_pin(path:&str,limit:usize,pin:&[u8;32])->Result<Vec<u8>>{
    let file=Handle::open_read(path)?;let n=usize::try_from(file.regular_size()?).map_err(|_|"source context size")?;
    if n==0||n>limit{return Err("source context size")}
    let mut bytes=vec![0;n];let mut at=0;
    while at<n{let end=(at+4096).min(n);let got=file.read_at(at as u64,&mut bytes[at..end])?;if got==0{return Err("short source context")};at+=got;}
    file.finish_read(n as u64)?;if &sha256(&bytes)!=pin{return Err("source context pin mismatch")};Ok(bytes)
}
fn absent(path:&str)->Result<()> {
    let mut stat=d::FileStat::default();let raw=d::stat(path,&mut stat);
    if raw==d::ENOENT{Ok(())}else if raw>=0{Err("source candidate already exists")}else{Err(d::error_name(raw))}
}
pub(super) fn install()->Result<i32>{
    let context=super::live::context_root()?;
    let sealed=context==super::live::SEALED_CONTEXT;
    let asset=|leaf:&str|format!("{context}/{leaf}");
    let f=Handle::open_read(&asset("source-profile.v1")).map_err(|_|"source install not available in this Live profile; use explicit --binary")?;
    let mut marker=[0;SOURCE_MARKER.len()];
    if f.regular_size()?!=marker.len()as u64||f.read_at(0,&mut marker)?!=marker.len()||marker!=SOURCE_MARKER{
        return Err("invalid source profile")
    }
    f.finish_read(marker.len()as u64)?;
    if super::live::target()!="x86_64"{return Err("source profile target mismatch")}
    absent(BUILD)?;absent("/tmp/pbc-live-store")?;
    let raw=read_manifest(&asset("source-review.json"),&digest(SOURCE_REVIEW_PIN)?)?;
    let mut sources=manifest::parse_source(&raw,manifest::SourceSdk::Full)?;
    let mut origin=d::FileStat::default();let raw_origin=d::stat(&asset("source-origin.v1"),&mut origin);
    let network_source=raw_origin!=d::ENOENT;
    if network_source{
        if raw_origin<0{return Err(d::error_name(raw_origin))}
        let f=Handle::open_read(&asset("source-origin.v1"))?;const EXPECTED:&[u8]=b"DUNIT-PBC-NET-SOURCE-V1\n";
        let mut bytes=[0;EXPECTED.len()];if f.regular_size()?!=bytes.len()as u64||f.read_at(0,&mut bytes)?!=bytes.len()||bytes!=EXPECTED{return Err("invalid source origin")}
        f.finish_read(bytes.len()as u64)?;absent("/bzip2-src")?;
    }
    let request=super::source_request::enabled()?;
    if request&&(!sealed||!network_source){return Err("request policy requires sealed network source profile")}
    let sdk=read_pin(&asset("sdk-inventory.json"),512*1024,&digest(manifest::SourceSdk::Full.pin())?)?;
    for (path,sha) in manifest::parse_sdk(&sdk,manifest::SourceSdk::Full)?{
        let physical=if sealed{format!("{context}{path}")}else{format!("{path}")};
        let h=Handle::open_read(&physical)?;let size=h.regular_size()?;if size>16*1024*1024{return Err("SDK file size limit")};verify_file(&h,&File{size,sha})?;
    }
    for (path,size,hash) in TOOLS{
        let physical=if sealed{format!("/system/libexec/pbc-tools/{}",path.strip_prefix("/app/").ok_or("tool path")?)}else{format!("{path}")};
        verify_file(&Handle::open_read(&physical)?,&File{size,sha:digest(hash)?})?;
    }
    let (builder,builder_size,builder_pin)=if sealed{
        ("/system/libexec/pbc-tools/bzip2-build-guest",50992,"6ad1248c9271bf0a50b977d58970d92e2ea494035892e850cfcd0a926a279cee")
    }else{
        (BUILDER,53488,"6bdf20f40b9267b484a214a3496f2b06620bf64a5f84c4035f01cbc0cc43101d")
    };
    verify_file(&Handle::open_read(builder)?,&File{size:builder_size,sha:digest(builder_pin)?})?;
    if network_source{
        if request{super::source_request::fetch()?;}
        super::source_archive::extract(&sources,&asset("native_witness.c"),super::source_archive::Destination::Live)?;
    }
    sources.insert("native_witness.c",manifest::Node::File(File{size:8306,sha:digest("52862e28b9a977a296462a2a89c2ead9c6ebbb64eac7e79555bdfb4278da5dd8")?}));
    verify_tree(&Handle::open_read("/bzip2-src")?,&sources)?;
    if sealed{d::println("[PBC-SOURCE] sealed compiler and SDK context verified");}
    d::println("[PBC-SOURCE] exact reviewed source, 2252 SDK entries and native tools verified");
    let pin=digest(PIN)?;let stage_manifest=read_manifest(&asset("review.json"),&pin)?;let review=manifest::parse(&stage_manifest,super::live::target())?;
    copy_stage::check_destination_leaf("pbc-stage-bzip2","tmp/pbc-live-store".len(),&review.tree)?;
    let child=d::process::spawn_args_env(builder,&["bzip2-build-guest"],&["BZIP=","BZIP2="]);
    if child<0{return Err(d::error_name(child))}
    if super::live::wait_child(child as u32,420_000_000_000)?!=0{return Err("native source build failed")}
    let input=Handle::open_read(BUILD)?;verify_tree(&input,&review.tree)?;
    let tmp=Handle::new(cap::open("/tmp",d::RIGHT_READ|d::RIGHT_WRITE))?;
    let parent=copy_stage::create(&tmp,"pbc-live-store",d::FILE_TYPE_DIRECTORY)?;
    copy_stage::copy_to_new_at(&parent,&input,&review.tree,&stage_manifest,pin,"pbc-stage-bzip2")?;
    d::println(&format!("[PBC-LIVE] native source-built bzip2, {} files, {} bytes; volatile only",review.files,review.bytes));
    Ok(0)
}
