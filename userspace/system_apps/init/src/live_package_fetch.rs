//! Optional fixed public-source trigger for the volatile Live fixture.
//! The writable marker is not an authenticated user or network authority.
use alloc::vec::Vec;
use libdunit::{self as d,file_cap as cap};
use super::{Service,package_fetch::{self,Fetcher,Outcome}};

#[cfg(feature="github-release-fetch")]
#[path="../../pbc_github_release.rs"]
mod github_release;

const POLICY_PATH:&str="/system/boot-services/pbc-fetch-on-request.policy";
const REQUEST:&str="/tmp/pbc-source-request";
const SOURCE:&str="/system/boot-services/pbc-fetch.v1";
const OK:&[u8]=b"DUNIT-PBC-FETCH-OK-V1\n";
const FAILED:&[u8]=b"DUNIT-PBC-FETCH-FAILED-V1\n";
struct Handle(u32);
impl Handle{
    fn new(raw:isize)->Option<Self>{u32::try_from(raw).ok().filter(|h|*h!=0).map(Self)}
}
impl Drop for Handle{fn drop(&mut self){let _=d::handle_close(self.0);}}
pub(super) struct LiveFetch{fetcher:Fetcher,request:Option<Handle>,reported:bool}
impl LiveFetch{
    pub(super) fn take_from_catalog(services:&mut Vec<Service>)->Option<Self>{
        let policy=match dunit::fs::read_bounded(POLICY_PATH,1024){
            Err(e) if e.raw_os_error()==d::ENOENT=>return None,
            result=>result,
        };
        // The on-request policy is deliberately not a generic .toml boot
        // service. Refuse even a competing name/path before service stepping.
        let mut conflict=false;
        services.retain(|svc|{
            let fetch=svc.name=="pbc-fetcher"||svc.exec=="/system/libexec/pbc_fetcher";
            conflict|=fetch;!fetch
        });
        let result = if conflict { None } else {
            policy.ok().and_then(|raw| Self::from_policy(&raw).ok())
        };
        if result.is_none(){super::log("pbc-fetcher: invalid/conflicting Live request policy; no grant");}
        result
    }

    /// The scoped console supervisor accepts this same immutable one-shot
    /// contract, independent of the legacy desktop's service catalog.
    pub(super) fn open_on_request()->Result<Option<Self>, &'static str>{
        match dunit::fs::read_bounded(POLICY_PATH,1024){
            Err(e) if e.raw_os_error()==d::ENOENT=>Ok(None),
            Ok(raw)=>Self::from_policy(&raw).map(Some),
            Err(_)=>Err("Live request policy unavailable"),
        }
    }

    fn from_policy(policy:&[u8])->Result<Self,&'static str>{
        let source=dunit::fs::read_bounded(SOURCE,1024).map_err(|_|"Live source policy unavailable")?;
        #[cfg(feature="github-release-fetch")]
        let approved_github=github_release::policy(&source,true);
        #[cfg(not(feature="github-release-fetch"))]
        let approved_github=false;
        if policy!=package_fetch::POLICY||
            !(source.as_slice()==include_bytes!("../../pbc_bzip2_fetch.public.policy") ||
              source.as_slice()==include_bytes!("../../pbc_bzip2_fetch.policy") ||
              source.as_slice()==include_bytes!("../../pbc_zlib_fetch.policy") || approved_github){
            return Err("unsupported Live request policy")
        }
        let manifest=core::str::from_utf8(package_fetch::POLICY).map_err(|_|"invalid package fetch manifest")?;
        let service=super::parse_service(manifest,true).ok_or("invalid package fetch manifest")?;
        let fetcher=Fetcher::from_service(service,false)?;
        Ok(Self{fetcher,request:None,reported:false})
    }

    pub(super) fn shutdown(&mut self)->Result<(),&'static str>{
        self.reported=true;
        self.fetcher.shutdown()
    }

    pub(super) fn tick(&mut self,root:Option<u32>){
        if self.request.is_none(){
            let Some(handle)=Handle::new(cap::open(REQUEST,d::RIGHT_READ|d::RIGHT_WRITE)) else{return};
            let mut stat=d::FileStat::default();
            if cap::stat(handle.0,&mut stat)!=0||stat.file_type!=d::FILE_TYPE_DIRECTORY{return}
            // Both the once-per-boot decision and the result use this pinned
            // directory. Renaming/removing it cannot start another worker.
            self.request=Some(handle);
            if self.fetcher.request().is_err(){self.reported=true;return}
            super::log("pbc-fetcher: Live source requested");
        }
        self.fetcher.tick(root);
        if self.reported{return}
        let result=match self.fetcher.outcome(){
            Outcome::Pending=>return,
            Outcome::Succeeded=>OK,
            Outcome::Failed|Outcome::Uncertain=>FAILED,
        };
        self.reported=true;
        let root=&self.request.as_ref().expect("request retained");
        let Some(file)=Handle::new(cap::create_child(root.0,"result.part",d::FILE_TYPE_FILE,d::RIGHT_READ|d::RIGHT_WRITE)) else{
            super::log("pbc-fetcher: Live result could not be created");return
        };
        if cap::write_at(file.0,0,result)!=result.len() as isize||cap::sync(file.0)!=0||
            cap::move_to(file.0,root.0,"result")!=0||cap::sync(root.0)!=0{
            super::log("pbc-fetcher: Live result write failed");
        }else{super::log("pbc-fetcher: Live result recorded");}
    }
}
