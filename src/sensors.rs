//! Reads the PC. Every sensor may fail on its own, leaving only its Metric Unavailable.

use crate::{
    background::Background,
    checks::{self, TopApps},
    counters::{Counter, Counters},
    metrics::{self, Disk, Drive, Health, Metric, Readings, ServiceState, Throughput, Used},
    settings::Settings,
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    ffi::c_void,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HMODULE,
        NetworkManagement::{
            IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2},
            Ndis::IfOperStatusUp,
        },
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION},
            SystemInformation::{GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX},
        },
    },
    core::{PCSTR, PCWSTR, s, w},
};

const HOUR: Duration = Duration::from_secs(3600);

/// Collects the Metrics that are wanted, and spends nothing on the others.
pub struct Sensors {
    settings: Settings,
    wanted: Vec<Metric>,
    cpu: Option<Counter>,
    cores: Option<Counter>,
    cpu_limit: Option<Counter>,
    disks: Option<DiskCounters>,
    counters: Option<Counters>,

    latency: LatencyMeter,
    net: NetMeter,
    net_errors: HourlyCount,
    gpu: Gpu,

    drives: Option<Background<Vec<Drive>>>,
    ping: Option<Background<metrics::Ping>>,
    health: Option<Background<Vec<Health>>>,
    crashes: Option<Background<u32>>,
    top: Option<Background<TopApps>>,
    services: Option<Background<Vec<(String, ServiceState)>>>,
    web: Option<Background<Option<f64>>>,
    backup: Option<Background<metrics::Backup>>,
}

impl Sensors {
    /// Nothing is collected until `want` says what.
    pub fn new(settings: &Settings) -> Self {
        Self {
            settings: settings.clone(),
            wanted: vec![],
            cpu: None,
            cores: None,
            cpu_limit: None,
            disks: None,
            counters: Counters::new(),
            latency: LatencyMeter::default(),
            net: NetMeter::default(),
            net_errors: HourlyCount::default(),
            gpu: Gpu::default(),
            drives: None,
            ping: None,
            health: None,
            crashes: None,
            top: None,
            services: None,
            web: None,
            backup: None,
        }
    }

    /// Uses new settings from the next `want` on, and restarts only the checks they affect.
    pub fn configure(&mut self, new: &Settings) {
        let old = std::mem::replace(&mut self.settings, new.clone());
        if (&old.ping_target, old.ping_interval) != (&new.ping_target, new.ping_interval) {
            self.ping = None;
        }
        if old.watch_services != new.watch_services {
            self.services = None;
        }
        if old.watch_url != new.watch_url {
            self.web = None;
        }
        if old.backup_folder != new.backup_folder {
            self.backup = None;
        }
    }

    /// Starts and stops sensors as needed. The ones that stay wanted aren't disturbed.
    pub fn want(&mut self, wanted: Vec<Metric>) {
        self.wanted = wanted;
        let counters = self.counters.as_ref();
        let add = |path: PCWSTR| counters.and_then(|c| c.add(path));
        let seconds = Duration::from_secs;

        keep(&mut self.cpu, self.wanted.contains(&Metric::Cpu), || {
            add(w!(r"\Processor Information(_Total)\% Processor Utility"))
        });
        keep(&mut self.cores, self.wanted.contains(&Metric::CpuCore), || {
            add(w!(r"\Processor Information(*)\% Processor Utility"))
        });
        keep(&mut self.cpu_limit, self.wanted.contains(&Metric::Throttle), || {
            add(w!(r"\Processor Information(_Total)\% Performance Limit"))
        });
        let any = |metrics: &[Metric]| metrics.iter().any(|m| self.wanted.contains(m));
        keep(&mut self.disks, any(&[Metric::Disk, Metric::Iops, Metric::Latency]), || {
            Some(DiskCounters {
                idle: add(w!(r"\PhysicalDisk(*)\% Idle Time"))?,
                reads: add(w!(r"\PhysicalDisk(*)\Disk Reads/sec"))?,
                writes: add(w!(r"\PhysicalDisk(*)\Disk Writes/sec"))?,
                latency: add(w!(r"\PhysicalDisk(*)\Avg. Disk sec/Transfer"))?,
            })
        });

        keep(&mut self.drives, any(&[Metric::Space]), || {
            Some(Background::every(seconds(10), || checks::drives))
        });
        keep(&mut self.ping, any(&[Metric::Ping, Metric::Loss]), || {
            let target = self.settings.ping_target.clone();
            Some(Background::every(seconds(self.settings.ping_interval), move || checks::ping(target)))
        });
        keep(&mut self.health, any(&[Metric::Smart]), || {
            Some(Background::every(seconds(600), checks::health))
        });
        keep(&mut self.crashes, any(&[Metric::Crashes]), || {
            Some(Background::every(seconds(600), || checks::crashes))
        });
        keep(&mut self.top, any(&[Metric::TopCpu, Metric::TopRam]), || {
            Some(Background::every(seconds(5), checks::top_apps))
        });
        keep(&mut self.services, any(&[Metric::Services]), || {
            let names = self.settings.watch_services.clone();
            let check = move || move || checks::services(&names);
            (!self.settings.watch_services.is_empty()).then(|| Background::every(seconds(10), check))
        });
        keep(&mut self.web, any(&[Metric::Web]), || {
            let url = self.settings.watch_url.clone()?;
            Some(Background::every(seconds(30), move || move || checks::web(&url)))
        });
        keep(&mut self.backup, any(&[Metric::Backup]), || {
            let folder = self.settings.backup_folder.clone()?;
            Some(Background::every(seconds(600), move || move || Some(checks::backup(&folder))))
        });
    }

    pub fn read(&mut self) -> Readings {
        let wants = |metrics: &[Metric]| metrics.iter().any(|m| self.wanted.contains(m));
        let gpu = if wants(&[Metric::Gpu, Metric::Vram, Metric::Temp]) {
            self.gpu.read()
        } else {
            self.gpu.release()
        };
        let network = if wants(&[Metric::Net, Metric::NetErrors]) {
            adapters().and_then(|a| self.net.update(&a, Instant::now()))
        } else {
            self.net = NetMeter::default();
            None
        };
        let counted = self.counters.as_ref().is_some_and(|c| c.collect());
        let value = |c: &Option<Counter>| c.as_ref().filter(|_| counted)?.value();
        let percent = |v: f64| v.clamp(0.0, 100.0);
        let disks = self.disks.as_ref().filter(|_| counted).and_then(DiskCounters::read);
        let ping = self.ping.as_ref().and_then(Background::latest);
        let top = self.top.as_ref().and_then(Background::latest);
        Readings {
            // CPU utility passes 100% when the CPU boosts, so it is capped.
            cpu: value(&self.cpu).map(percent),
            cores: self.cores.as_ref().filter(|_| counted).and_then(|c| {
                Some(c.each()?.into_iter().map(|(name, load)| (name, percent(load))).collect::<Vec<_>>())
                    .filter(|cores| !cores.is_empty())
            }),
            cpu_limit: value(&self.cpu_limit).map(percent),
            ram: wants(&[Metric::Ram]).then(ram).flatten(),
            commit: wants(&[Metric::Commit]).then(commit).flatten(),
            gpu: gpu.load,
            vram: gpu.memory,
            temperature: gpu.temperature,
            net: network.map(|(throughput, _)| throughput),
            net_errors: network.map(|(_, new)| metrics::NetErrors {
                last_hour: self.net_errors.add(new, Instant::now()),
                new,
            }),
            disks: disks.map(|d| self.latency.smooth(d)),
            uptime_seconds: wants(&[Metric::Uptime]).then(|| unsafe { GetTickCount64() } as f64 / 1000.0),
            drives: self.drives.as_ref().and_then(Background::latest),
            health: self.health.as_ref().and_then(Background::latest),
            ping,
            crashes: self.crashes.as_ref().and_then(Background::latest),
            top_cpu: top.as_ref().and_then(|t| t.cpu.clone()),
            top_ram: top.and_then(|t| t.ram),
            services: self.services.as_ref().and_then(Background::latest),
            web: self.web.as_ref().and_then(Background::latest),
            backup: self.backup.as_ref().and_then(Background::latest),
        }
    }
}

/// Makes a sensor if it is newly wanted, and drops it if it no longer is.
fn keep<T>(sensor: &mut Option<T>, wanted: bool, make: impl FnOnce() -> Option<T>) {
    if !wanted {
        *sensor = None;
    } else if sensor.is_none() {
        *sensor = make();
    }
}

struct DiskCounters {
    idle: Counter,
    reads: Counter,
    writes: Counter,
    latency: Counter,
}

impl DiskCounters {
    /// With the latency of the last second alone.
    fn read(&self) -> Option<Vec<Disk>> {
        let (reads, writes) = (self.reads.each()?, self.writes.each()?);
        let latency = self.latency.each().unwrap_or_default();
        let disk = |(name, idle): (String, f64)| {
            let (reads, writes) = (*reads.get(&name)?, *writes.get(&name)?);
            let load = (100.0 - idle).clamp(0.0, 100.0);
            Some(Disk { load, reads, writes, latency: latency.get(&name).copied(), name })
        };
        Some(self.idle.each()?.into_iter().filter_map(disk).collect())
    }
}

/// Averages each disk's latency over its operations in the last 10 Readings, because a single
/// slow operation in a quiet second isn't a slow disk.
#[derive(Default)]
struct LatencyMeter(BTreeMap<String, VecDeque<(f64, f64)>>);

impl LatencyMeter {
    fn smooth(&mut self, mut disks: Vec<Disk>) -> Vec<Disk> {
        self.0.retain(|name, _| disks.iter().any(|d| d.name == *name));
        for d in &mut disks {
            let recent = self.0.entry(d.name.clone()).or_default();
            let operations = if d.latency.is_some() { d.reads + d.writes } else { 0.0 };
            recent.push_back((d.latency.unwrap_or(0.0) * operations, operations));
            if recent.len() > 10 {
                recent.pop_front();
            }
            let (time, operations) = recent.iter().fold((0.0, 0.0), |(t, o), r| (t + r.0, o + r.1));
            d.latency = (operations > 0.0).then(|| time / operations);
        }
        disks
    }
}

/// How much was added in the last hour.
#[derive(Default)]
struct HourlyCount(VecDeque<(Instant, u64)>);

impl HourlyCount {
    fn add(&mut self, new: u64, now: Instant) -> u64 {
        if new > 0 {
            self.0.push_back((now, new));
        }
        while self.0.front().is_some_and(|(at, _)| now.duration_since(*at) > HOUR) {
            self.0.pop_front();
        }
        self.0.iter().map(|(_, n)| n).sum()
    }
}

fn ram() -> Option<Used> {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(Used { used: m.ullTotalPhys - m.ullAvailPhys, total: m.ullTotalPhys })
}

fn commit() -> Option<Used> {
    let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
    let mut p = PERFORMANCE_INFORMATION { cb: size, ..Default::default() };
    unsafe { GetPerformanceInfo(&mut p, size) }.ok()?;
    let bytes = |pages: usize| pages as u64 * p.PageSize as u64;
    Some(Used { used: bytes(p.CommitTotal), total: bytes(p.CommitLimit) })
}

#[derive(Clone, Copy)]
struct AdapterBytes {
    id: u64,
    received: u64,
    sent: u64,
    /// Errors and dropped packets.
    errors: u64,
}

/// Turns ever-growing counts into Throughput and new errors.
#[derive(Default)]
struct NetMeter {
    last: Option<(Instant, HashMap<u64, AdapterBytes>)>,
}

impl NetMeter {
    fn update(&mut self, adapters: &[AdapterBytes], now: Instant) -> Option<(Throughput, u64)> {
        let current = adapters.iter().map(|a| (a.id, *a)).collect();
        let (then, before) = self.last.replace((now, current))?;
        let seconds = now.duration_since(then).as_secs_f64();
        if seconds <= 0.0 {
            return None;
        }
        let (mut down, mut up, mut errors) = (0, 0, 0);
        // An adapter that just appeared, or whose counts restarted, contributes nothing yet.
        for a in adapters {
            if let Some(b) = before.get(&a.id) {
                down += a.received.saturating_sub(b.received);
                up += a.sent.saturating_sub(b.sent);
                errors += a.errors.saturating_sub(b.errors);
            }
        }
        Some((Throughput { down: down as f64 / seconds, up: up as f64 / seconds }, errors))
    }
}

const ETHERNET: u32 = 6;
const WIFI: u32 = 71;
const HARDWARE_FLAG: u8 = 1;
const FILTER_FLAG: u8 = 2;

fn is_physical(kind: u32, flags: u8) -> bool {
    matches!(kind, ETHERNET | WIFI) && flags & HARDWARE_FLAG != 0 && flags & FILTER_FLAG == 0
}

fn adapters() -> Option<Vec<AdapterBytes>> {
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        GetIfTable2(&mut table).ok().ok()?;
        let rows = std::slice::from_raw_parts(
            &raw const (*table).Table as *const MIB_IF_ROW2,
            (*table).NumEntries as usize,
        );
        let found = rows
            .iter()
            .filter(|r| r.OperStatus == IfOperStatusUp)
            .filter(|r| is_physical(r.Type, r.InterfaceAndOperStatusFlags._bitfield))
            .map(|r| AdapterBytes {
                id: r.InterfaceLuid.Value,
                received: r.InOctets,
                sent: r.OutOctets,
                errors: r.InErrors + r.OutErrors + r.InDiscards + r.OutDiscards,
            })
            .collect();
        FreeMibTable(table as *const c_void);
        Some(found)
    }
}

#[derive(Default)]
struct GpuReadings {
    load: Option<f64>,
    memory: Option<Used>,
    temperature: Option<f64>,
}

/// Reconnects now and then, so a driver update doesn't need a restart.
#[derive(Default)]
struct Gpu {
    nvml: Option<Nvml>,
    retry_at: Option<Instant>,
}

impl Gpu {
    /// Lets go of the driver while no GPU Metric is wanted.
    fn release(&mut self) -> GpuReadings {
        *self = Self::default();
        GpuReadings::default()
    }

    fn read(&mut self) -> GpuReadings {
        let now = Instant::now();
        if self.nvml.is_none() && self.retry_at.is_none_or(|t| now >= t) {
            self.nvml = Nvml::connect();
            self.retry_at = Some(now + Duration::from_secs(30));
        }
        let Some(nvml) = &self.nvml else { return GpuReadings::default() };
        let r = nvml.read();
        if r.load.is_none() && r.memory.is_none() && r.temperature.is_none() {
            self.nvml = None;
        }
        r
    }
}

type Device = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

/// Version 2 reports driver-reserved memory separately, as nvidia-smi does.
#[repr(C)]
#[derive(Default)]
struct NvmlMemoryV2 {
    version: u32,
    total: u64,
    reserved: u64,
    free: u64,
    used: u64,
}

/// The parts of NVIDIA's management library we use. It ships with the graphics driver.
struct Nvml {
    device: Device,
    shutdown: unsafe extern "C" fn() -> i32,
    utilization: unsafe extern "C" fn(Device, *mut NvmlUtilization) -> i32,
    memory: unsafe extern "C" fn(Device, *mut NvmlMemoryV2) -> i32,
    temperature: unsafe extern "C" fn(Device, u32, *mut u32) -> i32,
}

impl Nvml {
    fn connect() -> Option<Self> {
        /// The caller picks an `F` that matches NVIDIA's header for `name`.
        unsafe fn function<F: Copy>(library: HMODULE, name: PCSTR) -> Option<F> {
            unsafe { GetProcAddress(library, name).map(|f| std::mem::transmute_copy(&f)) }
        }
        type Init = unsafe extern "C" fn() -> i32;
        type ByIndex = unsafe extern "C" fn(u32, *mut Device) -> i32;
        unsafe {
            let library = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let init: Init = function(library, s!("nvmlInit_v2"))?;
            let by_index: ByIndex = function(library, s!("nvmlDeviceGetHandleByIndex_v2"))?;
            let mut nvml = Nvml {
                device: std::ptr::null_mut(),
                shutdown: function(library, s!("nvmlShutdown"))?,
                utilization: function(library, s!("nvmlDeviceGetUtilizationRates"))?,
                memory: function(library, s!("nvmlDeviceGetMemoryInfo_v2"))?,
                temperature: function(library, s!("nvmlDeviceGetTemperature"))?,
            };
            if init() != 0 {
                std::mem::forget(nvml); // Nothing to shut down.
                return None;
            }
            (by_index(0, &mut nvml.device) == 0).then_some(nvml)
        }
    }

    fn read(&self) -> GpuReadings {
        const GPU_CORE: u32 = 0;
        let mut load = NvmlUtilization::default();
        let mut memory =
            NvmlMemoryV2 { version: size_of::<NvmlMemoryV2>() as u32 | (2 << 24), ..Default::default() };
        let mut celsius = 0;
        unsafe {
            GpuReadings {
                load: ((self.utilization)(self.device, &mut load) == 0).then_some(load.gpu as f64),
                memory: ((self.memory)(self.device, &mut memory) == 0)
                    .then_some(Used { used: memory.used, total: memory.total }),
                temperature: ((self.temperature)(self.device, GPU_CORE, &mut celsius) == 0)
                    .then_some(celsius as f64),
            }
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(id: u64, received: u64, sent: u64) -> AdapterBytes {
        AdapterBytes { id, received, sent, errors: received / 1000 }
    }

    #[test]
    fn throughput_is_the_change_over_real_time() {
        let mut m = NetMeter::default();
        let t = Instant::now();
        assert_eq!(m.update(&[bytes(1, 1000, 500)], t), None);
        let r = m.update(&[bytes(1, 5000, 1500)], t + Duration::from_secs(2));
        assert_eq!(r, Some((Throughput { down: 2000.0, up: 500.0 }, 4)));
    }

    #[test]
    fn new_and_restarted_adapters_do_not_spike() {
        let mut m = NetMeter::default();
        let t = Instant::now();
        m.update(&[bytes(1, 9_000_000, 9_000_000)], t);
        let r = m.update(&[bytes(1, 10, 10), bytes(2, 8_000_000, 0)], t + Duration::from_secs(1));
        assert_eq!(r, Some((Throughput { down: 0.0, up: 0.0 }, 0)));
    }

    #[test]
    fn only_physical_adapters_count() {
        assert!(is_physical(ETHERNET, 0b101));
        assert!(is_physical(WIFI, 0b001));
        assert!(!is_physical(ETHERNET, 0b100), "Hyper-V and WSL");
        assert!(!is_physical(ETHERNET, 0b011), "driver filter layers repeat the same traffic");
        assert!(!is_physical(24, 0b001), "loopback");
    }

    #[test]
    fn latency_is_averaged_over_operations_not_seconds() {
        let mut m = LatencyMeter::default();
        let disk = |ops, latency| Disk { name: "0 C:".into(), load: 0.0, reads: ops, writes: 0.0, latency };
        let mut read = |ops, latency| m.smooth(vec![disk(ops, latency)])[0].latency;
        assert_eq!(read(0.0, Some(0.0)), None, "idle disks have no latency");
        assert_eq!(read(99.0, Some(0.001)), Some(0.001));
        let after_one_slow = read(1.0, Some(0.101)).unwrap();
        assert!((after_one_slow - 0.002).abs() < 1e-9, "{after_one_slow}");
        for _ in 0..9 {
            read(0.0, None);
        }
        assert_eq!(read(0.0, None), None, "forgotten after 10 seconds");
    }

    #[test]
    fn network_errors_are_forgotten_after_an_hour() {
        let mut c = HourlyCount::default();
        let t = Instant::now();
        assert_eq!(c.add(3, t), 3);
        assert_eq!(c.add(2, t + HOUR / 2), 5);
        assert_eq!(c.add(0, t + HOUR + Duration::from_secs(1)), 2);
    }

    /// Run with: cargo test live -- --ignored --nocapture
    #[test]
    #[ignore = "reads this PC's real sensors"]
    fn live_readings() {
        let settings = "watch_services = [\"Spooler\"]\nwatch_url = \"http://127.0.0.1:9\"";
        let mut s = Sensors::new(&Settings::parse(settings).unwrap());
        s.want(Metric::all().collect());
        println!("physical adapters up: {}", adapters().unwrap().len());
        for _ in 0..8 {
            std::thread::sleep(Duration::from_secs(1));
            println!("{:?}", s.read());
        }
    }
}
