//! Reads the PC. Every sensor may fail on its own, leaving only its Metric Unavailable.

use crate::metrics::{Disk, Readings, Throughput, Used};
use std::{
    collections::{BTreeMap, HashMap},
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
            Performance::*,
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        },
    },
    core::{PCSTR, s, w},
};

pub struct Sensors {
    counters: Option<Counters>,
    net: NetMeter,
    gpu: Gpu,
}

impl Sensors {
    pub fn new() -> Self {
        Self { counters: Counters::new(), net: NetMeter::default(), gpu: Gpu::default() }
    }

    pub fn read(&mut self) -> Readings {
        let gpu = self.gpu.read();
        let counters = self.counters.as_ref().filter(|c| c.collect());
        Readings {
            cpu: counters.and_then(Counters::cpu),
            disks: counters.and_then(Counters::disks),
            ram: ram(),
            gpu: gpu.load,
            vram: gpu.memory,
            temperature: gpu.temperature,
            net: adapters().and_then(|a| self.net.update(&a, Instant::now())),
        }
    }
}

/// Windows' performance counters, the same ones Task Manager shows.
struct Counters {
    query: PDH_HQUERY,
    cpu: Option<PDH_HCOUNTER>,
    disk_idle: Option<PDH_HCOUNTER>,
    disk_reads: Option<PDH_HCOUNTER>,
    disk_writes: Option<PDH_HCOUNTER>,
}

impl Counters {
    fn new() -> Option<Self> {
        let mut query = Default::default();
        unsafe {
            if PdhOpenQueryW(None, 0, &mut query) != 0 {
                return None;
            }
            let add = |path| {
                let mut counter = Default::default();
                (PdhAddEnglishCounterW(query, path, 0, &mut counter) == 0).then_some(counter)
            };
            let counters = Self {
                query,
                cpu: add(w!(r"\Processor Information(_Total)\% Processor Utility")),
                disk_idle: add(w!(r"\PhysicalDisk(*)\% Idle Time")),
                disk_reads: add(w!(r"\PhysicalDisk(*)\Disk Reads/sec")),
                disk_writes: add(w!(r"\PhysicalDisk(*)\Disk Writes/sec")),
            };
            PdhCollectQueryData(query);
            Some(counters)
        }
    }

    fn collect(&self) -> bool {
        unsafe { PdhCollectQueryData(self.query) == 0 }
    }

    /// CPU utility passes 100% when the CPU boosts, so it is capped.
    fn cpu(&self) -> Option<f64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        unsafe {
            (PdhGetFormattedCounterValue(self.cpu?, PDH_FMT_DOUBLE, None, &mut value) == 0)
                .then(|| value.Anonymous.doubleValue.clamp(0.0, 100.0))
        }
    }

    fn disks(&self) -> Option<Vec<Disk>> {
        let reads = per_disk(self.disk_reads?)?;
        let writes = per_disk(self.disk_writes?)?;
        let idle = per_disk(self.disk_idle?)?;
        let disk = |(name, idle): (String, f64)| {
            let (reads, writes) = (*reads.get(&name)?, *writes.get(&name)?);
            Some(Disk { load: (100.0 - idle).clamp(0.0, 100.0), reads, writes, name })
        };
        Some(idle.into_iter().filter_map(disk).collect())
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// A counter's value for each disk now attached, by the disk's name.
fn per_disk(counter: PDH_HCOUNTER) -> Option<BTreeMap<String, f64>> {
    type Item = PDH_FMT_COUNTERVALUE_ITEM_W;
    let (mut bytes, mut count) = (0, 0);
    unsafe {
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None)
            != PDH_MORE_DATA
        {
            return None;
        }
        // The names are stored after the items, in the same buffer.
        let mut items = vec![Item::default(); (bytes as usize).div_ceil(size_of::<Item>())];
        let to = Some(items.as_mut_ptr());
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, to) != 0 {
            return None;
        }
        let value = |i: &Item| {
            let name = i.szName.to_string().ok()?;
            let valid = matches!(i.FmtValue.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA);
            (valid && name != "_Total").then_some((name, i.FmtValue.Anonymous.doubleValue))
        };
        Some(items[..count as usize].iter().filter_map(value).collect())
    }
}

fn ram() -> Option<Used> {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(Used { used: m.ullTotalPhys - m.ullAvailPhys, total: m.ullTotalPhys })
}

#[derive(Clone, Copy)]
struct AdapterBytes {
    id: u64,
    received: u64,
    sent: u64,
}

/// Turns ever-growing byte counts into Throughput.
#[derive(Default)]
struct NetMeter {
    last: Option<(Instant, HashMap<u64, AdapterBytes>)>,
}

impl NetMeter {
    fn update(&mut self, adapters: &[AdapterBytes], now: Instant) -> Option<Throughput> {
        let current = adapters.iter().map(|a| (a.id, *a)).collect();
        let (then, before) = self.last.replace((now, current))?;
        let seconds = now.duration_since(then).as_secs_f64();
        if seconds <= 0.0 {
            return None;
        }
        let (mut down, mut up) = (0, 0);
        // An adapter that just appeared, or whose counts restarted, contributes nothing yet.
        for a in adapters {
            if let Some(b) = before.get(&a.id) {
                down += a.received.saturating_sub(b.received);
                up += a.sent.saturating_sub(b.sent);
            }
        }
        Some(Throughput { down: down as f64 / seconds, up: up as f64 / seconds })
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
            .map(|r| AdapterBytes { id: r.InterfaceLuid.Value, received: r.InOctets, sent: r.OutOctets })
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
        AdapterBytes { id, received, sent }
    }

    #[test]
    fn throughput_is_the_change_over_real_time() {
        let mut m = NetMeter::default();
        let t = Instant::now();
        assert_eq!(m.update(&[bytes(1, 1000, 500)], t), None);
        let r = m.update(&[bytes(1, 5000, 1500)], t + Duration::from_secs(2));
        assert_eq!(r, Some(Throughput { down: 2000.0, up: 500.0 }));
    }

    #[test]
    fn new_and_restarted_adapters_do_not_spike() {
        let mut m = NetMeter::default();
        let t = Instant::now();
        m.update(&[bytes(1, 9_000_000, 9_000_000)], t);
        let r = m.update(&[bytes(1, 10, 10), bytes(2, 8_000_000, 0)], t + Duration::from_secs(1));
        assert_eq!(r, Some(Throughput { down: 0.0, up: 0.0 }));
    }

    #[test]
    fn only_physical_adapters_count() {
        assert!(is_physical(ETHERNET, 0b101));
        assert!(is_physical(WIFI, 0b001));
        assert!(!is_physical(ETHERNET, 0b100), "Hyper-V and WSL");
        assert!(!is_physical(ETHERNET, 0b011), "driver filter layers repeat the same traffic");
        assert!(!is_physical(24, 0b001), "loopback");
    }

    /// Run with: cargo test live -- --ignored --nocapture
    #[test]
    #[ignore = "reads this PC's real sensors"]
    fn live_readings() {
        let mut s = Sensors::new();
        println!("physical adapters up: {}", adapters().unwrap().len());
        for _ in 0..8 {
            std::thread::sleep(Duration::from_secs(1));
            println!("{:?}", s.read());
        }
    }
}
