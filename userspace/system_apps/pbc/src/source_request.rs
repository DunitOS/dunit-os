//! Bounded, untrusted notification path to the exact sealed one-shot fetcher.
//! No request or result contains a URL, a digest, a grant or package bytes.
use super::{cap,d,Handle,Result};
const POLICY:&str="/system/boot-services/pbc-fetch-on-request.policy";
const POLICY_BYTES:&[u8]=b"name = \"pbc-fetcher\"\nexec = \"/system/libexec/pbc_fetcher\"\nnet_connect = 2\nrestart = \"never\"\ncritical = false\nmax_restarts = 0\n";
const REQUEST:&str="/tmp/pbc-source-request";
const OK:&[u8]=b"DUNIT-PBC-FETCH-OK-V1\n";
const FAILED:&[u8]=b"DUNIT-PBC-FETCH-FAILED-V1\n";
fn now()->Result<u64>{
    let mut time=[0u64;2];
    let raw=d::syscall2(d::SYSCALL_CLOCK_GET_TIME,1,time.as_mut_ptr() as usize);
    if raw<0{return Err(d::error_name(raw))}
    time[0].checked_mul(1_000_000_000).and_then(|v|v.checked_add(time[1])).ok_or("invalid monotonic clock")
}
pub(super) fn enabled()->Result<bool>{
    let mut stat=d::FileStat::default();
    let raw=d::stat(POLICY,&mut stat);
    if raw==d::ENOENT{return Ok(false)}
    if raw<0{return Err(d::error_name(raw))}
    let f=Handle::open_read(POLICY)?;
    let mut bytes=[0;POLICY_BYTES.len()];
    if f.regular_size()?!=bytes.len() as u64||f.read_at(0,&mut bytes)?!=bytes.len()||bytes!=POLICY_BYTES{
        return Err("invalid Live fetch request policy")
    }
    f.finish_read(bytes.len() as u64)?;
    Ok(true)
}
pub(super) fn fetch()->Result<()>{
    let start=now()?;
    let deadline=start.checked_add(90_000_000_000).ok_or("invalid request deadline")?;
    let mut stat=d::FileStat::default();
    let raw=d::stat("/tmp/pbc-net-inbox",&mut stat);
    if raw!=d::ENOENT{return Err("Live source inbox not fresh")}
    d::println("[PBC-SOURCE] requesting sealed HTTPS fetcher");
    let raw=d::mkdir(REQUEST);
    if raw<0{return Err(d::error_name(raw))}
    let root=Handle::open_read(REQUEST)?;
    // The status is advisory. The caller still verifies the exact source pin.
    loop{
        let raw=cap::open_child(root.0,"result",d::RIGHT_READ);
        if raw!=d::ENOENT{
            let file=Handle::new(raw)?;
            let size=usize::try_from(file.regular_size()?).map_err(|_|"invalid fetch result size")?;
            if !matches!(size,v if v==OK.len()||v==FAILED.len()){return Err("invalid fetch result size")}
            let mut data=[0;FAILED.len()];
            if file.read_at(0,&mut data[..size])?!=size{return Err("short fetch result")}
            file.finish_read(size as u64)?;
            return if &data[..size]==OK{Ok(())}
                else if &data[..size]==FAILED{Err("requested HTTPS source fetch failed")}
                else{Err("invalid fetch result")};
        }
        if now()?>=deadline{return Err("requested HTTPS source fetch timed out")}
        d::sleep_ms(100);
    }
}
