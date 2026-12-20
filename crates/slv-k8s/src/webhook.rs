//! Validating admission webhook HTTPS server.

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as HttpBuilder;
use serde_json::{Value, json};
use slv_core::crypto::SecretKey;
use slv_core::session;
use slv_core::vaults::Vault;
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

pub fn load_server_config_with_http2(
    cert_dir: &str,
    enable_http2: bool,
) -> Result<rustls::ServerConfig, String> {
    let cert_path = format!("{cert_dir}/tls.crt");
    let key_path = format!("{cert_dir}/tls.key");
    let cert_pem = std::fs::read_to_string(&cert_path).map_err(|e| e.to_string())?;
    let key_pem = std::fs::read_to_string(&key_path).map_err(|e| e.to_string())?;
    crate::certs::tls_server_config(&cert_pem, &key_pem, enable_http2)
}

pub fn validate_slv_object(object: &Value, secret_key: &SecretKey) -> Result<(), String> {
    let mut vault = Vault::from_value(object).map_err(|e| e.to_string())?;
    vault.unlock(secret_key).map_err(|e| e.to_string())?;
    vault.get_all_values().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn admission_response(review: &Value) -> Value {
    let request = review.get("request").cloned().unwrap_or(Value::Null);
    let uid = request
        .get("uid")
        .cloned()
        .unwrap_or_else(|| Value::String(String::new()));
    let operation = request
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_uppercase();
    let response = if operation == "DELETE" {
        json!({"uid": uid, "allowed": true})
    } else {
        match session::get_secret_key() {
            Ok(secret_key) => {
                let object = request.get("object").cloned().unwrap_or(Value::Null);
                match validate_slv_object(&object, &secret_key) {
                    Ok(()) => json!({"uid": uid, "allowed": true}),
                    Err(err) => json!({
                        "uid": uid,
                        "allowed": false,
                        "status": {"message": err}
                    }),
                }
            }
            Err(err) => json!({
                "uid": uid,
                "allowed": false,
                "status": {"message": err.to_string()}
            }),
        }
    };
    json!({
        "apiVersion": "admission.k8s.io/v1",
        "kind": "AdmissionReview",
        "response": response
    })
}

async fn handle_admission_request(
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let collected = match request.into_body().collect().await {
        Ok(body) => body.to_bytes(),
        Err(error) => {
            eprintln!("webhook request body error: {error}");
            Bytes::new()
        }
    };
    let review: Value = serde_json::from_slice(&collected).unwrap_or(Value::Null);
    let response = admission_response(&review);
    let body = serde_json::to_vec(&response).unwrap_or_else(|_| b"{}".to_vec());
    let response = Response::builder()
        .status(200)
        .header("content-type", "application/json")
        .header("content-length", body.len().to_string())
        .body(Full::new(Bytes::from(body)))
        .expect("valid response");
    Ok(response)
}

async fn handle_connection(stream: TcpStream, acceptor: TlsAcceptor) -> Result<(), String> {
    let tls_stream = acceptor.accept(stream).await.map_err(|e| e.to_string())?;
    HttpBuilder::new(TokioExecutor::new())
        .serve_connection(
            TokioIo::new(tls_stream),
            service_fn(handle_admission_request),
        )
        .await
        .map_err(|e| e.to_string())
}

pub fn bind_listener() -> Result<TcpListener, String> {
    // Bind synchronously so bind failures happen before the server task is
    // spawned and can terminate the operator process.
    let listener = std::net::TcpListener::bind(("0.0.0.0", 9443)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    TcpListener::from_std(listener).map_err(|e| e.to_string())
}

pub(crate) async fn serve_webhook(
    listener: TcpListener,
    cert_dir: &str,
    enable_http2: bool,
    ready: Arc<AtomicBool>,
) -> Result<(), String> {
    let current: Arc<Mutex<Option<Arc<rustls::ServerConfig>>>> = Arc::new(Mutex::new(None));
    let initial_config = loop {
        match load_server_config_with_http2(cert_dir, enable_http2) {
            Ok(config) => break Arc::new(config),
            Err(error) => {
                ready.store(false, Ordering::SeqCst);
                eprintln!("webhook server waiting for certificate files in {cert_dir}: {error}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    };
    *current.lock().expect("cert config lock") = Some(initial_config);
    ready.store(true, Ordering::SeqCst);

    // Periodically re-read the mounted Secret files so rotated certificates
    // are picked up without restarting the pod, and keep readiness in sync.
    let reload_config = current.clone();
    let reload_ready = ready.clone();
    let reload_dir = cert_dir.to_string();
    let reload_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(250));
        interval.tick().await;
        loop {
            interval.tick().await;
            match load_server_config_with_http2(&reload_dir, enable_http2) {
                Ok(config) => {
                    *reload_config.lock().expect("cert config lock") = Some(Arc::new(config));
                    reload_ready.store(true, Ordering::SeqCst);
                }
                Err(error) => {
                    reload_ready.store(false, Ordering::SeqCst);
                    eprintln!("webhook certificate reload failed: {error}");
                }
            }
        }
    });

    let result = loop {
        let (stream, _) = match listener.accept().await {
            Ok(pair) => pair,
            Err(error) => break Err(format!("webhook accept failed: {error}")),
        };
        // Re-load on accept for immediate hot reload and readiness updates.
        if let Ok(config) = load_server_config_with_http2(cert_dir, enable_http2) {
            *current.lock().expect("cert config lock") = Some(Arc::new(config));
            ready.store(true, Ordering::SeqCst);
        }
        let config = current.lock().expect("cert config lock").clone();
        let Some(config) = config else {
            ready.store(false, Ordering::SeqCst);
            continue;
        };
        let acceptor = TlsAcceptor::from(config);
        tokio::spawn(async move {
            if let Err(error) = handle_connection(stream, acceptor).await {
                eprintln!("webhook request error: {error}");
            }
        });
    };
    reload_task.abort();
    result
}

#[cfg(test)]
pub(crate) async fn serve_webhook_on(listener: TcpListener, cert_dir: &str) -> Result<(), String> {
    serve_webhook(listener, cert_dir, false, Arc::new(AtomicBool::new(false))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use slv_core::commons;
    use slv_core::crypto::SecretKey;
    use std::path::Path;

    #[test]
    fn validates_go_vault_fixture_and_rejects_bad_unlock() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/parity/fixtures/corpus");
        let vault_value = commons::read_yaml_value(base.join("vaults/pq-hashed.slv.yaml")).unwrap();
        let keys: Value =
            serde_json::from_str(&std::fs::read_to_string(base.join("keys/keys.json")).unwrap())
                .unwrap();
        let sk = SecretKey::from_string(
            keys["keys"]
                .as_array()
                .unwrap()
                .iter()
                .find(|k| k["name"] == "env-pq")
                .unwrap()["secret_key"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert!(validate_slv_object(&vault_value, &sk).is_ok());

        let ecc_sk = SecretKey::from_string(
            keys["keys"]
                .as_array()
                .unwrap()
                .iter()
                .find(|k| k["name"] == "vault-key")
                .unwrap()["secret_key"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert!(validate_slv_object(&vault_value, &ecc_sk).is_err());
    }

    async fn admission_request(
        client: &reqwest::Client,
        port: u16,
    ) -> Result<Value, reqwest::Error> {
        let review = serde_json::json!({
            "apiVersion": "admission.k8s.io/v1",
            "kind": "AdmissionReview",
            "request": {"uid": "abc", "operation": "DELETE", "object": {}}
        });
        client
            .post(format!("https://localhost:{port}/validate"))
            .header("Connection", "close")
            .json(&review)
            .send()
            .await?
            .json()
            .await
    }

    #[tokio::test]
    async fn admission_over_tls_with_generated_certs() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("webhook-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let material = crate::certs::generate(
            "localhost",
            "slv-webhook-ca",
            "slv",
            std::time::Duration::from_secs(3600),
            std::time::Duration::from_secs(3600),
        )
        .unwrap();
        std::fs::write(dir.join("tls.crt"), &material.cert_pem).unwrap();
        std::fs::write(dir.join("tls.key"), &material.key_pem).unwrap();
        std::fs::write(dir.join("ca.crt"), &material.ca_pem).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cert_dir = dir.to_str().unwrap().to_string();
        let server = tokio::spawn(async move { serve_webhook_on(listener, &cert_dir).await });
        let client = reqwest::Client::builder()
            .add_root_certificate(
                reqwest::Certificate::from_pem(material.ca_pem.as_bytes()).unwrap(),
            )
            .build()
            .unwrap();
        let response = admission_request(&client, addr.port()).await.unwrap();
        assert_eq!(response["response"]["allowed"], true);
        assert_eq!(response["response"]["uid"], "abc");
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reloads_rotated_certificates_without_restart() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("webhook-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = crate::certs::generate(
            "localhost",
            "slv-webhook-ca",
            "slv",
            std::time::Duration::from_secs(3600),
            std::time::Duration::from_secs(3600),
        )
        .unwrap();
        std::fs::write(dir.join("tls.crt"), &first.cert_pem).unwrap();
        std::fs::write(dir.join("tls.key"), &first.key_pem).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cert_dir = dir.to_str().unwrap().to_string();
        let ready = Arc::new(AtomicBool::new(false));
        let ready_check = ready.clone();
        let server =
            tokio::spawn(
                async move { serve_webhook(listener, &cert_dir, false, ready_check).await },
            );
        let first_client = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(first.ca_pem.as_bytes()).unwrap())
            .build()
            .unwrap();
        assert_eq!(
            admission_request(&first_client, addr.port()).await.unwrap()["response"]["allowed"],
            true
        );

        let second = crate::certs::generate(
            "localhost",
            "slv-webhook-ca",
            "slv",
            std::time::Duration::from_secs(3600),
            std::time::Duration::from_secs(3600),
        )
        .unwrap();
        std::fs::write(dir.join("tls.crt"), &second.cert_pem).unwrap();
        std::fs::write(dir.join("tls.key"), &second.key_pem).unwrap();
        let second_client = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_pem(second.ca_pem.as_bytes()).unwrap())
            .build()
            .unwrap();
        let mut served = false;
        for _ in 0..40 {
            if admission_request(&second_client, addr.port()).await.is_ok() {
                served = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(served, "webhook did not reload the rotated certificate");
        assert!(
            admission_request(&first_client, addr.port()).await.is_err(),
            "old CA should no longer validate the rotated certificate"
        );
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
