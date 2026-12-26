//! Starts the app and runs its event loop.

use super::{startup::folder, window::Window};
use crate::app;
use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::{fs::File, os::fd::AsRawFd};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn screens_changed(&self, _: &NSNotification) {
            app::monitors_changed();
        }
    }
);

/// Shows the Card until the user quits.
pub fn run() {
    // Held until the process ends; a second copy sees it and leaves.
    let Some(_only_one) = only_one() else { return };
    let main = MainThreadMarker::new().expect("runs on the main thread");
    let application = NSApplication::sharedApplication(main);
    // No Dock icon, and never in front of the user's own app.
    application.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(main), init] };
    application.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    application.setMainMenu(Some(&edit_menu(main)));
    // macOS slows down apps whose windows are covered, which would leave gaps in the Histories.
    let _awake = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("Measuring once a second"),
    );
    app::start(Window::new(main));
    application.run();
    app::stop();
}

/// `None` if 5cMonitor is already running. If that can't be told, two are better than none.
fn only_one() -> Option<Option<File>> {
    let _ = std::fs::create_dir_all(folder());
    let Ok(file) = File::create(folder().join("running")) else { return Some(None) };
    let taken = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK);
    (!taken).then_some(Some(file))
}

/// Never seen, but without it Command-V and the like do nothing in the password window.
fn edit_menu(main: MainThreadMarker) -> Retained<NSMenu> {
    let edit = NSMenu::new(main);
    let items: [(&str, Sel, &str); 4] = [
        ("Cut", sel!(cut:), "x"),
        ("Copy", sel!(copy:), "c"),
        ("Paste", sel!(paste:), "v"),
        ("Select All", sel!(selectAll:), "a"),
    ];
    for (title, action, key) in items {
        let (title, key) = (NSString::from_str(title), NSString::from_str(key));
        unsafe { edit.addItemWithTitle_action_keyEquivalent(&title, Some(action), &key) };
    }
    let holder = NSMenuItem::new(main);
    holder.setSubmenu(Some(&edit));
    let bar = NSMenu::new(main);
    bar.addItem(&holder);
    bar
}

/// So that a window the user asked for gets the keyboard.
pub fn come_forward(main: MainThreadMarker) {
    #[allow(deprecated)] // Its replacement needs macOS 14, and may be refused.
    NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
}
