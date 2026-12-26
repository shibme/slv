use base64::Engine;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::{Oaep, PrivateKey};
use serde_json::Value;
use sha2::Sha256;
use slv_core::commons;
use slv_core::crypto::SecretKey;
use slv_core::environments::{EnvManifest, Environment, SERVICE, USER};
use slv_core::envproviders;
use slv_core::helpers;
use slv_core::settings::Settings;
use slv_core::vaults::Vault;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn corpus(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/parity/fixtures/corpus")
        .join(rel)
}

fn read_json(rel: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(corpus(rel)).unwrap()).unwrap()
}

fn unique_test_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-tmp")
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn environment_defs_and_manifests_match_go_fixtures() {
    let fixture = read_json("environments/environments.json");
    for key in ["service_pq", "user_ecc"] {
        let entry = &fixture[key];
        let env = Environment::from_def_str(entry["def"].as_str().unwrap()).unwrap();
        assert_eq!(env.public_key, entry["public_key"].as_str().unwrap());
        assert_eq!(env.name, entry["name"].as_str().unwrap());
        assert_eq!(env.email, entry["email"].as_str().unwrap_or(""));
        assert_eq!(env.env_type, entry["type"].as_str().unwrap());
        let tags: Vec<String> = entry["tags"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
            .unwrap_or_default();
        assert_eq!(env.tags, tags);
        let reencoded = env.to_def_str(false).unwrap();
        let reparsed = Environment::from_def_str(&reencoded).unwrap();
        assert_eq!(reparsed, env);
    }

    let pwd = &fixture["password_user"];
    let env_without =
        Environment::from_def_str(pwd["def_without_binding"].as_str().unwrap()).unwrap();
    assert_eq!(env_without.binding, "");
    assert_eq!(env_without.public_key, pwd["public_key"].as_str().unwrap());
    let env_with = Environment::from_def_str(pwd["def_with_binding"].as_str().unwrap()).unwrap();
    assert_eq!(env_with.binding, pwd["binding"].as_str().unwrap());
    assert_eq!(
        env_with.to_def_str(false).unwrap(),
        env_with.to_def_str(false).unwrap()
    );

    // Go-generated manifests.
    let manifest =
        EnvManifest::get_manifest(corpus("manifests/environments.yaml").to_str().unwrap()).unwrap();
    let root = manifest.get_root().unwrap();
    assert_eq!(root.name, "alice");
    assert_eq!(root.env_type, USER);
    assert_eq!(manifest.list_envs().len(), 1);
    assert_eq!(manifest.list_envs()[0].name, "service-pq");

    let self_env: Environment = commons::read_from_yaml(corpus("manifests/self.yaml")).unwrap();
    assert_eq!(self_env.name, "alice-pwd");
    assert_eq!(self_env.env_type, USER);
    assert!(!self_env.binding.is_empty());

    let settings: Settings = commons::read_from_yaml(corpus("manifests/settings.yaml")).unwrap();
    assert!(settings.allow_changes);
    assert!(settings.allow_create_env);
    assert!(!settings.allow_create_group);
    assert_eq!(settings.sync_interval, 3600);
    assert!(!settings.allow_groups);
    assert!(settings.allow_vault_sharing);
}

/// Quantum-safe public keys are over 2,500 characters, too long for a `key:` line.
#[test]
fn environment_manifests_with_quantum_safe_keys_stay_readable() {
    let work = unique_test_dir("quantum-safe-manifest");
    let new_env = |name, quantum_safe| Environment::new(name, SERVICE, quantum_safe).unwrap().0;

    let path = work.join("new.yaml").to_str().unwrap().to_string();
    let (first, second) = (new_env("first", true), new_env("second", true));
    let mut manifest = EnvManifest::new_manifest(&path).unwrap();
    manifest.put_env(first.clone()).unwrap();
    let mut manifest = EnvManifest::get_manifest(&path).unwrap();
    manifest.put_env(second.clone()).unwrap();
    let mut manifest = EnvManifest::get_manifest(&path).unwrap();
    assert_eq!(manifest.get_env(&first.public_key), Some(&first));
    assert_eq!(manifest.get_env(&second.public_key), Some(&second));
    manifest.delete_env(&first.public_key).unwrap();
    let manifest = EnvManifest::get_manifest(&path).unwrap();
    assert_eq!(manifest.list_envs(), [&second]);

    // Changing a manifest from the Go version keeps its long key as Go wrote it.
    let path = work.join("go.yaml").to_str().unwrap().to_string();
    fs::copy(corpus("manifests/environments.yaml"), &path).unwrap();
    let go_yaml = fs::read_to_string(&path).unwrap();
    let mut manifest = EnvManifest::get_manifest(&path).unwrap();
    let (root, existing) = (manifest.root.clone(), manifest.list_envs()[0].clone());
    let added = new_env("added", false);
    manifest.put_env(added.clone()).unwrap();
    let manifest = EnvManifest::get_manifest(&path).unwrap();
    assert_eq!(manifest.root, root);
    assert_eq!(manifest.get_env(&existing.public_key), Some(&existing));
    assert_eq!(manifest.get_env(&added.public_key), Some(&added));
    let long_key = format!("\n    ? {}\n    :   ", existing.public_key);
    assert!(go_yaml.contains(&long_key));
    assert!(fs::read_to_string(&path).unwrap().contains(&long_key));
}

#[test]
fn offline_rsa_binding_interops_with_go_fixture() {
    let fixture = read_json("providers/offline_rsa.json");
    let binding = fixture["binding"].as_str().unwrap();
    let parsed = envproviders::parse_binding(binding).unwrap();
    assert_eq!(parsed.provider, "aws");
    assert_eq!(
        parsed.reference["arn"],
        fixture["arn"].as_str().unwrap().as_bytes()
    );
    assert_eq!(
        parsed.reference["alg"],
        fixture["algorithm"].as_str().unwrap().as_bytes()
    );
    let sealed = &parsed.reference["ssk"];
    let private_key = PrivateKey::from_pkcs1_pem(fixture["rsa_privkey_pem"].as_str().unwrap())
        .expect("valid RSA private key fixture");
    let padding = Oaep::<Sha256>::new();
    let sk_bytes = private_key
        .decrypt(padding, sealed)
        .expect("Rust decrypts Go RSA-OAEP binding");
    let mut secret_key = SecretKey::from_bytes(&sk_bytes).unwrap();
    secret_key.restrict_serialization();
    let public_key = secret_key.public_key(true).unwrap();
    assert_eq!(
        public_key.to_slv_string().unwrap(),
        fixture["public_key"].as_str().unwrap()
    );

    // Rust binds an offline AWS environment; Go-compatible binding structure & OAEP ciphertext.
    let mut inputs = BTreeMap::new();
    inputs.insert(
        "arn".to_string(),
        fixture["arn"].as_str().unwrap().to_string(),
    );
    inputs.insert(
        "rsa-pubkey".to_string(),
        fixture["rsa_pubkey_pem"].as_str().unwrap().to_string(),
    );
    let env = envproviders::new_env("aws", "aws-offline-rs", "service", &inputs, true).unwrap();
    let parsed_rs = envproviders::parse_binding(&env.binding).unwrap();
    assert_eq!(parsed_rs.provider, "aws");
    assert_eq!(parsed_rs.reference["alg"], b"RSAES_OAEP_SHA_256");
    let decoded = private_key
        .decrypt(Oaep::<Sha256>::new(), &parsed_rs.reference["ssk"])
        .unwrap();
    let mut secret_key = SecretKey::from_bytes(&decoded).unwrap();
    let public_key = secret_key.public_key(true).unwrap();
    assert_eq!(public_key.to_slv_string().unwrap(), env.public_key);

    // Go fixture binding decoded by Rust reference map and base64 round-trip.
    let reencoded = envproviders::encode_binding(&parsed.provider, &parsed.reference).unwrap();
    assert_eq!(
        envproviders::parse_binding(&reencoded).unwrap().reference,
        parsed.reference
    );
}

#[test]
fn vault_info_helper_reports_items_without_touching_user_profile() {
    let work = unique_test_dir("vault-info");
    let source = corpus("vaults/ecc.slv.yaml");
    let vault_path = work.join("ecc.slv.yaml");
    fs::copy(&source, &vault_path).unwrap();
    let keys = read_json("keys/keys.json");
    let env_ecc_secret = SecretKey::from_string(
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
    let mut vault = Vault::open(vault_path.to_str().unwrap()).unwrap();
    // Locked report works without accessors (avoids touching user profile/app data).
    let locked_info = helpers::get_vault_info(&vault, false, false).unwrap();
    assert!(locked_info.locked);
    assert_eq!(locked_info.items["api_key"].value, "(Locked)");
    assert_eq!(locked_info.items["plain_text"].value, "hello plaintext");
    vault.unlock(&env_ecc_secret).unwrap();
    let info = helpers::get_vault_info(&vault, false, false).unwrap();
    assert!(!info.locked);
    assert_eq!(info.items["api_key"].value, "secret-value-123");
    assert!(!info.items["api_key"].plaintext);
    assert!(info.items["plain_text"].plaintext);
    let encoded = helpers::get_vault_info(&vault, false, true).unwrap();
    assert_eq!(encoded.items["api_key"].value, "c2VjcmV0LXZhbHVlLTEyMw==");
    assert_eq!(
        encoded.items["plain_text"].value,
        base64::engine::general_purpose::STANDARD.encode(b"hello plaintext")
    );
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn environment_manifest_put_delete_round_trip() {
    let work = unique_test_dir("env-manifest");
    let manifest_path = work.join("environments.yaml");
    let mut manifest = EnvManifest::new_manifest(manifest_path.to_str().unwrap()).unwrap();
    let (mut service, _) = Environment::new("svc-one", "service", false).unwrap();
    service.set_email("svc@example.com");
    service.add_tags(&["ci".to_string()]);
    manifest.put_env(service.clone()).unwrap();
    let (mut user, _) = Environment::new("alice", "user", false).unwrap();
    user.add_tags(&["dev".to_string()]);
    manifest.set_root(user.clone()).unwrap();
    let reloaded = EnvManifest::get_manifest(manifest_path.to_str().unwrap()).unwrap();
    assert_eq!(reloaded.get_root().unwrap().name, "alice");
    assert_eq!(reloaded.list_envs().len(), 1);
    assert_eq!(
        reloaded.get_env(&service.public_key).unwrap().name,
        "svc-one"
    );
    let mut manifest = reloaded;
    assert!(manifest.set_root(user).is_err());
    let deleted = manifest.delete_env(&service.public_key).unwrap();
    assert_eq!(deleted.name, "svc-one");
    let reloaded = EnvManifest::get_manifest(manifest_path.to_str().unwrap()).unwrap();
    assert!(reloaded.list_envs().is_empty());
    let _ = fs::remove_dir_all(&work);
}
