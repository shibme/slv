//! Kubernetes operator, job, admission webhook, and certificate rotation.
//!
//! Mirrors the Go controller/job behavior while using the pure-Rust `kube`
//! client. Operator reconciliation is watch-driven with a per-object
//! exponential retry queue; certificate rotation and leader election follow
//! the Go operator's flags and environment contract.

#![forbid(unsafe_code)]

mod certs;
mod leader;
mod webhook;

use futures::StreamExt;
use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as HttpBuilder;
use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, ListParams, Patch, PatchParams, PostParams};
use kube::runtime::WatchStreamExt;
use kube::runtime::watcher::{Config as WatcherConfig, watcher};
use serde_json::{Value, json};
use slv_core::config;
use slv_core::crypto::SecretKey;
use slv_core::session;
use slv_core::vaults::Vault;
use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::Instant;

const SLV_VERSION_ANNOTATION_KEY: &str = "slv.sh/version";

#[derive(Debug, Clone)]
struct OperatorConfig {
    metrics_bind_address: String,
    health_probe_bind_address: String,
    leader_elect: bool,
    metrics_secure: bool,
    enable_http2: bool,
}

impl Default for OperatorConfig {
    fn default() -> Self {
        Self {
            metrics_bind_address: ":8080".to_string(),
            health_probe_bind_address: ":8081".to_string(),
            leader_elect: false,
            metrics_secure: false,
            enable_http2: false,
        }
    }
}

fn parse_flag_value(args: &[String], index: &mut usize, inline: Option<&str>) -> String {
    if let Some(value) = inline {
        return value.to_string();
    }
    *index += 1;
    args.get(*index).cloned().unwrap_or_default()
}

fn parse_operator_config() -> OperatorConfig {
    let args: Vec<String> = std::env::args().skip(1).collect();
    parse_operator_args(&args)
}

fn parse_operator_args(args: &[String]) -> OperatorConfig {
    let mut config = OperatorConfig::default();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (arg.as_str(), None),
        };
        match name {
            "--metrics-bind-address" => {
                config.metrics_bind_address = parse_flag_value(args, &mut index, inline);
            }
            "--health-probe-bind-address" => {
                config.health_probe_bind_address = parse_flag_value(args, &mut index, inline);
            }
            "--leader-elect" => {
                config.leader_elect = inline != Some("false");
            }
            "--metrics-secure" => {
                config.metrics_secure = inline != Some("false");
            }
            "--enable-http2" => {
                config.enable_http2 = inline != Some("false");
            }
            // Accept zap/logging flags used by controller-runtime for compatibility.
            other
                if other.starts_with("--zap-")
                    && inline.is_none()
                    && args.get(index + 1).is_some_and(|v| !v.starts_with('-')) =>
            {
                index += 1;
            }
            _ => {}
        }
        index += 1;
    }
    config
}

fn env_or_default(env_key: &str, default_value: &str) -> String {
    match std::env::var(env_key) {
        Ok(value) if !value.is_empty() => value.to_lowercase(),
        _ => default_value.to_string(),
    }
}

fn env_bool(env_key: &str, default_value: bool) -> bool {
    match std::env::var(env_key) {
        Ok(value) if !value.is_empty() => value.parse::<bool>().unwrap_or(default_value),
        _ => default_value,
    }
}

fn env_duration(env_key: &str, default_value: Duration) -> Duration {
    match std::env::var(env_key) {
        Ok(value) if !value.is_empty() => {
            slv_core::profiles::parse_go_duration(&value.to_lowercase()).unwrap_or(default_value)
        }
        _ => default_value,
    }
}

fn slv_api_resource() -> ApiResource {
    ApiResource {
        group: "slv.sh".to_string(),
        version: "v1".to_string(),
        api_version: "slv.sh/v1".to_string(),
        kind: "SLV".to_string(),
        plural: "slvs".to_string(),
    }
}

fn split_bind_address(address: &str) -> String {
    if let Some(port) = address.strip_prefix(':') {
        format!("0.0.0.0:{port}")
    } else if address.is_empty() {
        "0.0.0.0:0".to_string()
    } else {
        address.to_string()
    }
}

#[derive(Default)]
struct OperatorMetrics {
    reconciles: AtomicU64,
    reconcile_errors: AtomicU64,
    retries: AtomicU64,
}

impl OperatorMetrics {
    fn render(&self) -> String {
        format!(
            "# HELP slv_operator_up Whether the SLV operator is running.\n\
             slv_operator_up 1\n\
             # HELP slv_reconciles_total Total SLV reconciliation attempts.\n\
             slv_reconciles_total {}\n\
             # HELP slv_reconcile_errors_total Total failed SLV reconciliation attempts.\n\
             slv_reconcile_errors_total {}\n\
             # HELP slv_reconcile_retries_total Total scheduled reconciliation retries.\n\
             slv_reconcile_retries_total {}\n",
            self.reconciles.load(Ordering::Relaxed),
            self.reconcile_errors.load(Ordering::Relaxed),
            self.retries.load(Ordering::Relaxed)
        )
    }
}

fn response_with_body(
    status: StatusCode,
    content_type: &'static str,
    body: String,
) -> Response<Full<Bytes>> {
    let len = body.len();
    Response::builder()
        .status(status)
        .header("content-type", content_type)
        .header("content-length", len.to_string())
        .body(Full::new(Bytes::from(body)))
        .expect("valid HTTP response")
}

fn health_response(path: &str, ready: bool) -> Response<Full<Bytes>> {
    match path {
        "/healthz" => response_with_body(
            StatusCode::OK,
            "text/plain; charset=utf-8",
            "ok".to_string(),
        ),
        "/readyz" if ready => response_with_body(
            StatusCode::OK,
            "text/plain; charset=utf-8",
            "ok".to_string(),
        ),
        "/readyz" => response_with_body(
            StatusCode::SERVICE_UNAVAILABLE,
            "text/plain; charset=utf-8",
            "not ready\n".to_string(),
        ),
        _ => response_with_body(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            "404 page not found\n".to_string(),
        ),
    }
}

fn metrics_response(path: &str, metrics: &OperatorMetrics) -> Response<Full<Bytes>> {
    match path {
        "/metrics" => response_with_body(
            StatusCode::OK,
            "text/plain; version=0.0.4; charset=utf-8",
            metrics.render(),
        ),
        _ => response_with_body(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            "404 page not found\n".to_string(),
        ),
    }
}

type HttpResponseFactory = Arc<dyn Fn(&str) -> Response<Full<Bytes>> + Send + Sync>;

async fn serve_http(listener: TcpListener, factory: HttpResponseFactory) -> Result<(), String> {
    loop {
        let (stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
        let factory = factory.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request: Request<Incoming>| {
                let response = factory(request.uri().path());
                async move { Ok::<_, Infallible>(response) }
            });
            if let Err(error) = HttpBuilder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                eprintln!("HTTP connection error: {error}");
            }
        });
    }
}

async fn serve_https(
    listener: TcpListener,
    tls_config: Arc<rustls::ServerConfig>,
    factory: HttpResponseFactory,
) -> Result<(), String> {
    let acceptor = tokio_rustls::TlsAcceptor::from(tls_config);
    loop {
        let (stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
        let acceptor = acceptor.clone();
        let factory = factory.clone();
        tokio::spawn(async move {
            let tls_stream = match acceptor.accept(stream).await {
                Ok(stream) => stream,
                Err(error) => {
                    eprintln!("HTTPS handshake error: {error}");
                    return;
                }
            };
            let service = service_fn(move |request: Request<Incoming>| {
                let response = factory(request.uri().path());
                async move { Ok::<_, Infallible>(response) }
            });
            if let Err(error) = HttpBuilder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(tls_stream), service)
                .await
            {
                eprintln!("HTTPS connection error: {error}");
            }
        });
    }
}

async fn bind_http_listener(address: &str) -> Result<TcpListener, String> {
    TcpListener::bind(split_bind_address(address))
        .await
        .map_err(|e| format!("failed to bind {address}: {e}"))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

fn slv_annotations_from_metadata(metadata: &ObjectMeta) -> BTreeMap<String, String> {
    metadata.annotations.clone().unwrap_or_default()
}

fn is_annotation_update_required(
    slv_annotations: &BTreeMap<String, String>,
    secret_annotations: &BTreeMap<String, String>,
) -> bool {
    if secret_annotations.len() != slv_annotations.len() + 1 {
        return true;
    }
    for (key, value) in slv_annotations {
        if secret_annotations.get(key) != Some(value) {
            return true;
        }
    }
    secret_annotations
        .get(SLV_VERSION_ANNOTATION_KEY)
        .map(String::as_str)
        != Some(config::VERSION)
}

fn vault_from_dynamic_object(object: &DynamicObject) -> Result<Vault, String> {
    let value: Value = serde_json::to_value(object).map_err(|e| e.to_string())?;
    Vault::from_value(&value).map_err(|e| e.to_string())
}

fn dynamic_object_status_error(object: &DynamicObject) -> String {
    object
        .data
        .get("status")
        .and_then(|status| status.get("error"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn dynamic_object_metadata(object: &DynamicObject) -> ObjectMeta {
    object.metadata.clone()
}

async fn patch_slv_status_error(
    client: &Client,
    namespace: &str,
    name: &str,
    error: Option<&str>,
) -> Result<(), String> {
    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &slv_api_resource());
    let patch_value = match error {
        Some(error) => json!({"status": {"error": error}}),
        None => json!({"status": {"error": null}}),
    };
    api.patch_status(name, &PatchParams::default(), &Patch::Merge(&patch_value))
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

async fn secret_to_values(secret: &Secret) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut values = BTreeMap::new();
    if let Some(data) = &secret.data {
        for (key, value) in data {
            values.insert(key.clone(), value.0.clone());
        }
    }
    Ok(values)
}

fn slv_owner_reference(
    object: &DynamicObject,
    metadata: &ObjectMeta,
) -> Result<OwnerReference, String> {
    let name = metadata
        .name
        .clone()
        .ok_or_else(|| "SLV resource name is missing".to_string())?;
    let uid = metadata
        .uid
        .clone()
        .ok_or_else(|| "SLV resource UID is missing".to_string())?;
    let type_meta = object.types.as_ref();
    let api_version = type_meta
        .map(|meta| meta.api_version.clone())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "slv.sh/v1".to_string());
    let kind = type_meta
        .map(|meta| meta.kind.clone())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "SLV".to_string());
    Ok(OwnerReference {
        api_version,
        kind,
        name,
        uid,
        controller: Some(true),
        block_owner_deletion: Some(true),
    })
}

fn ensure_slv_owner_reference(
    secret: &mut Secret,
    object: &DynamicObject,
    metadata: &ObjectMeta,
) -> Result<(), String> {
    let desired = slv_owner_reference(object, metadata)?;
    let references = secret
        .metadata
        .owner_references
        .get_or_insert_with(Vec::new);
    if let Some(controller) = references
        .iter()
        .find(|reference| reference.controller == Some(true))
    {
        if controller.api_version == desired.api_version
            && controller.kind == desired.kind
            && controller.name == desired.name
            && controller.uid == desired.uid
        {
            return Ok(());
        }
        return Err(format!(
            "secret {} is already controlled by {}/{} ({})",
            secret.metadata.name.clone().unwrap_or_default(),
            controller.kind,
            controller.name,
            controller.uid
        ));
    }
    references.retain(|reference| {
        !(reference.api_version == desired.api_version
            && reference.kind == desired.kind
            && reference.name == desired.name
            && reference.uid == desired.uid)
    });
    references.push(desired);
    Ok(())
}

async fn reconcile_one(
    client: &Client,
    object: &DynamicObject,
    owner_ref: bool,
) -> Result<(), String> {
    let secret_key = session::get_secret_key().map_err(|e| e.to_string())?;
    reconcile_one_with_key(client, object, owner_ref, &secret_key).await
}

async fn reconcile_one_with_key(
    client: &Client,
    object: &DynamicObject,
    owner_ref: bool,
    secret_key: &SecretKey,
) -> Result<(), String> {
    let metadata = dynamic_object_metadata(object);
    let name = metadata
        .name
        .clone()
        .ok_or_else(|| "SLV resource name is missing".to_string())?;
    let namespace = metadata
        .namespace
        .clone()
        .ok_or_else(|| "SLV resource namespace is missing".to_string())?;
    let mut vault = vault_from_dynamic_object(object)?;
    let values = {
        vault.unlock(secret_key).map_err(|e| e.to_string())?;
        vault.get_all_values().map_err(|e| e.to_string())?
    };
    let slv_annotations = slv_annotations_from_metadata(&metadata);
    let slv_type = object
        .data
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let secrets: Api<Secret> = Api::namespaced(client.clone(), &namespace);
    match secrets.get_opt(&name).await {
        Ok(None) => {
            let mut annotations = slv_annotations;
            annotations.insert(
                SLV_VERSION_ANNOTATION_KEY.to_string(),
                config::VERSION.to_string(),
            );
            let mut secret = Secret {
                metadata: ObjectMeta {
                    name: Some(name.clone()),
                    namespace: Some(namespace.clone()),
                    annotations: Some(annotations),
                    ..Default::default()
                },
                data: Some(
                    values
                        .into_iter()
                        .map(|(k, v)| (k, ByteString(v)))
                        .collect(),
                ),
                type_: if slv_type.is_empty() {
                    None
                } else {
                    Some(slv_type)
                },
                ..Default::default()
            };
            if owner_ref {
                ensure_slv_owner_reference(&mut secret, object, &metadata)?;
            }
            secrets
                .create(&PostParams::default(), &secret)
                .await
                .map_err(|e| e.to_string())?;
            if owner_ref {
                add_status_success(client, &namespace, &name, object).await?;
            }
            println!("Created secret: {name}");
        }
        Ok(Some(mut existing)) => {
            let mut update_required = false;
            let existing_values = secret_to_values(&existing).await?;
            if existing_values.len() != values.len() {
                update_required = true;
            } else {
                for (key, value) in &values {
                    if existing_values.get(key) != Some(value) {
                        update_required = true;
                        break;
                    }
                }
            }
            let existing_annotations = existing.metadata.annotations.clone().unwrap_or_default();
            if is_annotation_update_required(&slv_annotations, &existing_annotations) {
                let mut annotations = slv_annotations;
                annotations.insert(
                    SLV_VERSION_ANNOTATION_KEY.to_string(),
                    config::VERSION.to_string(),
                );
                existing.metadata.annotations = Some(annotations);
                update_required = true;
            }
            let existing_type = existing.type_.clone().unwrap_or_default();
            if existing_type != slv_type {
                existing.type_ = if slv_type.is_empty() {
                    None
                } else {
                    Some(slv_type)
                };
                update_required = true;
            }
            if update_required {
                if owner_ref {
                    ensure_slv_owner_reference(&mut existing, object, &metadata)?;
                }
                existing.data = Some(
                    values
                        .into_iter()
                        .map(|(k, v)| (k, ByteString(v)))
                        .collect(),
                );
                secrets
                    .replace(&name, &PostParams::default(), &existing)
                    .await
                    .map_err(|e| e.to_string())?;
                println!("Updated secret: {name}");
            } else {
                println!("No update required for secret: {name}");
            }
            if owner_ref {
                add_status_success(client, &namespace, &name, object).await?;
            }
        }
        Err(err) => return Err(err.to_string()),
    }
    Ok(())
}

async fn add_status_success(
    client: &Client,
    namespace: &str,
    name: &str,
    object: &DynamicObject,
) -> Result<(), String> {
    if !dynamic_object_status_error(object).is_empty() {
        patch_slv_status_error(client, namespace, name, None).await?;
    }
    Ok(())
}

/// Reconcile error handling matching Go's `returnError`: status errors are only
/// written when empty, and once present they suppress further requeues. A
/// successful status patch returns the original reconcile error for one retry.
async fn handle_reconcile_error(
    client: &Client,
    object: &DynamicObject,
    error: String,
) -> Result<(), String> {
    let metadata = dynamic_object_metadata(object);
    let (Some(name), Some(namespace)) = (metadata.name, metadata.namespace) else {
        eprintln!("reconcile failed for unnamed SLV: {error}");
        return Err(error);
    };
    if !dynamic_object_status_error(object).is_empty() {
        eprintln!("reconcile failed for {namespace}/{name}: {error}");
        return Ok(());
    }
    if let Err(status_error) = patch_slv_status_error(client, &namespace, &name, Some(&error)).await
    {
        eprintln!("failed to update status for {namespace}/{name}: {status_error}");
    }
    eprintln!("reconcile failed for {namespace}/{name}: {error}");
    Err(error)
}

fn secret_owner_slv(secret: &Secret) -> Option<(String, String)> {
    let owner = secret
        .metadata
        .owner_references
        .as_ref()?
        .iter()
        .find(|owner| owner.kind == "SLV")?;
    let namespace = secret.metadata.namespace.clone()?;
    Some((owner.name.clone(), namespace))
}

async fn get_slv(
    client: &Client,
    namespace: &str,
    name: &str,
) -> Result<Option<DynamicObject>, String> {
    let api = Api::<DynamicObject>::namespaced_with(client.clone(), namespace, &slv_api_resource());
    api.get_opt(name).await.map_err(|e| e.to_string())
}

async fn list_slvs(client: &Client) -> Result<Vec<DynamicObject>, String> {
    let api: Api<DynamicObject> = Api::all_with(client.clone(), &slv_api_resource());
    api.list(&ListParams::default())
        .await
        .map(|list| list.items)
        .map_err(|e| e.to_string())
}

pub fn run_job() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        println!("Starting SLV job...");
        println!("{}", version_info());
        session::get_secret_key().map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let client = Client::try_default().await?;
        let objects = list_slvs(&client).await.map_err(anyhow::Error::msg)?;
        let mut errors: Vec<String> = Vec::new();
        for object in objects {
            if let Err(err) = reconcile_one(&client, &object, false).await {
                let metadata = dynamic_object_metadata(&object);
                errors.push(format!(
                    "{}/{}: {err}",
                    metadata.namespace.unwrap_or_default(),
                    metadata.name.unwrap_or_default()
                ));
            }
        }
        if errors.len() == 1 {
            anyhow::bail!(errors[0].clone());
        } else if errors.len() > 1 {
            anyhow::bail!("multiple errors occurred: {errors:?}");
        }
        Ok(())
    })
}

fn version_info() -> String {
    format!(
        "SLV Version  : {}\nRelease      : {}\nGit Commit   : {}",
        config::VERSION,
        config::RELEASE_URL,
        config::FULL_COMMIT
    )
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct ObjectKey {
    namespace: String,
    name: String,
}

impl ObjectKey {
    fn from_object(object: &DynamicObject) -> Option<Self> {
        Some(Self {
            namespace: object.metadata.namespace.clone()?,
            name: object.metadata.name.clone()?,
        })
    }
}

struct ReconcileQueue {
    failures: HashMap<ObjectKey, u32>,
    due: HashMap<ObjectKey, Instant>,
    base_delay: Duration,
    max_delay: Duration,
}

impl ReconcileQueue {
    fn new() -> Self {
        Self {
            failures: HashMap::new(),
            due: HashMap::new(),
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(30),
        }
    }

    fn delay_for_attempt(attempt: u32, base: Duration, max: Duration) -> Duration {
        let shift = attempt.saturating_sub(1).min(20);
        let multiplier = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
        base.checked_mul(multiplier).unwrap_or(max).min(max)
    }

    fn schedule_retry(&mut self, key: ObjectKey) {
        let attempts = self.failures.entry(key.clone()).or_insert(0);
        *attempts = attempts.saturating_add(1);
        let delay = Self::delay_for_attempt(*attempts, self.base_delay, self.max_delay);
        self.due.insert(key, Instant::now() + delay);
    }

    fn pop_due(&mut self, now: Instant) -> Option<ObjectKey> {
        let key = self
            .due
            .iter()
            .filter(|(_, due)| **due <= now)
            .min_by_key(|(_, due)| **due)
            .map(|(key, _)| key.clone())?;
        self.due.remove(&key);
        Some(key)
    }

    fn clear_key(&mut self, key: &ObjectKey) {
        self.failures.remove(key);
        self.due.remove(key);
    }

    fn clear_all(&mut self) {
        self.failures.clear();
        self.due.clear();
    }
}

#[derive(Clone)]
struct CertRotationSettings {
    client: Client,
    namespace: String,
    secret_name: String,
    vwh_name: String,
    dns_name: String,
    ca_name: String,
    ca_org: String,
    ca_validity: Duration,
    server_validity: Duration,
    lookahead: Duration,
    cert_dir: String,
    check_frequency: Duration,
}

impl CertRotationSettings {
    async fn ensure(&self) -> Result<(), String> {
        certs::ensure_cert_secret(
            &self.client,
            &self.namespace,
            &self.secret_name,
            &self.vwh_name,
            &self.dns_name,
            &self.ca_name,
            &self.ca_org,
            self.ca_validity,
            self.server_validity,
            self.lookahead,
            &self.cert_dir,
        )
        .await
        .map(|_| ())
    }
}

async fn reconcile_and_handle(
    client: &Client,
    object: &DynamicObject,
    owner_ref: bool,
    queue: &mut ReconcileQueue,
    metrics: &OperatorMetrics,
) {
    let Some(key) = ObjectKey::from_object(object) else {
        eprintln!("SLV object is missing namespace or name");
        return;
    };
    metrics.reconciles.fetch_add(1, Ordering::Relaxed);
    match reconcile_one(client, object, owner_ref).await {
        Ok(()) => queue.clear_key(&key),
        Err(error) => {
            metrics.reconcile_errors.fetch_add(1, Ordering::Relaxed);
            match handle_reconcile_error(client, object, error).await {
                Ok(()) => queue.clear_key(&key),
                Err(error) => {
                    eprintln!(
                        "scheduling retry for SLV {}/{}: {error}",
                        key.namespace, key.name
                    );
                    metrics.retries.fetch_add(1, Ordering::Relaxed);
                    queue.schedule_retry(key);
                }
            }
        }
    }
}

pub fn run_operator() -> anyhow::Result<()> {
    let flags = parse_operator_config();
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        println!("initializing SLV operator...");
        println!("{}", version_info());
        session::get_secret_key().map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let disable_webhook = env_bool("SLV_DISABLE_WEBHOOKS", false);
        let disable_cert_rotation = env_bool("SLV_DISABLE_CERT_ROTATION", false);
        let cert_service_name = env_or_default("SLV_WEBHOOK_SERVICE_NAME", "slv-webhook-service");
        let vwh_name = env_or_default("SLV_WEBHOOK_VWH_NAME", "slv-operator-validating-webhook");
        let secret_name = env_or_default("SLV_WEBHOOK_SECRET_NAME", "slv-webhook-server-cert");
        let ca_name = env_or_default("SLV_WEBHOOK_CA_NAME", "slv-webhook-ca");
        let ca_org = env_or_default("SLV_WEBHOOK_CA_ORG", "slv");
        let cert_dir = env_or_default(
            "SLV_WEBHOOK_CERT_DIR",
            "/tmp/k8s-webhook-server/serving-certs",
        );
        let namespace = session::get_k8s_namespace();
        let ca_cert_duration = env_duration(
            "SLV_CA_CERT_DURATION",
            Duration::from_secs(3 * 365 * 24 * 3600),
        );
        let server_cert_duration = env_duration(
            "SLV_SERVER_CERT_DURATION",
            Duration::from_secs(365 * 24 * 3600),
        );
        let rotation_check_frequency = env_duration(
            "SLV_ROTATION_CHECK_FREQUENCY",
            Duration::from_secs(24 * 3600),
        );
        let lookahead_interval =
            env_duration("SLV_LOOKAHEAD_INTERVAL", Duration::from_secs(7 * 24 * 3600));
        let dns_name = format!("{cert_service_name}.{namespace}.svc");
        let client = Client::try_default().await?;

        let metrics = Arc::new(OperatorMetrics::default());
        let ready = Arc::new(AtomicBool::new(disable_webhook));
        let (fatal_tx, mut fatal_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let mut tasks: Vec<JoinHandle<()>> = Vec::new();

        if flags.health_probe_bind_address != "0" {
            let listener = bind_http_listener(&flags.health_probe_bind_address)
                .await
                .map_err(anyhow::Error::msg)?;
            let ready_health = ready.clone();
            let factory: HttpResponseFactory = Arc::new(move |path| {
                health_response(path, ready_health.load(Ordering::SeqCst))
            });
            let tx = fatal_tx.clone();
            tasks.push(tokio::spawn(async move {
                if let Err(error) = serve_http(listener, factory).await {
                    let _ = tx.send(format!("health probe server failed: {error}"));
                }
            }));
        }

        if flags.metrics_bind_address != "0" {
            let listener = bind_http_listener(&flags.metrics_bind_address)
                .await
                .map_err(anyhow::Error::msg)?;
            let metrics_local = metrics.clone();
            let factory: HttpResponseFactory =
                Arc::new(move |path| metrics_response(path, &metrics_local));
            let tx = fatal_tx.clone();
            if flags.metrics_secure {
                let material = certs::generate(
                    "localhost",
                    "slv-metrics",
                    "slv",
                    Duration::from_secs(365 * 24 * 3600),
                    Duration::from_secs(365 * 24 * 3600),
                )
                .map_err(anyhow::Error::msg)?;
                let tls_config = Arc::new(
                    certs::tls_server_config(
                        &material.cert_pem,
                        &material.key_pem,
                        flags.enable_http2,
                    )
                    .map_err(anyhow::Error::msg)?,
                );
                tasks.push(tokio::spawn(async move {
                    if let Err(error) = serve_https(listener, tls_config, factory).await {
                        let _ = tx.send(format!("metrics server failed: {error}"));
                    }
                }));
            } else {
                tasks.push(tokio::spawn(async move {
                    if let Err(error) = serve_http(listener, factory).await {
                        let _ = tx.send(format!("metrics server failed: {error}"));
                    }
                }));
            }
        }

        if !disable_webhook {
            ready.store(false, Ordering::SeqCst);
            let listener = webhook::bind_listener().map_err(anyhow::Error::msg)?;
            let webhook_cert_dir = cert_dir.clone();
            let webhook_ready = ready.clone();
            let tx = fatal_tx.clone();
            tasks.push(tokio::spawn(async move {
                if let Err(error) = webhook::serve_webhook(
                    listener,
                    &webhook_cert_dir,
                    flags.enable_http2,
                    webhook_ready,
                )
                .await
                {
                    let _ = tx.send(format!("webhook server failed: {error}"));
                }
            }));
        } else {
            ready.store(true, Ordering::SeqCst);
        }

        let cert_rotation = (!disable_cert_rotation).then(|| CertRotationSettings {
            client: client.clone(),
            namespace: namespace.clone(),
            secret_name,
            vwh_name,
            dns_name,
            ca_name,
            ca_org,
            ca_validity: ca_cert_duration,
            server_validity: server_cert_duration,
            lookahead: lookahead_interval,
            cert_dir,
            check_frequency: rotation_check_frequency,
        });
        let mut cert_rotation_initialized = false;
        let mut next_cert_rotation: Option<Instant> = None;
        if let Some(settings) = &cert_rotation
            && !flags.leader_elect
        {
            println!("setting up cert rotation");
            settings.ensure().await.map_err(anyhow::Error::msg)?;
            cert_rotation_initialized = true;
            next_cert_rotation = Some(Instant::now() + settings.check_frequency);
        }

        let mut leader_elector = flags
            .leader_elect
            .then(|| leader::LeaderElector::new(&namespace, leader::LEADER_ELECTION_ID));
        let slv_api = Api::<DynamicObject>::all_with(client.clone(), &slv_api_resource());
        let secret_api: Api<Secret> = Api::all(client.clone());
        let mut slv_stream = watcher(slv_api, WatcherConfig::default())
            .default_backoff()
            .boxed();
        let mut secret_stream = watcher(secret_api, WatcherConfig::default())
            .default_backoff()
            .boxed();
        let mut queue = ReconcileQueue::new();
        let mut is_leader = !flags.leader_elect;
        let mut needs_relist = false;
        println!("starting manager");
        let mut control_interval = tokio::time::interval(Duration::from_secs(1));
        control_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut retry_interval = tokio::time::interval(Duration::from_millis(100));
        retry_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                Some(error) = fatal_rx.recv() => {
                    for task in &tasks {
                        task.abort();
                    }
                    return Err(anyhow::anyhow!(error));
                }
                _ = control_interval.tick() => {
                    if let Some(elector) = leader_elector.as_mut() {
                        let now_leader = elector.renew_or_acquire(&client).await;
                        if now_leader && !is_leader {
                            is_leader = true;
                            needs_relist = true;
                            queue.clear_all();
                            println!("acquired leadership");
                        } else if !now_leader && is_leader {
                            is_leader = false;
                            needs_relist = false;
                            queue.clear_all();
                            cert_rotation_initialized = false;
                            next_cert_rotation = None;
                            println!("lost leadership");
                        }
                    }
                    if is_leader && let Some(settings) = &cert_rotation {
                        if !cert_rotation_initialized {
                            match settings.ensure().await {
                                Ok(()) => {
                                    cert_rotation_initialized = true;
                                    next_cert_rotation = Some(Instant::now() + settings.check_frequency);
                                }
                                Err(error) => eprintln!("certificate rotation failed: {error}"),
                            }
                        } else if next_cert_rotation.is_some_and(|deadline| Instant::now() >= deadline) {
                            match settings.ensure().await {
                                Ok(()) => {
                                    next_cert_rotation = Some(Instant::now() + settings.check_frequency);
                                }
                                Err(error) => {
                                    eprintln!("certificate rotation failed: {error}");
                                    next_cert_rotation = Some(Instant::now() + Duration::from_secs(5));
                                }
                            }
                        }
                    }
                    if is_leader && needs_relist {
                        match list_slvs(&client).await {
                            Ok(objects) => {
                                needs_relist = false;
                                for object in objects {
                                    if let Some(key) = ObjectKey::from_object(&object) {
                                        queue.clear_key(&key);
                                    }
                                    reconcile_and_handle(&client, &object, true, &mut queue, &metrics).await;
                                }
                            }
                            Err(error) => {
                                eprintln!("failed to re-list SLVs after leadership change: {error}");
                            }
                        }
                    }
                }
                _ = retry_interval.tick() => {
                    if !is_leader {
                        continue;
                    }
                    let now = Instant::now();
                    let mut due = Vec::new();
                    while let Some(key) = queue.pop_due(now) {
                        due.push(key);
                    }
                    for key in due {
                        match get_slv(&client, &key.namespace, &key.name).await {
                            Ok(Some(object)) => {
                                reconcile_and_handle(&client, &object, true, &mut queue, &metrics).await;
                            }
                            Ok(None) => queue.clear_key(&key),
                            Err(error) => {
                                eprintln!(
                                    "failed to fetch SLV {}/{} for retry: {error}",
                                    key.namespace, key.name
                                );
                                metrics.retries.fetch_add(1, Ordering::Relaxed);
                                queue.schedule_retry(key);
                            }
                        }
                    }
                }
                event = slv_stream.next() => {
                    match event {
                        Some(Ok(kube::runtime::watcher::Event::Apply(object)))
                        | Some(Ok(kube::runtime::watcher::Event::InitApply(object))) => {
                            if !is_leader {
                                continue;
                            }
                            if let Some(key) = ObjectKey::from_object(&object) {
                                queue.clear_key(&key);
                            }
                            reconcile_and_handle(&client, &object, true, &mut queue, &metrics).await;
                        }
                        Some(Ok(kube::runtime::watcher::Event::Delete(object))) => {
                            if let Some(key) = ObjectKey::from_object(&object) {
                                queue.clear_key(&key);
                            }
                        }
                        Some(Ok(_)) => {}
                        Some(Err(error)) => eprintln!("SLV watch error: {error}"),
                        None => {
                            for task in &tasks {
                                task.abort();
                            }
                            return Err(anyhow::anyhow!("SLV watcher terminated unexpectedly"));
                        }
                    }
                }
                event = secret_stream.next() => {
                    match event {
                        Some(Ok(kube::runtime::watcher::Event::Apply(secret)))
                        | Some(Ok(kube::runtime::watcher::Event::InitApply(secret)))
                        | Some(Ok(kube::runtime::watcher::Event::Delete(secret))) => {
                            if !is_leader {
                                continue;
                            }
                            let Some((name, secret_namespace)) = secret_owner_slv(&secret) else {
                                continue;
                            };
                            let key = ObjectKey {
                                namespace: secret_namespace.clone(),
                                name: name.clone(),
                            };
                            queue.clear_key(&key);
                            match get_slv(&client, &secret_namespace, &name).await {
                                Ok(Some(object)) => {
                                    reconcile_and_handle(&client, &object, true, &mut queue, &metrics).await;
                                }
                                Ok(None) => queue.clear_key(&key),
                                Err(error) => {
                                    eprintln!(
                                        "failed to fetch SLV {}/{} for owned secret: {error}",
                                        secret_namespace, name
                                    );
                                    metrics.retries.fetch_add(1, Ordering::Relaxed);
                                    queue.schedule_retry(key);
                                }
                            }
                        }
                        Some(Ok(_)) => {}
                        Some(Err(error)) => eprintln!("secret watch error: {error}"),
                        None => {
                            for task in &tasks {
                                task.abort();
                            }
                            return Err(anyhow::anyhow!("secret watcher terminated unexpectedly"));
                        }
                    }
                }
                _ = shutdown_signal() => {
                    println!("shutting down operator");
                    for task in &tasks {
                        task.abort();
                    }
                    break;
                }
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_update_requirement_matches_go_rules() {
        let mut slv = BTreeMap::new();
        slv.insert("a".to_string(), "b".to_string());
        let mut secret = slv.clone();
        secret.insert(
            SLV_VERSION_ANNOTATION_KEY.to_string(),
            config::VERSION.to_string(),
        );
        assert!(!is_annotation_update_required(&slv, &secret));
        let mut wrong_version = secret.clone();
        wrong_version.insert(SLV_VERSION_ANNOTATION_KEY.to_string(), "v0.0.1".to_string());
        assert!(is_annotation_update_required(&slv, &wrong_version));
        let mut extra = secret.clone();
        extra.insert("extra".to_string(), "x".to_string());
        assert!(is_annotation_update_required(&slv, &extra));
    }

    #[test]
    fn dynamic_object_uses_metadata_annotations() {
        let object: DynamicObject = serde_json::from_value(json!({
            "apiVersion": "slv.sh/v1",
            "kind": "SLV",
            "metadata": {
                "name": "pets",
                "namespace": "default",
                "uid": "uid-pets",
                "annotations": {"a": "b"}
            },
            "spec": {}
        }))
        .unwrap();
        let metadata = dynamic_object_metadata(&object);
        assert_eq!(metadata.name.as_deref(), Some("pets"));
        assert_eq!(metadata.namespace.as_deref(), Some("default"));
        assert_eq!(
            slv_annotations_from_metadata(&metadata)
                .get("a")
                .map(String::as_str),
            Some("b")
        );
    }

    #[test]
    fn flag_parsing_and_env_helpers() {
        let config = OperatorConfig::default();
        assert_eq!(config.metrics_bind_address, ":8080");
        assert_eq!(split_bind_address(":8081"), "0.0.0.0:8081");
        assert_eq!(env_or_default("SLV_TEST_UNSET_ENV", "Default"), "Default");
        let _ = env_bool("SLV_TEST_UNSET_ENV", true);
        let args = vec![
            "--metrics-bind-address".to_string(),
            "0".to_string(),
            "--health-probe-bind-address=:9090".to_string(),
            "--leader-elect=true".to_string(),
            "--metrics-secure".to_string(),
            "--enable-http2".to_string(),
            "--zap-log-level".to_string(),
            "info".to_string(),
        ];
        let parsed = parse_operator_args(&args);
        assert_eq!(parsed.metrics_bind_address, "0");
        assert_eq!(parsed.health_probe_bind_address, ":9090");
        assert!(parsed.leader_elect);
        assert!(parsed.metrics_secure);
        assert!(parsed.enable_http2);
    }

    #[test]
    fn parses_go_vault_fixture_as_slv_crd() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/parity/fixtures/corpus/vaults/ecc.slv.yaml");
        let value = slv_core::commons::read_yaml_value(&fixture).unwrap();
        let vault = Vault::from_value(&value).unwrap();
        assert_eq!(vault.name(), "ecc-vault");
        assert_eq!(vault.spec.config.wrapped_keys.len(), 2);
    }

    #[test]
    fn crd_and_sample_manifests_parse() {
        let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../k8s/samples/slv_v1_slv.yaml");
        let sample_value = slv_core::commons::read_yaml_value(&sample).unwrap();
        assert_eq!(sample_value["apiVersion"], "slv.sh/v1");
        assert_eq!(sample_value["kind"], "SLV");
        assert!(sample_value.get("spec").is_some());
        let vault = Vault::from_value(&sample_value);
        assert!(
            vault.is_ok(),
            "sample CR should parse as vault: {:?}",
            vault.err()
        );
        let crd =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../k8s/crd/slv.sh_slvs.yaml");
        let crd_value = slv_core::commons::read_yaml_value(&crd).unwrap();
        assert_eq!(crd_value["kind"], "CustomResourceDefinition");
        assert_eq!(crd_value["spec"]["names"]["kind"], "SLV");
    }

    #[test]
    fn extracts_slv_owner_reference_from_secret() {
        let mut secret = Secret::default();
        secret.metadata.namespace = Some("ns".to_string());
        secret.metadata.owner_references = Some(vec![OwnerReference {
            api_version: "slv.sh/v1".to_string(),
            kind: "SLV".to_string(),
            name: "pets".to_string(),
            uid: "uid-1".to_string(),
            controller: Some(true),
            block_owner_deletion: Some(true),
        }]);
        assert_eq!(
            secret_owner_slv(&secret),
            Some(("pets".to_string(), "ns".to_string()))
        );
        let empty = Secret::default();
        assert_eq!(secret_owner_slv(&empty), None);
    }

    #[test]
    fn owner_reference_controller_logic_preserves_non_controllers_and_rejects_other_controllers() {
        let (object, _) = fixture_slv_and_key();
        let metadata = dynamic_object_metadata(&object);

        let mut secret = Secret::default();
        secret.metadata.name = Some("pets".to_string());
        secret.metadata.owner_references = Some(vec![OwnerReference {
            api_version: "v1".to_string(),
            kind: "ConfigMap".to_string(),
            name: "other".to_string(),
            uid: "other-uid".to_string(),
            controller: Some(false),
            block_owner_deletion: None,
        }]);
        ensure_slv_owner_reference(&mut secret, &object, &metadata).unwrap();
        let refs = secret.metadata.owner_references.as_ref().unwrap();
        assert_eq!(refs.len(), 2);
        let controller = refs.iter().find(|r| r.controller == Some(true)).unwrap();
        assert_eq!(controller.kind, "SLV");
        assert_eq!(controller.uid, "uid-ecc");
        // Idempotent.
        ensure_slv_owner_reference(&mut secret, &object, &metadata).unwrap();
        assert_eq!(secret.metadata.owner_references.as_ref().unwrap().len(), 2);

        let mut conflicting = Secret::default();
        conflicting.metadata.owner_references = Some(vec![OwnerReference {
            api_version: "slv.sh/v1".to_string(),
            kind: "SLV".to_string(),
            name: "other-slv".to_string(),
            uid: "other-uid".to_string(),
            controller: Some(true),
            block_owner_deletion: Some(true),
        }]);
        let error = ensure_slv_owner_reference(&mut conflicting, &object, &metadata).unwrap_err();
        assert!(error.contains("already controlled"));
    }

    #[test]
    fn retry_queue_applies_exponential_backoff_and_dedupes() {
        assert_eq!(
            ReconcileQueue::delay_for_attempt(
                1,
                Duration::from_millis(100),
                Duration::from_secs(30)
            ),
            Duration::from_millis(100)
        );
        assert_eq!(
            ReconcileQueue::delay_for_attempt(
                3,
                Duration::from_millis(100),
                Duration::from_secs(30)
            ),
            Duration::from_millis(400)
        );
        assert_eq!(
            ReconcileQueue::delay_for_attempt(
                20,
                Duration::from_millis(100),
                Duration::from_secs(30)
            ),
            Duration::from_secs(30)
        );

        let mut queue = ReconcileQueue::new();
        let key = ObjectKey {
            namespace: "default".to_string(),
            name: "pets".to_string(),
        };
        queue.schedule_retry(key.clone());
        assert!(queue.pop_due(Instant::now()).is_none());
        queue.schedule_retry(key.clone());
        assert_eq!(queue.failures.get(&key), Some(&2));
        assert!(
            queue
                .pop_due(Instant::now() + Duration::from_secs(5))
                .is_some()
        );
        assert!(queue.due.is_empty());
        // Failure count is retained for the next failed retry and cleared on success.
        queue.schedule_retry(key.clone());
        assert_eq!(queue.failures.get(&key), Some(&3));
        queue.clear_key(&key);
        assert!(!queue.failures.contains_key(&key));
        assert!(queue.due.is_empty());
    }

    #[test]
    fn health_and_metrics_http_responses() {
        let health = health_response("/healthz", false);
        assert_eq!(health.status(), StatusCode::OK);
        let ready = health_response("/readyz", false);
        assert_eq!(ready.status(), StatusCode::SERVICE_UNAVAILABLE);
        let ready = health_response("/readyz", true);
        assert_eq!(ready.status(), StatusCode::OK);
        let missing = health_response("/nope", true);
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let metrics = OperatorMetrics::default();
        metrics.reconciles.store(2, Ordering::Relaxed);
        let response = metrics_response("/metrics", &metrics);
        assert_eq!(response.status(), StatusCode::OK);
        let missing = metrics_response("/", &metrics);
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let rendered = metrics.render();
        assert!(rendered.contains("slv_operator_up 1"));
        assert!(rendered.contains("slv_reconciles_total 2"));
    }

    type MockResponder = Box<dyn Fn(&str) -> (u16, String, String) + Send + Sync + 'static>;

    async fn start_mock_http(
        responder: MockResponder,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let requests_clone = requests.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buffer = Vec::new();
                let mut temp = [0u8; 4096];
                let header_end = loop {
                    let Ok(n) = socket.read(&mut temp).await else {
                        break 0;
                    };
                    if n == 0 {
                        break 0;
                    }
                    buffer.extend_from_slice(&temp[..n]);
                    if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                if header_end == 0 {
                    continue;
                }
                let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                while buffer.len() < header_end + content_length {
                    let Ok(n) = socket.read(&mut temp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&temp[..n]);
                }
                let request = String::from_utf8_lossy(&buffer).into_owned();
                requests_clone.lock().unwrap().push(request.clone());
                let (status, reason, body) = responder(&request);
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (format!("http://{addr}"), requests)
    }

    async fn test_kube_client(server: &str) -> Client {
        let kubeconfig: kube::config::Kubeconfig = serde_json::from_value(json!({
            "current-context": "ctx",
            "clusters": [{"name": "c", "cluster": {"server": server}}],
            "contexts": [{"name": "ctx", "context": {"cluster": "c", "user": "u"}}],
            "users": [{"name": "u", "user": {}}]
        }))
        .unwrap();
        let config = kube::Config::from_custom_kubeconfig(kubeconfig, &Default::default())
            .await
            .unwrap();
        Client::try_from(config).unwrap()
    }

    fn fixture_slv_and_key() -> (DynamicObject, SecretKey) {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/parity/fixtures/corpus");
        let value = slv_core::commons::read_yaml_value(base.join("vaults/ecc.slv.yaml")).unwrap();
        let mut object: DynamicObject = serde_json::from_value(value).unwrap();
        object.metadata.name = Some("ecc-vault".to_string());
        object.metadata.namespace = Some("default".to_string());
        object.metadata.uid = Some("uid-ecc".to_string());
        let keys: Value =
            serde_json::from_str(&std::fs::read_to_string(base.join("keys/keys.json")).unwrap())
                .unwrap();
        let sk = SecretKey::from_string(
            keys["keys"]
                .as_array()
                .unwrap()
                .iter()
                .find(|k| k["name"] == "env-ecc")
                .unwrap()["secret_key"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        (object, sk)
    }

    fn request_path_of(request: &str) -> &str {
        request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("")
    }

    #[tokio::test]
    async fn operator_reconcile_create_update_noop_with_mock_api() {
        let (object, key) = fixture_slv_and_key();
        let mut vault = Vault::from_value(&serde_json::to_value(&object).unwrap()).unwrap();
        vault.unlock(&key).unwrap();
        let values = vault.get_all_values().unwrap();
        let expected_data: serde_json::Map<String, Value> = values
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    Value::String(base64::Engine::encode(
                        &base64::engine::general_purpose::STANDARD,
                        v,
                    )),
                )
            })
            .collect();
        let expected_annotations = serde_json::json!({
            "slv.sh/version": config::VERSION
        });

        // Create path: GET returns 404, POST captures the created Secret.
        let state = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let state_clone = state.clone();
        let (server, requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if req.starts_with("GET ") && path.contains("/secrets/ecc-vault") {
                (
                    404,
                    "Not Found".to_string(),
                    json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404}).to_string(),
                )
            } else if req.starts_with("POST ") && path.trim_end_matches('?').ends_with("/secrets") {
                let mut count = state_clone.lock().unwrap();
                *count += 1;
                (
                    201,
                    "Created".to_string(),
                    json!({"apiVersion":"v1","kind":"Secret","metadata":{"name":"ecc-vault","namespace":"default"}}).to_string(),
                )
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        if let Err(err) = reconcile_one_with_key(&client, &object, true, &key).await {
            panic!(
                "reconcile failed: {err}; requests={:?}",
                requests.lock().unwrap()
            );
        }
        let recorded = requests.lock().unwrap().clone();
        assert!(recorded[0].starts_with("GET /api/v1/namespaces/default/secrets/ecc-vault"));
        assert!(recorded[1].starts_with("POST /api/v1/namespaces/default/secrets"));
        assert!(recorded[1].contains("\"kind\":\"SLV\""));
        assert!(recorded[1].contains("\"uid\":\"uid-ecc\""));
        assert!(recorded[1].contains("\"slv.sh/version\":\""));

        // Update path: GET returns stale Secret, PUT captures the replacement.
        let stale_secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {"name": "ecc-vault", "namespace": "default", "resourceVersion": "7"},
            "data": {"api_key": "b2xk"}
        });
        let (server, requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if req.starts_with("GET ") && path.contains("/secrets/ecc-vault") {
                (200, "OK".to_string(), stale_secret.to_string())
            } else if req.starts_with("PUT ") && path.contains("/secrets/ecc-vault") {
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("{}").to_string();
                (200, "OK".to_string(), body)
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        reconcile_one_with_key(&client, &object, true, &key)
            .await
            .unwrap();
        let recorded = requests.lock().unwrap().clone();
        assert_eq!(recorded.len(), 2);
        assert!(recorded[1].starts_with("PUT /api/v1/namespaces/default/secrets/ecc-vault"));
        assert!(recorded[1].contains("\"resourceVersion\":\"7\""));

        // No-op path: GET returns matching Secret -> no writes.
        let mut object_without_annotations = object.clone();
        object_without_annotations.metadata.annotations = None;
        let existing_secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "ecc-vault",
                "namespace": "default",
                "resourceVersion": "8",
                "annotations": expected_annotations
            },
            "data": expected_data
        });
        let existing_secret_for_get = existing_secret.clone();
        let (server, requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if req.starts_with("GET ") && path.contains("/secrets/ecc-vault") {
                (200, "OK".to_string(), existing_secret_for_get.to_string())
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        reconcile_one_with_key(&client, &object_without_annotations, true, &key)
            .await
            .unwrap();
        assert_eq!(requests.lock().unwrap().len(), 1);

        // Update path with matching data but mismatched annotations exercises
        // controller owner-ref insertion while preserving non-controller refs.
        let (server, requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if req.starts_with("GET ") && path.contains("/secrets/ecc-vault") {
                let mut secret = existing_secret.clone();
                secret["metadata"]["ownerReferences"] = json!([{
                    "apiVersion": "v1",
                    "kind": "ConfigMap",
                    "name": "other",
                    "uid": "other-uid",
                    "controller": false
                }]);
                secret["metadata"]["annotations"] = json!({});
                (200, "OK".to_string(), secret.to_string())
            } else if req.starts_with("PUT ") && path.contains("/secrets/ecc-vault") {
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("{}").to_string();
                (200, "OK".to_string(), body)
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        reconcile_one_with_key(&client, &object_without_annotations, true, &key)
            .await
            .unwrap();
        let recorded = requests.lock().unwrap().clone();
        let put = recorded.iter().find(|r| r.starts_with("PUT ")).unwrap();
        assert!(put.contains("\"kind\":\"SLV\""));
        assert!(put.contains("\"uid\":\"uid-ecc\""));
        assert!(put.contains("\"name\":\"other\""));

        // Job path (owner_ref=false) must not attach SLV ownerReferences.
        let (server, requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if req.starts_with("GET ") && path.contains("/secrets/ecc-vault") {
                (
                    404,
                    "Not Found".to_string(),
                    json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404}).to_string(),
                )
            } else if req.starts_with("POST ") && path.trim_end_matches('?').ends_with("/secrets") {
                (
                    201,
                    "Created".to_string(),
                    json!({"apiVersion":"v1","kind":"Secret","metadata":{"name":"ecc-vault","namespace":"default"}}).to_string(),
                )
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        reconcile_one_with_key(&client, &object, false, &key)
            .await
            .unwrap();
        let recorded = requests.lock().unwrap().clone();
        assert!(!recorded[1].contains("ownerReferences"));
    }

    #[tokio::test]
    async fn leader_elector_creates_and_renews_lease_with_patch() {
        let lease_created = std::sync::Arc::new(std::sync::Mutex::new(false));
        let lease_created_clone = lease_created.clone();
        let (server, requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if path.contains("/leases/736c7673.slv.sh")
                || (req.starts_with("POST ") && path.trim_end_matches('?').ends_with("/leases"))
            {
                if req.starts_with("GET ") && !*lease_created_clone.lock().unwrap() {
                    (
                        404,
                        "Not Found".to_string(),
                        json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404}).to_string(),
                    )
                } else if req.starts_with("POST ") || req.starts_with("PATCH ") {
                    *lease_created_clone.lock().unwrap() = true;
                    let body = req.split("\r\n\r\n").nth(1).unwrap_or("{}").to_string();
                    (
                        200,
                        "OK".to_string(),
                        body,
                    )
                } else {
                    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
                    (
                        200,
                        "OK".to_string(),
                        json!({
                            "apiVersion": "coordination.k8s.io/v1",
                            "kind": "Lease",
                            "metadata": {"name": "736c7673.slv.sh", "namespace": "slv"},
                            "spec": {
                                "holderIdentity": "id-1",
                                "leaseDurationSeconds": 15,
                                "renewTime": now,
                                "leaseTransitions": 0
                            }
                        })
                        .to_string(),
                    )
                }
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        let mut elector = leader::LeaderElector::with_identity(
            "slv",
            leader::LEADER_ELECTION_ID,
            "id-1".to_string(),
        );
        assert!(elector.renew_or_acquire(&client).await);
        assert!(elector.renew_or_acquire(&client).await);
        let recorded = requests.lock().unwrap().clone();
        assert!(recorded.iter().any(|req| req.starts_with("POST ")));
        let patch = recorded
            .iter()
            .find(|req| req.starts_with("PATCH "))
            .expect("lease renewal should use PATCH");
        assert!(patch.contains("/leases/736c7673.slv.sh"));
        assert!(patch.contains("\"holderIdentity\":\"id-1\""));
    }

    #[tokio::test]
    async fn reconcile_errors_patch_once_then_suppress_requeue() {
        let (mut object, key) = fixture_slv_and_key();
        object.data["spec"] =
            json!({"slvConfig": {"publicKey": "bad", "wrappedKeys": []}, "slvData": {}});
        let status_updates = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let status_updates_clone = status_updates.clone();
        let (server, _requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if req.starts_with("PATCH ")
                && path.contains("/slvs/ecc-vault/status")
            {
                *status_updates_clone.lock().unwrap() += 1;
                (
                    200,
                    "OK".to_string(),
                    json!({"apiVersion":"slv.sh/v1","kind":"SLV","metadata":{"name":"ecc-vault","namespace":"default"}}).to_string(),
                )
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        let error = reconcile_one_with_key(&client, &object, true, &key)
            .await
            .unwrap_err();
        let result = handle_reconcile_error(&client, &object, error).await;
        assert!(result.is_err(), "first status patch should request a retry");
        assert_eq!(*status_updates.lock().unwrap(), 1);

        // Once the status error is present, Go's returnError suppresses errors.
        object.data["status"] = json!({"error": "previous failure"});
        let result = handle_reconcile_error(&client, &object, "another failure".to_string()).await;
        assert!(result.is_ok(), "existing status error suppresses retries");
        assert_eq!(*status_updates.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn ensure_cert_secret_reuses_go_style_secret_without_rotation() {
        let material = crate::certs::generate(
            "slv-webhook-service.slv.svc",
            "slv-webhook-ca",
            "slv",
            Duration::from_secs(3 * 365 * 24 * 3600),
            Duration::from_secs(365 * 24 * 3600),
        )
        .unwrap();
        let mut data = BTreeMap::new();
        data.insert(
            "ca.crt".to_string(),
            ByteString(material.ca_pem.as_bytes().to_vec()),
        );
        data.insert(
            "ca.key".to_string(),
            ByteString(material.ca_key_pem.as_bytes().to_vec()),
        );
        data.insert(
            "tls.crt".to_string(),
            ByteString(material.cert_pem.as_bytes().to_vec()),
        );
        data.insert(
            "tls.key".to_string(),
            ByteString(material.key_pem.as_bytes().to_vec()),
        );
        let secret = Secret {
            metadata: ObjectMeta {
                name: Some("slv-webhook-server-cert".to_string()),
                namespace: Some("slv".to_string()),
                ..Default::default()
            },
            data: Some(data),
            ..Default::default()
        };
        let secret_json = serde_json::to_string(&secret).unwrap();
        let vwh_json = json!({
            "apiVersion": "admissionregistration.k8s.io/v1",
            "kind": "ValidatingWebhookConfiguration",
            "metadata": {"name": "slv-operator-validating-webhook", "resourceVersion": "1"},
            "webhooks": [{
                "name": "validate.slv.sh",
                "clientConfig": {"service": {"name": "slv-webhook-service", "namespace": "slv"}},
                "sideEffects": "None",
                "admissionReviewVersions": ["v1"]
            }]
        })
        .to_string();
        let (server, requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if req.starts_with("GET ") && path.contains("/secrets/slv-webhook-server-cert") {
                (200, "OK".to_string(), secret_json.clone())
            } else if (req.starts_with("GET ") || req.starts_with("PATCH "))
                && path.contains("/validatingwebhookconfigurations/slv-operator-validating-webhook")
            {
                (200, "OK".to_string(), vwh_json.clone())
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        let cert_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("cert-reuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let loaded = crate::certs::ensure_cert_secret(
            &client,
            "slv",
            "slv-webhook-server-cert",
            "slv-operator-validating-webhook",
            "slv-webhook-service.slv.svc",
            "slv-webhook-ca",
            "slv",
            Duration::from_secs(3 * 365 * 24 * 3600),
            Duration::from_secs(365 * 24 * 3600),
            Duration::from_secs(7 * 24 * 3600),
            cert_dir.to_str().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(loaded.ca_pem, material.ca_pem);
        assert_eq!(loaded.ca_key_pem, material.ca_key_pem);
        assert_eq!(loaded.cert_pem, material.cert_pem);
        assert_eq!(loaded.key_pem, material.key_pem);
        assert_eq!(
            std::fs::read_to_string(cert_dir.join("tls.crt")).unwrap(),
            material.cert_pem
        );
        let recorded = requests.lock().unwrap().clone();
        assert!(
            !recorded
                .iter()
                .any(|r| r.starts_with("POST ") || r.starts_with("PUT "))
        );
        let patch = recorded
            .iter()
            .find(|r| r.starts_with("PATCH "))
            .expect("webhook caBundle patch request");
        let expected_ca = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            material.ca_pem.as_bytes(),
        );
        assert!(patch.contains(&expected_ca));
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    #[tokio::test]
    async fn ensure_cert_secret_rotates_server_and_preserves_secret_type() {
        // Start with a short-lived server cert signed by a long-lived CA.
        let material = crate::certs::generate(
            "slv-webhook-service.slv.svc",
            "slv-webhook-ca",
            "slv",
            Duration::from_secs(3 * 365 * 24 * 3600),
            Duration::from_secs(1),
        )
        .unwrap();
        let existing = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "slv-webhook-server-cert",
                "namespace": "slv",
                "resourceVersion": "4",
                "labels": {"keep": "me"}
            },
            "type": "Opaque",
            "data": {
                "ca.crt": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, material.ca_pem.as_bytes()),
                "ca.key": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, material.ca_key_pem.as_bytes()),
                "tls.crt": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, material.cert_pem.as_bytes()),
                "tls.key": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, material.key_pem.as_bytes())
            }
        })
        .to_string();
        let vwh_json = json!({
            "apiVersion": "admissionregistration.k8s.io/v1",
            "kind": "ValidatingWebhookConfiguration",
            "metadata": {"name": "slv-operator-validating-webhook", "resourceVersion": "1"},
            "webhooks": [{"name": "validate.slv.sh", "clientConfig": {}}]
        })
        .to_string();
        let (server, requests) = start_mock_http(Box::new(move |req| {
            let path = request_path_of(req);
            if req.starts_with("GET ") && path.contains("/secrets/slv-webhook-server-cert") {
                (200, "OK".to_string(), existing.clone())
            } else if req.starts_with("PUT ") && path.contains("/secrets/slv-webhook-server-cert") {
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("{}").to_string();
                (200, "OK".to_string(), body)
            } else if (req.starts_with("GET ") || req.starts_with("PATCH "))
                && path.contains("/validatingwebhookconfigurations/slv-operator-validating-webhook")
            {
                (200, "OK".to_string(), vwh_json.clone())
            } else {
                (500, "Error".to_string(), "{}".to_string())
            }
        }))
        .await;
        let client = test_kube_client(&server).await;
        let cert_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("cert-rotate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let loaded = crate::certs::ensure_cert_secret(
            &client,
            "slv",
            "slv-webhook-server-cert",
            "slv-operator-validating-webhook",
            "slv-webhook-service.slv.svc",
            "slv-webhook-ca",
            "slv",
            Duration::from_secs(3 * 365 * 24 * 3600),
            Duration::from_secs(365 * 24 * 3600),
            Duration::from_secs(7 * 24 * 3600),
            cert_dir.to_str().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(loaded.ca_pem, material.ca_pem, "existing CA should be kept");
        assert_ne!(
            loaded.cert_pem, material.cert_pem,
            "server cert should rotate"
        );
        let recorded = requests.lock().unwrap().clone();
        let put = recorded
            .iter()
            .find(|r| r.starts_with("PUT "))
            .expect("rotated cert secret update");
        assert!(put.contains("\"type\":\"Opaque\""));
        assert!(put.contains("\"keep\":\"me\""));
        assert!(put.contains("ca.key"));
        assert!(put.contains("\"resourceVersion\":\"4\""));
        let _ = std::fs::remove_dir_all(&cert_dir);
    }
}
