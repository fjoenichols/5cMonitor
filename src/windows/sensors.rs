//! Reads the PC. Every sensor may fail on its own, leaving only its Metric Unavailable.

use super::counters::{Counter, Counters};
use crate::{
    metrics::{Disk, Metric, Readings, Used},
    sensors::{AdapterBytes, keep},
};
use std::{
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

/// The sensors that are quick to read.
pub struct Gauges {
    wanted: Vec<Metric>,
    cpu: Option<Counter>,
    cores: Option<Counter>,
    cpu_limit: Option<Counter>,
    disks: Option<DiskCounters>,
    counters: Option<Counters>,
    gpu: Gpu,
}

impl Gauges {
    pub fn new() -> Self {
        Self {
            wanted: vec![],
            cpu: None,
            cores: None,
            cpu_limit: None,
            disks: None,
            counters: Counters::new(),
            gpu: Gpu::default(),
        }
    }

    pub fn want(&mut self, wanted: &[Metric]) {
        self.wanted = wanted.into();
        let counters = self.counters.as_ref();
        let add = |path: PCWSTR| counters.and_then(|c| c.add(path));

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
    }

    pub fn read(&mut self) -> Readings {
        let wants = |metrics: &[Metric]| metrics.iter().any(|m| self.wanted.contains(m));
        let gpu = if wants(&[Metric::Gpu, Metric::Vram, Metric::Temp]) {
            self.gpu.read()
        } else {
            self.gpu.release()
        };
        let counted = self.counters.as_ref().is_some_and(|c| c.collect());
        let value = |c: &Option<Counter>| c.as_ref().filter(|_| counted)?.value();
        let percent = |v: f64| v.clamp(0.0, 100.0);
        let disks = self.disks.as_ref().filter(|_| counted).and_then(DiskCounters::read);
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
            disks,
            uptime_seconds: wants(&[Metric::Uptime]).then(|| unsafe { GetTickCount64() } as f64 / 1000.0),
            ..Default::default()
        }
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
            Some(Disk { load: Some(load), reads, writes, latency: latency.get(&name).copied(), name })
        };
        Some(self.idle.each()?.into_iter().filter_map(disk).collect())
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

const ETHERNET: u32 = 6;
const WIFI: u32 = 71;
const HARDWARE_FLAG: u8 = 1;
const FILTER_FLAG: u8 = 2;

fn is_physical(kind: u32, flags: u8) -> bool {
    matches!(kind, ETHERNET | WIFI) && flags & HARDWARE_FLAG != 0 && flags & FILTER_FLAG == 0
}

pub fn adapters() -> Option<Vec<AdapterBytes>> {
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

    #[test]
    fn only_physical_adapters_count() {
        assert!(is_physical(ETHERNET, 0b101));
        assert!(is_physical(WIFI, 0b001));
        assert!(!is_physical(ETHERNET, 0b100), "Hyper-V and WSL");
        assert!(!is_physical(ETHERNET, 0b011), "driver filter layers repeat the same traffic");
        assert!(!is_physical(24, 0b001), "loopback");
    }
}
