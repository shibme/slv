//! Automatic TLS certificate generation/rotation for the admission webhook.

use crate::reconcile::explain;
use crate::{env_duration, env_or_default};
use base64::Engine;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, Patch, PatchParams, PostParams};
use kube::runtime::WatchStreamExt;
use kube::runtime::watcher::{self, Event, watcher};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_RSA_SHA256, RsaKeySize,
};
use rsa::PrivateKey;
use rsa::pkcs1::EncodeRsaPrivateKey;
use rsa::pkcs8::{DecodePrivateKey, LineEnding};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use tokio::sync::{Mutex, Notify, watch};
use tokio::time::Instant;

pub const CA_CERT_KEY: &str = "ca.crt";
pub const CA_KEY_KEY: &str = "ca.key";
pub const TLS_CERT_KEY: &str = "tls.crt";
pub const TLS_KEY_KEY: &str = "tls.key";
/// How long Kubernetes accepts the previous authority after a change. All replicas have the new
/// certificate within moments, unless one of them has just lost its connection.
const KEEP_PREVIOUS: Duration = Duration::from_secs(120);

#[derive(Clone, Debug)]
pub struct CertMaterial {
    pub ca_pem: String,
    pub ca_key_pem: String,
    pub cert_pem: String,
    pub key_pem: String,
}

fn rcgen_time(dt: DateTime<Utc>) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(dt.timestamp()).expect("valid timestamp")
}

fn generate_rsa_key() -> Result<KeyPair, String> {
    KeyPair::generate_rsa_for(&PKCS_RSA_SHA256, RsaKeySize::_2048).map_err(|e| e.to_string())
}

/// A key in the format PKCS#1. Up to version 0.25, the operator can't read any other, and somebody
/// may have to go back to that.
fn rsa_key_to_pkcs1_pem(key: &KeyPair) -> Result<String, String> {
    let private_key =
        PrivateKey::from_pkcs8_der(key.serialized_der()).map_err(|e| e.to_string())?;
    let pem = private_key
        .to_pkcs1_pem(LineEnding::LF)
        .map_err(|e| e.to_string())?;
    Ok(pem.to_string())
}

fn generate_server_material(
    dns_name: &str,
    server_key: &KeyPair,
    issuer: &Issuer<'_, &KeyPair>,
    server_validity: Duration,
) -> Result<String, String> {
    let now = Utc::now();
    let mut server_params =
        CertificateParams::new(vec![dns_name.to_string()]).map_err(|e| e.to_string())?;
    server_params
        .distinguished_name
        .push(DnType::CommonName, dns_name);
    server_params.not_before = rcgen_time(now - chrono::Duration::hours(1));
    let server_expiry = now + chrono::Duration::from_std(server_validity).unwrap_or_default();
    server_params.not_after = rcgen_time(server_expiry);
    server_params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let server_cert = server_params
        .signed_by(server_key, issuer)
        .map_err(|e| e.to_string())?;
    Ok(server_cert.pem())
}

pub fn generate(
    dns_name: &str,
    ca_name: &str,
    ca_org: &str,
    ca_validity: Duration,
    server_validity: Duration,
) -> Result<CertMaterial, String> {
    let now = Utc::now();
    let ca_key = generate_rsa_key()?;
    let ca_key_pem = rsa_key_to_pkcs1_pem(&ca_key)?;
    let mut ca_params =
        CertificateParams::new(vec![ca_name.to_string()]).map_err(|e| e.to_string())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, ca_name);
    ca_params
        .distinguished_name
        .push(DnType::OrganizationName, ca_org);
    ca_params.not_before = rcgen_time(now - chrono::Duration::hours(1));
    ca_params.not_after =
        rcgen_time(now + chrono::Duration::from_std(ca_validity).unwrap_or_default());
    ca_params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    let ca_cert = ca_params.self_signed(&ca_key).map_err(|e| e.to_string())?;
    let issuer = Issuer::from_params(&ca_params, &ca_key);

    let server_key = generate_rsa_key()?;
    let server_key_pem = rsa_key_to_pkcs1_pem(&server_key)?;
    let cert_pem = generate_server_material(dns_name, &server_key, &issuer, server_validity)?;
    Ok(CertMaterial {
        ca_pem: ca_cert.pem(),
        ca_key_pem,
        cert_pem,
        key_pem: server_key_pem,
    })
}

fn rotate_server_material(
    dns_name: &str,
    existing: &CertMaterial,
    server_validity: Duration,
) -> Result<CertMaterial, String> {
    let ca_key = KeyPair::from_pem(&existing.ca_key_pem).map_err(|e| e.to_string())?;
    let issuer = Issuer::from_ca_cert_pem(&existing.ca_pem, &ca_key).map_err(|e| e.to_string())?;
    let server_key = generate_rsa_key()?;
    let server_key_pem = rsa_key_to_pkcs1_pem(&server_key)?;
    let cert_pem = generate_server_material(dns_name, &server_key, &issuer, server_validity)?;
    Ok(CertMaterial {
        ca_pem: existing.ca_pem.clone(),
        ca_key_pem: existing.ca_key_pem.clone(),
        cert_pem,
        key_pem: server_key_pem,
    })
}

/// Build a rustls server configuration from PEM cert/key bytes.
pub fn tls_server_config(
    cert_pem: &str,
    key_pem: &str,
    enable_http2: bool,
) -> Result<rustls::ServerConfig, String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    if certs.is_empty() {
        return Err("no certificates found in PEM data".to_string());
    }
    let key: PrivateKeyDer<'static> =
        PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).map_err(|e| e.to_string())?;
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    config.alpn_protocols = if enable_http2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    Ok(config)
}

fn webhook_config_api(client: &Client) -> Api<DynamicObject> {
    let resource = ApiResource {
        group: "admissionregistration.k8s.io".to_string(),
        version: "v1".to_string(),
        api_version: "admissionregistration.k8s.io/v1".to_string(),
        kind: "ValidatingWebhookConfiguration".to_string(),
        plural: "validatingwebhookconfigurations".to_string(),
    };
    Api::all_with(client.clone(), &resource)
}

/// The authorities that Kubernetes accepts. After a change, the previous ones can stay for a while,
/// because not all replicas have received the new certificate yet.
fn ca_bundle(current: &str, ca_pem: &str, keep_previous: bool) -> String {
    const END: &str = "-----END CERTIFICATE-----";
    let now = Utc::now();
    let previous = current
        .split_inclusive(END)
        .map(str::trim)
        .filter(|pem| pem.ends_with(END) && *pem != ca_pem.trim())
        .filter(|pem| certificate_not_after(pem).is_some_and(|expiry| expiry > now))
        .take(if keep_previous { 3 } else { 0 });
    std::iter::once(ca_pem.trim())
        .chain(previous)
        .map(|pem| format!("{pem}\n"))
        .collect()
}

/// True if a webhook in the configuration is for another service than ours, which has its own
/// authority.
fn is_for_another_service(client_config: &Value, namespace: &str, service: &str) -> bool {
    let other = &client_config["service"];
    other.is_object() && (other["name"] != service || other["namespace"] != namespace)
}

fn expires_before_lookahead(pem: &str, now: DateTime<Utc>, lookahead: Duration) -> bool {
    let Some(expiry) = certificate_not_after(pem) else {
        return true;
    };
    expiry - now <= chrono::Duration::from_std(lookahead).unwrap_or_default()
}

/// Checks a certificate like Kubernetes does: its key, its authority, its time and its name.
fn is_accepted(material: &CertMaterial, dns_name: &str) -> bool {
    let check = || {
        tls_server_config(&material.cert_pem, &material.key_pem, false).ok()?;
        let mut roots = rustls::RootCertStore::empty();
        let authority = CertificateDer::from_pem_slice(material.ca_pem.as_bytes()).ok()?;
        roots.add(authority).ok()?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .ok()?;
        let certificate = CertificateDer::from_pem_slice(material.cert_pem.as_bytes()).ok()?;
        let name = ServerName::try_from(dns_name).ok()?;
        verifier
            .verify_server_cert(&certificate, &[], &name, &[], UnixTime::now())
            .ok()
    };
    check().is_some()
}

fn material_data(material: &CertMaterial) -> BTreeMap<String, ByteString> {
    BTreeMap::from([
        (
            CA_CERT_KEY.to_string(),
            ByteString(material.ca_pem.as_bytes().to_vec()),
        ),
        (
            CA_KEY_KEY.to_string(),
            ByteString(material.ca_key_pem.as_bytes().to_vec()),
        ),
        (
            TLS_CERT_KEY.to_string(),
            ByteString(material.cert_pem.as_bytes().to_vec()),
        ),
        (
            TLS_KEY_KEY.to_string(),
            ByteString(material.key_pem.as_bytes().to_vec()),
        ),
    ])
}

/// The certificate that the server uses now. There is none in the beginning.
pub(crate) type Certificate = watch::Receiver<Option<Arc<rustls::ServerConfig>>>;

/// Reads a certificate that somebody else takes care of. Kubernetes changes the files when it is renewed.
pub(crate) fn from_files(cert_dir: &str, enable_http2: bool) -> Certificate {
    let (sender, certificate) = watch::channel(None);
    let cert_dir = cert_dir.to_string();
    tokio::spawn(async move {
        let (mut current, mut problem) = (None, String::new());
        while !sender.is_closed() {
            let read = |name: &str| fs::read_to_string(format!("{cert_dir}/{name}"));
            let files = read(TLS_CERT_KEY).and_then(|cert| Ok((cert, read(TLS_KEY_KEY)?)));
            let config = match files {
                Ok(files) if current.as_ref() == Some(&files) => Ok(None),
                Ok(files) => tls_server_config(&files.0, &files.1, enable_http2).map(|config| {
                    current = Some(files);
                    Some(config)
                }),
                Err(error) => Err(error.to_string()),
            };
            match config {
                Ok(config) => {
                    problem.clear();
                    if let Some(config) = config {
                        let _ = sender.send(Some(Arc::new(config)));
                    }
                }
                Err(error) if error != problem => {
                    eprintln!("webhook certificate in {cert_dir}: {error}");
                    problem = error;
                }
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
    certificate
}

/// The secret that has the certificate for the check of vaults.
pub(crate) fn secret_name() -> String {
    env_or_default("SLV_WEBHOOK_SECRET_NAME", "slv-webhook-server-cert")
}

/// The certificate for the check of vaults, and all about its renewal.
pub(crate) struct Rotation {
    client: Client,
    namespace: String,
    pub(crate) secret_name: String,
    pub(crate) cert_dir: String,
    webhook_config_name: String,
    service: String,
    dns_name: String,
    ca_name: String,
    ca_org: String,
    ca_validity: Duration,
    server_validity: Duration,
    lookahead: Duration,
    check_frequency: Duration,
    /// Somebody has deleted the certificate.
    missing: Arc<Notify>,
    /// Only one certificate is made at a time.
    working: Mutex<()>,
}

impl Rotation {
    pub(crate) fn from_env(client: &Client, namespace: &str) -> Self {
        let text = |name: &str, default: &str| env_or_default(name, default);
        let hours =
            |name: &str, default: u64| env_duration(name, Duration::from_secs(default * 60 * 60));
        let service = text("SLV_WEBHOOK_SERVICE_NAME", "slv-webhook-service");
        Self {
            client: client.clone(),
            namespace: namespace.to_string(),
            secret_name: secret_name(),
            cert_dir: text(
                "SLV_WEBHOOK_CERT_DIR",
                "/tmp/k8s-webhook-server/serving-certs",
            ),
            webhook_config_name: text("SLV_WEBHOOK_VWH_NAME", "slv-operator-validating-webhook"),
            dns_name: format!("{service}.{namespace}.svc"),
            service,
            ca_name: text("SLV_WEBHOOK_CA_NAME", "slv-webhook-ca"),
            ca_org: text("SLV_WEBHOOK_CA_ORG", "slv"),
            ca_validity: hours("SLV_CA_CERT_DURATION", 3 * 365 * 24),
            server_validity: hours("SLV_SERVER_CERT_DURATION", 365 * 24),
            lookahead: hours("SLV_LOOKAHEAD_INTERVAL", 7 * 24),
            check_frequency: hours("SLV_ROTATION_CHECK_FREQUENCY", 24),
            missing: Arc::default(),
            working: Mutex::default(),
        }
    }

    /// The certificate in the cluster, and each new one at once. If its secret was mounted as a file,
    /// Kubernetes could take more than a minute to update that, and refuse all vaults until then.
    pub(crate) fn follow(&self, enable_http2: bool) -> Certificate {
        let (sender, certificate) = watch::channel(None);
        let secrets: Api<Secret> = Api::namespaced(self.client.clone(), &self.namespace);
        let only_this_one = format!("metadata.name={}", self.secret_name);
        let only_this_one = watcher::Config::default().fields(&only_this_one);
        let missing = self.missing.clone();
        tokio::spawn(async move {
            let mut events = pin!(watcher(secrets, only_this_one).default_backoff());
            while let Some(event) = events.next().await {
                let material = match event {
                    Ok(Event::Apply(secret) | Event::InitApply(secret)) => {
                        Ok(material_from_secret(&secret))
                    }
                    Ok(Event::Delete(_)) => Ok(None),
                    Ok(Event::Init | Event::InitDone) => continue,
                    Err(error) => Err(error.to_string()),
                };
                let config = match material {
                    Ok(Some(new)) => tls_server_config(&new.cert_pem, &new.key_pem, enable_http2),
                    // The leader makes a new one. Until then, the last one is good enough.
                    Ok(None) => {
                        missing.notify_one();
                        continue;
                    }
                    Err(error) => Err(error),
                };
                match config {
                    Ok(config) => sender.send_replace(Some(Arc::new(config))),
                    Err(error) => {
                        eprintln!("webhook certificate: {error}");
                        continue;
                    }
                };
            }
        });
        certificate
    }

    /// Makes sure that there is a valid certificate, again and again.
    pub(crate) async fn keep_fresh(&self) {
        // Until a moment ago, another replica was the leader. If that had other settings, it may
        // still answer requests with a certificate of another authority.
        let mut changed = Instant::now();
        loop {
            let is_recent = changed.elapsed() < KEEP_PREVIOUS;
            let pause = match self.ensure(is_recent).await {
                Ok(true) => {
                    println!("renewed the webhook certificate");
                    changed = Instant::now();
                    self.check_frequency
                }
                Ok(false) => self.check_frequency,
                Err(error) => {
                    eprintln!("certificate rotation failed: {error}");
                    Duration::from_secs(5)
                }
            };
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = self.missing.notified() => {}
            }
        }
    }

    /// Makes the first certificate if the leader doesn't do that within some time. The leader can be
    /// a replica with other settings, which doesn't need one, and which Kubernetes only stops when
    /// this one is ready.
    pub(crate) async fn begin_without_leader(&self, certificate: Certificate, patience: Duration) {
        loop {
            tokio::time::sleep(patience).await;
            if certificate.borrow().is_some() {
                return;
            }
            match self.ensure(true).await {
                Ok(true) => println!("made a webhook certificate without the leader"),
                Ok(false) => {}
                Err(error) => eprintln!("webhook certificate: {error}"),
            }
        }
    }

    fn generate(&self) -> Result<CertMaterial, String> {
        generate(
            &self.dns_name,
            &self.ca_name,
            &self.ca_org,
            self.ca_validity,
            self.server_validity,
        )
    }

    /// The material that should be in use now. `None` if it is the existing one.
    fn renew(&self, existing: Option<&CertMaterial>) -> Result<Option<CertMaterial>, String> {
        let is_fresh = |pem: &str| !expires_before_lookahead(pem, Utc::now(), self.lookahead);
        let Some(existing) = existing.filter(|existing| is_fresh(&existing.ca_pem)) else {
            return self.generate().map(Some);
        };
        if is_fresh(&existing.cert_pem) && is_accepted(existing, &self.dns_name) {
            return Ok(None);
        }
        match rotate_server_material(&self.dns_name, existing, self.server_validity) {
            Ok(rotated) if is_accepted(&rotated, &self.dns_name) => Ok(Some(rotated)),
            _ => self.generate().map(Some),
        }
    }

    /// Returns whether the certificate was renewed. With `keep_previous`, Kubernetes still accepts the
    /// authority before the current one.
    async fn ensure(&self, keep_previous: bool) -> Result<bool, String> {
        let _working = self.working.lock().await;
        let secrets: Api<Secret> = Api::namespaced(self.client.clone(), &self.namespace);
        let secret = secrets.get_opt(&self.secret_name).await;
        let mut secret = secret.map_err(|e| explain(&e))?;
        let existing = secret.as_ref().and_then(material_from_secret);
        let Some(material) = self.renew(existing.as_ref())? else {
            let existing = existing.ok_or("no webhook certificate")?;
            self.announce(&existing, keep_previous).await?;
            return Ok(false);
        };
        // Kubernetes has to know the new authority before anybody uses a certificate of it.
        self.announce(&material, true).await?;
        let params = PostParams::default();
        let result = if let Some(secret) = secret.as_mut() {
            // Everything else about the secret stays, such as its type, which can't be changed.
            let data = secret.data.get_or_insert_with(BTreeMap::new);
            data.extend(material_data(&material));
            secrets.replace(&self.secret_name, &params, secret).await
        } else {
            let secret = Secret {
                metadata: ObjectMeta {
                    name: Some(self.secret_name.clone()),
                    namespace: Some(self.namespace.clone()),
                    ..Default::default()
                },
                data: Some(material_data(&material)),
                ..Default::default()
            };
            secrets.create(&params, &secret).await
        };
        result.map(|_| true).map_err(|e| explain(&e))
    }

    /// Tells Kubernetes which authority to accept.
    async fn announce(&self, material: &CertMaterial, keep_previous: bool) -> Result<(), String> {
        let api = webhook_config_api(&self.client);
        let name = &self.webhook_config_name;
        let config = api.get_opt(name).await.map_err(|e| explain(&e))?;
        let Some(mut config) = config else {
            return Ok(());
        };
        let Some(webhooks) = config.data["webhooks"].as_array_mut() else {
            return Ok(());
        };
        let base64 = base64::engine::general_purpose::STANDARD;
        let mut changed = false;
        for webhook in webhooks {
            let client_config = &mut webhook["clientConfig"];
            if is_for_another_service(client_config, &self.namespace, &self.service) {
                continue;
            }
            let current = client_config["caBundle"].as_str().unwrap_or_default();
            let current = String::from_utf8(base64.decode(current).unwrap_or_default());
            let current = current.unwrap_or_default();
            let bundle = ca_bundle(&current, &material.ca_pem, keep_previous);
            if bundle != current {
                client_config["caBundle"] = Value::String(base64.encode(bundle));
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        // The list is replaced as a whole. With the version, that fails if somebody else has
        // changed it in the meantime, and then this starts anew.
        let patch = Patch::Merge(json!({
            "metadata": {"resourceVersion": config.metadata.resource_version},
            "webhooks": config.data["webhooks"],
        }));
        let result = api.patch(name, &PatchParams::default(), &patch).await;
        result.map(|_| ()).map_err(|e| explain(&e))
    }
}

fn read_der_tlv(data: &[u8], offset: usize) -> Option<(u8, &[u8], usize)> {
    let tag = *data.get(offset)?;
    let first_len = *data.get(offset + 1)?;
    let (len, content_start) = if first_len & 0x80 == 0 {
        (first_len as usize, offset + 2)
    } else {
        let count = (first_len & 0x7f) as usize;
        if count == 0 || count > 4 {
            return None;
        }
        let mut len = 0usize;
        for idx in 0..count {
            len = (len << 8) | *data.get(offset + 2 + idx)? as usize;
        }
        (len, offset + 2 + count)
    };
    let end = content_start.checked_add(len)?;
    Some((tag, data.get(content_start..end)?, end))
}

fn parse_x509_time(bytes: &[u8]) -> Option<DateTime<Utc>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_suffix('Z')?;
    if text.len() == 12 {
        let yy: i32 = text[0..2].parse().ok()?;
        let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
        let rest = &text[2..];
        let naive =
            chrono::NaiveDateTime::parse_from_str(&format!("{year:04}{rest}"), "%Y%m%d%H%M%S")
                .ok()?;
        Some(naive.and_utc())
    } else if text.len() == 14 {
        let naive = chrono::NaiveDateTime::parse_from_str(text, "%Y%m%d%H%M%S").ok()?;
        Some(naive.and_utc())
    } else {
        None
    }
}

pub fn certificate_not_after(pem: &str) -> Option<DateTime<Utc>> {
    let cert = CertificateDer::pem_slice_iter(pem.as_bytes())
        .next()?
        .ok()?;
    let (tag, cert_content, _) = read_der_tlv(cert.as_ref(), 0)?;
    if tag != 0x30 {
        return None;
    }
    let (tbs_tag, tbs_content, _) = read_der_tlv(cert_content, 0)?;
    if tbs_tag != 0x30 {
        return None;
    }
    let mut offset = 0usize;
    let (first_tag, _, next) = read_der_tlv(tbs_content, offset)?;
    offset = next;
    if first_tag == 0xa0 {
        // Optional explicit version, then serialNumber.
        let (_, _, next) = read_der_tlv(tbs_content, offset)?;
        offset = next;
    }
    // signature and issuer; the next element is validity.
    for _ in 0..2 {
        let (_, _, next) = read_der_tlv(tbs_content, offset)?;
        offset = next;
    }
    let (validity_tag, validity_content, _) = read_der_tlv(tbs_content, offset)?;
    if validity_tag != 0x30 {
        return None;
    }
    let (_, _, after_not_before) = read_der_tlv(validity_content, 0)?;
    let (_, not_after, _) = read_der_tlv(validity_content, after_not_before)?;
    parse_x509_time(not_after)
}

fn material_from_secret(secret: &Secret) -> Option<CertMaterial> {
    let data = secret.data.as_ref()?;
    let text = |key: &str| String::from_utf8(data.get(key)?.0.clone()).ok();
    Some(CertMaterial {
        ca_pem: text(CA_CERT_KEY)?,
        ca_key_pem: text(CA_KEY_KEY)?,
        cert_pem: text(TLS_CERT_KEY)?,
        key_pem: text(TLS_KEY_KEY)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{MockKubernetes, Request, mock_kubernetes, sent_body};

    const HOUR: Duration = Duration::from_secs(3600);

    fn material(server_validity: Duration) -> CertMaterial {
        let dns_name = "slv-webhook-service.slv.svc";
        generate(
            dns_name,
            "slv-webhook-ca",
            "slv",
            1000 * HOUR,
            server_validity,
        )
        .unwrap()
    }

    /// A cluster with a certificate secret as the first versions have made it
    async fn cluster(material: &CertMaterial) -> (MockKubernetes, Rotation) {
        let secret = Secret {
            metadata: ObjectMeta {
                name: Some("slv-webhook-server-cert".to_string()),
                resource_version: Some("4".to_string()),
                labels: Some(BTreeMap::from([("keep".to_string(), "me".to_string())])),
                ..Default::default()
            },
            type_: Some("Opaque".to_string()),
            data: Some(material_data(material)),
            ..Default::default()
        };
        let secret = json!(secret).to_string();
        let base64 = base64::engine::general_purpose::STANDARD;
        let config = json!({
            "apiVersion": "admissionregistration.k8s.io/v1",
            "kind": "ValidatingWebhookConfiguration",
            "metadata": {"name": "slv-operator-validating-webhook", "resourceVersion": "8"},
            "webhooks": [
                {"name": "validate.slv.sh", "clientConfig": {
                    "service": {"name": "slv-webhook-service", "namespace": "slv"},
                    "caBundle": base64.encode(&material.ca_pem)
                }},
                {"name": "other.example.com", "clientConfig": {
                    "service": {"name": "other", "namespace": "slv"},
                    "caBundle": "b3RoZXI="
                }},
            ]
        })
        .to_string();
        let kubernetes = mock_kubernetes(move |request| {
            let answer = match request.method.as_str() {
                "PUT" => &request.body,
                _ if request.path.contains("/validatingwebhookconfigurations/") => &config,
                _ => &secret,
            };
            (200, answer.clone())
        })
        .await;
        let mut rotation = Rotation::from_env(&kubernetes.client, "slv");
        rotation.lookahead = 10 * HOUR;
        (kubernetes, rotation)
    }

    fn sent<'a>(requests: &'a [Request], method: &str) -> Option<&'a Request> {
        requests.iter().find(|request| request.method == method)
    }

    fn announced(request: &Request) -> String {
        let bundle = &sent_body(request)["webhooks"][0]["clientConfig"]["caBundle"];
        let base64 = base64::engine::general_purpose::STANDARD;
        String::from_utf8(base64.decode(bundle.as_str().unwrap()).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn a_valid_certificate_stays() {
        let existing = material(100 * HOUR);
        let (kubernetes, rotation) = cluster(&existing).await;
        assert_eq!(rotation.ensure(false).await, Ok(false));
        let requests = kubernetes.requests();
        assert!(requests.iter().all(|r| r.method == "GET"), "{requests:?}");
    }

    #[tokio::test]
    async fn an_old_certificate_is_renewed_in_place() {
        let existing = material(HOUR);
        let (kubernetes, rotation) = cluster(&existing).await;
        assert_eq!(rotation.ensure(false).await, Ok(true));
        let requests = kubernetes.requests();
        assert!(
            sent(&requests, "PATCH").is_none(),
            "nothing new to announce"
        );
        let secret = sent_body(sent(&requests, "PUT").unwrap());
        assert_eq!(secret["type"], "Opaque");
        assert_eq!(secret["metadata"]["labels"]["keep"], "me");
        assert_eq!(secret["metadata"]["resourceVersion"], "4");
        let renewed = material_from_secret(&serde_json::from_value(secret).unwrap()).unwrap();
        assert_eq!(renewed.ca_pem, existing.ca_pem);
        assert_eq!(renewed.ca_key_pem, existing.ca_key_pem);
        assert_ne!(renewed.cert_pem, existing.cert_pem);
        assert!(tls_server_config(&renewed.cert_pem, &renewed.key_pem, false).is_ok());
    }

    #[tokio::test]
    async fn a_new_authority_is_announced_before_it_is_used() {
        let existing = material(HOUR);
        let (kubernetes, mut rotation) = cluster(&existing).await;
        rotation.lookahead = 2000 * HOUR;
        assert_eq!(rotation.ensure(false).await, Ok(true));
        let requests = kubernetes.requests();
        let position = |method: &str| requests.iter().position(|r| r.method == method).unwrap();
        assert!(position("PATCH") < position("PUT"));
        let secret = sent_body(sent(&requests, "PUT").unwrap());
        let renewed = material_from_secret(&serde_json::from_value(secret).unwrap()).unwrap();
        assert_ne!(renewed.ca_pem, existing.ca_pem);
        let bundle = announced(sent(&requests, "PATCH").unwrap());
        assert!(bundle.contains(renewed.ca_pem.trim()));
        assert!(bundle.contains(existing.ca_pem.trim()));
        let patch = sent_body(sent(&requests, "PATCH").unwrap());
        assert_eq!(patch["metadata"], json!({"resourceVersion": "8"}));
        let other = &patch["webhooks"][1];
        assert_eq!(other["clientConfig"]["caBundle"], "b3RoZXI=");
    }

    #[tokio::test]
    async fn a_replica_does_not_wait_forever_for_the_leader() {
        let existing = material(HOUR);
        let (kubernetes, mut rotation) = cluster(&existing).await;
        rotation.lookahead = 2000 * HOUR;
        let (sender, certificate) = watch::channel(None);
        let patience = Duration::from_millis(20);
        let arrive = async {
            while sent(&kubernetes.requests(), "PUT").is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let config = tls_server_config(&existing.cert_pem, &existing.key_pem, false).unwrap();
            sender.send_replace(Some(Arc::new(config)));
        };
        tokio::join!(
            rotation.begin_without_leader(certificate.clone(), patience),
            arrive
        );
        // The leader still uses its own certificate.
        let bundle = announced(sent(&kubernetes.requests(), "PATCH").unwrap());
        assert!(bundle.contains(existing.ca_pem.trim()));

        // With a certificate, there is nothing to do.
        let before = kubernetes.requests().len();
        rotation.begin_without_leader(certificate, patience).await;
        assert_eq!(kubernetes.requests().len(), before);
    }

    #[test]
    fn only_a_webhook_for_another_service_is_left_alone() {
        let check = |config| is_for_another_service(&config, "slv", "slv-webhook-service");
        let service = |name: &str, namespace: &str| json!({"service": {"name": name, "namespace": namespace}});
        assert!(!check(service("slv-webhook-service", "slv")));
        assert!(!check(json!({"url": "https://slv.example.com/"})));
        assert!(!check(json!({})));
        assert!(check(service("other", "slv")));
        assert!(check(service("slv-webhook-service", "web")));
    }

    #[test]
    fn a_certificate_has_to_fit() {
        let good = material(100 * HOUR);
        let name = "slv-webhook-service.slv.svc";
        assert!(is_accepted(&good, name));
        assert!(!is_accepted(&good, "another-service.slv.svc"));
        let other = material(100 * HOUR);
        let other_key = CertMaterial {
            key_pem: other.key_pem.clone(),
            ..good.clone()
        };
        assert!(!is_accepted(&other_key, name));
        let other_authority = CertMaterial {
            ca_pem: other.ca_pem.clone(),
            ..good.clone()
        };
        assert!(!is_accepted(&other_authority, name));
    }

    #[tokio::test]
    async fn a_certificate_that_does_not_fit_is_replaced() {
        let existing = material(100 * HOUR);
        let (_, mut rotation) = cluster(&existing).await;
        assert!(rotation.renew(Some(&existing)).unwrap().is_none());

        rotation.dns_name = "another-service.slv.svc".to_string();
        let renewed = rotation.renew(Some(&existing)).unwrap().unwrap();
        assert!(is_accepted(&renewed, "another-service.slv.svc"));
        assert_eq!(renewed.ca_pem, existing.ca_pem, "the authority still fits");

        let mut broken = existing.clone();
        broken.ca_key_pem = material(HOUR).ca_key_pem;
        let renewed = rotation.renew(Some(&broken)).unwrap().unwrap();
        assert!(is_accepted(&renewed, "another-service.slv.svc"));
        assert_ne!(renewed.ca_pem, existing.ca_pem);
    }

    #[test]
    fn the_previous_authority_only_stays_while_it_is_needed() {
        let (old, new) = (material(HOUR).ca_pem, material(HOUR).ca_pem);
        let expired = generate("x", "slv-webhook-ca", "slv", Duration::ZERO, HOUR)
            .unwrap()
            .ca_pem;
        let current = format!("{expired}{old}");
        let both = ca_bundle(&current, &new, true);
        assert_eq!(both, format!("{}\n{}\n", new.trim(), old.trim()));
        assert_eq!(ca_bundle(&both, &new, true), both);
        let only_new = format!("{}\n", new.trim());
        assert_eq!(ca_bundle(&both, &new, false), only_new);
        assert_eq!(ca_bundle("", &new, true), only_new);
    }

    #[test]
    fn generates_pem_ca_and_server_cert() {
        let material = generate(
            "slv-webhook-service.slv.svc",
            "slv-webhook-ca",
            "slv",
            Duration::from_secs(3 * 365 * 24 * 3600),
            Duration::from_secs(365 * 24 * 3600),
        )
        .unwrap();
        assert!(material.ca_pem.contains("BEGIN CERTIFICATE"));
        assert!(material.ca_key_pem.contains("BEGIN RSA PRIVATE KEY"));
        assert!(material.cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(material.key_pem.contains("BEGIN RSA PRIVATE KEY"));
        let config = tls_server_config(&material.cert_pem, &material.key_pem, false).unwrap();
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
        let h2_config = tls_server_config(&material.cert_pem, &material.key_pem, true).unwrap();
        assert_eq!(
            h2_config.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }

    #[test]
    fn reads_the_end_of_a_certificate() {
        let expiry = certificate_not_after(&material(100 * HOUR).cert_pem).unwrap();
        let hours = (expiry - Utc::now()).as_seconds_f32() / 3600.0;
        assert!((99.9..100.1).contains(&hours), "{hours}");
        assert!(certificate_not_after("something else").is_none());
    }

    #[test]
    fn rotates_server_cert_without_changing_ca() {
        let material = generate(
            "slv-webhook-service.slv.svc",
            "slv-webhook-ca",
            "slv",
            Duration::from_secs(3 * 365 * 24 * 3600),
            Duration::from_secs(365 * 24 * 3600),
        )
        .unwrap();
        let rotated = rotate_server_material(
            "slv-webhook-service.slv.svc",
            &material,
            Duration::from_secs(365 * 24 * 3600),
        )
        .unwrap();
        assert_eq!(rotated.ca_pem, material.ca_pem);
        assert_eq!(rotated.ca_key_pem, material.ca_key_pem);
        assert_ne!(rotated.cert_pem, material.cert_pem);
        assert!(tls_server_config(&rotated.cert_pem, &rotated.key_pem, false).is_ok());
    }
}
