//! Deterministic French legal cross-reference extraction, normalization,
//! parsing, resolution, relation taxonomy, and public-corpus review model.
//!
//! Design contract: `04-specs/cross-reference.md` and `01-domain.md`.
//! All byte offsets are non-empty half-open UTF-8 ranges `[start, end)` into
//! the immutable source `display_text`. Heuristic cascade scores are always
//! tagged with `ScoreKind::Heuristic` and are never conflated with calibrated
//! probabilities.

pub mod aliases;
pub mod lexer;
pub mod model;
pub mod normalize;
pub mod resolver;
pub mod taxonomy;

pub use aliases::{CodeAlias, CodeFamily, TaxCoreFamily, lookup_code_alias};
pub use lexer::{extract_mentions, parse_reference_expression};
pub use model::{
    ArticleRef, Confidence, ExternalRefKind, Mention, MentionId, ParseStatus, ParsedExpression,
    RangeSpec, ReferenceSpan, RelationEdge, RelationKind, RelativeKind, Resolution,
    ResolutionRoute, ResolutionStatus, ReviewAction, ReviewEvent, ReviewItem, ReviewItemKind,
    ReviewItemState, ScoreKind, external_official_url,
};
pub use normalize::{
    is_generic_article_number, normalize_article_number, normalize_article_number_loose,
};
pub use resolver::{
    CatalogEntry, ReferenceCatalog, ResolutionPolicy, SemanticCandidateProvider, resolve_mentions,
};
pub use taxonomy::{
    EvidenceKind, bofip_relation_to_kind, classify_relation_from_context, dila_link_to_kind,
};
