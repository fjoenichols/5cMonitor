//! The files 5cMonitor keeps in its own folder.

use crate::{
    placement::Position,
    platform::folder,
    settings::{DEFAULT_FILE, Settings, with_password, with_show_block},
};
use std::{
    fs,
    io::{self, ErrorKind},
    path::PathBuf,
    time::SystemTime,
};

pub fn settings_path() -> PathBuf {
    folder().join("settings.toml")
}

pub struct Loaded {
    pub settings: Settings,
    pub first_run: bool,
    pub problem: Option<String>,
}

/// The only change made to an existing settings file is to add the `show` list if it has none.
pub fn load_settings() -> Loaded {
    let (settings, first_run, problem) = match fs::read_to_string(settings_path()) {
        Ok(text) => match Settings::parse(&text) {
            Ok(s) => {
                // Failing to add it changes nothing: the usual lines are shown, and it's tried again next time.
                if let Some(text) = with_show_block(&text) {
                    let _ = replace_settings(&text);
                }
                (s, false, None)
            }
            Err(e) => (Settings::default(), false, Some(e)),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let written = fs::create_dir_all(folder()).and_then(|_| fs::write(settings_path(), DEFAULT_FILE));
            (Settings::default(), true, written.err().map(|e| e.to_string()))
        }
        Err(e) => (Settings::default(), false, Some(e.to_string())),
    };
    Loaded { settings, first_run, problem }
}

/// Which version of the settings file is there. `None` if there is none.
type Version = Option<(SystemTime, u64)>;

/// Notices when the user saves the settings file.
pub struct SettingsWatch {
    known: Version,
    /// Seen last time, and possibly still being written.
    fresh: Version,
}

impl SettingsWatch {
    /// Start before loading the settings, so that no change falls in between.
    pub fn start() -> Self {
        Self { known: Self::version(), fresh: None }
    }

    fn version() -> Version {
        let file = fs::metadata(settings_path()).ok()?;
        Some((file.modified().ok()?, file.len()))
    }

    /// The settings to change to, or what is wrong with them. `None` if nothing changed.
    pub fn check(&mut self) -> Option<Result<Settings, String>> {
        self.settled(Self::version()).then(|| {
            let text = fs::read_to_string(settings_path()).map_err(|e| e.to_string())?;
            Settings::parse(&text)
        })
    }

    /// True once for each new version, when it has stayed the same between two looks. A missing
    /// file changes nothing, because some editors replace the file when saving.
    fn settled(&mut self, now: Version) -> bool {
        if now.is_none() || now == self.known {
            self.fresh = None;
            return false;
        }
        if self.fresh != now {
            self.fresh = now;
            return false;
        }
        self.known = now;
        true
    }
}

/// All or nothing, so that a power cut can't leave half a file.
fn replace_settings(text: &str) -> io::Result<()> {
    let new = folder().join("settings.toml.new");
    fs::write(&new, text)?;
    fs::rename(new, settings_path())
}

/// Saves the endpoint's user name and password hash, or removes them.
pub fn save_password(password: Option<(&str, &str)>) -> bool {
    let changed = fs::read_to_string(settings_path()).ok().and_then(|text| with_password(&text, password));
    changed.is_some_and(|text| replace_settings(&text).is_ok())
}

pub fn load_position() -> Option<Position> {
    let p: Position = toml::from_str(&fs::read_to_string(folder().join("position.toml")).ok()?).ok()?;
    (p.x.is_finite() && p.y.is_finite()).then_some(p)
}

pub fn save_position(p: &Position) {
    // Failing to save only means the Card starts in its old place next time.
    if let Ok(text) = toml::to_string(p) {
        let _ = fs::write(folder().join("position.toml"), text);
    }
}

/// The endpoint is on while this file exists. The settings file belongs to the user, so the tray
/// menu only writes passwords there.
fn endpoint_marker() -> PathBuf {
    folder().join("endpoint-on")
}

pub fn endpoint_wanted() -> bool {
    endpoint_marker().exists()
}

pub fn set_endpoint_wanted(on: bool) -> bool {
    if on { fs::write(endpoint_marker(), "") } else { fs::remove_file(endpoint_marker()) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_save_counts_once_and_only_when_it_is_finished() {
        let at = |s, size| Some((SystemTime::UNIX_EPOCH + Duration::from_secs(s), size));
        let mut w = SettingsWatch { known: at(1, 10), fresh: None };
        let looks = [
            (at(1, 10), false),
            (at(2, 5), false),
            (at(2, 20), false), // Still growing.
            (at(2, 20), true),
            (at(2, 20), false),
            (None, false), // Being replaced.
            (at(2, 20), false),
            (at(3, 20), false),
            (at(3, 20), true),
        ];
        for (i, (version, expected)) in looks.into_iter().enumerate() {
            assert_eq!(w.settled(version), expected, "look {i}");
        }
    }
}
