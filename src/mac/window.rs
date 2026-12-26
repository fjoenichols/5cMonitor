//! The Card's window. Its places are in points, counted from the main screen's top left corner.

use super::{hotkey::Registration, view::CardView};
use crate::{
    app::{self, Timer},
    card::Look,
    metrics::Row,
    placement::{Monitor, Rect},
    settings::Hotkey,
};
use block2::RcBlock;
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained, runtime::AnyObject};
use objc2_app_kit::*;
use objc2_foundation::{
    NSNumber, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};
use std::{cell::RefCell, ffi::c_void};

#[link(name = "ColorSync", kind = "framework")]
unsafe extern "C" {
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> *mut AnyObject;
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowLevelForKey(key: i32) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateString(allocator: *const c_void, uuid: *const AnyObject) -> *mut NSString;
}

pub struct Window {
    panel: Retained<NSPanel>,
    view: Retained<CardView>,
    hotkey: Registration,
    timers: RefCell<Vec<(Timer, Retained<NSTimer>)>>,
}

impl Window {
    pub fn new(main: MainThreadMarker) -> Self {
        let area = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(main),
            area,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        let view = CardView::new(main);
        panel.setContentView(Some(&view));
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        // Ordinary colours are enough. Without this, a screen with a wide range makes drawing much slower.
        panel.setDepthLimit(NSWindowDepth::TwentyfourBitRGB);
        panel.setHidesOnDeactivate(false);
        panel.setTitle(&NSString::from_str("5cMonitor"));
        // On every Space, unmoved by Mission Control and "Show desktop", and beside full-screen apps.
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let window = Self { panel, view, hotkey: Registration::default(), timers: RefCell::default() };
        window.set_locked(true);
        window.set_in_front(false);
        window
    }

    pub fn main_thread(&self) -> MainThreadMarker {
        self.panel.mtm()
    }

    pub fn start_timer(&self, timer: Timer) {
        let mut timers = self.timers.borrow_mut();
        if timers.iter().any(|(t, _)| *t == timer) {
            return;
        }
        let seconds = timer.milliseconds() as f64 / 1000.0;
        let block = RcBlock::new(move |_| app::on_timer(timer));
        let new = unsafe { NSTimer::timerWithTimeInterval_repeats_block(seconds, true, &block) };
        // Lets macOS wake up once for several things.
        new.setTolerance(seconds / 10.0);
        // Common modes also cover an open menu.
        unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&new, NSRunLoopCommonModes) };
        timers.push((timer, new));
    }

    pub fn stop_timer(&self, timer: Timer) {
        self.timers.borrow_mut().retain(|(t, running)| {
            if *t == timer {
                running.invalidate();
            }
            *t != timer
        });
    }

    pub fn place(&self, r: Rect) {
        let size = NSSize::new((r.right - r.left) as f64, (r.bottom - r.top) as f64);
        let origin = NSPoint::new(r.left as f64, main_height() - r.bottom as f64);
        self.panel.setFrame_display(NSRect::new(origin, size), true);
    }

    pub fn rect(&self) -> Option<Rect> {
        Some(from_mac(self.panel.frame(), main_height()))
    }

    pub fn show(&self) {
        self.panel.orderFrontRegardless();
    }

    pub fn hide(&self) {
        self.panel.orderOut(None);
    }

    pub fn set_in_front(&self, front: bool) {
        const DESKTOP_ICONS: i32 = 18;
        // Just over the desktop icons, which is still under every ordinary window.
        let behind = unsafe { CGWindowLevelForKey(DESKTOP_ICONS) } as isize + 1;
        self.panel.setLevel(if front { NSStatusWindowLevel } else { behind });
    }

    /// macOS keeps each level apart, so there is nothing to repeat.
    pub fn stay_behind(&self) {}

    pub fn others_moved(&mut self) -> bool {
        false
    }

    /// Locked, the pointer passes straight through.
    pub fn set_locked(&self, locked: bool) {
        self.panel.setIgnoresMouseEvents(locked);
    }

    /// The scale is always 1, because macOS itself draws in finer detail where it can.
    pub fn draw(&mut self, _size: (f32, f32), _scale: f32, rows: Vec<Row>, look: Look) {
        self.view.show(rows, look);
    }

    pub fn register_hotkey(&mut self, h: Hotkey) -> bool {
        self.hotkey.register(h)
    }

    pub fn quit(&self) {
        NSApplication::sharedApplication(self.panel.mtm()).terminate(None);
    }
}

/// Only called where the app itself runs, which is the main thread.
fn screens() -> Vec<Retained<NSScreen>> {
    MainThreadMarker::new().map(|main| NSScreen::screens(main).to_vec()).unwrap_or_default()
}

/// macOS counts up from the bottom of the screen with the menu bar, which is always listed first.
fn main_height() -> f64 {
    screens().first().map_or(0.0, |s| s.frame().size.height)
}

fn from_mac(r: NSRect, main_height: f64) -> Rect {
    Rect {
        left: r.origin.x.round() as i32,
        top: (main_height - r.origin.y - r.size.height).round() as i32,
        right: (r.origin.x + r.size.width).round() as i32,
        bottom: (main_height - r.origin.y).round() as i32,
    }
}

pub fn monitors() -> Vec<Monitor> {
    let height = main_height();
    let monitor = |(i, s): (usize, Retained<NSScreen>)| {
        let key = NSString::from_str("NSScreenNumber");
        let number = s.deviceDescription().objectForKey(&key)?.downcast_ref::<NSNumber>()?.as_u32();
        Some(Monitor {
            id: display_id(number),
            primary: i == 0,
            bounds: from_mac(s.frame(), height),
            // Without the menu bar and the Dock.
            work_area: from_mac(s.visibleFrame(), height),
            scale: 1.0,
        })
    };
    screens().into_iter().enumerate().filter_map(monitor).collect()
}

/// Stays the same across restarts, unlike the display's number.
fn display_id(number: u32) -> String {
    let id = unsafe {
        Retained::from_raw(CGDisplayCreateUUIDFromDisplayID(number))
            .and_then(|uuid| Retained::from_raw(CFUUIDCreateString(std::ptr::null(), &*uuid)))
    };
    id.map_or_else(|| number.to_string(), |id| id.to_string())
}

pub fn pointer() -> Option<(i32, i32)> {
    let p = NSEvent::mouseLocation();
    Some((p.x.floor() as i32, (main_height() - p.y).floor() as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_counted_from_the_top() {
        let r = NSRect::new(NSPoint::new(10.0, 700.0), NSSize::new(180.0, 200.0));
        assert_eq!(from_mac(r, 1000.0), Rect { left: 10, top: 100, right: 190, bottom: 300 });
        let above = NSRect::new(NSPoint::new(-500.0, 1000.0), NSSize::new(500.0, 400.0));
        assert_eq!(from_mac(above, 1000.0), Rect { left: -500, top: -400, right: 0, bottom: 0 });
    }
}
