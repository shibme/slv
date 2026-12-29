//! Checks every vault before Kubernetes accepts it.

use crate::certs::Certificate;
use crate::reconcile::OwnSecrets;
use crate::server::{self, Answer, BodyReader, Handler, Limits, response};
use hyper::StatusCode;
use hyper::body::Incoming;
use kube::api::DynamicObject;
use serde_json::{Value, json};
use slv_core::crypto::SecretKey;
use slv_core::session;
use slv_core::vaults::Vault;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};

/// Kubernetes doesn't wait any longer for an answer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A vault can have 3 MB at most, and comes along with the one that it replaces.
const MAX_REQUEST: usize = 7 * 1024 * 1024;
const LARGE_REQUESTS: usize = 4;
/// Checks at the same time. They only wait for the processor, so more of them would be of no use.
const PARALLEL_CHECKS: usize = 4;

pub fn validate_slv_object(object: &Value, secret_key: &SecretKey) -> Result<(), String> {
    let mut vault = Vault::from_value(object).map_err(|e| e.to_string())?;
    vault.unlock(secret_key).map_err(|e| e.to_string())?;
    vault.get_all_values().map_err(|e| e.to_string())?;
    Ok(())
}

fn check_request(request: &Value, own_secrets: &OwnSecrets) -> Result<(), String> {
    let operation = request["operation"].as_str().unwrap_or_default();
    let vault = &request["object"];
    // Kubernetes changes a vault while it deletes it. That must be possible even if nobody can open it.
    let is_deleted = !vault["metadata"]["deletionTimestamp"].is_null();
    if operation.eq_ignore_ascii_case("DELETE") || is_deleted {
        return Ok(());
    }
    let object: DynamicObject = serde_json::from_value(vault.clone()).map_err(|e| e.to_string())?;
    own_secrets.check(&object).map_err(|e| e.to_string())?;
    let secret_key = session::get_secret_key().map_err(|e| e.to_string())?;
    validate_slv_object(vault, &secret_key)
}

fn admission_response(review: &Value, own_secrets: &OwnSecrets) -> Value {
    let request = &review["request"];
    let uid = request["uid"].as_str().unwrap_or_default();
    let response = match check_request(request, own_secrets) {
        Ok(()) => json!({"uid": uid, "allowed": true}),
        Err(reason) => json!({
            "uid": uid,
            "allowed": false,
            "status": {"message": reason}
        }),
    };
    json!({
        "apiVersion": "admission.k8s.io/v1",
        "kind": "AdmissionReview",
        "response": response
    })
}

struct Checker {
    own_secrets: OwnSecrets,
    bodies: BodyReader,
    checks: Arc<Semaphore>,
}

impl Checker {
    async fn answer(self: Arc<Self>, body: Incoming) -> Result<Answer, StatusCode> {
        let content = self.bodies.read(body).await?;
        let checks = self.checks.clone().acquire_owned().await;
        // This takes a while for a vault with many values, and others want an answer too.
        let check = tokio::task::spawn_blocking(move || {
            let _permit = checks;
            let review = serde_json::from_slice(&content.bytes);
            review.map(|review| admission_response(&review, &self.own_secrets).to_string())
        });
        match check.await {
            Ok(Ok(review)) => Ok(response(StatusCode::OK, "application/json", review)),
            Ok(Err(_)) => Err(StatusCode::BAD_REQUEST),
            Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
        }
    }
}

fn handler(own_secrets: OwnSecrets) -> Handler {
    let checker = Arc::new(Checker {
        own_secrets,
        bodies: BodyReader::new(MAX_REQUEST, LARGE_REQUESTS),
        checks: Arc::new(Semaphore::new(PARALLEL_CHECKS)),
    });
    Arc::new(move |request| {
        let answer = checker.clone().answer(request.into_body());
        Box::pin(async move {
            let answer = tokio::time::timeout(REQUEST_TIMEOUT, answer).await;
            let answer = answer.unwrap_or(Err(StatusCode::REQUEST_TIMEOUT));
            answer.unwrap_or_else(|status| {
                eprintln!("webhook request: {status}");
                response(status, "text/plain; charset=utf-8", format!("{status}\n"))
            })
        })
    })
}

pub fn bind_listener() -> Result<TcpListener, String> {
    // Bind synchronously so bind failures happen before the server task is
    // spawned and can terminate the operator process.
    let listener = std::net::TcpListener::bind(("0.0.0.0", 9443)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    TcpListener::from_std(listener).map_err(|e| e.to_string())
}

/// Answers as soon as there is a certificate, and always with the latest one.
pub(crate) async fn serve_webhook(
    listener: TcpListener,
    certificate: Certificate,
    own_secrets: OwnSecrets,
    stopping: watch::Receiver<bool>,
) -> Result<(), String> {
    let handler = handler(own_secrets);
    let limits = Limits::default();
    let certificate = Some(certificate);
    server::serve("webhook", listener, certificate, limits, handler, stopping).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::certs::from_files;
    use slv_core::commons;
    use slv_core::crypto::SecretKey;

    #[test]
    fn a_vault_has_to_open_with_the_key_of_the_cluster() {
        let base = crate::testing::fixtures();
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

    async fn serve_webhook_on(listener: TcpListener, cert_dir: &str) -> Result<(), String> {
        let own_secrets = OwnSecrets::new("slv", ["slv".to_string()]);
        let (certificate, stopping) = (from_files(cert_dir, false), watch::channel(false).1);
        serve_webhook(listener, certificate, own_secrets, stopping).await
    }

    #[test]
    fn a_vault_can_always_be_deleted_but_never_replace_our_own_secret() {
        let own_secrets = OwnSecrets::new("slv", ["slv".to_string()]);
        let check = |operation: &str, metadata: Value| {
            let object = json!({
                "apiVersion": "slv.sh/v1", "kind": "SLV", "metadata": metadata, "spec": {}
            });
            check_request(
                &json!({"operation": operation, "object": object}),
                &own_secrets,
            )
        };
        let deleted =
            json!({"name": "x", "namespace": "web", "deletionTimestamp": "2026-12-27T00:00:00Z"});
        assert_eq!(check("UPDATE", deleted), Ok(()));
        assert_eq!(check("DELETE", json!({})), Ok(()));
        let reason = check("CREATE", json!({"name": "slv", "namespace": "slv"})).unwrap_err();
        assert!(reason.contains("another name"), "{reason}");
        let review = json!({"request": {"uid": "u", "operation": "CREATE", "object": {
            "apiVersion": "slv.sh/v1", "kind": "SLV", "metadata": {"name": "slv", "namespace": "slv"}
        }}});
        let response = &admission_response(&review, &own_secrets)["response"];
        assert_eq!(response["allowed"], false);
        assert_eq!(response["uid"], "u");
        assert_eq!(response["status"]["message"], reason);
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
        for (body, status) in [
            ("no review".to_string(), 400),
            ("x".repeat(MAX_REQUEST + 1), 413),
        ] {
            let url = format!("https://localhost:{}/validate", addr.port());
            // The connection may be gone before all of a large request was sent.
            if let Ok(response) = client.post(url).body(body).send().await {
                assert_eq!(response.status().as_u16(), status);
            }
        }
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
        let server = tokio::spawn(async move { serve_webhook_on(listener, &cert_dir).await });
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
