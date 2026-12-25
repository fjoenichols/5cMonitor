//! Metrics, their Histories, and how Readings are written on the Card.

use std::collections::VecDeque;

pub const HISTORY_LEN: usize = 60;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MB: f64 = 1_000_000.0;
/// The network graph never zooms in further than this, so background chatter stays flat.
const MIN_THROUGHPUT_SCALE: f64 = MB;
/// Likewise for disk operations a second.
const MIN_IOPS_SCALE: f64 = 100.0;
const TEMPERATURE_RANGE: (f64, f64) = (20.0, 100.0);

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

#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    /// Windows' number for the disk and its drive letters, such as "1 C:".
    pub name: String,
    /// The share of time it was busy, in %.
    pub load: f64,
    /// Operations a second.
    pub reads: f64,
    pub writes: f64,
}

/// Every Metric's Reading at one moment. `None` means Unavailable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    pub cpu: Option<f64>,
    pub ram: Option<Used>,
    pub gpu: Option<f64>,
    pub vram: Option<Used>,
    pub temperature: Option<f64>,
    pub net: Option<Throughput>,
    pub disks: Option<Vec<Disk>>,
}

impl Readings {
    /// The busiest disk's load. An average would hide one disk that can't keep up.
    fn disk_load(&self) -> Option<f64> {
        self.disks.as_ref()?.iter().map(|d| d.load).reduce(f64::max)
    }

    /// Reads and writes a second, across all disks.
    fn iops(&self) -> Option<(f64, f64)> {
        let disks = self.disks.as_ref().filter(|d| !d.is_empty())?;
        Some(disks.iter().fold((0.0, 0.0), |(r, w), d| (r + d.reads, w + d.writes)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    pub load: f64,
    pub memory: f64,
    pub temperature: f64,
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

pub const ROWS: usize = 8;

/// One line of the Card, ready to draw.
pub struct Row {
    pub label: &'static str,
    pub value: String,
    /// What follows the value: the most this Metric can reach. Empty if it has no fixed limit.
    pub capacity: String,
    pub high: bool,
    pub graph: Vec<Vec<(f32, f32)>>,
}

#[derive(Default)]
pub struct Board {
    latest: Readings,
    history: [History; ROWS],
}

impl Board {
    pub fn record(&mut self, r: Readings) {
        let values = [
            r.cpu,
            r.ram.map(Used::percent),
            r.gpu,
            r.vram.map(Used::percent),
            r.temperature,
            r.disk_load(),
            r.iops().map(|(reads, writes)| reads + writes),
            r.net.map(|n| n.down + n.up),
        ];
        for (history, value) in self.history.iter_mut().zip(values) {
            history.push(value);
        }
        self.latest = r;
    }

    pub fn latest(&self) -> &Readings {
        &self.latest
    }

    pub fn rows(&self, limits: Thresholds) -> [Row; ROWS] {
        let r = &self.latest;
        let at_least = |v: Option<f64>, limit: f64| v.is_some_and(|v| v >= limit);
        let percent = (0.0, 100.0);
        let iops_scale = (0.0, self.history[6].peak().max(MIN_IOPS_SCALE));
        let net_scale = (0.0, self.history[7].peak().max(MIN_THROUGHPUT_SCALE));
        let row = |i: usize, label, text: Option<(String, String)>, high, range| {
            let (value, capacity) = text.unwrap_or_else(|| ("–".into(), String::new()));
            Row { label, value, capacity, high, graph: self.history[i].segments(range) }
        };
        let (ram, vram) = (r.ram.map(Used::percent), r.vram.map(Used::percent));
        let plain = |text: String| (text, String::new());
        [
            row(0, "CPU", r.cpu.map(format_percent), at_least(r.cpu, limits.load), percent),
            row(1, "RAM", r.ram.map(format_gb), at_least(ram, limits.memory), percent),
            row(2, "GPU", r.gpu.map(format_percent), at_least(r.gpu, limits.load), percent),
            row(3, "VRAM", r.vram.map(format_gb), at_least(vram, limits.memory), percent),
            row(
                4,
                "TEMP",
                r.temperature.map(|t| plain(format!("{t:.0}°"))),
                at_least(r.temperature, limits.temperature),
                TEMPERATURE_RANGE,
            ),
            row(5, "DISK", r.disk_load().map(format_percent), at_least(r.disk_load(), limits.load), percent),
            row(6, "IOPS", r.iops().map(|n| plain(format_iops(n))), false, iops_scale),
            row(7, "NET", r.net.map(|n| plain(format_throughput(n))), false, net_scale),
        ]
    }
}

/// The Reading, then its Capacity.
fn format_percent(v: f64) -> (String, String) {
    (format!("{v:.0}"), " / 100%".into())
}

/// Windows and nvidia-smi both count in binary units, whatever they call them.
fn format_gb(m: Used) -> (String, String) {
    (format!("{:.1}", m.used as f64 / GIB), format!(" / {:.0} GB", m.total as f64 / GIB))
}

fn format_iops((reads, writes): (f64, f64)) -> String {
    let n = |v: f64| if v < 9999.5 { format!("{v:.0}") } else { format!("{:.0}k", v / 1000.0) };
    format!("R {}  W {}", n(reads), n(writes))
}

fn format_throughput(t: Throughput) -> String {
    let n = |bytes: f64| {
        let mb = bytes / MB;
        if mb < 99.95 { format!("{mb:.1}") } else { format!("{mb:.0}") }
    };
    format!("↓ {} ↑ {} MB/s", n(t.down), n(t.up))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Thresholds = Thresholds { load: 90.0, memory: 90.0, temperature: 80.0 };
    const G: u64 = 1 << 30;

    fn rows(r: Readings) -> [Row; ROWS] {
        let mut b = Board::default();
        b.record(r);
        b.rows(LIMITS)
    }

    fn disk(load: f64, reads: f64, writes: f64) -> Disk {
        Disk { name: "0 C:".into(), load, reads, writes }
    }

    #[test]
    fn one_busy_disk_is_not_averaged_away() {
        let r = rows(Readings {
            disks: Some(vec![disk(1.0, 0.0, 0.0), disk(97.0, 480_000.0, 9999.0)]),
            ..Default::default()
        });
        assert_eq!((r[5].value.as_str(), r[5].high), ("97", true));
        assert_eq!((r[6].value.as_str(), r[6].high), ("R 480k  W 9999", false));
        assert_eq!(rows(Readings { disks: Some(vec![]), ..Default::default() })[5].value, "–");
    }

    #[test]
    fn writes_readings_as_agreed() {
        let r = rows(Readings {
            cpu: Some(23.4),
            ram: Some(Used { used: 142 * G / 10, total: 32 * G }),
            gpu: Some(5.0),
            vram: Some(Used { used: 11 * G / 10, total: 16 * G }),
            temperature: Some(38.0),
            net: Some(Throughput { down: 2_400_000.0, up: 300_000.0 }),
            disks: Some(vec![disk(12.0, 300.0, 40.0), disk(3.0, 41.0, 5.0)]),
        });
        let text: Vec<_> = r.iter().map(|r| format!("{} {}{}", r.label, r.value, r.capacity)).collect();
        assert_eq!(
            text,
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
    fn unavailable_is_never_shown_as_zero() {
        let r = rows(Readings::default());
        assert!(r.iter().all(|r| r.value == "–" && r.capacity.is_empty() && !r.high && r.graph.is_empty()));
        assert_eq!(rows(Readings { cpu: Some(0.0), ..Default::default() })[0].value, "0");
    }

    #[test]
    fn high_starts_exactly_at_the_threshold() {
        let high = |cpu, temp| {
            let r = rows(Readings { cpu: Some(cpu), temperature: Some(temp), ..Default::default() });
            (r[0].high, r[4].high)
        };
        assert_eq!(high(89.9, 79.0), (false, false));
        assert_eq!(high(90.0, 80.0), (true, true));
    }

    #[test]
    fn throughput_is_never_high() {
        let r = rows(Readings { net: Some(Throughput { down: 1e12, up: 1e12 }), ..Default::default() });
        assert!(!r[7].high);
    }

    #[test]
    fn large_throughput_drops_the_decimal() {
        assert_eq!(
            format_throughput(Throughput { down: 117_600_000.0, up: 99_960_000.0 }),
            "↓ 118 ↑ 100 MB/s"
        );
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
        let mut b = Board::default();
        let net = |down| Readings { net: Some(Throughput { down, up: 0.0 }), ..Default::default() };
        b.record(net(10_000.0));
        assert!(b.rows(LIMITS)[7].graph[0][0].1 < 0.02);
        b.record(net(50_000_000.0));
        assert_eq!(b.rows(LIMITS)[7].graph[0][1].1, 1.0);
    }
}
