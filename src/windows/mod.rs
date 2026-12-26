//! Everything that only works on Windows. `src/mac` offers the same names for macOS.

mod app;
mod certificate;
mod checks;
mod counters;
mod desktop;
mod gpu;
mod password;
mod render;
mod sensors;
mod startup;
mod tray;
mod window;

pub use app::run;
pub use certificate::certificate_validity;
pub use checks::{Icmp, crashes, drives, health, router_towards, services, top_apps, web};
pub use desktop::{monitors, pointer};
pub use password::ask as ask_password;
pub use sensors::{Gauges, adapters};
pub use startup::{folder, set_starts_at_login, starts_at_login};
pub use tray::Tray;
pub use window::Window;

pub const DEFAULT_SETTINGS: &str = include_str!("settings.toml");
pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+M";
/// The first Card goes in the top right corner. It would cover the desktop icons on the left.
pub const STARTS_ON_THE_LEFT: bool = false;
pub const STARTUP_ITEM: &str = "Start with Windows";
pub const STARTUP_PROBLEM: &str = "Couldn't change whether 5cMonitor starts with Windows.";
/// Metrics that `DEFAULT_SETTINGS` leaves out.
#[cfg(test)]
pub const NEVER_AVAILABLE: &[crate::metrics::Metric] = &[];

pub fn edit(file: &std::path::Path) {
    let _ = std::process::Command::new("notepad.exe").arg(file).spawn();
}
