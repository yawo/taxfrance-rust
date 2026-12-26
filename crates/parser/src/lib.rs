//! Corpus parsing, normalization and chunking.

pub mod chunker;
pub mod legi;
pub mod limits;

use frenchadmin_domain::{
    Chunk, LegalDocument, LegalVersion, Sha256Digest, SourceArtifact, TextUnit,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod bofip;
pub mod ext_corpora;
pub mod jade;
pub mod tax_filter;

pub use bofip::{BOFIP_NORMALIZER_VERSION, parse_bofip_member};
pub use chunker::{
    ChunkSpec, LEGAL_CHUNKER_VERSION, LEGAL_SEPARATORS, M0_CHUNKER_VERSION, chunk_ranges,
    chunk_ranges_legal, chunk_unit,
};
pub use ext_corpora::{ExtCorpus, ExtDocumentRecord, ExtParseError, parse_ext_json};
pub use jade::{JADE_NORMALIZER_VERSION, parse_jade_member};
pub use legi::{LEGI_NORMALIZER_VERSION, SourceLink, VersionLink, parse_legi_member};
pub use limits::ParseLimits;
pub use tax_filter::{
    TAX_LEGITEXT_IDS, is_tax_jade_xml, is_tax_legi_archive_path, is_tax_legi_parent,
};

#[derive(Debug, Error)]
pub enum ParseError {
    #[error("XML parse error: {0}")]
    Xml(String),
    #[error("member is not valid UTF-8: {0}")]
    Utf8(#[from] std::str::Utf8Error),
    #[error("required source field is missing: {0}")]
    MissingField(&'static str),
    #[error("invalid byte offset [{start}, {end}) for text of length {len}")]
    InvalidOffset {
        start: usize,
        end: usize,
        len: usize,
    },
    #[error("unsupported corpus: {0}")]
    UnsupportedCorpus(String),
    #[error("unsupported XML encoding declaration: {0}")]
    UnsupportedEncoding(String),
    #[error("source exceeds the {limit} limit: {value} > {max}")]
    LimitExceeded {
        limit: &'static str,
        value: u64,
        max: u64,
    },
}

impl ParseError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Xml(_) => "XML_ERROR",
            Self::Utf8(_) => "UTF8_ERROR",
            Self::MissingField(_) => "MISSING_FIELD",
            Self::InvalidOffset { .. } => "INVALID_OFFSET",
            Self::UnsupportedCorpus(_) => "UNSUPPORTED_CORPUS",
            Self::UnsupportedEncoding(_) => "UNSUPPORTED_ENCODING",
            Self::LimitExceeded { .. } => "LIMIT_EXCEEDED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseWarning {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct ParsedDocument {
    pub document: LegalDocument,
    pub version: LegalVersion,
    pub units: Vec<TextUnit>,
    pub chunks: Vec<Chunk>,
}

#[derive(Clone, Debug)]
pub struct ParseReport {
    pub source_path: String,
    pub member_digest: Sha256Digest,
    pub documents: Vec<ParsedDocument>,
    pub warnings: Vec<ParseWarning>,
}

impl ParseReport {
    pub fn chunk_count(&self) -> usize {
        self.documents.iter().map(|doc| doc.chunks.len()).sum()
    }

    pub fn unit_count(&self) -> usize {
        self.documents.iter().map(|doc| doc.units.len()).sum()
    }
}

/// Parse one source member into canonical records.
pub fn parse_member(
    corpus: frenchadmin_domain::Corpus,
    bytes: &[u8],
    source_path: &str,
    artifact: &SourceArtifact,
    retrieved_at: chrono::DateTime<chrono::Utc>,
    chunk_spec: &ChunkSpec,
    limits: &ParseLimits,
) -> Result<ParseReport, ParseError> {
    match corpus {
        frenchadmin_domain::Corpus::Legi => parse_legi_member(
            bytes,
            source_path,
            artifact,
            retrieved_at,
            chunk_spec,
            limits,
        ),
        frenchadmin_domain::Corpus::Jade => parse_jade_member(
            bytes,
            source_path,
            artifact,
            retrieved_at,
            chunk_spec,
            limits,
        ),
        // A BOFiP member is the document.xml + data.html pair; the single
        // bytes contract cannot carry both parts.
        frenchadmin_domain::Corpus::Bofip => Err(ParseError::UnsupportedCorpus(
            "bofip; parse the document.xml and data.html pair via parse_bofip_member".to_owned(),
        )),
    }
}
