//! Reads the graphics card. NVIDIA's own library is used where there is one, and Windows' readings,
//! which cover every brand, otherwise.

use crate::{
    counters::{Counter, Counters},
    metrics::Used,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    time::{Duration, Instant},
};
use windows::{
    Wdk::Graphics::Direct3D::*,
    Win32::{
        Foundation::HMODULE,
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{PCSTR, s, w},
};

#[derive(Debug, Default)]
pub struct GpuReadings {
    pub load: Option<f64>,
    pub memory: Option<Used>,
    pub temperature: Option<f64>,
}

impl GpuReadings {
    fn is_empty(&self) -> bool {
        self.load.is_none() && self.memory.is_none() && self.temperature.is_none()
    }
}

/// Reconnects now and then, so a driver update doesn't need a restart.
#[derive(Default)]
pub struct Gpu {
    nvml: Option<Nvml>,
    windows: Option<WindowsGpu>,
    retry_at: Option<Instant>,
}

impl Gpu {
    /// Lets go of the driver while no GPU Metric is wanted.
    pub fn release(&mut self) -> GpuReadings {
        *self = Self::default();
        GpuReadings::default()
    }

    pub fn read(&mut self) -> GpuReadings {
        let now = Instant::now();
        if self.nvml.is_none() && self.retry_at.is_none_or(|t| now >= t) {
            self.nvml = Nvml::connect();
            if self.nvml.is_some() {
                self.windows = None;
            } else if self.windows.is_none() {
                self.windows = WindowsGpu::connect();
            }
            self.retry_at = Some(now + Duration::from_secs(30));
        }
        if let Some(nvml) = &self.nvml {
            let r = nvml.read();
            if r.is_empty() {
                self.nvml = None;
            }
            return r;
        }
        let Some(gpu) = &mut self.windows else { return GpuReadings::default() };
        gpu.read(now).unwrap_or_else(|| {
            // The graphics cards changed, so choose again.
            self.windows = WindowsGpu::connect();
            GpuReadings::default()
        })
    }
}

/// What Task Manager shows. It works for every brand, but a driver may leave out the temperature.
struct WindowsGpu {
    adapter: Adapter,
    counters: Counters,
    engines: Counter,
    dedicated: Counter,
    shared: Counter,
    /// The cards that existed when this one was chosen.
    present: Option<BTreeSet<String>>,
    /// When a card that can sleep was last seen working.
    busy_at: Instant,
}

impl WindowsGpu {
    fn connect() -> Option<Self> {
        let adapter = Adapter::all().into_iter().max_by_key(|a| (a.dedicated, a.shared))?;
        let counters = Counters::new()?;
        Some(Self {
            engines: counters.add(w!(r"\GPU Engine(*)\Utilization Percentage"))?,
            dedicated: counters.add(w!(r"\GPU Adapter Memory(*)\Dedicated Usage"))?,
            shared: counters.add(w!(r"\GPU Adapter Memory(*)\Shared Usage"))?,
            present: None,
            busy_at: Instant::now(),
            adapter,
            counters,
        })
    }

    /// None when a graphics card appeared or went away, such as during a driver update.
    fn read(&mut self, now: Instant) -> Option<GpuReadings> {
        let counted = self.counters.collect();
        let each = |c: &Counter| if counted { c.each() } else { None };
        let (dedicated, shared) = (each(&self.dedicated), each(&self.shared));
        // Load needs two samples, and until then no engine has one.
        let first = self.present.is_none();
        if let Some(memory) = &dedicated {
            let cards: BTreeSet<String> = memory.keys().cloned().collect();
            if *self.present.get_or_insert_with(|| cards.clone()) != cards {
                return None;
            }
        }
        let load = each(&self.engines).filter(|_| !first).map(|e| busiest_engine(&e, &self.adapter.name));
        if load != Some(0.0) {
            self.busy_at = now;
        }
        Some(GpuReadings {
            load,
            memory: self.adapter.memory(dedicated.as_ref(), shared.as_ref()),
            temperature: if self.adapter.may_sleep(now.duration_since(self.busy_at)) {
                None
            } else {
                self.adapter.temperature()
            },
        })
    }
}

/// As in Task Manager: each engine's load is the sum over all apps, and the busiest engine counts.
fn busiest_engine(engines: &BTreeMap<String, f64>, adapter: &str) -> f64 {
    let mut loads = BTreeMap::<&str, f64>::new();
    for (name, load) in engines {
        // Such as pid_1234_luid_0x00000000_0x0000E687_phys_0_eng_0_engtype_3D
        if let Some(at) = name.find(adapter) {
            *loads.entry(&name[at..]).or_default() += load;
        }
    }
    loads.into_values().fold(0.0, f64::max).min(100.0)
}

/// A graphics card, or the graphics built into a processor.
struct Adapter {
    handle: u32,
    /// How the performance counters name it.
    name: String,
    dedicated: u64,
    shared: u64,
    /// The faster card of a laptop that turns it off when it isn't needed.
    sleeps: bool,
}

const RENDERS: u32 = 1 << 0;
const SOFTWARE: u32 = 1 << 2;
/// The PC starts up on this one, so a screen depends on it.
const POST: u32 = 1 << 3;
const HYBRID_DISCRETE: u32 = 1 << 4;

/// Desktop cards are marked as hybrid too, so that alone doesn't mean a card gets turned off.
fn can_sleep(kind: u32, cards: usize) -> bool {
    kind & HYBRID_DISCRETE != 0 && kind & POST == 0 && cards > 1
}

impl Adapter {
    /// Leaves out the ones that only exist in software.
    fn all() -> Vec<Self> {
        let mut list = D3DKMT_ENUMADAPTERS2::default();
        let mut found = unsafe {
            if D3DKMTEnumAdapters2(&mut list).is_err() {
                return vec![];
            }
            vec![D3DKMT_ADAPTERINFO::default(); list.NumAdapters as usize]
        };
        list.pAdapters = found.as_mut_ptr();
        if unsafe { D3DKMTEnumAdapters2(&mut list) }.is_err() {
            return vec![];
        }
        found.truncate(list.NumAdapters as usize);
        let adapter = |info: D3DKMT_ADAPTERINFO| {
            let luid = info.AdapterLuid;
            // Made first, so that the handle is closed whatever happens.
            let mut a = Adapter {
                handle: info.hAdapter,
                name: format!("luid_0x{:08X}_0x{:08X}_", luid.HighPart, luid.LowPart),
                dedicated: 0,
                shared: 0,
                sleeps: false,
            };
            let kind = unsafe { a.query::<D3DKMT_ADAPTERTYPE>(KMTQAITYPE_ADAPTERTYPE)?.Anonymous.Value };
            let size: D3DKMT_SEGMENTSIZEINFO = unsafe { a.query(KMTQAITYPE_GETSEGMENTSIZE)? };
            a.dedicated = size.DedicatedVideoMemorySize;
            a.shared = size.SharedSystemMemorySize;
            (kind & RENDERS != 0 && kind & SOFTWARE == 0).then_some((a, kind))
        };
        let mut real: Vec<_> = found.into_iter().filter_map(adapter).collect();
        let cards = real.len();
        for (a, kind) in &mut real {
            a.sleeps = can_sleep(*kind, cards);
        }
        real.into_iter().map(|(a, _)| a).collect()
    }

    /// The caller picks a `T` that matches Microsoft's documentation for `kind`.
    unsafe fn query<T: Default>(&self, kind: KMTQUERYADAPTERINFOTYPE) -> Option<T> {
        let mut answer = T::default();
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.handle,
            Type: kind,
            pPrivateDriverData: &raw mut answer as *mut c_void,
            PrivateDriverDataSize: size_of::<T>() as u32,
        };
        unsafe { D3DKMTQueryAdapterInfo(&mut query) }.is_ok().then_some(answer)
    }

    /// Built-in graphics have little or no memory of their own and borrow the PC's, so for them
    /// both kinds count.
    fn memory(
        &self,
        dedicated: Option<&BTreeMap<String, f64>>,
        shared: Option<&BTreeMap<String, f64>>,
    ) -> Option<Used> {
        const BUILT_IN_BELOW: u64 = 1 << 30;
        let used = |usage: Option<&BTreeMap<String, f64>>| {
            let mine = usage?.iter().filter(|(name, _)| name.contains(&self.name));
            Some(mine.map(|(_, bytes)| *bytes as u64).sum::<u64>())
        };
        let own = Used { used: used(dedicated)?, total: self.dedicated };
        let all = if self.dedicated < BUILT_IN_BELOW {
            Used { used: own.used + used(shared)?, total: own.total + self.shared }
        } else {
            own
        };
        (all.total > 0).then_some(all)
    }

    /// Asking a sleeping card for its temperature could keep it awake and drain the battery.
    fn may_sleep(&self, idle: Duration) -> bool {
        self.sleeps && idle >= Duration::from_secs(10)
    }

    fn temperature(&self) -> Option<f64> {
        let data: D3DKMT_ADAPTER_PERFDATA = unsafe { self.query(KMTQAITYPE_ADAPTERPERFDATA)? };
        celsius(data.Temperature)
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.handle }) };
    }
}

/// From tenths of a degree. Drivers without a sensor say zero.
fn celsius(tenths: u32) -> Option<f64> {
    (1..=1500).contains(&tenths).then(|| tenths as f64 / 10.0)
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

    const G: u64 = 1 << 30;

    /// Handle 0 is never valid, so closing it does nothing.
    fn adapter(dedicated: u64, shared: u64, sleeps: bool) -> Adapter {
        Adapter { handle: 0, name: "luid_0x00000000_0x0000E687_".into(), dedicated, shared, sleeps }
    }

    fn usage(items: &[(&str, f64)]) -> BTreeMap<String, f64> {
        items.iter().map(|(name, v)| (name.to_string(), *v)).collect()
    }

    #[test]
    fn load_is_the_busiest_engine_over_all_apps() {
        let engines = usage(&[
            ("pid_1_luid_0x00000000_0x0000E687_phys_0_eng_0_engtype_3D", 30.0),
            ("pid_2_luid_0x00000000_0x0000E687_phys_0_eng_0_engtype_3D", 25.0),
            ("pid_2_luid_0x00000000_0x0000E687_phys_0_eng_5_engtype_VideoDecode", 40.0),
            ("pid_2_luid_0x00000000_0x0000F97F_phys_0_eng_0_engtype_3D", 90.0),
        ]);
        assert_eq!(busiest_engine(&engines, &adapter(0, 0, false).name), 55.0);
        assert_eq!(busiest_engine(&engines, "luid_0x00000000_0x00000001_"), 0.0, "idle");
    }

    #[test]
    fn only_built_in_graphics_count_borrowed_memory() {
        let dedicated = usage(&[
            ("luid_0x00000000_0x0000E687_phys_0", G as f64 / 4.0),
            ("luid_0x00000000_0x0000F97F_phys_0", G as f64),
        ]);
        let shared = usage(&[("luid_0x00000000_0x0000E687_phys_0", G as f64)]);
        let memory = |a: Adapter| a.memory(Some(&dedicated), Some(&shared));
        assert_eq!(memory(adapter(16 * G, 8 * G, false)), Some(Used { used: G / 4, total: 16 * G }));
        assert_eq!(
            memory(adapter(G / 2, 8 * G, false)),
            Some(Used { used: G / 4 + G, total: G / 2 + 8 * G })
        );
        assert_eq!(memory(adapter(0, 0, false)), None);
        assert_eq!(adapter(G, G, false).memory(None, None), None);
    }

    #[test]
    fn a_missing_sensor_is_not_zero_degrees() {
        assert_eq!(celsius(342), Some(34.2));
        assert_eq!(celsius(0), None);
        assert_eq!(celsius(u32::MAX), None);
    }

    #[test]
    fn a_card_that_runs_a_screen_does_not_sleep() {
        assert!(can_sleep(RENDERS | HYBRID_DISCRETE, 2));
        assert!(!can_sleep(RENDERS | HYBRID_DISCRETE, 1), "the only card");
        assert!(!can_sleep(RENDERS | HYBRID_DISCRETE | POST, 2));
        assert!(!can_sleep(RENDERS, 2));
    }

    #[test]
    fn only_an_idle_laptop_card_is_left_to_sleep() {
        let seconds = Duration::from_secs;
        assert!(!adapter(G, G, true).may_sleep(seconds(9)));
        assert!(adapter(G, G, true).may_sleep(seconds(10)));
        assert!(!adapter(G, G, false).may_sleep(seconds(3600)));
    }

    /// Run with: cargo test live_gpu --release -- --ignored --nocapture
    #[test]
    #[ignore = "reads this PC's real graphics card"]
    fn live_gpu() {
        let nvml = Nvml::connect();
        for a in Adapter::all() {
            println!("{} dedicated {} shared {} sleeps {}", a.name, a.dedicated, a.shared, a.sleeps);
        }
        let mut gpu = WindowsGpu::connect().unwrap();
        for _ in 0..15 {
            let start = Instant::now();
            let r = gpu.read(start);
            println!(
                "{:?} windows {r:?}\n        nvidia  {:?}",
                start.elapsed(),
                nvml.as_ref().map(Nvml::read)
            );
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
