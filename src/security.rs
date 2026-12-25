//! Who may read the endpoint. Anything set up wrongly is refused, never ignored.

use crate::settings::Settings;
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use base64ct::{Base64, Encoding};
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use std::{path::Path, sync::Arc};
use windows::Win32::Security::Cryptography::*;

pub const DEFAULT_USER: &str = "prometheus";

#[derive(Clone, Default)]
pub struct Security {
    pub password: Option<Password>,
    /// Present for HTTPS. It also holds the mTLS rules.
    pub tls: Option<Arc<ServerConfig>>,
}

#[derive(Clone)]
pub struct Password {
    user: String,
    hash: String,
}

impl Password {
    /// Checks an `Authorization` header's value.
    pub fn allows(&self, authorization: &str) -> bool {
        let Some((scheme, encoded)) = authorization.trim().split_once(' ') else { return false };
        let Ok(decoded) = Base64::decode_vec(encoded.trim()) else { return false };
        let Some(colon) = decoded.iter().position(|b| *b == b':') else { return false };
        let (user, password) = (&decoded[..colon], &decoded[colon + 1..]);
        let Ok(hash) = PasswordHash::new(&self.hash) else { return false };
        // The password is always checked, so the time taken doesn't reveal the user name.
        let password_ok = Argon2::default().verify_password(password, &hash).is_ok();
        password_ok && user == self.user.as_bytes() && scheme.eq_ignore_ascii_case("basic")
    }
}

/// A salted Argon2id hash.
pub fn hash(password: &str) -> Option<String> {
    Some(Argon2::default().hash_password(password.as_bytes()).ok()?.to_string())
}

/// The endpoint's security, and a warning if it is weak. Fails with what to change if it is set
/// up wrongly, or missing where it is needed.
pub fn check(s: &Settings) -> Result<(Security, Option<String>), String> {
    let password = match (&s.endpoint_user, &s.endpoint_password_hash) {
        (None, None) => None,
        (user, Some(hash)) if PasswordHash::new(hash).is_ok_and(|h| h.hash.is_some()) => {
            let user = user.clone().unwrap_or(DEFAULT_USER.into());
            Some(Password { user, hash: hash.clone() })
        }
        _ => {
            return Err("endpoint_password_hash isn't a password hash. Pick \"Set endpoint password...\" \
                        in this icon's menu to fill it in."
                .into());
        }
    };
    let tls = match (&s.endpoint_tls_cert, &s.endpoint_tls_key) {
        (Some(cert), Some(key)) => Some(tls(cert, key, s.endpoint_client_ca.as_deref())?),
        (Some(_), None) => return Err("endpoint_tls_cert is set, but endpoint_tls_key isn't.".into()),
        (None, Some(_)) => return Err("endpoint_tls_key is set, but endpoint_tls_cert isn't.".into()),
        (None, None) if s.endpoint_client_ca.is_some() => {
            return Err("endpoint_client_ca also needs endpoint_tls_cert and endpoint_tls_key.".into());
        }
        (None, None) => None,
    };

    let this_pc_only = s.endpoint_address.ip().to_canonical().is_loopback();
    if !this_pc_only && password.is_none() && s.endpoint_client_ca.is_none() {
        return Err(format!(
            "{} can be reached from your network, so it needs a password (\"Set endpoint password...\" \
             in this icon's menu) or endpoint_client_ca for mTLS.",
            s.endpoint_address
        ));
    }
    let warning = (!this_pc_only && password.is_some() && tls.is_none()).then(|| {
        "The endpoint password can be read by others on your network, because HTTPS is off. \
         Set endpoint_tls_cert and endpoint_tls_key to protect it."
            .into()
    });
    Ok((Security { password, tls }, warning))
}

fn tls(cert: &Path, key: &Path, client_ca: Option<&Path>) -> Result<Arc<ServerConfig>, String> {
    let chain = certificates("endpoint_tls_cert", cert)?;
    let private = PrivateKeyDer::from_pem_file(key)
        .map_err(|e| format!("endpoint_tls_key can't be used: {}", explain(e, "private key")))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| format!("HTTPS isn't available: {e}"))?;
    let builder = match client_ca {
        None => builder.with_no_client_auth(),
        Some(path) => {
            let bad = |e: String| format!("endpoint_client_ca can't be used: {e}");
            let mut roots = RootCertStore::empty();
            for ca in certificates("endpoint_client_ca", path)? {
                roots.add(ca).map_err(|e| bad(e.to_string()))?;
            }
            let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider);
            builder.with_client_cert_verifier(verifier.build().map_err(|e| bad(e.to_string()))?)
        }
    };
    let config = builder.with_single_cert(chain, private).map_err(|e| match e {
        rustls::Error::InconsistentKeys(_) => {
            "endpoint_tls_key doesn't belong to the certificate in endpoint_tls_cert.".into()
        }
        e => format!("endpoint_tls_cert and endpoint_tls_key can't be used: {e}"),
    })?;
    Ok(Arc::new(config))
}

/// Every certificate in a PEM file, all of them valid today.
fn certificates(setting: &str, path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    let bad = |e: String| format!("{setting} can't be used: {e}");
    let certificates = CertificateDer::pem_file_iter(path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| bad(explain(e, "certificate")))?;
    if certificates.is_empty() {
        return Err(bad("the file has no PEM certificate.".into()));
    }
    for c in &certificates {
        match validity(c) {
            Some(0) => {}
            Some(1..) => return Err(bad("the certificate has expired.".into())),
            Some(_) => return Err(bad("the certificate isn't valid yet.".into())),
            None => return Err(bad("the certificate is damaged.".into())),
        }
    }
    Ok(certificates)
}

fn explain(e: rustls::pki_types::pem::Error, wanted: &str) -> String {
    use rustls::pki_types::pem::Error;
    match e {
        Error::Io(e) => e.to_string(),
        Error::NoItemsFound => format!("the file has no PEM {wanted}."),
        _ => "the file isn't valid PEM.".into(),
    }
}

/// Below 0 before the certificate's dates, 0 within them and above 0 after them.
fn validity(certificate: &[u8]) -> Option<i32> {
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

#[cfg(test)]
pub mod tests {
    use super::*;
    use rcgen::{
        BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair,
        date_time_ymd,
    };
    use std::{fs, path::PathBuf};

    /// A folder of throwaway certificates, deleted afterwards.
    pub struct Certificates(PathBuf);

    type Ca = CertifiedIssuer<'static, KeyPair>;

    impl Certificates {
        pub fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("5cMonitor-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            let c = Self(folder);
            let (ca, other) = (c.ca("ca", 4096), c.ca("other-ca", 4096));
            c.ca("old-ca", 2001);
            c.issue("server", &ca, 4096, ExtendedKeyUsagePurpose::ServerAuth);
            c.issue("expired", &ca, 2001, ExtendedKeyUsagePurpose::ServerAuth);
            c.issue("client", &ca, 4096, ExtendedKeyUsagePurpose::ClientAuth);
            c.issue("old-client", &ca, 2001, ExtendedKeyUsagePurpose::ClientAuth);
            c.issue("stranger", &other, 4096, ExtendedKeyUsagePurpose::ClientAuth);
            fs::write(c.path("junk.crt"), "not a certificate").unwrap();
            c
        }

        pub fn path(&self, file: &str) -> PathBuf {
            self.0.join(file)
        }

        fn ca(&self, name: &str, until: i32) -> Ca {
            let mut p = CertificateParams::new(vec![]).unwrap();
            p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            p.distinguished_name.push(rcgen::DnType::CommonName, name);
            p.not_after = date_time_ymd(until, 1, 1);
            let ca = CertifiedIssuer::self_signed(p, KeyPair::generate().unwrap()).unwrap();
            fs::write(self.path(&format!("{name}.crt")), ca.pem()).unwrap();
            ca
        }

        fn issue(&self, name: &str, ca: &Ca, until: i32, usage: ExtendedKeyUsagePurpose) {
            let mut p = CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
            p.extended_key_usages = vec![usage];
            p.not_after = date_time_ymd(until, 1, 1);
            let key = KeyPair::generate().unwrap();
            let cert = p.signed_by(&key, ca).unwrap();
            fs::write(self.path(&format!("{name}.crt")), cert.pem()).unwrap();
            fs::write(self.path(&format!("{name}.key")), key.serialize_pem()).unwrap();
        }

        /// Settings for HTTPS, and for mTLS if there is a CA.
        pub fn settings(&self, name: &str, ca: Option<&str>) -> Settings {
            Settings {
                endpoint_tls_cert: Some(self.path(&format!("{name}.crt"))),
                endpoint_tls_key: Some(self.path(&format!("{name}.key"))),
                endpoint_client_ca: ca.map(|ca| self.path(ca)),
                ..Default::default()
            }
        }
    }

    impl Drop for Certificates {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn basic(text: &str) -> String {
        format!("Basic {}", Base64::encode_string(text.as_bytes()))
    }

    fn problem(s: &Settings) -> String {
        check(s).err().expect("should be refused")
    }

    #[test]
    fn only_the_right_user_and_password_are_allowed() {
        let stored = hash("pä:ss word").unwrap();
        assert!(stored.starts_with("$argon2id$") && !stored.contains("ss word"));
        assert_ne!(stored, hash("pä:ss word").unwrap(), "salted");
        let p = Password { user: "joe".into(), hash: stored };
        assert!(p.allows(&basic("joe:pä:ss word")));
        assert!(p.allows(&basic("joe:pä:ss word").replace("Basic", "basic")));
        for bad in ["joe:", "joe:pä:ss word ", "Joe:pä:ss word", ":pä:ss word", "joe"] {
            assert!(!p.allows(&basic(bad)), "{bad}");
        }
        for bad in ["", "Basic", "Basic !!!", "Bearer abc", &basic("joe:pä:ss word").replace("Basic", "X")] {
            assert!(!p.allows(bad), "{bad}");
        }
    }

    #[test]
    fn the_network_needs_a_password_or_mtls_but_this_pc_does_not() {
        let at =
            |address: &str| Settings { endpoint_address: address.parse().unwrap(), ..Default::default() };
        for local in ["127.0.0.1:1", "[::1]:1", "[::ffff:127.0.0.1]:1"] {
            let (security, warning) = check(&at(local)).unwrap();
            assert!(security.password.is_none() && security.tls.is_none() && warning.is_none());
        }
        for open in ["0.0.0.0:15055", "192.168.1.5:1", "[::]:1"] {
            assert!(problem(&at(open)).contains("needs a password"), "{open}");
        }
        let password = Some(hash("x").unwrap());
        let (_, warning) =
            check(&Settings { endpoint_password_hash: password.clone(), ..at("0.0.0.0:1") }).unwrap();
        assert!(warning.unwrap().contains("can be read"));
        let (_, warning) =
            check(&Settings { endpoint_password_hash: password, ..at("127.0.0.1:1") }).unwrap();
        assert!(warning.is_none());

        let c = Certificates::new("network");
        let address = "0.0.0.0:1".parse().unwrap();
        let https = Settings { endpoint_address: address, ..c.settings("server", None) };
        assert!(problem(&https).contains("needs a password"), "HTTPS alone lets anyone in");
        let mtls = Settings { endpoint_address: address, ..c.settings("server", Some("ca.crt")) };
        assert!(check(&mtls).unwrap().1.is_none());
    }

    #[test]
    fn an_unusable_password_hash_is_refused() {
        for bad in ["", "hunter2", "$argon2id$v=19$m=19456,t=2,p=1$abc"] {
            let s = Settings { endpoint_password_hash: Some(bad.into()), ..Default::default() };
            let message = problem(&s);
            assert!(message.contains("endpoint_password_hash") && !message.contains("hunter2"));
        }
        let only_user = Settings { endpoint_user: Some("joe".into()), ..Default::default() };
        assert!(problem(&only_user).contains("endpoint_password_hash"));
    }

    #[test]
    fn every_certificate_mistake_names_its_setting() {
        let c = Certificates::new("mistakes");
        assert!(check(&c.settings("server", Some("ca.crt"))).is_ok());
        let good = c.settings("server", None);
        let with = |change: &dyn Fn(&mut Settings)| {
            let mut s = good.clone();
            change(&mut s);
            problem(&s)
        };
        let starts = |message: String, setting: &str, reason: &str| {
            assert!(message.starts_with(setting) && message.contains(reason), "{message}");
            assert!(message.len() < 255, "fits in a notification");
        };
        starts(with(&|s| s.endpoint_tls_key = None), "endpoint_tls_cert", "endpoint_tls_key isn't");
        starts(with(&|s| s.endpoint_tls_cert = None), "endpoint_tls_key", "endpoint_tls_cert isn't");
        starts(
            with(&|s| s.endpoint_tls_cert = Some(c.path("nope.crt"))),
            "endpoint_tls_cert",
            "can't be used",
        );
        starts(with(&|s| s.endpoint_tls_key = Some(c.path("nope.key"))), "endpoint_tls_key", "can't be used");
        starts(with(&|s| s.endpoint_tls_cert = Some(c.path("junk.crt"))), "endpoint_tls_cert", "no PEM");
        starts(with(&|s| s.endpoint_tls_key = Some(c.path("server.crt"))), "endpoint_tls_key", "no PEM");
        starts(with(&|s| s.endpoint_tls_key = Some(c.path("client.key"))), "endpoint_tls_key", "belong");
        starts(with(&|s| s.endpoint_client_ca = Some(c.path("nope.crt"))), "endpoint_client_ca", "used");
        starts(with(&|s| s.endpoint_client_ca = Some(c.path("junk.crt"))), "endpoint_client_ca", "no PEM");
        starts(with(&|s| s.endpoint_client_ca = Some(c.path("old-ca.crt"))), "endpoint_client_ca", "expired");
        starts(problem(&c.settings("expired", None)), "endpoint_tls_cert", "expired");
        let no_https = Settings { endpoint_client_ca: Some(c.path("ca.crt")), ..Default::default() };
        starts(problem(&no_https), "endpoint_client_ca", "endpoint_tls_cert");
    }
}
