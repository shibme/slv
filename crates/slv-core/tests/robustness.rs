use slv_core::commons;
use slv_core::crypto::{PublicKey, SealedSecret, SecretKey, WrappedKey};
use slv_core::environments::Environment;
use slv_core::vaults::Vault;

fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

#[test]
fn parsers_do_not_panic_on_malformed_inputs() {
    let mut seed = 0x9e3779b97f4a7c15u64;
    for _ in 0..400 {
        let len = (rng(&mut seed) % 64) as usize;
        let bytes: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
        let text: String = bytes.iter().map(|b| (*b % 95 + 32) as char).collect();
        let _ = PublicKey::from_bytes(&bytes);
        let _ = SecretKey::from_bytes(&bytes);
        let _ = SecretKey::from_string(&text);
        let _ = PublicKey::from_string(&text);
        let _ = SealedSecret::from_string(&text);
        let _ = WrappedKey::from_string(&text);
        let _ = commons::decode(&text);
        let _ = commons::decompress(&bytes);
        let _ = commons::parse_yaml_value(&bytes);
        let _ = commons::marshal_yaml_value(&serde_json::Value::String(text.clone()));
        let _ = Environment::from_def_str(&format!("SLV_EDS_{text}"));
    }
    // Sanity: malformed vault file returns an error rather than panicking.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("bad.slv.yaml");
    std::fs::write(&path, "not: [valid").unwrap();
    assert!(Vault::open(path.to_str().unwrap()).is_err());
}
