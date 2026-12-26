//! What the tray icon's menu offers.

use crate::{layer::Layer, platform};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    ToggleFront = 1,
    ToggleHidden,
    Move,
    StartAtLogin,
    Endpoint,
    EndpointPassword,
    EditSettings,
    Quit,
}

pub struct State {
    pub layer: Layer,
    pub moving: bool,
    pub starts: bool,
    pub endpoint: bool,
}

pub struct Item {
    pub command: Command,
    pub text: &'static str,
    pub ticked: bool,
}

/// From top to bottom. Quit is last, and set apart from the others.
pub fn items(s: &State) -> [Item; 8] {
    use Command::*;
    let item = |command, text, ticked| Item { command, text, ticked };
    let front = if s.layer == Layer::InFront { "Send to back" } else { "Bring to front" };
    let hidden = if s.layer == Layer::Hidden { "Show" } else { "Hide" };
    [
        item(ToggleFront, front, false),
        item(ToggleHidden, hidden, false),
        item(Move, "Move", s.moving),
        item(StartAtLogin, platform::STARTUP_ITEM, s.starts),
        item(Endpoint, "Prometheus endpoint", s.endpoint),
        item(EndpointPassword, "Set endpoint password...", false),
        item(EditSettings, "Edit settings", false),
        item(Quit, "Quit", false),
    ]
}
