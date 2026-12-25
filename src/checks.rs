//! Checks that can take a while. Each function returns one to run on a thread of its own.

use crate::{
    counters::Counters,
    metrics::{Backup, Drive, Fault, Health, Ping, ServiceState, Used},
};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::c_void,
    net::{Ipv4Addr, SocketAddr, ToSocketAddrs},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};
use windows::{
    Win32::{
        Foundation::*,
        NetworkManagement::IpHelper::*,
        Networking::WinHttp::*,
        Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives},
        System::{Com::*, EventLog::*, Rpc::*, Services::*, Variant::VARIANT, Wmi::*},
    },
    core::{BSTR, HSTRING, PCWSTR, PWSTR, w},
};

// ---- Drives ----

const DRIVE_FIXED: u32 = 3;

pub fn drives() -> Option<Vec<Drive>> {
    let present = unsafe { GetLogicalDrives() };
    let fixed = (0..26u8).filter(|i| present & (1 << i) != 0).filter_map(|i| {
        let letter = format!("{}:", (b'A' + i) as char);
        let root = HSTRING::from(format!("{letter}\\"));
        let (mut total, mut free) = (0, 0);
        unsafe {
            if GetDriveTypeW(&root) != DRIVE_FIXED {
                return None;
            }
            // Fails for a locked BitLocker drive, which then isn't listed.
            GetDiskFreeSpaceExW(&root, None, Some(&mut total), Some(&mut free)).ok()?;
        }
        (total > 0).then_some(Drive { letter, space: Used { used: total.saturating_sub(free), total } })
    });
    Some(fixed.collect::<Vec<_>>()).filter(|d| !d.is_empty())
}

// ---- Ping ----

const PING_TIMEOUT_MS: u32 = 2000;
const LOSS_PERIOD: Duration = Duration::from_secs(5 * 60);

/// What came of asking the router.
#[derive(Clone, Copy)]
enum Router {
    /// There is no way out of this PC, as when the cable is unplugged.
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
            router: if let Router::Asked(r) = router { r } else { None },
            fault,
            loss: lost as f64 / self.sent.len().max(1) as f64 * 100.0,
        }
    }
}

/// `target` is an IPv4 address or a name.
pub fn ping(target: String) -> impl FnMut() -> Option<Ping> {
    let mut log = PingLog::default();
    // Windows closes it with the process; the check only ends when the app's needs change.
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

/// `None` without a route, `Some(None)` if nothing stands between this PC and the target.
fn router_towards(target: Ipv4Addr) -> Option<Option<Ipv4Addr>> {
    const DIRECT: u32 = 3;
    let mut route = MIB_IPFORWARDROW::default();
    if unsafe { GetBestRoute(u32::from_ne_bytes(target.octets()), None, &mut route) } != 0 {
        return None;
    }
    let next = Ipv4Addr::from(route.dwForwardNextHop.to_ne_bytes());
    let direct = unsafe { route.Anonymous1.dwForwardType } == DIRECT || next.is_unspecified();
    Some((!direct).then_some(next))
}

struct Icmp(HANDLE);

impl Icmp {
    fn open() -> Option<Self> {
        unsafe { IcmpCreateFile() }.ok().map(Self)
    }

    /// Seconds until the reply.
    fn ping(&self, address: Ipv4Addr) -> Option<f64> {
        let data = *b"5cMonitor ping..";
        // Room for the reply, our data, and the 8 bytes Windows asks for on top. u64 keeps it aligned.
        let mut reply = [0u64; 16];
        let started = Instant::now();
        let replies = unsafe {
            IcmpSendEcho(
                self.0,
                u32::from_ne_bytes(address.octets()),
                data.as_ptr() as *const c_void,
                data.len() as u16,
                None,
                reply.as_mut_ptr() as *mut c_void,
                size_of_val(&reply) as u32,
                PING_TIMEOUT_MS,
            )
        };
        let seconds = started.elapsed().as_secs_f64();
        // A router may reply just to say the target is unreachable.
        let status = unsafe { (*(reply.as_ptr() as *const ICMP_ECHO_REPLY)).Status };
        (replies > 0 && status == 0).then_some(seconds)
    }
}

impl Drop for Icmp {
    fn drop(&mut self) {
        let _ = unsafe { IcmpCloseHandle(self.0) };
    }
}

// ---- Drive health ----

/// Windows' own verdict, which it bases on SMART data. A normal user may read it.
pub fn health() -> impl FnMut() -> Option<Vec<Health>> {
    // For this thread, which ends with the check.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    || unsafe {
        const HEALTHY: i32 = 0;
        const UNKNOWN: i32 = 5;
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let none = BSTR::new();
        let place = BSTR::from(r"root\Microsoft\Windows\Storage");
        let storage = locator.ConnectServer(&place, &none, &none, &none, 0, &none, None).ok()?;
        CoSetProxyBlanket(
            &storage,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .ok()?;
        let query = "SELECT DeviceId, FriendlyName, HealthStatus FROM MSFT_PhysicalDisk";
        let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
        let rows = storage.ExecQuery(&"WQL".into(), &query.into(), flags, None).ok()?;
        let mut found = vec![];
        loop {
            let (mut row, mut count) = ([None], 0);
            rows.Next(30_000, &mut row, &mut count).ok().ok()?;
            let [Some(row)] = row else { break };
            let get = |name: PCWSTR| {
                let mut value = VARIANT::default();
                row.Get(name, 0, &mut value, None, None).ok()?;
                Some(value)
            };
            let text = |name| Some(BSTR::try_from(&get(name)?).ok()?.to_string().trim().to_string());
            let status = i32::try_from(&get(w!("HealthStatus"))?).ok()?;
            // Some USB drives don't say.
            if status != UNKNOWN {
                let (id, model) = (text(w!("DeviceId"))?, text(w!("FriendlyName"))?);
                found.push(Health { id, model, healthy: status == HEALTHY });
            }
        }
        Some(found)
    }
}

// ---- Unexpected shutdowns ----

/// Windows logs event 41 when it starts after stopping without a shutdown.
pub fn crashes() -> Option<u32> {
    struct Events(EVT_HANDLE);
    impl Drop for Events {
        fn drop(&mut self) {
            let _ = unsafe { EvtClose(self.0) };
        }
    }
    let query = w!("*[System[Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41 \
         and TimeCreated[timediff(@SystemTime) <= 604800000]]]");
    unsafe {
        let events = Events(EvtQuery(None, w!("System"), query, EvtQueryChannelPath.0).ok()?);
        let mut total = 0;
        loop {
            let (mut batch, mut count) = ([0isize; 16], 0);
            if let Err(e) = EvtNext(events.0, &mut batch, 10_000, 0, &mut count) {
                return (e.code() == ERROR_NO_MORE_ITEMS.to_hresult()).then_some(total);
            }
            total += count;
            for event in &batch[..count as usize] {
                let _ = EvtClose(EVT_HANDLE(*event));
            }
        }
    }
}

// ---- The busiest apps ----

#[derive(Clone)]
pub struct TopApps {
    pub cpu: Option<(String, f64)>,
    pub ram: Option<(String, f64)>,
}

pub fn top_apps() -> impl FnMut() -> Option<TopApps> {
    let counters = Counters::new();
    let add = |path| counters.as_ref().and_then(|c| c.add(path));
    let cpu = add(w!(r"\Process V2(*)\% Processor Time"));
    let ram = add(w!(r"\Process V2(*)\Working Set - Private"));
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    if let Some(c) = &counters {
        c.collect();
        // So that the first load covers a moment, rather than nothing.
        std::thread::sleep(Duration::from_secs(1));
    }
    move || {
        counters.as_ref().filter(|c| c.collect())?;
        Some(TopApps {
            cpu: top(cpu.as_ref()?.each()?).map(|(app, load)| (app, (load / cores).clamp(0.0, 100.0))),
            ram: top(ram.as_ref()?.each()?),
        })
    }
}

/// Adds up each app's processes. Windows names them like "chrome:3560".
fn top(processes: BTreeMap<String, f64>) -> Option<(String, f64)> {
    let mut apps = BTreeMap::<String, f64>::new();
    for (process, amount) in processes {
        let app = process.rsplit_once(':').map_or(process.as_str(), |(app, _)| app);
        if !matches!(app, "Idle" | "Memory Compression") {
            *apps.entry(app.into()).or_default() += amount;
        }
    }
    apps.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))
}

// ---- Services ----

pub fn services(names: &[String]) -> Option<Vec<(String, ServiceState)>> {
    struct Handle(SC_HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            let _ = unsafe { CloseServiceHandle(self.0) };
        }
    }
    let state = |manager: &Handle, name: &str| unsafe {
        let service = match OpenServiceW(manager.0, &HSTRING::from(name), SERVICE_QUERY_STATUS) {
            Ok(s) => Handle(s),
            Err(e) => {
                let codes = [ERROR_SERVICE_DOES_NOT_EXIST.to_hresult(), ERROR_INVALID_NAME.to_hresult()];
                return codes.contains(&e.code()).then_some(ServiceState::Missing);
            }
        };
        let mut status = SERVICE_STATUS::default();
        QueryServiceStatus(service.0, &mut status).ok()?;
        let up = [SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_CONTINUE_PENDING];
        let running = up.contains(&status.dwCurrentState);
        Some(if running { ServiceState::Running } else { ServiceState::Stopped })
    };
    let manager = Handle(unsafe { OpenSCManagerW(None, None, SC_MANAGER_CONNECT) }.ok()?);
    names.iter().map(|name| Some((name.clone(), state(&manager, name)?))).collect()
}

// ---- A web address ----

const WEB_TIMEOUT: Duration = Duration::from_secs(5);

/// Seconds until `url` answers. `Some(None)` if it doesn't, or answers with an error.
/// `None` if `url` isn't a web address.
pub fn web(url: &str) -> Option<Option<f64>> {
    struct Handle(*mut c_void);
    impl Handle {
        fn new(h: *mut c_void) -> Option<Self> {
            (!h.is_null()).then_some(Self(h))
        }
    }
    impl Drop for Handle {
        fn drop(&mut self) {
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }

    let wide: Vec<u16> = url.trim().encode_utf16().collect();
    if wide.is_empty() {
        // Windows would take a length of 0 to mean "until the terminator", and there is none.
        return None;
    }
    // A length without a buffer asks for pointers into `wide`.
    let mut parts = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        dwHostNameLength: u32::MAX,
        dwUrlPathLength: u32::MAX,
        dwExtraInfoLength: u32::MAX,
        ..Default::default()
    };
    unsafe { WinHttpCrackUrl(&wide, 0, &mut parts) }.ok()?;
    let text = |start: PWSTR, length: u32| {
        if start.is_null() || length == 0 {
            return HSTRING::new();
        }
        HSTRING::from_wide(unsafe { std::slice::from_raw_parts(start.0, length as usize) })
    };
    let host = text(parts.lpszHostName, parts.dwHostNameLength);
    // The query string follows the path.
    let path = text(parts.lpszUrlPath, parts.dwUrlPathLength + parts.dwExtraInfoLength);

    let ask = || unsafe {
        let agent = w!("5cMonitor");
        let proxy = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
        let session = Handle::new(WinHttpOpen(agent, proxy, None, None, 0))?;
        let ms = WEB_TIMEOUT.as_millis() as i32;
        WinHttpSetTimeouts(session.0, ms, ms, ms, ms).ok()?;
        let connection = Handle::new(WinHttpConnect(session.0, &host, parts.nPort, 0))?;
        let secure = parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let types = std::ptr::null();
        let request =
            Handle::new(WinHttpOpenRequest(connection.0, w!("GET"), &path, None, None, types, flags))?;
        let started = Instant::now();
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
        let taken = started.elapsed();
        let (mut status, mut size) = (0u32, 4);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some(&raw mut status as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
        .ok()?;
        // Windows applies the timeout to each stage, not to the whole request.
        (status < 400 && taken < WEB_TIMEOUT).then_some(taken.as_secs_f64())
    };
    Some(ask())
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
    fn an_apps_processes_are_added_up() {
        let list =
            [("Idle:0", 900.0), ("a:1", 3.0), ("b:2", 5.0), ("a:3", 4.0), ("Memory Compression:4", 99.0)];
        let processes = list.map(|(n, v)| (n.to_string(), v)).into();
        assert_eq!(top(processes), Some(("a".into(), 7.0)));
        assert_eq!(top(BTreeMap::new()), None);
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
        assert!(matches!(web(&url), Some(Some(s)) if s < 5.0));
        assert_eq!(web(&url), Some(None), "an error page is down");
        assert_eq!(web(&url), Some(None), "nothing is listening now");
        assert_eq!(web("localhost"), None);
        assert_eq!(web(""), None);
    }

    #[test]
    fn a_service_that_does_not_exist_is_missing() {
        let found = services(&["NoSuchService5c".into(), "RpcSs".into()]).unwrap();
        assert_eq!(found[0].1, ServiceState::Missing);
        assert_eq!(found[1].1, ServiceState::Running);
    }
}
