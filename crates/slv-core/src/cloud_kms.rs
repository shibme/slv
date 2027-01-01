//! Cloud KMS clients: AWS SDK (pure Rust), GCP/Azure REST with pure-Rust auth.

use crate::commons::{self, describe};
use crate::download;
use crate::envproviders::ProviderError;
use aws_sdk_kms::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_sts::config::ProvideCredentials;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use rsa::PrivateKey;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{SignatureEncoding, Signer};
use serde_json::{Value, json};
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::Sha256;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

fn aws_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| tokio::runtime::Runtime::new().expect("tokio runtime"))
}

fn aws_region_from_arn(arn: &str) -> String {
    arn.split(':').nth(3).unwrap_or("").to_string()
}

async fn configure_aws(region: &str) -> aws_config::SdkConfig {
    aws_config::defaults(aws_config::BehaviorVersion::latest())
        .region(aws_config::Region::new(region.to_string()))
        .load()
        .await
}

async fn aws_is_configured(cfg: &aws_config::SdkConfig) -> bool {
    let Some(provider) = cfg.credentials_provider() else {
        return false;
    };
    let Ok(creds) = provider.provide_credentials().await else {
        return false;
    };
    if creds.access_key_id().is_empty() {
        return false;
    }
    if creds.secret_access_key().is_empty()
        && creds.session_token().is_none_or(|token| token.is_empty())
    {
        return false;
    }
    aws_sdk_sts::Client::new(cfg)
        .get_caller_identity()
        .send()
        .await
        .is_ok()
}

/// What AWS says about an error. The text of the error itself is not more than "service error".
fn describe_aws_error<E>(error: &SdkError<E>) -> String
where
    E: std::error::Error + ProvideErrorMetadata + 'static,
{
    match (error.code(), error.message()) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        _ => describe(error),
    }
}

async fn explain_aws_error<E>(cfg: &aws_config::SdkConfig, error: &SdkError<E>) -> ProviderError
where
    E: std::error::Error + ProvideErrorMetadata + 'static,
{
    let reason = describe_aws_error(error);
    match aws_is_configured(cfg).await {
        true => ProviderError::Message(reason),
        false => ProviderError::AwsConfiguration(reason),
    }
}

async fn aws_kms_encrypt_with_config(
    cfg: &aws_config::SdkConfig,
    secret_key_bytes: &[u8],
    arn: &str,
) -> Result<(Vec<u8>, String), ProviderError> {
    let client = aws_sdk_kms::Client::new(cfg);
    let key_desc = match client.describe_key().key_id(arn).send().await {
        Ok(desc) => desc,
        Err(err) => {
            return Err(explain_aws_error(cfg, &err).await);
        }
    };
    let algorithms = key_desc
        .key_metadata()
        .map(|meta| meta.encryption_algorithms().to_vec())
        .unwrap_or_default();
    let Some(selected) = algorithms.last().cloned() else {
        return Err(ProviderError::Message(
            "no encryption algorithms found for AWS KMS key".to_string(),
        ));
    };
    let algorithm = selected.as_str().to_string();
    let result = client
        .encrypt()
        .key_id(arn)
        .plaintext(aws_sdk_kms::primitives::Blob::new(secret_key_bytes))
        .encryption_algorithm(selected)
        .send()
        .await
        .map_err(|error| ProviderError::Message(describe_aws_error(&error)))?;
    let blob = result
        .ciphertext_blob()
        .ok_or_else(|| ProviderError::Message("missing AWS KMS ciphertext".to_string()))?;
    Ok((blob.as_ref().to_vec(), algorithm))
}

pub(crate) fn aws_kms_encrypt(
    secret_key_bytes: &[u8],
    arn: &str,
) -> Result<(Vec<u8>, String), ProviderError> {
    let region = aws_region_from_arn(arn);
    aws_runtime().block_on(async move {
        let cfg = configure_aws(&region).await;
        aws_kms_encrypt_with_config(&cfg, secret_key_bytes, arn).await
    })
}

async fn aws_kms_decrypt_with_config(
    cfg: &aws_config::SdkConfig,
    ciphertext: &[u8],
    arn: &str,
    algorithm: &str,
) -> Result<Vec<u8>, ProviderError> {
    let client = aws_sdk_kms::Client::new(cfg);
    let algorithm_enum = aws_sdk_kms::types::EncryptionAlgorithmSpec::from(algorithm);
    let result = client
        .decrypt()
        .ciphertext_blob(aws_sdk_kms::primitives::Blob::new(ciphertext))
        .key_id(arn)
        .encryption_algorithm(algorithm_enum)
        .send()
        .await;
    match result {
        Ok(output) => output
            .plaintext()
            .map(|blob| blob.as_ref().to_vec())
            .ok_or_else(|| ProviderError::Message("missing AWS KMS plaintext".to_string())),
        Err(err) => Err(explain_aws_error(cfg, &err).await),
    }
}

pub(crate) fn aws_kms_decrypt(
    ciphertext: &[u8],
    arn: &str,
    algorithm: &str,
) -> Result<Vec<u8>, ProviderError> {
    let region = aws_region_from_arn(arn);
    aws_runtime().block_on(async move {
        let cfg = configure_aws(&region).await;
        aws_kms_decrypt_with_config(&cfg, ciphertext, arn, algorithm).await
    })
}

fn new_client() -> Result<reqwest::blocking::Client, String> {
    download::new_client(reqwest::blocking::Client::builder())
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn form_post_with_auth(
    client: &reqwest::blocking::Client,
    url: &str,
    fields: &[(&str, &str)],
    basic_auth: Option<(&str, &str)>,
) -> Result<Value, String> {
    let body = fields
        .iter()
        .map(|(key, value)| format!("{}={}", percent_encode(key), percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let mut request = client
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body);
    if let Some((username, password)) = basic_auth {
        request = request.basic_auth(username, Some(password));
    }
    let response = request.send().map_err(|e| describe(&e))?;
    let status = response.status();
    let value: Value = response.json().map_err(|e| describe(&e))?;
    if !status.is_success() {
        return Err(format!("token request failed ({status}): {value}"));
    }
    Ok(value)
}

fn form_post(
    client: &reqwest::blocking::Client,
    url: &str,
    fields: &[(&str, &str)],
) -> Result<Value, String> {
    form_post_with_auth(client, url, fields, None)
}

fn cached_token<F: FnOnce() -> Result<(String, Instant), String>>(
    cache: &'static OnceLock<Mutex<Option<(String, Instant)>>>,
    fetch: F,
) -> Result<String, String> {
    let cache = cache.get_or_init(|| Mutex::new(None));
    if let Some((token, expiry)) = cache.lock().expect("token cache").as_ref()
        && Instant::now() + Duration::from_secs(30) < *expiry
    {
        return Ok(token.clone());
    }
    let (token, expiry) = fetch()?;
    *cache.lock().expect("token cache") = Some((token.clone(), expiry));
    Ok(token)
}

const GCP_KMS_SCOPE: &str = "https://www.googleapis.com/auth/cloudkms";

fn google_well_known_adc_path() -> Option<String> {
    if cfg!(windows) {
        let appdata = std::env::var("APPDATA").ok().filter(|v| !v.is_empty())?;
        Some(format!(
            "{appdata}\\gcloud\\application_default_credentials.json"
        ))
    } else {
        let home = std::env::var("HOME").ok().filter(|v| !v.is_empty())?;
        Some(format!(
            "{home}/.config/gcloud/application_default_credentials.json"
        ))
    }
}

fn google_private_key_from_pem(key_pem: &str) -> Result<PrivateKey, String> {
    PrivateKey::from_pkcs8_pem(key_pem)
        .or_else(|_| PrivateKey::from_pkcs1_pem(key_pem))
        .map_err(|e| format!("invalid service account private key: {e}"))
}

fn google_impersonate_token(
    client: &reqwest::blocking::Client,
    impersonation_url: &str,
    source_token: &str,
    scope: &str,
    delegates: Option<&Vec<Value>>,
    lifetime_seconds: Option<u64>,
) -> Result<(String, Instant), String> {
    let lifetime = lifetime_seconds
        .map(|seconds| format!("{seconds}s"))
        .unwrap_or_else(|| "3600s".to_string());
    let mut body = json!({
        "scope": [scope],
        "lifetime": lifetime
    });
    if let Some(delegates) = delegates {
        body["delegates"] = Value::Array(delegates.clone());
    }
    let impersonation = client
        .post(impersonation_url)
        .bearer_auth(source_token)
        .json(&body)
        .send()
        .map_err(|e| format!("failed to impersonate service account: {e}"))?;
    let status = impersonation.status();
    let value: Value = impersonation
        .json()
        .map_err(|e| format!("invalid impersonation response: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "service account impersonation failed ({status}): {value}"
        ));
    }
    let token = value["accessToken"]
        .as_str()
        .or_else(|| value["access_token"].as_str())
        .ok_or_else(|| format!("missing accessToken in impersonation response: {value}"))?
        .to_string();
    let expires_at = value["expireTime"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| {
            let secs = (dt.timestamp() - Utc::now().timestamp()).max(0) as u64;
            Instant::now() + Duration::from_secs(secs)
        })
        .unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
    Ok((token, expires_at))
}

fn google_credentials_token(
    data: &Value,
    client: &reqwest::blocking::Client,
    scope: &str,
) -> Result<(String, Instant), String> {
    let cred_type = data["type"].as_str().unwrap_or("");
    match cred_type {
        "service_account" | "gdch_service_account" => {
            let client_email = data["client_email"]
                .as_str()
                .ok_or_else(|| "missing client_email".to_string())?;
            let token_uri = data["token_uri"]
                .as_str()
                .unwrap_or("https://oauth2.googleapis.com/token");
            let key_pem = data["private_key"]
                .as_str()
                .ok_or_else(|| "missing private_key".to_string())?;
            let private_key = google_private_key_from_pem(key_pem)?;
            let now = Utc::now().timestamp();
            let header = URL_SAFE_NO_PAD.encode(json!({"alg":"RS256","typ":"JWT"}).to_string());
            let claims = URL_SAFE_NO_PAD.encode(
                json!({
                    "iss": client_email,
                    "scope": scope,
                    "aud": token_uri,
                    "iat": now,
                    "exp": now + 3600
                })
                .to_string(),
            );
            let signing_input = format!("{header}.{claims}");
            let signing_key = SigningKey::<Sha256>::new(private_key);
            let signature = signing_key.sign(signing_input.as_bytes());
            let assertion = format!(
                "{signing_input}.{}",
                URL_SAFE_NO_PAD.encode(signature.to_bytes())
            );
            let response = form_post(
                client,
                token_uri,
                &[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                    ("assertion", assertion.as_str()),
                ],
            )?;
            let token = response["access_token"]
                .as_str()
                .ok_or_else(|| format!("missing access_token in token response: {response}"))?
                .to_string();
            let expires_in = response["expires_in"].as_u64().unwrap_or(3600);
            Ok((token, Instant::now() + Duration::from_secs(expires_in)))
        }
        "authorized_user" => {
            let token_uri = data["token_uri"]
                .as_str()
                .unwrap_or("https://oauth2.googleapis.com/token");
            let client_id = data["client_id"].as_str().unwrap_or("");
            let client_secret = data["client_secret"].as_str().unwrap_or("");
            let refresh_token = data["refresh_token"]
                .as_str()
                .ok_or_else(|| "missing refresh_token".to_string())?;
            let response = form_post(
                client,
                token_uri,
                &[
                    ("grant_type", "refresh_token"),
                    ("client_id", client_id),
                    ("client_secret", client_secret),
                    ("refresh_token", refresh_token),
                ],
            )?;
            let token = response["access_token"]
                .as_str()
                .ok_or_else(|| format!("missing access_token in token response: {response}"))?
                .to_string();
            let expires_in = response["expires_in"].as_u64().unwrap_or(3600);
            Ok((token, Instant::now() + Duration::from_secs(expires_in)))
        }
        "external_account" => google_external_account_token_with_scope(data, client, scope),
        "external_account_authorized_user" => {
            let token_url = data["token_url"]
                .as_str()
                .unwrap_or("https://sts.googleapis.com/v1/oauthtoken");
            let client_id = data["client_id"].as_str().ok_or_else(|| {
                "missing client_id in external_account_authorized_user credentials".to_string()
            })?;
            let client_secret = data["client_secret"].as_str().ok_or_else(|| {
                "missing client_secret in external_account_authorized_user credentials".to_string()
            })?;
            let refresh_token = data["refresh_token"].as_str().ok_or_else(|| {
                "missing refresh_token in external_account_authorized_user credentials".to_string()
            })?;
            let response = form_post_with_auth(
                client,
                token_url,
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh_token),
                ],
                Some((client_id, client_secret)),
            )?;
            let token = response["access_token"]
                .as_str()
                .ok_or_else(|| format!("missing access_token in refresh response: {response}"))?
                .to_string();
            let expires_in = response["expires_in"].as_u64().unwrap_or(3600);
            Ok((token, Instant::now() + Duration::from_secs(expires_in)))
        }
        "impersonated_service_account" => {
            let impersonation_url = data["service_account_impersonation_url"]
                .as_str()
                .ok_or_else(|| {
                    "missing 'service_account_impersonation_url' in credentials".to_string()
                })?;
            let source = &data["source_credentials"];
            if !source.is_object() {
                return Err("missing 'source_credentials' in credentials".to_string());
            }
            let (source_token, _) = google_credentials_token(source, client, scope)?;
            google_impersonate_token(
                client,
                impersonation_url,
                &source_token,
                scope,
                data["delegates"].as_array(),
                data["service_account_impersonation"]["token_lifetime_seconds"].as_u64(),
            )
        }
        "" => Err("missing 'type' field in credentials".to_string()),
        other => Err(format!("unsupported GCP credentials type: {other}")),
    }
}

fn google_service_account_token(path: &str) -> Result<(String, Instant), String> {
    let data: Value = serde_json::from_str(
        &std::fs::read_to_string(path).map_err(|e| format!("failed to read ADC file: {e}"))?,
    )
    .map_err(|e| format!("invalid ADC JSON: {e}"))?;
    google_credentials_token(&data, &new_client()?, GCP_KMS_SCOPE)
}

fn google_external_subject_token(
    client: &reqwest::blocking::Client,
    source: &Value,
) -> Result<String, String> {
    if let Some(executable) = source.get("executable") {
        let command = executable["command"]
            .as_str()
            .ok_or_else(|| "external account executable command is missing".to_string())?;
        let output = Command::new(command)
            .args(
                executable["args"]
                    .as_array()
                    .map(|args| args.iter().filter_map(Value::as_str).collect::<Vec<_>>())
                    .unwrap_or_default(),
            )
            .output()
            .map_err(|e| format!("failed to execute external account credential source: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "external account executable failed with status {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let raw = String::from_utf8(output.stdout)
            .map_err(|_| "external account executable output is not UTF-8".to_string())?;
        let format_type = source["format"]["type"].as_str().unwrap_or("text");
        return match format_type {
            "json" => {
                let field = source["format"]["field_name"]
                    .as_str()
                    .unwrap_or("access_token");
                let value: Value = serde_json::from_str(&raw)
                    .map_err(|e| format!("invalid external account subject token JSON: {e}"))?;
                value[field].as_str().map(|s| s.to_string()).ok_or_else(|| {
                    format!("external account subject token JSON missing field {field}")
                })
            }
            _ => Ok(raw.trim().to_string()),
        };
    }
    let raw = if let Some(file) = source["file"].as_str() {
        std::fs::read_to_string(file)
            .map_err(|e| format!("failed to read external account credential source: {e}"))?
    } else if let Some(url) = source["url"].as_str() {
        let mut request = client.get(url);
        if let Some(headers) = source["headers"].as_object() {
            for (key, value) in headers {
                if let Some(value) = value.as_str() {
                    request = request.header(key, value);
                }
            }
        }
        let response = request
            .send()
            .map_err(|e| format!("failed to fetch external account subject token: {e}"))?;
        let status = response.status();
        let text = response
            .text()
            .map_err(|e| format!("failed to read external account subject token: {e}"))?;
        if !status.is_success() {
            return Err(format!(
                "external account subject token request failed ({status}): {text}"
            ));
        }
        text
    } else {
        return Err(
            "external_account credential_source requires a file, url, or executable source"
                .to_string(),
        );
    };
    let format_type = source["format"]["type"].as_str().unwrap_or("text");
    match format_type {
        "json" => {
            let field = source["format"]["field_name"]
                .as_str()
                .unwrap_or("access_token");
            let value: Value = serde_json::from_str(&raw)
                .map_err(|e| format!("invalid external account subject token JSON: {e}"))?;
            value[field]
                .as_str()
                .map(|s| s.to_string())
                .ok_or_else(|| format!("external account subject token JSON missing field {field}"))
        }
        _ => Ok(raw.trim().to_string()),
    }
}

fn google_external_account_token_with_scope(
    data: &Value,
    client: &reqwest::blocking::Client,
    scope: &str,
) -> Result<(String, Instant), String> {
    let audience = data["audience"]
        .as_str()
        .ok_or_else(|| "missing audience in external_account credentials".to_string())?;
    let subject_token_type = data["subject_token_type"]
        .as_str()
        .ok_or_else(|| "missing subject_token_type in external_account credentials".to_string())?;
    let token_url = data["token_url"]
        .as_str()
        .ok_or_else(|| "missing token_url in external_account credentials".to_string())?;
    let subject_token = google_external_subject_token(client, &data["credential_source"])?;
    let mut fields = vec![
        (
            "grant_type",
            "urn:ietf:params:oauth:grant-type:token-exchange",
        ),
        ("audience", audience),
        ("scope", scope),
        (
            "requested_token_type",
            "urn:ietf:params:oauth:token-type:access_token",
        ),
        ("subject_token_type", subject_token_type),
        ("subject_token", subject_token.as_str()),
    ];
    if let Some(user_project) = data["workforce_pool_user_project"].as_str() {
        fields.push(("options", user_project));
    }
    let response = form_post_with_auth(
        client,
        token_url,
        &fields,
        data["client_id"]
            .as_str()
            .zip(data["client_secret"].as_str()),
    )?;
    let external_token = response["access_token"]
        .as_str()
        .ok_or_else(|| format!("missing access_token in STS response: {response}"))?
        .to_string();
    let expires_in = response["expires_in"].as_u64().unwrap_or(3600);
    let Some(impersonation_url) = data["service_account_impersonation_url"].as_str() else {
        return Ok((
            external_token,
            Instant::now() + Duration::from_secs(expires_in),
        ));
    };
    google_impersonate_token(
        client,
        impersonation_url,
        &external_token,
        scope,
        data["delegates"].as_array(),
        data["service_account_impersonation"]["token_lifetime_seconds"].as_u64(),
    )
}

#[cfg(test)]
fn google_external_account_token(
    data: &Value,
    client: &reqwest::blocking::Client,
) -> Result<(String, Instant), String> {
    let scope = data["scope"].as_str().unwrap_or(GCP_KMS_SCOPE);
    google_external_account_token_with_scope(data, client, scope)
}

fn google_metadata_token_with_scope(scope: &str) -> Result<(String, Instant), String> {
    let host = std::env::var("GCE_METADATA_HOST")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "metadata.google.internal".to_string());
    let client = new_client()?;
    let response = client
        .get(format!(
            "http://{host}/computeMetadata/v1/instance/service-accounts/default/token?scopes={}",
            percent_encode(scope)
        ))
        .header("Metadata-Flavor", "Google")
        .timeout(Duration::from_secs(2))
        .send()
        .map_err(|e| {
            format!(
                "there are no credentials for Google Cloud: GOOGLE_APPLICATION_CREDENTIALS is not set, nobody has signed in with `gcloud auth application-default login`, and this machine has no metadata server: {}",
                describe(&e)
            )
        })?;
    let status = response.status();
    let value: Value = response
        .json()
        .map_err(|e| format!("invalid GCP metadata token response: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "GCP metadata token request failed ({status}): {value}"
        ));
    }
    let token = value["access_token"]
        .as_str()
        .ok_or_else(|| format!("missing access_token in metadata response: {value}"))?
        .to_string();
    let expires_in = value["expires_in"].as_u64().unwrap_or(0);
    if expires_in == 0 {
        return Err(format!(
            "incomplete token received from GCP metadata: {value}"
        ));
    }
    Ok((token, Instant::now() + Duration::from_secs(expires_in)))
}

pub(crate) fn google_access_token() -> Result<String, String> {
    static CACHE: OnceLock<Mutex<Option<(String, Instant)>>> = OnceLock::new();
    cached_token(&CACHE, || {
        if let Ok(path) = std::env::var("GOOGLE_APPLICATION_CREDENTIALS")
            && !path.is_empty()
        {
            return google_service_account_token(&path);
        }
        if let Some(path) = google_well_known_adc_path()
            && std::path::Path::new(&path).exists()
        {
            return google_service_account_token(&path);
        }
        google_metadata_token_with_scope(GCP_KMS_SCOPE)
    })
}

fn gcp_kms_call(
    base_url: &str,
    token: &str,
    resource_name: &str,
    operation: &str,
    body: &Value,
) -> Result<Value, ProviderError> {
    let client = new_client().map_err(ProviderError::Message)?;
    let response = client
        .post(format!(
            "{}/{}:{}",
            base_url.trim_end_matches('/'),
            resource_name,
            operation
        ))
        .bearer_auth(token)
        .json(body)
        .send()
        .map_err(|e| ProviderError::Message(describe(&e)))?;
    let status = response.status();
    let value: Value = response
        .json()
        .map_err(|e| ProviderError::Message(describe(&e)))?;
    if !status.is_success() {
        return Err(ProviderError::Message(value.to_string()));
    }
    Ok(value)
}

pub(crate) fn gcp_kms_encrypt(
    base_url: &str,
    token: &str,
    resource_name: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, ProviderError> {
    let value = gcp_kms_call(
        base_url,
        token,
        resource_name,
        "encrypt",
        &json!({"plaintext": STANDARD.encode(plaintext)}),
    )?;
    let ciphertext = value["ciphertext"]
        .as_str()
        .ok_or_else(|| ProviderError::Message("missing GCP ciphertext".to_string()))?;
    STANDARD
        .decode(ciphertext)
        .map_err(|e| ProviderError::Message(e.to_string()))
}

pub(crate) fn gcp_kms_decrypt(
    base_url: &str,
    token: &str,
    resource_name: &str,
    ciphertext: &[u8],
    symmetric: bool,
) -> Result<Vec<u8>, ProviderError> {
    let operation = if symmetric {
        "decrypt"
    } else {
        "asymmetricDecrypt"
    };
    let value = gcp_kms_call(
        base_url,
        token,
        resource_name,
        operation,
        &json!({"ciphertext": STANDARD.encode(ciphertext)}),
    )?;
    let plaintext = value["plaintext"]
        .as_str()
        .ok_or_else(|| ProviderError::Message("missing GCP plaintext".to_string()))?;
    STANDARD
        .decode(plaintext)
        .map_err(|e| ProviderError::Message(e.to_string()))
}

const GCP_KMS_BASE_URL: &str = "https://cloudkms.googleapis.com/v1";

pub(crate) fn gcp_kms_encrypt_default(
    resource_name: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, ProviderError> {
    let token = google_access_token().map_err(ProviderError::Message)?;
    gcp_kms_encrypt(GCP_KMS_BASE_URL, &token, resource_name, plaintext)
}

pub(crate) fn gcp_kms_decrypt_default(
    resource_name: &str,
    ciphertext: &[u8],
    symmetric: bool,
) -> Result<Vec<u8>, ProviderError> {
    let token = google_access_token().map_err(ProviderError::Message)?;
    gcp_kms_decrypt(
        GCP_KMS_BASE_URL,
        &token,
        resource_name,
        ciphertext,
        symmetric,
    )
}

fn azure_expiry_from_unix(ts: i64) -> Instant {
    let secs = (ts - Utc::now().timestamp()).max(0) as u64;
    Instant::now() + Duration::from_secs(secs)
}

fn parse_azure_cli_token(body: &str) -> Result<(String, Instant), String> {
    let value: Value =
        serde_json::from_str(body).map_err(|e| format!("invalid Azure CLI token response: {e}"))?;
    let token = value["accessToken"]
        .as_str()
        .ok_or_else(|| format!("missing accessToken in Azure CLI response: {value}"))?
        .to_string();
    if let Some(ts) = value["expires_on"].as_i64().filter(|ts| *ts != 0) {
        return Ok((token, azure_expiry_from_unix(ts)));
    }
    let expires_on = value["expiresOn"]
        .as_str()
        .ok_or_else(|| "missing expiration time in Azure CLI response".to_string())?;
    let naive = NaiveDateTime::parse_from_str(expires_on, "%Y-%m-%d %H:%M:%S%.f")
        .map_err(|e| format!("error parsing token expiration time {expires_on:?}: {e}"))?;
    let local = Local
        .from_local_datetime(&naive)
        .single()
        .ok_or_else(|| format!("ambiguous token expiration time {expires_on:?}"))?;
    Ok((token, azure_expiry_from_unix(local.timestamp())))
}

fn parse_azd_token(body: &str) -> Result<(String, Instant), String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|e| format!("invalid Azure Developer CLI token response: {e}"))?;
    let token = value["token"]
        .as_str()
        .ok_or_else(|| format!("missing token in Azure Developer CLI response: {value}"))?
        .to_string();
    let expires_on = value["expiresOn"]
        .as_str()
        .ok_or_else(|| "missing expiresOn in Azure Developer CLI response".to_string())?;
    let parsed = DateTime::parse_from_rfc3339(expires_on)
        .or_else(|_| {
            NaiveDateTime::parse_from_str(expires_on, "%Y-%m-%dT%H:%M:%SZ")
                .map(|naive| naive.and_utc().fixed_offset())
        })
        .map_err(|e| format!("error parsing token expiration time {expires_on:?}: {e}"))?;
    Ok((token, azure_expiry_from_unix(parsed.timestamp())))
}

fn parse_azure_powershell_token(body: &str) -> Result<(String, Instant), String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|e| format!("invalid Azure PowerShell token response: {e}"))?;
    let token = value["Token"]
        .as_str()
        .or_else(|| value["token"].as_str())
        .ok_or_else(|| format!("missing Token in Azure PowerShell response: {value}"))?
        .to_string();
    let expires_on = value["ExpiresOn"]
        .as_i64()
        .or_else(|| {
            value["ExpiresOn"]
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
        })
        .ok_or_else(|| "missing ExpiresOn in Azure PowerShell response".to_string())?;
    Ok((token, azure_expiry_from_unix(expires_on)))
}

fn run_azure_token_command(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(commons::program(program))
        .args(args)
        .output()
        .map_err(|e| format!("failed to execute {program}: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{program} failed with status {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn azure_cli_token_with_program(program: &str) -> Result<(String, Instant), String> {
    let mut args = vec![
        "account",
        "get-access-token",
        "-o",
        "json",
        "--resource",
        "https://vault.azure.net",
    ];
    let tenant = std::env::var("AZURE_TENANT_ID").unwrap_or_default();
    if !tenant.is_empty() {
        args.push("--tenant");
        args.push(tenant.as_str());
    }
    let output = run_azure_token_command(program, &args)?;
    parse_azure_cli_token(&output)
}

fn azure_azd_token_with_program(program: &str) -> Result<(String, Instant), String> {
    let mut args = vec![
        "auth",
        "token",
        "-o",
        "json",
        "--no-prompt",
        "--scope",
        "https://vault.azure.net/.default",
    ];
    let tenant = std::env::var("AZURE_TENANT_ID").unwrap_or_default();
    if !tenant.is_empty() {
        args.push("--tenant-id");
        args.push(tenant.as_str());
    }
    let output = run_azure_token_command(program, &args)?;
    parse_azd_token(&output)
}

fn powershell_script(tenant: &str) -> String {
    format!(
        r#"
$ErrorActionPreference = 'Stop'
[version]$minimumVersion = '2.2.0'
$mod = Import-Module Az.Accounts -MinimumVersion $minimumVersion -PassThru -ErrorAction SilentlyContinue
if (-not $mod) {{
    Write-Error 'Az.Accounts module not found'
}}
$params = @{{
    ResourceUrl = 'https://vault.azure.net'
    WarningAction = 'Ignore'
}}
if ($mod.Version -ge [version]'2.17.0' -and $mod.Version -lt [version]'5.0.0') {{
    $params['AsSecureString'] = $true
}}
$tenantId = '{tenant}'
if ($tenantId.Length -gt 0) {{
    $params['TenantId'] = $tenantId
}}
$token = Get-AzAccessToken @params
$plainToken = $token.Token
if ($token.Token -is [System.Security.SecureString]) {{
    $ssPtr = [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($token.Token)
    try {{
        $plainToken = [System.Runtime.InteropServices.Marshal]::PtrToStringBSTR($ssPtr)
    }} finally {{
        [System.Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ssPtr)
    }}
}}
$customToken = [pscustomobject]@{{
    Token = $plainToken
    ExpiresOn = $token.ExpiresOn.ToUnixTimeSeconds()
}}
return ($customToken | ConvertTo-Json)
"#
    )
}

fn base64_utf16le(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    STANDARD.encode(bytes)
}

fn azure_powershell_token_with_program(program: &str) -> Result<(String, Instant), String> {
    let tenant = std::env::var("AZURE_TENANT_ID").unwrap_or_default();
    let encoded = base64_utf16le(&powershell_script(&tenant));
    let output = run_azure_token_command(
        program,
        &[
            "-NoProfile",
            "-NonInteractive",
            "-OutputFormat",
            "Text",
            "-EncodedCommand",
            encoded.as_str(),
        ],
    )?;
    parse_azure_powershell_token(&output)
}

fn powershell_program() -> &'static str {
    if cfg!(target_os = "windows") {
        if Command::new("pwsh.exe").arg("-Version").output().is_ok() {
            "pwsh.exe"
        } else {
            "powershell.exe"
        }
    } else {
        "pwsh"
    }
}

const AZURE_VAULT_SCOPE: &str = "https://vault.azure.net/.default";
const AZURE_VAULT_RESOURCE: &str = "https://vault.azure.net";
const AZURE_DEFAULT_AUTHORITY: &str = "https://login.microsoftonline.com";

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}

fn azure_authority_host() -> String {
    env_nonempty("AZURE_AUTHORITY_HOST")
        .unwrap_or_else(|| AZURE_DEFAULT_AUTHORITY.to_string())
        .trim_end_matches('/')
        .to_string()
}

fn azure_token_url_with_authority(authority: &str, tenant: &str) -> String {
    format!(
        "{}/{tenant}/oauth2/v2.0/token",
        authority.trim_end_matches('/')
    )
}

fn azure_token_url(tenant: &str) -> String {
    azure_token_url_with_authority(&azure_authority_host(), tenant)
}

fn parse_azure_oauth_response(value: &Value, label: &str) -> Result<(String, Instant), String> {
    let token = value["access_token"]
        .as_str()
        .ok_or_else(|| format!("missing access_token in {label} response: {value}"))?
        .to_string();
    let expires_in = value["expires_in"].as_i64().unwrap_or(3600).max(0) as u64;
    Ok((token, Instant::now() + Duration::from_secs(expires_in)))
}

struct AzureCertificateMaterial {
    leaf_der: Vec<u8>,
    chain: Vec<Vec<u8>>,
    private_key: PrivateKey,
}

fn parse_azure_certificate_pem(
    pem_data: &str,
    password: &str,
) -> Result<AzureCertificateMaterial, String> {
    if !password.is_empty() {
        return Err(
            "encrypted certificate files are not supported; use an unencrypted PEM certificate and key"
                .to_string(),
        );
    }
    let blocks =
        pem::parse_many(pem_data).map_err(|e| format!("failed to parse certificate file: {e}"))?;
    let chain: Vec<Vec<u8>> = blocks
        .iter()
        .filter(|block| block.tag() == "CERTIFICATE")
        .map(|block| block.contents().to_vec())
        .collect();
    let leaf_der = chain
        .first()
        .cloned()
        .ok_or_else(|| "certificate file does not contain a CERTIFICATE block".to_string())?;
    let key_block = blocks
        .iter()
        .find(|block| block.tag() == "PRIVATE KEY" || block.tag() == "RSA PRIVATE KEY")
        .ok_or_else(|| {
            if blocks
                .iter()
                .any(|block| block.tag() == "ENCRYPTED PRIVATE KEY")
            {
                "encrypted private keys are not supported; use an unencrypted PEM private key"
                    .to_string()
            } else {
                "certificate file does not contain an RSA private key".to_string()
            }
        })?;
    let private_key = if key_block.tag() == "PRIVATE KEY" {
        PrivateKey::from_pkcs8_der(key_block.contents())
            .map_err(|e| format!("failed to parse certificate private key: {e}"))?
    } else {
        PrivateKey::from_pkcs1_der(key_block.contents())
            .map_err(|e| format!("failed to parse certificate private key: {e}"))?
    };
    Ok(AzureCertificateMaterial {
        leaf_der,
        chain,
        private_key,
    })
}

fn azure_send_certificate_chain() -> bool {
    env_nonempty("AZURE_CLIENT_SEND_CERTIFICATE_CHAIN")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
}

fn azure_certificate_assertion(
    client_id: &str,
    token_url: &str,
    certificate: &AzureCertificateMaterial,
    send_chain: bool,
) -> Result<String, String> {
    let now = Utc::now().timestamp();
    let thumbprint = URL_SAFE_NO_PAD.encode(Sha1::digest(&certificate.leaf_der));
    let mut header = json!({
        "alg": "RS256",
        "typ": "JWT",
        "x5t": thumbprint
    });
    if send_chain {
        header["x5c"] = json!(
            certificate
                .chain
                .iter()
                .map(|der| STANDARD.encode(der))
                .collect::<Vec<_>>()
        );
    }
    let claims = json!({
        "aud": token_url,
        "iss": client_id,
        "sub": client_id,
        "jti": format!("{}-{}", now, std::process::id()),
        "nbf": now,
        "exp": now + 600
    });
    let header_b64 = URL_SAFE_NO_PAD.encode(header.to_string());
    let claims_b64 = URL_SAFE_NO_PAD.encode(claims.to_string());
    let signing_input = format!("{header_b64}.{claims_b64}");
    let signing_key = SigningKey::<Sha256>::new(certificate.private_key.clone());
    let signature = signing_key.sign(signing_input.as_bytes());
    Ok(format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

fn azure_environment_token(
    client: &reqwest::blocking::Client,
    token_url: &str,
    client_id: &str,
) -> Result<(String, Instant), String> {
    if let Some(secret) = env_nonempty("AZURE_CLIENT_SECRET") {
        let response = form_post(
            client,
            token_url,
            &[
                ("grant_type", "client_credentials"),
                ("client_id", client_id),
                ("client_secret", secret.as_str()),
                ("scope", AZURE_VAULT_SCOPE),
            ],
        )?;
        return parse_azure_oauth_response(&response, "Azure client secret");
    }
    if let Some(cert_path) = env_nonempty("AZURE_CLIENT_CERTIFICATE_PATH") {
        let cert_data = std::fs::read_to_string(&cert_path)
            .map_err(|e| format!("failed to read certificate file \"{cert_path}\": {e}"))?;
        let password = env_nonempty("AZURE_CLIENT_CERTIFICATE_PASSWORD").unwrap_or_default();
        let certificate = parse_azure_certificate_pem(&cert_data, &password)?;
        let assertion = azure_certificate_assertion(
            client_id,
            token_url,
            &certificate,
            azure_send_certificate_chain(),
        )?;
        let response = form_post(
            client,
            token_url,
            &[
                ("grant_type", "client_credentials"),
                ("client_id", client_id),
                (
                    "client_assertion_type",
                    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                ),
                ("client_assertion", assertion.as_str()),
                ("scope", AZURE_VAULT_SCOPE),
            ],
        )?;
        return parse_azure_oauth_response(&response, "Azure client certificate");
    }
    if let Some(username) = env_nonempty("AZURE_USERNAME") {
        let password = env_nonempty("AZURE_PASSWORD")
            .ok_or_else(|| "no value for AZURE_PASSWORD".to_string())?;
        let response = form_post(
            client,
            token_url,
            &[
                ("grant_type", "password"),
                ("client_id", client_id),
                ("username", username.as_str()),
                ("password", password.as_str()),
                ("scope", AZURE_VAULT_SCOPE),
            ],
        )?;
        return parse_azure_oauth_response(&response, "Azure username/password");
    }
    Err(
        "incomplete environment variable configuration. Only AZURE_TENANT_ID and AZURE_CLIENT_ID are set"
            .to_string(),
    )
}

fn azure_workload_identity_token(
    client: &reqwest::blocking::Client,
    token_url: &str,
    client_id: &str,
    federated_file: &str,
) -> Result<(String, Instant), String> {
    let assertion = std::fs::read_to_string(federated_file)
        .map_err(|e| format!("failed to read federated token file: {e}"))?;
    let response = form_post(
        client,
        token_url,
        &[
            ("grant_type", "client_credentials"),
            ("client_id", client_id),
            (
                "client_assertion_type",
                "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
            ),
            ("client_assertion", assertion.trim()),
            ("scope", AZURE_VAULT_SCOPE),
        ],
    )?;
    parse_azure_oauth_response(&response, "Azure workload identity")
}

fn azure_managed_identity_query(base: &str, api_version: &str, client_id: Option<&str>) -> String {
    let mut url = format!(
        "{}?api-version={}&resource={}",
        base.trim_end_matches('?').trim_end_matches('/'),
        percent_encode(api_version),
        percent_encode(AZURE_VAULT_RESOURCE)
    );
    if let Some(client_id) = client_id.filter(|value| !value.is_empty()) {
        url.push_str("&client_id=");
        url.push_str(&percent_encode(client_id));
    }
    url
}

fn parse_managed_identity_response(value: &Value) -> Result<(String, Instant), String> {
    let token = value["access_token"]
        .as_str()
        .ok_or_else(|| format!("missing access_token in managed identity response: {value}"))?
        .to_string();
    let expires_on = value["expires_on"]
        .as_str()
        .and_then(|s| s.parse::<i64>().ok())
        .or_else(|| value["expires_on"].as_i64())
        .map(|timestamp| {
            if timestamp.abs() > 10_000_000_000 {
                timestamp / 1000
            } else {
                timestamp
            }
        })
        .map(azure_expiry_from_unix)
        .or_else(|| {
            value["expires_in"]
                .as_i64()
                .map(|seconds| Instant::now() + Duration::from_secs(seconds.max(0) as u64))
        })
        .unwrap_or_else(|| Instant::now() + Duration::from_secs(3000));
    Ok((token, expires_on))
}

fn azure_managed_identity_token(
    client: &reqwest::blocking::Client,
) -> Result<(String, Instant), String> {
    let client_id = env_nonempty("AZURE_CLIENT_ID");
    let (url, header, send_metadata) = if let Some(endpoint) = env_nonempty("MSI_ENDPOINT") {
        (
            azure_managed_identity_query(&endpoint, "2017-09-01", client_id.as_deref()),
            env_nonempty("MSI_SECRET").map(|value| ("Secret", value)),
            false,
        )
    } else if let Some(endpoint) = env_nonempty("IDENTITY_ENDPOINT") {
        if let Some(header) = env_nonempty("IDENTITY_HEADER") {
            (
                azure_managed_identity_query(&endpoint, "2019-08-01", client_id.as_deref()),
                Some(("X-IDENTITY-HEADER", header)),
                false,
            )
        } else if env_nonempty("IDENTITY_SERVER_THUMBPRINT").is_some() {
            return Err("Service Fabric managed identity is not supported".to_string());
        } else {
            (
                azure_managed_identity_query(&endpoint, "2019-08-01", client_id.as_deref()),
                None,
                false,
            )
        }
    } else if let Some(host) = env_nonempty("AZURE_POD_IDENTITY_AUTHORITY_HOST") {
        let base = format!(
            "{}/metadata/identity/oauth2/token",
            host.trim_end_matches('/')
        );
        (
            azure_managed_identity_query(&base, "2018-02-01", client_id.as_deref()),
            None,
            true,
        )
    } else if let Some(endpoint) = env_nonempty("IMDS_ENDPOINT") {
        let base = if endpoint.contains("/metadata/identity") {
            endpoint
        } else {
            format!(
                "{}/metadata/identity/oauth2/token",
                endpoint.trim_end_matches('/')
            )
        };
        (
            azure_managed_identity_query(&base, "2020-06-01", client_id.as_deref()),
            None,
            true,
        )
    } else {
        (
            azure_managed_identity_query(
                "http://169.254.169.254/metadata/identity/oauth2/token",
                "2018-02-01",
                client_id.as_deref(),
            ),
            None,
            true,
        )
    };
    let mut request = client.get(&url).timeout(Duration::from_secs(2));
    if send_metadata {
        request = request.header("Metadata", "true");
    }
    if let Some((name, value)) = header {
        request = request.header(name, value);
    }
    let response = request.send().map_err(|e| {
        format!(
            "failed to get Azure managed identity token: {}",
            describe(&e)
        )
    })?;
    let status = response.status();
    let body = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!(
            "Azure managed identity token request failed ({status}): {body}"
        ));
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|e| format!("invalid managed identity response: {e}"))?;
    parse_managed_identity_response(&value)
}

fn azure_credential_token() -> Result<(String, Instant), String> {
    let client = new_client()?;
    let tenant = std::env::var("AZURE_TENANT_ID").unwrap_or_default();
    let client_id = std::env::var("AZURE_CLIENT_ID").unwrap_or_default();
    let federated_file = std::env::var("AZURE_FEDERATED_TOKEN_FILE").unwrap_or_default();
    let selector = std::env::var("AZURE_TOKEN_CREDENTIALS").unwrap_or_default();
    let selector_lower = selector.to_ascii_lowercase();
    let selected = |name: &str| -> bool {
        if selector_lower.is_empty() {
            return true;
        }
        if selector_lower == "prod" {
            return matches!(
                name,
                "EnvironmentCredential"
                    | "WorkloadIdentityCredential"
                    | "ManagedIdentityCredential"
            );
        }
        if selector_lower == "dev" {
            return matches!(
                name,
                "AzureCLICredential" | "AzureDeveloperCLICredential" | "AzurePowerShellCredential"
            );
        }
        selector_lower == name.to_ascii_lowercase()
    };
    if !selector_lower.is_empty()
        && selector_lower != "dev"
        && selector_lower != "prod"
        && !matches!(
            selector_lower.as_str(),
            "environmentcredential"
                | "workloadidentitycredential"
                | "managedidentitycredential"
                | "azureclicredential"
                | "azuredeveloperclicredential"
                | "azurepowershellcredential"
        )
    {
        return Err(format!(
            "invalid AZURE_TOKEN_CREDENTIALS value {selector:?}. Valid values are \"dev\", \"prod\", or the name of any credential type in the default chain."
        ));
    }
    let mut errors = Vec::new();
    if selected("EnvironmentCredential") {
        if tenant.is_empty() {
            errors.push(
                "EnvironmentCredential: missing environment variable AZURE_TENANT_ID".to_string(),
            );
        } else if client_id.is_empty() {
            errors.push(
                "EnvironmentCredential: missing environment variable AZURE_CLIENT_ID".to_string(),
            );
        } else {
            let token_url = azure_token_url(&tenant);
            match azure_environment_token(&client, &token_url, &client_id) {
                Ok(token) => return Ok(token),
                Err(error) => errors.push(format!("EnvironmentCredential: {error}")),
            }
        }
    }
    if selected("WorkloadIdentityCredential") {
        if tenant.is_empty() || client_id.is_empty() || federated_file.is_empty() {
            errors.push(
                "WorkloadIdentityCredential: missing AZURE_TENANT_ID, AZURE_CLIENT_ID, or AZURE_FEDERATED_TOKEN_FILE"
                    .to_string(),
            );
        } else {
            let token_url = azure_token_url(&tenant);
            match azure_workload_identity_token(&client, &token_url, &client_id, &federated_file) {
                Ok(token) => return Ok(token),
                Err(error) => errors.push(format!("WorkloadIdentityCredential: {error}")),
            }
        }
    }
    if selected("ManagedIdentityCredential") {
        match azure_managed_identity_token(&client) {
            Ok(token) => return Ok(token),
            Err(error) => errors.push(format!("ManagedIdentityCredential: {error}")),
        }
    }
    if selected("AzureCLICredential") {
        match azure_cli_token_with_program("az") {
            Ok(token) => return Ok(token),
            Err(error) => errors.push(format!("AzureCLICredential: {error}")),
        }
    }
    if selected("AzureDeveloperCLICredential") {
        match azure_azd_token_with_program("azd") {
            Ok(token) => return Ok(token),
            Err(error) => errors.push(format!("AzureDeveloperCLICredential: {error}")),
        }
    }
    if selected("AzurePowerShellCredential") {
        match azure_powershell_token_with_program(powershell_program()) {
            Ok(token) => return Ok(token),
            Err(error) => errors.push(format!("AzurePowerShellCredential: {error}")),
        }
    }
    if errors.is_empty() {
        Err(format!(
            "Azure credential chain failed: no Azure credentials available for {selector:?}"
        ))
    } else {
        Err(format!(
            "Azure credential chain failed: {}",
            errors.join("; ")
        ))
    }
}

pub(crate) fn azure_access_token() -> Result<String, String> {
    static CACHE: OnceLock<Mutex<Option<(String, Instant)>>> = OnceLock::new();
    cached_token(&CACHE, azure_credential_token)
}

fn azure_b64_decode(value: &str) -> Result<Vec<u8>, ProviderError> {
    URL_SAFE_NO_PAD
        .decode(value)
        .or_else(|_| URL_SAFE.decode(value))
        .or_else(|_| STANDARD.decode(value))
        .map_err(|e| ProviderError::Message(e.to_string()))
}

fn azure_key_url(vault_url: &str, key_name: &str, key_version: &str, operation: &str) -> String {
    let base = vault_url.trim_end_matches('/');
    if key_version.is_empty() {
        format!("{base}/keys/{key_name}/{operation}?api-version=7.4")
    } else {
        format!("{base}/keys/{key_name}/{key_version}/{operation}?api-version=7.4")
    }
}

fn azure_key_call(
    vault_url: &str,
    token: &str,
    key_name: &str,
    key_version: &str,
    operation: &str,
    value: &[u8],
) -> Result<Vec<u8>, ProviderError> {
    let client = new_client().map_err(ProviderError::Message)?;
    let response = client
        .post(azure_key_url(vault_url, key_name, key_version, operation))
        .bearer_auth(token)
        .json(&json!({
            "alg": "RSA-OAEP-256",
            "value": URL_SAFE_NO_PAD.encode(value)
        }))
        .send()
        .map_err(|e| ProviderError::Message(describe(&e)))?;
    let status = response.status();
    let body: Value = response
        .json()
        .map_err(|e| ProviderError::Message(describe(&e)))?;
    if !status.is_success() {
        return Err(ProviderError::Message(body.to_string()));
    }
    let result = body["value"]
        .as_str()
        .ok_or_else(|| ProviderError::Message("missing Azure Key Vault value".to_string()))?;
    azure_b64_decode(result)
}

pub(crate) fn azure_kms_encrypt(
    vault_url: &str,
    token: &str,
    key_name: &str,
    key_version: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, ProviderError> {
    azure_key_call(
        vault_url,
        token,
        key_name,
        key_version,
        "encrypt",
        plaintext,
    )
}

pub(crate) fn azure_kms_decrypt(
    vault_url: &str,
    token: &str,
    key_name: &str,
    key_version: &str,
    ciphertext: &[u8],
) -> Result<Vec<u8>, ProviderError> {
    azure_key_call(
        vault_url,
        token,
        key_name,
        key_version,
        "decrypt",
        ciphertext,
    )
}

pub(crate) fn azure_kms_encrypt_default(
    vault_url: &str,
    key_name: &str,
    key_version: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, ProviderError> {
    let token = azure_access_token().map_err(ProviderError::Message)?;
    azure_kms_encrypt(vault_url, &token, key_name, key_version, plaintext)
}

pub(crate) fn azure_kms_decrypt_default(
    vault_url: &str,
    key_name: &str,
    key_version: &str,
    ciphertext: &[u8],
) -> Result<Vec<u8>, ProviderError> {
    let token = azure_access_token().map_err(ProviderError::Message)?;
    azure_kms_decrypt(vault_url, &token, key_name, key_version, ciphertext)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn mock_server(responses: Vec<(String, u16)>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for (body, status) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 8192];
                let n = stream.read(&mut buffer).unwrap();
                requests.push(String::from_utf8_lossy(&buffer[..n]).into_owned());
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn gcp_rest_encrypt_and_decrypt_with_mock() {
        let ciphertext = STANDARD.encode(b"sealed");
        let (base, handle) = mock_server(vec![
            (
                json!({"ciphertext": STANDARD.encode(b"cipher-bytes")}).to_string(),
                200,
            ),
            (
                json!({"plaintext": STANDARD.encode(b"plain-bytes")}).to_string(),
                200,
            ),
        ]);
        let resource = "projects/p/locations/l/keyRings/r/cryptoKeys/k";
        let out = gcp_kms_encrypt(&base, "token", resource, b"sk-bytes").unwrap();
        assert_eq!(out, b"cipher-bytes");
        let dec = gcp_kms_decrypt(&base, "token", resource, &out, true).unwrap();
        assert_eq!(dec, b"plain-bytes");
        let requests = handle.join().unwrap();
        assert!(requests[0].contains(&format!("/{resource}:encrypt")));
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("authorization: bearer token")
        );
        assert!(requests[0].contains(&STANDARD.encode(b"sk-bytes")));
        assert!(requests[1].contains(&format!("/{resource}:decrypt")));
        let _ = ciphertext;
    }

    #[test]
    fn azure_rest_encrypt_and_decrypt_with_mock() {
        let (vault, handle) = mock_server(vec![
            (
                json!({"value": URL_SAFE_NO_PAD.encode(b"cipher-az")}).to_string(),
                200,
            ),
            (
                json!({"value": URL_SAFE_NO_PAD.encode(b"plain-az")}).to_string(),
                200,
            ),
        ]);
        let out = azure_kms_encrypt(&vault, "token", "mykey", "", b"sk-bytes").unwrap();
        assert_eq!(out, b"cipher-az");
        assert!(
            azure_key_url(&vault, "mykey", "", "encrypt")
                .contains("/keys/mykey/encrypt?api-version=")
        );
        assert!(
            azure_key_url(&vault, "mykey", "v1", "decrypt")
                .contains("/keys/mykey/v1/decrypt?api-version=")
        );
        let dec = azure_kms_decrypt(&vault, "token", "mykey", "", &out).unwrap();
        assert_eq!(dec, b"plain-az");
        let requests = handle.join().unwrap();
        assert!(requests[0].contains("\"alg\":\"RSA-OAEP-256\""));
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("authorization: bearer token")
        );
    }

    #[test]
    fn azure_b64_decodes_both_padded_and_unpadded() {
        let bytes = b"abcde";
        assert_eq!(
            azure_b64_decode(&URL_SAFE_NO_PAD.encode(bytes)).unwrap(),
            bytes
        );
        assert_eq!(azure_b64_decode(&URL_SAFE.encode(bytes)).unwrap(), bytes);
        assert_eq!(azure_b64_decode(&STANDARD.encode(bytes)).unwrap(), bytes);
    }

    #[test]
    fn gcp_external_account_workload_identity_flow() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("gcp-external-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let subject_file = dir.join("subject.jwt");
        std::fs::write(&subject_file, "subject-token-123\n").unwrap();
        let (base, handle) = mock_server(vec![
            (
                json!({"access_token": "sts-token", "expires_in": 3600, "issued_token_type": "urn:ietf:params:oauth:token-type:access_token"}).to_string(),
                200,
            ),
            (
                json!({"accessToken": "impersonated-token", "expireTime": "2099-01-01T00:00:00Z"}).to_string(),
                200,
            ),
        ]);
        let data = json!({
            "type": "external_account",
            "audience": "//iam.googleapis.com/projects/1/locations/global/workloadIdentityPools/p/providers/x",
            "subject_token_type": "urn:ietf:params:oauth:token-type:jwt",
            "token_url": format!("{base}/token"),
            "service_account_impersonation_url": format!("{base}/impersonate"),
            "scope": "https://www.googleapis.com/auth/cloudkms",
            "credential_source": {
                "file": subject_file.to_str().unwrap(),
                "format": {"type": "text"}
            }
        });
        let token =
            google_external_account_token(&data, &reqwest::blocking::Client::new()).unwrap();
        assert_eq!(token.0, "impersonated-token");
        let requests = handle.join().unwrap();
        assert!(
            requests[0]
                .contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Atoken-exchange")
        );
        assert!(requests[0].contains("subject_token=subject-token-123"));
        assert!(requests[0].contains("audience="));
        assert!(
            requests[1]
                .to_ascii_lowercase()
                .contains("authorization: bearer sts-token")
        );
        assert!(requests[1].contains("\"scope\":[\"https://www.googleapis.com/auth/cloudkms\"]"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn azure_token_parsers_and_cli_runner() {
        let cli = parse_azure_cli_token(r#"{"accessToken":"cli-token","expires_on":4102444800}"#)
            .unwrap();
        assert_eq!(cli.0, "cli-token");
        let cli_local = parse_azure_cli_token(
            r#"{"accessToken":"cli2","expiresOn":"2099-01-01 00:00:00.000000"}"#,
        )
        .unwrap();
        assert_eq!(cli_local.0, "cli2");
        let azd =
            parse_azd_token(r#"{"token":"azd-token","expiresOn":"2099-01-01T00:00:00Z"}"#).unwrap();
        assert_eq!(azd.0, "azd-token");
        let ps =
            parse_azure_powershell_token(r#"{"Token":"ps-token","ExpiresOn":4102444800}"#).unwrap();
        assert_eq!(ps.0, "ps-token");

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("azure-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake_az = dir.join("az");
        let answer = r#"{"accessToken":"fake-az","expires_on":4102444800}"#;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&fake_az, format!("#!/bin/sh\nprintf '%s' '{answer}'\n")).unwrap();
            std::fs::set_permissions(&fake_az, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // There, it is a script that Windows itself doesn't find.
        #[cfg(windows)]
        std::fs::write(dir.join("az.cmd"), format!("@echo {answer}\r\n")).unwrap();
        let token = azure_cli_token_with_program(fake_az.to_str().unwrap()).unwrap();
        assert_eq!(token.0, "fake-az");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aws_kms_encrypt_decrypt_with_mock_endpoint() {
        let (base, handle) = mock_server(vec![
            (
                json!({
                    "KeyMetadata": {
                        "KeyId": "arn:aws:kms:us-east-1:123456789012:key/mock",
                        "Arn": "arn:aws:kms:us-east-1:123456789012:key/mock",
                        "Enabled": true,
                        "KeyState": "Enabled",
                        "KeyUsage": "ENCRYPT_DECRYPT",
                        "EncryptionAlgorithms": ["SYMMETRIC_DEFAULT", "RSAES_OAEP_SHA_256"]
                    }
                })
                .to_string(),
                200,
            ),
            (
                json!({
                    "CiphertextBlob": STANDARD.encode(b"wrapped-mock"),
                    "KeyId": "arn:aws:kms:us-east-1:123456789012:key/mock",
                    "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"
                })
                .to_string(),
                200,
            ),
            (
                json!({
                    "Plaintext": STANDARD.encode(b"plain-mock"),
                    "KeyId": "arn:aws:kms:us-east-1:123456789012:key/mock",
                    "EncryptionAlgorithm": "RSAES_OAEP_SHA_256"
                })
                .to_string(),
                200,
            ),
        ]);
        let arn = "arn:aws:kms:us-east-1:123456789012:key/mock";
        aws_runtime().block_on(async {
            let cfg = aws_config::defaults(aws_config::BehaviorVersion::latest())
                .region(aws_config::Region::new("us-east-1"))
                .endpoint_url(base.clone())
                .credentials_provider(aws_sdk_kms::config::Credentials::new(
                    "test-key",
                    "test-secret",
                    None,
                    None,
                    "test",
                ))
                .load()
                .await;
            let (ciphertext, algorithm) = aws_kms_encrypt_with_config(&cfg, b"sk-data", arn)
                .await
                .unwrap();
            assert_eq!(ciphertext, b"wrapped-mock");
            assert_eq!(algorithm, "RSAES_OAEP_SHA_256");
            let plain = aws_kms_decrypt_with_config(&cfg, &ciphertext, arn, &algorithm)
                .await
                .unwrap();
            assert_eq!(plain, b"plain-mock");
        });
        let requests = handle.join().unwrap();
        assert!(
            requests[0].contains("X-Amz-Target: TrentService.DescribeKey")
                || requests[0]
                    .to_ascii_lowercase()
                    .contains("x-amz-target: trentservice.describekey"),
            "{}",
            requests[0]
        );
        assert!(
            requests[1].contains("TrentService.Encrypt")
                || requests[1]
                    .to_ascii_lowercase()
                    .contains("trentservice.encrypt")
        );
        assert!(requests[1].contains(&STANDARD.encode(b"sk-data")));
        assert!(
            requests[2].contains("TrentService.Decrypt")
                || requests[2]
                    .to_ascii_lowercase()
                    .contains("trentservice.decrypt")
        );
    }

    /// The most common problem: the role of a machine may not use the key.
    #[test]
    fn aws_errors_say_what_is_wrong() {
        let arn = "arn:aws:kms:us-east-1:123456789012:key/mock";
        let denied =
            "User: arn:aws:iam::123456789012:role/x is not authorized to perform: kms:Decrypt";
        let refusal = json!({"__type": "AccessDeniedException", "Message": denied}).to_string();
        let known = "<GetCallerIdentityResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><GetCallerIdentityResult><Arn>x</Arn></GetCallerIdentityResult></GetCallerIdentityResponse>";
        let unknown = "<ErrorResponse><Error><Code>InvalidClientTokenId</Code><Message>x</Message></Error></ErrorResponse>";
        for (caller, status, expected) in [
            (known, 200, format!("AccessDeniedException: {denied}")),
            (
                unknown,
                403,
                format!("please configure AWS access: AccessDeniedException: {denied}"),
            ),
        ] {
            let (base, handle) =
                mock_server(vec![(refusal.clone(), 400), (caller.to_string(), status)]);
            let error = aws_runtime().block_on(async {
                let cfg = aws_config::defaults(aws_config::BehaviorVersion::latest())
                    .region(aws_config::Region::new("us-east-1"))
                    .endpoint_url(base)
                    .credentials_provider(aws_sdk_kms::config::Credentials::new(
                        "test-key",
                        "test-secret",
                        None,
                        None,
                        "test",
                    ))
                    .load()
                    .await;
                aws_kms_decrypt_with_config(&cfg, b"x", arn, "SYMMETRIC_DEFAULT").await
            });
            assert_eq!(error.unwrap_err().to_string(), expected);
            handle.join().unwrap();
        }
    }

    #[test]
    fn gcp_external_account_authorized_user_and_impersonation_flows() {
        let (base, handle) = mock_server(vec![(
            json!({"access_token": "refreshed-token", "expires_in": 1800}).to_string(),
            200,
        )]);
        let data = json!({
            "type": "external_account_authorized_user",
            "token_url": format!("{base}/refresh"),
            "client_id": "client-id",
            "client_secret": "client-secret",
            "refresh_token": "refresh-token"
        });
        let (token, _) =
            google_credentials_token(&data, &reqwest::blocking::Client::new(), GCP_KMS_SCOPE)
                .unwrap();
        assert_eq!(token, "refreshed-token");
        let requests = handle.join().unwrap();
        let expected_auth = STANDARD.encode("client-id:client-secret");
        assert!(
            requests[0].to_ascii_lowercase().contains(&format!(
                "authorization: basic {}",
                expected_auth.to_ascii_lowercase()
            )) || requests[0].contains(&format!("Authorization: Basic {expected_auth}")),
            "{}",
            requests[0]
        );
        assert!(requests[0].contains("grant_type=refresh_token"));
        assert!(requests[0].contains("refresh_token=refresh-token"));

        let (base, handle) = mock_server(vec![
            (
                json!({"access_token": "source-token", "expires_in": 3600}).to_string(),
                200,
            ),
            (
                json!({"accessToken": "impersonated-token", "expireTime": "2099-01-01T00:00:00Z"})
                    .to_string(),
                200,
            ),
        ]);
        let data = json!({
            "type": "impersonated_service_account",
            "service_account_impersonation_url": format!("{base}/impersonate"),
            "delegates": ["projects/-/serviceAccounts/delegate@example.com"],
            "source_credentials": {
                "type": "authorized_user",
                "token_uri": format!("{base}/token"),
                "client_id": "id",
                "client_secret": "secret",
                "refresh_token": "refresh"
            }
        });
        let (token, _) =
            google_credentials_token(&data, &reqwest::blocking::Client::new(), GCP_KMS_SCOPE)
                .unwrap();
        assert_eq!(token, "impersonated-token");
        let requests = handle.join().unwrap();
        assert!(requests[0].contains("/token"));
        assert!(
            requests[1]
                .to_ascii_lowercase()
                .contains("authorization: bearer source-token")
        );
        assert!(requests[1].contains(&format!("\"scope\":[\"{GCP_KMS_SCOPE}\"]")));
        assert!(requests[1].contains("delegate@example.com"));
    }

    #[test]
    fn azure_authority_and_managed_identity_helpers() {
        assert_eq!(
            azure_token_url_with_authority("https://login.example.test/", "tenant"),
            "https://login.example.test/tenant/oauth2/v2.0/token"
        );
        let url = azure_managed_identity_query(
            "http://169.254.169.254/metadata/identity/oauth2/token?",
            "2018-02-01",
            Some("client id"),
        );
        assert!(url.contains("api-version=2018-02-01"));
        assert!(url.contains("resource=https%3A%2F%2Fvault.azure.net"));
        assert!(url.contains("client_id=client%20id"));
        let (token, _) = parse_managed_identity_response(&json!({
            "access_token": "mi-token",
            "expires_on": "4102444800"
        }))
        .unwrap();
        assert_eq!(token, "mi-token");
        let (token, _) = parse_managed_identity_response(&json!({
            "access_token": "mi-ms",
            "expires_on": 4102444800000_i64
        }))
        .unwrap();
        assert_eq!(token, "mi-ms");
    }

    #[test]
    fn azure_client_certificate_assertion_is_signed_rs256() {
        let bundle = r#"-----BEGIN PRIVATE KEY-----
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDsJu9RSwRvxDw6
zkpjnkfs4xUS+1dGPQnONnbM2PI5h6LxEbtyOPLuJs10GXghb03Bs9/mYQN1RpuF
kg6R5exJENWsCpRkAscn0HfjzEaHmdJRrdE8ehYMljaki0QCT3Z8pqIZNNjW0DrE
9oaniSkF0JvZqE0/NLg6iN+4qBIAJZmGidi5m6RHfdduiwOaRSDKGrScue0gFb0m
dJC81yKBfjNmuJ0rGc99YMW8fhPvMyKtC1EBYb1yADKqtTksg0p2kinbiwU2niIo
yEB5MydKoGjw7+2ZJukl2nkY6y+ommdfYRwXqJi7i5cpm89rvUmmP+wm+H2Bjcwg
YFyD3GzZAgMBAAECggEAKbmRZFgwXv0ZtTw4yZQwWisfUJzHJVpojp5x7CzS05Zj
FFwRNhPY3HpPp9lOL/4mC3kYMPDoNwL0PKv7Vgz9bEWEs2KlKGyTOrYrUL0JozDr
B9KB20Eo/y1VV0piCFR493pLvs9nFsFw+NckIJrr/CKJPvJtP6M1f+YqPUq473xe
WZj7dQ36y8BKFsz0UKJn+VFRTceRO3siER4s8pkwX7w7nf6uv13KA46+8Ygi1V40
trCoOkyJVjJO+A5/BJSCfjQmBetr0Hr8MSBHZKZbwtBhHsut14dbZfVO6TltD5cw
fFQxQPnljN/YicqPBB1cBetRJNK4TZ1aLs6YzGuhlwKBgQD35Zx4V9oMtynOT63r
qVkVV7noeO5M4inwUx/TVta2jGhk7Ic/wKREfx/9OCmbMDuOPaCre2jrvYS6LUT2
62y1jyhTtYIz25aOYlib6vjJg7/k2tS2uHXp8JbzDOhmncj1uOjA7sz80VUumKaP
1iAtDYNaRqdpfMoMze6IJXJLtwKBgQDz3wsh+FXfuvkIC9xfWRzB426iZdAXbNwD
jzjLOJENl0RyW/FB3j/KNukDrABGtE9m9hct8/bysjO0TmeJGQcgY8/tKVoU7lQt
gxAAxQ+4zYobsDb9dWK5muD4CQTS8kAl87NcUQkvJf61jfAoH7yGMIMFbo1A4/mY
kCoCYBAr7wKBgQCXCnzSylxeIP/E58GFdBKGMYRhg8VWbPq2pj8e6qs6YMR+sasa
igrMfVSFWcHn/3RaD2yk7zWXZUrIkSqS9BCxcv9UOaSSajoKmRt6LKnXRoIWM8sl
ZbDakC+4+WVkmMDIDxkp7JZTeExZbsMVopbKPJCK4b/BQzpsoNC0fXRtcwKBgQCy
3fEIZWB2zGhDIo/rzyxseSd4LTzHMazdX3rEcyTQ1xX42r7FFQGsi0G0078QHMfw
OKcfqUSDFXke0jLWN2kmtI6Y4C+WEofjKbHfHqo9XWPikwiCNkrG33YJ9nN3VP7/
1xLCrx0RW8jJ2OVASKa5tXMj1MX9xjgXUgW94D98OQKBgAvcr88O4lusPMcaq6BZ
hLgAorNYboyU7h1Uwp1x5hgcsy8az6lU/7HAQpO6kXsWJuvSUj71nCy9Kdo5fcGN
iCwuHPCX95k4cRYi2z8jy5bHGleq4hVSwlzy8hrgDvAAfXw7bsekPIKmbJhjyiCf
rYgzc+ZIpBWrckKMN3Y0nXPV
-----END PRIVATE KEY-----
-----BEGIN CERTIFICATE-----
MIIC5jCCAc6gAwIBAgIUSQOAq6AzFalTFEiRx2lTjmLvWpQwDQYJKoZIhvcNAQEL
BQAwEzERMA8GA1UEAwwIc2x2LXRlc3QwHhcNMjYxMjIwMTgwNDE0WhcNMzYxMjE3
MTgwNDE0WjATMREwDwYDVQQDDAhzbHYtdGVzdDCCASIwDQYJKoZIhvcNAQEBBQAD
ggEPADCCAQoCggEBAOwm71FLBG/EPDrOSmOeR+zjFRL7V0Y9Cc42dszY8jmHovER
u3I48u4mzXQZeCFvTcGz3+ZhA3VGm4WSDpHl7EkQ1awKlGQCxyfQd+PMRoeZ0lGt
0Tx6FgyWNqSLRAJPdnymohk02NbQOsT2hqeJKQXQm9moTT80uDqI37ioEgAlmYaJ
2LmbpEd9126LA5pFIMoatJy57SAVvSZ0kLzXIoF+M2a4nSsZz31gxbx+E+8zIq0L
UQFhvXIAMqq1OSyDSnaSKduLBTaeIijIQHkzJ0qgaPDv7Zkm6SXaeRjrL6iaZ19h
HBeomLuLlymbz2u9SaY/7Cb4fYGNzCBgXIPcbNkCAwEAAaMyMDAwHQYDVR0OBBYE
FAeGdF91vwVed8YhxksCA6KuDKqxMA8GA1UdEwEB/wQFMAMBAf8wDQYJKoZIhvcN
AQELBQADggEBAML8dGanbwlIaKjCV67s/ELTsKkPhjtcpC0whvGfRa/hs/SMwfH+
3M2RCdt+HL8cA9TM1Cu+LqOZa5ck4eiRZgSTnON0cdtWFiatb2doQaFR14hyjpC5
HzJ1ABjypFsKqnpgauw5hYSUvs2G+2W74bU/vM9ubfR1GJr3aoUFCoX4UhD1UP6z
Kx6bCVqtFWWAHpnGlqW8pTnHKg30rEFmUVeeo8MGT8H8txNgMGdRywGRFvgsA3nD
UTqomzariWBX8X5H5GK7eKykJjolmlmAsZLSsSQu56iRaooNErEt6MIkvfGF2ClT
vVYaneKwCH7ODmF+OaqHZBt4yjNYuZIslvs=
-----END CERTIFICATE-----
"#;
        let material = parse_azure_certificate_pem(bundle, "").unwrap();
        let token_url = "https://login.microsoftonline.com/tenant/oauth2/v2.0/token";
        let assertion =
            azure_certificate_assertion("client-id", token_url, &material, false).unwrap();
        let parts: Vec<&str> = assertion.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "RS256");
        assert_eq!(header["typ"], "JWT");
        assert!(
            header["x5t"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        assert!(header.get("x5c").is_none());
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["aud"], token_url);
        assert_eq!(claims["iss"], "client-id");
        assert_eq!(claims["sub"], "client-id");
        assert!(claims["exp"].as_i64().unwrap() > claims["nbf"].as_i64().unwrap());

        use rsa::pkcs1v15::VerifyingKey;
        use rsa::signature::Verifier;
        let verifying_key = VerifyingKey::<Sha256>::new(material.private_key.to_public_key());
        let signature = rsa::pkcs1v15::Signature::try_from(
            URL_SAFE_NO_PAD.decode(parts[2]).unwrap().as_slice(),
        )
        .unwrap();
        verifying_key
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .unwrap();

        let with_chain =
            azure_certificate_assertion("client-id", token_url, &material, true).unwrap();
        let chain_header: Value = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(with_chain.split('.').next().unwrap())
                .unwrap(),
        )
        .unwrap();
        assert!(
            chain_header["x5c"]
                .as_array()
                .is_some_and(|items| items.len() == 1)
        );
        assert!(parse_azure_certificate_pem(bundle, "password").is_err());
    }
}
