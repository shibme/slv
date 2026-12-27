//! A Kubernetes for unit tests. The real one is in `tests/k8s`.

use kube::Client;
use kube::api::DynamicObject;
use serde_json::{Value, json};
use slv_core::crypto::SecretKey;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    /// Without the query
    pub path: String,
    pub body: String,
}

pub struct MockKubernetes {
    pub client: Client,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl MockKubernetes {
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

pub fn sent_body(request: &Request) -> Value {
    serde_json::from_str(&request.body).unwrap_or(Value::Null)
}

pub fn not_found() -> (u16, String) {
    let status = json!({"kind": "Status", "status": "Failure", "reason": "NotFound", "code": 404});
    (404, status.to_string())
}

async fn read_request(socket: &mut TcpStream) -> Option<Request> {
    let mut received = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let head_end = received.windows(4).position(|w| w == b"\r\n\r\n");
        if let Some(end) = head_end {
            let head = String::from_utf8_lossy(&received[..end]).into_owned();
            let length = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, value)| value.trim().parse().unwrap());
            if received.len() >= end + 4 + length {
                let mut words = head.split_whitespace();
                let method = words.next()?.to_string();
                let path = words.next()?.split('?').next()?.to_string();
                let body = String::from_utf8_lossy(&received[end + 4..]).into_owned();
                return Some(Request { method, path, body });
            }
        }
        match socket.read(&mut chunk).await {
            Ok(count) if count > 0 => received.extend_from_slice(&chunk[..count]),
            _ => return None,
        }
    }
}

/// Answers every request with a status and a body.
pub async fn mock_kubernetes(
    answer: impl Fn(&Request) -> (u16, String) + Send + Sync + 'static,
) -> MockKubernetes {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = requests.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let Some(request) = read_request(&mut socket).await else {
                continue;
            };
            log.lock().unwrap().push(request.clone());
            let (status, body) = answer(&request);
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    let kubeconfig = serde_json::from_value(json!({
        "current-context": "ctx",
        "clusters": [{"name": "c", "cluster": {"server": server}}],
        "contexts": [{"name": "ctx", "context": {"cluster": "c", "user": "u"}}],
        "users": [{"name": "u", "user": {}}]
    }))
    .unwrap();
    let config = kube::Config::from_custom_kubeconfig(kubeconfig, &Default::default())
        .await
        .unwrap();
    MockKubernetes {
        client: Client::try_from(config).unwrap(),
        requests,
    }
}

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/parity/fixtures/corpus")
}

/// A vault in the cluster, and the key of an environment that can open it.
pub fn fixture_slv_and_key() -> (DynamicObject, SecretKey) {
    let vault = slv_core::commons::read_yaml_value(fixtures().join("vaults/ecc.slv.yaml")).unwrap();
    let mut object: DynamicObject = serde_json::from_value(vault).unwrap();
    object.metadata.name = Some("ecc-vault".to_string());
    object.metadata.namespace = Some("default".to_string());
    object.metadata.uid = Some("uid-ecc".to_string());
    let keys = std::fs::read_to_string(fixtures().join("keys/keys.json")).unwrap();
    let keys: Value = serde_json::from_str(&keys).unwrap();
    let key = keys["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|key| key["name"] == "env-ecc")
        .unwrap();
    let key = SecretKey::from_string(key["secret_key"].as_str().unwrap()).unwrap();
    (object, key)
}
