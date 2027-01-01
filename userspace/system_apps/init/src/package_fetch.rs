//! Shared one-shot supervisor for the immutable narrow PBC HTTPS worker.
//! The caller owns request admission; neither PBC nor the request gets a grant.
use super::{Service,RunState,RestartPolicy};
pub(super) const MANIFEST:&str="/system/boot-services/pbc-fetcher.toml";
pub(super) const POLICY:&[u8]=b"name = \"pbc-fetcher\"\nexec = \"/system/libexec/pbc_fetcher\"\nnet_connect = 2\nrestart = \"never\"\ncritical = false\nmax_restarts = 0\n";
#[derive(Clone,Copy,Eq,PartialEq)]
pub(super) enum Outcome{Pending,Succeeded,Failed,Uncertain}
pub(super) struct Fetcher {
    service: Service,
    started: Option<dunit::time::Instant>,
    requested: bool,
    succeeded: bool,
    retirement_uncertain: bool,
}
impl Fetcher {
    pub(super) fn from_service(service:Service,requested:bool)->Result<Self,&'static str>{
        if service.name!="pbc-fetcher"||service.exec!="/system/libexec/pbc_fetcher"||
            service.net_connect!=Some(2)||!service.net_devices.is_empty()||service.net_service||
            service.policy!=RestartPolicy::Never||service.critical||service.max_restarts!=0||
            service.fallback.is_some(){
            return Err("invalid package fetcher scope")
        }
        Ok(Self{service,started:None,requested,succeeded:false,retirement_uncertain:false})
    }
    pub(super) fn request(&mut self)->Result<(),&'static str>{
        if self.requested{return Err("one-shot package fetch already attempted")}
        self.requested=true;Ok(())
    }
    pub(super) fn outcome(&self)->Outcome{
        if self.retirement_uncertain{return Outcome::Uncertain}
        if matches!(self.service.state,RunState::Stopped){
            if self.succeeded{Outcome::Succeeded}else{Outcome::Failed}
        }else{Outcome::Pending}
    }
    pub(super) fn tick(&mut self,root:Option<u32>){
        if !self.requested{return}
        if let RunState::Running(ref mut child)=self.service.state{
            if self.retirement_uncertain{
                if matches!(child.try_wait(),Ok(Some(_))){
                    self.service.state=RunState::Stopped;self.retirement_uncertain=false;
                    super::log("pbc-fetcher: late retirement verified");
                }
                return
            }
            let expired=self.started.and_then(|t|t.elapsed().ok()).is_none_or(|d|d>=dunit::time::Duration::from_secs(75));
            if !expired{
                match child.try_wait(){
                    Ok(None)=>return,
                    Ok(Some(status))=>{
                        self.succeeded=status.success();
                        // Never restart a one-shot transfer, including a
                        // prepared child reaped before its image ran.
                        super::on_completion(&mut self.service,status.success(),status.fault_kind().is_some(),status.raw_code());
                        return
                    },
                    Err(_)=>{},
                }
            }
            // Failed/expired wait: do not infer the child has retired.
            // Keep tracking an uncertain child without reissuing a grant.
            self.retirement_uncertain=true;
            let _=child.kill();
            if matches!(child.wait_timeout(dunit::time::Duration::from_secs(5)),Ok(Some(_))){
                self.service.state=RunState::Stopped;self.retirement_uncertain=false;
                super::log("pbc-fetcher: deadline or wait failure retired");
            }else{super::log("pbc-fetcher: retirement uncertain; retaining child");}
            return
        }
        if matches!(self.service.state,RunState::Idle)&&self.started.is_none(){
            self.started=dunit::time::Instant::now().ok();
            if self.started.is_none(){self.service.state=RunState::Stopped;return}
        }
        super::step_with_root(&mut self.service,root);
    }
    pub(super) fn shutdown(&mut self)->Result<(),&'static str>{
        if let RunState::Running(ref mut child)=self.service.state{
            let _=child.kill();
            if !matches!(child.wait_timeout(dunit::time::Duration::from_secs(5)),Ok(Some(_))){
                return Err("installed fetcher retirement uncertain")
            }
        }
        self.service.state=RunState::Stopped;Ok(())
    }
}
