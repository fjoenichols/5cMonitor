//! Checks a certificate's dates.

use windows::Win32::Security::Cryptography::*;

/// Below 0 before the certificate's dates, 0 within them and above 0 after them.
pub fn certificate_validity(certificate: &[u8]) -> Option<i32> {
    unsafe {
        let context = CertCreateCertificateContext(X509_ASN_ENCODING, certificate);
        if context.is_null() {
            return None;
        }
        let result = CertVerifyTimeValidity(None, (*context).pCertInfo);
        let _ = CertFreeCertificateContext(Some(context));
        Some(result)
    }
}
