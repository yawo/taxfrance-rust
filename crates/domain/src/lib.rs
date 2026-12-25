//! Typed legal domain: identities, temporal semantics, canonical records and
//! content-addressed digests.

pub mod calculators;
pub mod diff;
pub mod digest;
pub mod ics;
pub mod ids;
pub mod model;
pub mod procedure;
pub mod temporal;

pub use diff::{DiffLine, DiffStats, DiffTag, VersionDiff, diff_text};

pub use digest::{CanonicalHasher, Sha256Digest};
pub use ids::{
    ArtifactId, ChunkId, Corpus, DocumentId, UnitId, VersionId, chunk_id, document_id, unit_id,
    version_id,
};
pub use model::{
    Chunk, DocumentView, LegalDocument, LegalVersion, SourceArtifact, TextUnit, TextUnitWithChunks,
    WriteOutcome, chunk_content_digest, document_content_digest, unit_content_digest,
    version_content_digest,
};
pub use temporal::{
    Applicability, DateRange, DateRangeError, TemporalSegment, TemporalSelection, ValidityState,
    applicability, select_as_of, select_period,
};
