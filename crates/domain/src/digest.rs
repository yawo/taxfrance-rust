//! Content digests and canonical, length-prefixed hashing.
//!
//! The corpus uses SHA-256 for every new identity and provenance digest. A
//! canonical hash is built from length-prefixed fields so that concatenating
//! `ab` + `c` cannot collide with `a` + `bc`.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

/// A SHA-256 digest.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha256Digest([u8; 32]);

#[derive(Debug, Error)]
pub enum DigestError {
    #[error("invalid SHA-256 hex digest: {0}")]
    InvalidHex(String),
}

impl Sha256Digest {
    pub fn of_bytes(bytes: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        Self(hasher.finalize().into())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn parse_hex(value: &str) -> Result<Self, DigestError> {
        let bytes = hex::decode(value).map_err(|_| DigestError::InvalidHex(value.to_owned()))?;
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| DigestError::InvalidHex(value.to_owned()))?;
        Ok(Self(bytes))
    }

    /// Short prefix used in logs and machine-readable reports.
    pub fn short(&self) -> String {
        self.to_hex()[..12].to_owned()
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha256:{}", self.to_hex())
    }
}

impl Serialize for Sha256Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Sha256Digest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse_hex(&value).map_err(serde::de::Error::custom)
    }
}

/// A canonical hasher that feeds a domain separator and length-prefixed fields.
pub struct CanonicalHasher {
    hasher: Sha256,
}

impl CanonicalHasher {
    pub fn new(domain: &str) -> Self {
        let mut this = Self {
            hasher: Sha256::new(),
        };
        this.field("domain", domain.as_bytes());
        this
    }

    pub fn field(&mut self, name: &str, value: &[u8]) -> &mut Self {
        self.hasher.update((name.len() as u64).to_le_bytes());
        self.hasher.update(name.as_bytes());
        self.hasher.update((value.len() as u64).to_le_bytes());
        self.hasher.update(value);
        self
    }

    pub fn field_str(&mut self, name: &str, value: &str) -> &mut Self {
        self.field(name, value.as_bytes())
    }

    pub fn field_opt_str(&mut self, name: &str, value: Option<&str>) -> &mut Self {
        match value {
            Some(value) => {
                self.field(&format!("{name}.present"), b"1");
                self.field(name, value.as_bytes())
            }
            None => self.field(&format!("{name}.present"), b"0"),
        }
    }

    pub fn field_u64(&mut self, name: &str, value: u64) -> &mut Self {
        self.field(name, &value.to_le_bytes())
    }

    pub fn field_i64(&mut self, name: &str, value: i64) -> &mut Self {
        self.field(name, &value.to_le_bytes())
    }

    pub fn finish(&self) -> Sha256Digest {
        Sha256Digest(self.hasher.clone().finalize().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_round_trips_as_hex() {
        let digest = Sha256Digest::of_bytes(b"bonjour");
        let parsed = Sha256Digest::parse_hex(&digest.to_hex()).unwrap();
        assert_eq!(digest, parsed);
    }

    #[test]
    fn length_prefixing_prevents_concatenation_collisions() {
        let mut a = CanonicalHasher::new("test");
        a.field_str("x", "ab").field_str("y", "c");
        let mut b = CanonicalHasher::new("test");
        b.field_str("x", "a").field_str("y", "bc");
        assert_ne!(a.finish(), b.finish());
    }

    #[test]
    fn domain_separator_changes_hash() {
        let a = CanonicalHasher::new("one").finish();
        let b = CanonicalHasher::new("two").finish();
        assert_ne!(a, b);
    }
}
