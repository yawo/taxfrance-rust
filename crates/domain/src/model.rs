//! Canonical corpus records.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::digest::{CanonicalHasher, Sha256Digest};
use crate::ids::{ArtifactId, ChunkId, Corpus, DocumentId, UnitId, VersionId};
use crate::temporal::ValidityState;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceArtifact {
    pub artifact_id: ArtifactId,
    pub corpus: Corpus,
    pub source_key: String,
    pub source_url: String,
    pub source_digest: Option<String>,
    pub sha256: Sha256Digest,
    pub byte_length: u64,
    pub retrieved_at: DateTime<Utc>,
    pub source_published_at: Option<DateTime<Utc>>,
    pub license_id: String,
    pub local_path: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LegalDocument {
    pub document_id: DocumentId,
    pub corpus: Corpus,
    pub source_id: String,
    pub document_kind: String,
    pub parent_source_id: Option<String>,
    pub title: Option<String>,
    pub canonical_uri: Option<String>,
    pub raw_metadata: serde_json::Value,
    pub first_seen_at: DateTime<Utc>,
    /// Derived canonical digest; not a stored column.
    pub content_digest: Sha256Digest,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LegalVersion {
    pub version_id: VersionId,
    pub document_id: DocumentId,
    pub version_key: String,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
    pub validity_state: ValidityState,
    pub publication_date: Option<NaiveDate>,
    pub status: String,
    pub source_artifact_id: ArtifactId,
    pub content_digest: Sha256Digest,
    pub raw_metadata: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextUnit {
    pub unit_id: UnitId,
    pub version_id: Option<VersionId>,
    pub document_id: DocumentId,
    pub unit_kind: String,
    pub ordinal: u32,
    pub source_path: String,
    pub source_element_path: String,
    pub source_member_digest: Sha256Digest,
    pub raw_start: Option<u64>,
    pub raw_end: Option<u64>,
    pub title_context: Option<String>,
    pub raw_text: Option<String>,
    pub display_text: String,
    pub content_digest: Sha256Digest,
    pub normalizer_version: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chunk {
    pub chunk_id: ChunkId,
    pub unit_id: UnitId,
    pub chunker_version: String,
    pub ordinal: u32,
    pub byte_start: u32,
    pub byte_end: u32,
    pub content_digest: Sha256Digest,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteOutcome {
    Inserted,
    Unchanged,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextUnitWithChunks {
    pub unit: TextUnit,
    pub chunks: Vec<Chunk>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentView {
    pub document: LegalDocument,
    pub versions: Vec<LegalVersion>,
    pub units: Vec<TextUnitWithChunks>,
    pub source: Option<SourceArtifact>,
}

pub fn document_content_digest(
    corpus: Corpus,
    source_id: &str,
    document_kind: &str,
    parent_source_id: Option<&str>,
    title: Option<&str>,
    canonical_uri: Option<&str>,
) -> Sha256Digest {
    let mut hasher = CanonicalHasher::new("frenchadmin.document/v1");
    hasher
        .field_str("corpus", corpus.as_str())
        .field_str("source_id", source_id)
        .field_str("document_kind", document_kind)
        .field_opt_str("parent_source_id", parent_source_id)
        .field_opt_str("title", title)
        .field_opt_str("canonical_uri", canonical_uri);
    hasher.finish()
}

#[allow(clippy::too_many_arguments)]
pub fn version_content_digest(
    document_id: DocumentId,
    version_key: &str,
    valid_from: Option<NaiveDate>,
    valid_to: Option<NaiveDate>,
    validity_state: ValidityState,
    publication_date: Option<NaiveDate>,
    status: &str,
    source_artifact_id: &ArtifactId,
    raw_metadata: &serde_json::Value,
) -> Sha256Digest {
    let mut hasher = CanonicalHasher::new("frenchadmin.version/v1");
    hasher
        .field_str("document_id", &document_id.to_string())
        .field_str("version_key", version_key)
        .field_opt_str("valid_from", valid_from.map(|d| d.to_string()).as_deref())
        .field_opt_str("valid_to", valid_to.map(|d| d.to_string()).as_deref())
        .field_str("validity_state", validity_state.as_str())
        .field_opt_str(
            "publication_date",
            publication_date.map(|d| d.to_string()).as_deref(),
        )
        .field_str("status", status)
        .field_str("source_artifact_id", &source_artifact_id.0)
        .field(
            "raw_metadata",
            &serde_json::to_vec(raw_metadata).unwrap_or_default(),
        );
    hasher.finish()
}

#[allow(clippy::too_many_arguments)]
pub fn unit_content_digest(
    unit_kind: &str,
    ordinal: u32,
    source_path: &str,
    source_element_path: &str,
    source_member_digest: Sha256Digest,
    display_text: &str,
    normalizer_version: &str,
) -> Sha256Digest {
    let mut hasher = CanonicalHasher::new("frenchadmin.text_unit/v1");
    hasher
        .field_str("unit_kind", unit_kind)
        .field_u64("ordinal", ordinal as u64)
        .field_str("source_path", source_path)
        .field_str("source_element_path", source_element_path)
        .field_str("source_member_digest", &source_member_digest.to_hex())
        .field_str("display_text", display_text)
        .field_str("normalizer_version", normalizer_version);
    hasher.finish()
}

pub fn chunk_content_digest(
    chunker_version: &str,
    ordinal: u32,
    byte_start: u32,
    byte_end: u32,
    text: &str,
) -> Sha256Digest {
    let mut hasher = CanonicalHasher::new("frenchadmin.chunk/v1");
    hasher
        .field_str("chunker_version", chunker_version)
        .field_u64("ordinal", ordinal as u64)
        .field_u64("byte_start", byte_start as u64)
        .field_u64("byte_end", byte_end as u64)
        .field_str("text", text);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{document_id, version_id};

    #[test]
    fn document_digest_is_stable_and_field_sensitive() {
        let a = document_content_digest(Corpus::Legi, "X", "Article", None, Some("T"), None);
        let b = document_content_digest(Corpus::Legi, "X", "Article", None, Some("T"), None);
        let c = document_content_digest(Corpus::Legi, "X", "Article", None, Some("U"), None);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn version_and_chunk_digests_are_content_addressed() {
        let doc = document_id(Corpus::Legi, "X");
        let artifact = ArtifactId("sha256:abc".into());
        let one = version_content_digest(
            doc,
            "v1",
            None,
            None,
            ValidityState::Unknown,
            None,
            "VIGUEUR",
            &artifact,
            &serde_json::json!({}),
        );
        let two = version_content_digest(
            doc,
            "v1",
            None,
            None,
            ValidityState::Unknown,
            None,
            "ABROGE",
            &artifact,
            &serde_json::json!({}),
        );
        assert_ne!(one, two);

        let v = version_id(doc, "v1", one);
        assert_ne!(
            chunk_content_digest("c1", 1, 0, 3, "abc"),
            chunk_content_digest("c1", 1, 0, 4, "abcd")
        );
        assert_eq!(v.to_string().len(), 36);
    }
}
