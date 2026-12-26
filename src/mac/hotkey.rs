//! The hotkey that works in every app. This way of asking needs no permission from the user.

use crate::{app, menu::Command, settings::Hotkey};
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSData, NSString};
use std::{cell::Cell, ffi::c_void, ptr::null_mut};

#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}

#[repr(C)]
struct HotkeyId {
    signature: u32,
    id: u32,
}

type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: &'static NSString;
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: usize,
        types: *const EventType,
        data: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        key: u32,
        modifiers: u32,
        id: HotkeyId,
        target: *mut c_void,
        options: u32,
        out: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hotkey: *mut c_void) -> i32;
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *mut AnyObject;
    fn TISGetInputSourceProperty(source: *const AnyObject, key: *const NSString) -> *const NSData;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const c_void,
        key: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead_keys: *mut u32,
        room: usize,
        length: *mut usize,
        text: *mut u16,
    ) -> i32;
}

/// The one registered hotkey.
#[derive(Default)]
pub struct Registration(Cell<Option<*mut c_void>>);

impl Registration {
    /// Replaces the previous hotkey.
    pub fn register(&self, h: Hotkey) -> bool {
        thread_local! {
            static LISTENING: bool = listen();
        }
        if let Some(old) = self.0.take() {
            unsafe { UnregisterEventHotKey(old) };
        }
        let Some(key) = key_code(h.key).filter(|_| LISTENING.with(|l| *l)) else { return false };
        let modifiers = [(h.command, 0x100), (h.shift, 0x200), (h.alt, 0x800), (h.ctrl, 0x1000)];
        let modifiers = modifiers.iter().filter(|(on, _)| *on).map(|(_, m)| m).sum();
        let id = HotkeyId { signature: u32::from_be_bytes(*b"5cMo"), id: 1 };
        let mut hotkey = null_mut();
        let result =
            unsafe { RegisterEventHotKey(key, modifiers, id, GetApplicationEventTarget(), 0, &mut hotkey) };
        if result == 0 {
            self.0.set(Some(hotkey));
        }
        result == 0
    }
}

fn listen() -> bool {
    unsafe extern "C" fn pressed(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> i32 {
        app::choose(Command::ToggleFront);
        0
    }
    const PRESSED: EventType = EventType { class: u32::from_be_bytes(*b"keyb"), kind: 5 };
    unsafe {
        InstallEventHandler(GetApplicationEventTarget(), pressed, 1, &PRESSED, null_mut(), null_mut()) == 0
    }
}

/// Where a key is on this Mac's keyboard. `key` is a Windows virtual-key code.
fn key_code(key: u32) -> Option<u32> {
    /// F1 to F20. There are no others on a Mac.
    const FUNCTION_KEYS: [u32; 20] = [
        0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A, 0x40,
        0x4F, 0x50, 0x5A,
    ];
    if let Some(n) = key.checked_sub(0x70) {
        return FUNCTION_KEYS.get(n as usize).copied();
    }
    // Letters move around between layouts, so look for the key that types this one.
    let wanted = (key as u8).to_ascii_lowercase() as u16;
    unsafe {
        let source = Retained::from_raw(TISCopyCurrentASCIICapableKeyboardLayoutInputSource())?;
        let layout = TISGetInputSourceProperty(&*source, kTISPropertyUnicodeKeyLayoutData).as_ref()?;
        let layout = layout.as_bytes_unchecked().as_ptr() as *const c_void;
        let types = |code: u16, modifiers: u32| {
            const DISPLAY: u16 = 3;
            const NO_DEAD_KEYS: u32 = 1;
            let (mut dead_keys, mut length, mut text) = (0, 0, [0u16; 4]);
            let result = UCKeyTranslate(
                layout,
                code,
                DISPLAY,
                modifiers,
                LMGetKbdType() as u32,
                NO_DEAD_KEYS,
                &mut dead_keys,
                text.len(),
                &mut length,
                text.as_mut_ptr(),
            );
            result == 0 && length == 1 && text[0] == wanted
        };
        // Codes from 65 to 92 are the number pad. French keyboards need Shift for digits.
        const SHIFT: u32 = 2;
        let main = || (0..=50u16).filter(|c| *c != 36 && *c != 48 && *c != 49);
        let found = main().find(|c| types(*c, 0)).or_else(|| main().find(|c| types(*c, SHIFT)));
        found.map(u32::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_letter_and_digit_has_a_key_of_its_own() {
        let keys: std::collections::HashSet<_> =
            (b'A'..=b'Z').chain(b'0'..=b'9').map(|c| key_code(c as u32).unwrap()).collect();
        assert_eq!(keys.len(), 36);
        assert_eq!(key_code(0x70), Some(0x7A), "F1");
        assert_eq!(key_code(0x70 + 20), None, "F21");
    }
}
