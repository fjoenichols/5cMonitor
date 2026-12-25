//! The user's settings file, and the hotkey syntax inside it.

use crate::metrics::Thresholds;
use serde::Deserialize;
use std::net::{Ipv4Addr, SocketAddr};

pub const DEFAULT_FILE: &str = r#"# 5cMonitor settings. Restart 5cMonitor after changing them.

# Brings the card in front of your windows, and sends it back.
hotkey = "Ctrl+Alt+M"

# How solid the card is, from 0.1 to 1.0.
resting_opacity = 0.6
focused_opacity = 0.95

# When a number turns amber.
amber_load = 90          # CPU, GPU and disk, in %
amber_memory = 90        # RAM and VRAM, in % of the total
amber_temperature = 80   # in degrees C

# Where Prometheus can read the metrics, once "Prometheus endpoint" is ticked in the tray menu.
# 127.0.0.1 is this PC only. Use 0.0.0.0 to let other computers on your network read them too.
# There is no password.
endpoint_address = "127.0.0.1:15055"
"#;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub hotkey: String,
    pub resting_opacity: f32,
    pub focused_opacity: f32,
    pub amber_load: f64,
    pub amber_memory: f64,
    pub amber_temperature: f64,
    pub endpoint_address: SocketAddr,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "Ctrl+Alt+M".into(),
            resting_opacity: 0.6,
            focused_opacity: 0.95,
            amber_load: 90.0,
            amber_memory: 90.0,
            amber_temperature: 80.0,
            endpoint_address: (Ipv4Addr::LOCALHOST, 15055).into(),
        }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Result<Self, String> {
        // Notepad may save with a byte-order mark.
        let text = text.trim_start_matches('\u{feff}');
        let s: Self = toml::from_str(text).map_err(|e| e.message().to_string())?;
        for (name, v) in [("resting_opacity", s.resting_opacity), ("focused_opacity", s.focused_opacity)] {
            if !(0.1..=1.0).contains(&v) {
                return Err(format!("{name} must be from 0.1 to 1.0"));
            }
        }
        Hotkey::parse(&s.hotkey)?;
        Ok(s)
    }

    pub fn thresholds(&self) -> Thresholds {
        Thresholds { load: self.amber_load, memory: self.amber_memory, temperature: self.amber_temperature }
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

    #[test]
    fn the_file_we_write_matches_the_defaults() {
        assert_eq!(Settings::parse(DEFAULT_FILE).unwrap(), Settings::default());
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
            "hotkey = \"M\"",
            "hotkey =",
            "endpoint_address = \"localhost\"",
        ] {
            assert!(Settings::parse(bad).is_err(), "{bad}");
        }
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
