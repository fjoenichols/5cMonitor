//! Reads what drivers publish about the hardware, as `ioreg` does.

use objc2::{Message, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use std::ffi::{CStr, c_char, c_void};

pub type Handle = u32;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(class: *const c_char) -> *mut c_void;
    /// Releases `matching`.
    fn IOServiceGetMatchingServices(port: u32, matching: *mut c_void, found: *mut Handle) -> i32;
    fn IOIteratorNext(iterator: Handle) -> Handle;
    fn IOObjectRelease(object: Handle) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: Handle,
        key: *const NSString,
        allocator: *const c_void,
        options: u32,
    ) -> *mut AnyObject;
    fn IORegistryEntrySearchCFProperty(
        entry: Handle,
        plane: *const c_char,
        key: *const NSString,
        allocator: *const c_void,
        options: u32,
    ) -> *mut AnyObject;
}

/// One driver or device.
pub struct Entry(pub Handle);

impl Drop for Entry {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}

#[derive(Clone, Copy)]
pub enum Towards {
    /// The entry itself, then what it is attached to.
    Parents = 1 | 2,
    Children = 1,
}

/// Every entry of this class, or of one based on it.
pub fn entries(class: &CStr) -> Vec<Entry> {
    unsafe {
        let mut iterator = 0;
        if IOServiceGetMatchingServices(0, IOServiceMatching(class.as_ptr()), &mut iterator) != 0 {
            return vec![];
        }
        let iterator = Entry(iterator);
        std::iter::from_fn(|| Some(IOIteratorNext(iterator.0)).filter(|e| *e != 0).map(Entry)).collect()
    }
}

impl Entry {
    pub fn dictionary(&self, key: &str) -> Option<Dictionary> {
        let key = NSString::from_str(key);
        let found = unsafe { IORegistryEntryCreateCFProperty(self.0, &*key, std::ptr::null(), 0) };
        Dictionary::new(unsafe { Retained::from_raw(found) }?)
    }

    /// Looks further along the registry until something has the property.
    pub fn search(&self, key: &str, towards: Towards) -> Option<Retained<AnyObject>> {
        let key = NSString::from_str(key);
        unsafe {
            let plane = c"IOService".as_ptr();
            let found =
                IORegistryEntrySearchCFProperty(self.0, plane, &*key, std::ptr::null(), towards as u32);
            Retained::from_raw(found)
        }
    }
}

/// A property list dictionary with text keys.
pub struct Dictionary(Retained<NSDictionary<NSString, AnyObject>>);

impl Dictionary {
    pub fn new(object: Retained<AnyObject>) -> Option<Self> {
        let d = object.downcast::<NSDictionary>().ok()?;
        // Property lists only have text keys, and looking up a key never assumes that anyway.
        Some(Self(unsafe { Retained::cast_unchecked(d) }))
    }

    pub fn get(&self, key: &str) -> Option<Retained<AnyObject>> {
        self.0.objectForKey(&NSString::from_str(key))
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        Some(self.get(key)?.downcast_ref::<NSNumber>()?.as_f64())
    }

    pub fn text(&self, key: &str) -> Option<String> {
        text(&*self.get(key)?)
    }
}

pub fn text(object: &AnyObject) -> Option<String> {
    Some(object.downcast_ref::<NSString>()?.retain().to_string())
}
