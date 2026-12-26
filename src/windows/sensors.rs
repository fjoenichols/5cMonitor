//! Reads the PC. Every sensor may fail on its own, leaving only its Metric Unavailable.

use super::{
    counters::{Counter, Counters},
    gpu::Gpu,
};
use crate::{
    metrics::{Disk, Metric, Readings, Used},
    sensors::{AdapterBytes, keep},
};
use std::ffi::c_void;
use windows::{
    Win32::{
        NetworkManagement::{
            IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2},
            Ndis::IfOperStatusUp,
        },
        System::{
            ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION},
            SystemInformation::{GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX},
        },
    },
    core::{PCWSTR, w},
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
