//! Where the Card sits, surviving monitors that come and go.

use crate::platform::STARTS_ON_THE_LEFT;
use serde::{Deserialize, Serialize};

const MARGIN: f32 = 16.0;
/// Clears the title-bar buttons of a maximised window.
const TOP_MARGIN: f32 = 48.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    pub id: String,
    pub primary: bool,
    pub bounds: Rect,
    pub work_area: Rect,
    /// 1.0 at 96 DPI.
    pub scale: f32,
}

/// Offset from the monitor's work area, in unscaled pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub monitor: String,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug)]
pub struct Placed<'a> {
    pub monitor: &'a Monitor,
    pub x: i32,
    pub y: i32,
}

/// `size` is the Card's unscaled width and height.
pub fn place<'a>(saved: Option<&Position>, monitors: &'a [Monitor], size: (f32, f32)) -> Option<Placed<'a>> {
    let primary = || monitors.iter().find(|m| m.primary).or(monitors.first());
    let home = saved.and_then(|p| Some((monitors.iter().find(|m| m.id == p.monitor)?, p)));
    let (monitor, x, y) = match (home, saved) {
        (Some((m, p)), _) => (m, p.x, p.y),
        // The saved monitor is unplugged: wait on the main one without forgetting the position.
        (None, Some(_)) => corner(primary()?, size),
        (None, None) => corner(monitors.iter().find(|m| !m.primary).or_else(primary)?, size),
    };
    let area = &monitor.work_area;
    let fit = |start: i32, end: i32, offset: f32, length: f32| {
        let last = end - (length * monitor.scale).ceil() as i32;
        (start + (offset * monitor.scale).round() as i32).min(last).max(start)
    };
    Some(Placed {
        monitor,
        x: fit(area.left, area.right, x, size.0),
        y: fit(area.top, area.bottom, y, size.1),
    })
}

fn corner(m: &Monitor, size: (f32, f32)) -> (&Monitor, f32, f32) {
    let width = (m.work_area.right - m.work_area.left) as f32 / m.scale;
    (m, if STARTS_ON_THE_LEFT { MARGIN } else { width - size.0 - MARGIN }, TOP_MARGIN)
}

/// The Position to remember after the Card is dropped at `(x, y)` on `monitor`.
pub fn remember(monitor: &Monitor, x: i32, y: i32) -> Position {
    Position {
        monitor: monitor.id.clone(),
        x: (x - monitor.work_area.left) as f32 / monitor.scale,
        y: (y - monitor.work_area.top) as f32 / monitor.scale,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f32, f32) = (180.0, 200.0);

    fn monitor(id: &str, primary: bool, left: i32, scale: f32) -> Monitor {
        Monitor {
            id: id.into(),
            primary,
            bounds: Rect { left, top: 0, right: left + 1920, bottom: 1080 },
            work_area: Rect { left, top: 0, right: left + 1920, bottom: 1032 },
            scale,
        }
    }

    fn at(saved: Option<&Position>, monitors: &[Monitor]) -> (String, i32, i32) {
        let p = place(saved, monitors, SIZE).unwrap();
        (p.monitor.id.clone(), p.x, p.y)
    }

    /// Where a Card starts across a monitor that is 1920 wide.
    const CORNER: i32 = if STARTS_ON_THE_LEFT { 16 } else { 1920 - 180 - 16 };

    #[test]
    fn starts_in_the_top_corner_of_the_second_monitor() {
        let m = [monitor("B", false, 1920, 1.0), monitor("A", true, 0, 1.0)];
        assert_eq!(at(None, &m), ("B".into(), 1920 + CORNER, 48));
        assert_eq!(at(None, &m[1..]).0, "A");
    }

    #[test]
    fn falls_back_to_main_when_unplugged_then_returns() {
        let both = [monitor("A", true, 0, 1.0), monitor("B", false, 1920, 1.0)];
        let saved = remember(&both[1], 2000, 300);
        assert_eq!(at(Some(&saved), &both), ("B".into(), 2000, 300));
        assert_eq!(at(Some(&saved), &both[..1]), ("A".into(), CORNER, 48));
        assert_eq!(at(Some(&saved), &both), ("B".into(), 2000, 300));
    }

    #[test]
    fn follows_its_monitor_when_the_layout_changes() {
        let saved = remember(&monitor("B", false, 1920, 1.0), 2000, 300);
        let moved = [monitor("A", true, 0, 1.0), monitor("B", false, -1920, 1.0)];
        assert_eq!(at(Some(&saved), &moved), ("B".into(), -1840, 300));
    }

    #[test]
    fn is_kept_fully_on_screen() {
        let m = [monitor("A", true, 0, 1.0)];
        let off = Position { monitor: "A".into(), x: 5000.0, y: -50.0 };
        assert_eq!(at(Some(&off), &m), ("A".into(), 1740, 0));
    }

    #[test]
    fn scaled_monitors_round_trip() {
        let m = [monitor("A", true, 0, 1.5)];
        let saved = remember(&m[0], 300, 150);
        assert_eq!((saved.x, saved.y), (200.0, 100.0));
        assert_eq!(at(Some(&saved), &m), ("A".into(), 300, 150));
    }

    #[test]
    fn no_monitors_is_not_a_crash() {
        assert!(place(None, &[], SIZE).is_none());
    }
}
