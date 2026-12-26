//! Reads the computer. Every sensor may fail on its own, leaving only its Metric Unavailable.

use crate::{
    background::Background,
    checks::{self, TopApps},
    metrics::{self, Disk, Drive, Health, Metric, Readings, ServiceState, Throughput},
    platform::{self, Gauges},
    settings::Settings,
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    time::{Duration, Instant},
};

const HOUR: Duration = Duration::from_secs(3600);

/// Collects the Metrics that are wanted, and spends nothing on the others.
pub struct Sensors {
    settings: Settings,
    wanted: Vec<Metric>,
    gauges: Gauges,

    latency: LatencyMeter,
    net: NetMeter,
    net_errors: HourlyCount,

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
            gauges: Gauges::new(),
            latency: LatencyMeter::default(),
            net: NetMeter::default(),
            net_errors: HourlyCount::default(),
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
        self.gauges.want(&wanted);
        self.wanted = wanted;
        let seconds = Duration::from_secs;
        let any = |metrics: &[Metric]| metrics.iter().any(|m| self.wanted.contains(m));

        keep(&mut self.drives, any(&[Metric::Space]), || {
            Some(Background::every(seconds(10), || platform::drives))
        });
        keep(&mut self.ping, any(&[Metric::Ping, Metric::Loss]), || {
            let target = self.settings.ping_target.clone();
            Some(Background::every(seconds(self.settings.ping_interval), move || checks::ping(target)))
        });
        keep(&mut self.health, any(&[Metric::Smart]), || {
            Some(Background::every(seconds(600), platform::health))
        });
        keep(&mut self.crashes, any(&[Metric::Crashes]), || {
            Some(Background::every(seconds(600), || platform::crashes))
        });
        keep(&mut self.top, any(&[Metric::TopCpu, Metric::TopRam]), || {
            Some(Background::every(seconds(5), platform::top_apps))
        });
        keep(&mut self.services, any(&[Metric::Services]), || {
            let names = self.settings.watch_services.clone();
            let check = move || move || platform::services(&names);
            (!self.settings.watch_services.is_empty()).then(|| Background::every(seconds(10), check))
        });
        keep(&mut self.web, any(&[Metric::Web]), || {
            let url = self.settings.watch_url.clone()?;
            Some(Background::every(seconds(30), move || move || platform::web(&url)))
        });
        keep(&mut self.backup, any(&[Metric::Backup]), || {
            let folder = self.settings.backup_folder.clone()?;
            Some(Background::every(seconds(600), move || move || Some(checks::backup(&folder))))
        });
    }

    pub fn read(&mut self) -> Readings {
        let wants = |metrics: &[Metric]| metrics.iter().any(|m| self.wanted.contains(m));
        let network = if wants(&[Metric::Net, Metric::NetErrors]) {
            platform::adapters().and_then(|a| self.net.update(&a, Instant::now()))
        } else {
            self.net = NetMeter::default();
            None
        };
        let gauges = self.gauges.read();
        let top = self.top.as_ref().and_then(Background::latest);
        Readings {
            net: network.map(|(throughput, _)| throughput),
            net_errors: network.map(|(_, new)| metrics::NetErrors {
                last_hour: self.net_errors.add(new, Instant::now()),
                new,
            }),
            disks: gauges.disks.map(|d| self.latency.smooth(d)),
            drives: self.drives.as_ref().and_then(Background::latest),
            health: self.health.as_ref().and_then(Background::latest),
            ping: self.ping.as_ref().and_then(Background::latest),
            crashes: self.crashes.as_ref().and_then(Background::latest),
            top_cpu: top.as_ref().and_then(|t| t.cpu.clone()),
            top_ram: top.and_then(|t| t.ram),
            services: self.services.as_ref().and_then(Background::latest),
            web: self.web.as_ref().and_then(Background::latest),
            backup: self.backup.as_ref().and_then(Background::latest),
            ..gauges
        }
    }
}

/// Makes a sensor if it is newly wanted, and drops it if it no longer is.
pub fn keep<T>(sensor: &mut Option<T>, wanted: bool, make: impl FnOnce() -> Option<T>) {
    if !wanted {
        *sensor = None;
    } else if sensor.is_none() {
        *sensor = make();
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
            d.latency = (operations > 0.0).then_some(time / operations);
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

#[derive(Clone, Copy)]
pub struct AdapterBytes {
    pub id: u64,
    pub received: u64,
    pub sent: u64,
    /// Errors and dropped packets.
    pub errors: u64,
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
    fn latency_is_averaged_over_operations_not_seconds() {
        let mut m = LatencyMeter::default();
        let disk = |ops, latency| Disk { name: "0 C:".into(), load: None, reads: ops, writes: 0.0, latency };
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
    #[ignore = "reads this computer's real sensors"]
    fn live_readings() {
        let settings =
            "watch_services = [\"Spooler\", \"com.apple.Finder\"]\nwatch_url = \"http://127.0.0.1:9\"";
        let mut s = Sensors::new(&Settings::parse(settings).unwrap());
        s.want(Metric::all().collect());
        for a in platform::adapters().unwrap() {
            println!("adapter {}: received {}, sent {}, errors {}", a.id, a.received, a.sent, a.errors);
        }
        for _ in 0..8 {
            std::thread::sleep(Duration::from_secs(1));
            println!("{:?}", s.read());
        }
    }
}
