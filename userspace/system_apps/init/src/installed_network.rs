//! Optional network supervisor for the immutable protected installed session.
//! The kernel grants only the existing owner-bound root to this init.
use libdunit as d;
use super::{Service,RunState,RestartPolicy};
const MARKER:&str="/system/share/dunit-network.v1";
const MARKER_BYTES:&[u8]=b"DUNIT-INSTALLED-NETWORK-V1\n";
const MANIFEST:&str="/system/boot-services/netd.toml";
const FETCH_MANIFEST:&str="/system/boot-services/pbc-fetcher.toml";
const FETCH_POLICY:&[u8]=b"name = \"pbc-fetcher\"\nexec = \"/system/libexec/pbc_fetcher\"\nnet_connect = 2\nrestart = \"never\"\ncritical = false\nmax_restarts = 0\n";
struct Fetcher { service:Service, started:Option<dunit::time::Instant> }
pub(super) struct Network{root:u32,netd:Service,fetcher:Option<Fetcher>}
impl Network{
    pub(super) fn from_boot()->Result<Option<Self>,&'static str>{
        let marked=match dunit::fs::read_bounded(MARKER,64){
            Ok(bytes) if bytes.as_slice()==MARKER_BYTES=>true,
            Ok(_)=>return Err("invalid installed network policy"),
            Err(e) if e.raw_os_error()==d::ENOENT=>false,
            Err(_)=>return Err("installed network policy unavailable"),
        };
        if !marked{
            if d::argc()!=4{return Err("network root without installed policy")}
            return Ok(None)
        }
        if d::argc()!=5{return Err("installed network root missing")}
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
            let fetcher=match dunit::fs::read_bounded(FETCH_MANIFEST,1024){
                Err(e) if e.raw_os_error()==d::ENOENT=>None,
                Ok(raw) if raw.as_slice()==FETCH_POLICY=>{
                    let text=core::str::from_utf8(&raw).map_err(|_|"invalid fetcher manifest")?;
                    let service=super::parse_service(text,true).ok_or("invalid fetcher manifest")?;
                    if service.net_connect!=Some(2)||!service.net_devices.is_empty()||service.net_service
                        ||service.policy!=RestartPolicy::Never||service.critical||service.max_restarts!=0{
                        return Err("invalid installed fetcher scope")
                    }
                    Some(Fetcher{service,started:None})
                }
                _=>return Err("invalid installed fetcher policy"),
            };
            Ok(Self{root,netd:svc,fetcher})
        })();
        match result{Ok(n)=>Ok(Some(n)),Err(e)=>{let _=d::handle_close(root);Err(e)}}
    }
    pub(super) fn tick(&mut self){
        super::step_with_root(&mut self.netd,Some(self.root));
        if let Some(fetch)=&mut self.fetcher{
            if let RunState::Running(ref mut child)=fetch.service.state{
                let expired=fetch.started.and_then(|t|t.elapsed().ok()).is_none_or(|d|d>=dunit::time::Duration::from_secs(75));
                if expired{
                    if child.terminate_and_wait().is_ok(){fetch.service.state=RunState::Stopped;super::log("pbc-fetcher: deadline retired");}
                    return
                }
            }
            if matches!(fetch.service.state,RunState::Idle)&&fetch.started.is_none(){
                fetch.started=dunit::time::Instant::now().ok();
                if fetch.started.is_none(){fetch.service.state=RunState::Stopped;return}
            }
            super::step_with_root(&mut fetch.service,Some(self.root));
        }
    }
    pub(super) fn shutdown(&mut self)->Result<(),&'static str>{
        if let Some(fetch)=&mut self.fetcher{
            if let RunState::Running(ref mut child)=fetch.service.state{
                child.terminate_and_wait().map_err(|_|"installed fetcher retirement failed")?;
            }
            fetch.service.state=RunState::Stopped;
        }
        if let RunState::Running(ref mut child)=self.netd.state{
            child.terminate_and_wait().map_err(|_|"installed netd retirement failed")?;
        }
        self.netd.state=RunState::Stopped;
        if self.root!=0{let _=d::handle_close(self.root);self.root=0;}
        Ok(())
    }
}
