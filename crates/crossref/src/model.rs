//! Canonical data types for mentions, parsed ASTs, resolutions, relation edges,
//! and the public-corpus human review queue.

use chrono::NaiveDate;
use frenchadmin_domain::{DocumentId, Sha256Digest, UnitId, VersionId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::aliases::CodeFamily;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MentionId(pub Uuid);

impl std::fmt::Display for MentionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Non-empty half-open UTF-8 byte range `[start, end)` into immutable `display_text`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReferenceSpan {
    pub start: usize,
    pub end: usize,
}

impl ReferenceSpan {
    pub fn new(start: usize, end: usize) -> Option<Self> {
        (end > start).then_some(Self { start, end })
    }

    pub fn slice<'a>(&self, text: &'a str) -> Option<&'a str> {
        if self.end <= self.start || self.end > text.len() {
            return None;
        }
        text.get(self.start..self.end)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseStatus {
    Ok,
    Partial,
    Unparseable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelativeKind {
    SameArticle,
    FirstParagraph,
    OrdinalParagraph,
    Above,
    Below,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalRefKind {
    EuDirective,
    EuRegulation,
    Treaty,
    TaxTreaty,
    ForeignCode,
    BofipRef,
    AdminCaseLaw,
    Rescrit,
    FinanceLaw,
}

/// Build an official public reference URL for a parsed external citation.
pub fn external_official_url(kind: ExternalRefKind, identifier: &str) -> Option<String> {
    let trimmed = identifier.trim();
    if trimmed.is_empty() {
        return None;
    }
    let encoded: String = trimmed
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b' ' => "+".to_owned(),
            other => format!("%{other:02X}"),
        })
        .collect();
    match kind {
        ExternalRefKind::BofipRef => Some(format!(
            "https://bofip.impots.gouv.fr/bofip/search?q={encoded}"
        )),
        ExternalRefKind::EuDirective | ExternalRefKind::EuRegulation => Some(format!(
            "https://eur-lex.europa.eu/search.html?scope=EURLEX&text={encoded}&type=quick"
        )),
        ExternalRefKind::AdminCaseLaw => Some(format!(
            "https://www.legifrance.gouv.fr/search/cetat?tab_selection=cetat&searchField=ALL&query={encoded}"
        )),
        ExternalRefKind::FinanceLaw => Some(format!(
            "https://www.legifrance.gouv.fr/search/all?tab_selection=all&query={encoded}"
        )),
        ExternalRefKind::Rescrit => Some(format!(
            "https://bofip.impots.gouv.fr/bofip/search?q={encoded}"
        )),
        ExternalRefKind::TaxTreaty | ExternalRefKind::Treaty | ExternalRefKind::ForeignCode => {
            Some(format!(
                "https://www.impots.gouv.fr/recherche?search_api_fulltext={encoded}"
            ))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArticleRef {
    pub code_family: Option<CodeFamily>,
    pub raw_code_alias: Option<String>,
    /// Optional legislative/regulatory prefix (`L`, `R`, `D`, `A`).
    pub prefix: Option<String>,
    /// Normalized canonical article number (e.g. `"150 U"`, `"L. 80 A"`).
    pub normalized_number: String,
    /// Loose normalized number stripped of spaces/punctuation (e.g. `"150U"`, `"L80A"`).
    pub loose_number: String,
    /// Optional paragraph/alinéa reference (`1`, `2`, `I`, etc.).
    pub paragraph: Option<String>,
    /// Optional version/date qualifier (e.g. `"2020"`, `"en vigueur"`).
    pub version_qualifier: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeSpec {
    pub start: ArticleRef,
    pub end: ArticleRef,
    pub max_expansion: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ParsedExpression {
    Explicit(ArticleRef),
    Range(RangeSpec),
    Relative {
        relative_kind: RelativeKind,
        paragraph_ordinal: Option<u32>,
    },
    External {
        external_kind: ExternalRefKind,
        identifier: String,
    },
}

/// Extracted mention tied to an immutable unit span.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mention {
    pub mention_id: MentionId,
    pub source_unit_id: Option<UnitId>,
    pub span: ReferenceSpan,
    pub raw_surface: String,
    pub normalized_surface: String,
    pub expression: ParsedExpression,
    pub parse_status: ParseStatus,
    pub context_window: String,
    pub source_date: Option<NaiveDate>,
    /// Optional parent `LEGITEXT*` IDs in scope for the source document.
    pub parent_text_ids: Vec<String>,
    /// True when the mention appears inside a JADE `VU` section header.
    pub in_vu_section: bool,
    pub resolver_version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScoreKind {
    RuleExact,
    RuleScoped,
    ModelProbability,
    UncalibratedScore,
}

impl ScoreKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RuleExact => "rule_exact",
            Self::RuleScoped => "rule_scoped",
            Self::ModelProbability => "model_probability",
            Self::UncalibratedScore => "uncalibrated_score",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Confidence {
    RuleExact(f32),
    RuleScoped(f32),
    ModelProbability(f32),
    UncalibratedScore(f32),
}

impl Confidence {
    pub fn value(self) -> f32 {
        match self {
            Self::RuleExact(v)
            | Self::RuleScoped(v)
            | Self::ModelProbability(v)
            | Self::UncalibratedScore(v) => v,
        }
    }

    pub fn kind(self) -> ScoreKind {
        match self {
            Self::RuleExact(_) => ScoreKind::RuleExact,
            Self::RuleScoped(_) => ScoreKind::RuleScoped,
            Self::ModelProbability(_) => ScoreKind::ModelProbability,
            Self::UncalibratedScore(_) => ScoreKind::UncalibratedScore,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionStatus {
    Resolved,
    Ambiguous,
    Unresolved,
    External,
    Reviewed,
}

impl ResolutionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Resolved => "resolved",
            Self::Ambiguous => "ambiguous",
            Self::Unresolved => "unresolved",
            Self::External => "external",
            Self::Reviewed => "reviewed",
        }
    }
}

/// Cascade routes matching Python `crossreference/resolver.py` A–E plus extensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionRoute {
    ExactScoped,
    LooseExact,
    FamilyPrior,
    FuzzyScoped,
    SemanticScoped,
    RelativeAnchor,
    RangeExpanded,
    External,
    DeciderModel,
    Unresolved,
}

impl ResolutionRoute {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExactScoped => "A_exact_scoped",
            Self::LooseExact => "B_loose_exact",
            Self::FamilyPrior => "C_family_prior",
            Self::FuzzyScoped => "D_fuzzy_scoped",
            Self::SemanticScoped => "E_semantic_scoped",
            Self::RelativeAnchor => "relative_anchor",
            Self::RangeExpanded => "range_expanded",
            Self::External => "external",
            Self::DeciderModel => "decider_model",
            Self::Unresolved => "unresolved",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resolution {
    pub mention_id: MentionId,
    pub status: ResolutionStatus,
    pub route: ResolutionRoute,
    pub target_document_id: Option<DocumentId>,
    pub target_version_id: Option<VersionId>,
    pub target_source_id: Option<String>,
    pub candidate_ids: Vec<String>,
    pub expanded_targets: Vec<String>,
    pub truncated_expansion: bool,
    pub confidence: Confidence,
    pub explain: String,
    pub source_date: Option<NaiveDate>,
    pub accepted_as_edge: bool,
    pub abstain_reason: Option<String>,
}

/// Canonical relationship taxonomy from `01-domain.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RelationKind {
    Cites,
    RefersTo,
    Modifies,
    Repeals,
    Codifies,
    ConcordsWith,
    Comments,
    Applies,
    Interprets,
    Annuls,
    Confirms,
    Reverses,
    Requires,
}

impl RelationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cites => "CITES",
            Self::RefersTo => "REFERS_TO",
            Self::Modifies => "MODIFIES",
            Self::Repeals => "REPEALS",
            Self::Codifies => "CODIFIES",
            Self::ConcordsWith => "CONCORDS_WITH",
            Self::Comments => "COMMENTS",
            Self::Applies => "APPLIES",
            Self::Interprets => "INTERPRETS",
            Self::Annuls => "ANNULS",
            Self::Confirms => "CONFIRMS",
            Self::Reverses => "REVERSES",
            Self::Requires => "REQUIRES",
        }
    }
}

impl std::str::FromStr for RelationKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "CITES" => Ok(Self::Cites),
            "REFERS_TO" | "CITATION" => Ok(Self::RefersTo),
            "MODIFIES" | "MODIFIE" => Ok(Self::Modifies),
            "REPEALS" | "ABROGE" => Ok(Self::Repeals),
            "CODIFIES" | "CODIFIE" => Ok(Self::Codifies),
            "CONCORDS_WITH" | "CONCORDE" => Ok(Self::ConcordsWith),
            "COMMENTS" => Ok(Self::Comments),
            "APPLIES" | "APPLIES_TO" => Ok(Self::Applies),
            "INTERPRETS" => Ok(Self::Interprets),
            "ANNULS" => Ok(Self::Annuls),
            "CONFIRMS" => Ok(Self::Confirms),
            "REVERSES" => Ok(Self::Reverses),
            "REQUIRES" => Ok(Self::Requires),
            other => Err(format!("unknown relation kind {other:?}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationEdge {
    pub edge_id: String,
    pub source_entity_id: String,
    pub target_entity_id: String,
    pub relation_kind: RelationKind,
    pub mention_id: Option<MentionId>,
    pub evidence_kind: String,
    pub source_artifact_digest: Sha256Digest,
    pub resolver_version: String,
    pub reviewed_by: Option<String>,
    pub reviewed_at: Option<String>,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewItemKind {
    TargetResolution,
    RelationClassification,
}

impl ReviewItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TargetResolution => "target_resolution",
            Self::RelationClassification => "relation_classification",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewItemState {
    Pending,
    Claimed,
    Resolved,
    Deferred,
}

impl ReviewItemState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Claimed => "claimed",
            Self::Resolved => "resolved",
            Self::Deferred => "deferred",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    Accept,
    Reject,
    Correct,
    Defer,
}

impl ReviewAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Reject => "reject",
            Self::Correct => "correct",
            Self::Defer => "defer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub item_id: String,
    pub item_kind: ReviewItemKind,
    pub mention_id: MentionId,
    pub state: ReviewItemState,
    pub priority: f64,
    pub input_digest: String,
    pub created_at: String,
    pub claimed_by: Option<String>,
    pub claimed_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewEvent {
    pub event_id: String,
    pub item_id: String,
    pub reviewer_id: String,
    pub action: ReviewAction,
    pub corrected_target_id: Option<String>,
    pub corrected_relation_kind: Option<RelationKind>,
    pub reason: String,
    pub input_digest: String,
    pub created_at: String,
}
