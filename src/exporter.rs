//! Writes Readings in Prometheus' text format.

use crate::metrics::{Backup, Disk, Readings, ServiceState};
use std::{collections::BTreeMap, fmt::Write, time::SystemTime};

/// Counters since 5cMonitor started. Prometheus works out rates from these, so nothing that
/// happens between two of its visits is missed.
#[derive(Default)]
pub struct Totals {
    received: f64,
    sent: f64,
    network_errors: u64,
    disks: BTreeMap<String, DiskTotals>,
}

#[derive(Clone, Copy, Default)]
struct DiskTotals {
    busy_seconds: f64,
    reads: f64,
    writes: f64,
}

impl Totals {
    /// Adds Readings that describe the last `seconds`.
    pub fn add(&mut self, r: &Readings, seconds: f64) {
        if let Some(net) = r.net {
            self.received += net.down * seconds;
            self.sent += net.up * seconds;
        }
        self.network_errors += r.net_errors.map_or(0, |e| e.new);
        for d in r.disks.iter().flatten() {
            let total = self.disks.entry(d.name.clone()).or_default();
            total.busy_seconds += d.load.unwrap_or(0.0) / 100.0 * seconds;
            total.reads += d.reads * seconds;
            total.writes += d.writes * seconds;
        }
    }

    /// Unavailable Metrics are left out, as Prometheus expects. So are the busiest apps: their names
    /// are private, and each would start a new series.
    pub fn render(&self, r: &Readings) -> String {
        let mut out = Page::default();
        out.metric("build_info", "gauge", "The version of 5cMonitor.");
        out.sample("build_info", &[("version", env!("CARGO_PKG_VERSION"))], 1.0);

        out.gauge("cpu_utilization_ratio", "CPU load, from 0 to 1.", r.cpu.map(|v| v / 100.0));
        out.gauge("memory_used_bytes", "Memory in use.", r.ram.map(|m| m.used as f64));
        out.gauge("memory_total_bytes", "Memory installed.", r.ram.map(|m| m.total as f64));
        out.gauge("gpu_utilization_ratio", "GPU load, from 0 to 1.", r.gpu.map(|v| v / 100.0));
        out.gauge("gpu_memory_used_bytes", "GPU memory in use.", r.vram.map(|m| m.used as f64));
        let help =
            "Memory the GPU can use. Where it shares the computer's memory, as on a Mac, that is all of it.";
        out.gauge("gpu_memory_total_bytes", help, r.vram.map(|m| m.total as f64));
        out.gauge("gpu_temperature_celsius", "GPU temperature.", r.temperature);

        if r.net.is_some() {
            let help = "Bytes received by physical adapters since 5cMonitor started.";
            out.metric("network_receive_bytes_total", "counter", help);
            out.sample("network_receive_bytes_total", &[], self.received.round());
            let help = "Bytes sent by physical adapters since 5cMonitor started.";
            out.metric("network_transmit_bytes_total", "counter", help);
            out.sample("network_transmit_bytes_total", &[], self.sent.round());
        }

        let disks = r.disks.as_deref().unwrap_or_default();
        let total = |d: &Disk| self.disks.get(&d.name).copied().unwrap_or_default();
        let mut each = |name, kind, help, value: &dyn Fn(&Disk) -> f64| {
            let mut described = false;
            for d in disks {
                let v = value(d);
                if v.is_nan() {
                    continue;
                }
                if !std::mem::replace(&mut described, true) {
                    out.metric(name, kind, help);
                }
                out.sample(name, &[("disk", &d.name)], v);
            }
        };
        each(
            "disk_utilization_ratio",
            "gauge",
            "Share of the last second the disk was busy, from 0 to 1.",
            &|d| d.load.map_or(f64::NAN, |v| v / 100.0),
        );
        each("disk_busy_seconds_total", "counter", "Time the disk was busy since 5cMonitor started.", &|d| {
            if d.load.is_some() { total(d).busy_seconds } else { f64::NAN }
        });
        each("disk_reads_total", "counter", "Reads completed since 5cMonitor started.", &|d| {
            total(d).reads.round()
        });
        each("disk_writes_total", "counter", "Writes completed since 5cMonitor started.", &|d| {
            total(d).writes.round()
        });
        each(
            "disk_latency_seconds",
            "gauge",
            "Average time for one read or write over the last 10 seconds.",
            &|d| d.latency.unwrap_or(f64::NAN),
        );

        let bit = |on: bool| if on { 1.0 } else { 0.0 };
        let cores = r.cores.iter().flatten().map(|(core, load)| (vec![("core", core.clone())], load / 100.0));
        out.gauges("cpu_core_utilization_ratio", "Load of each CPU core, from 0 to 1.", cores);
        let help = "Speed the CPU is allowed, from 0 to 1. Below 1 it is held back by heat or power limits.";
        out.gauge("cpu_performance_limit_ratio", help, r.cpu_limit.map(|v| v / 100.0));
        let heat = r.heat.map(|h| h as u8 as f64);
        out.gauge(
            "thermal_state",
            "0 nominal, 1 fair, 2 serious or 3 critical. From 2, macOS slows down.",
            heat,
        );
        out.gauge("memory_committed_bytes", "Memory promised to apps.", r.commit.map(|c| c.used as f64));
        let help = "Most memory that can be promised to apps.";
        out.gauge("memory_commit_limit_bytes", help, r.commit.map(|c| c.total as f64));
        out.gauge("uptime_seconds", "Time since the last restart.", r.uptime_seconds);
        let help = "Unexpected shutdowns in the last 7 days.";
        out.gauge("unexpected_shutdowns", help, r.crashes.map(f64::from));

        let drives = || r.drives.iter().flatten().map(|d| (vec![("drive", d.name.clone())], d.space));
        let used = drives().map(|(labels, space)| (labels, space.used as f64));
        out.gauges("drive_used_bytes", "Space in use on each fixed drive.", used);
        let total = drives().map(|(labels, space)| (labels, space.total as f64));
        out.gauges("drive_total_bytes", "Size of each fixed drive.", total);
        let health = r.health.iter().flatten().map(|h| {
            // The same label as the other disk metrics, if they are there to match.
            let same = disks.iter().find(|d| d.name.split(' ').next() == Some(&h.id));
            let disk = same.map_or(h.id.clone(), |d| d.name.clone());
            (vec![("disk", disk), ("model", h.model.clone())], bit(h.healthy))
        });
        out.gauges("disk_healthy", "1 if the system considers the disk healthy, or 0.", health);

        if let Some(p) = r.ping {
            let to = |target: &str, v: f64| (vec![("target", target.to_string())], v);
            let mut replies = vec![("internet", p.internet)];
            replies.extend(p.router.map(|reply| ("router", reply)));
            let times = replies.iter().filter_map(|(target, reply)| Some(to(target, (*reply)?)));
            out.gauges("ping_seconds", "Time to answer the last ping.", times);
            let up = replies.iter().map(|(target, reply)| to(target, bit(reply.is_some())));
            out.gauges("ping_success", "1 if the last ping was answered, or 0.", up);
            let help = "Share of pings to the internet lost over the last 5 minutes, from 0 to 1.";
            out.gauge("ping_loss_ratio", help, Some(p.loss / 100.0));
        }
        if r.net_errors.is_some() {
            let help = "Errors and dropped packets on physical adapters since 5cMonitor started.";
            out.metric("network_errors_total", "counter", help);
            out.sample("network_errors_total", &[], self.network_errors as f64);
        }

        let services = r
            .services
            .iter()
            .flatten()
            .map(|(name, state)| (vec![("service", name.clone())], bit(*state == ServiceState::Running)));
        out.gauges("service_running", "1 if the watched service is running, or 0.", services);
        out.gauge("web_up", "1 if the watched web address works, or 0.", r.web.map(|w| bit(w.is_some())));
        out.gauge("web_response_seconds", "Time for the watched web address to answer.", r.web.flatten());
        let newest = r.backup.map(|b| match b {
            Backup::Newest(at) => {
                at.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as f64
            }
            Backup::NotFound => 0.0,
        });
        let help = "When the newest backup file changed, as a Unix time, or 0 if there is none.";
        out.gauge("backup_newest_timestamp_seconds", help, newest);
        out.0
    }
}

/// Metric names can't start with a digit, so "5c" is spelled out.
const PREFIX: &str = "fivecmonitor_";

#[derive(Default)]
struct Page(String);

impl Page {
    fn metric(&mut self, name: &str, kind: &str, help: &str) {
        let _ = writeln!(self.0, "# HELP {PREFIX}{name} {help}\n# TYPE {PREFIX}{name} {kind}");
    }

    fn sample(&mut self, name: &str, labels: &[(&str, &str)], value: f64) {
        let labels: Vec<String> = labels
            .iter()
            .map(|(k, v)| {
                let v = v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
                format!("{k}=\"{v}\"")
            })
            .collect();
        let labels = if labels.is_empty() { String::new() } else { format!("{{{}}}", labels.join(",")) };
        let _ = writeln!(self.0, "{PREFIX}{name}{labels} {value}");
    }

    fn gauge(&mut self, name: &str, help: &str, value: Option<f64>) {
        if let Some(v) = value {
            self.metric(name, "gauge", help);
            self.sample(name, &[], v);
        }
    }

    fn gauges(
        &mut self,
        name: &str,
        help: &str,
        samples: impl Iterator<Item = (Vec<(&'static str, String)>, f64)>,
    ) {
        for (i, (labels, value)) in samples.enumerate() {
            if i == 0 {
                self.metric(name, "gauge", help);
            }
            let labels: Vec<_> = labels.iter().map(|(k, v)| (*k, v.as_str())).collect();
            self.sample(name, &labels, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{Drive, Fault, Health, Heat, NetErrors, Ping, Throughput, Used};
    use std::time::Duration;

    fn disk(name: &str, load: f64, reads: f64, writes: f64) -> Disk {
        Disk { name: name.into(), load: Some(load), reads, writes, latency: None }
    }

    #[test]
    fn counters_add_up_over_real_time() {
        let mut t = Totals::default();
        let r = Readings {
            net: Some(Throughput { down: 1000.0, up: 10.0 }),
            disks: Some(vec![disk("1 C:", 50.0, 100.0, 20.0)]),
            ..Default::default()
        };
        t.add(&r, 1.0);
        t.add(&r, 2.0);
        let page = t.render(&r);
        for line in [
            "fivecmonitor_network_receive_bytes_total 3000",
            "fivecmonitor_network_transmit_bytes_total 30",
            "fivecmonitor_disk_utilization_ratio{disk=\"1 C:\"} 0.5",
            "fivecmonitor_disk_busy_seconds_total{disk=\"1 C:\"} 1.5",
            "fivecmonitor_disk_reads_total{disk=\"1 C:\"} 300",
            "fivecmonitor_disk_writes_total{disk=\"1 C:\"} 60",
        ] {
            assert!(page.lines().any(|l| l == line), "{line} missing from\n{page}");
        }
    }

    #[test]
    fn unavailable_metrics_are_left_out() {
        let page = Totals::default().render(&Readings::default());
        let samples: Vec<_> = page.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(samples.len(), 1, "{page}");
        assert!(samples[0].starts_with("fivecmonitor_build_info{version="));
    }

    #[test]
    fn a_disk_that_comes_back_does_not_restart_its_counters() {
        let mut t = Totals::default();
        let with = Readings { disks: Some(vec![disk("2 E:", 0.0, 5.0, 0.0)]), ..Default::default() };
        t.add(&with, 1.0);
        let without = Readings { disks: Some(vec![]), ..Default::default() };
        t.add(&without, 1.0);
        assert!(!t.render(&without).contains("disk"));
        t.add(&with, 1.0);
        assert!(t.render(&with).contains("disk_reads_total{disk=\"2 E:\"} 10\n"));
    }

    #[test]
    fn every_sample_is_described_and_labels_are_escaped() {
        let m = Used { used: 1, total: 2 };
        let r = Readings {
            cpu: Some(12.5),
            ram: Some(m),
            gpu: Some(1.0),
            vram: Some(m),
            temperature: Some(38.0),
            net: Some(Throughput { down: 0.0, up: 0.0 }),
            disks: Some(vec![disk("a\"b\\c", 0.0, 0.0, 0.0)]),
            ..everything()
        };
        let page = Totals::default().render(&r);
        assert!(page.contains(r#"{disk="a\"b\\c"}"#));
        assert!(page.contains("fivecmonitor_cpu_utilization_ratio 0.125\n"));
        for line in page.lines().filter(|l| !l.starts_with('#')) {
            let name = line.split(['{', ' ']).next().unwrap();
            assert_eq!(page.matches(&format!("# TYPE {name} ")).count(), 1, "{name}");
        }
    }

    #[test]
    fn a_router_that_was_not_asked_is_left_out() {
        let page = |router| {
            let ping = Ping { internet: Some(0.03), router, fault: None, loss: 0.0 };
            Totals::default().render(&Readings { ping: Some(ping), ..Default::default() })
        };
        assert!(!page(None).contains("router"));
        assert!(page(None).contains("ping_success{target=\"internet\"} 1\n"));
        assert!(page(Some(None)).contains("ping_success{target=\"router\"} 0\n"));
        assert!(page(Some(Some(0.001))).contains("ping_success{target=\"router\"} 1\n"));
    }

    #[test]
    fn a_disk_that_does_not_say_how_busy_it_is_still_counts_operations() {
        let mut t = Totals::default();
        let quiet = Disk { load: None, ..disk("disk0", 0.0, 5.0, 0.0) };
        let r = Readings { disks: Some(vec![quiet]), heat: Some(Heat::Serious), ..Default::default() };
        t.add(&r, 1.0);
        let page = t.render(&r);
        assert!(page.contains("disk_reads_total{disk=\"disk0\"} 5\n"));
        assert!(!page.contains("busy") && !page.contains("disk_utilization"));
        assert!(page.contains("\nfivecmonitor_thermal_state 2\n"));
    }

    fn everything() -> Readings {
        let slow = Disk { latency: Some(0.0125), ..disk("0 D:", 0.0, 0.0, 0.0) };
        Readings {
            disks: Some(vec![slow, disk("1 C:", 0.0, 0.0, 0.0)]),
            cores: Some(vec![("0,0".into(), 50.0), ("0,1".into(), 100.0)]),
            cpu_limit: Some(85.0),
            commit: Some(Used { used: 3, total: 4 }),
            net_errors: Some(NetErrors { last_hour: 9, new: 2 }),
            uptime_seconds: Some(60.0),
            drives: Some(vec![Drive { name: "C:".into(), space: Used { used: 5, total: 10 } }]),
            health: Some(vec![Health { id: "1".into(), model: "WDS".into(), healthy: false }]),
            ping: Some(Ping {
                internet: None,
                router: Some(Some(0.001)),
                fault: Some(Fault::Internet),
                loss: 25.0,
            }),
            crashes: Some(8),
            top_cpu: Some(("private-app".into(), 50.0)),
            top_ram: Some(("private-app".into(), 50.0)),
            services: Some(vec![("Spooler".into(), ServiceState::Stopped)]),
            web: Some(None),
            backup: Some(Backup::Newest(SystemTime::UNIX_EPOCH + Duration::from_secs(1000))),
            ..Default::default()
        }
    }

    #[test]
    fn the_newer_metrics_use_base_units_and_labels() {
        let (r, mut t) = (everything(), Totals::default());
        t.add(&r, 1.0);
        t.add(&r, 1.0);
        let page = t.render(&r);
        for line in [
            r#"cpu_core_utilization_ratio{core="0,1"} 1"#,
            "cpu_performance_limit_ratio 0.85",
            "memory_committed_bytes 3",
            "network_errors_total 4",
            r#"drive_used_bytes{drive="C:"} 5"#,
            r#"disk_latency_seconds{disk="0 D:"} 0.0125"#,
            r#"disk_healthy{disk="1 C:",model="WDS"} 0"#,
            r#"ping_success{target="internet"} 0"#,
            r#"ping_seconds{target="router"} 0.001"#,
            "ping_loss_ratio 0.25",
            "unexpected_shutdowns 8",
            r#"service_running{service="Spooler"} 0"#,
            "web_up 0",
            "backup_newest_timestamp_seconds 1000",
        ] {
            assert!(page.contains(&format!("\nfivecmonitor_{line}\n")), "{line} missing from\n{page}");
        }
        for absent in ["private-app", r#"latency_seconds{disk="1 C:"}"#, "web_response", "NaN"] {
            assert!(!page.contains(absent), "{absent} in\n{page}");
        }
    }
}
