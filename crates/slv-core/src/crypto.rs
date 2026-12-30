//! SLV key/ciphertext envelope formats over xipher and seal hashing.

use crate::commons;
use crate::config;
use chrono::{DateTime, TimeZone, Utc};
use std::fmt;
use thiserror::Error;

pub const PUBLIC_KEY_ABBREV: &str = "PK";
pub const SECRET_KEY_ABBREV: &str = "SK";
pub const WRAPPED_KEY_ABBREV: &str = "WK";
pub const SEALED_SECRET_ABBREV: &str = "SS";
pub const SLV_PREFIX: &str = config::APP_NAME_UPPERCASE;
pub const CRYPTO_VERSION: u8 = 1;
pub const HASH_MAX_LENGTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyType {
    /// Environment key (`E`)
    Environment,
    /// Vault key (`V`)
    Vault,
    /// Any other key-type byte present in persisted data.
    Other(u8),
}

impl KeyType {
    pub fn as_byte(self) -> u8 {
        match self {
            KeyType::Environment => b'E',
            KeyType::Vault => b'V',
            KeyType::Other(b) => b,
        }
    }

    pub fn from_byte(byte: u8) -> Self {
        match byte {
            b'E' => KeyType::Environment,
            b'V' => KeyType::Vault,
            other => KeyType::Other(other),
        }
    }

    pub fn as_char(self) -> char {
        self.as_byte() as char
    }
}

impl fmt::Display for KeyType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_char())
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CryptoError {
    #[error("a newer version of SLV has made this")]
    UnsupportedCryptoVersion,
    #[error("a new secret key can't be made")]
    GeneratingSecretKey,
    #[error("the public key can't be derived from the secret key")]
    DerivingPublicKey,
    #[error("this is not a public key of SLV")]
    InvalidPublicKeyFormat,
    #[error("this is not a secret key of SLV")]
    InvalidSecretKeyFormat,
    #[error("encryption failed")]
    EncryptionFailed,
    #[error("decryption failed")]
    DecryptionFailed,
    #[error("the secret key doesn't fit")]
    SecretKeyMismatch,
    #[error("the encrypted text is damaged")]
    InvalidCiphertextFormat,
    #[error("{0}")]
    Other(String),
}

impl From<xipher::Error> for CryptoError {
    fn from(error: xipher::Error) -> Self {
        CryptoError::Other(error.to_string())
    }
}

#[derive(Clone)]
pub struct PublicKey {
    version: u8,
    key_type: KeyType,
    pub_key: xipher::PublicKey,
}

/// Leaves out the middle of a key, for places where nobody needs the whole.
pub fn shorten_key(key: &str) -> String {
    const BEGIN: usize = 12;
    const END: usize = 4;
    match key.is_ascii() && key.len() > BEGIN + END {
        true => format!("{}…{}", &key[..BEGIN], &key[key.len() - END..]),
        false => key.to_string(),
    }
}

impl PublicKey {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        if bytes.len() < 3 {
            return Err(CryptoError::InvalidPublicKeyFormat);
        }
        if bytes[1] != 1 {
            return Err(CryptoError::InvalidPublicKeyFormat);
        }
        if bytes[0] > CRYPTO_VERSION {
            return Err(CryptoError::UnsupportedCryptoVersion);
        }
        let version = bytes[0];
        let key_type = KeyType::from_byte(bytes[2]);
        let pub_key = xipher::PublicKey::parse_public_key(&bytes[3..])
            .map_err(|_| CryptoError::InvalidPublicKeyFormat)?;
        Ok(Self {
            version,
            key_type,
            pub_key,
        })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, CryptoError> {
        let pub_key_bytes = self.pub_key.bytes()?;
        let mut out = Vec::with_capacity(3 + pub_key_bytes.len());
        out.push(self.version);
        out.push(1);
        out.push(self.key_type.as_byte());
        out.extend_from_slice(&pub_key_bytes);
        Ok(out)
    }

    pub fn key_type(&self) -> KeyType {
        self.key_type
    }

    const CLASSIC: u8 = 0;
    const QUANTUM_SAFE: u8 = 2;

    /// The classic key. The quantum-safe one of the same environment starts with it.
    fn classic_part(&self) -> Option<Vec<u8>> {
        let bytes = self.pub_key.bytes().ok()?;
        match bytes.get(1..3)? {
            [0, Self::CLASSIC | Self::QUANTUM_SAFE] => bytes.get(3..35).map(<[u8]>::to_vec),
            _ => None,
        }
    }

    /// What both keys of an environment have in common, and no key of another one.
    pub fn owner(&self) -> Option<Vec<u8>> {
        let own = self.classic_part().or_else(|| self.to_bytes().ok())?;
        Some([&[self.key_type.as_byte()], &own[..]].concat())
    }

    /// True if both keys belong to the same environment, which has one of each kind.
    pub fn has_same_owner(&self, other: &PublicKey) -> bool {
        let owner = self.owner();
        owner.is_some() && owner == other.owner()
    }

    pub fn is_quantum_safe(&self) -> bool {
        self.pub_key
            .bytes()
            .is_ok_and(|bytes| bytes.get(1..3) == Some(&[0, Self::QUANTUM_SAFE]))
    }

    pub fn to_slv_string(&self) -> Result<String, CryptoError> {
        let bytes = self.to_bytes()?;
        Ok(format!(
            "{}_{}{}_{}",
            SLV_PREFIX,
            self.key_type,
            PUBLIC_KEY_ABBREV,
            commons::encode(&bytes)
        ))
    }

    /// The beginning and the end of the key. The keys of all environments begin in the same way, so
    /// it is the end that tells them apart.
    pub fn short(&self) -> String {
        shorten_key(&self.to_slv_string().unwrap_or_default())
    }

    pub fn from_string(value: &str) -> Result<Self, CryptoError> {
        let parts: Vec<&str> = value.split('_').collect();
        if parts.len() != 3 || parts[0] != SLV_PREFIX {
            return Err(CryptoError::InvalidPublicKeyFormat);
        }
        let decoded = commons::decode(parts[2]).map_err(|_| CryptoError::InvalidPublicKeyFormat)?;
        let public_key = Self::from_bytes(&decoded)?;
        let expected = format!("{}{}", public_key.key_type, PUBLIC_KEY_ABBREV);
        if parts[1].chars().count() != 3 || parts[1] != expected {
            return Err(CryptoError::InvalidPublicKeyFormat);
        }
        Ok(public_key)
    }

    fn encrypt(&self, data: &[u8]) -> Result<Ciphered, CryptoError> {
        let ciphertext = self
            .pub_key
            .encrypt(data, true, false)
            .map_err(|_| CryptoError::EncryptionFailed)?;
        Ok(Ciphered {
            version: self.version,
            key_type: self.key_type,
            encrypted_at: Utc::now(),
            encrypted_by: self.to_bytes()?,
            ciphertext,
        })
    }

    pub fn encrypt_key(&self, secret_key: &SecretKey) -> Result<WrappedKey, CryptoError> {
        let secret_key_bytes = secret_key.bytes()?;
        Ok(WrappedKey {
            ciphered: self.encrypt(&secret_key_bytes)?,
        })
    }

    pub fn encrypt_secret(
        &self,
        secret: &[u8],
        hash_enabled: bool,
    ) -> Result<SealedSecret, CryptoError> {
        let hash = if hash_enabled {
            Some(hash_secret(secret))
        } else {
            None
        };
        Ok(SealedSecret {
            ciphered: self.encrypt(secret)?,
            hash,
        })
    }
}

#[derive(Clone)]
pub struct SecretKey {
    version: u8,
    key_type: KeyType,
    priv_key: xipher::SecretKey,
    pq_public_key: Option<PublicKey>,
    ecc_public_key: Option<PublicKey>,
    restricted: bool,
}

impl SecretKey {
    pub fn new(key_type: KeyType) -> Result<Self, CryptoError> {
        let priv_key = xipher::SecretKey::new().map_err(|_| CryptoError::GeneratingSecretKey)?;
        Ok(Self::from_xipher(priv_key, key_type, false))
    }

    pub fn new_for_password(password: &[u8], key_type: KeyType) -> Result<Self, CryptoError> {
        let priv_key = xipher::SecretKey::new_for_password(password)?;
        Ok(Self::from_xipher(priv_key, key_type, true))
    }

    pub fn from_seed(seed: [u8; 64], key_type: KeyType) -> Result<Self, CryptoError> {
        let priv_key = xipher::SecretKey::from_seed(seed)?;
        Ok(Self::from_xipher(priv_key, key_type, false))
    }

    fn from_xipher(priv_key: xipher::SecretKey, key_type: KeyType, restricted: bool) -> Self {
        Self {
            version: CRYPTO_VERSION,
            key_type,
            priv_key,
            pq_public_key: None,
            ecc_public_key: None,
            restricted,
        }
    }

    fn derive_public_key(&self, post_quantum: bool) -> Result<PublicKey, CryptoError> {
        let pub_key = self
            .priv_key
            .public_key(post_quantum)
            .map_err(|_| CryptoError::DerivingPublicKey)?;
        Ok(PublicKey {
            version: self.version,
            key_type: self.key_type,
            pub_key,
        })
    }

    /// The post-quantum or the classic public key. It is only derived once.
    pub fn public_key(&mut self, post_quantum: bool) -> Result<PublicKey, CryptoError> {
        if post_quantum {
            if self.pq_public_key.is_none() {
                self.pq_public_key = Some(self.derive_public_key(true)?);
            }
            Ok(self.pq_public_key.clone().expect("cached"))
        } else {
            if self.ecc_public_key.is_none() {
                self.ecc_public_key = Some(self.derive_public_key(false)?);
            }
            Ok(self.ecc_public_key.clone().expect("cached"))
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        if bytes.len() < 3 {
            return Err(CryptoError::InvalidSecretKeyFormat);
        }
        if bytes[1] != 0 {
            return Err(CryptoError::InvalidSecretKeyFormat);
        }
        if bytes[0] > CRYPTO_VERSION {
            return Err(CryptoError::UnsupportedCryptoVersion);
        }
        let version = bytes[0];
        let key_type = KeyType::from_byte(bytes[2]);
        let priv_key = xipher::SecretKey::parse_secret_key(&bytes[3..])
            .map_err(|_| CryptoError::InvalidSecretKeyFormat)?;
        Ok(Self {
            version,
            key_type,
            priv_key,
            pq_public_key: None,
            ecc_public_key: None,
            restricted: false,
        })
    }

    pub fn from_string(value: &str) -> Result<Self, CryptoError> {
        let parts: Vec<&str> = value.split('_').collect();
        if parts.len() != 3 || parts[0] != SLV_PREFIX {
            return Err(CryptoError::InvalidSecretKeyFormat);
        }
        let decoded = commons::decode(parts[2]).map_err(CryptoError::Other)?;
        let secret_key = Self::from_bytes(&decoded)?;
        let expected = format!("{}{}", secret_key.key_type, SECRET_KEY_ABBREV);
        if parts[1].chars().count() != 3 || parts[1] != expected {
            return Err(CryptoError::InvalidSecretKeyFormat);
        }
        Ok(secret_key)
    }

    pub fn bytes(&self) -> Result<Vec<u8>, CryptoError> {
        let priv_key_bytes = self.priv_key.bytes()?;
        let mut out = Vec::with_capacity(3 + priv_key_bytes.len());
        out.push(self.version);
        out.push(0);
        out.push(self.key_type.as_byte());
        out.extend_from_slice(&priv_key_bytes);
        Ok(out)
    }

    pub fn restrict_serialization(&mut self) {
        self.restricted = true;
    }

    pub fn to_slv_string(&self) -> String {
        if self.restricted {
            return String::new();
        }
        match self.bytes() {
            Ok(bytes) => format!(
                "{}_{}{}_{}",
                SLV_PREFIX,
                self.key_type,
                SECRET_KEY_ABBREV,
                commons::encode(&bytes)
            ),
            Err(_) => String::new(),
        }
    }

    pub fn key_type(&self) -> KeyType {
        self.key_type
    }

    fn decrypt(&self, ciphered: &Ciphered) -> Result<Vec<u8>, CryptoError> {
        let pq_public_key = self.derive_public_key(true)?;
        let ecc_public_key = self.derive_public_key(false)?;
        if !ciphered.is_encrypted_by(&pq_public_key) && !ciphered.is_encrypted_by(&ecc_public_key) {
            return Err(CryptoError::SecretKeyMismatch);
        }
        self.priv_key
            .decrypt(&ciphered.ciphertext)
            .map_err(|_| CryptoError::DecryptionFailed)
    }

    pub fn decrypt_secret(&self, sealed_secret: &SealedSecret) -> Result<Vec<u8>, CryptoError> {
        self.decrypt(&sealed_secret.ciphered)
    }

    pub fn decrypt_key(&self, wrapped_key: &WrappedKey) -> Result<SecretKey, CryptoError> {
        let decrypted_bytes = self.decrypt(&wrapped_key.ciphered)?;
        Self::from_bytes(&decrypted_bytes)
    }
}

pub fn hash_secret(data: &[u8]) -> Vec<u8> {
    // Without a salt, so that the same value always has the same hash. The memory is 64 KiB.
    let mut out = vec![0u8; HASH_MAX_LENGTH];
    crate::argon2id::argon2id(data, &[], 16, 64, 1, &mut out)
        .expect("argon2id hash with fixed parameters");
    out
}

#[derive(Clone)]
pub struct Ciphered {
    version: u8,
    key_type: KeyType,
    encrypted_at: DateTime<Utc>,
    ciphertext: Vec<u8>,
    encrypted_by: Vec<u8>,
}

impl Ciphered {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + self.encrypted_by.len() + self.ciphertext.len());
        out.push(self.version);
        out.push(self.key_type.as_byte());
        out.extend_from_slice(&((self.encrypted_at.timestamp() as u32).to_be_bytes()));
        out.extend_from_slice(&(self.encrypted_by.len() as u16).to_be_bytes());
        out.extend_from_slice(&self.encrypted_by);
        out.extend_from_slice(&self.ciphertext);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        if bytes.len() < 8 {
            return Err(CryptoError::InvalidCiphertextFormat);
        }
        let version = bytes[0];
        let key_type = KeyType::from_byte(bytes[1]);
        let timestamp = u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
        let key_len = u16::from_be_bytes([bytes[6], bytes[7]]) as usize;
        let rest = &bytes[8..];
        if rest.len() < key_len {
            return Err(CryptoError::InvalidCiphertextFormat);
        }
        let encrypted_by = rest[..key_len].to_vec();
        let ciphertext = rest[key_len..].to_vec();
        if version > CRYPTO_VERSION {
            return Err(CryptoError::UnsupportedCryptoVersion);
        }
        // It is also in the public key, so that a value can't pass for one of another kind.
        if encrypted_by.get(2) != Some(&bytes[1]) {
            return Err(CryptoError::InvalidCiphertextFormat);
        }
        let encrypted_at = Utc
            .timestamp_opt(i64::from(timestamp), 0)
            .single()
            .ok_or(CryptoError::InvalidCiphertextFormat)?;
        Ok(Self {
            version,
            key_type,
            encrypted_at,
            ciphertext,
            encrypted_by,
        })
    }

    pub fn is_encrypted_by(&self, public_key: &PublicKey) -> bool {
        public_key
            .to_bytes()
            .map(|bytes| bytes == self.encrypted_by)
            .unwrap_or(false)
    }

    pub fn encrypted_by(&self) -> &[u8] {
        &self.encrypted_by
    }

    pub fn encrypted_by_public_key(&self) -> Result<PublicKey, CryptoError> {
        PublicKey::from_bytes(&self.encrypted_by)
    }

    pub fn encrypted_at(&self) -> DateTime<Utc> {
        self.encrypted_at
    }

    pub fn key_type(&self) -> KeyType {
        self.key_type
    }
}

#[derive(Clone)]
pub struct SealedSecret {
    ciphered: Ciphered,
    hash: Option<Vec<u8>>,
}

impl SealedSecret {
    pub fn to_slv_string(&self) -> String {
        match &self.hash {
            None => format!(
                "{}_{}{}_{}",
                SLV_PREFIX,
                self.ciphered.key_type,
                SEALED_SECRET_ABBREV,
                commons::encode(&self.ciphered.to_bytes())
            ),
            Some(hash) => format!(
                "{}_{}{}_{}_{}",
                SLV_PREFIX,
                self.ciphered.key_type,
                SEALED_SECRET_ABBREV,
                commons::encode(hash),
                commons::encode(&self.ciphered.to_bytes())
            ),
        }
    }

    /// True if a text was made to be a sealed secret, even if it can't be read.
    pub fn is_marked(value: &str) -> bool {
        let mut parts = value.split('_');
        parts.next() == Some(SLV_PREFIX)
            && parts.next().is_some_and(|kind| {
                kind.len() == 3 && kind.is_ascii() && kind.ends_with(SEALED_SECRET_ABBREV)
            })
    }

    pub fn from_string(value: &str) -> Result<Self, CryptoError> {
        let sliced: Vec<&str> = value.split('_').collect();
        if sliced.len() != 3 && sliced.len() != 4 {
            return Err(CryptoError::InvalidCiphertextFormat);
        }
        let decoded = commons::decode(sliced[sliced.len() - 1]).map_err(CryptoError::Other)?;
        let ciphered = Ciphered::from_bytes(&decoded)?;
        let expected = format!("{}{}", ciphered.key_type, SEALED_SECRET_ABBREV);
        if sliced[0] != SLV_PREFIX || sliced[1].chars().count() != 3 || sliced[1] != expected {
            return Err(CryptoError::InvalidCiphertextFormat);
        }
        let mut hash = None;
        if sliced.len() == 4 {
            let decoded_hash = commons::decode(sliced[2]).map_err(CryptoError::Other)?;
            if decoded_hash.len() > HASH_MAX_LENGTH {
                return Err(CryptoError::InvalidCiphertextFormat);
            }
            hash = Some(decoded_hash);
        }
        Ok(Self { ciphered, hash })
    }

    pub fn hash(&self) -> String {
        match &self.hash {
            Some(hash) => commons::encode(hash),
            None => String::new(),
        }
    }

    pub fn encrypted_at(&self) -> DateTime<Utc> {
        self.ciphered.encrypted_at()
    }

    pub fn encrypted_by_public_key(&self) -> Result<PublicKey, CryptoError> {
        self.ciphered.encrypted_by_public_key()
    }

    pub fn is_encrypted_by(&self, public_key: &PublicKey) -> bool {
        self.ciphered.is_encrypted_by(public_key)
    }

    pub fn key_type(&self) -> KeyType {
        self.ciphered.key_type()
    }
}

#[derive(Clone)]
pub struct WrappedKey {
    ciphered: Ciphered,
}

impl WrappedKey {
    pub fn to_slv_string(&self) -> String {
        format!(
            "{}_{}{}_{}",
            SLV_PREFIX,
            self.ciphered.key_type,
            WRAPPED_KEY_ABBREV,
            commons::encode(&self.ciphered.to_bytes())
        )
    }

    pub fn from_string(value: &str) -> Result<Self, CryptoError> {
        let sliced: Vec<&str> = value.split('_').collect();
        if sliced.len() != 3 {
            return Err(CryptoError::InvalidCiphertextFormat);
        }
        let decoded = commons::decode(sliced[sliced.len() - 1]).map_err(CryptoError::Other)?;
        let ciphered = Ciphered::from_bytes(&decoded)?;
        let expected = format!("{}{}", ciphered.key_type, WRAPPED_KEY_ABBREV);
        if sliced[0] != SLV_PREFIX || sliced[1].chars().count() != 3 || sliced[1] != expected {
            return Err(CryptoError::InvalidCiphertextFormat);
        }
        Ok(Self { ciphered })
    }

    pub fn is_encrypted_by(&self, public_key: &PublicKey) -> bool {
        self.ciphered.is_encrypted_by(public_key)
    }

    pub fn encrypted_by_public_key(&self) -> Result<PublicKey, CryptoError> {
        self.ciphered.encrypted_by_public_key()
    }

    pub fn encrypted_at(&self) -> DateTime<Utc> {
        self.ciphered.encrypted_at()
    }

    pub fn key_type(&self) -> KeyType {
        self.ciphered.key_type()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_keys_of_an_environment_are_known_to_belong_together() {
        let keys = |key_type| {
            let mut secret = SecretKey::new(key_type).unwrap();
            [false, true].map(|quantum_safe| secret.public_key(quantum_safe).unwrap())
        };
        let own = keys(KeyType::Environment);
        assert_eq!(own[0].owner(), own[1].owner());
        assert_eq!(
            [&own[0], &own[1]].map(PublicKey::is_quantum_safe),
            [false, true]
        );
        for a in &own {
            assert!(own.iter().all(|b| a.has_same_owner(b)));
            let read_again = PublicKey::from_string(&a.to_slv_string().unwrap()).unwrap();
            assert!(own.iter().all(|b| read_again.has_same_owner(b)));
            for other in keys(KeyType::Environment)
                .iter()
                .chain(&keys(KeyType::Vault))
            {
                assert!(!a.has_same_owner(other));
            }
        }
    }

    #[test]
    fn a_value_of_a_newer_version_or_another_kind_is_refused() {
        let mut key = SecretKey::new(KeyType::Vault).unwrap();
        let sealed = key.public_key(false).unwrap().encrypt_secret(b"x", false);
        let sealed = sealed.unwrap();
        let read = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut bytes = sealed.ciphered.to_bytes();
            change(&mut bytes);
            let kind = char::from(bytes[1]);
            SealedSecret::from_string(&format!("SLV_{kind}SS_{}", commons::encode(&bytes)))
        };
        let same = read(&|_| {}).unwrap();
        assert_eq!(key.decrypt_secret(&same).unwrap(), b"x");
        let newer = read(&|bytes| bytes[0] = CRYPTO_VERSION + 1).err();
        assert_eq!(newer, Some(CryptoError::UnsupportedCryptoVersion));
        for change in [
            &(|bytes: &mut Vec<u8>| bytes[1] = b'E') as &dyn Fn(&mut Vec<u8>),
            &|bytes| bytes[10] = b'E',
            &|bytes| bytes[6..8].copy_from_slice(&[0, 2]),
        ] {
            assert_eq!(
                read(change).err(),
                Some(CryptoError::InvalidCiphertextFormat)
            );
        }
    }
}
