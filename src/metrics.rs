//! Metrics, their Histories, and how Readings are written on the Card.

use std::{collections::VecDeque, time::SystemTime};

pub const HISTORY_LEN: usize = 60;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MIB: f64 = 1024.0 * 1024.0;
const MB: f64 = 1_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Metric {
    Cpu,
    Ram,
    Gpu,
    Temp,
    Space,
    Latency,
    Ping,
    Vram,
    Disk,
    Iops,
    Net,
    CpuCore,
    Throttle,
    Commit,
    Loss,
    NetErrors,
    Smart,
    Uptime,
    Crashes,
    TopCpu,
    TopRam,
    Services,
    Web,
    Backup,
}

/// How a graph is scaled from bottom to top.
enum Scale {
    Fixed(f64, f64),
    /// From zero to the highest value in the History, but never zoomed in further than this, so
    /// that background noise stays flat.
    Peak(f64),
    /// No graph: the value is a state or changes too slowly.
    None,
}

const PERCENT: Scale = Scale::Fixed(0.0, 100.0);

impl Metric {
    /// Every Metric, with its name in the settings file and its label on the Card.
    const NAMES: [(Metric, &'static str, &'static str); 24] = [
        (Metric::Cpu, "cpu", "CPU"),
        (Metric::Ram, "ram", "RAM"),
        (Metric::Gpu, "gpu", "GPU"),
        (Metric::Temp, "temp", "TEMP"),
        (Metric::Space, "space", "SPACE"),
        (Metric::Latency, "latency", "LATENCY"),
        (Metric::Ping, "ping", "PING"),
        (Metric::Vram, "vram", "VRAM"),
        (Metric::Disk, "disk", "DISK"),
        (Metric::Iops, "iops", "IOPS"),
        (Metric::Net, "net", "NET"),
        (Metric::CpuCore, "cpu_core", "CORE"),
        (Metric::Throttle, "throttle", "THROTTLE"),
        (Metric::Commit, "commit", "COMMIT"),
        (Metric::Loss, "loss", "LOSS"),
        (Metric::NetErrors, "net_errors", "NET ERRORS"),
        (Metric::Smart, "smart", "DRIVES"),
        (Metric::Uptime, "uptime", "UPTIME"),
        (Metric::Crashes, "crashes", "CRASHES"),
        (Metric::TopCpu, "top_cpu", "TOP CPU"),
        (Metric::TopRam, "top_ram", "TOP RAM"),
        (Metric::Services, "services", "SERVICES"),
        (Metric::Web, "web", "WEB"),
        (Metric::Backup, "backup", "BACKUP"),
    ];

    pub const DEFAULT: [Metric; 7] =
        [Metric::Cpu, Metric::Ram, Metric::Gpu, Metric::Temp, Metric::Space, Metric::Latency, Metric::Ping];

    pub fn all() -> impl Iterator<Item = Metric> {
        Self::NAMES.iter().map(|(m, ..)| *m)
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES.iter().find(|(_, n, _)| *n == name).map(|(m, ..)| *m)
    }

    fn label(self) -> &'static str {
        Self::NAMES.iter().find(|(m, ..)| *m == self).map_or("", |(.., label)| label)
    }

    pub fn has_graph(self) -> bool {
        !matches!(self.scale(), Scale::None)
    }

    fn scale(self) -> Scale {
        use Metric::*;
        match self {
            Cpu | Ram | Gpu | Vram | Disk | CpuCore | Commit | Loss | Space => PERCENT,
            Temp => Scale::Fixed(20.0, 100.0),
            Latency => Scale::Peak(5.0),
            Ping | Web => Scale::Peak(50.0),
            Iops => Scale::Peak(100.0),
            Net => Scale::Peak(MB),
            Throttle | NetErrors | Smart | Uptime | Crashes | TopCpu | TopRam | Services | Backup => {
                Scale::None
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Used {
    pub used: u64,
    pub total: u64,
}

impl Used {
    pub fn percent(self) -> f64 {
        if self.total == 0 { 0.0 } else { self.used as f64 / self.total as f64 * 100.0 }
    }
}

/// Bytes per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Throughput {
    pub down: f64,
    pub up: f64,
}

/// Errors and dropped packets on Physical Adapters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NetErrors {
    pub last_hour: u64,
    /// Since the previous Reading.
    pub new: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    /// Windows' number for the disk and its drive letters, such as "1 C:", or "disk0" on a Mac.
    pub name: String,
    /// The share of time it was busy, in %. Macs don't say.
    pub load: Option<f64>,
    /// Operations a second.
    pub reads: f64,
    pub writes: f64,
    /// Seconds for each operation, averaged over the last 10 seconds. `None` if there were none.
    pub latency: Option<f64>,
}

/// A drive and how full it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// "C:" on Windows, or a volume's name on a Mac.
    pub name: String,
    pub space: Used,
}

/// The system's own verdict on a disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Health {
    /// The number that starts the matching `Disk::name`.
    pub id: String,
    pub model: String,
    pub healthy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    Router,
    Internet,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ping {
    /// Seconds for a reply, or `None` without one.
    pub internet: Option<f64>,
    /// The same for the router, or `None` if there was no router to ask, as with some VPNs.
    pub router: Option<Option<f64>>,
    /// What is unreachable, if the last ping to the internet failed.
    pub fault: Option<Fault>,
    /// Lost pings to the internet over the last 5 minutes, in %.
    pub loss: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ServiceState {
    Running,
    Stopped,
    Missing,
}

/// How hot the whole computer is, as macOS puts it.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heat {
    Nominal,
    /// Warm, but not slowed down.
    Fair,
    /// Slowed down.
    Serious,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Backup {
    Newest(SystemTime),
    /// The folder is missing, unreadable or empty.
    NotFound,
}

/// Every Metric's Reading at one moment. `None` means Unavailable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    pub cpu: Option<f64>,
    /// Load by core, in %.
    pub cores: Option<Vec<(String, f64)>>,
    /// The speed the CPU is allowed, in % of its full speed.
    pub cpu_limit: Option<f64>,
    /// What a Mac says instead of `cpu_limit`.
    pub heat: Option<Heat>,
    pub ram: Option<Used>,
    pub commit: Option<Used>,
    pub gpu: Option<f64>,
    pub vram: Option<Used>,
    pub temperature: Option<f64>,
    pub net: Option<Throughput>,
    pub net_errors: Option<NetErrors>,
    pub disks: Option<Vec<Disk>>,
    pub uptime_seconds: Option<f64>,
    pub drives: Option<Vec<Drive>>,
    pub health: Option<Vec<Health>>,
    pub ping: Option<Ping>,
    pub crashes: Option<u32>,
    /// The app and its share of the whole CPU, in %.
    pub top_cpu: Option<(String, f64)>,
    /// The app and its memory, in bytes.
    pub top_ram: Option<(String, f64)>,
    pub services: Option<Vec<(String, ServiceState)>>,
    /// Seconds for the watched address to answer, or `None` inside if it is down.
    pub web: Option<Option<f64>>,
    pub backup: Option<Backup>,
}

/// When a Metric is High.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    pub load: f64,
    pub memory: f64,
    pub temperature: f64,
    pub space: f64,
    pub latency_ms: f64,
    pub ping_ms: f64,
    pub loss: f64,
    pub commit: f64,
    pub backup_hours: f64,
}

/// The last `HISTORY_LEN` values, oldest first.
#[derive(Default)]
pub struct History(VecDeque<Option<f64>>);

impl History {
    pub fn push(&mut self, value: Option<f64>) {
        if self.0.len() == HISTORY_LEN {
            self.0.pop_front();
        }
        self.0.push_back(value);
    }

    /// Points as (x, y) in 0..=1, newest at x = 1, split wherever the Metric was Unavailable.
    pub fn segments(&self, (low, high): (f64, f64)) -> Vec<Vec<(f32, f32)>> {
        let first = HISTORY_LEN - self.0.len();
        let mut out = vec![vec![]];
        for (i, value) in self.0.iter().enumerate() {
            match value {
                Some(v) => {
                    let x = (first + i) as f32 / (HISTORY_LEN - 1) as f32;
                    let y = ((v - low) / (high - low)).clamp(0.0, 1.0) as f32;
                    out.last_mut().unwrap().push((x, y));
                }
                None => out.push(vec![]),
            }
        }
        out.retain(|s| !s.is_empty());
        out
    }

    fn peak(&self) -> f64 {
        self.0.iter().flatten().copied().fold(0.0, f64::max)
    }
}

/// One line of the Card, ready to draw.
pub struct Row {
    pub label: &'static str,
    pub value: String,
    /// What follows the value: the most this Metric can reach. Empty if it has no fixed limit.
    pub capacity: String,
    pub high: bool,
    /// `None` if this Metric is never graphed.
    pub graph: Option<Vec<Vec<(f32, f32)>>>,
}

/// The Metrics on the Card, in order, with their Histories.
pub struct Board {
    latest: Readings,
    shown: Vec<(Metric, History)>,
}

impl Board {
    pub fn new(shown: &[Metric]) -> Self {
        Self { latest: Readings::default(), shown: shown.iter().map(|m| (*m, History::default())).collect() }
    }

    /// Changes the lines. The ones that stay keep their Histories.
    pub fn show(&mut self, shown: &[Metric]) {
        let mut before = std::mem::take(&mut self.shown);
        let mut history = |m: &Metric| {
            let at = before.iter().position(|(b, _)| b == m);
            at.map_or_else(History::default, |i| before.swap_remove(i).1)
        };
        self.shown = shown.iter().map(|m| (*m, history(m))).collect();
    }

    pub fn record(&mut self, r: Readings) {
        for (metric, history) in &mut self.shown {
            history.push(graphed(*metric, &r));
        }
        self.latest = r;
    }

    pub fn latest(&self) -> &Readings {
        &self.latest
    }

    pub fn rows(&self, limits: &Thresholds) -> Vec<Row> {
        let row = |(metric, history): &(Metric, History)| {
            let graph = match metric.scale() {
                Scale::Fixed(low, high) => Some(history.segments((low, high))),
                Scale::Peak(least) => Some(history.segments((0.0, history.peak().max(least)))),
                Scale::None => None,
            };
            let text = describe(*metric, &self.latest, limits, SystemTime::now());
            let Text { value, capacity, high } = text.unwrap_or_else(|| Text::new("–", false));
            Row { label: metric.label(), value, capacity, high, graph }
        };
        self.shown.iter().map(row).collect()
    }
}

/// The number a Metric's graph follows.
fn graphed(metric: Metric, r: &Readings) -> Option<f64> {
    match metric {
        Metric::Cpu => r.cpu,
        Metric::Ram => r.ram.map(Used::percent),
        Metric::Gpu => r.gpu,
        Metric::Temp => r.temperature,
        Metric::Space => fullest(r).map(|d| d.space.percent()),
        Metric::Latency => slowest_ms(r),
        Metric::Ping => r.ping?.internet.map(|s| s * 1000.0),
        Metric::Vram => r.vram.map(Used::percent),
        Metric::Disk => busiest(r),
        Metric::Iops => iops(r).map(|(reads, writes)| reads + writes),
        Metric::Net => r.net.map(|n| n.down + n.up),
        Metric::CpuCore => busiest_core(r),
        Metric::Commit => r.commit.map(Used::percent),
        Metric::Loss => r.ping.map(|p| p.loss),
        Metric::Web => r.web?.map(|s| s * 1000.0),
        _ => None,
    }
}

struct Text {
    value: String,
    capacity: String,
    high: bool,
}

impl Text {
    fn new(value: impl Into<String>, high: bool) -> Self {
        Self { value: value.into(), capacity: String::new(), high }
    }

    fn percent(v: f64, limit: f64) -> Self {
        Self { value: format!("{v:.0}"), capacity: " / 100%".into(), high: v >= limit }
    }

    /// Windows and nvidia-smi both count in binary units, whatever they call them.
    fn memory(m: Used, limit: f64) -> Self {
        Self {
            value: format!("{:.1}", m.used as f64 / GIB),
            capacity: format!(" / {:.0} GB", m.total as f64 / GIB),
            high: m.percent() >= limit,
        }
    }
}

/// `None` if Unavailable.
fn describe(metric: Metric, r: &Readings, limits: &Thresholds, now: SystemTime) -> Option<Text> {
    Some(match metric {
        Metric::Cpu => Text::percent(r.cpu?, limits.load),
        Metric::Ram => Text::memory(r.ram?, limits.memory),
        Metric::Gpu => Text::percent(r.gpu?, limits.load),
        Metric::Temp => {
            let t = r.temperature?;
            Text::new(format!("{t:.0}°"), t >= limits.temperature)
        }
        Metric::Space => {
            let d = fullest(r)?;
            let percent = d.space.percent();
            Text::new(format!("{} {percent:.0}%", shorten(&d.name, 14)), percent >= limits.space)
        }
        Metric::Latency => {
            let ms = slowest_ms(r)?;
            Text::new(format_ms(ms), ms >= limits.latency_ms)
        }
        Metric::Ping => {
            let ping = r.ping?;
            match (ping.internet, ping.fault) {
                (Some(s), _) if s < 0.001 => Text::new("<1 ms", false),
                (Some(s), _) => Text::new(format!("{:.0} ms", s * 1000.0), s * 1000.0 >= limits.ping_ms),
                (None, Some(Fault::Router)) => Text::new("No router", true),
                (None, _) => Text::new("No internet", true),
            }
        }
        Metric::Vram => Text::memory(r.vram?, limits.memory),
        Metric::Disk => Text::percent(busiest(r)?, limits.load),
        Metric::Iops => {
            let (reads, writes) = iops(r)?;
            let n = |v: f64| if v < 9999.5 { format!("{v:.0}") } else { format!("{:.0}k", v / 1000.0) };
            Text::new(format!("R {}  W {}", n(reads), n(writes)), false)
        }
        Metric::Net => Text::new(format_throughput(r.net?), false),
        Metric::CpuCore => Text::percent(busiest_core(r)?, limits.load),
        Metric::Throttle => match (r.cpu_limit, r.heat) {
            (Some(limit), _) if limit <= 99.5 => Text::new(format!("{limit:.0}% speed"), true),
            (_, Some(Heat::Serious)) => Text::new("Hot", true),
            (_, Some(Heat::Critical)) => Text::new("Very hot", true),
            (None, None) => return None,
            _ => Text::new("OK", false),
        },
        Metric::Commit => Text::percent(r.commit?.percent(), limits.commit),
        Metric::Loss => {
            let loss = r.ping?.loss;
            Text::new(format!("{loss:.1}%"), loss >= limits.loss)
        }
        Metric::NetErrors => {
            let n = r.net_errors?.last_hour;
            Text::new(n.to_string(), n > 0)
        }
        Metric::Smart => match r.health.as_ref().filter(|h| !h.is_empty())?.iter().find(|h| !h.healthy) {
            Some(bad) => Text::new(shorten(&bad.model, 16), true),
            None => Text::new("OK", false),
        },
        Metric::Uptime => Text::new(format_duration(r.uptime_seconds?), false),
        Metric::Crashes => {
            let n = r.crashes?;
            Text::new(n.to_string(), n > 0)
        }
        Metric::TopCpu => {
            let (app, load) = r.top_cpu.as_ref()?;
            Text::new(format!("{} {load:.0}%", shorten(app, 12)), false)
        }
        Metric::TopRam => {
            let (app, bytes) = r.top_ram.as_ref()?;
            let amount = if *bytes < GIB {
                format!("{:.0} MB", bytes / MIB)
            } else {
                format!("{:.1} GB", bytes / GIB)
            };
            Text::new(format!("{} {amount}", shorten(app, 10)), false)
        }
        Metric::Services => {
            let services = r.services.as_ref()?;
            match services.iter().find(|(_, state)| *state != ServiceState::Running) {
                Some((name, ServiceState::Missing)) => {
                    Text::new(format!("{} missing", shorten(name, 9)), true)
                }
                Some((name, _)) => Text::new(format!("{} stopped", shorten(name, 9)), true),
                None => Text::new("OK", false),
            }
        }
        Metric::Web => match r.web? {
            Some(s) => Text::new(format!("{:.0} ms", s * 1000.0), false),
            None => Text::new("down", true),
        },
        Metric::Backup => match r.backup? {
            Backup::Newest(when) => {
                let age = now.duration_since(when).unwrap_or_default().as_secs_f64();
                Text::new(format_duration(age), age >= limits.backup_hours * 3600.0)
            }
            Backup::NotFound => Text::new("none", true),
        },
    })
}

fn fullest(r: &Readings) -> Option<&Drive> {
    r.drives.as_ref()?.iter().max_by(|a, b| a.space.percent().total_cmp(&b.space.percent()))
}

fn slowest_ms(r: &Readings) -> Option<f64> {
    r.disks.as_ref()?.iter().filter_map(|d| d.latency).reduce(f64::max).map(|s| s * 1000.0)
}

/// The busiest disk's load. An average would hide one disk that can't keep up.
fn busiest(r: &Readings) -> Option<f64> {
    r.disks.as_ref()?.iter().filter_map(|d| d.load).reduce(f64::max)
}

/// Reads and writes a second, across all disks.
fn iops(r: &Readings) -> Option<(f64, f64)> {
    let disks = r.disks.as_ref().filter(|d| !d.is_empty())?;
    Some(disks.iter().fold((0.0, 0.0), |(r, w), d| (r + d.reads, w + d.writes)))
}

fn busiest_core(r: &Readings) -> Option<f64> {
    r.cores.as_ref()?.iter().map(|(_, load)| *load).reduce(f64::max)
}

fn format_ms(ms: f64) -> String {
    if ms < 9.95 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") }
}

fn format_duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0) as u64;
    let (days, hours) = (minutes / 1440, minutes / 60 % 24);
    match (days, hours) {
        (0, 0) => format!("{minutes}m"),
        (0, _) => format!("{hours}h {}m", minutes % 60),
        _ => format!("{days}d {hours}h"),
    }
}

fn format_throughput(t: Throughput) -> String {
    let n = |bytes: f64| {
        let mb = bytes / MB;
        if mb < 99.95 { format!("{mb:.1}") } else { format!("{mb:.0}") }
    };
    format!("↓ {} ↑ {} MB/s", n(t.down), n(t.up))
}

fn shorten(name: &str, most: usize) -> String {
    if name.chars().count() <= most {
        return name.into();
    }
    let kept: String = name.chars().take(most - 1).collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::time::Duration;

    pub const LIMITS: Thresholds = Thresholds {
        load: 90.0,
        memory: 90.0,
        temperature: 80.0,
        space: 90.0,
        latency_ms: 20.0,
        ping_ms: 150.0,
        loss: 2.0,
        commit: 90.0,
        backup_hours: 36.0,
    };
    const G: u64 = 1 << 30;

    /// What the Card says for one Metric, with "!" if it is High.
    fn says(metric: Metric, r: &Readings) -> String {
        let mut b = Board::new(&[metric]);
        b.record(r.clone());
        let row = b.rows(&LIMITS).remove(0);
        format!("{} {}{}{}", row.label, row.value, row.capacity, if row.high { " !" } else { "" })
    }

    fn disk(load: f64, reads: f64, writes: f64, latency: Option<f64>) -> Disk {
        Disk { name: "0 C:".into(), load: Some(load), reads, writes, latency }
    }

    fn used(used: u64, total: u64) -> Option<Used> {
        Some(Used { used, total })
    }

    #[test]
    fn every_metric_has_a_unique_name() {
        let names: std::collections::HashSet<_> = Metric::NAMES.iter().map(|(_, n, _)| n).collect();
        assert_eq!(names.len(), 24);
        assert!(Metric::all().all(|m| !m.label().is_empty()));
        assert_eq!(Metric::from_name("cpu_core"), Some(Metric::CpuCore));
        assert_eq!(Metric::from_name("cpu_temp"), None);
    }

    #[test]
    fn unavailable_is_a_dash_never_zero() {
        for m in Metric::all() {
            assert!(says(m, &Readings::default()).ends_with(" –"), "{m:?}");
        }
        assert_eq!(says(Metric::Cpu, &Readings { cpu: Some(0.0), ..Default::default() }), "CPU 0 / 100%");
        assert_eq!(says(Metric::Disk, &Readings { disks: Some(vec![]), ..Default::default() }), "DISK –");
    }

    #[test]
    fn rows_follow_the_given_order() {
        let labels =
            |shown: &[Metric]| Board::new(shown).rows(&LIMITS).iter().map(|r| r.label).collect::<Vec<_>>();
        assert_eq!(labels(&Metric::DEFAULT), ["CPU", "RAM", "GPU", "TEMP", "SPACE", "LATENCY", "PING"]);
        assert_eq!(labels(&[Metric::Net, Metric::Cpu]), ["NET", "CPU"]);
    }

    #[test]
    fn changing_the_lines_keeps_the_histories_that_stay() {
        let mut b = Board::new(&[Metric::Cpu, Metric::Gpu]);
        b.record(Readings { cpu: Some(10.0), gpu: Some(20.0), ..Default::default() });
        b.show(&[Metric::Temp, Metric::Gpu]);
        b.show(&[Metric::Gpu, Metric::Cpu]);
        let points: Vec<_> =
            b.rows(&LIMITS).iter().map(|r| (r.label, r.graph.as_ref().unwrap().len())).collect();
        assert_eq!(points, [("GPU", 1), ("CPU", 0)]);
    }

    #[test]
    fn writes_the_original_readings_as_agreed() {
        let r = Readings {
            cpu: Some(23.4),
            ram: used(142 * G / 10, 32 * G),
            gpu: Some(5.0),
            vram: used(11 * G / 10, 16 * G),
            temperature: Some(38.0),
            net: Some(Throughput { down: 2_400_000.0, up: 300_000.0 }),
            disks: Some(vec![disk(12.0, 300.0, 40.0, None), disk(3.0, 41.0, 5.0, None)]),
            ..Default::default()
        };
        use Metric::*;
        assert_eq!(
            [Cpu, Ram, Gpu, Vram, Temp, Disk, Iops, Net].map(|m| says(m, &r)),
            [
                "CPU 23 / 100%",
                "RAM 14.2 / 32 GB",
                "GPU 5 / 100%",
                "VRAM 1.1 / 16 GB",
                "TEMP 38°",
                "DISK 12 / 100%",
                "IOPS R 341  W 45",
                "NET ↓ 2.4 ↑ 0.3 MB/s"
            ]
        );
    }

    #[test]
    fn high_starts_exactly_at_the_threshold() {
        let cpu = |v| says(Metric::Cpu, &Readings { cpu: Some(v), ..Default::default() });
        assert!(!cpu(89.9).ends_with('!') && cpu(90.0).ends_with('!'));
        let temp = |v| says(Metric::Temp, &Readings { temperature: Some(v), ..Default::default() });
        assert!(!temp(79.0).ends_with('!') && temp(80.0).ends_with('!'));
    }

    #[test]
    fn the_worst_drive_disk_and_core_are_shown() {
        let drive = |name: &str, used| Drive { name: name.into(), space: Used { used, total: 100 } };
        let r = Readings {
            drives: Some(vec![drive("C:", 51), drive("D:", 93), drive("E:", 7)]),
            disks: Some(vec![disk(1.0, 0.0, 0.0, Some(0.0004)), disk(97.0, 480_000.0, 9999.0, Some(0.025))]),
            cores: Some(vec![("0,0".into(), 4.0), ("0,1".into(), 100.0)]),
            ..Default::default()
        };
        assert_eq!(says(Metric::Space, &r), "SPACE D: 93% !");
        assert_eq!(says(Metric::Latency, &r), "LATENCY 25 ms !");
        assert_eq!(says(Metric::Disk, &r), "DISK 97 / 100% !");
        assert_eq!(says(Metric::Iops, &r), "IOPS R 480k  W 9999");
        assert_eq!(says(Metric::CpuCore, &r), "CORE 100 / 100% !");
        let quick = Readings { disks: Some(vec![disk(0.0, 1.0, 0.0, Some(0.0004))]), ..Default::default() };
        assert_eq!(says(Metric::Latency, &quick), "LATENCY 0.4 ms");
        let idle = Readings { disks: Some(vec![disk(0.0, 0.0, 0.0, None)]), ..Default::default() };
        assert_eq!(says(Metric::Latency, &idle), "LATENCY –");
    }

    #[test]
    fn ping_says_what_is_unreachable() {
        let ping = |internet, fault, loss| Readings {
            ping: Some(Ping { internet, router: None, fault, loss }),
            ..Default::default()
        };
        assert_eq!(says(Metric::Ping, &ping(Some(0.032), None, 0.0)), "PING 32 ms");
        assert_eq!(says(Metric::Ping, &ping(Some(0.0), None, 0.0)), "PING <1 ms");
        assert_eq!(says(Metric::Ping, &ping(Some(0.15), None, 0.0)), "PING 150 ms !");
        assert_eq!(says(Metric::Ping, &ping(None, Some(Fault::Router), 0.0)), "PING No router !");
        assert_eq!(says(Metric::Ping, &ping(None, Some(Fault::Internet), 0.0)), "PING No internet !");
        assert_eq!(says(Metric::Loss, &ping(Some(0.01), None, 1.7)), "LOSS 1.7%");
        assert_eq!(says(Metric::Loss, &ping(Some(0.01), None, 2.0)), "LOSS 2.0% !");
    }

    #[test]
    fn states_turn_amber_on_any_problem() {
        let health = |healthy| Health { id: "0".into(), model: "WDC  WDBNCE0010PNC-WRSN".into(), healthy };
        let ok = Readings {
            cpu_limit: Some(100.0),
            net_errors: Some(super::NetErrors { last_hour: 0, new: 0 }),
            health: Some(vec![health(true)]),
            crashes: Some(0),
            services: Some(vec![("Spooler".into(), ServiceState::Running)]),
            web: Some(Some(0.045)),
            commit: used(43, 100),
            ..Default::default()
        };
        let bad = Readings {
            cpu_limit: Some(85.0),
            net_errors: Some(super::NetErrors { last_hour: 3, new: 0 }),
            health: Some(vec![health(true), health(false)]),
            crashes: Some(1),
            services: Some(vec![
                ("A".into(), ServiceState::Running),
                ("Spooler".into(), ServiceState::Stopped),
            ]),
            web: Some(None),
            commit: used(90, 100),
            ..Default::default()
        };
        use Metric::*;
        let metrics = [Throttle, NetErrors, Smart, Crashes, Services, Web, Commit];
        assert_eq!(
            metrics.map(|m| says(m, &ok)),
            [
                "THROTTLE OK",
                "NET ERRORS 0",
                "DRIVES OK",
                "CRASHES 0",
                "SERVICES OK",
                "WEB 45 ms",
                "COMMIT 43 / 100%"
            ]
        );
        assert_eq!(
            metrics.map(|m| says(m, &bad)),
            [
                "THROTTLE 85% speed !",
                "NET ERRORS 3 !",
                "DRIVES WDC  WDBNCE0010… !",
                "CRASHES 1 !",
                "SERVICES Spooler stopped !",
                "WEB down !",
                "COMMIT 90 / 100% !"
            ]
        );
        let missing = vec![("NoSuchService".to_string(), ServiceState::Missing)];
        let r = Readings { services: Some(missing), ..Default::default() };
        assert_eq!(says(Services, &r), "SERVICES NoSuchSe… missing !");
    }

    #[test]
    fn a_mac_is_only_throttled_once_it_is_hot() {
        let heat = |h| says(Metric::Throttle, &Readings { heat: Some(h), ..Default::default() });
        assert_eq!(heat(Heat::Nominal), "THROTTLE OK");
        assert_eq!(heat(Heat::Fair), "THROTTLE OK");
        assert_eq!(heat(Heat::Serious), "THROTTLE Hot !");
        assert_eq!(heat(Heat::Critical), "THROTTLE Very hot !");
    }

    #[test]
    fn uptime_and_top_apps_never_turn_amber() {
        let r = Readings {
            uptime_seconds: Some(400.0 * 86_400.0 + 3.5 * 3600.0),
            top_cpu: Some(("a-very-long-app-name".into(), 100.0)),
            top_ram: Some(("chrome".into(), 30.0 * GIB)),
            ..Default::default()
        };
        assert_eq!(says(Metric::Uptime, &r), "UPTIME 400d 3h");
        assert_eq!(says(Metric::TopCpu, &r), "TOP CPU a-very-long… 100%");
        assert_eq!(says(Metric::TopRam, &r), "TOP RAM chrome 30.0 GB");
        assert_eq!(format_duration(59.0 * 60.0), "59m");
        assert_eq!(format_duration(4.2 * 3600.0), "4h 12m");
    }

    #[test]
    fn old_and_absent_backups_turn_amber() {
        let hours = |h: u64| Readings {
            backup: Some(Backup::Newest(SystemTime::now() - Duration::from_secs(h * 3600))),
            ..Default::default()
        };
        assert_eq!(says(Metric::Backup, &hours(5)), "BACKUP 5h 0m");
        assert_eq!(says(Metric::Backup, &hours(50)), "BACKUP 2d 2h !");
        let none = Readings { backup: Some(Backup::NotFound), ..Default::default() };
        assert_eq!(says(Metric::Backup, &none), "BACKUP none !");
    }

    #[test]
    fn throughput_is_never_high_and_drops_its_decimal() {
        let r = Readings {
            net: Some(Throughput { down: 117_600_000.0, up: 99_960_000.0 }),
            ..Default::default()
        };
        assert_eq!(says(Metric::Net, &r), "NET ↓ 118 ↑ 100 MB/s");
    }

    #[test]
    fn history_keeps_sixty_and_ends_at_the_right_edge() {
        let mut h = History::default();
        for i in 0..75 {
            h.push(Some(i as f64));
        }
        let s = h.segments((0.0, 74.0));
        assert_eq!(s[0].len(), 60);
        assert_eq!(s[0][0], (0.0, 15.0 / 74.0));
        assert_eq!(s[0][59], (1.0, 1.0));
    }

    #[test]
    fn history_breaks_where_unavailable() {
        let mut h = History::default();
        for v in [Some(1.0), Some(2.0), None, Some(3.0)] {
            h.push(v);
        }
        let lengths: Vec<_> = h.segments((0.0, 10.0)).iter().map(Vec::len).collect();
        assert_eq!(lengths, [2, 1]);
    }

    #[test]
    fn network_graph_has_a_floor_then_follows_the_peak() {
        let mut b = Board::new(&[Metric::Net]);
        let net = |down| Readings { net: Some(Throughput { down, up: 0.0 }), ..Default::default() };
        let graph = |b: &Board| b.rows(&LIMITS).remove(0).graph.unwrap();
        b.record(net(10_000.0));
        assert!(graph(&b)[0][0].1 < 0.02);
        b.record(net(50_000_000.0));
        assert_eq!(graph(&b)[0][1].1, 1.0);
    }
}
