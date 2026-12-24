//! Whether the Card is on screen: Hidden is the user's choice, Suppressed is a fullscreen app's.

#[derive(Default, Debug)]
pub struct Visibility {
    hidden: bool,
    fullscreen: bool,
    /// The user asked for the Card during the current fullscreen app.
    insisted: bool,
}

impl Visibility {
    pub fn visible(&self) -> bool {
        !self.hidden && (!self.fullscreen || self.insisted)
    }

    pub fn toggle(&mut self) {
        if self.visible() {
            self.hidden = true;
            self.insisted = false;
        } else {
            self.show();
        }
    }

    pub fn show(&mut self) {
        self.hidden = false;
        self.insisted = self.fullscreen;
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        self.fullscreen = fullscreen;
        self.insisted &= fullscreen;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn covers(&self, o: &Rect) -> bool {
        self.left <= o.left && self.top <= o.top && self.right >= o.right && self.bottom >= o.bottom
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// An app window that is really on screen.
#[derive(Clone, Copy, Debug)]
pub struct AppWindow {
    pub rect: Rect,
    /// Maximised with a title bar, so not fullscreen even if the taskbar auto-hides.
    pub maximised: bool,
}

/// `windows` runs front to back. A fullscreen app buried under a maximised one doesn't count.
pub fn has_fullscreen(windows: &[AppWindow], monitor: &Rect, work_area: &Rect) -> bool {
    windows.iter().find(|w| w.rect.covers(work_area)).is_some_and(|w| !w.maximised && w.rect.covers(monitor))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: Rect = Rect { left: 1920, top: 0, right: 3840, bottom: 1080 };
    const WORK: Rect = Rect { left: 1920, top: 0, right: 3840, bottom: 1032 };
    const GAME: AppWindow = AppWindow { rect: MONITOR, maximised: false };
    const MAXIMISED: AppWindow =
        AppWindow { rect: Rect { left: 1912, top: -8, right: 3848, bottom: 1088 }, maximised: true };
    const SMALL: AppWindow =
        AppWindow { rect: Rect { left: 2000, top: 100, right: 2500, bottom: 500 }, maximised: false };

    #[test]
    fn hotkey_hides_and_shows() {
        let mut v = Visibility::default();
        assert!(v.visible());
        v.toggle();
        assert!(!v.visible());
        v.toggle();
        assert!(v.visible());
    }

    #[test]
    fn returns_by_itself_after_fullscreen() {
        let mut v = Visibility::default();
        v.set_fullscreen(true);
        assert!(!v.visible());
        v.set_fullscreen(false);
        assert!(v.visible());
    }

    #[test]
    fn stays_hidden_after_fullscreen_if_the_user_hid_it() {
        let mut v = Visibility::default();
        v.toggle();
        v.set_fullscreen(true);
        v.set_fullscreen(false);
        assert!(!v.visible());
    }

    #[test]
    fn hotkey_brings_it_back_for_this_fullscreen_app_only() {
        let mut v = Visibility::default();
        v.set_fullscreen(true);
        v.toggle();
        v.set_fullscreen(true);
        assert!(v.visible());
        v.set_fullscreen(false);
        v.set_fullscreen(true);
        assert!(!v.visible());
    }

    #[test]
    fn fullscreen_counts_even_with_a_small_window_on_top() {
        assert!(has_fullscreen(&[SMALL, GAME], &MONITOR, &WORK));
    }

    #[test]
    fn maximised_is_not_fullscreen_and_masks_what_is_behind() {
        assert!(!has_fullscreen(&[MAXIMISED], &MONITOR, &WORK));
        assert!(!has_fullscreen(&[MAXIMISED, GAME], &MONITOR, &WORK));
    }

    #[test]
    fn fullscreen_on_the_other_monitor_is_ignored() {
        let other = AppWindow { rect: Rect { left: 0, top: 0, right: 1920, bottom: 1080 }, maximised: false };
        assert!(!has_fullscreen(&[other], &MONITOR, &WORK));
    }
}
