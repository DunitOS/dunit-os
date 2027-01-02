//! Bounded HTTP/1.1 & HTTPS (TLS 1.3) client over native `dunit::net`, `dunit::rand`, and `dunit::cert`.
use crate::{
    cert,
    io::{Read, Write},
    net::{NetGrant, TcpStream},
    rand,
    time::{realtime_secs, Duration, Instant},
};
use alloc::vec::Vec;
pub use dunit_http_core::{
    Header, HttpError, Limits, Method, Request, Response, Scheme, SessionStats, TlsFailure, Url,
};
use dunit_http_core::{Connector, Session, Transport};
use dunit_tls_core::{ByteStream, Certificate, TlsClient, TlsError};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

fn remaining(deadline: Option<Instant>, timeout: Duration) -> core::result::Result<Duration, HttpError> {
    match deadline {
        None => Ok(timeout),
        Some(end) => {
            let now=Instant::now().map_err(|e|HttpError::Transport(e.raw_os_error()))?;
            if now>=end{return Err(HttpError::Transport(libdunit::EAGAIN))}
            Ok(timeout.min(end.saturating_duration_since(now)))
        }
    }
}
struct TcpByteStream { stream: TcpStream, timeout: Duration, deadline: Option<Instant> }
impl TcpByteStream {
    fn before(&self)->core::result::Result<Duration, TlsError>{
        remaining(self.deadline,self.timeout).map_err(|e|match e{
            HttpError::Transport(code)=>TlsError::Transport(code),
            _=>TlsError::Transport(libdunit::EIO),
        })
    }
}
impl ByteStream for TcpByteStream {
    fn read_bytes(&mut self, buf: &mut [u8]) -> core::result::Result<usize, TlsError> {
        if self.deadline.is_some(){let timeout=self.before()?;
            self.stream.set_read_timeout(Some(timeout)).map_err(|e|TlsError::Transport(e.raw_os_error()))?;}
        self.stream.read(buf).map_err(|err| TlsError::Transport(err.raw_os_error()))
    }

    fn write_all_bytes(&mut self, mut buf: &[u8]) -> core::result::Result<(), TlsError> {
        if self.deadline.is_none(){return self.stream.write_all(buf).map_err(|e|TlsError::Transport(e.raw_os_error()))}
        while !buf.is_empty(){let timeout=self.before()?;
            self.stream.set_write_timeout(Some(timeout)).map_err(|e|TlsError::Transport(e.raw_os_error()))?;
            let n=self.stream.write(buf).map_err(|e|TlsError::Transport(e.raw_os_error()))?;
            if n==0||n>buf.len(){return Err(TlsError::Transport(libdunit::EIO))}
            buf=&buf[n..];
        }
        Ok(())
    }
}

enum HttpTransport {
    Plain(TcpByteStream),
    Tls(TlsClient<TcpByteStream>),
}

impl Transport for HttpTransport {
    fn read(&mut self, buf: &mut [u8]) -> core::result::Result<usize, HttpError> {
        match self {
            Self::Plain(tcp) => tcp.read_bytes(buf).map_err(map_tls_error),
            Self::Tls(tls) => tls.read(buf).map_err(map_tls_error),
        }
    }

    fn write_all(&mut self, buf: &[u8]) -> core::result::Result<(), HttpError> {
        match self {
            Self::Plain(tcp) => tcp.write_all_bytes(buf).map_err(map_tls_error),
            Self::Tls(tls) => tls.write_all(buf).map_err(map_tls_error),
        }
    }
}

fn map_tls_error(err: TlsError) -> HttpError {
    match err {
        TlsError::InvalidCertificate => HttpError::Tls(TlsFailure::InvalidCertificate),
        TlsError::CertificateExpired => HttpError::Tls(TlsFailure::CertificateExpired),
        TlsError::UntrustedRoot => HttpError::Tls(TlsFailure::UntrustedRoot),
        TlsError::BadSignature => HttpError::Tls(TlsFailure::BadSignature),
        TlsError::Transport(code) => HttpError::Transport(code),
        _ => HttpError::Tls(TlsFailure::Handshake),
    }
}

struct NetConnector<'a> {
    grant: &'a NetGrant,
    timeout: Duration,
    deadline: Option<Instant>,
    roots: Vec<Certificate>,
}

impl<'a> Connector for NetConnector<'a> {
    type Conn = HttpTransport;

    fn connect(
        &mut self,
        scheme: Scheme,
        host: &str,
        port: u16,
    ) -> core::result::Result<Self::Conn, HttpError> {
        let timeout=remaining(self.deadline,self.timeout)?;
        let mut stream = TcpStream::connect_host_timeout(self.grant, host, port, timeout)
            .map_err(|err| HttpError::Transport(err.raw_os_error()))?;
        stream
            .set_read_timeout(Some(self.timeout))
            .map_err(|err| HttpError::Transport(err.raw_os_error()))?;
        stream
            .set_write_timeout(Some(self.timeout))
            .map_err(|err| HttpError::Transport(err.raw_os_error()))?;
        let stream=TcpByteStream{stream,timeout:self.timeout,deadline:self.deadline};
        match scheme {
            Scheme::Http => Ok(HttpTransport::Plain(stream)),
            Scheme::Https => {
                let now_unix = realtime_secs()
                    .map_err(|_| HttpError::Tls(TlsFailure::ClockUnavailable))?;
                let entropy = rand::bytes::<32>()
                    .map_err(|_| HttpError::Tls(TlsFailure::EntropyUnavailable))?;
                let eph_priv = rand::bytes::<32>()
                    .map_err(|_| HttpError::Tls(TlsFailure::EntropyUnavailable))?;
                let tls = TlsClient::connect(
                    stream,
                    host,
                    &self.roots,
                    now_unix,
                    entropy,
                    eph_priv,
                )
                .map_err(map_tls_error)?;
                Ok(HttpTransport::Tls(tls))
            }
        }
    }
}

pub struct Client<'a> {
    session: Session<NetConnector<'a>>,
}

impl<'a> Client<'a> {
    pub fn new(grant: &'a NetGrant) -> Self {
        Self::with_roots(grant, cert::load_default_roots(), Limits::default(), DEFAULT_TIMEOUT)
    }

    pub fn with_config(grant: &'a NetGrant, limits: Limits, timeout: Duration) -> Self {
        Self::with_roots(grant, cert::load_default_roots(), limits, timeout)
    }

    pub fn with_roots(
        grant: &'a NetGrant,
        roots: Vec<Certificate>,
        limits: Limits,
        timeout: Duration,
    ) -> Self {
        Self::with_optional_deadline(grant,roots,limits,timeout,None)
    }

    /// A single monotonic deadline shared by DNS, connect, TLS and every
    /// transport read/write. Repeated short reads cannot restart this budget.
    pub fn with_roots_until(grant:&'a NetGrant,roots:Vec<Certificate>,limits:Limits,timeout:Duration,deadline:Instant)->Self {
        Self::with_optional_deadline(grant,roots,limits,timeout,Some(deadline))
    }

    fn with_optional_deadline(grant:&'a NetGrant,roots:Vec<Certificate>,limits:Limits,timeout:Duration,deadline:Option<Instant>)->Self {
        Self {
            session: Session::new(
                NetConnector {
                    grant,
                    timeout,
                    deadline,
                    roots,
                },
                limits,
            ),
        }
    }

    pub fn get(&mut self, url: &str) -> core::result::Result<Response, HttpError> {
        let req = Request::new(Method::Get, url)?;
        self.request(&req)
    }

    pub fn request(&mut self, req: &Request) -> core::result::Result<Response, HttpError> {
        self.session.send(req)
    }

    /// Do not follow redirects or normalize Location. The caller must enforce
    /// its own policy before creating any next request.
    pub fn request_once(&mut self, req: &Request) -> core::result::Result<Response,HttpError> {
        self.session.send_once(req)
    }

    pub fn stats(&self) -> SessionStats {
        self.session.stats()
    }

    pub fn idle_connections(&self) -> usize {
        self.session.idle_connections()
    }
}
