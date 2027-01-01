// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! The HTTPS listener's certificate, which can change while the gateway
//! runs: reloaded when its files change, or issued and renewed over ACME
//! (Let's Encrypt and other ACME certificate authorities).
//!
//! Both the TCP listener (HTTP/1.1 and HTTP/2) and the QUIC one (HTTP/3)
//! ask [`CertResolver`] for the certificate on every handshake, so a new
//! one is used from the next connection on, with no restart.

use crate::config::{AcmeChallenge, AcmeConfig, KeyExchange, ServerTls};
use arc_swap::ArcSwap;
use dashmap::DashMap;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The ALPN protocol of ACME's TLS-ALPN-01 challenge (RFC 8737).
pub const ACME_TLS_ALPN: &[u8] = b"acme-tls/1";

/// Hands out the current certificate on every TLS handshake.
#[derive(Debug)]
pub struct CertResolver {
    current: ArcSwap<CertifiedKey>,
    /// Answers TLS-ALPN-01 checks, so the listener must offer `acme-tls/1`.
    alpn_challenges: bool,
}

impl CertResolver {
    pub fn new(key: CertifiedKey) -> Arc<CertResolver> {
        Arc::new(CertResolver {
            current: ArcSwap::from_pointee(key),
            alpn_challenges: false,
        })
    }

    /// True when this resolver answers TLS-ALPN-01 checks.
    pub fn takes_alpn_challenges(&self) -> bool {
        self.alpn_challenges
    }

    /// Uses `key` from the next handshake on.
    pub fn set(&self, key: CertifiedKey) {
        self.current.store(Arc::new(key));
    }

    /// The certificate in use now, leaf first.
    pub fn current(&self) -> Arc<CertifiedKey> {
        self.current.load_full()
    }
}

impl ResolvesServerCert for CertResolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        // A TLS-ALPN-01 check gets the challenge certificate for its name,
        // or no handshake at all.
        if hello
            .alpn()
            .is_some_and(|mut protocols| protocols.any(|p| p == ACME_TLS_ALPN))
        {
            let name = hello.server_name()?.to_ascii_lowercase();
            return alpn_challenges().get(&name).map(|c| Arc::clone(&c));
        }
        Some(self.current.load_full())
    }
}

/// TLS-ALPN-01 challenge certificates waiting to be checked, by domain.
fn alpn_challenges() -> &'static DashMap<String, Arc<CertifiedKey>> {
    static MAP: OnceLock<DashMap<String, Arc<CertifiedKey>>> = OnceLock::new();
    MAP.get_or_init(DashMap::new)
}

/// The self-signed certificate that answers a TLS-ALPN-01 check: the
/// domain, and the SHA-256 of the key authorization in the acmeIdentifier
/// extension.
fn alpn_challenge_cert(domain: &str, digest: &[u8]) -> io::Result<CertifiedKey> {
    let mut params = rcgen::CertificateParams::new(vec![domain.to_string()]).map_err(invalid)?;
    params.custom_extensions = vec![rcgen::CustomExtension::new_acme_identifier(digest)];
    let key = rcgen::KeyPair::generate().map_err(invalid)?;
    let cert = params.self_signed(&key).map_err(invalid)?;
    // Not through `certified_key`: its check parses the certificate with
    // webpki, which refuses the critical acmeIdentifier extension.
    let der = PrivateKeyDer::try_from(key.serialize_der()).map_err(invalid)?;
    #[allow(deprecated)]
    let signer = rustls::crypto::ring::default_provider()
        .key_provider
        .load_private_key(der)
        .map_err(invalid)?;
    Ok(CertifiedKey::new(vec![cert.der().clone()], signer))
}

fn invalid(what: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// The crypto provider for TLS connections Dwarpal makes: ring, with its
/// key exchanges fastest first (X25519, P-256, P-384). A rustls client
/// sends a key share only for its first group, and rustls 0.23.49 lists
/// P-384 first in ring's defaults.
pub fn crypto_provider() -> rustls::crypto::CryptoProvider {
    use rustls::crypto::ring::kx_group;
    #[allow(deprecated)]
    let mut provider = rustls::crypto::ring::default_provider();
    provider.kx_groups = vec![kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1];
    provider
}

/// The crypto provider for TLS connections Dwarpal takes: ring, with only
/// the key exchanges in `groups` (`[server.tls] key_exchange`).
///
/// A rustls 0.23.49 server ranks P-384 above X25519 and P-256 whatever the
/// provider's order, so with P-384 on offer it picks P-384 for every client
/// that lists it, as browsers, curl and OpenSSL do: about a millisecond of
/// CPU per handshake in ring's generic big-number code, against tens of
/// microseconds for X25519, and a second round trip when the client sent
/// no P-384 key share. New HTTPS connections ran at half NGINX's rate on
/// twice its CPU. Leaving P-384 out by default fixes that.
pub fn server_crypto_provider(groups: &[KeyExchange]) -> rustls::crypto::CryptoProvider {
    use rustls::crypto::ring::kx_group;
    let mut provider = crypto_provider();
    provider.kx_groups = groups
        .iter()
        .map(|g| match g {
            KeyExchange::X25519 => kx_group::X25519,
            KeyExchange::P256 => kx_group::SECP256R1,
            KeyExchange::P384 => kx_group::SECP384R1,
        })
        .collect();
    provider
}

/// The process-wide default provider, for the TLS listeners Pingora builds
/// (the main one on the Pingora engine; admin, portal and metrics over TLS
/// on both engines): the `[server.tls] key_exchange` groups, or X25519 and
/// P-256 without `[server.tls]`.
///
/// Pingora's upstream connector takes the same default, so on the Pingora
/// engine TLS to upstreams offers only these groups too; the core engine's
/// upstream TLS uses [`crypto_provider`] with all three.
pub fn process_crypto_provider(tls: Option<&ServerTls>) -> rustls::crypto::CryptoProvider {
    match tls {
        Some(t) => server_crypto_provider(&t.key_exchange),
        None => server_crypto_provider(&[KeyExchange::X25519, KeyExchange::P256]),
    }
}

/// Makes `provider` the process default, which Pingora's TLS listener and
/// connector use. Call before any TLS setup; only the first call counts.
pub fn install_crypto_provider(provider: rustls::crypto::CryptoProvider) {
    let _ = rustls::crypto::CryptoProvider::install_default(provider);
}

/// Builds a signing certificate from PEM text: the chain, server first,
/// and its private key.
pub fn certified_key(cert_pem: &[u8], key_pem: &[u8]) -> io::Result<CertifiedKey> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<Result<_, _>>()
        .map_err(|e| invalid(format!("certificate: {e}")))?;
    if certs.is_empty() {
        return Err(invalid("no certificate found"));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem).map_err(|e| invalid(format!("key: {e}")))?;
    let provider = crypto_provider();
    let signer = provider
        .key_provider
        .load_private_key(key)
        .map_err(|e| invalid(format!("key: {e}")))?;
    let ck = CertifiedKey::new(certs, signer);
    ck.keys_match()
        .map_err(|e| invalid(format!("certificate and key do not match: {e}")))?;
    Ok(ck)
}

/// When the leaf certificate's validity starts and ends, in seconds since
/// 1970.
pub fn validity(key: &CertifiedKey) -> io::Result<(i64, i64)> {
    let leaf = key.cert.first().ok_or_else(|| invalid("empty chain"))?;
    let (_, cert) = x509_parser::parse_x509_certificate(leaf)
        .map_err(|e| invalid(format!("certificate: {e}")))?;
    let v = cert.validity();
    Ok((v.not_before.timestamp(), v.not_after.timestamp()))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// True once a certificate has less than a third of its lifetime left:
/// 30 days for Let's Encrypt's 90-day certificates, and still sensible as
/// lifetimes get shorter.
pub fn needs_renewal(not_before: i64, not_after: i64, now: i64) -> bool {
    let lifetime = (not_after - not_before).max(0);
    not_after - now < lifetime / 3
}

// --- Files ---------------------------------------------------------------

fn modified(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Loads `cert_file` and `key_file`, then watches them: when either
/// changes and the pair loads, it is used from the next handshake on. A
/// pair that fails to load is logged and the old certificate stays.
pub fn from_files(cert_file: &str, key_file: &str) -> io::Result<Arc<CertResolver>> {
    let load = |c: &str, k: &str| -> io::Result<CertifiedKey> {
        let cert = std::fs::read(c).map_err(|e| invalid(format!("{c}: {e}")))?;
        let key = std::fs::read(k).map_err(|e| invalid(format!("{k}: {e}")))?;
        certified_key(&cert, &key).map_err(|e| invalid(format!("{c}: {e}")))
    };
    let resolver = CertResolver::new(load(cert_file, key_file)?);
    let (c, k, r) = (
        cert_file.to_string(),
        key_file.to_string(),
        Arc::clone(&resolver),
    );
    std::thread::Builder::new()
        .name("dwarpal-cert-reload".into())
        .spawn(move || {
            let mut seen = (modified(&c), modified(&k));
            loop {
                std::thread::sleep(FILE_CHECK);
                let now = (modified(&c), modified(&k));
                if now == seen {
                    continue;
                }
                seen = now;
                match load(&c, &k) {
                    Ok(key) => {
                        r.set(key);
                        log::warn!("reloaded the HTTPS certificate from {c}");
                    }
                    Err(e) => log::error!("kept the old HTTPS certificate: {e}"),
                }
            }
        })?;
    Ok(resolver)
}

/// How often certificate files are checked for changes.
const FILE_CHECK: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(10)
};

// --- ACME ----------------------------------------------------------------

/// HTTP-01 answers waiting for the certificate authority: token to key
/// authorization. The plain HTTP listener serves them.
fn challenges() -> &'static DashMap<String, String> {
    static C: OnceLock<DashMap<String, String>> = OnceLock::new();
    C.get_or_init(DashMap::new)
}

/// The path prefix of HTTP-01 challenge requests.
pub const CHALLENGE_PREFIX: &str = "/.well-known/acme-challenge/";

/// The answer to an HTTP-01 challenge request for `path`, if one waits.
pub fn challenge_answer(path: &str) -> Option<String> {
    let token = path.strip_prefix(CHALLENGE_PREFIX)?;
    challenges().get(token).map(|v| v.value().clone())
}

/// Files kept in the ACME cache folder.
struct Cache {
    dir: PathBuf,
}

impl Cache {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(name)).ok()
    }

    /// Writes a file only the gateway's user can read, then moves it into
    /// place, so a crash never leaves half a file.
    fn write(&self, name: &str, data: &[u8]) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.path(&format!(".{name}.tmp"));
        {
            use std::io::Write;
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(&tmp)?;
            f.write_all(data)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, self.path(name))
    }
}

/// A self-signed certificate for the listener to start with while the
/// first real one is issued. Clients will not trust it.
fn placeholder(domains: &[String]) -> io::Result<CertifiedKey> {
    let c = rcgen::generate_simple_self_signed(domains.to_vec()).map_err(invalid)?;
    certified_key(
        c.cert.pem().as_bytes(),
        c.signing_key.serialize_pem().as_bytes(),
    )
}

/// Starts the certificate from the ACME cache (or a placeholder) and a
/// background thread that issues it, then renews it before it runs out.
pub fn from_acme(acme: &AcmeConfig) -> io::Result<Arc<CertResolver>> {
    let cache = Cache {
        dir: PathBuf::from(&acme.cache_dir),
    };
    let cached = match (cache.read("cert.pem"), cache.read("key.pem")) {
        (Some(c), Some(k)) => match certified_key(&c, &k) {
            Ok(key) => Some(key),
            Err(e) => {
                log::error!("ignoring the cached certificate in {}: {e}", acme.cache_dir);
                None
            }
        },
        _ => None,
    };
    let resolver = Arc::new(CertResolver {
        current: ArcSwap::from_pointee(match cached {
            Some(k) => k,
            None => placeholder(&acme.domains)?,
        }),
        alpn_challenges: acme.challenge == AcmeChallenge::TlsAlpn01,
    });
    let (acme, r) = (acme.clone(), Arc::clone(&resolver));
    std::thread::Builder::new()
        .name("dwarpal-acme".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("ACME runtime");
            rt.block_on(renew_forever(acme, cache, r));
        })?;
    Ok(resolver)
}

/// After a failed issue, wait this long before the next try, doubling up
/// to `RETRY_MAX`; otherwise look at the certificate every `RECHECK`.
const RETRY_FIRST: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(30 * 60);
const RECHECK: Duration = Duration::from_secs(12 * 60 * 60);

async fn renew_forever(acme: AcmeConfig, cache: Cache, resolver: Arc<CertResolver>) {
    let mut retry = RETRY_FIRST;
    loop {
        let due = match validity(&resolver.current()) {
            // A placeholder or a certificate for other names is renewed at
            // once.
            Ok((from, to)) => {
                needs_renewal(from, to, now()) || !covers(&resolver.current(), &acme.domains)
            }
            Err(_) => true,
        };
        let wait = if !due {
            RECHECK
        } else {
            match issue(&acme, &cache).await {
                Ok(key) => {
                    resolver.set(key);
                    log::warn!(
                        "issued an HTTPS certificate for {}",
                        acme.domains.join(", ")
                    );
                    retry = RETRY_FIRST;
                    RECHECK
                }
                Err(e) => {
                    log::error!(
                        "could not get an HTTPS certificate for {}: {e}; trying again in {} seconds",
                        acme.domains.join(", "),
                        retry.as_secs()
                    );
                    let wait = retry;
                    retry = (retry * 2).min(RETRY_MAX);
                    wait
                }
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// True when the certificate names every domain.
fn covers(key: &CertifiedKey, domains: &[String]) -> bool {
    let Some(leaf) = key.cert.first() else {
        return false;
    };
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(leaf) else {
        return false;
    };
    // A self-signed placeholder is not the real thing, whatever it names.
    if cert.issuer() == cert.subject() {
        return false;
    }
    let names: Vec<String> = cert
        .subject_alternative_name()
        .ok()
        .flatten()
        .map(|san| {
            san.value
                .general_names
                .iter()
                .filter_map(|n| match n {
                    x509_parser::extensions::GeneralName::DNSName(d) => {
                        Some(d.to_ascii_lowercase())
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    domains
        .iter()
        .all(|d| names.contains(&d.to_ascii_lowercase()))
}

/// Gets a certificate over ACME with HTTP-01 challenges and saves it.
async fn issue(
    acme: &AcmeConfig,
    cache: &Cache,
) -> Result<CertifiedKey, Box<dyn std::error::Error>> {
    use instant_acme::{
        Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, NewAccount,
        NewOrder, OrderStatus, RetryPolicy,
    };
    let builder = || match &acme.ca_file {
        Some(ca) => Account::builder_with_root(ca),
        None => Account::builder(),
    };
    let account = match cache
        .read("account.json")
        .and_then(|b| serde_json::from_slice::<AccountCredentials>(&b).ok())
    {
        Some(creds) => builder()?.from_credentials(creds).await?,
        None => {
            let contact: Vec<String> = acme.contact.iter().map(|c| format!("mailto:{c}")).collect();
            let contact: Vec<&str> = contact.iter().map(String::as_str).collect();
            let (account, creds) = builder()?
                .create(
                    &NewAccount {
                        contact: &contact,
                        terms_of_service_agreed: acme.terms_agreed,
                        only_return_existing: false,
                    },
                    acme.directory.clone(),
                    None,
                )
                .await?;
            cache.write("account.json", serde_json::to_string(&creds)?.as_bytes())?;
            account
        }
    };

    let ids: Vec<Identifier> = acme
        .domains
        .iter()
        .map(|d| Identifier::Dns(d.clone()))
        .collect();
    let mut order = account.new_order(&NewOrder::new(&ids)).await?;
    let kind = match acme.challenge {
        AcmeChallenge::Http01 => ChallengeType::Http01,
        AcmeChallenge::TlsAlpn01 => ChallengeType::TlsAlpn01,
        AcmeChallenge::Dns01 => ChallengeType::Dns01,
    };
    // What to take down once the order is decided, however it ends.
    let mut tokens = Vec::new();
    let mut alpn_names = Vec::new();
    let mut records = Vec::new();
    let prepared: Result<(), Box<dyn std::error::Error>> = async {
        let mut auths = order.authorizations();
        while let Some(auth) = auths.next().await {
            let mut auth = auth?;
            if auth.status == AuthorizationStatus::Valid {
                continue;
            }
            let mut challenge = auth.challenge(kind.clone()).ok_or_else(|| {
                format!("the certificate authority offered no {kind:?} challenge")
            })?;
            let domain = match challenge.identifier().identifier {
                Identifier::Dns(d) => d.clone(),
                other => return Err(format!("cannot answer for {other:?}").into()),
            };
            let key_auth = challenge.key_authorization();
            match acme.challenge {
                AcmeChallenge::Http01 => {
                    challenges().insert(challenge.token.clone(), key_auth.as_str().to_string());
                    tokens.push(challenge.token.clone());
                }
                AcmeChallenge::TlsAlpn01 => {
                    let name = domain.to_ascii_lowercase();
                    let cert = alpn_challenge_cert(&name, key_auth.digest().as_ref())?;
                    alpn_challenges().insert(name.clone(), Arc::new(cert));
                    alpn_names.push(name);
                }
                AcmeChallenge::Dns01 => {
                    let dns = acme.dns.clone().ok_or("dns-01 without a DNS provider")?;
                    let (name, value) = (crate::dns::challenge_name(&domain), key_auth.dns_value());
                    let record =
                        tokio::task::spawn_blocking(move || crate::dns::add(&dns, &name, &value))
                            .await??;
                    records.push(record);
                }
            }
            if acme.challenge != AcmeChallenge::Dns01 {
                challenge.set_ready().await?;
            }
        }
        if acme.challenge == AcmeChallenge::Dns01 {
            // Give the records time to reach the DNS servers, then tell
            // the certificate authority to look.
            let wait = acme.dns.as_ref().map(|d| d.propagation_secs).unwrap_or(0);
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let mut auths = order.authorizations();
            while let Some(auth) = auths.next().await {
                let mut auth = auth?;
                if auth.status == AuthorizationStatus::Valid {
                    continue;
                }
                if let Some(mut challenge) = auth.challenge(ChallengeType::Dns01) {
                    challenge.set_ready().await?;
                }
            }
        }
        Ok(())
    }
    .await;
    let retry = RetryPolicy::new().timeout(Duration::from_secs(180));
    let status = match prepared {
        Ok(()) => order.poll_ready(&retry).await.map_err(Into::into),
        Err(e) => Err(e),
    };
    for t in &tokens {
        challenges().remove(t);
    }
    for n in &alpn_names {
        alpn_challenges().remove(n);
    }
    if let Some(dns) = acme.dns.clone() {
        let records = std::mem::take(&mut records);
        let _ = tokio::task::spawn_blocking(move || {
            for r in &records {
                if let Err(e) = crate::dns::remove(&dns, r) {
                    log::warn!("could not remove the ACME TXT record {}: {e}", r.name);
                }
            }
        })
        .await;
    }
    let status: OrderStatus = status?;
    if status != OrderStatus::Ready {
        return Err(format!("the order ended as {status:?}").into());
    }
    let key_pem = order.finalize().await?;
    let cert_pem = order.poll_certificate(&retry).await?;
    let key = certified_key(cert_pem.as_bytes(), key_pem.as_bytes())?;
    cache.write("key.pem", key_pem.as_bytes())?;
    cache.write("cert.pem", cert_pem.as_bytes())?;
    Ok(key)
}

/// Checks client certificates against the roots in `ca_file`. Without
/// `required`, a client may send none, and only `mtls` routes refuse it.
pub fn client_verifier(
    cfg: &crate::config::ClientAuthConfig,
) -> io::Result<Arc<dyn rustls::server::danger::ClientCertVerifier>> {
    let pem = std::fs::read(&cfg.ca_file)
        .map_err(|e| invalid(format!("cannot read {}: {e}", cfg.ca_file)))?;
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(&pem) {
        let cert = cert.map_err(|e| invalid(format!("{}: {e}", cfg.ca_file)))?;
        roots
            .add(cert)
            .map_err(|e| invalid(format!("{}: {e}", cfg.ca_file)))?;
    }
    if roots.is_empty() {
        return Err(invalid(format!("no certificate in {}", cfg.ca_file)));
    }
    let provider = Arc::new(crate::certs::crypto_provider());
    let builder =
        rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider);
    let builder = if cfg.required {
        builder
    } else {
        builder.allow_unauthenticated()
    };
    builder.build().map_err(invalid)
}

/// The certificates the listeners use, by listener, for the admin
/// dashboard.
type Registry = std::sync::Mutex<Vec<(String, Arc<CertResolver>)>>;

fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Records which certificate a listener serves, so the dashboard can show
/// it.
pub fn register(listener: &str, resolver: &Arc<CertResolver>) {
    let mut r = registry().lock().unwrap_or_else(|e| e.into_inner());
    r.retain(|(l, _)| l != listener);
    r.push((listener.to_string(), Arc::clone(resolver)));
}

/// What the dashboard shows of one listener's certificate.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CertInfo {
    pub listener: String,
    /// Names the certificate covers (DNS names in its SAN).
    pub names: Vec<String>,
    pub not_before: i64,
    pub not_after: i64,
    /// Less than a third of its lifetime is left.
    pub renew_soon: bool,
}

fn names_of(key: &CertifiedKey) -> Vec<String> {
    let Some(leaf) = key.cert.first() else {
        return Vec::new();
    };
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(leaf) else {
        return Vec::new();
    };
    cert.subject_alternative_name()
        .ok()
        .flatten()
        .map(|san| {
            san.value
                .general_names
                .iter()
                .filter_map(|n| match n {
                    x509_parser::extensions::GeneralName::DNSName(d) => Some(d.to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Every registered listener's certificate as it is now.
pub fn summary() -> Vec<CertInfo> {
    let r = registry().lock().unwrap_or_else(|e| e.into_inner());
    let now = now();
    r.iter()
        .filter_map(|(listener, res)| {
            let key = res.current();
            let (from, to) = validity(&key).ok()?;
            Some(CertInfo {
                listener: listener.clone(),
                names: names_of(&key),
                not_before: from,
                not_after: to,
                renew_soon: needs_renewal(from, to, now),
            })
        })
        .collect()
}

/// The certificate source the config asks for.
pub fn resolver_for(tls: &ServerTls) -> io::Result<Arc<CertResolver>> {
    match &tls.acme {
        Some(acme) => from_acme(acme),
        None => from_files(&tls.cert_file, &tls.key_file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CERT: &[u8] = include_bytes!("../tests/data/server.pem");
    const KEY: &[u8] = include_bytes!("../tests/data/server.key");

    #[test]
    fn loads_a_certificate_and_reads_its_dates() {
        let key = certified_key(CERT, KEY).unwrap();
        let (from, to) = validity(&key).unwrap();
        assert!(from < to);
        assert!(
            names_of(&key).iter().any(|n| n == "localhost"),
            "{:?}",
            names_of(&key)
        );
        register("test-listener", &CertResolver::new(key));
        let s = summary();
        let mine = s.iter().find(|c| c.listener == "test-listener").unwrap();
        assert_eq!((mine.not_before, mine.not_after), (from, to));
        assert!(certified_key(CERT, b"not a key").is_err());
        assert!(certified_key(b"", KEY).is_err());
    }

    /// Handshakes in memory and returns the key exchange the server chose.
    fn negotiated(
        server: Arc<rustls::ServerConfig>,
        client_groups: &[&'static dyn rustls::crypto::SupportedKxGroup],
    ) -> rustls::NamedGroup {
        #[allow(deprecated)]
        let mut provider = rustls::crypto::ring::default_provider();
        provider.kx_groups = client_groups.to_vec();
        let mut roots = rustls::RootCertStore::empty();
        for c in CertificateDer::pem_slice_iter(include_bytes!("../tests/data/ca.pem")) {
            roots.add(c.unwrap()).unwrap();
        }
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let mut c =
            rustls::ClientConnection::new(Arc::new(client), "localhost".try_into().unwrap())
                .unwrap();
        let mut s = rustls::ServerConnection::new(server).unwrap();
        let mut buf = Vec::new();
        for _ in 0..10 {
            buf.clear();
            while c.wants_write() {
                c.write_tls(&mut buf).unwrap();
            }
            s.read_tls(&mut &buf[..]).unwrap();
            s.process_new_packets().unwrap();
            buf.clear();
            while s.wants_write() {
                s.write_tls(&mut buf).unwrap();
            }
            c.read_tls(&mut &buf[..]).unwrap();
            c.process_new_packets().unwrap();
            if !c.is_handshaking() && !s.is_handshaking() {
                break;
            }
        }
        assert!(!s.is_handshaking(), "handshake did not finish");
        s.negotiated_key_exchange_group().unwrap().name()
    }

    #[test]
    fn https_picks_x25519_not_p384() {
        use rustls::crypto::ring::kx_group::{SECP256R1, SECP384R1, X25519};
        let server = |groups: &[KeyExchange]| {
            let key = certified_key(CERT, KEY).unwrap();
            crate::fastcore::server_tls_config(CertResolver::new(key), true, None, groups).unwrap()
        };
        let default = crate::config::Config::from_toml(
            "[server]\nlisten = \"127.0.0.1:1\"\n[server.tls]\nlisten = \"127.0.0.1:2\"\ncert_file = \"c\"\nkey_file = \"k\"\n",
        )
        .unwrap()
        .server
        .tls
        .unwrap()
        .key_exchange;
        // A browser or curl lists P-384 too. rustls ranks P-384 above
        // X25519, so with it on offer every handshake paid for it.
        for client in [
            &[X25519, SECP256R1, SECP384R1][..],
            &[SECP384R1, X25519, SECP256R1][..],
        ] {
            assert_eq!(
                negotiated(server(&default), client),
                rustls::NamedGroup::X25519
            );
        }
        // The listeners Pingora builds take the process default, with or
        // without [server.tls].
        let tls = crate::config::Config::from_toml(
            "[server]\nlisten = \"127.0.0.1:1\"\n[server.tls]\nlisten = \"127.0.0.1:2\"\ncert_file = \"c\"\nkey_file = \"k\"\n",
        )
        .unwrap()
        .server
        .tls;
        for t in [tls.as_ref(), None] {
            let provider = Arc::new(process_crypto_provider(t));
            let key = certified_key(CERT, KEY).unwrap();
            let pingora_like = rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_cert_resolver(CertResolver::new(key));
            assert_eq!(
                negotiated(Arc::new(pingora_like), &[X25519, SECP256R1, SECP384R1]),
                rustls::NamedGroup::X25519
            );
        }
        // A client that only speaks P-384 gets it where it is turned on.
        let p384 = [KeyExchange::X25519, KeyExchange::P256, KeyExchange::P384];
        assert_eq!(
            negotiated(server(&p384), &[SECP384R1]),
            rustls::NamedGroup::secp384r1
        );
        // Dwarpal as a client offers X25519 first, so it sends that share.
        assert_eq!(
            crate::certs::crypto_provider().kx_groups[0].name(),
            rustls::NamedGroup::X25519
        );
    }

    #[test]
    fn renews_with_a_third_of_the_lifetime_left() {
        let day = 86_400;
        let (from, to) = (0, 90 * day);
        assert!(!needs_renewal(from, to, 59 * day));
        assert!(needs_renewal(from, to, 61 * day));
        assert!(needs_renewal(from, to, 100 * day));
    }

    #[test]
    fn a_placeholder_never_counts_as_issued() {
        let p = placeholder(&["example.com".to_string()]).unwrap();
        assert!(!covers(&p, &["example.com".to_string()]));
    }

    #[test]
    fn serves_only_waiting_challenges() {
        challenges().insert("tok-1".into(), "tok-1.thumb".into());
        assert_eq!(
            challenge_answer("/.well-known/acme-challenge/tok-1").as_deref(),
            Some("tok-1.thumb")
        );
        assert_eq!(challenge_answer("/.well-known/acme-challenge/other"), None);
        assert_eq!(challenge_answer("/tok-1"), None);
        challenges().remove("tok-1");
    }

    #[test]
    fn reloads_changed_files_and_keeps_the_old_pair_on_a_bad_one() {
        let dir = std::env::temp_dir().join(format!("dwarpal-certs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (c, k) = (dir.join("cert.pem"), dir.join("key.pem"));
        std::fs::write(&c, CERT).unwrap();
        std::fs::write(&k, KEY).unwrap();
        let r = from_files(c.to_str().unwrap(), k.to_str().unwrap()).unwrap();
        let first = r.current().cert[0].clone();

        // A key that doesn't parse: the old pair stays.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&k, b"broken").unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(r.current().cert[0], first);

        // A new valid pair is picked up.
        let new = rcgen::generate_simple_self_signed(vec!["b.test".to_string()]).unwrap();
        std::fs::write(&c, new.cert.pem()).unwrap();
        std::fs::write(&k, new.signing_key.serialize_pem()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while r.current().cert[0] == first && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_ne!(r.current().cert[0], first);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn swaps_the_certificate_in_use() {
        let r = CertResolver::new(certified_key(CERT, KEY).unwrap());
        let before = r.current();
        r.set(placeholder(&["a.test".to_string()]).unwrap());
        assert_ne!(before.cert[0], r.current().cert[0]);
    }
}
