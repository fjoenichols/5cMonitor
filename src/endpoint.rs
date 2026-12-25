//! The optional web server that Prometheus reads from. It only ever answers `GET /metrics`.

use crate::security::{Password, Security};
use rustls::{ServerConnection, StreamOwned};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// No client may hold up the server, or 5cMonitor closing, for longer than about this.
const PATIENCE: Duration = Duration::from_secs(2);
const MAX_REQUEST: usize = 8 * 1024;

/// Serves the latest page until dropped.
pub struct Endpoint {
    address: SocketAddr,
    page: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Endpoint {
    pub fn start(address: SocketAddr, security: Security, page: String) -> io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        let address = listener.local_addr()?;
        let page = Arc::new(Mutex::new(page));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, stopping) = (page.clone(), stop.clone());
        let thread = std::thread::Builder::new().name("endpoint".into()).spawn(move || {
            for client in listener.incoming() {
                if stopping.load(Ordering::Relaxed) {
                    return;
                }
                match client {
                    // One client at a time is plenty. A failure only concerns that client.
                    Ok(client) => drop(serve(client, &security, &shared)),
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        })?;
        Ok(Self { address, page, stop, thread: Some(thread) })
    }

    pub fn publish(&self, page: String) {
        *self.page.lock().unwrap() = page;
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The server is waiting for a client, so be one.
        let mut wake = self.address;
        if wake.ip().is_unspecified() {
            wake.set_ip(match wake.ip() {
                IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            });
        }
        if TcpStream::connect_timeout(&wake, PATIENCE).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

/// A connection that fails once its time is up, however slowly the client trickles data.
struct Timed {
    client: TcpStream,
    deadline: Instant,
}

impl Timed {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(io::ErrorKind::TimedOut.into()) } else { Ok(Some(left)) }
    }
}

impl Read for Timed {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        self.client.set_read_timeout(self.left()?)?;
        self.client.read(to)
    }
}

impl Write for Timed {
    fn write(&mut self, from: &[u8]) -> io::Result<usize> {
        self.client.set_write_timeout(self.left()?)?;
        self.client.write(from)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.client.flush()
    }
}

fn serve(client: TcpStream, security: &Security, page: &Mutex<String>) -> io::Result<()> {
    let password = security.password.as_ref();
    let mut client = Timed { client, deadline: Instant::now() + PATIENCE };
    let Some(tls) = &security.tls else { return converse(&mut client, password, page) };
    // Nothing can be read before the handshake, which is also where mTLS turns clients away.
    let connection = ServerConnection::new(tls.clone()).map_err(io::Error::other)?;
    let mut client = StreamOwned::new(connection, client);
    converse(&mut client, password, page)?;
    client.conn.send_close_notify();
    client.flush()
}

fn converse(
    client: &mut (impl Read + Write),
    password: Option<&Password>,
    page: &Mutex<String>,
) -> io::Result<()> {
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = client.read(&mut chunk)?;
        if n == 0 || request.len() + n > MAX_REQUEST {
            return Ok(());
        }
        request.extend(&chunk[..n]);
    }
    let answer = respond(&String::from_utf8_lossy(&request), password, page);
    client.write_all(answer.as_bytes())?;
    client.flush()
}

fn respond(request: &str, password: Option<&Password>, page: &Mutex<String>) -> String {
    let mut lines = request.lines();
    let mut parts = lines.next().unwrap_or_default().split(' ');
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default().split('?').next().unwrap_or_default();
    let authorization = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map_or("", |(_, value)| value);
    let (status, body) = match (method, path) {
        _ if password.is_some_and(|p| !p.allows(authorization)) => (
            "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"5cMonitor\", charset=\"UTF-8\"",
            "A user name and password are needed\n".into(),
        ),
        ("GET" | "HEAD", "/metrics") => ("200 OK", page.lock().unwrap().clone()),
        ("GET" | "HEAD", _) => ("404 Not Found", "5cMonitor's metrics are at /metrics\n".into()),
        _ => ("405 Method Not Allowed\r\nAllow: GET, HEAD", "Only GET is supported\n".into()),
    };
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; version=0.0.4; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        if method == "HEAD" { "" } else { &body }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        security::{self, tests::Certificates},
        settings::Settings,
    };
    use base64ct::{Base64, Encoding};
    use rustls::{
        ClientConfig, ClientConnection, RootCertStore,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    };

    fn local() -> SocketAddr {
        (Ipv4Addr::LOCALHOST, 0).into()
    }

    fn ask(address: SocketAddr, request: &str) -> String {
        let mut c = TcpStream::connect(address).unwrap();
        c.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        c.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn serves_the_latest_page() {
        let e = Endpoint::start(local(), Security::default(), "old 1\n".into()).unwrap();
        e.publish("new 2\n".into());
        let answer = ask(e.address, "GET /metrics HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
        assert!(answer.contains("Content-Length: 6\r\n"));
        assert!(answer.ends_with("\r\n\r\nnew 2\n"));
    }

    #[test]
    fn answers_nothing_else() {
        let respond = |request, page: &str| respond(request, None, &Mutex::new(page.into()));
        assert!(respond("GET / HTTP/1.1", "secret").starts_with("HTTP/1.1 404"));
        assert!(respond("POST /metrics HTTP/1.1", "secret").starts_with("HTTP/1.1 405"));
        assert!(respond("", "secret").starts_with("HTTP/1.1 405"));
        assert!(respond("GET /metrics?x=1 HTTP/1.1", "page").ends_with("page"));
        assert!(!respond("HEAD /metrics HTTP/1.1", "page").ends_with("page"));
    }

    #[test]
    fn stopping_frees_the_address_at_once() {
        let first = Endpoint::start(local(), Security::default(), String::new()).unwrap();
        let address = first.address;
        assert!(Endpoint::start(address, Security::default(), String::new()).is_err(), "taken while running");
        drop(first);
        assert!(TcpStream::connect_timeout(&address, Duration::from_millis(300)).is_err());
        drop(Endpoint::start(address, Security::default(), String::new()).unwrap());
    }

    #[test]
    fn a_silent_client_cannot_block_the_others() {
        let e = Endpoint::start(local(), Security::default(), "page\n".into()).unwrap();
        let _silent = TcpStream::connect(e.address).unwrap();
        let started = Instant::now();
        assert!(ask(e.address, "GET /metrics HTTP/1.1\r\n\r\n").ends_with("page\n"));
        assert!(started.elapsed() < PATIENCE * 3);
    }

    const GET: &str = "GET /metrics HTTP/1.1\r\nHost: x\r\n\r\n";

    fn get_as(login: &str) -> String {
        let login = Base64::encode_string(login.as_bytes());
        format!("GET /metrics HTTP/1.1\r\nHost: x\r\nauthorization: Basic {login}\r\n\r\n")
    }

    fn start(settings: &Settings) -> Endpoint {
        Endpoint::start(local(), security::check(settings).unwrap().0, "secret 1\n".into()).unwrap()
    }

    /// Asks over HTTPS, showing the named client certificate.
    fn ask_securely(e: &Endpoint, c: &Certificates, show: Option<&str>, request: &str) -> io::Result<String> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_file(c.path("ca.crt")).unwrap()).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let builder = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        let config = match show {
            None => builder.with_no_client_auth(),
            Some(name) => {
                let chain = vec![CertificateDer::from_pem_file(c.path(&format!("{name}.crt"))).unwrap()];
                let key = PrivateKeyDer::from_pem_file(c.path(&format!("{name}.key"))).unwrap();
                builder.with_client_auth_cert(chain, key).unwrap()
            }
        };
        let connection = ClientConnection::new(Arc::new(config), "localhost".try_into().unwrap()).unwrap();
        let mut client = StreamOwned::new(connection, TcpStream::connect(e.address)?);
        client.write_all(request.as_bytes())?;
        let mut answer = String::new();
        client.read_to_string(&mut answer)?;
        Ok(answer)
    }

    #[test]
    fn a_password_is_needed_once_set() {
        let hash = security::hash("open sesame");
        let e = start(&Settings { endpoint_password_hash: hash, ..Default::default() });
        for request in [GET.to_string(), get_as("prometheus:wrong"), "GET / HTTP/1.1\r\n\r\n".into()] {
            let answer = ask(e.address, &request);
            assert!(answer.starts_with("HTTP/1.1 401 "), "{answer}");
            assert!(answer.contains("\r\nWWW-Authenticate: Basic ") && !answer.contains("secret"));
        }
        assert!(ask(e.address, &get_as("prometheus:open sesame")).ends_with("secret 1\n"));
    }

    #[test]
    fn https_replaces_http() {
        let c = Certificates::new("https");
        let e = start(&c.settings("server", None));
        assert!(ask_securely(&e, &c, None, GET).unwrap().ends_with("secret 1\n"));
        let mut plain = TcpStream::connect(e.address).unwrap();
        plain.write_all(GET.as_bytes()).unwrap();
        let mut answer = Vec::new();
        let _ = plain.read_to_end(&mut answer);
        assert!(!answer.windows(6).any(|w| w == b"secret") && !answer.starts_with(b"HTTP"));
    }

    #[test]
    fn mtls_only_lets_in_clients_of_its_own_ca() {
        let c = Certificates::new("mtls");
        let e = start(&c.settings("server", Some("ca.crt")));
        assert!(ask_securely(&e, &c, Some("client"), GET).unwrap().ends_with("secret 1\n"));
        for refused in [None, Some("stranger"), Some("old-client"), Some("server")] {
            assert!(ask_securely(&e, &c, refused, GET).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn mtls_and_a_password_are_both_needed() {
        let c = Certificates::new("both");
        let hash = security::hash("pw");
        let e = start(&Settings { endpoint_password_hash: hash, ..c.settings("server", Some("ca.crt")) });
        assert!(ask_securely(&e, &c, None, &get_as("prometheus:pw")).is_err());
        assert!(ask_securely(&e, &c, Some("client"), GET).unwrap().starts_with("HTTP/1.1 401 "));
        let answer = ask_securely(&e, &c, Some("client"), &get_as("prometheus:pw")).unwrap();
        assert!(answer.ends_with("secret 1\n"));
    }

    #[test]
    fn a_trickling_client_is_cut_off() {
        let e = Endpoint::start(local(), Security::default(), "page\n".into()).unwrap();
        let mut slow = TcpStream::connect(e.address).unwrap();
        std::thread::spawn(move || {
            while slow.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let started = Instant::now();
        assert!(ask(e.address, GET).ends_with("page\n"));
        assert!(started.elapsed() < PATIENCE * 2);
    }
}
