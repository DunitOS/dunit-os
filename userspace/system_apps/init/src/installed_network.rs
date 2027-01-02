//! Optional network supervisor for the immutable protected installed session.
//! The kernel grants only the existing owner-bound root to this init.
use libdunit as d;
use super::{Service,RunState,RestartPolicy};
const MARKER:&str="/system/share/dunit-network.v1";
const MARKER_BYTES:&[u8]=b"DUNIT-INSTALLED-NETWORK-V1\n";
const MANIFEST:&str="/system/boot-services/netd.toml";
const FETCH_REQUEST_MARKER:&str="/system/boot-services/pbc-fetch-on-request.v1";
const FETCH_REQUEST_BYTES:&[u8]=b"DUNIT-PBC-FETCH-ON-REQUEST-V1\n";
use super::package_fetch::{self,Fetcher,Outcome};
pub(super) struct Network{root:u32,netd:Service,fetcher:Option<Fetcher>,fetch_on_request:bool}
impl Network{
    pub(super) fn from_boot(argc:usize)->Result<Option<Self>,&'static str>{
        let marked=match dunit::fs::read_bounded(MARKER,64){
            Ok(bytes) if bytes.as_slice()==MARKER_BYTES=>true,
            Ok(_)=>return Err("invalid installed network policy"),
            Err(e) if e.raw_os_error()==d::ENOENT=>false,
            Err(_)=>return Err("installed network policy unavailable"),
        };
        if !marked{
            if argc!=4{return Err("network root without installed policy")}
            return Ok(None)
        }
        if argc!=5{return Err("installed network root missing")}
        let root=d::arg(4).and_then(|s|s.strip_prefix("--net-root-handle="))
            .and_then(|v|v.parse::<u32>().ok()).filter(|h|*h!=0)
            .ok_or("invalid installed network root")?;
        if d::handle_rights(root)!=d::RIGHT_NET_CONTROL as isize{
            let _=d::handle_close(root);return Err("invalid installed network root rights")
        }
        let result=(||{
            let raw=dunit::fs::read_bounded(MANIFEST,1024).map_err(|_|"missing installed netd manifest")?;
            let text=core::str::from_utf8(&raw).map_err(|_|"invalid installed netd manifest")?;
            let svc=super::parse_service(text,true).ok_or("invalid installed netd manifest")?;
            // First controlled single-interface profile. A future physical
            // selector must establish an exact device before issuing grants.
            if svc.name!="netd"||svc.exec!="/system/libexec/netd"||svc.net_devices.as_slice()!=[0]
                ||!svc.net_service||svc.net_connect.is_some()||svc.fallback.is_some()
                ||svc.policy!=RestartPolicy::OnFailure||svc.max_restarts==0||svc.max_restarts>5{
                return Err("unsupported installed netd scope")
            }
            let on_request=match dunit::fs::read_bounded(FETCH_REQUEST_MARKER,64){
                Err(e) if e.raw_os_error()==d::ENOENT=>false,
                Ok(raw) if raw.as_slice()==FETCH_REQUEST_BYTES=>true,
                _=>return Err("invalid installed fetch trigger policy"),
            };
            let fetcher=match dunit::fs::read_bounded(package_fetch::MANIFEST,1024){
                Err(e) if e.raw_os_error()==d::ENOENT&&!on_request=>None,
                Ok(raw) if raw.as_slice()==package_fetch::POLICY=>{
                    let text=core::str::from_utf8(&raw).map_err(|_|"invalid fetcher manifest")?;
                    let service=super::parse_service(text,true).ok_or("invalid fetcher manifest")?;
                    Some(Fetcher::from_service(service,!on_request)?)
                }
                _=>return Err("invalid installed fetcher policy"),
            };
            Ok(Self{root,netd:svc,fetcher,fetch_on_request:on_request})
        })();
        match result{Ok(n)=>Ok(Some(n)),Err(e)=>{let _=d::handle_close(root);Err(e)}}
    }
    pub(super) fn tick(&mut self){
        super::step_with_root(&mut self.netd,Some(self.root));
        if let Some(fetch)=&mut self.fetcher{fetch.tick(Some(self.root));}
    }

    pub(super) fn request_fetch_available(&self)->bool{self.fetch_on_request&&self.fetcher.is_some()}

    /// The private operator broker is the only caller. The existing immutable
    /// endpoint, digest and scope stay unchanged; no grant is issued to PBC.
    pub(super) fn fetch_for_install(&mut self)->Result<(),&'static str>{
        let Some(fetch)=&mut self.fetcher else{return Ok(())};
        if !self.fetch_on_request{return Ok(())}
        fetch.request()?;
        super::log("pbc-fetcher: operator requested package");
        loop{
            self.tick();
            let fetch=self.fetcher.as_ref().ok_or("fetcher lost")?;
            match fetch.outcome(){
                Outcome::Succeeded=>return Ok(()),
                Outcome::Failed=>return Err("requested HTTPS package fetch failed"),
                Outcome::Uncertain=>return Err("requested HTTPS package retirement uncertain"),
                Outcome::Pending=>{},
            }
            d::sleep_ms(10);
        }
    }

    pub(super) fn shutdown(&mut self)->Result<(),&'static str>{
        if let Some(fetch)=&mut self.fetcher{fetch.shutdown()?;}
        if let RunState::Running(ref mut child)=self.netd.state{
            child.terminate_and_wait().map_err(|_|"installed netd retirement failed")?;
        }
        self.netd.state=RunState::Stopped;
        if self.root!=0{let _=d::handle_close(self.root);self.root=0;}
        Ok(())
    }
}
