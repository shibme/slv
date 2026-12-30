//! Session key resolution and Kubernetes secret/configmap helpers.

use crate::config;
use crate::crypto::{CryptoError, SecretKey};
use crate::environments::Environment;
use crate::envproviders::{self, ProviderError};
use crate::profiles;
use base64::Engine;
use k8s_openapi::api::core::v1::{ConfigMap, Secret};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{Api, PostParams};
use kube::config::Kubeconfig;
use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::path::Path;
use std::sync::Mutex;
use std::sync::OnceLock;
use thiserror::Error;

pub const ENVAR_SLV_ENV_SECRET_KEY: &str = "SLV_ENV_SECRET_KEY";
pub const ENVAR_SLV_ENV_SECRET_BINDING: &str = "SLV_ENV_SECRET_BINDING";
const SLV_K8S_CONFIG_MAP: &str = config::APP_NAME_LOWERCASE;
const PUBLIC_KEY_NAME_EC: &str = "PublicKeyEC";
const PUBLIC_KEY_NAME_PQ: &str = "PublicKeyPQ";
const ENVAR_NAMESPACE: &str = "NAMESPACE";
const ENVAR_SLV_K8S_NAMESPACE: &str = "SLV_K8S_NAMESPACE";
const NAMESPACE_FILE: &str = "/var/run/secrets/kubernetes.io/serviceaccount/namespace";
const TOKEN_FILE: &str = "/var/run/secrets/kubernetes.io/serviceaccount/token";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SessionError {
    #[error("SLV has no key on this computer")]
    NotConfigured,
    #[error("{ENVAR_SLV_ENV_SECRET_KEY} has something else in it than a secret key")]
    NoSecretKeyInVariable,
    #[error("{ENVAR_SLV_ENV_SECRET_BINDING} has something else in it than a secret binding")]
    NoBindingInVariable,
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error("{0}")]
    Message(String),
}

impl From<CryptoError> for SessionError {
    fn from(error: CryptoError) -> Self {
        SessionError::Message(error.to_string())
    }
}

pub struct Session {
    secret_key: Option<SecretKey>,
    env: Option<Environment>,
    pub_key_ec: String,
    pub_key_pq: String,
    initialized: bool,
}

impl Session {
    fn new() -> Self {
        Self {
            secret_key: None,
            env: None,
            pub_key_ec: String::new(),
            pub_key_pq: String::new(),
            initialized: false,
        }
    }

    pub fn secret_key(&self) -> Option<&SecretKey> {
        self.secret_key.as_ref()
    }

    pub fn env(&mut self) -> Result<Option<Environment>, SessionError> {
        if !self.initialized && self.secret_key.is_some() {
            let profile =
                profiles::get_active_profile().map_err(|e| SessionError::Message(e.to_string()))?;
            if self.env.is_none() {
                let ec = self.public_key_ec();
                if let Ok(Some(env)) = profile.get_env(&ec) {
                    self.env = Some(env);
                }
                if self.env.is_none() {
                    let pq = self.public_key_pq();
                    if let Ok(Some(env)) = profile.get_env(&pq) {
                        self.env = Some(env);
                    }
                }
            }
            self.initialized = true;
        }
        Ok(self.env.clone())
    }

    pub fn public_key_ec(&mut self) -> String {
        if self.pub_key_ec.is_empty()
            && let Some(secret_key) = &self.secret_key
        {
            let mut sk = secret_key.clone();
            if let Ok(pk) = sk.public_key(false)
                && let Ok(pk_str) = pk.to_slv_string()
            {
                self.pub_key_ec = pk_str;
            }
        }
        self.pub_key_ec.clone()
    }

    pub fn public_key_pq(&mut self) -> String {
        if self.pub_key_pq.is_empty()
            && let Some(secret_key) = &self.secret_key
        {
            let mut sk = secret_key.clone();
            if let Ok(pk) = sk.public_key(true)
                && let Ok(pk_str) = pk.to_slv_string()
            {
                self.pub_key_pq = pk_str;
            }
        }
        self.pub_key_pq.clone()
    }
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// The secret in the cluster that holds the key or the binding of its environment.
pub fn get_k8s_secret_name() -> String {
    match std::env::var("SLV_K8S_ENV_SECRET") {
        Ok(value) if !value.is_empty() => value,
        _ => config::APP_NAME_LOWERCASE.to_string(),
    }
}

fn initialize_session_with(
    secret_key_str: Option<&str>,
    binding_str: Option<&str>,
    self_env: Option<Environment>,
    in_cluster: bool,
) -> Result<Session, SessionError> {
    let mut session = Session::new();
    if let Some(value) = secret_key_str
        && !value.is_empty()
    {
        let key = SecretKey::from_string(value).map_err(|error| match error {
            CryptoError::InvalidSecretKeyFormat => SessionError::NoSecretKeyInVariable,
            error => error.into(),
        })?;
        session.secret_key = Some(key);
    }
    if session.secret_key.is_none() {
        let mut binding = binding_str.unwrap_or("").to_string();
        let is_from_variable = !binding.is_empty();
        if binding.is_empty()
            && let Some(env) = self_env
        {
            binding = env.binding.clone();
            session.env = Some(env);
            session.initialized = true;
        }
        if !binding.is_empty() {
            let key = envproviders::get_secret_key_from_secret_binding(&binding);
            let key = key.map_err(|error| match error {
                ProviderError::InvalidBindingFormat if is_from_variable => {
                    SessionError::NoBindingInVariable
                }
                error => error.into(),
            })?;
            session.secret_key = Some(key);
        }
    }
    if session.secret_key.is_none()
        && in_cluster
        && let Ok(key) = get_secret_key_from_k8s()
    {
        session.secret_key = Some(key);
    }
    if in_cluster && session.secret_key.is_some() {
        let ec = session.public_key_ec();
        let pq = session.public_key_pq();
        if !ec.is_empty() || !pq.is_empty() {
            let _ = put_public_key_to_config_map(&ec, &pq);
        }
    }
    Ok(session)
}

fn ensure_session() -> Result<(), SessionError> {
    let mut guard = SESSION.lock().expect("session lock");
    if guard.is_none() {
        let secret_key_str = std::env::var(ENVAR_SLV_ENV_SECRET_KEY).ok();
        let binding_str = std::env::var(ENVAR_SLV_ENV_SECRET_BINDING).ok();
        let self_env = Environment::get_self();
        let in_cluster = is_in_kubernetes_cluster();
        let session = initialize_session_with(
            secret_key_str.as_deref(),
            binding_str.as_deref(),
            self_env,
            in_cluster,
        )?;
        *guard = Some(session);
    }
    Ok(())
}

/// Run a closure with mutable access to the process-wide session.
pub fn with_session<R>(f: impl FnOnce(&mut Session) -> R) -> Result<R, SessionError> {
    ensure_session()?;
    let mut guard = SESSION.lock().expect("session lock");
    let session = guard.as_mut().expect("session initialized");
    Ok(f(session))
}

/// Forgets the key. Whoever needs it next gets it again from where it comes from.
pub fn forget() {
    *SESSION.lock().expect("session lock") = None;
}

pub fn get_secret_key() -> Result<SecretKey, SessionError> {
    with_session(|session| session.secret_key.clone())
        .and_then(|key| key.ok_or(SessionError::NotConfigured))
}

fn is_in_kubernetes_cluster() -> bool {
    if Path::new(TOKEN_FILE).exists() {
        return true;
    }
    if std::env::var("KUBERNETES_SERVICE_HOST").is_ok_and(|v| !v.is_empty())
        || std::env::var("KUBERNETES_SERVICE_PORT").is_ok_and(|v| !v.is_empty())
    {
        return true;
    }
    Path::new("/var/run/secrets/kubernetes.io").exists()
}

fn resolve_k8s_namespace(
    get_env: impl Fn(&str) -> Option<String>,
    read_file: impl Fn(&str) -> Option<String>,
) -> String {
    if let Some(ns) = get_env(ENVAR_NAMESPACE)
        && !ns.is_empty()
    {
        return ns;
    }
    if let Some(ns) = get_env(ENVAR_SLV_K8S_NAMESPACE)
        && !ns.is_empty()
    {
        return ns;
    }
    read_file(NAMESPACE_FILE).unwrap_or_default()
}

pub fn get_k8s_namespace() -> String {
    resolve_k8s_namespace(
        |key| std::env::var(key).ok(),
        |path| fs::read_to_string(path).ok(),
    )
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| tokio::runtime::Runtime::new().expect("tokio runtime"))
}

fn block_on<F: Future>(future: F) -> F::Output {
    runtime().block_on(future)
}

async fn kube_client() -> Result<kube::Client, SessionError> {
    let config = kube::Config::infer()
        .await
        .map_err(|e| SessionError::Message(format!("the kubeconfig can't be read: {e}")))?;
    kube::Client::try_from(config).map_err(|e| SessionError::Message(e.to_string()))
}

fn extract_secret_key_from_secret(
    secret: &serde_json::Value,
) -> Result<Option<SecretKey>, SessionError> {
    let Some(data) = secret.get("data").and_then(|v| v.as_object()) else {
        return Ok(None);
    };
    for (key, value) in data {
        let lower = key.to_lowercase();
        let Some(value_str) = value.as_str() else {
            continue;
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value_str)
            .unwrap_or_else(|_| value_str.as_bytes().to_vec());
        // A key from a file often ends with a new line.
        let text = String::from_utf8_lossy(&bytes).trim().to_string();
        if lower == "secretkey" || lower == "secret_key" {
            let key = SecretKey::from_string(&text)?;
            return Ok(Some(key));
        }
        if lower == "secretbinding" || lower == "secret_binding" {
            let key = envproviders::get_secret_key_from_secret_binding(&text)?;
            return Ok(Some(key));
        }
    }
    Ok(None)
}

fn extract_secret_key_from_config_map(
    config_map: &serde_json::Value,
) -> Result<Option<SecretKey>, SessionError> {
    let Some(data) = config_map.get("data").and_then(|v| v.as_object()) else {
        return Ok(None);
    };
    for (key, value) in data {
        let lower = key.to_lowercase();
        if (lower == "secretbinding" || lower == "secret_binding")
            && let Some(value) = value.as_str()
        {
            let key = envproviders::get_secret_key_from_secret_binding(value)?;
            return Ok(Some(key));
        }
    }
    Ok(None)
}

async fn get_secret_json(
    client: &kube::Client,
    namespace: &str,
    name: &str,
) -> Result<Option<serde_json::Value>, SessionError> {
    let api: Api<Secret> = Api::namespaced(client.clone(), namespace);
    match api.get_opt(name).await {
        Ok(Some(secret)) => serde_json::to_value(secret)
            .map(Some)
            .map_err(|e| SessionError::Message(e.to_string())),
        Ok(None) => Ok(None),
        Err(err) => Err(SessionError::Message(err.to_string())),
    }
}

async fn get_config_map_json(
    client: &kube::Client,
    namespace: &str,
    name: &str,
) -> Result<Option<serde_json::Value>, SessionError> {
    let api: Api<ConfigMap> = Api::namespaced(client.clone(), namespace);
    match api.get_opt(name).await {
        Ok(Some(config_map)) => serde_json::to_value(config_map)
            .map(Some)
            .map_err(|e| SessionError::Message(e.to_string())),
        Ok(None) => Ok(None),
        Err(err) => Err(SessionError::Message(err.to_string())),
    }
}

async fn get_secret_key_from_k8s_async() -> Result<SecretKey, SessionError> {
    let client = kube_client().await?;
    let namespace = get_k8s_namespace();
    let secret_name = get_k8s_secret_name();
    let secret = get_secret_json(&client, &namespace, &secret_name).await?;
    if let Some(secret) = &secret
        && let Some(key) = extract_secret_key_from_secret(secret)?
    {
        return Ok(key);
    }
    if let Some(config_map) = get_config_map_json(&client, &namespace, &secret_name).await?
        && let Some(key) = extract_secret_key_from_config_map(&config_map)?
    {
        return Ok(key);
    }
    Err(SessionError::Message(match secret {
        Some(_) => format!(
            "the secret {secret_name} in the namespace {namespace} has neither SecretKey nor SecretBinding"
        ),
        None => format!("there is no secret {secret_name} in the namespace {namespace}"),
    }))
}

pub fn get_secret_key_from_k8s() -> Result<SecretKey, SessionError> {
    block_on(get_secret_key_from_k8s_async())
}

async fn put_public_key_to_config_map_for(
    client: &kube::Client,
    namespace: &str,
    ec: &str,
    pq: &str,
) -> Result<(), SessionError> {
    let api: Api<ConfigMap> = Api::namespaced(client.clone(), namespace);
    match api.get_opt(SLV_K8S_CONFIG_MAP).await {
        Ok(None) => {
            let mut data = BTreeMap::new();
            data.insert(PUBLIC_KEY_NAME_EC.to_string(), ec.to_string());
            data.insert(PUBLIC_KEY_NAME_PQ.to_string(), pq.to_string());
            let config_map = ConfigMap {
                metadata: ObjectMeta {
                    name: Some(SLV_K8S_CONFIG_MAP.to_string()),
                    namespace: Some(namespace.to_string()),
                    ..Default::default()
                },
                data: Some(data),
                ..Default::default()
            };
            api.create(&PostParams::default(), &config_map)
                .await
                .map_err(|e| SessionError::Message(e.to_string()))?;
        }
        Ok(Some(mut config_map)) => {
            let current_ec = config_map
                .data
                .as_ref()
                .and_then(|d| d.get(PUBLIC_KEY_NAME_EC))
                .map(String::as_str)
                .unwrap_or("");
            let current_pq = config_map
                .data
                .as_ref()
                .and_then(|d| d.get(PUBLIC_KEY_NAME_PQ))
                .map(String::as_str)
                .unwrap_or("");
            if current_ec != ec || current_pq != pq {
                let data = config_map.data.get_or_insert_with(BTreeMap::new);
                data.insert(PUBLIC_KEY_NAME_EC.to_string(), ec.to_string());
                data.insert(PUBLIC_KEY_NAME_PQ.to_string(), pq.to_string());
                api.replace(SLV_K8S_CONFIG_MAP, &PostParams::default(), &config_map)
                    .await
                    .map_err(|e| SessionError::Message(e.to_string()))?;
            }
        }
        Err(err) => return Err(SessionError::Message(err.to_string())),
    }
    Ok(())
}

async fn put_public_key_to_config_map_async(ec: &str, pq: &str) -> Result<(), SessionError> {
    let client = kube_client().await?;
    let namespace = get_k8s_namespace();
    put_public_key_to_config_map_for(&client, &namespace, ec, pq).await
}

fn put_public_key_to_config_map(ec: &str, pq: &str) -> Result<(), SessionError> {
    block_on(put_public_key_to_config_map_async(ec, pq))
}

async fn get_public_key_from_k8s_with_client(
    client: &kube::Client,
    namespace: &str,
    pq: bool,
) -> Result<String, SessionError> {
    let Some(config_map) = get_config_map_json(client, namespace, SLV_K8S_CONFIG_MAP).await? else {
        return Err(SessionError::Message(format!(
            "there is no config map {SLV_K8S_CONFIG_MAP}"
        )));
    };
    let key = if pq {
        PUBLIC_KEY_NAME_PQ
    } else {
        PUBLIC_KEY_NAME_EC
    };
    config_map["data"][key]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| {
            SessionError::Message(format!(
                "the config map {SLV_K8S_CONFIG_MAP} has no public key"
            ))
        })
}

pub fn get_public_key_from_k8s(namespace: &str, pq: bool) -> Result<String, SessionError> {
    block_on(async {
        let client = kube_client().await?;
        get_public_key_from_k8s_with_client(&client, namespace, pq).await
    })
}

/// Where to look for the environment of a cluster: the namespace that SLV is usually in.
pub fn get_cluster_namespace() -> String {
    std::env::var(ENVAR_SLV_K8S_NAMESPACE)
        .ok()
        .filter(|namespace| !namespace.is_empty())
        .unwrap_or_else(|| config::APP_NAME_LOWERCASE.to_string())
}

/// The public key of the environment of the current cluster, which may have only one of both kinds.
pub fn get_cluster_public_key(prefer_pq: bool) -> Result<String, SessionError> {
    let namespace = get_cluster_namespace();
    get_public_key_from_k8s(&namespace, prefer_pq).or_else(|error| {
        get_public_key_from_k8s(&namespace, !prefer_pq)
            .map_err(|_| SessionError::Message(format!("in the namespace {namespace}: {error}")))
    })
}

pub fn get_k8s_cluster_info_from_kubeconfig(
    kubeconfig: &Kubeconfig,
) -> Result<(String, String, String), SessionError> {
    let current_context = kubeconfig.current_context.clone().unwrap_or_default();
    let context = kubeconfig
        .contexts
        .iter()
        .find(|c| c.name == current_context)
        .ok_or_else(|| {
            SessionError::Message(match current_context.as_str() {
                "" => "the kubeconfig has no current context".to_string(),
                context => format!("there is no context {context} in the kubeconfig"),
            })
        })?;
    let context_details = context.context.clone().unwrap_or_default();
    let cluster_name = context_details.cluster.clone();
    let cluster = kubeconfig
        .clusters
        .iter()
        .find(|c| c.name == cluster_name)
        .ok_or_else(|| {
            SessionError::Message(format!(
                "there is no cluster {cluster_name} in the kubeconfig"
            ))
        })?;
    let cluster_details = cluster.cluster.clone().unwrap_or_default();
    Ok((
        cluster.name.clone(),
        cluster_details.server.unwrap_or_default(),
        context_details.user.unwrap_or_default(),
    ))
}

pub fn get_k8s_cluster_info() -> Result<(String, String, String), SessionError> {
    let kubeconfig = Kubeconfig::read()
        .map_err(|e| SessionError::Message(format!("the kubeconfig can't be read: {e}")))?;
    get_k8s_cluster_info_from_kubeconfig(&kubeconfig)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::KeyType;
    use crate::environments::USER;

    #[test]
    fn initialize_session_precedence_and_public_keys() {
        let sk = SecretKey::new(KeyType::Environment).unwrap();
        let sk_str = sk.to_slv_string();
        let session =
            initialize_session_with(Some(&sk_str), Some("invalid-binding"), None, false).unwrap();
        assert_eq!(session.secret_key.as_ref().unwrap().to_slv_string(), sk_str);
        let mut session = session;
        assert!(session.public_key_ec().starts_with("SLV_EPK_"));
        assert!(session.public_key_pq().starts_with("SLV_EPK_"));

        let self_env = Environment {
            public_key: "pk".to_string(),
            env_type: USER.to_string(),
            ..Default::default()
        };
        let session = initialize_session_with(None, None, Some(self_env), false).unwrap();
        assert!(session.secret_key.is_none());
    }

    #[test]
    fn kubeconfig_cluster_info_matches_go_semantics() {
        let kc: Kubeconfig = serde_json::from_value(serde_json::json!({
            "apiVersion": "v1",
            "kind": "Config",
            "current-context": "ctx",
            "clusters": [{"name": "cluster1", "cluster": {"server": "https://example:6443"}}],
            "contexts": [{"name": "ctx", "context": {"cluster": "cluster1", "user": "alice"}}],
            "users": [{"name": "alice", "user": {}}]
        }))
        .unwrap();
        assert_eq!(
            get_k8s_cluster_info_from_kubeconfig(&kc).unwrap(),
            (
                "cluster1".to_string(),
                "https://example:6443".to_string(),
                "alice".to_string()
            )
        );
        let missing_ctx: Kubeconfig = serde_json::from_value(serde_json::json!({
            "current-context": "missing",
            "clusters": [],
            "contexts": [],
            "users": []
        }))
        .unwrap();
        assert_eq!(
            get_k8s_cluster_info_from_kubeconfig(&missing_ctx)
                .unwrap_err()
                .to_string(),
            "there is no context missing in the kubeconfig"
        );
        let missing_cluster: Kubeconfig = serde_json::from_value(serde_json::json!({
            "current-context": "ctx",
            "clusters": [],
            "contexts": [{"name": "ctx", "context": {"cluster": "nope", "user": "u"}}],
            "users": []
        }))
        .unwrap();
        assert_eq!(
            get_k8s_cluster_info_from_kubeconfig(&missing_cluster)
                .unwrap_err()
                .to_string(),
            "there is no cluster nope in the kubeconfig"
        );
    }

    #[test]
    fn kube_client_reads_configmap_from_local_mock() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let n = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
            let body = serde_json::json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {"name": "slv", "namespace": "ns"},
                "data": {"PublicKeyEC": "SLV_EPK_MOCK"}
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
            request
        });
        let kubeconfig: Kubeconfig = serde_json::from_value(serde_json::json!({
            "current-context": "ctx",
            "clusters": [{"name": "c", "cluster": {"server": format!("http://{addr}")}}],
            "contexts": [{"name": "ctx", "context": {"cluster": "c", "user": "u"}}],
            "users": [{"name": "u", "user": {}}]
        }))
        .unwrap();
        let rt = runtime();
        let (value, _) = rt.block_on(async {
            let config = kube::Config::from_custom_kubeconfig(kubeconfig, &Default::default())
                .await
                .unwrap();
            let client = kube::Client::try_from(config).unwrap();
            let value = get_public_key_from_k8s_with_client(&client, "ns", false).await;
            (value, ())
        });
        assert_eq!(value.unwrap(), "SLV_EPK_MOCK");
        let request = server.join().unwrap();
        assert!(request.contains("/api/v1/namespaces/ns/configmaps/slv"));
    }

    #[test]
    fn extract_secret_key_from_secret_data_keys() {
        let sk = SecretKey::new(KeyType::Environment).unwrap();
        let sk_str = sk.to_slv_string();
        let encoded = base64::engine::general_purpose::STANDARD.encode(sk_str.as_bytes());
        for key in ["SecretKey", "secret_key", "SECRETKEY"] {
            let secret = serde_json::json!({"data": {key: encoded}});
            let extracted = extract_secret_key_from_secret(&secret).unwrap().unwrap();
            assert_eq!(extracted.to_slv_string(), sk_str);
        }
    }

    #[test]
    fn k8s_namespace_precedence_matches_go() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            resolve_k8s_namespace(
                env(&[("NAMESPACE", "ns1"), ("SLV_K8S_NAMESPACE", "ns2")]),
                |_| Some("file-ns".to_string())
            ),
            "ns1"
        );
        assert_eq!(
            resolve_k8s_namespace(
                env(&[("NAMESPACE", ""), ("SLV_K8S_NAMESPACE", "ns2")]),
                |_| Some("file-ns".to_string())
            ),
            "ns2"
        );
        assert_eq!(
            resolve_k8s_namespace(env(&[]), |_| Some("file-ns".to_string())),
            "file-ns"
        );
        assert_eq!(resolve_k8s_namespace(env(&[]), |_| None), "");
    }

    #[test]
    fn kube_mock_configmap_create_and_update() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        fn run_server(
            responses: Vec<(u16, serde_json::Value)>,
            requests_out: usize,
        ) -> (String, thread::JoinHandle<Vec<String>>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = thread::spawn(move || {
                let mut requests = Vec::new();
                for (status, body) in responses {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap();
                    requests.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                    let body = body.to_string();
                    let reason = match status {
                        200 => "OK",
                        201 => "Created",
                        _ => "Error",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
                let _ = requests_out;
                requests
            });
            (format!("http://{addr}"), handle)
        }

        let kubeconfig = |server: &str| -> Kubeconfig {
            serde_json::from_value(serde_json::json!({
                "current-context": "ctx",
                "clusters": [{"name": "c", "cluster": {"server": server}}],
                "contexts": [{"name": "ctx", "context": {"cluster": "c", "user": "u"}}],
                "users": [{"name": "u", "user": {}}]
            }))
            .unwrap()
        };
        let rt = runtime();

        // Create path: GET returns 404, POST creates ConfigMap with namespace.
        let (server_url, handle) = run_server(
            vec![
                (
                    404,
                    serde_json::json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"NotFound","code":404}),
                ),
                (
                    201,
                    serde_json::json!({
                        "apiVersion":"v1","kind":"ConfigMap",
                        "metadata":{"name":"slv","namespace":"ns-test"},
                        "data":{"PublicKeyEC":"ec-new","PublicKeyPQ":"pq-new"}
                    }),
                ),
            ],
            2,
        );
        rt.block_on(async {
            let config =
                kube::Config::from_custom_kubeconfig(kubeconfig(&server_url), &Default::default())
                    .await
                    .unwrap();
            let client = kube::Client::try_from(config).unwrap();
            put_public_key_to_config_map_for(&client, "ns-test", "ec-new", "pq-new")
                .await
                .unwrap();
        });
        let requests = handle.join().unwrap();
        assert!(
            requests[0].starts_with("GET /api/v1/namespaces/ns-test/configmaps/slv"),
            "{}",
            requests[0]
        );
        assert!(
            requests[1].starts_with("POST /api/v1/namespaces/ns-test/configmaps"),
            "{}",
            requests[1]
        );
        assert!(requests[1].contains("\"PublicKeyEC\":\"ec-new\""));

        // Update path: GET returns old data, PUT replaces it.
        let (server_url, handle) = run_server(
            vec![
                (
                    200,
                    serde_json::json!({
                        "apiVersion":"v1","kind":"ConfigMap",
                        "metadata":{"name":"slv","namespace":"ns-test","resourceVersion":"1"},
                        "data":{"PublicKeyEC":"old","PublicKeyPQ":"old"}
                    }),
                ),
                (
                    200,
                    serde_json::json!({
                        "apiVersion":"v1","kind":"ConfigMap",
                        "metadata":{"name":"slv","namespace":"ns-test","resourceVersion":"2"},
                        "data":{"PublicKeyEC":"new","PublicKeyPQ":"new"}
                    }),
                ),
            ],
            2,
        );
        rt.block_on(async {
            let config =
                kube::Config::from_custom_kubeconfig(kubeconfig(&server_url), &Default::default())
                    .await
                    .unwrap();
            let client = kube::Client::try_from(config).unwrap();
            put_public_key_to_config_map_for(&client, "ns-test", "new", "new")
                .await
                .unwrap();
        });
        let requests = handle.join().unwrap();
        assert!(requests[0].starts_with("GET "));
        assert!(
            requests[1].starts_with("PUT /api/v1/namespaces/ns-test/configmaps/slv"),
            "{}",
            requests[1]
        );
        assert!(requests[1].contains("\"PublicKeyEC\":\"new\""));
    }
}
