//! Checks that can take a while. Each function returns one to run on a thread of its own.

use super::counters::Counters;
use crate::{
    checks::TopApps,
    metrics::{Drive, Health, ServiceState, Used},
};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    net::Ipv4Addr,
    time::{Duration, Instant},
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
        (total > 0).then_some(Drive { name: letter, space: Used { used: total.saturating_sub(free), total } })
    });
    Some(fixed.collect::<Vec<_>>()).filter(|d| !d.is_empty())
}

// ---- Ping ----

const PING_TIMEOUT_MS: u32 = 2000;

/// `None` without a route, `Some(None)` if nothing stands between this PC and the target.
pub fn router_towards(target: Ipv4Addr) -> Option<Option<Ipv4Addr>> {
    const DIRECT: u32 = 3;
    let mut route = MIB_IPFORWARDROW::default();
    if unsafe { GetBestRoute(u32::from_ne_bytes(target.octets()), None, &mut route) } != 0 {
        return None;
    }
    let next = Ipv4Addr::from(route.dwForwardNextHop.to_ne_bytes());
    let direct = unsafe { route.Anonymous1.dwForwardType } == DIRECT || next.is_unspecified();
    Some((!direct).then_some(next))
}

pub struct Icmp(HANDLE);

impl Icmp {
    pub fn open() -> Option<Self> {
        unsafe { IcmpCreateFile() }.ok().map(Self)
    }

    /// Seconds until the reply.
    pub fn ping(&self, address: Ipv4Addr) -> Option<f64> {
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

// Windows closes it with the process; the check only ends when the app's needs change.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_apps_processes_are_added_up() {
        let list =
            [("Idle:0", 900.0), ("a:1", 3.0), ("b:2", 5.0), ("a:3", 4.0), ("Memory Compression:4", 99.0)];
        let processes = list.map(|(n, v)| (n.to_string(), v)).into();
        assert_eq!(top(processes), Some(("a".into(), 7.0)));
        assert_eq!(top(BTreeMap::new()), None);
    }

    #[test]
    fn a_service_that_does_not_exist_is_missing() {
        let found = services(&["NoSuchService5c".into(), "RpcSs".into()]).unwrap();
        assert_eq!(found[0].1, ServiceState::Missing);
        assert_eq!(found[1].1, ServiceState::Running);
    }
}
