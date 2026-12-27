//! The formats of keys, vaults and definitions. The files in `tests/fixtures` come from the first
//! versions of SLV, which were written in Go, and every version has to read them.

use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use slv_core::commons;
use slv_core::crypto::{self, KeyType, PublicKey, SealedSecret, SecretKey, WrappedKey};
use slv_core::vaults::{Vault, VaultError};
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

fn copy_dir_all(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_all(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

fn key_from_fixture(keys_json: &Value, name: &str) -> (String, SecretKey, PublicKey) {
    let entry = keys_json["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["name"] == name)
        .unwrap();
    let secret_str = entry["secret_key"].as_str().unwrap().to_string();
    let secret = SecretKey::from_string(&secret_str).unwrap();
    let public = PublicKey::from_string(entry["public_key"].as_str().unwrap()).unwrap();
    (secret_str, secret, public)
}

#[test]
fn keys_and_sealed_values_from_the_first_versions_can_be_read() {
    let keys = read_json("keys/keys.json");
    for entry in keys["keys"].as_array().unwrap() {
        let secret = SecretKey::from_string(entry["secret_key"].as_str().unwrap()).unwrap();
        assert_eq!(
            secret.to_slv_string(),
            entry["secret_key"].as_str().unwrap(),
            "secret string roundtrip for {}",
            entry["name"]
        );
        let decoded = commons::decode(secret.to_slv_string().split('_').nth(2).unwrap()).unwrap();
        assert_eq!(
            SecretKey::from_bytes(&decoded).unwrap().to_slv_string(),
            secret.to_slv_string()
        );

        let mut secret_for_ec = secret.clone();
        let mut secret_for_pq = secret.clone();
        let ec = secret_for_ec.public_key(false).unwrap();
        let pq = secret_for_pq.public_key(true).unwrap();
        assert_eq!(
            ec.to_slv_string().unwrap(),
            entry["public_ec"].as_str().unwrap()
        );
        assert_eq!(
            pq.to_slv_string().unwrap(),
            entry["public_pq"].as_str().unwrap()
        );
        assert_eq!(
            ec.key_type(),
            KeyType::from_byte(entry["key_type"].as_str().unwrap().as_bytes()[0])
        );
        let pk = PublicKey::from_string(entry["public_key"].as_str().unwrap()).unwrap();
        assert_eq!(
            pk.to_slv_string().unwrap(),
            entry["public_key"].as_str().unwrap()
        );
        assert_eq!(
            pk.to_bytes().unwrap(),
            commons::decode(
                entry["public_key"]
                    .as_str()
                    .unwrap()
                    .split('_')
                    .nth(2)
                    .unwrap()
            )
            .unwrap()
        );
    }

    // Password-derived key: deterministic public key, non-exportable secret raw bytes.
    let pwd_fixture = &keys["password_key"];
    let pwd = pwd_fixture["password"].as_str().unwrap();
    let mut pwd_sk = SecretKey::new_for_password(pwd.as_bytes(), KeyType::Environment).unwrap();
    let pwd_pk = pwd_sk.public_key(true).unwrap();
    assert_eq!(
        PublicKey::from_string(&pwd_pk.to_slv_string().unwrap())
            .unwrap()
            .to_slv_string()
            .unwrap(),
        pwd_pk.to_slv_string().unwrap()
    );
    // Password KDF uses a random salt, so the fixture public key cannot be
    // regenerated from the password alone; it must still parse.
    assert!(PublicKey::from_string(pwd_fixture["public_key"].as_str().unwrap()).is_ok());
    assert_eq!(pwd_sk.to_slv_string(), "");
    assert_eq!(
        pwd_sk.bytes().unwrap_err().to_string(),
        pwd_fixture["serialize_error_text"].as_str().unwrap()
    );

    // Restricted serialization on a regular key.
    let restricted = &keys["restricted_key"];
    let mut restricted_sk = SecretKey::from_bytes(
        &base64::engine::general_purpose::STANDARD
            .decode(restricted["secret_bytes"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(restricted_sk.to_slv_string().starts_with("SLV_ESK_"));
    assert_eq!(restricted["secret_str"].as_str().unwrap(), "");
    restricted_sk.restrict_serialization();
    assert_eq!(restricted_sk.to_slv_string(), "");

    // Sealed/wrapped fixtures.
    let vaults = read_json("vaults/vaults.json");
    let env_pq_secret_entry = keys["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["name"] == "env-pq")
        .unwrap();
    let env_pq_secret =
        SecretKey::from_string(env_pq_secret_entry["secret_key"].as_str().unwrap()).unwrap();
    let env_ecc_secret_entry = keys["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["name"] == "env-ecc")
        .unwrap();
    let env_ecc_secret =
        SecretKey::from_string(env_ecc_secret_entry["secret_key"].as_str().unwrap()).unwrap();

    let sealed_hashed =
        SealedSecret::from_string(vaults["crypto"]["sealed_hashed"].as_str().unwrap()).unwrap();
    assert_eq!(
        sealed_hashed.to_slv_string(),
        vaults["crypto"]["sealed_hashed"].as_str().unwrap()
    );
    assert_eq!(
        sealed_hashed.hash(),
        commons::encode(
            &base64::engine::general_purpose::STANDARD
                .decode(vaults["crypto"]["hash_b64"].as_str().unwrap())
                .unwrap()
        )
    );
    assert_eq!(
        crypto::hash_secret(b"sealed-secret-plain"),
        base64::engine::general_purpose::STANDARD
            .decode(vaults["crypto"]["hash_b64"].as_str().unwrap())
            .unwrap()
    );
    assert_eq!(
        env_pq_secret.decrypt_secret(&sealed_hashed).unwrap(),
        b"sealed-secret-plain"
    );

    let sealed_unhashed =
        SealedSecret::from_string(vaults["crypto"]["sealed_unhashed"].as_str().unwrap()).unwrap();
    assert_eq!(sealed_unhashed.hash(), "");
    assert_eq!(
        env_ecc_secret.decrypt_secret(&sealed_unhashed).unwrap(),
        b"sealed-ecc-plain"
    );

    let wrapped =
        WrappedKey::from_string(vaults["crypto"]["wrapped_key"].as_str().unwrap()).unwrap();
    assert_eq!(
        wrapped.to_slv_string(),
        vaults["crypto"]["wrapped_key"].as_str().unwrap()
    );
    let unwrapped = env_pq_secret.decrypt_key(&wrapped).unwrap();
    assert_eq!(unwrapped.to_slv_string(), env_pq_secret.to_slv_string());

    // What is sealed now can be opened again.
    let public =
        PublicKey::from_string(env_pq_secret_entry["public_key"].as_str().unwrap()).unwrap();
    let secret = public.encrypt_secret(b"a new value", true).unwrap();
    assert_eq!(
        secret.hash(),
        commons::encode(&crypto::hash_secret(b"a new value"))
    );
    assert_eq!(
        env_pq_secret.decrypt_secret(&secret).unwrap(),
        b"a new value"
    );
}

#[test]
fn vaults_from_the_first_versions_can_be_read() {
    let keys = read_json("keys/keys.json");
    let vaults = read_json("vaults/vaults.json");
    let env_pq_secret = SecretKey::from_string(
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
    let vault_key_secret = SecretKey::from_string(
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

    let temp = tempfile::tempdir().unwrap();
    copy_dir_all(&fixture_path("vaults"), temp.path());

    // ECC vault: plaintext, encrypted, large multi-chunk secret, shared accessor.
    let ecc_path = temp.path().join("ecc.slv.yaml");
    let mut ecc = Vault::open(ecc_path.to_str().unwrap()).unwrap();
    assert_eq!(ecc.name(), "ecc-vault");
    assert!(ecc.is_locked());
    assert_eq!(ecc.get_value("api_key").unwrap_err(), VaultError::Locked);
    assert!(matches!(
        ecc.unlock(&vault_key_secret),
        Err(VaultError::NotAccessible) | Err(VaultError::Message(_))
    ));
    ecc.unlock(&env_ecc_secret).unwrap();
    assert!(!ecc.is_locked());
    assert_eq!(ecc.get_value("plain_text").unwrap(), b"hello plaintext");
    assert_eq!(ecc.get_value("api_key").unwrap(), b"secret-value-123");
    let large = ecc.get_value("large_secret").unwrap();
    let large_fixture = &vaults["ecc_vault"]["large_secret"];
    assert_eq!(
        large.len() as u64,
        large_fixture["length"].as_u64().unwrap()
    );
    assert_eq!(
        Sha256::digest(&large)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        large_fixture["sha256"].as_str().unwrap()
    );
    let item = ecc.get("api_key").unwrap();
    assert!(!item.is_plaintext());
    assert!(item.encrypted_at().is_some());
    let accessors = ecc.list_accessors().unwrap();
    assert_eq!(accessors.len(), 2);
    assert!(ecc.is_accessible_by(&env_pq_secret));

    // Unlock the same vault with the PQ accessor.
    let mut ecc_pq = Vault::open(ecc_path.to_str().unwrap()).unwrap();
    ecc_pq.unlock(&env_pq_secret).unwrap();
    assert_eq!(ecc_pq.get_value("api_key").unwrap(), b"secret-value-123");

    // PQ hashed vault with namespace and hashes.
    let pq_path = temp.path().join("pq-hashed.slv.yaml");
    let mut pq = Vault::open(pq_path.to_str().unwrap()).unwrap();
    assert_eq!(pq.name(), "pq-hashed-vault");
    assert_eq!(pq.namespace(), "default");
    pq.unlock(&env_pq_secret).unwrap();
    assert_eq!(
        pq.get_value("db_password").unwrap(),
        b"postgres://user:pass@localhost/db"
    );
    assert_eq!(pq.get_value("plain_config").unwrap(), b"config-value");
    let hashed_item = pq.get("db_password").unwrap();
    assert_eq!(hashed_item.hash().len(), 7); // base32 no padding of 4 bytes
    assert_eq!(
        hashed_item.hash(),
        commons::encode(&crypto::hash_secret(b"postgres://user:pass@localhost/db"))
    );

    // Ref/deref fixture.
    let ref_vault_path = temp.path().join("ref-source.slv.yaml");
    let mut ref_vault = Vault::open(ref_vault_path.to_str().unwrap()).unwrap();
    ref_vault.unlock(&env_pq_secret).unwrap();
    let app_file = temp.path().join("app.yaml");
    let expected = vaults["ref_vault"]["deref_preview"].as_str().unwrap();
    let preview = ref_vault.deref(app_file.to_str().unwrap(), true).unwrap();
    assert_eq!(String::from_utf8(preview).unwrap(), expected);
    assert_eq!(
        fs::read_to_string(&app_file).unwrap(),
        vaults["ref_vault"]["ref_file_bytes"].as_str().unwrap()
    );
}

#[test]
fn a_vault_can_be_made_changed_and_shared() {
    let keys = read_json("keys/keys.json");
    let (_, _, env_pq_pub) = key_from_fixture(&keys, "env-pq");
    let (_, _, env_ecc_pub) = key_from_fixture(&keys, "env-ecc");
    let env_pq_secret = SecretKey::from_string(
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

    let temp = tempfile::tempdir().unwrap();
    let vault_path = temp.path().join("created.slv.yaml");
    let mut vault = Vault::new(
        vault_path.to_str().unwrap(),
        "created",
        "ns",
        true,
        true,
        std::slice::from_ref(&env_pq_pub),
    )
    .unwrap();
    assert!(commons::file_exists(&vault_path));
    let written = fs::read_to_string(&vault_path).unwrap();
    assert!(written.starts_with(commons::SLV_YAML_NOTICE));

    vault.put("plain", b"plain-value", false).unwrap();
    vault.put("secret", b"secret-value", true).unwrap();
    let reloaded = Vault::open(vault_path.to_str().unwrap()).unwrap();
    assert!(reloaded.is_locked());
    assert_eq!(reloaded.get_value("plain").unwrap(), b"plain-value");
    let mut unlocked = Vault::open(vault_path.to_str().unwrap()).unwrap();
    unlocked.unlock(&env_pq_secret).unwrap();
    assert_eq!(unlocked.get_value("secret").unwrap(), b"secret-value");
    let secret_item = unlocked.get("secret").unwrap();
    assert_eq!(
        secret_item.hash(),
        commons::encode(&crypto::hash_secret(b"secret-value"))
    );

    // Share, revoke, delete.
    assert!(unlocked.share(&env_ecc_pub).unwrap());
    assert!(!unlocked.share(&env_ecc_pub).unwrap());
    assert_eq!(unlocked.list_accessors().unwrap().len(), 2);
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
    let mut ecc_access = Vault::open(vault_path.to_str().unwrap()).unwrap();
    ecc_access.unlock(&env_ecc_secret).unwrap();
    assert_eq!(ecc_access.get_value("secret").unwrap(), b"secret-value");
    unlocked.revoke(&[env_ecc_pub], true).unwrap();
    assert_eq!(unlocked.list_accessors().unwrap().len(), 1);
    assert_eq!(unlocked.get_value("secret").unwrap(), b"secret-value");
    let mut revoked_access = Vault::open(vault_path.to_str().unwrap()).unwrap();
    assert!(matches!(
        revoked_access.unlock(&env_ecc_secret),
        Err(VaultError::NotAccessible) | Err(VaultError::Message(_))
    ));
    unlocked.delete_item("plain").unwrap();
    assert!(!unlocked.item_exists("plain"));

    // Import from YAML and ENV.
    let import_vault_path = temp.path().join("import.slv.yaml");
    let mut import_vault = Vault::new(
        import_vault_path.to_str().unwrap(),
        "import",
        "",
        false,
        true,
        std::slice::from_ref(&env_pq_pub),
    )
    .unwrap();
    import_vault
        .import(b"k1: v1\nk2: v2\n", false, true)
        .unwrap();
    assert_eq!(import_vault.get_value("k2").unwrap(), b"v2");
    let conflict = import_vault
        .import(b"k1: changed\n", false, true)
        .unwrap_err();
    assert_eq!(conflict.to_string(), "the name k1 already exists");
    import_vault.import(b"k1: changed\n", true, true).unwrap();
    assert_eq!(import_vault.get_value("k1").unwrap(), b"changed");
    import_vault
        .import(b"# comment\nk3=plain\nexport k4='quoted'\n", false, false)
        .unwrap();
    assert_eq!(import_vault.get_value("k3").unwrap(), b"plain");
    assert_eq!(import_vault.get_value("k4").unwrap(), b"quoted");
    assert!(import_vault.get("k3").unwrap().is_plaintext());

    // References in a file, and back.
    let ref_vault_path = temp.path().join("ref.slv.yaml");
    let mut ref_vault = Vault::new(
        ref_vault_path.to_str().unwrap(),
        "app",
        "",
        false,
        true,
        std::slice::from_ref(&env_pq_pub),
    )
    .unwrap();
    let config_file = temp.path().join("config.yaml");
    fs::write(
        &config_file,
        "app:\n  token: tok\n  nested:\n    - val\n  num: 42\n",
    )
    .unwrap();
    let result = ref_vault
        .ref_file(config_file.to_str().unwrap(), "app", false, true, false)
        .unwrap();
    assert_eq!((result.format, result.count), ("YAML", 2));
    assert_eq!(
        result.content,
        "app:\n  token: '{{SLV.app.app__app__token}}'\n  nested:\n    - '{{SLV.app.app__app__nested__0}}'\n  num: 42\n"
    );
    assert_eq!(fs::read_to_string(&config_file).unwrap(), result.content);
    assert_eq!(ref_vault.get_value("app__app__token").unwrap(), b"tok");
    let preview = ref_vault
        .deref(config_file.to_str().unwrap(), true)
        .unwrap();
    assert_eq!(
        String::from_utf8(preview).unwrap(),
        "app:\n  token: 'tok'\n  nested:\n    - 'val'\n  num: 42\n"
    );

    // K8s secret import/update.
    let k8s_vault_path = temp.path().join("pets.slv.yaml");
    let mut k8s_vault = Vault::new(
        k8s_vault_path.to_str().unwrap(),
        "pets",
        "",
        false,
        true,
        &[env_pq_pub],
    )
    .unwrap();
    let secret_yaml = b"apiVersion: v1\nkind: Secret\nmetadata:\n  name: pets-secret\n  namespace: team\ntype: Opaque\ndata:\n  token: dG9rZW4=\nstringData:\n  user: alice\n";
    k8s_vault.update("", "", "", Some(secret_yaml)).unwrap();
    let reloaded_k8s = Vault::open(k8s_vault_path.to_str().unwrap()).unwrap();
    assert_eq!(reloaded_k8s.name(), "pets-secret");
    assert_eq!(reloaded_k8s.namespace(), "team");
    assert_eq!(reloaded_k8s.vault_type, "Opaque");
    assert!(reloaded_k8s.item_exists("token"));
    assert!(reloaded_k8s.item_exists("user"));
}

#[test]
fn definitions_can_be_read_and_written_again() {
    use slv_core::environments::Environment;
    let fixtures = read_json("environments/environments.json");
    let mut count = 0;
    for env_key in ["password_user", "service_pq", "user_ecc"] {
        let entry = fixtures.get(env_key).unwrap();
        for field in ["def", "def_with_binding", "def_without_binding"] {
            if let Some(eds) = entry.get(field).and_then(Value::as_str) {
                let env = Environment::from_def_str(eds).unwrap();
                assert!(!env.public_key.is_empty(), "{env_key}.{field}");
                let reencoded = env.to_def_str(eds.contains("ESB_")).unwrap();
                let reparsed = Environment::from_def_str(&reencoded).unwrap();
                assert_eq!(reparsed.public_key, env.public_key);
                count += 1;
            }
        }
        if let Some(binding) = entry.get("binding").and_then(Value::as_str) {
            assert!(binding.starts_with("SLV_ESB_"));
        }
    }
    assert!(count >= 3);
}
