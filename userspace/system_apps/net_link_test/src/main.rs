//! Private ordinary carrier-loss/rebind fixture using stock network services.
//! No raw packet, listener, configuration or administrator authority.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::string::String;
use dunit::{errno,io::{Read,Write},net::{Ipv4Addr,NetGrant,SocketAddrV4,TcpStream,UdpSocket,resolve_ipv4_timeout,query_status,query_routes},time::{self,Duration,Instant},Error,Result};
use libdunit::{self as sys,wait_set};
const HOST:Ipv4Addr=Ipv4Addr::new(192,0,2,1);
const TCP:SocketAddrV4=SocketAddrV4::new(HOST,5432);
const UDP:SocketAddrV4=SocketAddrV4::new(HOST,5433);
const NAME:&str="link.du.net.test";
const OLD_ANSWER:Ipv4Addr=Ipv4Addr::new(192,0,2,10);
const NEW_ANSWER:Ipv4Addr=Ipv4Addr::new(192,0,2,11);
const STEP:Duration=Duration::from_secs(8);
const TOTAL:Duration=Duration::from_secs(70);

fn require(ok:bool,what:&str)->Result<()> {
    if ok{return Ok(());}
    dunit::println!("[NET-LINK] FAIL {what}")?;
    Err(Error(errno::EIO))
}
fn deadline(start:Instant)->Result<()>{require(start.elapsed()?<TOTAL,"overall deadline")}
fn receive_grant(start:Instant)->Result<NetGrant>{
    let supervisor=dunit::env::var("DUNIT_NET_SUPERVISOR")?.and_then(|s|s.parse::<u32>().ok()).filter(|p|*p!=0).ok_or(Error(errno::EACCES))?;
    let mut payload=[0u8;256];
    loop{
        deadline(start)?;let mut sender=0;let mut attachment=0;
        let n=sys::ipc_recv_handle(&mut payload,&mut sender,&mut attachment);
        if n==errno::EAGAIN{let left=TOTAL.checked_sub(start.elapsed()?).unwrap_or_default();wait_set::wait(&[wait_set::Interest::ipc(0)],&mut[wait_set::Event::default()],left.as_nanos() as u64).map_err(Error)?;continue;}
        if n<0{return Err(Error(n));}if attachment!=0{sys::handle_close(attachment);}
        if sender==supervisor&&attachment==0&&n==4{let handle=u32::from_le_bytes(payload[..4].try_into().unwrap());require(handle!=0,"grant")?;return NetGrant::from_raw_handle(handle);}
    }
}
#[cfg(not(feature="dhcp-carrier"))]
const ADDRESS:[&str;2]=["ipv4=192.0.2.12/24","ipv4=192.0.2.12/24"];
#[cfg(not(feature="dhcp-carrier"))]
const DNS:[&str;2]=["dns4=192.0.2.1","dns4=192.0.2.1"];
#[cfg(feature="dhcp-carrier")]
const ADDRESS:[&str;2]=["ipv4=192.0.2.2/24","ipv4=192.0.2.3/24"];
#[cfg(feature="dhcp-carrier")]
const DNS:[&str;2]=["dns4=192.0.2.53","dns4=192.0.2.54"];
fn wait_status(grant:&NetGrant,start:Instant,phase:Option<usize>)->Result<String>{
    loop {
        deadline(start)?;
        match query_status(grant,STEP) {
            Ok(s)=>{
                let ready=s.lines().any(|line| {
                    let mut tokens=line.split_whitespace();
                    if tokens.next()!=Some("nic0"){return false;}
                    let link=tokens.next();
                    let addr=tokens.clone().filter(|t|t.starts_with("ipv4="));
                    let dns=tokens.filter(|t|t.starts_with("dns4="));
                    match phase{
                        Some(index)=>link==Some("link=up")&&addr.eq([ADDRESS[index]])&&dns.eq([DNS[index]]),
                        None=>link==Some("link=down")&&addr.count()==0&&dns.count()==0,
                    }
                });
                if ready{return Ok(s);}
            }
            Err(Error(errno::EAGAIN|errno::EPIPE|errno::EIO|errno::ENOENT))=>{},
            Err(e)=>return Err(e),
        }
        time::sleep(Duration::from_millis(40))?;
    }
}
fn route_ready(grant:&NetGrant,phase:Option<usize>)->Result<()> {
    let routes=query_routes(grant,STEP)?;
    let v4=routes.lines().filter(|l|l.starts_with("v4 "));
    if let Some(_index)=phase{
        require(v4.clone().any(|l|l.starts_with("v4 192.0.2.0/24 dev nic0 ")&&l.ends_with("link up")),"usable IPv4 connected route")?;
        #[cfg(feature="dhcp-carrier")]
        {
            require(v4.clone().any(|l|l.starts_with("v4 198.51.100.0/24 via 192.0.2.254 dev nic0 ")&&l.ends_with("link up")),"DHCP classless gateway route")?;
            require(v4.clone().any(|l|l.starts_with("v4 198.51.101.0/24 via on-link dev nic0 ")&&l.ends_with("link up"))==(_index==0),"DHCP old optional route changed")?;
            require(v4.clone().count()==if _index==0{3}else{2},"exact DHCP IPv4 route set")?;
        }
    }else{
        require(v4.count()==0,"IPv4 routes fully withdrawn")?;
    }
    #[cfg(feature="dhcp-carrier")]
    for line in routes.lines(){dunit::println!("[NET-DHCP-LINK] route phase={:?}: {}",phase,line)?;}
    Ok(())
}
fn tcp(grant:&NetGrant)->Result<TcpStream>{let mut s=TcpStream::connect_timeout(grant,TCP,STEP)?;s.set_read_timeout(Some(STEP))?;s.set_write_timeout(Some(STEP))?;Ok(s)}
fn udp(grant:&NetGrant)->Result<UdpSocket>{let mut s=UdpSocket::open(grant)?;s.set_read_timeout(Some(STEP))?;s.set_write_timeout(Some(STEP))?;s.connect(UDP)?;Ok(s)}
fn payload<const N:usize>(phase:u8)->[u8;N]{core::array::from_fn(|i|phase.wrapping_mul(31).wrapping_add((i*17)as u8))}
fn tcp_echo<const N:usize>(s:&mut TcpStream,p:&[u8;N])->Result<()> {
    let mut out=[0u8;N];s.write_all(p)?;s.read_exact(&mut out)?;
    require(out.iter().zip(p).all(|(got,sent)|*got==*sent^0xa5),"TCP exact echo")
}
fn udp_echo<const N:usize>(s:&UdpSocket,p:&[u8;N])->Result<()> {
    let mut out=[0u8;N];require(s.send(p)?==N,"UDP complete send")?;
    let(n,full,from)=s.recv_from_full(&mut out)?;
    require(n==N&&full==N&&from==UDP&&out.iter().zip(p).all(|(got,sent)|*got==*sent^0xa5),"UDP exact echo")
}
#[dunit::main]
fn main()->Result<()> {
    let start=Instant::now()?;let grant=receive_grant(start)?;
    let initial=wait_status(&grant,start,Some(0))?;route_ready(&grant,Some(0))?;
    #[cfg(feature="dhcp-carrier")]
    {
        dunit::println!("[NET-DHCP-LINK] initial state {}",initial.trim())?;
        // DHCP ACD announces twice; keep carrier up long enough for the
        // normal second announcement before deliberately cycling it.
        time::sleep(Duration::from_millis(2500))?;
    }
    #[cfg(not(feature="dhcp-carrier"))]
    let _=initial;
    require(resolve_ipv4_timeout(&grant,NAME,STEP)?==OLD_ANSWER,"initial DNS answer")?;
    require(resolve_ipv4_timeout(&grant,NAME,STEP)?==OLD_ANSWER,"initial DNS cache")?;
    let mut old_tcp=tcp(&grant)?;tcp_echo(&mut old_tcp,&payload::<64>(1))?;
    let old_udp=udp(&grant)?;udp_echo(&old_udp,&payload::<48>(1))?;
    dunit::println!("[NET-LINK] before carrier: TCP/UDP exact echo and cached DNS; ready for disconnect")?;
    let before=Instant::now()?;let mut one=[0u8;1];
    let tcp_result=old_tcp.read(&mut one);
    require(tcp_result==Err(Error(errno::EPIPE)),"active TCP read must wake EPIPE on carrier loss")?;
    let tcp_elapsed=before.elapsed()?;require(tcp_elapsed<Duration::from_secs(4),"bounded carrier-loss TCP wake")?;
    require(old_udp.recv(&mut one)==Err(Error(errno::EPIPE)),"active UDP must retire EPIPE")?;
    let down=wait_status(&grant,start,None)?;route_ready(&grant,None)?;
    require(resolve_ipv4_timeout(&grant,NAME,STEP)==Err(Error(errno::EPIPE)),"withdrawn DNS cannot use old cache")?;
    dunit::println!("[NET-LINK] carrier down verified; TCP and UDP EPIPE; IPv4 route/DNS withdrawn; wake_ms={}",tcp_elapsed.as_millis())?;
    dunit::println!("[NET-LINK] down state {}",down.trim())?;
    dunit::println!("[NET-LINK] ready for reconnect")?;
    let rebind=Instant::now()?;let up=wait_status(&grant,start,Some(1))?;route_ready(&grant,Some(1))?;
    let rebind_ms=rebind.elapsed()?.as_millis();
    require(resolve_ipv4_timeout(&grant,NAME,STEP)?==NEW_ANSWER,"old DNS name has fresh post-link answer")?;
    require(resolve_ipv4_timeout(&grant,NAME,STEP)?==NEW_ANSWER,"new DNS cache")?;
    require(old_tcp.write(b"stale")==Err(Error(errno::EPIPE)),"old TCP descriptor remains retired")?;
    require(old_udp.send(b"stale")==Err(Error(errno::EPIPE)),"old UDP descriptor remains retired")?;
    let mut fresh_tcp=tcp(&grant)?;tcp_echo(&mut fresh_tcp,&payload::<128>(2))?;fresh_tcp.shutdown_write()?;
    require(fresh_tcp.read(&mut one)?==0,"fresh TCP clean EOF")?;drop(fresh_tcp);
    let fresh_udp=udp(&grant)?;udp_echo(&fresh_udp,&payload::<96>(2))?;
    drop(fresh_udp);drop(old_tcp);drop(old_udp);
    #[cfg(feature="dhcp-carrier")]
    time::sleep(Duration::from_millis(2500))?;
    dunit::println!("[NET-LINK] up state {}",up.trim())?;
    dunit::println!("[NET-LINK] complete; same DNS name re-resolved; fresh TCP/UDP exact; old descriptors EPIPE; rebind_ms={}",rebind_ms)
}
