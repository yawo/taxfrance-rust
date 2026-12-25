//! Hybrid retrieval, authority-aware ranking, vector/sparse math, temporal
//! period checks, citation validation, safe local-only answer contract, and
//! retrieval evaluation metrics.
//!
//! Design contract: `05-retrieval.md` and `04-specs/embedding-index.md`.

pub mod authority;
pub mod citation;
pub mod citation_lookup;
pub mod eval;
pub mod export;
pub mod facets;
pub mod fusion;
pub mod query;
pub mod vector;

pub use authority::{
    AuthorityProfile, SourceRole, bofip_authority_profile, jade_authority_profile,
    legi_authority_profile,
};
pub use citation::{
    AnswerConfidenceState, AnswerSentence, CitationError, CitationRef, EvidenceSpan,
    SafeAnswerResponse, validate_evidence_span,
};
pub use citation_lookup::{CitationTargetKind, ParsedLookupQuery, parse_lookup_query};
pub use eval::{
    QueryQrels, RetrievalMetrics, evaluate_retrieval, mrr_at_k, ndcg_at_k, recall_at_k,
};
pub use export::{
    ExportEvidenceItem, ExportPackInput, render_evidence_html, render_evidence_markdown,
};
pub use facets::SearchFacets;
pub use fusion::{FusedCandidate, RankedHit, ScoreBreakdown, rrf_fuse};
pub use query::{NormalizedQuery, expand_french_tax_query, normalize_query};
pub use vector::{
    Embedder, EmbeddingInput, EmbeddingOutput, EmbeddingSpace, EmbeddingSpaceState, VectorError,
    cosine_similarity, decode_f32_le, encode_f32_le, l2_normalize, sparse_dot_product,
    validate_dense_vector,
};
