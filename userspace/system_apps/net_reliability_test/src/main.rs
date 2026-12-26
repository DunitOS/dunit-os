//! Private ordinary-network reliability fixture. No raw/admin/listen authority.
//! Two 1 MiB echo streams and 24 further complete reconnect cycles, each with
//! DNS and UDP; a single unanswered ordinary datagram checks bounded recovery.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::format;
use dunit::{errno, io::{Read,Write}, net::{Ipv4Addr,NetGrant,SocketAddrV4,TcpStream,UdpSocket,resolve_ipv4_timeout,query_status},time::{self,Duration,Instant},Error,Result};
use libdunit::{self as sys,wait_set};
const HOST:Ipv4Addr=Ipv4Addr::new(192,0,2,1);
const TCP:SocketAddrV4=SocketAddrV4::new(HOST,5432);
const UDP:SocketAddrV4=SocketAddrV4::new(HOST,5433);
const SILENT:SocketAddrV4=SocketAddrV4::new(HOST,5434);
const STEP:Duration=Duration::from_secs(10);
const TOTAL:Duration=Duration::from_secs(180);
const ROUNDS:usize=26;
const LONG:usize=1024*1024;
const SHORT:usize=64;
const ALL:usize=2*LONG+24*SHORT;

fn require(ok:bool,what:&str)->Result<()> {
    if ok {return Ok(());}
    dunit::println!("[NET-RELIABILITY] FAIL {what}")?;
    Err(Error(errno::EIO))
}
fn deadline(start:Instant)->Result<()> {require(start.elapsed()?<TOTAL,"overall deadline")}
fn receive_grant(start:Instant)->Result<NetGrant> {
    let supervisor=dunit::env::var("DUNIT_NET_SUPERVISOR")?.and_then(|s|s.parse::<u32>().ok()).filter(|p|*p!=0).ok_or(Error(errno::EACCES))?;
    let mut payload=[0u8;256];
    loop {
        deadline(start)?;
        let mut sender=0;let mut attachment=0;
        let n=sys::ipc_recv_handle(&mut payload,&mut sender,&mut attachment);
        if n==errno::EAGAIN {let left=TOTAL.checked_sub(start.elapsed()?).unwrap_or_default();wait_set::wait(&[wait_set::Interest::ipc(0)],&mut[wait_set::Event::default()],left.as_nanos() as u64).map_err(Error)?;continue;}
        if n<0{return Err(Error(n));}
        if attachment!=0 {sys::handle_close(attachment);}
        if sender==supervisor&&attachment==0&&n==4 {let handle=u32::from_le_bytes(payload[..4].try_into().unwrap());require(handle!=0,"grant")?;return NetGrant::from_raw_handle(handle);}
    }
}
#[derive(Clone,Copy)]
struct Counters {rx_pkt:u64,rx_bytes:u64,rx_drop:u64,tx_pkt:u64,tx_bytes:u64,tx_err:u64}
fn counters(text:&str)->Result<Counters>{
    let line=text.lines().find(|line|line.starts_with("nic0 ")&&line.contains("link=up")&&line.contains("ipv4=192.0.2.12/24")&&line.contains("dns4=192.0.2.1")).ok_or(Error(errno::EAGAIN))?;
    let field=|key:&str|line.split_ascii_whitespace().find_map(|s|s.strip_prefix(key)).and_then(|s|s.parse::<u64>().ok()).ok_or(Error(errno::EIO));
    Ok(Counters{rx_pkt:field("rx_pkt=")?,rx_bytes:field("rx_bytes=")?,rx_drop:field("rx_drop=")?,tx_pkt:field("tx_pkt=")?,tx_bytes:field("tx_bytes=")?,tx_err:field("tx_err=")?})
}
fn status_ready(grant:&NetGrant,start:Instant)->Result<Counters>{
    loop {deadline(start)?;match query_status(grant,STEP).and_then(|s|counters(&s)) {
        Ok(c)=>return Ok(c),Err(Error(errno::EAGAIN|errno::EPIPE|errno::ENOENT|errno::EIO))=>time::sleep(Duration::from_millis(50))?,Err(e)=>return Err(e),
    }}
}
fn payload(round:usize,at:usize)->u8 {((round*17+at*31)^(at>>8))as u8}
fn udp_echo(grant:&NetGrant,round:usize)->Result<()> {
    let mut socket=UdpSocket::open(grant)?;socket.set_read_timeout(Some(STEP))?;socket.set_write_timeout(Some(STEP))?;
    let mut bytes=[0u8;128];for (i,b) in bytes.iter_mut().enumerate(){*b=payload(round,i);}
    require(socket.send_to(&bytes,UDP)?==bytes.len(),"UDP send")?;
    let mut echo=[0u8;128];let (copied,full,from)=socket.recv_from_full(&mut echo)?;
    require(copied==128&&full==128&&from==UDP&&echo.iter().zip(bytes).all(|(got,sent)|*got==sent^0xa5),"UDP exact echo")
}
fn timeout(grant:&NetGrant)->Result<()> {
    let mut socket=UdpSocket::open(grant)?;socket.set_write_timeout(Some(STEP))?;socket.set_read_timeout(Some(Duration::from_millis(350)))?;
    let packet=b"ordinary-unanswered-datagram";
    require(socket.send_to(packet,SILENT)?==packet.len(),"silent UDP send")?;
    let now=Instant::now()?;let mut out=[0u8;64];
    require(socket.recv_from(&mut out)==Err(Error(errno::EAGAIN)),"silent UDP must time out")?;
    let elapsed=now.elapsed()?;require(elapsed>=Duration::from_millis(300)&&elapsed<Duration::from_secs(4),"bounded UDP timeout elapsed")?;
    dunit::println!("[NET-RELIABILITY] ordinary UDP timeout elapsed_ms={}",elapsed.as_millis())
}
fn stream(grant:&NetGrant,start:Instant,round:usize,total:usize)->Result<()> {
    let now=Instant::now()?;let mut s=TcpStream::connect_timeout(grant,TCP,STEP)?;
    s.set_read_timeout(Some(STEP))?;s.set_write_timeout(Some(STEP))?;
    let mut bytes=[0u8;4096];let mut echo=[0u8;4096];let mut at=0;
    while at<total {
        deadline(start)?;let n=(total-at).min(bytes.len());
        for (i,b) in bytes[..n].iter_mut().enumerate(){*b=payload(round,at+i);}
        s.write_all(&bytes[..n])?;s.read_exact(&mut echo[..n])?;
        require(echo[..n].iter().zip(&bytes[..n]).all(|(got,sent)|*got==*sent^0xa5),"TCP exact stream echo")?;
        at+=n;
    }
    s.shutdown_write()?;require(s.read(&mut echo[..1])?==0,"TCP peer clean EOF")?;drop(s);
    dunit::println!("[NET-RELIABILITY] round={} tx={} rx={} elapsed_ms={}",round,total,total,now.elapsed()?.as_millis())
}
#[dunit::main]
fn main()->Result<()> {
    let start=Instant::now()?;let grant=receive_grant(start)?;let before=status_ready(&grant,start)?;
    let began=Instant::now()?;
    for round in 0..ROUNDS {
        deadline(start)?;
        let name=format!("r{round:02}.du.net.test");require(resolve_ipv4_timeout(&grant,&name,STEP)?==HOST,"unique DNS answer")?;
        udp_echo(&grant,round)?;
        stream(&grant,start,round,if round<2{LONG}else{SHORT})?;
        if round==0 {timeout(&grant)?;}
        if round==1 {dunit::println!("[NET-RELIABILITY] timeout recovery and two 1MiB streams passed")?;}
    }
    let after=status_ready(&grant,start)?;
    let delta=|a:u64,b:u64|a.checked_sub(b).ok_or(Error(errno::EIO));
    let rx=delta(after.rx_bytes,before.rx_bytes)?;let tx=delta(after.tx_bytes,before.tx_bytes)?;
    require(rx>=ALL as u64&&tx>=ALL as u64,"NIC bytes cover exact payloads")?;
    let drop=delta(after.rx_drop,before.rx_drop)?;let err=delta(after.tx_err,before.tx_err)?;
    require(err==0,"NIC TX error delta")?;
    dunit::println!("[NET-RELIABILITY] NIC delta rx_pkt={} rx_bytes={} rx_drop={} tx_pkt={} tx_bytes={} tx_err={}",delta(after.rx_pkt,before.rx_pkt)?,rx,drop,delta(after.tx_pkt,before.tx_pkt)?,tx,err)?;
    dunit::println!("[NET-RELIABILITY] complete rounds={} tcp_tx={} tcp_rx={} udp_echoes={} dns_names={} elapsed_ms={}",ROUNDS,ALL,ALL,ROUNDS,ROUNDS,began.elapsed()?.as_millis())
}
