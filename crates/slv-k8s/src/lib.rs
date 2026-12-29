//! Kubernetes operator, job, admission webhook, and certificate rotation.
//!
//! The options, the environment variables and the names of all resources never change, so that every
//! version can take the place of the one before.

#![forbid(unsafe_code)]

mod certs;
mod leader;
mod operator;
mod reconcile;
mod server;
#[cfg(test)]
mod testing;
mod webhook;

use hyper::StatusCode;
use kube::api::{Api, DynamicObject, ListParams, PartialObjectMeta};
use kube::{Client, ResourceExt};
use leader::LeaderElector;
use operator::Operator;
use reconcile::{OwnSecrets, Vaults, explain, vault_resource};
use server::{Answer, Handler, Limits, response};
use slv_core::config;
use slv_core::crypto::SecretKey;
use slv_core::session::{self, SessionError};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;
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
            // Older versions had more options, for example for their log.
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
            slv_core::profiles::parse_duration(&value.to_lowercase()).unwrap_or(default_value)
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

const PLAIN_TEXT: &str = "text/plain; charset=utf-8";

fn health_response(path: &str, ready: bool) -> Answer {
    match path {
        "/healthz" => response(StatusCode::OK, PLAIN_TEXT, "ok"),
        "/readyz" if ready => response(StatusCode::OK, PLAIN_TEXT, "ok"),
        "/readyz" => response(StatusCode::SERVICE_UNAVAILABLE, PLAIN_TEXT, "not ready\n"),
        _ => response(StatusCode::NOT_FOUND, PLAIN_TEXT, "404 page not found\n"),
    }
}

fn metrics_response(path: &str, metrics: &OperatorMetrics) -> Answer {
    match path {
        "/metrics" => {
            let content_type = "text/plain; version=0.0.4; charset=utf-8";
            response(StatusCode::OK, content_type, metrics.render())
        }
        _ => response(StatusCode::NOT_FOUND, PLAIN_TEXT, "404 page not found\n"),
    }
}

/// Answers by the path alone.
fn by_path(answer: impl Fn(&str) -> Answer + Send + Sync + 'static) -> Handler {
    Arc::new(move |request| {
        let answer = answer(request.uri().path());
        Box::pin(std::future::ready(answer))
    })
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
        // There can also be an operator in the same namespace.
        own_secrets: OwnSecrets::new(
            &namespace,
            [session::get_k8s_secret_name(), certs::secret_name()],
        ),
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
/// Much longer than the leader needs to make a certificate
const WAIT_FOR_LEADER: Duration = Duration::from_secs(10);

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
    start_http_servers(&flags, &metrics, certificate.clone(), &failed, &stopping)
        .await
        .map_err(anyhow::Error::msg)?;
    let first_certificate = certificate.clone().filter(|_| rotates_certificates);
    if let Some(certificate) = certificate {
        let listener = webhook::bind_listener().map_err(anyhow::Error::msg)?;
        let (own_secrets, stopping) = (own_secrets.clone(), stopping.clone());
        let server = webhook::serve_webhook(listener, certificate, own_secrets, stopping);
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
    let begin = async {
        if let Some(certificate) = first_certificate {
            let begin = certificates.begin_without_leader(certificate, WAIT_FOR_LEADER);
            begin.await;
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        () = work => {}
        () = begin => {}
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
    stopping: &watch::Receiver<bool>,
) -> Result<(), String> {
    let start = |name, listener, certificate, handler| {
        let (failed, stopping) = (failed.clone(), stopping.clone());
        tokio::spawn(async move {
            let limits = Limits::default();
            let server = server::serve(name, listener, certificate, limits, handler, stopping);
            if let Err(error) = server.await {
                let _ = failed.send(format!("{name} server failed: {error}"));
            }
        });
    };
    if flags.health_probe_bind_address != "0" {
        let listener = bind_http_listener(&flags.health_probe_bind_address).await?;
        let ready = move || certificate.as_ref().is_none_or(|c| c.borrow().is_some());
        let handler = by_path(move |path| health_response(path, ready()));
        start("health probe", listener, None, handler);
    }
    if flags.metrics_bind_address != "0" {
        let listener = bind_http_listener(&flags.metrics_bind_address).await?;
        let metrics = metrics.clone();
        let handler = by_path(move |path| metrics_response(path, &metrics));
        let certificate = match flags.metrics_secure {
            true => {
                let year = Duration::from_secs(365 * 24 * 3600);
                let material = certs::generate("localhost", "slv-metrics", "slv", year, year)?;
                let (cert, key) = (&material.cert_pem, &material.key_pem);
                let config = certs::tls_server_config(cert, key, flags.enable_http2)?;
                Some(watch::channel(Some(Arc::new(config))).1)
            }
            false => None,
        };
        start("metrics", listener, certificate, handler);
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

    /// Kubernetes drops every field that the definition doesn't know, without a word.
    #[test]
    fn the_resource_definition_knows_every_field_of_a_vault() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../k8s/crd/slv.sh_slvs.yaml"
        );
        let definition = slv_core::commons::read_yaml_value(path).unwrap();
        assert_eq!(definition["spec"]["names"]["kind"], "SLV");
        let schema = &definition["spec"]["versions"][0]["schema"]["openAPIV3Schema"];
        for name in ["vaults/ecc.slv.yaml", "vaults/pq-hashed.slv.yaml"] {
            let vault = slv_core::commons::read_yaml_value(testing::fixtures().join(name)).unwrap();
            assert!(Vault::from_value(&vault).is_ok());
            assert_known(&vault, schema, name);
        }
    }

    fn assert_known(value: &serde_json::Value, schema: &serde_json::Value, path: &str) {
        let Some(fields) = value.as_object() else {
            return;
        };
        // The metadata is the same for all resources, and Kubernetes knows it.
        let Some(known) = schema["properties"].as_object() else {
            let is_free = path.ends_with("/metadata") || path.ends_with("/slvData");
            assert!(is_free, "{path} has no properties");
            return;
        };
        for (field, value) in fields {
            let path = format!("{path}/{field}");
            assert!(known.contains_key(field), "{path} is not in the definition");
            assert_known(value, &known[field], &path);
        }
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
