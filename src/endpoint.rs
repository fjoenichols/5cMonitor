//! The optional web server that Prometheus reads from. It only ever answers `GET /metrics`.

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
const PATIENCE: Duration = Duration::from_secs(1);
const MAX_REQUEST: usize = 8 * 1024;

/// Serves the latest page until dropped.
pub struct Endpoint {
    address: SocketAddr,
    page: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Endpoint {
    pub fn start(address: SocketAddr, page: String) -> io::Result<Self> {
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
                    Ok(client) => drop(serve(client, &shared)),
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

fn serve(mut client: TcpStream, page: &Mutex<String>) -> io::Result<()> {
    client.set_read_timeout(Some(PATIENCE))?;
    client.set_write_timeout(Some(PATIENCE))?;
    let started = Instant::now();
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = client.read(&mut chunk)?;
        if n == 0 || request.len() + n > MAX_REQUEST || started.elapsed() > PATIENCE {
            return Ok(());
        }
        request.extend(&chunk[..n]);
    }
    let first_line = String::from_utf8_lossy(&request).lines().next().unwrap_or_default().to_owned();
    let page = page.lock().unwrap().clone();
    client.write_all(respond(&first_line, &page).as_bytes())
}

fn respond(first_line: &str, page: &str) -> String {
    let mut parts = first_line.split(' ');
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default().split('?').next().unwrap_or_default();
    let (status, body) = match (method, path) {
        ("GET" | "HEAD", "/metrics") => ("200 OK", page),
        ("GET" | "HEAD", _) => ("404 Not Found", "5cMonitor's metrics are at /metrics\n"),
        _ => ("405 Method Not Allowed\r\nAllow: GET, HEAD", "Only GET is supported\n"),
    };
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; version=0.0.4; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        if method == "HEAD" { "" } else { body }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let e = Endpoint::start(local(), "old 1\n".into()).unwrap();
        e.publish("new 2\n".into());
        let answer = ask(e.address, "GET /metrics HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
        assert!(answer.contains("Content-Length: 6\r\n"));
        assert!(answer.ends_with("\r\n\r\nnew 2\n"));
    }

    #[test]
    fn answers_nothing_else() {
        assert!(respond("GET / HTTP/1.1", "secret").starts_with("HTTP/1.1 404"));
        assert!(respond("POST /metrics HTTP/1.1", "secret").starts_with("HTTP/1.1 405"));
        assert!(respond("", "secret").starts_with("HTTP/1.1 405"));
        assert!(respond("GET /metrics?x=1 HTTP/1.1", "page").ends_with("page"));
        assert!(!respond("HEAD /metrics HTTP/1.1", "page").ends_with("page"));
    }

    #[test]
    fn stopping_frees_the_address_at_once() {
        let first = Endpoint::start(local(), String::new()).unwrap();
        let address = first.address;
        assert!(Endpoint::start(address, String::new()).is_err(), "taken while running");
        drop(first);
        assert!(TcpStream::connect_timeout(&address, Duration::from_millis(300)).is_err());
        drop(Endpoint::start(address, String::new()).unwrap());
    }

    #[test]
    fn a_silent_client_cannot_block_the_others() {
        let e = Endpoint::start(local(), "page\n".into()).unwrap();
        let _silent = TcpStream::connect(e.address).unwrap();
        let started = Instant::now();
        assert!(ask(e.address, "GET /metrics HTTP/1.1\r\n\r\n").ends_with("page\n"));
        assert!(started.elapsed() < PATIENCE * 3);
    }
}
