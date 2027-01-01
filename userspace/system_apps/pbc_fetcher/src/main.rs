//! One-shot, outbound-only package transfer. No protected package-manager
//! authority, raw device access, arbitrary IPC commands, or activation.
#![no_std]
#![no_main]
extern crate alloc;

use dunit::{cert, errno, fs, http::{Client, HttpError, Limits, Method, Request, Scheme, Url},
    net::NetGrant, time::{self, Duration, Instant}, Error, Result};
use dunit_tls_core::crypto::sha256;
use libdunit::{self as sys, file_cap as cap, wait_set};

const MAX_BUNDLE: usize = 2 * 1024 * 1024;
const POLICY: &str = "/system/boot-services/pbc-fetch.v1";
const OUTPUT: &str = "/tmp/pbc-net-inbox";
const FILE: &str = "bzip2.bundle";
const SOURCE_FILE:&str="bzip2-source.tar.gz";
const DEADLINE: Duration = Duration::from_secs(60);

struct Policy<'a> { url: &'a str, size: usize, digest: [u8;32], leaf:&'static str }
fn policy(raw: &[u8]) -> Result<Policy<'_>> {
    let invalid = || Error(errno::EINVAL);
    let text = core::str::from_utf8(raw).map_err(|_| invalid())?;
    if !text.ends_with('\n') || text.bytes().any(|b| b != b'\n' && !(0x21..=0x7e).contains(&b)) {
        return Err(invalid());
    }
    let mut lines = text.lines();
    let leaf=match lines.next(){
        Some("DUNIT-PBC-FETCH-V1")=>FILE,
        Some("DUNIT-PBC-SOURCE-FETCH-V1")=>SOURCE_FILE,
        Some("DUNIT-PBC-ZLIB-SOURCE-FETCH-V1") if raw==include_bytes!("../../pbc_zlib_fetch.policy")=>"zlib-source.tar.gz",
        _=>return Err(invalid()),
    };
    let url = lines.next().and_then(|v|v.strip_prefix("url=")).ok_or_else(invalid)?;
    let size = lines.next().and_then(|v|v.strip_prefix("size=")).and_then(|v|v.parse::<usize>().ok())
        .filter(|&n|n>0 && n<=MAX_BUNDLE).ok_or_else(invalid)?;
    let hex = lines.next().and_then(|v|v.strip_prefix("sha256=")).filter(|v|v.len()==64).ok_or_else(invalid)?;
    if lines.next().is_some() || !url.starts_with("https://") || url.contains('#') || url.contains('@') { return Err(invalid()); }
    let parsed = Url::parse(url).map_err(|_|invalid())?;
    if parsed.scheme != Scheme::Https || parsed.port != 443 || !parsed.path.starts_with('/') { return Err(invalid()); }
    let mut digest = [0;32];
    for (out,pair) in digest.iter_mut().zip(hex.as_bytes().chunks_exact(2)) {
        let n = |b|match b { b'0'..=b'9'=>Ok(b-b'0'), b'a'..=b'f'=>Ok(b-b'a'+10), _=>Err(invalid()) };
        *out=n(pair[0])?*16+n(pair[1])?;
    }
    if digest == [0;32] { return Err(invalid()); }
    if leaf==SOURCE_FILE&&(size!=810029||hex!="ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269"||
        !matches!(url,"https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz"|"https://https.du.net.test/pbc/bzip2-1.0.8.tar.gz")){
        return Err(invalid())
    }
    Ok(Policy {url,size,digest,leaf})
}

fn receive_grant(start: Instant) -> Result<NetGrant> {
    let supervisor = dunit::env::var("DUNIT_NET_SUPERVISOR")?.and_then(|v| v.parse::<u32>().ok())
        .filter(|&pid| pid != 0).ok_or(Error(errno::EACCES))?;
    if dunit::env::var("DUNIT_NET_COUNT")?.as_deref() != Some("1") ||
        dunit::env::var("DUNIT_NET_ROOT")?.as_deref().is_some_and(|s| !s.is_empty()) {
        return Err(Error(errno::EACCES));
    }
    loop {
        let rem = DEADLINE.checked_sub(start.elapsed()?).filter(|d|!d.is_zero()).ok_or(Error(errno::EAGAIN))?;
        let mut payload = [0;256]; let mut sender=0; let mut attachment=0;
        let got = sys::ipc_recv_handle(&mut payload,&mut sender,&mut attachment);
        if got == errno::EAGAIN {
            wait_set::wait(&[wait_set::Interest::ipc(0)],&mut[wait_set::Event::default()],rem.as_nanos() as u64).map_err(Error)?;
            continue;
        }
        if got < 0 { return Err(Error(got)); }
        if attachment != 0 { let _=sys::handle_close(attachment); continue; }
        if sender != supervisor || got != 4 { continue; }
        let h=u32::from_le_bytes(payload[..4].try_into().unwrap());
        if h == 0 || sys::handle_rights(h) != sys::RIGHT_NET_CONNECT as isize {
            if h != 0 { let _=sys::handle_close(h); }
            return Err(Error(errno::EACCES));
        }
        return NetGrant::from_raw_handle(h);
    }
}

struct Handle(u32);
impl Handle {
    fn new(raw:isize)->Result<Self>{u32::try_from(raw).ok().filter(|&v|v!=0).map(Self).ok_or(Error(if raw<0{raw}else{errno::EIO}))}
    fn create(&self,name:&str,kind:u32)->Result<Self>{Self::new(cap::create_child(self.0,name,kind,sys::RIGHT_READ|sys::RIGHT_WRITE))}
    fn sync(&self)->Result<()>{let r=cap::sync(self.0); if r==0{Ok(())}else{Err(Error(r))}}
}
impl Drop for Handle { fn drop(&mut self){let _=sys::handle_close(self.0);} }

fn persist_verified(body:&[u8],expected:&[u8;32],leaf:&str)->Result<()> {
    // Mounted /tmp itself may be a virtual backend root and deliberately
    // cannot be opened as an inode capability. mkdir of this exact fresh
    // child remains exclusive; pin that child before creating its file.
    fs::create_dir(OUTPUT)?;
    let dir=Handle::new(cap::open(OUTPUT,sys::RIGHT_READ|sys::RIGHT_WRITE))?;
    let out=dir.create(leaf,sys::FILE_TYPE_FILE)?;
    let mut at=0;
    while at<body.len(){
        let end=(at+4096).min(body.len());
        let n=cap::write_at(out.0,at as u64,&body[at..end]);
        if n<=0||n as usize>end-at{return Err(Error(if n<0{n}else{errno::EIO}))}
        at+=n as usize;
    }
    out.sync()?; dir.sync()?;
    let mut readback=alloc::vec![0;body.len()]; let mut at=0;
    while at<readback.len(){
        let end=(at+4096).min(readback.len());
        let n=cap::read_at(out.0,at as u64,&mut readback[at..end]);
        if n<=0||n as usize>end-at{return Err(Error(if n<0{n}else{errno::EIO}))}
        at+=n as usize;
    }
    let mut tail=[0];
    if cap::read_at(out.0,at as u64,&mut tail)!=0 || sha256(&readback)!=*expected || readback!=body {
        return Err(Error(errno::EIO));
    }
    Ok(())
}

#[dunit::main]
fn main()->Result<()> {
    let start=Instant::now()?;
    let raw=fs::read_bounded(POLICY,1024)?;
    let p=policy(&raw)?;
    let roots=cert::load_store_blob("/system/boot-services/pbc-roots.dcrt")?;
    if roots.anchors().is_empty(){return Err(Error(errno::EACCES))}
    let grant=receive_grant(start)?;
    dunit::println!("[PBC-FETCH] outbound capability only")?;
    let limits=Limits{max_header_bytes:8192,max_headers:32,max_body_bytes:p.size,
        max_decompressed_bytes:p.size,max_chunk_line:64,max_redirects:0,max_idle_connections:0};
    let request=Request::new(Method::Get,p.url).and_then(|r|r.header("Accept-Encoding","identity"))
        .map_err(|_|Error(errno::EINVAL))?.keep_alive(false);
    let deadline=start.checked_add(DEADLINE).ok_or(Error(errno::EINVAL))?;
    let mut client=Client::with_roots_until(&grant,roots.anchors().to_vec(),limits,Duration::from_secs(5),deadline);
    let response=loop {
        if start.elapsed()? >= DEADLINE{return Err(Error(errno::EAGAIN))}
        match client.request(&request) {
            Ok(r)=>break r,
            Err(HttpError::Transport(code)) if matches!(code,errno::ENOENT|errno::EPIPE|errno::EIO|errno::EAGAIN)=>{
                time::sleep(Duration::from_millis(100))?;
            }
            Err(e)=>{dunit::println!("[PBC-FETCH] refused: {e}")?;return Err(Error(errno::EIO))}
        }
    };
    let mut encodings=response.headers.iter().filter(|h|h.name.eq_ignore_ascii_case("Content-Encoding"));
    let identity=encodings.next().is_none_or(|h|h.value.eq_ignore_ascii_case("identity"))&&encodings.next().is_none();
    if start.elapsed()?>=DEADLINE || response.status!=200 || response.url!=request.url || !identity ||
        response.body.len()!=p.size || sha256(&response.body)!=p.digest {
        dunit::println!("[PBC-FETCH] response identity, size or digest refused")?;
        return Err(Error(errno::EIO));
    }
    drop(client);grant.close()?;
    persist_verified(&response.body,&p.digest,p.leaf)?;
    dunit::println!("[PBC-FETCH] HTTPS verified {} bytes, fresh {OUTPUT}/{}; no activation",p.size,p.leaf)
}
