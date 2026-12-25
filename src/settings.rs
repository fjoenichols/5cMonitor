//! The user's settings file, and the hotkey syntax inside it.

use crate::metrics::{Metric, Thresholds};
use serde::Deserialize;
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
};

macro_rules! show_block {
    () => {
        r#"# What the card shows, top to bottom. Remove the # to add a line, or put one in front to hide it.
show = [
  "cpu",          # CPU load
  "ram",          # RAM in use
  "gpu",          # GPU load
  "temp",         # GPU temperature
  "space",        # Fullest drive, in % used
  "latency",      # Slowest disk's response time
  "ping",         # Internet response time

  # "vram",       # GPU memory in use
  # "disk",       # How busy the disk is
  # "iops",       # Disk reads and writes per second
  # "net",        # Network traffic
  # "cpu_core",   # Busiest single CPU core
  # "throttle",   # CPU being slowed down by heat or power limits
  # "commit",     # Memory promised to apps, in % of the limit
  # "loss",       # Lost pings, in %
  # "net_errors", # Network errors and dropped packets
  # "smart",      # Drive health
  # "uptime",     # Time since the last restart
  # "crashes",    # Unexpected shutdowns in the last 7 days
  # "top_cpu",    # App using the most CPU
  # "top_ram",    # App using the most RAM
  # "services",   # Watched services that are stopped (set watch_services)
  # "web",        # Watched web address (set watch_url)
  # "backup",     # Age of the newest backup file (set backup_folder)
]
"#
    };
}

pub const DEFAULT_FILE: &str = concat!(
    r#"# 5cMonitor settings. Changes apply as soon as you save this file.

# Brings the card in front of your windows, and sends it back.
hotkey = "Ctrl+Alt+M"

# How solid the card is, from 0.1 to 1.0.
resting_opacity = 0.6
focused_opacity = 0.95

"#,
    show_block!(),
    r#"
# When a number turns amber.
amber_load = 90          # CPU, busiest core, GPU and disk, in %
amber_memory = 90        # RAM and VRAM, in % of the total
amber_temperature = 80   # in degrees C
amber_space = 90         # fullest drive, in % used
amber_latency = 20       # in milliseconds
amber_ping = 150         # in milliseconds
amber_loss = 2           # in %
amber_commit = 90        # in % of the limit

# What some of the lines watch.
ping_target = "1.1.1.1"  # what "ping" and "loss" test
ping_interval = 5        # in seconds, from 1 to 300
# watch_services = ["Spooler"]
# watch_url = "http://localhost:8080"
# backup_folder = 'D:\Backups'
# amber_backup = 36      # in hours

# Where Prometheus can read the metrics, once "Prometheus endpoint" is ticked in the tray menu.
# 127.0.0.1 is this PC only. Use 0.0.0.0 to let other computers on your network read them too,
# which also needs a password or mTLS from below.
endpoint_address = "127.0.0.1:15055"

# Password. Set it from the tray menu, which fills in the hash. Don't type a password here.
# endpoint_user = "prometheus"
# endpoint_password_hash = ""

# HTTPS. Both files are PEM. The certificate file can include the full chain.
# endpoint_tls_cert = 'C:\certs\5cmonitor.crt'
# endpoint_tls_key = 'C:\certs\5cmonitor.key'

# mTLS: only accept clients with a certificate signed by this CA. Needs HTTPS.
# endpoint_client_ca = 'C:\certs\clients-ca.crt'
"#
);

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub hotkey: String,
    pub resting_opacity: f32,
    pub focused_opacity: f32,
    /// As written. `shown` turns it into Metrics.
    pub show: Option<Vec<String>>,
    pub amber_load: f64,
    pub amber_memory: f64,
    pub amber_temperature: f64,
    pub amber_space: f64,
    pub amber_latency: f64,
    pub amber_ping: f64,
    pub amber_loss: f64,
    pub amber_commit: f64,
    pub amber_backup: f64,
    pub ping_target: String,
    /// Seconds.
    pub ping_interval: u64,
    pub watch_services: Vec<String>,
    pub watch_url: Option<String>,
    pub backup_folder: Option<PathBuf>,
    pub endpoint_address: SocketAddr,
    pub endpoint_user: Option<String>,
    pub endpoint_password_hash: Option<String>,
    pub endpoint_tls_cert: Option<PathBuf>,
    pub endpoint_tls_key: Option<PathBuf>,
    pub endpoint_client_ca: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "Ctrl+Alt+M".into(),
            resting_opacity: 0.6,
            focused_opacity: 0.95,
            show: None,
            amber_load: 90.0,
            amber_memory: 90.0,
            amber_temperature: 80.0,
            amber_space: 90.0,
            amber_latency: 20.0,
            amber_ping: 150.0,
            amber_loss: 2.0,
            amber_commit: 90.0,
            amber_backup: 36.0,
            ping_target: "1.1.1.1".into(),
            ping_interval: 5,
            watch_services: vec![],
            watch_url: None,
            backup_folder: None,
            endpoint_address: (Ipv4Addr::LOCALHOST, 15055).into(),
            endpoint_user: None,
            endpoint_password_hash: None,
            endpoint_tls_cert: None,
            endpoint_tls_key: None,
            endpoint_client_ca: None,
        }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Result<Self, String> {
        // Notepad may save with a byte-order mark.
        let text = text.trim_start_matches('\u{feff}');
        // Without the list of every valid setting, which wouldn't fit in a notification.
        let explain = |e: toml::de::Error| e.message().split(", expected one of").next().map(String::from);
        let s: Self = toml::from_str(text).map_err(|e| explain(e).unwrap_or_default())?;
        for (name, v) in [("resting_opacity", s.resting_opacity), ("focused_opacity", s.focused_opacity)] {
            if !(0.1..=1.0).contains(&v) {
                return Err(format!("{name} must be from 0.1 to 1.0"));
            }
        }
        if !(1..=300).contains(&s.ping_interval) {
            return Err("ping_interval must be from 1 to 300 seconds".into());
        }
        Hotkey::parse(&s.hotkey)?;
        Ok(s)
    }

    /// The Metrics on the Card, and a message about anything in `show` that was skipped.
    pub fn shown(&self) -> (Vec<Metric>, Option<String>) {
        let Some(names) = &self.show else { return (Metric::DEFAULT.into(), None) };
        let (mut shown, mut unknown) = (vec![], vec![]);
        for name in names {
            match Metric::from_name(name) {
                Some(m) if shown.contains(&m) => {}
                Some(m) => shown.push(m),
                None => unknown.push(format!("\"{name}\"")),
            }
        }
        let mut problem = (!unknown.is_empty())
            .then(|| format!("Skipped {} in show: there's no such metric.", unknown.join(", ")));
        if shown.is_empty() {
            shown = Metric::DEFAULT.into();
            problem = Some(problem.unwrap_or("The show list is empty.".into()) + " Showing the usual ones.");
        }
        (shown, problem)
    }

    /// Whether the endpoint has to restart to go from these settings to the others.
    pub fn same_endpoint(&self, other: &Self) -> bool {
        let parts = |s: &Self| {
            let password = (s.endpoint_user.clone(), s.endpoint_password_hash.clone());
            let tls = (s.endpoint_tls_cert.clone(), s.endpoint_tls_key.clone(), s.endpoint_client_ca.clone());
            (s.endpoint_address, password, tls)
        };
        parts(self) == parts(other)
    }

    pub fn thresholds(&self) -> Thresholds {
        Thresholds {
            load: self.amber_load,
            memory: self.amber_memory,
            temperature: self.amber_temperature,
            space: self.amber_space,
            latency_ms: self.amber_latency,
            ping_ms: self.amber_ping,
            loss: self.amber_loss,
            commit: self.amber_commit,
            backup_hours: self.amber_backup,
        }
    }
}

/// The settings file with the `show` block added, or `None` if it already has a `show` list.
/// Everything already in the file stays exactly as it was.
pub fn with_show_block(text: &str) -> Option<String> {
    if Settings::parse(text).ok()?.show.is_some() {
        return None;
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let gap = if text.ends_with('\n') { newline.to_string() } else { newline.repeat(2) };
    let added = format!("{text}{gap}{}", show_block!().replace('\n', newline));
    Settings::parse(&added).ok()?.show.is_some().then_some(added)
}

/// The settings file with the endpoint's user name and password hash set, or commented out again
/// if `None`. Every other line stays exactly as it was. Fails rather than risk damaging the file.
pub fn with_password(text: &str, password: Option<(&str, &str)>) -> Option<String> {
    let (user, hash) = password.unwrap_or(("prometheus", ""));
    let mark = if password.is_some() { "" } else { "# " };
    let mut out = text.to_string();
    for (key, value) in [("endpoint_user", user), ("endpoint_password_hash", hash)] {
        // A basic TOML string, so a user name with quotes or backslashes survives.
        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
        out = with_line(&out, key, &format!("{mark}{key} = \"{value}\""));
    }
    let mut expected = Settings::parse(text).ok()?;
    expected.endpoint_user = password.map(|(user, _)| user.into());
    expected.endpoint_password_hash = password.map(|(_, hash)| hash.into());
    (Settings::parse(&out).ok()? == expected).then_some(out)
}

/// Replaces the line that sets `key`, or else the one where it is commented out, or else adds one.
fn with_line(text: &str, key: &str, line: &str) -> String {
    let sets =
        |l: &str| l.trim_start().strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with('='));
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let found = lines
        .iter()
        .position(|l| sets(l))
        .or_else(|| lines.iter().position(|l| l.trim_start().strip_prefix('#').is_some_and(sets)));
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    match found {
        Some(at) => {
            let old = lines[at];
            let ending = &old[old.trim_end_matches(['\r', '\n']).len()..];
            [lines[..at].concat(), line.into(), ending.into(), lines[at + 1..].concat()].concat()
        }
        None => {
            let gap = if text.is_empty() || text.ends_with('\n') { "" } else { newline };
            format!("{text}{gap}{line}{newline}")
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Windows virtual-key code.
    pub key: u32,
}

impl Hotkey {
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = || format!("hotkey \"{text}\" isn't valid; try something like \"Ctrl+Alt+M\"");
        let mut h = Hotkey::default();
        for part in text.split('+').map(|p| p.trim().to_ascii_uppercase()) {
            match part.as_str() {
                "CTRL" => h.ctrl = true,
                "ALT" => h.alt = true,
                "SHIFT" => h.shift = true,
                "WIN" => h.win = true,
                key if h.key == 0 => h.key = key_code(key).ok_or_else(bad)?,
                _ => return Err(bad()),
            }
        }
        // A bare or Shift-only key would be swallowed in every other app.
        if h.key == 0 || !(h.ctrl || h.alt || h.win) { Err(bad()) } else { Ok(h) }
    }
}

fn key_code(key: &str) -> Option<u32> {
    if let [c @ (b'A'..=b'Z' | b'0'..=b'9')] = key.as_bytes() {
        return Some(*c as u32);
    }
    let n: u32 = key.strip_prefix('F')?.parse().ok()?;
    (1..=24).contains(&n).then_some(0x6F + n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file from before the show list, changed by its owner.
    const OLD: &str = "# mine\r\nhotkey = \"Ctrl+Alt+K\"  # K for card\r\n\r\namber_load = 75";

    #[test]
    fn the_file_we_write_matches_the_defaults() {
        let written = Settings::parse(DEFAULT_FILE).unwrap();
        assert_eq!(written.shown(), (Metric::DEFAULT.to_vec(), None));
        assert_eq!(Settings { show: None, ..written }, Settings::default());
    }

    #[test]
    fn every_commented_line_in_the_file_works_once_uncommented() {
        let is_option = |l: &str| l.starts_with("\"") || l.contains(" = ");
        let text: String = DEFAULT_FILE
            .lines()
            .map(|l| match l.trim_start().strip_prefix("# ") {
                Some(rest) if is_option(rest) => format!("{rest}\n"),
                _ => format!("{l}\n"),
            })
            .collect();
        let s = Settings::parse(&text).unwrap();
        let (shown, problem) = s.shown();
        assert_eq!((shown.len(), problem), (Metric::all().count(), None));
        assert_eq!(s.watch_services, ["Spooler"]);
        assert!(s.endpoint_client_ca.is_some() && s.backup_folder.is_some() && s.watch_url.is_some());
    }

    #[test]
    fn show_picks_and_orders_the_rows() {
        let shown = |text: &str| Settings::parse(text).unwrap().shown();
        assert_eq!(shown("show = [\"net\", \"cpu\", \"net\"]"), (vec![Metric::Net, Metric::Cpu], None));
        let (rows, problem) = shown("amber_load = 75\nshow = [\"cpu\", \"pign\", \"ram\"]");
        assert_eq!(rows, [Metric::Cpu, Metric::Ram]);
        assert!(problem.unwrap().contains("\"pign\""));
        assert_eq!(shown("show = []").0, Metric::DEFAULT);
        assert!(shown("show = []").1.is_some());
    }

    #[test]
    fn upgrading_adds_the_show_block_once_and_keeps_everything_else() {
        let new = with_show_block(OLD).unwrap();
        assert!(new.starts_with(OLD));
        assert!(!new.replace("\r\n", "").contains('\n'), "line endings are kept");
        let s = Settings::parse(&new).unwrap();
        assert_eq!((s.hotkey.as_str(), s.amber_load), ("Ctrl+Alt+K", 75.0));
        assert_eq!(s.shown().0, Metric::DEFAULT);
        assert_eq!(with_show_block(&new), None);
        assert_eq!(with_show_block("amber_lod = 1"), None, "a broken file is left alone");
        assert!(
            with_show_block("\u{feff}amber_load = 1\n").unwrap().starts_with("\u{feff}amber_load = 1\n\n#")
        );
    }

    #[test]
    fn setting_a_password_changes_only_its_own_lines() {
        let hash = "$argon2id$v=19$m=19456,t=2,p=1$abc$def+/=";
        let set = with_password(DEFAULT_FILE, Some(("prometheus", hash))).unwrap();
        let s = Settings::parse(&set).unwrap();
        assert_eq!(s.endpoint_password_hash.as_deref(), Some(hash));
        let changed = DEFAULT_FILE.lines().zip(set.lines()).filter(|(a, b)| a != b).count();
        assert_eq!((changed, DEFAULT_FILE.lines().count()), (2, set.lines().count()));
        assert_eq!(with_password(&set, None).unwrap(), DEFAULT_FILE);

        let added = with_password(OLD, Some(("o\"b\\r", hash))).unwrap();
        assert!(added.starts_with(OLD));
        assert_eq!(Settings::parse(&added).unwrap().endpoint_user.as_deref(), Some("o\"b\\r"));
        assert!(with_password("amber_lod = 1", None).is_none());
    }

    #[test]
    fn missing_settings_use_defaults() {
        let s = Settings::parse("\u{feff}amber_load = 75").unwrap();
        assert_eq!(s, Settings { amber_load: 75.0, ..Default::default() });
    }

    #[test]
    fn mistakes_are_reported() {
        for bad in [
            "amber_lod = 75",
            "resting_opacity = 35",
            "resting_opacity = nan",
            "ping_interval = 0",
            "ping_interval = 301",
            "ping_interval = -5",
            "hotkey = \"M\"",
            "hotkey =",
            "endpoint_address = \"localhost\"",
        ] {
            assert!(Settings::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_mistyped_setting_is_named_briefly() {
        assert_eq!(Settings::parse("amber_lod = 75").unwrap_err(), "unknown field `amber_lod`");
    }

    #[test]
    fn hotkeys() {
        let ctrl_alt = Hotkey { ctrl: true, alt: true, ..Default::default() };
        assert_eq!(Hotkey::parse("Ctrl+Alt+M"), Ok(Hotkey { key: 0x4D, ..ctrl_alt }));
        assert_eq!(Hotkey::parse("ctrl + alt + f12"), Ok(Hotkey { key: 0x7B, ..ctrl_alt }));
        for bad in ["", "Ctrl", "Shift+M", "Ctrl+M+N", "Ctrl+F25", "Ctrl+é"] {
            assert!(Hotkey::parse(bad).is_err(), "{bad}");
        }
    }
}
