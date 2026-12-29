//! Environments, their definitions and their bindings, also as the first versions of SLV wrote them.

use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::{Oaep, PrivateKey};
use serde_json::Value;
use sha2::Sha256;
use slv_core::commons;
use slv_core::crypto::SecretKey;
use slv_core::environments::{EnvManifest, Environment, SERVICE, USER};
use slv_core::envproviders::{self, SecretBinding};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn fixture_path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(rel)
}

fn read_json(rel: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(fixture_path(rel)).unwrap()).unwrap()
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
fn definitions_and_manifests_from_the_first_versions_can_be_read() {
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

    let manifest = EnvManifest::get_manifest(
        fixture_path("manifests/environments.yaml")
            .to_str()
            .unwrap(),
    )
    .unwrap();
    let root = manifest.get_root().unwrap();
    assert_eq!(root.name, "alice");
    assert_eq!(root.env_type, USER);
    assert_eq!(manifest.list_envs().len(), 1);
    assert_eq!(manifest.list_envs()[0].name, "service-pq");

    let self_env: Environment =
        commons::read_from_yaml(fixture_path("manifests/self.yaml")).unwrap();
    assert_eq!(self_env.name, "alice-pwd");
    assert_eq!(self_env.env_type, USER);
    assert!(!self_env.binding.is_empty());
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

    // In an old manifest, the long key stays as it is, so that only the change shows up in Git.
    let path = work.join("old.yaml").to_str().unwrap().to_string();
    fs::copy(fixture_path("manifests/environments.yaml"), &path).unwrap();
    let old_yaml = fs::read_to_string(&path).unwrap();
    let mut manifest = EnvManifest::get_manifest(&path).unwrap();
    let (root, existing) = (manifest.root.clone(), manifest.list_envs()[0].clone());
    let added = new_env("added", false);
    manifest.put_env(added.clone()).unwrap();
    let manifest = EnvManifest::get_manifest(&path).unwrap();
    assert_eq!(manifest.root, root);
    assert_eq!(manifest.get_env(&existing.public_key), Some(&existing));
    assert_eq!(manifest.get_env(&added.public_key), Some(&added));
    let long_key = format!("\n    ? {}\n    :   ", existing.public_key);
    assert!(old_yaml.contains(&long_key));
    assert!(fs::read_to_string(&path).unwrap().contains(&long_key));
}

/// Whoever can read a profile could try passwords, for as long as they like.
#[test]
fn a_key_with_nothing_but_a_password_never_gets_into_a_profile() {
    let work = unique_test_dir("shared-bindings");
    let path = work.join("environments.yaml").to_str().unwrap().to_string();
    let person: Environment = commons::read_from_yaml(fixture_path("manifests/self.yaml")).unwrap();
    assert!(!person.binding.is_empty());
    let mut machine = Environment::new("machine", SERVICE, false).unwrap().0;
    let sealed_by_a_key_service = &read_json("providers/offline_rsa.json")["binding"];
    machine.binding = sealed_by_a_key_service.as_str().unwrap().to_string();

    let mut manifest = EnvManifest::new_manifest(&path).unwrap();
    manifest.put_env(person.clone()).unwrap();
    manifest.put_env(machine.clone()).unwrap();
    manifest.set_root(person.clone()).unwrap();

    let manifest = EnvManifest::get_manifest(&path).unwrap();
    let shared = Environment {
        binding: String::new(),
        ..person
    };
    assert_eq!(manifest.get_env(&shared.public_key), Some(&shared));
    assert_eq!(manifest.get_root(), Some(&shared));
    assert_eq!(manifest.get_env(&machine.public_key), Some(&machine));
}

#[test]
fn a_key_can_be_sealed_without_access_to_the_cloud() {
    let fixture = read_json("providers/offline_rsa.json");
    // One that an old version has made.
    let parsed = SecretBinding::from_string(fixture["binding"].as_str().unwrap()).unwrap();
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
    let sk_bytes = private_key.decrypt(padding, sealed).unwrap();
    let mut secret_key = SecretKey::from_bytes(&sk_bytes).unwrap();
    secret_key.restrict_serialization();
    let public_key = secret_key.public_key(true).unwrap();
    assert_eq!(
        public_key.to_slv_string().unwrap(),
        fixture["public_key"].as_str().unwrap()
    );

    // And a new one.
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
    let new = SecretBinding::from_string(&env.binding).unwrap();
    assert_eq!(new.provider, "aws");
    assert_eq!(new.reference["alg"], b"RSAES_OAEP_SHA_256");
    let decoded = private_key
        .decrypt(Oaep::<Sha256>::new(), &new.reference["ssk"])
        .unwrap();
    let mut secret_key = SecretKey::from_bytes(&decoded).unwrap();
    let public_key = secret_key.public_key(true).unwrap();
    assert_eq!(public_key.to_slv_string().unwrap(), env.public_key);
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
