//! Checks that can take a while. Each function returns one to run on a thread of its own.

use super::registry::{Dictionary, text};
use crate::{
    checks::TopApps,
    metrics::{Drive, Health, ServiceState, Used},
};
use block2::RcBlock;
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_foundation::*;
use std::{
    collections::HashMap,
    ffi::{CStr, c_void},
    net::Ipv4Addr,
    process::Command,
    sync::mpsc::channel,
    time::{Duration, Instant, SystemTime},
};

// ---- Drives ----

/// The drives built into this Mac, with the free space Finder shows.
pub fn drives() -> Option<Vec<Drive>> {
    autoreleasepool(|_| {
        let keys = unsafe {
            [
                NSURLVolumeNameKey,
                NSURLVolumeIsInternalKey,
                NSURLVolumeIsRemovableKey,
                NSURLVolumeTotalCapacityKey,
                NSURLVolumeAvailableCapacityKey,
                NSURLVolumeAvailableCapacityForImportantUsageKey,
            ]
        };
        let volumes = NSFileManager::defaultManager()
            .mountedVolumeURLsIncludingResourceValuesForKeys_options(
                Some(&NSArray::from_slice(&keys)),
                NSVolumeEnumerationOptions::SkipHiddenVolumes,
            )?;
        let drive = |volume: Retained<NSURL>| {
            let values = volume.resourceValuesForKeys_error(&NSArray::from_slice(&keys)).ok()?;
            let number = |key| Some(values.objectForKey(key)?.downcast_ref::<NSNumber>()?.as_u64());
            let [name, internal, removable, total, free, free_for_user] = keys;
            if number(internal) != Some(1) || number(removable) == Some(1) {
                return None;
            }
            // Counts what macOS would clear out when needed. Only some file systems know it.
            let free = number(free_for_user).filter(|n| *n > 0).or(number(free))?;
            let total = number(total).filter(|n| *n > 0)?;
            let name = text(&*values.objectForKey(name)?)?;
            Some(Drive { name, space: Used { used: total.saturating_sub(free), total } })
        };
        Some(volumes.iter().filter_map(drive).collect::<Vec<_>>()).filter(|d| !d.is_empty())
    })
}

// ---- Ping ----

const PING_TIMEOUT: Duration = Duration::from_secs(2);

/// Closes the socket when dropped.
struct Socket(i32);

impl Socket {
    fn open(family: i32, kind: i32, protocol: i32) -> Option<Self> {
        let s = Some(unsafe { libc::socket(family, kind, protocol) }).filter(|s| *s >= 0).map(Self)?;
        unsafe { libc::fcntl(s.0, libc::F_SETFD, libc::FD_CLOEXEC) };
        Some(s)
    }

    /// `None` once nothing arrived for `most`.
    fn receive(&self, to: &mut [u8], most: Duration) -> Option<usize> {
        let ms = most.as_millis().max(1) as i32;
        let mut wait = libc::pollfd { fd: self.0, events: libc::POLLIN, revents: 0 };
        unsafe {
            if libc::poll(&mut wait, 1, ms) != 1 {
                return None;
            }
            usize::try_from(libc::recv(self.0, to.as_mut_ptr() as *mut c_void, to.len(), 0)).ok()
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}

fn internet_address(a: Ipv4Addr) -> libc::sockaddr_in {
    let mut s: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    s.sin_len = size_of::<libc::sockaddr_in>() as u8;
    s.sin_family = libc::AF_INET as u8;
    s.sin_addr.s_addr = u32::from_ne_bytes(a.octets());
    s
}

/// macOS lets anyone send pings, as long as it writes the rest of the packet itself.
pub struct Icmp {
    sent: std::cell::Cell<u16>,
}

impl Icmp {
    pub fn open() -> Option<Self> {
        Some(Self { sent: std::cell::Cell::new(0) })
    }

    /// Seconds until the reply.
    pub fn ping(&self, address: Ipv4Addr) -> Option<f64> {
        // A new socket each time, so that a late reply to the last ping can't be taken for this one.
        let socket = Socket::open(libc::AF_INET, libc::SOCK_DGRAM, libc::IPPROTO_ICMP)?;
        let sequence = self.sent.get().wrapping_add(1);
        self.sent.set(sequence);
        let request = echo_request(std::process::id() as u16, sequence);
        let to = internet_address(address);
        let started = Instant::now();
        unsafe {
            let size = size_of_val(&to) as u32;
            // Once connected, only this address is heard.
            if libc::connect(socket.0, &raw const to as *const libc::sockaddr, size) != 0
                || libc::send(socket.0, request.as_ptr() as *const c_void, request.len(), 0) < 0
            {
                return None;
            }
        }
        let mut packet = [0; 256];
        loop {
            let left = PING_TIMEOUT.checked_sub(started.elapsed())?;
            let size = socket.receive(&mut packet, left)?;
            if is_reply(&packet[..size], &request) {
                return Some(started.elapsed().as_secs_f64());
            }
        }
    }
}

fn echo_request(id: u16, sequence: u16) -> [u8; 24] {
    let mut p = [0; 24];
    p[0] = 8; // Echo request.
    p[4..6].copy_from_slice(&id.to_be_bytes());
    p[6..8].copy_from_slice(&sequence.to_be_bytes());
    p[8..].copy_from_slice(b"5cMonitor ping..");
    let sum: u32 = p.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]]) as u32).sum();
    let sum = (sum & 0xFFFF) + (sum >> 16);
    p[2..4].copy_from_slice(&(!((sum + (sum >> 16)) as u16)).to_be_bytes());
    p
}

/// `packet` starts with its IP header.
fn is_reply(packet: &[u8], request: &[u8; 24]) -> bool {
    let header = packet.first().map_or(0, |b| (b & 0xF) as usize * 4);
    packet.get(header..).is_some_and(|p| p.len() >= 24 && p[0] == 0 && p[4..24] == request[4..24])
}

/// `None` without a route, `Some(None)` if nothing stands between this Mac and the target.
pub fn router_towards(target: Ipv4Addr) -> Option<Option<Ipv4Addr>> {
    const HEADER: usize = size_of::<libc::rt_msghdr>();
    const ADDRESS: usize = size_of::<libc::sockaddr_in>();
    let socket = Socket::open(libc::PF_ROUTE, libc::SOCK_RAW, libc::AF_INET)?;
    let mut request = [0u8; HEADER + ADDRESS];
    let me = std::process::id() as i32;
    unsafe {
        let mut header: libc::rt_msghdr = std::mem::zeroed();
        header.rtm_msglen = request.len() as u16;
        header.rtm_version = libc::RTM_VERSION as u8;
        header.rtm_type = libc::RTM_GET as u8;
        header.rtm_addrs = libc::RTA_DST;
        header.rtm_pid = me;
        header.rtm_seq = 1;
        std::ptr::write_unaligned(request.as_mut_ptr() as *mut libc::rt_msghdr, header);
        std::ptr::write_unaligned(request[HEADER..].as_mut_ptr() as *mut _, internet_address(target));
        // Fails if there is no route.
        if libc::send(socket.0, request.as_ptr() as *const c_void, request.len(), 0) < 0 {
            return None;
        }
    }
    let started = Instant::now();
    let mut answer = [0u8; 1024];
    loop {
        // Other changes to the routes are announced here too.
        let left = Duration::from_secs(1).checked_sub(started.elapsed())?;
        let size = socket.receive(&mut answer, left)?;
        if size < HEADER {
            continue;
        }
        let header = unsafe { std::ptr::read_unaligned(answer.as_ptr() as *const libc::rt_msghdr) };
        if header.rtm_type as i32 == libc::RTM_GET && header.rtm_pid == me && header.rtm_seq == 1 {
            if header.rtm_errno != 0 || header.rtm_flags & libc::RTF_UP == 0 {
                return None;
            }
            let through_router = header.rtm_flags & libc::RTF_GATEWAY != 0;
            return Some(through_router.then(|| gateway(header.rtm_addrs, &answer[HEADER..size])).flatten());
        }
    }
}

/// Picks the router out of the addresses after a route's header.
fn gateway(present: i32, mut addresses: &[u8]) -> Option<Ipv4Addr> {
    for kind in [libc::RTA_DST, libc::RTA_GATEWAY] {
        if present & kind == 0 {
            continue;
        }
        let length = *addresses.first()? as usize;
        if kind == libc::RTA_GATEWAY {
            let internet = *addresses.get(1)? as i32 == libc::AF_INET;
            let octets: [u8; 4] = addresses.get(4..8)?.try_into().ok()?;
            return internet.then_some(Ipv4Addr::from(octets));
        }
        // Each takes up a multiple of 4 bytes, and at least 4.
        addresses = addresses.get(length.max(1).next_multiple_of(4)..)?;
    }
    None
}

// ---- Drive health ----

/// The SMART verdict that Disk Utility shows.
pub fn health() -> impl FnMut() -> Option<Vec<Health>> {
    || {
        autoreleasepool(|_| {
            let disks = diskutil(&["list", "-plist", "physical"])?.get("WholeDisks")?;
            let disks = disks.downcast::<NSArray>().ok()?;
            let check = |disk: Retained<AnyObject>| {
                let id = text(&disk)?;
                let info = diskutil(&["info", "-plist", &id])?;
                let healthy = match info.text("SMARTStatus")?.as_str() {
                    "Verified" => true,
                    // Most USB drives don't say.
                    "Not Supported" => return None,
                    _ => false,
                };
                Some(Health { model: info.text("MediaName").unwrap_or(id.clone()), id, healthy })
            };
            Some(disks.iter().filter_map(check).collect())
        })
    }
}

fn diskutil(arguments: &[&str]) -> Option<Dictionary> {
    let output = Command::new("/usr/sbin/diskutil").args(arguments).output().ok()?;
    let list = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &NSData::with_bytes(&output.stdout),
            NSPropertyListMutabilityOptions::Immutable,
            std::ptr::null_mut(),
        )
    };
    Dictionary::new(list.ok()?)
}

// ---- Unexpected shutdowns ----

unsafe extern "C" {
    fn setutxent_wtmp(newest_first: i32);
    fn getutxent_wtmp() -> *mut libc::utmpx;
    fn endutxent_wtmp();
}

/// macOS logs each start and each proper shutdown. `last` shows the same log.
pub fn crashes() -> Option<u32> {
    let mut log = vec![];
    unsafe {
        setutxent_wtmp(0);
        while let Some(entry) = getutxent_wtmp().as_ref() {
            let at = entry.ut_tv.tv_sec as u64;
            match entry.ut_type {
                libc::BOOT_TIME => log.push((at, true)),
                libc::SHUTDOWN_TIME => log.push((at, false)),
                _ => {}
            }
        }
        endutxent_wtmp();
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    // This Mac did start, so an empty log says nothing.
    (!log.is_empty()).then(|| unexpected(log, now))
}

/// Starts in the last 7 days that no shutdown came before. `log` holds when each start (true) or
/// shutdown happened, newest or oldest first.
fn unexpected(mut log: Vec<(u64, bool)>, now: u64) -> u32 {
    log.sort();
    let crash = |pair: &&[(u64, bool)]| pair[0].1 && pair[1].1 && pair[1].0 + 7 * 86_400 >= now;
    log.windows(2).filter(crash).count() as u32
}

// ---- The busiest apps ----

/// macOS only tells about the user's own processes, which are the ones their apps run in.
pub fn top_apps() -> impl FnMut() -> Option<TopApps> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let mut before = (Instant::now(), processes());
    // So that the first load covers a moment, rather than nothing.
    std::thread::sleep(Duration::from_secs(1));
    move || {
        let now = (Instant::now(), processes());
        let (then, old) = std::mem::replace(&mut before, now);
        let (at, new) = &before;
        let elapsed = at.duration_since(then).as_secs_f64();
        let (mut cpu, mut ram) = (HashMap::<&str, f64>::new(), HashMap::<&str, f64>::new());
        for (id, p) in new {
            // A process that just started used all of its time since then.
            let used = p.cpu_seconds - old.get(id).map_or(0.0, |o| o.cpu_seconds);
            *cpu.entry(&p.app).or_default() += used.max(0.0);
            *ram.entry(&p.app).or_default() += p.memory;
        }
        let top = |all: HashMap<&str, f64>| {
            all.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|(app, amount)| (app.to_string(), amount))
        };
        let load = |seconds: f64| (seconds / elapsed / cores * 100.0).clamp(0.0, 100.0);
        Some(TopApps { cpu: top(cpu).map(|(app, s)| (app, load(s))), ram: top(ram) })
    }
}

struct Process {
    app: String,
    cpu_seconds: f64,
    memory: f64,
}

/// By process id and start time, because ids are used again.
fn processes() -> HashMap<(i32, u64), Process> {
    let mut ids = vec![0i32; 8192];
    let room = size_of_val(&ids[..]) as i32;
    let count = unsafe { libc::proc_listallpids(ids.as_mut_ptr() as *mut c_void, room) };
    ids.truncate(count.max(0) as usize);
    let mut clock = Timebase { numerator: 1, denominator: 1 };
    unsafe { mach_timebase_info(&mut clock) };
    let seconds = |ticks: u64| ticks as f64 * clock.numerator as f64 / clock.denominator as f64 / 1e9;
    let read = |id: i32| unsafe {
        let mut usage: libc::rusage_info_v4 = std::mem::zeroed();
        let to = &raw mut usage as *mut libc::rusage_info_t;
        if libc::proc_pid_rusage(id, libc::RUSAGE_INFO_V4, to) != 0 {
            return None;
        }
        let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        libc::proc_pidpath(id, path.as_mut_ptr() as *mut c_void, path.len() as u32);
        let path = CStr::from_bytes_until_nul(&path).ok()?.to_string_lossy();
        let cpu_seconds = seconds(usage.ri_user_time + usage.ri_system_time);
        let app = Some(app_name(&path)).filter(|a| !a.is_empty())?.to_string();
        Some((
            (id, usage.ri_proc_start_abstime),
            Process { app, cpu_seconds, memory: usage.ri_phys_footprint as f64 },
        ))
    };
    ids.into_iter().filter_map(read).collect()
}

/// Nanoseconds in each tick of the CPU's clock.
#[repr(C)]
struct Timebase {
    numerator: u32,
    denominator: u32,
}

unsafe extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> i32;
}

/// The app that a program is part of, so that an app's helpers count towards it.
fn app_name(path: &str) -> &str {
    let app = path.split('/').find_map(|part| part.strip_suffix(".app"));
    if let Some(app) = app {
        return app;
    }
    let program = path.rsplit('/').next().unwrap_or(path);
    // Apple names some helpers like web addresses, and only the end says what they are.
    if program.starts_with("com.") { program.rsplit('.').next().unwrap_or(program) } else { program }
}

// ---- Services ----

/// Looks for each label among the user's agents, then the system's daemons.
pub fn services(names: &[String]) -> Option<Vec<(String, ServiceState)>> {
    let user = unsafe { libc::getuid() };
    let state = |name: &str| {
        for domain in [format!("gui/{user}"), format!("user/{user}"), "system".into()] {
            let target = format!("{domain}/{name}");
            let output = Command::new("/bin/launchctl").args(["print", &target]).output().ok()?;
            if output.status.success() {
                return Some(launchd_state(&String::from_utf8_lossy(&output.stdout)));
            }
        }
        Some(ServiceState::Missing)
    };
    names.iter().map(|name| Some((name.clone(), state(name)?))).collect()
}

fn launchd_state(description: &str) -> ServiceState {
    let state = description.lines().find_map(|l| l.trim().strip_prefix("state = "));
    if state == Some("running") { ServiceState::Running } else { ServiceState::Stopped }
}

// ---- A web address ----

const WEB_TIMEOUT: Duration = Duration::from_secs(5);

/// Seconds until `url` answers. `Some(None)` if it doesn't, or answers with an error.
/// `None` if `url` isn't a web address.
pub fn web(url: &str) -> Option<Option<f64>> {
    autoreleasepool(|_| {
        let url = NSURL::URLWithString(&NSString::from_str(url.trim()))?;
        let scheme = url.scheme()?.to_string().to_ascii_lowercase();
        if !matches!(scheme.as_str(), "http" | "https") || url.host()?.is_empty() {
            return None;
        }
        let request = NSMutableURLRequest::requestWithURL_cachePolicy_timeoutInterval(
            &url,
            NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData,
            WEB_TIMEOUT.as_secs_f64(),
        );
        let agent = (NSString::from_str("5cMonitor"), NSString::from_str("User-Agent"));
        request.setValue_forHTTPHeaderField(Some(&agent.0), &agent.1);
        let (answer, answered) = channel();
        let done = RcBlock::new(move |_: *mut NSData, response: *mut NSURLResponse, _: *mut NSError| {
            let response = unsafe { response.as_ref() }.and_then(|r| r.downcast_ref::<NSHTTPURLResponse>());
            let _ = answer.send(response.map(|r| r.statusCode()));
        });
        let settings = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        let session = NSURLSession::sessionWithConfiguration(&settings);
        let started = Instant::now();
        let task = unsafe { session.dataTaskWithRequest_completionHandler(&request, &done) };
        task.resume();
        let status = answered.recv_timeout(WEB_TIMEOUT).ok().flatten();
        let taken = started.elapsed().as_secs_f64();
        // Otherwise the session, and a download that never ends, would outlive this check.
        session.invalidateAndCancel();
        Some(status.filter(|s| *s < 400).map(|_| taken))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_mac_answers_its_own_pings() {
        let icmp = Icmp::open().unwrap();
        for _ in 0..3 {
            assert!(icmp.ping(Ipv4Addr::LOCALHOST).is_some_and(|s| s < 1.0));
        }
        assert_eq!(router_towards(Ipv4Addr::LOCALHOST), Some(None));
    }

    #[test]
    fn only_the_reply_to_this_ping_counts() {
        let request = echo_request(7, 9);
        let sum: u32 = request.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]]) as u32).sum();
        assert_eq!((sum & 0xFFFF) + (sum >> 16), 0xFFFF, "checksum");
        let reply = |icmp: &[u8; 24]| [&[0x45][..], &[0; 19], &[0], &icmp[1..]].concat();
        assert!(is_reply(&reply(&request), &request));
        assert!(!is_reply(&reply(&echo_request(7, 8)), &request));
        assert!(!is_reply(&[&[0x45][..], &[0; 19], &request].concat(), &request), "our own request");
        assert!(!is_reply(&[], &request) && !is_reply(&[0x45; 30], &request));
    }

    #[test]
    fn the_router_follows_the_destination() {
        let target = [16, 2, 0, 0, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        let router = [16, 2, 0, 0, 192, 168, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        let both = libc::RTA_DST | libc::RTA_GATEWAY;
        let expected = Some(Ipv4Addr::new(192, 168, 1, 1));
        assert_eq!(gateway(both, &[target, router].concat()), expected);
        assert_eq!(gateway(both, &[&[0; 4][..], &router].concat()), expected, "the default route");
        let link = [20, 18, 0, 0, 1, 1, 1, 1];
        assert_eq!(gateway(both, &[&target[..], &link].concat()), None, "straight onto a link");
        assert_eq!(gateway(both, &target), None);
    }

    #[test]
    fn a_start_without_a_shutdown_before_it_is_unexpected() {
        const DAY: u64 = 86_400;
        let now = 100 * DAY;
        let (start, stop) = (true, false);
        assert_eq!(unexpected(vec![(99 * DAY, start)], now), 0, "the log starts here");
        assert_eq!(unexpected(vec![(98 * DAY, start), (99 * DAY, stop), (99 * DAY + 60, start)], now), 0);
        assert_eq!(unexpected(vec![(99 * DAY, start), (98 * DAY, start)], now), 1);
        assert_eq!(unexpected(vec![(80 * DAY, start), (81 * DAY, start)], now), 0, "too long ago");
    }

    #[test]
    fn helpers_count_towards_their_app() {
        let helper =
            "/Applications/Some App.app/Contents/Frameworks/Helper (GPU).app/Contents/MacOS/Helper (GPU)";
        assert_eq!(app_name(helper), "Some App");
        assert_eq!(app_name("/usr/libexec/rapportd"), "rapportd");
        assert_eq!(app_name("/System/X.xpc/Contents/MacOS/com.apple.WebKit.GPU"), "GPU");
        let me = std::process::id() as i32;
        assert!(processes().keys().any(|(id, _)| *id == me));
    }

    #[test]
    fn a_service_that_does_not_exist_is_missing() {
        let found = services(&["no.such.service.5c".into()]).unwrap();
        assert_eq!(found[0].1, ServiceState::Missing);
        assert_eq!(launchd_state("x = {\n\tstate = running\n\tjob state = exited\n"), ServiceState::Running);
        assert_eq!(launchd_state("x = {\n\tstate = not running\n"), ServiceState::Stopped);
    }

    /// Run with: cargo test live -- --ignored --nocapture
    #[test]
    #[ignore = "reads this Mac's real state"]
    fn live_checks() {
        println!("{:?}\n{:?}\ncrashes {:?}", drives(), health()(), crashes());
        println!("router {:?}", router_towards(Ipv4Addr::new(1, 1, 1, 1)));
    }
}
