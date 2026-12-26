//! Checks a certificate's dates.

use super::registry::Dictionary;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSArray, NSData, NSDate, NSString};
use std::ffi::c_void;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecOIDX509V1ValidityNotBefore: &'static NSString;
    static kSecOIDX509V1ValidityNotAfter: &'static NSString;
    static kSecPropertyKeyValue: &'static NSString;
    fn SecCertificateCreateWithData(allocator: *const c_void, data: *const NSData) -> *mut AnyObject;
    fn SecCertificateCopyValues(
        certificate: *const AnyObject,
        keys: *const NSArray<NSString>,
        error: *mut *mut c_void,
    ) -> *mut AnyObject;
}

/// Below 0 before the certificate's dates, 0 within them and above 0 after them.
pub fn certificate_validity(certificate: &[u8]) -> Option<i32> {
    unsafe {
        let data = NSData::with_bytes(certificate);
        let certificate = Retained::from_raw(SecCertificateCreateWithData(std::ptr::null(), &*data))?;
        let (from, until) = (kSecOIDX509V1ValidityNotBefore, kSecOIDX509V1ValidityNotAfter);
        let keys = NSArray::from_slice(&[from, until]);
        let values = SecCertificateCopyValues(&*certificate, &*keys, std::ptr::null_mut());
        let values = Dictionary::new(Retained::from_raw(values)?)?;
        // In seconds since 2001, like NSDate's.
        let date = |key: &NSString| {
            Dictionary::new(values.get(&key.to_string())?)?.number(&kSecPropertyKeyValue.to_string())
        };
        let now = NSDate::now().timeIntervalSinceReferenceDate();
        Some(if now < date(from)? { -1 } else { (now > date(until)?) as i32 })
    }
}
