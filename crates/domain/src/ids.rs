//! Typed identities and deterministic ID derivation.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::digest::Sha256Digest;

/// Stable namespace for all deterministic IDs in this application.
///
/// Changing this constant invalidates every derived identity, so it is a
/// versioned part of the corpus contract.
const ID_NAMESPACE: Uuid = Uuid::from_u128(0x9f2a_1c5e_6b74_4d3a_9e01_5c8d_2f6a_7b10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corpus {
    Legi,
    Bofip,
    Jade,
}

impl Corpus {
    pub const ALL: [Corpus; 3] = [Corpus::Legi, Corpus::Bofip, Corpus::Jade];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Legi => "legi",
            Self::Bofip => "bofip",
            Self::Jade => "jade",
        }
    }
}

impl fmt::Display for Corpus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Corpus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "legi" => Ok(Self::Legi),
            "bofip" => Ok(Self::Bofip),
            "jade" => Ok(Self::Jade),
            other => Err(format!("unknown corpus {other:?}")),
        }
    }
}

macro_rules! uuid_id {
    ($name:ident) => {
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(value).map(Self)
            }
        }
    };
}

uuid_id!(DocumentId);
uuid_id!(VersionId);
uuid_id!(UnitId);
uuid_id!(ChunkId);

/// A content-addressed artifact identity, stored as `sha256:<hex>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArtifactId(pub String);

impl ArtifactId {
    pub fn from_digest(digest: Sha256Digest) -> Self {
        Self(format!("sha256:{}", digest.to_hex()))
    }
}

impl fmt::Display for ArtifactId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Deterministic document identity from `(corpus, exact source_id)`.
pub fn document_id(corpus: Corpus, source_id: &str) -> DocumentId {
    let key = format!("document:{}:{}", corpus.as_str(), source_id);
    DocumentId(Uuid::new_v5(&ID_NAMESPACE, key.as_bytes()))
}

/// Deterministic version identity from document, source version key and content.
pub fn version_id(
    document: DocumentId,
    version_key: &str,
    content_digest: Sha256Digest,
) -> VersionId {
    let key = format!(
        "version:{}:{}:{}",
        document.0,
        version_key,
        content_digest.to_hex()
    );
    VersionId(Uuid::new_v5(&ID_NAMESPACE, key.as_bytes()))
}

/// Deterministic text-unit identity. Ordinals are one-based within a version.
pub fn unit_id(
    version: VersionId,
    unit_kind: &str,
    ordinal: u32,
    content_digest: Sha256Digest,
) -> UnitId {
    let key = format!(
        "unit:{}:{}:{}:{}",
        version.0,
        unit_kind,
        ordinal,
        content_digest.to_hex()
    );
    UnitId(Uuid::new_v5(&ID_NAMESPACE, key.as_bytes()))
}

/// Deterministic chunk identity. Never rely on ordinal alone.
pub fn chunk_id(
    unit: UnitId,
    chunker_version: &str,
    ordinal: u32,
    content_digest: Sha256Digest,
) -> ChunkId {
    let key = format!(
        "chunk:{}:{}:{}:{}",
        unit.0,
        chunker_version,
        ordinal,
        content_digest.to_hex()
    );
    ChunkId(Uuid::new_v5(&ID_NAMESPACE, key.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_deterministic_and_corpus_scoped() {
        let a = document_id(Corpus::Legi, "LEGIARTI000020194702");
        let b = document_id(Corpus::Legi, "LEGIARTI000020194702");
        let c = document_id(Corpus::Jade, "LEGIARTI000020194702");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn content_digest_changes_version_identity() {
        let doc = document_id(Corpus::Legi, "X");
        let one = version_id(doc, "v1", Sha256Digest::of_bytes(b"one"));
        let two = version_id(doc, "v1", Sha256Digest::of_bytes(b"two"));
        assert_ne!(one, two);
    }

    #[test]
    fn artifact_id_is_content_addressed() {
        let digest = Sha256Digest::of_bytes(b"artifact");
        let id = ArtifactId::from_digest(digest);
        assert_eq!(id.0, format!("sha256:{}", digest.to_hex()));
    }
}
