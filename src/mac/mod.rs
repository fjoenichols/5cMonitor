//! Everything that only works on macOS. `src/windows` offers the same names for Windows.

mod app;
mod certificate;
mod checks;
mod hotkey;
mod password;
mod registry;
mod sensors;
mod startup;
mod temperature;
mod tray;
mod view;
mod window;

pub use app::run;
pub use certificate::certificate_validity;
pub use checks::{Icmp, crashes, drives, health, router_towards, services, top_apps, web};
pub use password::ask_password;
pub use sensors::{Gauges, adapters};
pub use startup::{folder, set_starts_at_login, starts_at_login};
pub use tray::Tray;
pub use window::{Window, monitors, pointer};

pub const DEFAULT_SETTINGS: &str = include_str!("settings.toml");
pub const DEFAULT_HOTKEY: &str = "Ctrl+Option+M";
/// The first Card goes in the top left corner. It would cover the desktop icons on the right.
pub const STARTS_ON_THE_LEFT: bool = true;
pub const STARTUP_ITEM: &str = "Open at login";
pub const STARTUP_PROBLEM: &str = "Couldn't change whether 5cMonitor opens at login. \
     Try System Settings > General > Login Items.";
/// Metrics that `DEFAULT_SETTINGS` leaves out: macOS has no limit on promised memory, and doesn't say
/// how long a disk was busy.
#[cfg(test)]
pub const NEVER_AVAILABLE: &[crate::metrics::Metric] =
    &[crate::metrics::Metric::Commit, crate::metrics::Metric::Disk];

pub fn edit(file: &std::path::Path) {
    // -t is the user's plain text editor.
    let _ = std::process::Command::new("/usr/bin/open").arg("-t").arg(file).status();
}
