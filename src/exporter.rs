//! Writes Readings in Prometheus' text format.

use crate::metrics::{Disk, Readings};
use std::{collections::BTreeMap, fmt::Write};

/// Counters since 5cMonitor started. Prometheus works out rates from these, so nothing that
/// happens between two of its visits is missed.
#[derive(Default)]
pub struct Totals {
    received: f64,
    sent: f64,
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
        for d in r.disks.iter().flatten() {
            let total = self.disks.entry(d.name.clone()).or_default();
            total.busy_seconds += d.load / 100.0 * seconds;
            total.reads += d.reads * seconds;
            total.writes += d.writes * seconds;
        }
    }

    /// Unavailable Metrics are left out, as Prometheus expects.
    pub fn render(&self, r: &Readings) -> String {
        let mut out = Page::default();
        out.metric("build_info", "gauge", "The version of 5cMonitor.");
        out.sample("build_info", &[("version", env!("CARGO_PKG_VERSION"))], 1.0);

        out.gauge("cpu_utilization_ratio", "CPU load, from 0 to 1.", r.cpu.map(|v| v / 100.0));
        out.gauge("memory_used_bytes", "Memory in use.", r.ram.map(|m| m.used as f64));
        out.gauge("memory_total_bytes", "Memory installed.", r.ram.map(|m| m.total as f64));
        out.gauge("gpu_utilization_ratio", "GPU load, from 0 to 1.", r.gpu.map(|v| v / 100.0));
        out.gauge("gpu_memory_used_bytes", "GPU memory in use.", r.vram.map(|m| m.used as f64));
        out.gauge("gpu_memory_total_bytes", "GPU memory installed.", r.vram.map(|m| m.total as f64));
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
            if !disks.is_empty() {
                out.metric(name, kind, help);
            }
            for d in disks {
                out.sample(name, &[("disk", &d.name)], value(d));
            }
        };
        each(
            "disk_utilization_ratio",
            "gauge",
            "Share of the last second the disk was busy, from 0 to 1.",
            &|d| d.load / 100.0,
        );
        each("disk_busy_seconds_total", "counter", "Time the disk was busy since 5cMonitor started.", &|d| {
            total(d).busy_seconds
        });
        each("disk_reads_total", "counter", "Reads completed since 5cMonitor started.", &|d| {
            total(d).reads.round()
        });
        each("disk_writes_total", "counter", "Writes completed since 5cMonitor started.", &|d| {
            total(d).writes.round()
        });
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{Throughput, Used};

    fn disk(name: &str, load: f64, reads: f64, writes: f64) -> Disk {
        Disk { name: name.into(), load, reads, writes }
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
        };
        let page = Totals::default().render(&r);
        assert!(page.contains(r#"{disk="a\"b\\c"}"#));
        assert!(page.contains("fivecmonitor_cpu_utilization_ratio 0.125\n"));
        for line in page.lines().filter(|l| !l.starts_with('#')) {
            let name = line.split(['{', ' ']).next().unwrap();
            assert_eq!(page.matches(&format!("# TYPE {name} ")).count(), 1, "{name}");
        }
    }
}
