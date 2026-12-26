//! Reads the Mac. Every sensor may fail on its own, leaving only its Metric Unavailable.

use super::{
    registry::{self, Dictionary, Towards},
    temperature::gpu_temperature,
};
use crate::{
    background::Background,
    metrics::{Disk, Heat, Metric, Readings, Used},
    sensors::{AdapterBytes, keep},
};
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSProcessInfo, NSProcessInfoThermalState, NSString};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    time::{Duration, Instant},
};

/// The sensors that are quick to read.
pub struct Gauges {
    wanted: Vec<Metric>,
    cores: CoreMeter,
    disks: DiskMeter,
    temperature: Option<Background<f64>>,
}

impl Gauges {
    pub fn new() -> Self {
        Self { wanted: vec![], cores: CoreMeter::default(), disks: DiskMeter::default(), temperature: None }
    }

    pub fn want(&mut self, wanted: &[Metric]) {
        self.wanted = wanted.into();
        keep(&mut self.temperature, wanted.contains(&Metric::Temp), || {
            Some(Background::every(Duration::from_secs(1), gpu_temperature))
        });
    }

    pub fn read(&mut self) -> Readings {
        let wants = |metrics: &[Metric]| metrics.iter().any(|m| self.wanted.contains(m));
        let cores = if wants(&[Metric::Cpu, Metric::CpuCore]) {
            core_ticks().and_then(|t| self.cores.update(t))
        } else {
            self.cores = CoreMeter::default();
            None
        };
        let disks = if wants(&[Metric::Iops, Metric::Latency]) {
            self.disks.update(disk_totals(), Instant::now())
        } else {
            self.disks = DiskMeter::default();
            None
        };
        let gpu = if wants(&[Metric::Gpu, Metric::Vram]) { gpu() } else { None };
        let named =
            |cores: Vec<f64>| cores.into_iter().enumerate().map(|(i, v)| (i.to_string(), v)).collect();
        Readings {
            cpu: cores.as_ref().map(|c| c.iter().sum::<f64>() / c.len() as f64),
            cores: cores.filter(|_| wants(&[Metric::CpuCore])).map(named),
            heat: wants(&[Metric::Throttle]).then(heat).flatten(),
            ram: wants(&[Metric::Ram]).then(ram).flatten(),
            gpu: gpu.and_then(|g| g.0),
            // Apple's GPUs share the Mac's memory, so that is the most they could use.
            vram: gpu.and_then(|g| Some(Used { used: g.1?, total: sysctl(c"hw.memsize")? })),
            temperature: self.temperature.as_ref().and_then(Background::latest),
            disks,
            uptime_seconds: wants(&[Metric::Uptime]).then(uptime),
            ..Default::default()
        }
    }
}

/// One number from the system.
fn sysctl(name: &std::ffi::CStr) -> Option<u64> {
    let (mut value, mut size) = (0u64, size_of::<u64>());
    let to = &raw mut value as *mut c_void;
    let result = unsafe { libc::sysctlbyname(name.as_ptr(), to, &mut size, std::ptr::null_mut(), 0) };
    (result == 0).then_some(value)
}

// ---- CPU ----

/// How long a core has been busy, and how long it has existed, in ticks that wrap around.
#[derive(Clone, Copy)]
struct Ticks {
    busy: u32,
    all: u32,
}

#[derive(Default)]
struct CoreMeter(Vec<Ticks>);

impl CoreMeter {
    /// Each core's load since the last call, in %.
    fn update(&mut self, now: Vec<Ticks>) -> Option<Vec<f64>> {
        let before = std::mem::replace(&mut self.0, now);
        if before.is_empty() || before.len() != self.0.len() {
            return None;
        }
        let load = |(b, n): (&Ticks, &Ticks)| {
            let (busy, all) = (n.busy.wrapping_sub(b.busy), n.all.wrapping_sub(b.all));
            if all == 0 { 0.0 } else { (busy as f64 / all as f64 * 100.0).clamp(0.0, 100.0) }
        };
        Some(before.iter().zip(&self.0).map(load).collect())
    }
}

unsafe extern "C" {
    fn mach_host_self() -> u32;
    static mach_task_self_: u32;
    fn vm_deallocate(task: u32, address: usize, size: usize) -> i32;
    fn host_processor_info(
        host: u32,
        kind: i32,
        cores: *mut u32,
        info: *mut *mut i32,
        count: *mut u32,
    ) -> i32;
    fn host_statistics64(host: u32, kind: i32, info: *mut i32, count: *mut u32) -> i32;
}

thread_local! {
    /// Asking again would leave another reference behind each time.
    static HOST: u32 = unsafe { mach_host_self() };
}

fn core_ticks() -> Option<Vec<Ticks>> {
    const LOAD: i32 = 2;
    // User, system, idle and nice.
    const STATES: usize = 4;
    let (mut cores, mut info, mut count) = (0, std::ptr::null_mut(), 0);
    unsafe {
        if host_processor_info(HOST.with(|h| *h), LOAD, &mut cores, &mut info, &mut count) != 0 {
            return None;
        }
        let ticks = std::slice::from_raw_parts(info as *const u32, count as usize)
            .as_chunks::<STATES>()
            .0
            .iter()
            .map(|t| {
                let busy = t[0].wrapping_add(t[1]).wrapping_add(t[3]);
                Ticks { busy, all: busy.wrapping_add(t[2]) }
            })
            .collect();
        vm_deallocate(mach_task_self_, info as usize, count as usize * size_of::<i32>());
        Some(ticks)
    }
}

/// macOS says how hot it is, rather than how much slower the CPU runs.
fn heat() -> Option<Heat> {
    Some(match NSProcessInfo::processInfo().thermalState() {
        NSProcessInfoThermalState::Nominal => Heat::Nominal,
        NSProcessInfoThermalState::Fair => Heat::Fair,
        NSProcessInfoThermalState::Serious => Heat::Serious,
        NSProcessInfoThermalState::Critical => Heat::Critical,
        _ => return None,
    })
}

// ---- Memory ----

/// Counted as Activity Monitor's "Memory Used": apps, the system's own, and compressed.
fn ram() -> Option<Used> {
    const VM_INFO: i32 = 4;
    let mut v: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = (size_of_val(&v) / size_of::<i32>()) as u32;
    let result = unsafe { host_statistics64(HOST.with(|h| *h), VM_INFO, &raw mut v as *mut i32, &mut count) };
    if result != 0 {
        return None;
    }
    let apps = (v.internal_page_count as u64).saturating_sub(v.purgeable_count as u64);
    let pages = apps + v.wire_count as u64 + v.compressor_page_count as u64;
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
    let total = sysctl(c"hw.memsize")?;
    Some(Used { used: (pages * page).min(total), total })
}

/// Including time spent asleep, as on Windows.
fn uptime() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

// ---- GPU ----

/// The busiest GPU's load in %, and its memory in bytes.
fn gpu() -> Option<(Option<f64>, Option<u64>)> {
    let read = |statistics: Dictionary| {
        let load = statistics.number("Device Utilization %").map(|v| v.clamp(0.0, 100.0));
        (load, statistics.number("In use system memory").map(|v| v as u64))
    };
    registry::entries(c"IOAccelerator")
        .iter()
        .filter_map(|e| e.dictionary("PerformanceStatistics"))
        .map(read)
        .max_by(|a, b| a.0.unwrap_or(-1.0).total_cmp(&b.0.unwrap_or(-1.0)))
}

// ---- Disks ----

/// Counts since the disk was connected.
#[derive(Clone, Copy, Default)]
struct DiskTotal {
    reads: f64,
    writes: f64,
    /// Spent on all operations together.
    seconds: f64,
}

fn disk_totals() -> HashMap<String, DiskTotal> {
    let read = |driver: &registry::Entry| {
        // An empty card reader has no name.
        let name = registry::text(&*driver.search("BSD Name", Towards::Children)?)?;
        let connection =
            driver.search("Protocol Characteristics", Towards::Parents).and_then(Dictionary::new);
        let how = connection.and_then(|c| c.text("Physical Interconnect"));
        if how.as_deref() == Some("Virtual Interface") {
            return None; // A disk image, which is a file on a disk that is already counted.
        }
        let s = driver.dictionary("Statistics")?;
        let nanoseconds = s.number("Total Time (Read)")? + s.number("Total Time (Write)")?;
        let (reads, writes) = (s.number("Operations (Read)")?, s.number("Operations (Write)")?);
        Some((name, DiskTotal { reads, writes, seconds: nanoseconds / 1e9 }))
    };
    registry::entries(c"IOBlockStorageDriver").iter().filter_map(read).collect()
}

#[derive(Default)]
struct DiskMeter(Option<(Instant, HashMap<String, DiskTotal>)>);

impl DiskMeter {
    /// What each disk did since the last call. A disk that just appeared has done nothing yet.
    fn update(&mut self, totals: HashMap<String, DiskTotal>, now: Instant) -> Option<Vec<Disk>> {
        let (then, before) = self.0.replace((now, totals.clone()))?;
        let elapsed = now.duration_since(then).as_secs_f64();
        if elapsed <= 0.0 {
            return None;
        }
        let mut disks: Vec<Disk> = totals
            .into_iter()
            .map(|(name, n)| {
                let b = before.get(&name).copied().filter(|b| b.reads <= n.reads && b.writes <= n.writes);
                let b = b.unwrap_or(n);
                let (reads, writes) = (n.reads - b.reads, n.writes - b.writes);
                let done = reads + writes;
                let latency = (done > 0.0).then_some((n.seconds - b.seconds).max(0.0) / done);
                // Operations overlap, so their total time doesn't tell how long the disk was busy.
                Disk { name, load: None, reads: reads / elapsed, writes: writes / elapsed, latency }
            })
            .collect();
        disks.sort_by(|a, b| a.name.cmp(&b.name));
        Some(disks)
    }
}

// ---- Network ----

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCNetworkInterfaceCopyAll() -> *mut NSArray;
    fn SCNetworkInterfaceGetBSDName(interface: *const c_void) -> *const NSString;
    fn SCNetworkInterfaceGetInterfaceType(interface: *const c_void) -> *const NSString;
}

fn is_physical(kind: &str) -> bool {
    matches!(kind, "Ethernet" | "IEEE80211")
}

/// The numbers of the adapters backed by hardware. Leaves out VPNs, bridges, AirDrop and the like.
fn physical_adapters() -> Vec<u32> {
    let Some(all) = (unsafe { Retained::from_raw(SCNetworkInterfaceCopyAll()) }) else { return vec![] };
    let number = |interface: *const c_void| unsafe {
        let kind = SCNetworkInterfaceGetInterfaceType(interface).as_ref()?.to_string();
        let name = SCNetworkInterfaceGetBSDName(interface).as_ref()?.to_string();
        let name = std::ffi::CString::new(name).ok()?;
        is_physical(&kind).then(|| libc::if_nametoindex(name.as_ptr())).filter(|n| *n != 0)
    };
    all.iter().filter_map(|i| number(Retained::as_ptr(&i) as *const c_void)).collect()
}

pub fn adapters() -> Option<Vec<AdapterBytes>> {
    thread_local! {
        static PHYSICAL: RefCell<Option<(Instant, Vec<u32>)>> = const { RefCell::new(None) };
    }
    // Adapters rarely come and go, and asking takes longer than counting.
    let physical = PHYSICAL.with_borrow_mut(|known| {
        if known.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(10)) {
            *known = Some((Instant::now(), physical_adapters()));
        }
        known.as_ref().map(|(_, numbers)| numbers.clone())
    })?;
    Some(physical.into_iter().filter_map(counts).collect())
}

/// What macOS keeps for one adapter.
#[repr(C, packed(4))]
struct Interface {
    about: [u32; 13],
    data: libc::if_data64,
}

/// The better known list of all interfaces cuts its counts off at 4 GB.
fn counts(adapter: u32) -> Option<AdapterBytes> {
    const GENERIC: i32 = 0;
    const DATA: i32 = 2;
    const GENERAL: i32 = 1;
    let mut query = [libc::CTL_NET, libc::PF_LINK, GENERIC, DATA, adapter as i32, GENERAL];
    let mut found: Interface = unsafe { std::mem::zeroed() };
    let mut size = size_of::<Interface>();
    let to = &raw mut found as *mut c_void;
    let parts = query.len() as u32;
    let result = unsafe { libc::sysctl(query.as_mut_ptr(), parts, to, &mut size, std::ptr::null_mut(), 0) };
    let data = found.data;
    (result == 0 && size == size_of::<Interface>()).then_some(AdapterBytes {
        id: adapter as u64,
        received: data.ifi_ibytes,
        sent: data.ifi_obytes,
        errors: data.ifi_ierrors + data.ifi_oerrors + data.ifi_iqdrops,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_load_is_the_change_in_ticks_even_when_they_wrap() {
        let mut m = CoreMeter::default();
        assert_eq!(m.update(vec![Ticks { busy: 10, all: 100 }, Ticks { busy: 5, all: u32::MAX - 49 }]), None);
        let now = vec![Ticks { busy: 35, all: 200 }, Ticks { busy: 105, all: 50 }];
        assert_eq!(m.update(now), Some(vec![25.0, 100.0]));
    }

    #[test]
    fn disks_report_what_happened_since_last_time() {
        let mut m = DiskMeter::default();
        let t = Instant::now();
        let at =
            |reads, writes, seconds| HashMap::from([("disk0".into(), DiskTotal { reads, writes, seconds })]);
        assert_eq!(m.update(at(100.0, 50.0, 1.0), t), None);
        let d = m.update(at(120.0, 70.0, 1.02), t + Duration::from_secs(2)).unwrap().remove(0);
        assert_eq!((d.reads, d.writes, d.load), (10.0, 10.0, None));
        assert!((d.latency.unwrap() - 0.0005).abs() < 1e-9);
        // Reconnecting starts the counts again, which must not look like activity.
        let d = m.update(at(5.0, 5.0, 0.1), t + Duration::from_secs(3)).unwrap().remove(0);
        assert_eq!((d.reads, d.writes, d.latency), (0.0, 0.0, None));
    }

    #[test]
    fn only_physical_adapters_count() {
        assert!(is_physical("Ethernet") && is_physical("IEEE80211"));
        assert!(!is_physical("Bridge") && !is_physical("PPP") && !is_physical("VLAN"));
    }
}
