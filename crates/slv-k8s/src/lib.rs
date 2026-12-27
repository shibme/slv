//! Kubernetes operator, job, admission webhook, and certificate rotation.
//!
//! The flags, the environment variables and the names of all resources are those of the former Go
//! operator, so that this one can take its place.

#![forbid(unsafe_code)]

mod certs;
mod leader;
mod operator;
mod reconcile;
#[cfg(test)]
mod testing;
mod webhook;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as HttpBuilder;
use kube::api::{Api, DynamicObject, ListParams, PartialObjectMeta};
use kube::{Client, ResourceExt};
use leader::LeaderElector;
use operator::Operator;
use reconcile::{OwnSecrets, Vaults, explain, vault_resource};
use slv_core::config;
use slv_core::crypto::SecretKey;
use slv_core::session::{self, SessionError};
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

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
        Ok(value) if !value.is_empty() => value,
        _ => default_value.to_string(),
    }
}

fn env_bool(env_key: &str, default_value: bool) -> bool {
    parse_bool(&std::env::var(env_key).unwrap_or_default()).unwrap_or(default_value)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_lowercase().as_str() {
        "1" | "t" | "true" => Some(true),
        "0" | "f" | "false" => Some(false),
        _ => None,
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
             # TYPE slv_operator_up gauge\n\
             slv_operator_up 1\n\
             # HELP slv_reconciles_total Total SLV reconciliation attempts.\n\
             # TYPE slv_reconciles_total counter\n\
             slv_reconciles_total {}\n\
             # HELP slv_reconcile_errors_total Total failed SLV reconciliation attempts.\n\
             # TYPE slv_reconcile_errors_total counter\n\
             slv_reconcile_errors_total {}\n\
             # HELP slv_reconcile_retries_total Total scheduled reconciliation retries.\n\
             # TYPE slv_reconcile_retries_total counter\n\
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

/// The next connection. If somebody hangs up at once, that is no reason to end the server.
async fn accept(listener: &TcpListener) -> Result<TcpStream, String> {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset};
    loop {
        match listener.accept().await {
            Ok((stream, _)) => return Ok(stream),
            Err(error) if matches!(error.kind(), ConnectionAborted | ConnectionReset) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
}

async fn serve_http(listener: TcpListener, factory: HttpResponseFactory) -> Result<(), String> {
    loop {
        let stream = accept(&listener).await?;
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
        let stream = accept(&listener).await?;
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

/// Turns true when the operator is asked to stop. The handlers are in place from the start and
/// stay there. If they were set up again and again, a signal in between would get lost.
fn stop_signal() -> std::io::Result<watch::Receiver<bool>> {
    let (stop, stopping) = watch::channel(false);
    #[cfg(unix)]
    let signal = {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        }
    };
    #[cfg(not(unix))]
    let signal = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    tokio::spawn(async move {
        signal.await;
        println!("shutting down operator");
        let _ = stop.send(true);
    });
    Ok(stopping)
}

async fn stopped(mut stopping: watch::Receiver<bool>) {
    let _ = stopping.wait_for(|stop| *stop).await;
}

fn version_info() -> String {
    format!(
        "SLV Version  : {}\nRelease      : {}\nGit Commit   : {}",
        config::VERSION,
        config::RELEASE_URL,
        config::FULL_COMMIT
    )
}

/// The key of the cluster. Everything else starts after this, because the search for the key waits
/// for Kubernetes or for a key service by itself, and that is impossible inside of a runtime.
fn find_key() -> anyhow::Result<SecretKey> {
    session::get_secret_key().map_err(|error| match error {
        SessionError::NotConfigured => match session::get_secret_key_from_k8s() {
            Err(reason) => anyhow::anyhow!("{error}: {reason}"),
            Ok(_) => anyhow::anyhow!(error),
        },
        _ => anyhow::anyhow!(error),
    })
}

/// Writes the secrets of all vaults once.
pub fn run_job() -> anyhow::Result<()> {
    println!("Starting SLV job...");
    println!("{}", version_info());
    let key = find_key()?;
    tokio::runtime::Runtime::new()?.block_on(write_all_secrets(&key))
}

async fn write_all_secrets(key: &SecretKey) -> anyhow::Result<()> {
    let client = Client::try_default().await?;
    let namespace = session::get_k8s_namespace();
    let vaults = Vaults {
        client: client.clone(),
        own_secrets: OwnSecrets::new(&namespace, [session::get_k8s_secret_name()]),
        owned: false,
    };
    let all: Api<PartialObjectMeta<DynamicObject>> = Api::all_with(client, &vault_resource());
    let all = all.list(&ListParams::default()).await;
    let all = all.map_err(|error| anyhow::anyhow!(explain(&error)))?.items;
    let mut failures = 0;
    for vault in &all {
        let (namespace, name) = (vault.namespace().unwrap_or_default(), vault.name_any());
        let result = match vaults.read(&namespace, &name).await {
            Ok(Some(current)) => vaults.write_secret(&current, key).await,
            Ok(None) => continue,
            Err(failure) => Err(failure),
        };
        match result {
            Ok(outcome) => println!("{outcome}: {namespace}/{name}"),
            Err(failure) => {
                eprintln!("failed for {namespace}/{name}: {failure}");
                failures += 1;
            }
        }
    }
    let count = all.len();
    anyhow::ensure!(
        failures == 0,
        "{failures} of {count} vaults did not become a secret"
    );
    Ok(())
}

/// Keeps the secrets of all vaults up to date.
pub fn run_operator() -> anyhow::Result<()> {
    let flags = parse_operator_config();
    println!("initializing SLV operator...");
    println!("{}", version_info());
    let key = find_key()?;
    tokio::runtime::Runtime::new()?.block_on(operate(flags, key))
}

/// Requests can still arrive for a moment, until Kubernetes has told everybody that this replica
/// is gone. Nobody could change a vault if they weren't answered.
const ANSWER_AFTER_STOP: Duration = Duration::from_secs(5);

async fn operate(flags: OperatorConfig, key: SecretKey) -> anyhow::Result<()> {
    let stopping = stop_signal()?;
    let client = Client::try_default().await?;
    let namespace = session::get_k8s_namespace();
    let certificates = certs::Rotation::from_env(&client, &namespace);
    let own_secrets = OwnSecrets::new(
        &namespace,
        [
            session::get_k8s_secret_name(),
            certificates.secret_name.clone(),
        ],
    );
    let checks_vaults = !env_bool("SLV_DISABLE_WEBHOOKS", false);
    let rotates_certificates = checks_vaults && !env_bool("SLV_DISABLE_CERT_ROTATION", false);

    let certificate = checks_vaults.then(|| match rotates_certificates {
        true => certificates.follow(flags.enable_http2),
        false => certs::from_files(&certificates.cert_dir, flags.enable_http2),
    });

    let metrics = Arc::new(OperatorMetrics::default());
    let (failed, mut failure) = mpsc::unbounded_channel::<String>();
    start_http_servers(&flags, &metrics, certificate.clone(), &failed)
        .await
        .map_err(anyhow::Error::msg)?;
    if let Some(certificate) = certificate {
        let listener = webhook::bind_listener().map_err(anyhow::Error::msg)?;
        let server = webhook::serve_webhook(listener, certificate, own_secrets.clone());
        tokio::spawn(async move {
            if let Err(error) = server.await {
                let _ = failed.send(format!("webhook server failed: {error}"));
            }
        });
    }

    let vaults = Vaults {
        client: client.clone(),
        own_secrets,
        owned: true,
    };
    let operator = Arc::new(Operator::new(vaults, key, metrics));
    // What only one replica may do
    let lead = || async {
        tokio::select! {
            () = operator.clone().run(stopped(stopping.clone())) => {}
            () = certificates.keep_fresh(), if rotates_certificates => {}
        }
    };
    println!("starting manager");
    let work = async {
        if !flags.leader_elect {
            return lead().await;
        }
        let mut elector = LeaderElector::new(&client, &namespace);
        loop {
            tokio::select! {
                () = elector.acquire() => println!("acquired leadership"),
                () = stopped(stopping.clone()) => return elector.release().await,
            }
            tokio::select! {
                () = lead() => return elector.release().await,
                () = elector.hold() => println!("lost leadership"),
            }
        }
    };
    tokio::select! {
        () = work => {}
        Some(error) = failure.recv() => anyhow::bail!(error),
    }
    anyhow::ensure!(*stopping.borrow(), "the watch for vaults has ended");
    if checks_vaults {
        tokio::time::sleep(ANSWER_AFTER_STOP).await;
    }
    Ok(())
}

/// Serves health checks and metrics, unless their address is 0. The operator is ready as soon as it
/// has the certificate that it needs.
async fn start_http_servers(
    flags: &OperatorConfig,
    metrics: &Arc<OperatorMetrics>,
    certificate: Option<certs::Certificate>,
    failed: &mpsc::UnboundedSender<String>,
) -> Result<(), String> {
    if flags.health_probe_bind_address != "0" {
        let listener = bind_http_listener(&flags.health_probe_bind_address).await?;
        let failed = failed.clone();
        let ready = move || certificate.as_ref().is_none_or(|c| c.borrow().is_some());
        let factory: HttpResponseFactory = Arc::new(move |path| health_response(path, ready()));
        tokio::spawn(async move {
            if let Err(error) = serve_http(listener, factory).await {
                let _ = failed.send(format!("health probe server failed: {error}"));
            }
        });
    }
    if flags.metrics_bind_address != "0" {
        let listener = bind_http_listener(&flags.metrics_bind_address).await?;
        let (metrics, failed) = (metrics.clone(), failed.clone());
        let factory: HttpResponseFactory = Arc::new(move |path| metrics_response(path, &metrics));
        let tls_config = match flags.metrics_secure {
            true => {
                let year = Duration::from_secs(365 * 24 * 3600);
                let material = certs::generate("localhost", "slv-metrics", "slv", year, year)?;
                Some(Arc::new(certs::tls_server_config(
                    &material.cert_pem,
                    &material.key_pem,
                    flags.enable_http2,
                )?))
            }
            false => None,
        };
        tokio::spawn(async move {
            let result = match tls_config {
                Some(tls_config) => serve_https(listener, tls_config, factory).await,
                None => serve_http(listener, factory).await,
            };
            if let Err(error) = result {
                let _ = failed.send(format!("metrics server failed: {error}"));
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slv_core::vaults::Vault;

    #[test]
    fn flag_parsing_and_env_helpers() {
        let config = OperatorConfig::default();
        assert_eq!(config.metrics_bind_address, ":8080");
        assert_eq!(split_bind_address(":8081"), "0.0.0.0:8081");
        assert_eq!(env_or_default("SLV_TEST_UNSET_ENV", "Default"), "Default");
        assert!(env_bool("SLV_TEST_UNSET_ENV", true));
        assert_eq!(parse_bool("True"), Some(true));
        assert_eq!(parse_bool("0"), Some(false));
        assert_eq!(parse_bool("yes"), None);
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
}
