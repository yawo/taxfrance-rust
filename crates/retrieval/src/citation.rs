//! Strict citation spans and safe local-only answer contract (`05-retrieval.md`).

use frenchadmin_domain::{Sha256Digest, UnitId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CitationError {
    #[error("citation span [{start}, {end}) is empty or exceeds text length {len}")]
    OutOfBounds { start: u32, end: u32, len: usize },
    #[error("citation span [{start}, {end}) does not lie on UTF-8 character boundaries")]
    InvalidUtf8Boundary { start: u32, end: u32 },
    #[error("text_unit digest mismatch: expected {expected}, got {actual}")]
    DigestMismatch { expected: String, actual: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSpan {
    pub text_unit_id: UnitId,
    pub display_text_digest: Sha256Digest,
    pub start_utf8_byte: u32,
    pub end_utf8_byte: u32,
    pub artifact_digest: Sha256Digest,
    pub member_path: String,
    pub element_path: String,
    pub raw_member_range: Option<(u64, u64)>,
}

/// Validate that `span` points to a non-empty, UTF-8-aligned slice of `display_text`
/// whose SHA-256 matches `span.display_text_digest`.
pub fn validate_evidence_span<'a>(
    span: &EvidenceSpan,
    display_text: &'a str,
) -> Result<&'a str, CitationError> {
    let actual = Sha256Digest::of_bytes(display_text.as_bytes());
    if actual != span.display_text_digest {
        return Err(CitationError::DigestMismatch {
            expected: span.display_text_digest.to_hex(),
            actual: actual.to_hex(),
        });
    }
    let start = span.start_utf8_byte as usize;
    let end = span.end_utf8_byte as usize;
    if end <= start || end > display_text.len() {
        return Err(CitationError::OutOfBounds {
            start: span.start_utf8_byte,
            end: span.end_utf8_byte,
            len: display_text.len(),
        });
    }
    if !display_text.is_char_boundary(start) || !display_text.is_char_boundary(end) {
        return Err(CitationError::InvalidUtf8Boundary {
            start: span.start_utf8_byte,
            end: span.end_utf8_byte,
        });
    }
    Ok(&display_text[start..end])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerConfidenceState {
    Supported,
    Qualified,
    Insufficient,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationRef {
    pub corpus: String,
    pub source_id: String,
    pub version_id: String,
    pub chunk_id: String,
    pub text_unit_id: String,
    pub display_text_digest: String,
    pub start_utf8_byte: u32,
    pub end_utf8_byte: u32,
    pub quote: String,
    pub artifact_digest: String,
    pub member_path: String,
    pub element_path: String,
    pub raw_member_range: Option<(u64, u64)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerSentence {
    pub text: String,
    pub claim_kind: String,
    pub citations: Vec<CitationRef>,
    pub confidence_state: AnswerConfidenceState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafeAnswerResponse {
    pub mode: String,
    pub answer_sentences: Vec<AnswerSentence>,
    pub uncertainties: Vec<String>,
    pub missing_facts: Vec<String>,
    pub facts_date_used: Option<String>,
    pub refusal_code: Option<String>,
    pub search_fingerprint: String,
    pub disclaimer: String,
    pub remote_synthesis_allowed: bool,
}

impl SafeAnswerResponse {
    pub fn evidence_pack_only(
        facts_date_used: Option<String>,
        missing_facts: Vec<String>,
        uncertainties: Vec<String>,
        refusal_code: Option<String>,
        search_fingerprint: String,
    ) -> Self {
        Self {
            mode: "evidence_pack_no_generator".to_owned(),
            answer_sentences: Vec::new(),
            uncertainties,
            missing_facts,
            facts_date_used,
            refusal_code,
            search_fingerprint,
            disclaimer: "Aide à la recherche documentaire uniquement — ne constitue pas un conseil juridique ou fiscal. Aucune synthèse distante n'est effectuée.".to_owned(),
            remote_synthesis_allowed: false,
        }
    }
}
