//! Checks that can take a while and work alike everywhere. `platform` has the others.

use crate::{
    metrics::{Backup, Fault, Ping},
    platform::{Icmp, router_towards},
};
use std::{
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddr, ToSocketAddrs},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone)]
pub struct TopApps {
    pub cpu: Option<(String, f64)>,
    pub ram: Option<(String, f64)>,
}

// ---- Ping ----

const LOSS_PERIOD: Duration = Duration::from_secs(5 * 60);

/// What came of asking the router.
#[derive(Clone, Copy)]
enum Router {
    /// There is no way out of this computer, as when the cable is unplugged.
    NoRoute,
    /// The route has no router to ask, as with some VPNs.
    Direct,
    Asked(Option<f64>),
}

#[derive(Default)]
struct PingLog {
    /// When each ping to the internet was sent, and whether it was answered.
    sent: VecDeque<(Instant, bool)>,
    /// The internet works but the router ignores pings, so its silence means nothing.
    router_is_mute: bool,
}

impl PingLog {
    /// `internet` holds each attempt, in order. The last one decides whether it is reachable.
    fn record(&mut self, internet: &[Option<f64>], router: Router, now: Instant) -> Ping {
        self.sent.extend(internet.iter().map(|reply| (now, reply.is_some())));
        while self.sent.front().is_some_and(|(at, _)| now.duration_since(*at) > LOSS_PERIOD) {
            self.sent.pop_front();
        }
        let reply = internet.last().copied().flatten();
        match router {
            Router::Asked(Some(_)) => self.router_is_mute = false,
            Router::Asked(None) if reply.is_some() => self.router_is_mute = true,
            _ => {}
        }
        let fault = match router {
            _ if reply.is_some() => None,
            Router::NoRoute => Some(Fault::Router),
            Router::Asked(None) if !self.router_is_mute => Some(Fault::Router),
            _ => Some(Fault::Internet),
        };
        let lost = self.sent.iter().filter(|(_, answered)| !answered).count();
        Ping {
            internet: reply,
            router: match router {
                Router::NoRoute => Some(None),
                Router::Direct => None,
                Router::Asked(reply) => Some(reply),
            },
            fault,
            loss: lost as f64 / self.sent.len().max(1) as f64 * 100.0,
        }
    }
}

/// `target` is an IPv4 address or a name.
pub fn ping(target: String) -> impl FnMut() -> Option<Ping> {
    let mut log = PingLog::default();
    let icmp = Icmp::open();
    move || {
        let icmp = icmp.as_ref()?;
        let address = resolve(&target);
        let ask = || icmp.ping(address?);
        let mut attempts = vec![ask()];
        if attempts[0].is_none() {
            // One lost packet is normal, and shouldn't read as an outage.
            attempts.push(ask());
        }
        let router = match router_towards(address.unwrap_or(Ipv4Addr::new(1, 1, 1, 1))) {
            None => Router::NoRoute,
            Some(None) => Router::Direct,
            Some(Some(router)) => Router::Asked(icmp.ping(router)),
        };
        Some(log.record(&attempts, router, Instant::now()))
    }
}

fn resolve(target: &str) -> Option<Ipv4Addr> {
    target.parse().ok().or_else(|| {
        (target, 0).to_socket_addrs().ok()?.find_map(|a| match a {
            SocketAddr::V4(a) => Some(*a.ip()),
            SocketAddr::V6(_) => None,
        })
    })
}

// ---- Backups ----

pub fn backup(folder: &Path) -> Backup {
    newest(folder).map_or(Backup::NotFound, Backup::Newest)
}

/// When the newest file in `folder`, or in any folder inside it, last changed.
fn newest(folder: &Path) -> Option<SystemTime> {
    let mut newest = None;
    let mut folders: Vec<PathBuf> = vec![folder.into()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            // Links aren't followed, since they can lead in circles.
            match entry.file_type() {
                Ok(t) if t.is_dir() => folders.push(entry.path()),
                Ok(t) if t.is_file() => newest = newest.max(entry.metadata().and_then(|m| m.modified()).ok()),
                _ => {}
            }
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform;
    use std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
    };

    #[test]
    fn a_failed_ping_names_what_is_unreachable() {
        let now = Instant::now();
        let fault = |log: &mut PingLog, internet, router| log.record(&[internet], router, now).fault;
        let mut log = PingLog::default();
        assert_eq!(fault(&mut log, Some(0.03), Router::Asked(Some(0.001))), None);
        assert_eq!(fault(&mut log, None, Router::Asked(Some(0.001))), Some(Fault::Internet));
        assert_eq!(fault(&mut log, None, Router::Asked(None)), Some(Fault::Router));
        assert_eq!(fault(&mut log, None, Router::NoRoute), Some(Fault::Router));
        assert_eq!(fault(&mut log, None, Router::Direct), Some(Fault::Internet));
        // A router that never answers pings isn't blamed.
        assert_eq!(fault(&mut log, Some(0.03), Router::Asked(None)), None);
        assert_eq!(fault(&mut log, None, Router::Asked(None)), Some(Fault::Internet));
    }

    #[test]
    fn only_a_router_that_could_be_asked_is_reported() {
        let mut log = PingLog::default();
        let mut router = |router| log.record(&[Some(0.03)], router, Instant::now()).router;
        assert_eq!(router(Router::Direct), None);
        assert_eq!(router(Router::NoRoute), Some(None));
        assert_eq!(router(Router::Asked(None)), Some(None));
        assert_eq!(router(Router::Asked(Some(0.001))), Some(Some(0.001)));
    }

    #[test]
    fn loss_covers_five_minutes_and_a_retry_hides_one_lost_ping() {
        let start = Instant::now();
        let mut log = PingLog::default();
        let p = log.record(&[None, Some(0.02)], Router::Direct, start);
        assert_eq!((p.internet, p.fault, p.loss), (Some(0.02), None, 50.0));
        let p = log.record(&[Some(0.02), Some(0.02)], Router::Direct, start + Duration::from_secs(200));
        assert_eq!(p.loss, 25.0);
        let p = log.record(&[Some(0.02)], Router::Direct, start + Duration::from_secs(301));
        assert_eq!(p.loss, 0.0);
    }

    #[test]
    fn finds_the_newest_file_in_any_subfolder() {
        let folder = std::env::temp_dir().join(format!("5cMonitor-test-{}", std::process::id()));
        assert_eq!(backup(&folder), Backup::NotFound);
        fs::create_dir_all(folder.join("deep/er")).unwrap();
        assert_eq!(backup(&folder), Backup::NotFound, "folders alone aren't backups");
        let at = |days: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(days * 86_400);
        for (name, days) in [("old.zip", 10_000), ("deep/er/new.zip", 10_002), ("deep/mid.zip", 10_001)] {
            fs::File::create(folder.join(name)).unwrap().set_modified(at(days)).unwrap();
        }
        let found = backup(&folder);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, Backup::Newest(at(10_002)));
    }

    #[test]
    fn a_web_address_is_up_unless_it_fails() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/health?x=1", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for status in ["200 OK", "500 Oops"] {
                let mut client = server.accept().unwrap().0;
                let mut request = [0; 1024];
                let n = client.read(&mut request).unwrap();
                assert!(request[..n].starts_with(b"GET /health?x=1 HTTP/1.1\r\n"));
                write!(client, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .unwrap();
            }
        });
        assert!(matches!(platform::web(&url), Some(Some(s)) if s < 5.0));
        assert_eq!(platform::web(&url), Some(None), "an error page is down");
        assert_eq!(platform::web(&url), Some(None), "nothing is listening now");
        assert_eq!(platform::web("localhost"), None);
        assert_eq!(platform::web(""), None);
    }
}
