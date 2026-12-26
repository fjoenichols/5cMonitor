//! The menu bar icon, its messages and its menu.

use super::window::Window;
use crate::{
    app,
    menu::{self, Command},
};
use block2::RcBlock;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub struct Messages {
    /// Not yet seen by the user.
    pending: RefCell<Vec<String>>,
    /// How many of them the open menu shows.
    seen: Cell<usize>,
    icon: RefCell<Option<Retained<NSStatusBarButton>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Messages]
    struct MenuKeeper;

    unsafe impl NSObjectProtocol for MenuKeeper {}

    unsafe impl NSMenuDelegate for MenuKeeper {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            self.fill(menu);
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _: &NSMenu) {
            let seen = self.ivars().seen.take();
            self.ivars().pending.borrow_mut().drain(..seen);
            self.update_icon();
        }
    }

    impl MenuKeeper {
        /// Otherwise the menu would do nothing while the password window is open.
        #[unsafe(method(worksWhenModal))]
        fn works_when_modal(&self) -> bool {
            true
        }

        #[unsafe(method(pick:))]
        fn pick(&self, item: &NSMenuItem) {
            let picked = item.tag();
            let items = app::menu_state().map(|s| menu::items(&s));
            let commands = items.iter().flatten().map(|i| i.command);
            if let Some(command) = commands.into_iter().find(|c| *c as isize == picked) {
                app::choose(command);
            }
        }
    }
);

impl MenuKeeper {
    fn new(main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(Messages::default());
        unsafe { msg_send![super(this), init] }
    }

    fn fill(&self, menu: &NSMenu) {
        menu.removeAllItems();
        let main = self.mtm();
        let pending = self.ivars().pending.borrow();
        self.ivars().seen.set(pending.len());
        for message in &*pending {
            for (i, line) in wrap(message, 48).iter().enumerate() {
                let mark = if i == 0 { "⚠︎ " } else { "     " };
                let item = NSMenuItem::new(main);
                item.setTitle(&NSString::from_str(&format!("{mark}{line}")));
                item.setEnabled(false);
                menu.addItem(&item);
            }
            menu.addItem(&NSMenuItem::separatorItem(main));
        }
        let Some(state) = app::menu_state() else { return };
        for i in menu::items(&state) {
            if i.command == Command::Quit {
                menu.addItem(&NSMenuItem::separatorItem(main));
            }
            let item = NSMenuItem::new(main);
            item.setTitle(&NSString::from_str(i.text));
            item.setTag(i.command as isize);
            item.setState(if i.ticked { NSControlStateValueOn } else { NSControlStateValueOff });
            unsafe {
                item.setTarget(Some(self));
                item.setAction(Some(sel!(pick:)));
            }
            menu.addItem(&item);
        }
    }

    fn update_icon(&self) {
        if let Some(button) = &*self.ivars().icon.borrow() {
            let worried = !self.ivars().pending.borrow().is_empty();
            let image = if worried { warning().unwrap_or_else(bars) } else { bars() };
            button.setImage(Some(&image));
        }
    }
}

pub struct Tray {
    keeper: Retained<MenuKeeper>,
    /// The icon goes away with this.
    _item: Retained<NSStatusItem>,
}

impl Tray {
    pub fn new(window: &Window) -> Self {
        let main = window.main_thread();
        let keeper = MenuKeeper::new(main);
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
        let menu = NSMenu::new(main);
        // Otherwise the messages, which do nothing, would look like they can be clicked.
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*keeper)));
        item.setMenu(Some(&menu));
        *keeper.ivars().icon.borrow_mut() = item.button(main);
        keeper.update_icon();
        Self { keeper, _item: item }
    }

    /// The menu bar is always there, unlike the notification area on Windows.
    pub fn ensure_added(&self) {}

    /// Turns the icon into a warning sign until the user opens the menu, where the text is.
    pub fn warn(&mut self, text: String) {
        self.keeper.ivars().pending.borrow_mut().push(text);
        self.keeper.update_icon();
    }
}

/// The three bars of the app's icon. macOS picks the colour to suit the menu bar.
fn bars() -> Retained<NSImage> {
    let draw = RcBlock::new(|_: NSRect| {
        NSColor::blackColor().setFill();
        for (x, height) in [(3.0, 6.0), (7.5, 13.0), (12.0, 9.0)] {
            NSBezierPath::fillRect(NSRect::new(NSPoint::new(x, 2.5), NSSize::new(3.0, height)));
        }
        true.into()
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(18.0, 18.0), false, &draw);
    image.setTemplate(true);
    image.setAccessibilityDescription(Some(&NSString::from_str("5cMonitor")));
    image
}

fn warning() -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("exclamationmark.triangle"),
        Some(&NSString::from_str("5cMonitor needs a look")),
    )
}

/// Breaks `text` into lines of at most `most` characters, unless a single word is longer.
fn wrap(text: &str, most: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let line = lines.last_mut().unwrap();
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > most {
            lines.push(word.into());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_messages_are_wrapped_between_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("a verylongword b", 5), ["a", "verylongword", "b"]);
        assert_eq!(wrap("", 5), [""]);
    }
}
