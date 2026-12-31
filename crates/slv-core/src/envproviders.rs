//! Password, RSA, AWS KMS, GCP KMS, and Azure Key Vault bindings.

use crate::cloud_kms;
use crate::commons;
use crate::config;
use crate::crypto::{self, SecretKey};
use crate::environments::{Environment, EnvironmentError};
use crate::input;
use crate::keystore;
use crate::notices;
use regex::Regex;
use rsa::PublicKey as RsaPublicKey;
use rsa::pkcs8::DecodePublicKey;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::BTreeMap;
use thiserror::Error;

pub const ENV_SECRET_BINDING_ABBREV: &str = "ESB";
pub const PASSWORD_PROVIDER_ID: &str = "password";
pub const SEALED_SECRET_KEY_REF_NAME: &str = "ssk";
pub const RSA_PUB_KEY_REF_NAME: &str = "rsa-pubkey";
const PASSWORD_REF_NAME: &str = "password";
const ENVAR_SLV_ENV_SECRET_PASSWORD: &str = "SLV_ENV_SECRET_PASSWORD";

const AWS_PROVIDER_ID: &str = "aws";
const AWS_PROVIDER_NAME: &str = "AWS KMS";
const AWS_ARN_REF_NAME: &str = "arn";
const AWS_ALG_REF_NAME: &str = "alg";
const AWS_KMS_ASYM_ALGO: &str = "RSAES_OAEP_SHA_256";
const AWS_KMS_ARN_PATTERN: &str = r"^arn:aws:kms:[a-z0-9-]+:[0-9]+:key/[a-z0-9-]+$";

const GCP_PROVIDER_ID: &str = "gcp";
const GCP_PROVIDER_NAME: &str = "GCP KMS";
const GCP_RESOURCE_NAME_REF: &str = "resource-name";
const GCP_SYMM_ALGO_REF: &str = "sym";
const GCP_RESOURCE_NAME_PATTERN: &str = concat!(
    r"^projects/[A-Za-z0-9][A-Za-z0-9.:_-]*/locations/[A-Za-z0-9-]+",
    r"/keyRings/[A-Za-z0-9_-]+/cryptoKeys/[A-Za-z0-9_-]+(/cryptoKeyVersions/[0-9]+)?$"
);

const AZURE_PROVIDER_ID: &str = "azure";
const AZURE_PROVIDER_NAME: &str = "Azure Key Vault";
const AZURE_VAULT_URL_REF: &str = "vault-url";
const AZURE_KEY_NAME_REF: &str = "key-name";
const AZURE_KEY_VERSION_REF: &str = "key-version";
const AZURE_KEY_VAULT_URL_PATTERN: &str = r"^https://[a-z0-9-]+\.vault\.azure\.net/$";
const AZURE_KEY_NAME_PATTERN: &str = r"^[A-Za-z0-9-]+$";
const AZURE_KEY_VERSION_PATTERN: &str = r"^[A-Za-z0-9]*$";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProviderError {
    #[error("this is not a secret binding, or only a part of one")]
    InvalidBindingFormat,
    #[error("there is no secret binding")]
    BindingUnspecified,
    #[error("this is not an RSA public key")]
    InvalidRsaPublicKey,
    #[error("the secret binding is damaged")]
    InvalidSealedSecretKeyRef,
    #[error("this is not the ARN of a key in AWS KMS")]
    InvalidAwsArn,
    #[error("the key in AWS KMS has a type that SLV can't use")]
    InvalidAwsAlgorithm,
    #[error("please configure AWS access: {0}")]
    AwsConfiguration(String),
    #[error("this is not the resource name of a key in Google Cloud KMS")]
    InvalidGcpResourceName,
    #[error("the key in Google Cloud KMS has a type that SLV can't use")]
    InvalidGcpAlgorithm,
    #[error("the environment is locked with a password, and nobody is there to type it")]
    PasswordNotSet,
    #[error("the password is wrong")]
    InvalidPassword,
    #[error("{0}")]
    Message(String),
}

impl From<EnvironmentError> for ProviderError {
    fn from(error: EnvironmentError) -> Self {
        ProviderError::Message(error.to_string())
    }
}
impl From<crypto::CryptoError> for ProviderError {
    fn from(error: crypto::CryptoError) -> Self {
        ProviderError::Message(error.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct ProviderArg {
    pub id: &'static str,
    pub name: &'static str,
    pub required: bool,
    pub description: &'static str,
}

const RSA_ARG: ProviderArg = ProviderArg {
    id: RSA_PUB_KEY_REF_NAME,
    name: "RSA public key",
    required: false,
    description: "RSA public key (file path or PEM encoded content) for offline binding [Only RSA OAEP SHA-256 will be supported - recommended 4096 bits key]",
};

const PASSWORD_ARGS: &[ProviderArg] = &[ProviderArg {
    id: PASSWORD_REF_NAME,
    name: "Password",
    required: true,
    description: "Password to set for the environment",
}];

const AWS_ARGS: &[ProviderArg] = &[
    ProviderArg {
        id: AWS_ARN_REF_NAME,
        name: "ARN",
        required: true,
        description: "ARN of the AWS KMS key to use",
    },
    RSA_ARG,
];

const GCP_ARGS: &[ProviderArg] = &[
    ProviderArg {
        id: GCP_RESOURCE_NAME_REF,
        name: "Resource Name",
        required: true,
        description: "Resource name of the GCP KMS key to use",
    },
    RSA_ARG,
];

const AZURE_ARGS: &[ProviderArg] = &[
    ProviderArg {
        id: AZURE_VAULT_URL_REF,
        name: "Vault URL",
        required: true,
        description: "URL of the Azure Key Vault to use (e.g., https://myvault.vault.azure.net/)",
    },
    ProviderArg {
        id: AZURE_KEY_NAME_REF,
        name: "Key Name",
        required: true,
        description: "Name of the key in the Azure Key Vault to use",
    },
    ProviderArg {
        id: AZURE_KEY_VERSION_REF,
        name: "Key Version",
        required: false,
        description: "Version of the key in Azure Key Vault to use (optional, latest version will be used if not specified)",
    },
    RSA_ARG,
];

/// How to get the secret key of an environment: from a password, or from a key service.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretBinding {
    #[serde(rename = "p")]
    pub provider: String,
    /// The sealed key, and what the provider needs to open it
    #[serde(rename = "r", with = "base64_byte_map")]
    pub reference: BTreeMap<String, Vec<u8>>,
}

mod base64_byte_map {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<String, Vec<u8>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut encoded = BTreeMap::new();
        for (key, value) in map {
            encoded.insert(
                key.clone(),
                base64::engine::general_purpose::STANDARD.encode(value),
            );
        }
        encoded.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<String, Vec<u8>>, D::Error> {
        let encoded: BTreeMap<String, String> = BTreeMap::deserialize(deserializer)?;
        let mut out = BTreeMap::new();
        for (key, value) in encoded {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(value)
                .map_err(serde::de::Error::custom)?;
            out.insert(key, decoded);
        }
        Ok(out)
    }
}

impl SecretBinding {
    pub fn to_slv_string(&self) -> Result<String, String> {
        let data = commons::serialize(self)?;
        Ok(format!(
            "{}_{}_{}",
            config::APP_NAME_UPPERCASE,
            ENV_SECRET_BINDING_ABBREV,
            data
        ))
    }

    pub fn from_string(value: &str) -> Result<Self, ProviderError> {
        let sliced: Vec<&str> = value.split('_').collect();
        if sliced.len() != 3
            || sliced[0] != config::APP_NAME_UPPERCASE
            || sliced[1] != ENV_SECRET_BINDING_ABBREV
        {
            return Err(ProviderError::InvalidBindingFormat);
        }
        commons::deserialize(sliced[2]).map_err(ProviderError::Message)
    }
}

fn provider_ids() -> [&'static str; 4] {
    [
        PASSWORD_PROVIDER_ID,
        AWS_PROVIDER_ID,
        GCP_PROVIDER_ID,
        AZURE_PROVIDER_ID,
    ]
}

pub fn list_ids() -> Vec<&'static str> {
    provider_ids().to_vec()
}

pub fn get_name(provider_id: &str) -> &'static str {
    match provider_id {
        PASSWORD_PROVIDER_ID => "Password",
        AWS_PROVIDER_ID => AWS_PROVIDER_NAME,
        GCP_PROVIDER_ID => GCP_PROVIDER_NAME,
        AZURE_PROVIDER_ID => AZURE_PROVIDER_NAME,
        _ => "",
    }
}

pub fn get_args(provider_id: &str) -> &'static [ProviderArg] {
    match provider_id {
        PASSWORD_PROVIDER_ID => PASSWORD_ARGS,
        AWS_PROVIDER_ID => AWS_ARGS,
        GCP_PROVIDER_ID => GCP_ARGS,
        AZURE_PROVIDER_ID => AZURE_ARGS,
        _ => &[],
    }
}

fn rsa_encrypt(plain: &[u8], rsa_public_key: &[u8]) -> Result<Vec<u8>, ProviderError> {
    let mut key_bytes = rsa_public_key.to_vec();
    if let Ok(path) = std::str::from_utf8(rsa_public_key)
        && commons::file_exists(path)
    {
        key_bytes = std::fs::read(path).map_err(|_| {
            ProviderError::Message(format!("failed to read RSA public key from file: {path}"))
        })?;
        if key_bytes.is_empty() {
            return Err(ProviderError::Message(format!(
                "failed to read RSA public key from file: {path}"
            )));
        }
    }
    let pem_str =
        std::str::from_utf8(&key_bytes).map_err(|_| ProviderError::InvalidRsaPublicKey)?;
    let pem = pem::parse(pem_str).map_err(|_| ProviderError::InvalidRsaPublicKey)?;
    if pem.tag() != "PUBLIC KEY" {
        return Err(ProviderError::InvalidRsaPublicKey);
    }
    let public_key = RsaPublicKey::from_public_key_der(pem.contents())
        .map_err(|_| ProviderError::InvalidRsaPublicKey)?;
    public_key
        .oaep_encrypt::<Sha256>(plain)
        .map_err(|e| ProviderError::Message(e.to_string()))
}

fn bind_with_password(
    sk_bytes: &[u8],
    inputs: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Vec<u8>>, ProviderError> {
    let password = inputs.get(PASSWORD_REF_NAME).cloned().unwrap_or_default();
    if password.is_empty() {
        return Err(ProviderError::Message(
            "password not set: please set password through the environment variable or use the interactive terminal to enter the password".to_string(),
        ));
    }
    let xipher_key = xipher::SecretKey::new_for_password(password.as_bytes())
        .map_err(|e| ProviderError::Message(e.to_string()))?;
    let sealed = xipher_key
        .encrypt(sk_bytes, false, false)
        .map_err(|e| ProviderError::Message(e.to_string()))?;
    let mut reference = BTreeMap::new();
    reference.insert(SEALED_SECRET_KEY_REF_NAME.to_string(), sealed);
    Ok(reference)
}

fn sealed_key(reference: &BTreeMap<String, Vec<u8>>) -> Result<&Vec<u8>, ProviderError> {
    let sealed = reference.get(SEALED_SECRET_KEY_REF_NAME);
    let sealed = sealed.filter(|value| !value.is_empty());
    sealed.ok_or(ProviderError::InvalidSealedSecretKeyRef)
}

fn open_sealed_key(sealed: &[u8], password: &[u8]) -> Result<Vec<u8>, ProviderError> {
    // An empty password can't be a key, so it is as wrong as any other that doesn't fit.
    let key = xipher::SecretKey::new_for_password(password);
    key.and_then(|key| key.decrypt(sealed))
        .map_err(|_| ProviderError::InvalidPassword)
}

fn unbind_with_password_ref(
    reference: &BTreeMap<String, Vec<u8>>,
    password_override: Option<&str>,
) -> Result<Vec<u8>, ProviderError> {
    let sealed = sealed_key(reference)?;
    let given = match password_override {
        Some(password) => Some(password.to_string()),
        None => std::env::var(ENVAR_SLV_ENV_SECRET_PASSWORD)
            .ok()
            .filter(|password| !password.is_empty()),
    };
    if let Some(password) = given {
        return open_sealed_key(sealed, password.as_bytes());
    }
    if !input::is_interactive() {
        return Err(ProviderError::PasswordNotSet);
    }
    let saved = keystore::get(sealed, false);
    if let Ok(password) = saved {
        return open_sealed_key(sealed, &password);
    }
    let (password, secret_key_bytes) = ask_until_open(sealed)?;
    // Any other error means that this system has no keychain that works.
    if saved.is_err_and(|error| error == keystore::ERR_NOT_FOUND) {
        offer_to_save(sealed, &password);
    }
    Ok(secret_key_bytes)
}

/// The password that somebody types, and the key that it opens.
fn ask_until_open(sealed: &[u8]) -> Result<(Vec<u8>, Vec<u8>), ProviderError> {
    const ATTEMPTS: usize = 3;
    let mut attempt = 1;
    let mut input = input::HiddenInput::begin().map_err(ProviderError::Message)?;
    loop {
        let password = input.ask("Password of your environment: ");
        let password = password.map_err(ProviderError::Message)?;
        // It takes time to try a password. Whoever has noticed a typo is already typing the right one.
        let opened = input.meanwhile(|| open_sealed_key(sealed, &password));
        match opened.map_err(ProviderError::Message)? {
            Ok(secret_key_bytes) => return Ok((password, secret_key_bytes)),
            Err(ProviderError::InvalidPassword)
                if attempt < ATTEMPTS && input::asks_in_terminal() =>
            {
                eprintln!("That wasn't the password. Try again.");
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Without the keychain, SLV asks again the next time. That is no reason to stop now.
fn offer_to_save(sealed: &[u8], password: &[u8]) {
    let question = "Remember this password in the keychain of this system?";
    if input::confirm(question).unwrap_or(false)
        && let Err(error) = keystore::put(sealed, password, false)
    {
        notices::add(format!("the password was not saved: {error}"));
    }
}

fn bind_offline_rsa(
    sk_bytes: &[u8],
    inputs: &BTreeMap<String, String>,
    ref_keys: &[&str],
) -> Result<BTreeMap<String, Vec<u8>>, ProviderError> {
    let Some(rsa_public_key) = inputs.get(RSA_PUB_KEY_REF_NAME).filter(|v| !v.is_empty()) else {
        return Err(ProviderError::InvalidRsaPublicKey);
    };
    let sealed = rsa_encrypt(sk_bytes, rsa_public_key.as_bytes())?;
    let mut reference = BTreeMap::new();
    for key in ref_keys {
        if let Some(value) = inputs.get(*key) {
            reference.insert((*key).to_string(), value.as_bytes().to_vec());
        }
    }
    reference.insert(SEALED_SECRET_KEY_REF_NAME.to_string(), sealed);
    Ok(reference)
}

fn bind_with_aws(
    sk_bytes: &[u8],
    inputs: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Vec<u8>>, ProviderError> {
    let arn = inputs.get(AWS_ARN_REF_NAME).cloned().unwrap_or_default();
    if !matches_pattern(AWS_KMS_ARN_PATTERN, &arn) {
        return Err(ProviderError::InvalidAwsArn);
    }
    let rsa_present = inputs
        .get(RSA_PUB_KEY_REF_NAME)
        .is_some_and(|v| !v.is_empty());
    if rsa_present {
        let mut reference = bind_offline_rsa(sk_bytes, inputs, &[AWS_ARN_REF_NAME])?;
        reference.insert(
            AWS_ALG_REF_NAME.to_string(),
            AWS_KMS_ASYM_ALGO.as_bytes().to_vec(),
        );
        Ok(reference)
    } else {
        let (sealed, algorithm) = cloud_kms::aws_kms_encrypt(sk_bytes, &arn)?;
        let mut reference = BTreeMap::new();
        reference.insert(AWS_ARN_REF_NAME.to_string(), arn.into_bytes());
        reference.insert(AWS_ALG_REF_NAME.to_string(), algorithm.into_bytes());
        reference.insert(SEALED_SECRET_KEY_REF_NAME.to_string(), sealed);
        Ok(reference)
    }
}

fn bind_with_gcp(
    sk_bytes: &[u8],
    inputs: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Vec<u8>>, ProviderError> {
    let resource_name = inputs
        .get(GCP_RESOURCE_NAME_REF)
        .cloned()
        .unwrap_or_default();
    let rsa_present = inputs
        .get(RSA_PUB_KEY_REF_NAME)
        .is_some_and(|v| !v.is_empty());
    let symmetric_algo = !rsa_present;
    if !is_valid_gcp_resource_name(&resource_name, symmetric_algo) {
        return Err(ProviderError::InvalidGcpResourceName);
    }
    let (sealed, mut reference) = if symmetric_algo {
        (
            cloud_kms::gcp_kms_encrypt_default(&resource_name, sk_bytes)?,
            BTreeMap::new(),
        )
    } else {
        let reference = bind_offline_rsa(sk_bytes, inputs, &[GCP_RESOURCE_NAME_REF])?;
        let sealed = reference[SEALED_SECRET_KEY_REF_NAME].clone();
        (sealed, reference)
    };
    reference.insert(
        GCP_RESOURCE_NAME_REF.to_string(),
        resource_name.into_bytes(),
    );
    reference.insert(SEALED_SECRET_KEY_REF_NAME.to_string(), sealed);
    reference.insert(
        GCP_SYMM_ALGO_REF.to_string(),
        vec![if symmetric_algo { 1 } else { 0 }],
    );
    Ok(reference)
}

fn matches_pattern(pattern: &str, value: &str) -> bool {
    Regex::new(pattern).expect("valid regex").is_match(value)
}

/// A binding may come from anybody. An access token for Azure must only ever go to Azure.
fn check_azure_key(vault_url: &str, name: &str, version: &str) -> Result<(), ProviderError> {
    let invalid = |what: &str, value: &str| {
        ProviderError::Message(format!("invalid Azure Key Vault {what}: {value:?}"))
    };
    if !matches_pattern(AZURE_KEY_VAULT_URL_PATTERN, vault_url) {
        return Err(invalid("URL", vault_url));
    }
    if !matches_pattern(AZURE_KEY_NAME_PATTERN, name) {
        return Err(invalid("key name", name));
    }
    if !matches_pattern(AZURE_KEY_VERSION_PATTERN, version) {
        return Err(invalid("key version", version));
    }
    Ok(())
}

fn bind_with_azure(
    sk_bytes: &[u8],
    inputs: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Vec<u8>>, ProviderError> {
    let vault_url = inputs.get(AZURE_VAULT_URL_REF).cloned().unwrap_or_default();
    let key_name = inputs.get(AZURE_KEY_NAME_REF).cloned().unwrap_or_default();
    let key_version = inputs
        .get(AZURE_KEY_VERSION_REF)
        .cloned()
        .unwrap_or_default();
    check_azure_key(&vault_url, &key_name, &key_version)?;
    let rsa_present = inputs
        .get(RSA_PUB_KEY_REF_NAME)
        .is_some_and(|v| !v.is_empty());
    let sealed = if rsa_present {
        bind_offline_rsa(sk_bytes, inputs, &[])?[SEALED_SECRET_KEY_REF_NAME].clone()
    } else {
        cloud_kms::azure_kms_encrypt_default(&vault_url, &key_name, &key_version, sk_bytes)?
    };
    let mut reference = BTreeMap::new();
    reference.insert(AZURE_VAULT_URL_REF.to_string(), vault_url.into_bytes());
    reference.insert(AZURE_KEY_NAME_REF.to_string(), key_name.into_bytes());
    if !key_version.is_empty() {
        reference.insert(AZURE_KEY_VERSION_REF.to_string(), key_version.into_bytes());
    }
    reference.insert(SEALED_SECRET_KEY_REF_NAME.to_string(), sealed);
    Ok(reference)
}

/// An asymmetric key is used by its version, a symmetric one without.
fn is_valid_gcp_resource_name(resource_path: &str, symmetric_algo: bool) -> bool {
    matches_pattern(GCP_RESOURCE_NAME_PATTERN, resource_path)
        && (symmetric_algo != resource_path.contains("/cryptoKeyVersions/"))
}

fn bind(
    provider_id: &str,
    sk_bytes: &[u8],
    inputs: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Vec<u8>>, ProviderError> {
    match provider_id {
        PASSWORD_PROVIDER_ID => bind_with_password(sk_bytes, inputs),
        AWS_PROVIDER_ID => bind_with_aws(sk_bytes, inputs),
        GCP_PROVIDER_ID => bind_with_gcp(sk_bytes, inputs),
        AZURE_PROVIDER_ID => bind_with_azure(sk_bytes, inputs),
        _ => Err(ProviderError::Message(format!(
            "unknown environment provider: {provider_id}"
        ))),
    }
}

fn reference_str<'a>(reference: &'a BTreeMap<String, Vec<u8>>, key: &str) -> &'a [u8] {
    reference.get(key).map(Vec::as_slice).unwrap_or(&[])
}

fn unbind_aws(reference: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, ProviderError> {
    let arn = String::from_utf8_lossy(reference_str(reference, AWS_ARN_REF_NAME)).into_owned();
    if !matches_pattern(AWS_KMS_ARN_PATTERN, &arn) {
        return Err(ProviderError::InvalidAwsArn);
    }
    let sealed = reference_str(reference, SEALED_SECRET_KEY_REF_NAME);
    if sealed.is_empty() {
        return Err(ProviderError::InvalidSealedSecretKeyRef);
    }
    let algorithm =
        String::from_utf8_lossy(reference_str(reference, AWS_ALG_REF_NAME)).into_owned();
    if algorithm.is_empty() {
        return Err(ProviderError::InvalidAwsAlgorithm);
    }
    cloud_kms::aws_kms_decrypt(sealed, &arn, &algorithm)
}

fn unbind_gcp(reference: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, ProviderError> {
    let Some(sym) = reference.get(GCP_SYMM_ALGO_REF) else {
        return Err(ProviderError::InvalidGcpAlgorithm);
    };
    let symmetric = sym.first().is_some_and(|byte| *byte == 1);
    let resource_name =
        String::from_utf8_lossy(reference_str(reference, GCP_RESOURCE_NAME_REF)).into_owned();
    if !is_valid_gcp_resource_name(&resource_name, symmetric) {
        return Err(ProviderError::InvalidGcpResourceName);
    }
    let sealed = reference_str(reference, SEALED_SECRET_KEY_REF_NAME);
    if sealed.is_empty() {
        return Err(ProviderError::InvalidSealedSecretKeyRef);
    }
    cloud_kms::gcp_kms_decrypt_default(&resource_name, sealed, symmetric)
}

fn unbind_azure(reference: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, ProviderError> {
    let vault_url =
        String::from_utf8_lossy(reference_str(reference, AZURE_VAULT_URL_REF)).into_owned();
    let key_name =
        String::from_utf8_lossy(reference_str(reference, AZURE_KEY_NAME_REF)).into_owned();
    let key_version =
        String::from_utf8_lossy(reference_str(reference, AZURE_KEY_VERSION_REF)).into_owned();
    check_azure_key(&vault_url, &key_name, &key_version)?;
    let sealed = reference_str(reference, SEALED_SECRET_KEY_REF_NAME);
    if sealed.is_empty() {
        return Err(ProviderError::Message(
            "sealed secret key is missing in the reference".to_string(),
        ));
    }
    cloud_kms::azure_kms_decrypt_default(&vault_url, &key_name, &key_version, sealed)
}

fn unbind(
    provider_id: &str,
    reference: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>, ProviderError> {
    match provider_id {
        PASSWORD_PROVIDER_ID => unbind_with_password_ref(reference, None),
        AWS_PROVIDER_ID => unbind_aws(reference),
        GCP_PROVIDER_ID => unbind_gcp(reference),
        AZURE_PROVIDER_ID => unbind_azure(reference),
        _ => Err(ProviderError::Message(format!(
            "unknown environment provider: {provider_id}"
        ))),
    }
}

pub fn new_env(
    provider_id: &str,
    env_name: &str,
    env_type: &str,
    inputs: &BTreeMap<String, String>,
    quantum_safe: bool,
) -> Result<Environment, ProviderError> {
    if !provider_ids().contains(&provider_id) {
        return Err(ProviderError::Message(format!(
            "unknown environment provider: {provider_id}"
        )));
    }
    for arg in get_args(provider_id) {
        if arg.required && inputs.get(arg.id).is_none_or(String::is_empty) {
            return Err(ProviderError::Message(format!(
                "missing required input: {}",
                arg.id
            )));
        }
    }
    let (mut env, secret_key) = Environment::new(env_name, env_type, quantum_safe)?;
    let sk_bytes = secret_key.bytes()?;
    let binding = SecretBinding {
        provider: provider_id.to_string(),
        reference: bind(provider_id, &sk_bytes, inputs)?,
    };
    env.binding = binding.to_slv_string().map_err(ProviderError::Message)?;
    Ok(env)
}

pub fn get_secret_key_from_secret_binding(binding: &str) -> Result<SecretKey, ProviderError> {
    if binding.is_empty() {
        return Err(ProviderError::BindingUnspecified);
    }
    let binding = SecretBinding::from_string(binding)?;
    let secret_key_bytes = unbind(&binding.provider, &binding.reference)?;
    let mut secret_key = SecretKey::from_bytes(&secret_key_bytes)?;
    secret_key.restrict_serialization();
    Ok(secret_key)
}

/// Opens a binding with a password that the user has just entered for it.
pub fn open_with_password(binding: &str, password: &[u8]) -> Result<SecretKey, ProviderError> {
    let binding = SecretBinding::from_string(binding)?;
    let bytes = open_sealed_key(sealed_key(&binding.reference)?, password)?;
    let mut secret_key = SecretKey::from_bytes(&bytes)?;
    secret_key.restrict_serialization();
    Ok(secret_key)
}

/// Saves the password of a binding in the keychain, where SLV looks for it from then on.
pub fn save_password(binding: &str, password: &[u8]) -> Result<(), ProviderError> {
    let binding = SecretBinding::from_string(binding)?;
    let sealed = sealed_key(&binding.reference)?;
    keystore::put(sealed, password, false)
        .map_err(|e| ProviderError::Message(format!("the password was not saved: {e}")))
}

/// What everybody may know about an environment. A binding to a key service is part of it, because
/// it is of no use without the permission to use the key. But with one that has a password,
/// everybody could try passwords.
pub fn shareable(mut env: Environment) -> Environment {
    if !has_shareable_binding(&env) {
        env.binding.clear();
    }
    env
}

/// The definition of an environment that can be given to anybody.
pub fn shareable_definition(env: &Environment) -> Result<String, String> {
    shareable(env.clone()).to_def_str(false)
}

pub fn has_shareable_binding(env: &Environment) -> bool {
    SecretBinding::from_string(&env.binding)
        .is_ok_and(|binding| binding.provider != PASSWORD_PROVIDER_ID)
}

/// Testable password unbind using an explicit password instead of env/TTY.
#[cfg(test)]
pub(crate) fn unbind_password_for_test(
    reference: &BTreeMap<String, Vec<u8>>,
    password: &str,
) -> Result<Vec<u8>, ProviderError> {
    unbind_with_password_ref(reference, Some(password))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::fs;
    use std::path::Path;

    #[test]
    fn password_binding_fixture_round_trips_and_unbinds() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/environments/environments.json");
        let fixture: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        let entry = &fixture["password_user"];
        let binding_str = entry["binding"].as_str().unwrap();
        let parsed = SecretBinding::from_string(binding_str).unwrap();
        assert_eq!(parsed.provider, PASSWORD_PROVIDER_ID);
        assert!(parsed.reference.contains_key(SEALED_SECRET_KEY_REF_NAME));
        let parsed_again = SecretBinding::from_string(&parsed.to_slv_string().unwrap()).unwrap();
        assert_eq!(parsed_again.provider, parsed.provider);
        assert_eq!(parsed_again.reference, parsed.reference);

        let password = entry["password"].as_str().unwrap();
        let sk_bytes = unbind_password_for_test(&parsed.reference, password).unwrap();
        let mut secret_key = SecretKey::from_bytes(&sk_bytes).unwrap();
        secret_key.restrict_serialization();
        assert!(secret_key.to_slv_string().is_empty());
        // Password-derived env keys use the PQ public key by default.
        let public_key = secret_key.public_key(true).unwrap();
        assert_eq!(
            public_key.to_slv_string().unwrap(),
            entry["public_key"].as_str().unwrap()
        );
        assert!(unbind_password_for_test(&parsed.reference, "wrong-password").is_err());
        let mut opened = open_with_password(binding_str, password.as_bytes()).unwrap();
        assert!(opened.to_slv_string().is_empty(), "it must not be shown");
        assert_eq!(opened.public_key(true).unwrap().owner(), public_key.owner());
        let error = open_with_password(binding_str, b"wrong-password").err();
        assert_eq!(error, Some(ProviderError::InvalidPassword));
    }

    fn encoded(provider: &str, reference: &[(&str, &[u8])]) -> String {
        let reference = reference.iter().map(|(k, v)| (k.to_string(), v.to_vec()));
        let binding = SecretBinding {
            provider: provider.to_string(),
            reference: reference.collect(),
        };
        binding.to_slv_string().unwrap()
    }

    #[test]
    fn a_definition_for_others_never_has_a_binding_with_a_password() {
        let binding = |provider: &str| encoded(provider, &[("x", b"y")]);
        let shared = |binding: String| {
            let env = Environment {
                public_key: "key".to_string(),
                binding,
                ..Default::default()
            };
            let definition = shareable_definition(&env).unwrap();
            Environment::from_def_str(&definition).unwrap().binding
        };
        for provider in [AWS_PROVIDER_ID, GCP_PROVIDER_ID, AZURE_PROVIDER_ID] {
            assert_eq!(shared(binding(provider)), binding(provider));
        }
        for private in [binding(PASSWORD_PROVIDER_ID), "SLV_ESB_X".to_string()] {
            assert_eq!(shared(private), "");
        }
    }

    /// Anybody can write a binding. Nothing may be sent anywhere before its target is checked, or
    /// the access token of whoever opens it would go to the author.
    #[test]
    fn azure_bindings_only_lead_to_azure() {
        let unbind_error = |url: &str, name: &str, version: &str| {
            let reference = [
                (AZURE_VAULT_URL_REF, url.as_bytes()),
                (AZURE_KEY_NAME_REF, name.as_bytes()),
                (AZURE_KEY_VERSION_REF, version.as_bytes()),
                (SEALED_SECRET_KEY_REF_NAME, b"sealed"),
            ];
            let binding = encoded(AZURE_PROVIDER_ID, &reference);
            get_secret_key_from_secret_binding(&binding)
                .err()
                .unwrap()
                .to_string()
        };
        let good = "https://myvault.vault.azure.net/";
        for url in [
            "",
            "https://evil.example/",
            "http://myvault.vault.azure.net/",
            "https://myvault.vault.azure.net.evil.example/",
            "https://evil.example/.vault.azure.net/",
            "https://evil.example#.vault.azure.net/",
            "https://user@evil.example/?.vault.azure.net/",
            "https://myvault.vault.azure.net:8443/",
            "https://myvault.vault.azure.net/\n",
        ] {
            let error = unbind_error(url, "key", "");
            assert!(error.starts_with("invalid Azure Key Vault URL"), "{error}");
        }
        for name in ["", "../secrets/other", "key/encrypt?x=", "a b"] {
            let error = unbind_error(good, name, "");
            assert!(error.starts_with("invalid Azure Key Vault key name"));
        }
        for version in ["../x", "1?api-version=1", "a/b"] {
            let error = unbind_error(good, "key", version);
            assert!(error.starts_with("invalid Azure Key Vault key version"));
        }
        assert_eq!(check_azure_key(good, "My-Key1", ""), Ok(()));
        let version = "78deebed173b48e48f55abf87ed4cf71";
        assert_eq!(check_azure_key(good, "My-Key1", version), Ok(()));
    }

    #[test]
    fn gcp_resource_names_are_checked_as_a_whole() {
        let key = "projects/p-1/locations/europe-west1/keyRings/ring_1/cryptoKeys/key";
        let version = format!("{key}/cryptoKeyVersions/2");
        let domain = "projects/example.com:p-1/locations/global/keyRings/r/cryptoKeys/k";
        for (name, symmetric) in [(key, true), (domain, true), (&version, false)] {
            assert!(is_valid_gcp_resource_name(name, symmetric), "{name}");
            assert!(!is_valid_gcp_resource_name(name, !symmetric), "{name}");
        }
        for name in [
            "",
            "projects/",
            "projects/x?locations/keyRings/cryptoKeys/",
            "projects/../locations/l/keyRings/r/cryptoKeys/k",
            "projects/p/locations/l/keyRings/r/cryptoKeys/k/",
            "projects/p/locations/l/keyRings/r/cryptoKeys/k:other?",
            "projects/p/locations/l/keyRings/r/cryptoKeys/k\n",
            " projects/p/locations/l/keyRings/r/cryptoKeys/k",
        ] {
            assert!(!is_valid_gcp_resource_name(name, true), "{name}");
        }
    }
}
