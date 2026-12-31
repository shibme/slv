//! OS keyring and local xipher-encrypted keystore fallback.

use crate::commons;
use crate::config;
use sha2::{Digest, Sha256, Sha512};
use std::fs;
use std::path::{Path, PathBuf};

pub const KEYRING_SERVICE_NAME: &str = config::APP_NAME_LOWERCASE;
pub const KEYSTORE_DIR_NAME: &str = "keystore";
pub const ERR_NOT_FOUND: &str = "data not found in keystore";

fn keystore_dir() -> Result<PathBuf, String> {
    Ok(config::get_app_data_dir()?.join(KEYSTORE_DIR_NAME))
}

fn store_id(id: &[u8]) -> String {
    let digest = Sha256::digest(id);
    commons::encode(&digest)
}

fn local_encrypt(payload_id: &[u8], payload: &[u8]) -> Result<Vec<u8>, String> {
    let seed = Sha512::digest(payload_id);
    let mut seed_arr = [0u8; 64];
    seed_arr.copy_from_slice(&seed);
    let xsk = xipher::SecretKey::from_seed(seed_arr)
        .map_err(|e| format!("error writing data to keystore: {e}"))?;
    xsk.encrypt(payload, true, false)
        .map_err(|e| format!("error encrypting data for keystore: {e}"))
}

fn local_decrypt(payload_id: &[u8], encrypted: &[u8]) -> Result<Vec<u8>, String> {
    let seed = Sha512::digest(payload_id);
    let mut seed_arr = [0u8; 64];
    seed_arr.copy_from_slice(&seed);
    let xsk = xipher::SecretKey::from_seed(seed_arr)
        .map_err(|e| format!("error reading data from keystore: {e}"))?;
    xsk.decrypt(encrypted)
        .map_err(|e| format!("error reading data from keystore: {e}"))
}

fn put_to_key_store_at(
    dir: &Path,
    store_id: &str,
    payload_id: &[u8],
    payload: &[u8],
) -> Result<(), String> {
    let ciphertext = local_encrypt(payload_id, payload)?;
    commons::create_private_dir(dir)
        .map_err(|e| format!("error creating keystore directory: {e}"))?;
    commons::write_private(dir.join(store_id), ciphertext)
        .map_err(|e| format!("error writing data to keystore: {e}"))
}

fn get_from_key_store_at(dir: &Path, store_id: &str, payload_id: &[u8]) -> Result<Vec<u8>, String> {
    let store_path = dir.join(store_id);
    if commons::file_exists(&store_path) {
        // Whoever can read the file can decrypt it. Older versions have let everybody do that.
        #[cfg(unix)]
        let _ = {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&store_path, fs::Permissions::from_mode(0o600))
        };
        let encrypted =
            fs::read(&store_path).map_err(|e| format!("error reading data from keystore: {e}"))?;
        if !encrypted.is_empty() {
            return local_decrypt(payload_id, &encrypted);
        }
    }
    Err(ERR_NOT_FOUND.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyringError {
    NoEntry,
    Denied(String),
    Other(String),
}

impl std::fmt::Display for KeyringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyringError::NoEntry => write!(f, "no matching entry found in secure storage"),
            KeyringError::Denied(err) | KeyringError::Other(err) => write!(f, "{err}"),
        }
    }
}

trait KeyringBackend {
    fn set(&self, store_id: &str, payload: &[u8]) -> Result<(), KeyringError>;
    fn get(&self, store_id: &str) -> Result<Vec<u8>, KeyringError>;
}

struct OsKeyring;

fn looks_like_keyring_denial(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("user interaction is not allowed")
        || lower.contains("user canceled")
        || lower.contains("user cancelled")
        || lower.contains("operation not permitted")
        || lower.contains("permission denied")
        || lower.contains("access denied")
        || lower.contains("authorization denied")
        || lower.contains("not authorized")
}

#[cfg(not(target_os = "macos"))]
fn classify_keyring_error(
    no_entry: bool,
    no_access: Option<String>,
    message: String,
) -> KeyringError {
    if no_entry {
        KeyringError::NoEntry
    } else if let Some(err) = no_access {
        KeyringError::Denied(err)
    } else if looks_like_keyring_denial(&message) {
        KeyringError::Denied(message)
    } else {
        KeyringError::Other(message)
    }
}

#[cfg(target_os = "linux")]
fn map_keyring_error(err: keyring::Error) -> KeyringError {
    match err {
        keyring::Error::NoEntry => KeyringError::NoEntry,
        keyring::Error::NoStorageAccess(err) => KeyringError::Denied(err.to_string()),
        other => classify_keyring_error(false, None, other.to_string()),
    }
}

#[cfg(target_os = "windows")]
fn map_windows_keyring_error(err: keyring_core::Error) -> KeyringError {
    match err {
        keyring_core::Error::NoEntry => KeyringError::NoEntry,
        keyring_core::Error::NoStorageAccess(err) => KeyringError::Denied(err.to_string()),
        other => classify_keyring_error(false, None, other.to_string()),
    }
}

/// The values in the keychain of macOS begin with one of these, because `/usr/bin/security` can't
/// print every byte. The names are those of a Go library that the first versions of SLV used, and
/// what they have stored is still there.
#[cfg(any(target_os = "macos", test))]
const GO_KEYRING_ENCODED_PREFIX: &str = "go-keyring-encoded:";
#[cfg(any(target_os = "macos", test))]
const GO_KEYRING_BASE64_PREFIX: &str = "go-keyring-base64:";
#[cfg(target_os = "macos")]
const SECURITY_BINARY: &str = "/usr/bin/security";
#[cfg(target_os = "macos")]
const MAX_SECURITY_LINE_LEN: usize = 4095;

/// A text for a shell, with quotes if it needs them.
pub(crate) fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    let needs_quote = value.chars().any(|ch| {
        !(ch.is_ascii_alphanumeric()
            || ch == '_'
            || matches!(ch, '@' | '%' | '+' | '=' | ':' | ',' | '.' | '/' | '-'))
    });
    if needs_quote {
        format!("'{}'", value.replace('\'', "'\"'\"'"))
    } else {
        value.to_string()
    }
}

#[cfg(any(target_os = "macos", test))]
fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(value.len() / 2);
    let bytes = value.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        out.push(((high << 4) | low) as u8);
    }
    Some(out)
}

#[cfg(any(target_os = "macos", test))]
fn decode_keychain_output(output: &[u8]) -> Result<Vec<u8>, KeyringError> {
    let text = match std::str::from_utf8(output) {
        Ok(text) => text.trim().to_string(),
        Err(_) => {
            let mut bytes = output;
            while bytes.first().is_some_and(u8::is_ascii_whitespace) {
                bytes = &bytes[1..];
            }
            while bytes.last().is_some_and(u8::is_ascii_whitespace) {
                bytes = &bytes[..bytes.len() - 1];
            }
            return Ok(bytes.to_vec());
        }
    };
    if let Some(encoded) = text.strip_prefix(GO_KEYRING_ENCODED_PREFIX) {
        return decode_hex(encoded)
            .ok_or_else(|| KeyringError::Other("invalid value in the keychain".to_string()));
    }
    if let Some(encoded) = text.strip_prefix(GO_KEYRING_BASE64_PREFIX) {
        use base64::Engine;
        return base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|err| KeyringError::Other(err.to_string()));
    }
    Ok(text.into_bytes())
}

#[cfg(target_os = "macos")]
fn map_security_io_error(err: std::io::Error) -> KeyringError {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        KeyringError::Denied(err.to_string())
    } else {
        KeyringError::Other(err.to_string())
    }
}

#[cfg(target_os = "macos")]
fn map_security_failure(output: &std::process::Output) -> KeyringError {
    let mut message = String::from_utf8_lossy(&output.stdout).into_owned();
    message.push_str(&String::from_utf8_lossy(&output.stderr));
    classify_security_failure(output.status.code(), message.trim().to_string())
}

/// `security` says in the language of the system what is wrong. But its exit code is always the last byte
/// of the error code that macOS has for it.
#[cfg(any(target_os = "macos", test))]
fn classify_security_failure(exit_code: Option<i32>, message: String) -> KeyringError {
    match exit_code {
        Some(44) => KeyringError::NoEntry,
        // Nobody can be asked, or whoever was asked has said no or canceled it.
        Some(36 | 51 | 128) => KeyringError::Denied(message),
        _ if message.contains("could not be found") => KeyringError::NoEntry,
        _ if looks_like_keyring_denial(&message) => KeyringError::Denied(message),
        _ => KeyringError::Other(message),
    }
}

#[cfg(target_os = "macos")]
impl KeyringBackend for OsKeyring {
    fn set(&self, store_id: &str, payload: &[u8]) -> Result<(), KeyringError> {
        use base64::Engine;
        use std::io::Write;
        use std::process::{Command, Stdio};

        let encoded = format!(
            "{GO_KEYRING_BASE64_PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(payload)
        );
        let command = format!(
            "add-generic-password -U -s {} -a {} -w {}\n",
            shell_quote(KEYRING_SERVICE_NAME),
            shell_quote(store_id),
            shell_quote(&encoded)
        );
        if command.len() > MAX_SECURITY_LINE_LEN {
            return Err(KeyringError::Other(
                "secret data too large for macOS keychain".to_string(),
            ));
        }
        let mut child = Command::new(SECURITY_BINARY)
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(map_security_io_error)?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(command.as_bytes())
                .map_err(map_security_io_error)?;
        }
        let output = child.wait_with_output().map_err(map_security_io_error)?;
        if output.status.success() {
            Ok(())
        } else {
            Err(map_security_failure(&output))
        }
    }

    fn get(&self, store_id: &str) -> Result<Vec<u8>, KeyringError> {
        use std::process::Command;

        let output = Command::new(SECURITY_BINARY)
            .args([
                "find-generic-password",
                "-s",
                KEYRING_SERVICE_NAME,
                "-wa",
                store_id,
            ])
            .output()
            .map_err(map_security_io_error)?;
        if output.status.success() {
            decode_keychain_output(&output.stdout)
        } else {
            Err(map_security_failure(&output))
        }
    }
}

/// The value of an entry, which can be UTF-16 if another Windows program has written it.
#[cfg(target_os = "windows")]
fn decode_windows_credential_blob(blob: &[u8]) -> Vec<u8> {
    if blob.is_empty()
        || !blob.len().is_multiple_of(2)
        || (!blob.contains(&0) && std::str::from_utf8(blob).is_ok())
    {
        return blob.to_vec();
    }
    let (pairs, _) = blob.as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    let mut index = 0usize;
    while index < units.len() {
        let unit = units[index];
        if (0xd800..0xdc00).contains(&unit)
            && index + 1 < units.len()
            && (0xdc00..0xe000).contains(&units[index + 1])
        {
            index += 2;
        } else if (0xd800..0xe000).contains(&unit) {
            return blob.to_vec();
        } else {
            index += 1;
        }
    }
    match String::from_utf16(&units) {
        Ok(text) => text.into_bytes(),
        Err(_) => blob.to_vec(),
    }
}

#[cfg(target_os = "windows")]
fn ensure_windows_store() -> Result<(), KeyringError> {
    static INIT: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    INIT.get_or_init(|| {
        let store = windows_native_keyring_store::Store::new().map_err(|e| e.to_string())?;
        keyring_core::set_default_store(store);
        Ok(())
    })
    .clone()
    .map_err(KeyringError::Other)
}

#[cfg(target_os = "windows")]
fn windows_entry(store_id: &str) -> Result<keyring_core::Entry, KeyringError> {
    ensure_windows_store()?;
    // Every version of SLV has used this name.
    let target = format!("{KEYRING_SERVICE_NAME}:{store_id}");
    let modifiers = std::collections::HashMap::from([("target", target.as_str())]);
    keyring_core::Entry::new_with_modifiers(KEYRING_SERVICE_NAME, store_id, &modifiers)
        .map_err(map_windows_keyring_error)
}

#[cfg(target_os = "windows")]
impl KeyringBackend for OsKeyring {
    fn set(&self, store_id: &str, payload: &[u8]) -> Result<(), KeyringError> {
        let entry = windows_entry(store_id)?;
        entry.set_secret(payload).map_err(map_windows_keyring_error)
    }

    fn get(&self, store_id: &str) -> Result<Vec<u8>, KeyringError> {
        let entry = windows_entry(store_id)?;
        let blob = entry.get_secret().map_err(map_windows_keyring_error)?;
        Ok(decode_windows_credential_blob(&blob))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl KeyringBackend for OsKeyring {
    fn set(&self, store_id: &str, payload: &[u8]) -> Result<(), KeyringError> {
        let entry =
            keyring::Entry::new(KEYRING_SERVICE_NAME, store_id).map_err(map_keyring_error)?;
        entry.set_secret(payload).map_err(map_keyring_error)
    }

    fn get(&self, store_id: &str) -> Result<Vec<u8>, KeyringError> {
        let entry =
            keyring::Entry::new(KEYRING_SERVICE_NAME, store_id).map_err(map_keyring_error)?;
        entry.get_secret().map_err(map_keyring_error)
    }
}

/// Once the user has denied access to the keychain, SLV doesn't ask again in this process.
static KEYRING_DISABLED: std::sync::Mutex<Option<KeyringError>> = std::sync::Mutex::new(None);

fn keyring_resolution() -> Result<(), KeyringError> {
    KEYRING_DISABLED
        .lock()
        .expect("keyring latch lock")
        .clone()
        .map_or(Ok(()), Err)
}

fn latch_keyring_denial(err: &KeyringError) {
    if matches!(err, KeyringError::Denied(_)) {
        let mut guard = KEYRING_DISABLED.lock().expect("keyring latch lock");
        if guard.is_none() {
            *guard = Some(err.clone());
        }
    }
}

fn os_keyring_set(store_id: &str, payload: &[u8]) -> Result<(), KeyringError> {
    keyring_resolution()?;
    let result = OsKeyring.set(store_id, payload);
    if let Err(err) = &result {
        latch_keyring_denial(err);
    }
    result
}

fn os_keyring_get(store_id: &str) -> Result<Vec<u8>, KeyringError> {
    keyring_resolution()?;
    let result = OsKeyring.get(store_id);
    if let Err(err) = &result {
        latch_keyring_denial(err);
    }
    result
}

#[cfg(test)]
fn put_with_backend(
    backend: &impl KeyringBackend,
    store_dir: &Path,
    id: &[u8],
    payload: &[u8],
    use_local_store: bool,
) -> Result<(), String> {
    let store_id = store_id(id);
    match backend.set(&store_id, payload) {
        Ok(()) => Ok(()),
        Err(_err) if use_local_store => put_to_key_store_at(store_dir, &store_id, id, payload),
        Err(err) => Err(format!("error saving data to keystore: {err}")),
    }
}

#[cfg(test)]
fn get_with_backend(
    backend: &impl KeyringBackend,
    store_dir: &Path,
    id: &[u8],
    use_local_store: bool,
) -> Result<Vec<u8>, String> {
    let store_id = store_id(id);
    match backend.get(&store_id) {
        Ok(payload) => Ok(payload),
        Err(KeyringError::NoEntry) => Err(ERR_NOT_FOUND.to_string()),
        Err(_err) if use_local_store => get_from_key_store_at(store_dir, &store_id, id),
        Err(err) => Err(format!("error reading data from keystore: {err}")),
    }
}

/// Stores a value in the keychain. If there is none, it goes into a file, if that is allowed.
pub fn put(id: &[u8], payload: &[u8], use_local_store: bool) -> Result<(), String> {
    let store_id = store_id(id);
    match os_keyring_set(&store_id, payload) {
        Ok(()) => Ok(()),
        Err(_err) if use_local_store => {
            put_to_key_store_at(&keystore_dir()?, &store_id, id, payload)
        }
        Err(err) => Err(format!("error saving data to keystore: {err}")),
    }
}

/// Reads a value from the keychain. The file only counts if there is no keychain, and not if the
/// keychain doesn't know the value, which is `ERR_NOT_FOUND`.
pub fn get(id: &[u8], use_local_store: bool) -> Result<Vec<u8>, String> {
    let store_id = store_id(id);
    match os_keyring_get(&store_id) {
        Ok(payload) => Ok(payload),
        Err(KeyringError::NoEntry) => Err(ERR_NOT_FOUND.to_string()),
        Err(_err) if use_local_store => get_from_key_store_at(&keystore_dir()?, &store_id, id),
        Err(err) => Err(format!("error reading data from keystore: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use serde_json::Value;

    #[test]
    fn a_value_from_an_old_file_can_be_read() {
        let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/keystore/keystore.json");
        let fixture: Value =
            serde_json::from_str(&fs::read_to_string(fixture_path).unwrap()).unwrap();
        let id = fixture["id"].as_str().unwrap().as_bytes();
        let payload = base64::engine::general_purpose::STANDARD
            .decode(fixture["payload_b64"].as_str().unwrap())
            .unwrap();
        let encrypted = base64::engine::general_purpose::STANDARD
            .decode(fixture["encrypted_b64"].as_str().unwrap())
            .unwrap();
        assert_eq!(store_id(id), fixture["store_id"].as_str().unwrap());
        assert_eq!(local_decrypt(id, &encrypted).unwrap(), payload);

        let temp = tempfile::tempdir().unwrap();
        let sid = store_id(id);
        put_to_key_store_at(temp.path(), &sid, id, &payload).unwrap();
        assert_eq!(
            get_from_key_store_at(temp.path(), &sid, id).unwrap(),
            payload
        );
    }

    #[derive(Default)]
    struct MockKeyring {
        entries: std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
        fail_set: bool,
        fail_get: bool,
    }

    impl KeyringBackend for MockKeyring {
        fn set(&self, store_id: &str, payload: &[u8]) -> Result<(), KeyringError> {
            if self.fail_set {
                return Err(KeyringError::Other("mock backend unavailable".to_string()));
            }
            self.entries
                .lock()
                .unwrap()
                .insert(store_id.to_string(), payload.to_vec());
            Ok(())
        }

        fn get(&self, store_id: &str) -> Result<Vec<u8>, KeyringError> {
            if self.fail_get {
                return Err(KeyringError::Other("mock backend unavailable".to_string()));
            }
            self.entries
                .lock()
                .unwrap()
                .get(store_id)
                .cloned()
                .ok_or(KeyringError::NoEntry)
        }
    }

    #[test]
    fn keyring_mock_precedence_and_local_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let id = b"binding-id";
        let store_dir = temp.path().join("keystore");

        // Primary keyring path.
        let mock = MockKeyring::default();
        put_with_backend(&mock, &store_dir, id, b"payload", false).unwrap();
        assert_eq!(
            get_with_backend(&mock, &store_dir, id, false).unwrap(),
            b"payload"
        );
        assert!(!store_dir.exists());

        // NoEntry is reported as ERR_NOT_FOUND and does not fall back.
        assert_eq!(
            get_with_backend(&mock, &store_dir, b"missing", true),
            Err(ERR_NOT_FOUND.to_string())
        );

        // Backend failure with local store allowed writes/reads xipher-encrypted fallback.
        let failing = MockKeyring {
            fail_set: true,
            fail_get: true,
            ..MockKeyring::default()
        };
        put_with_backend(&failing, &store_dir, id, b"local-secret", true).unwrap();
        assert!(store_dir.exists());
        assert_eq!(
            get_with_backend(&failing, &store_dir, id, true).unwrap(),
            b"local-secret"
        );
        // Without a file, the problem is reported.
        let err = put_with_backend(&failing, &store_dir, id, b"x", false).unwrap_err();
        assert!(err.starts_with("error saving data to keystore: mock backend unavailable"));
        let err = get_with_backend(&failing, &store_dir, id, false).unwrap_err();
        assert!(err.starts_with("error reading data from keystore: mock backend unavailable"));
        // A value that is in neither of them is no other problem.
        assert_eq!(
            get_with_backend(&failing, &store_dir, b"absent", true),
            Err(ERR_NOT_FOUND.to_string())
        );
    }

    #[test]
    fn the_language_of_macos_makes_no_difference() {
        let classify = |exit_code, message: &str| {
            classify_security_failure(Some(exit_code), message.to_string())
        };
        for message in [
            "The specified item could not be found in the keychain.",
            "Das angegebene Objekt wurde nicht im Schlüsselbund gefunden.",
            "",
        ] {
            assert_eq!(classify(44, message), KeyringError::NoEntry, "{message}");
        }
        let german = "Der Vorgang wurde abgebrochen.";
        for exit_code in [36, 51, 128] {
            let denied = KeyringError::Denied(german.to_string());
            assert_eq!(classify(exit_code, german), denied, "{exit_code}");
        }
        assert_eq!(classify(1, german), KeyringError::Other(german.to_string()));
        let english = "User canceled the operation.";
        let denied = KeyringError::Denied(english.to_string());
        assert_eq!(classify(1, english), denied);
    }

    #[test]
    fn values_from_every_version_can_be_read_from_the_keychain() {
        use base64::Engine;
        let payload = b"\x00binary-slv-profile-key\xff";
        let encoded = format!(
            "{GO_KEYRING_BASE64_PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(payload)
        );
        assert_eq!(
            decode_keychain_output(format!("{encoded}\n").as_bytes()).unwrap(),
            payload
        );
        assert_eq!(
            decode_keychain_output(format!("{GO_KEYRING_ENCODED_PREFIX}00ff\n").as_bytes())
                .unwrap(),
            vec![0x00, 0xff]
        );
        assert_eq!(
            decode_keychain_output(b"  plain value \n").unwrap(),
            b"plain value"
        );
        assert_eq!(shell_quote("slv"), "slv");
        assert_eq!(
            shell_quote("go-keyring-base64:abc+/="),
            "go-keyring-base64:abc+/="
        );
        assert_eq!(shell_quote("value with space"), "'value with space'");
        assert_eq!(shell_quote("a'b"), "'a'\"'\"'b'");
    }
}
