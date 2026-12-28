//! Jev-compatible decision framework with application-owned thresholds,
//! abstention policy, strict privacy boundary, public-ingest caching,
//! calibration metrics, and deterministic evidence-sufficiency checking.
//!
//! Design contract: `04-specs/decider.md`, `04-specs/decision-points.md`,
//! and `04-specs/parity-evaluation.md`.
//!
//! Key guarantees:
//! - Only the text-only Jev subset (`Choice`, `Score`, `Noul`) is supported;
//!   media-grounded `Box` responses are explicitly rejected.
//! - Hosted adapters accept only `PublicIngestDecisionRequest`, never a general
//!   `DecisionRequest` that could carry user queries or client facts.
//! - `Abstain` is an application outcome, not a provider response kind.
//! - No Jev-compatible model enters the default pipeline until calibration and
//!   selective-precision promotion gates pass on held-out French legal labels.

pub mod metrics;
pub mod policy;
pub mod protocol;
pub mod sufficiency;

pub use metrics::{
    CalibrationReport, PromotionGateResult, TaskEvalSample, brier_score,
    expected_calibration_error, log_loss, wilson_lower_bound_95, wilson_upper_bound_95,
};
pub use policy::{
    AbstainReason, CacheScope, Decider, DecisionCacheKey, DecisionError, DecisionOutcome,
    DecisionPolicyEngine, DecisionRecord, DecisionTask, PolicyThresholds, RuleOnlyDecider,
    apply_thresholds,
};
pub use protocol::{
    BackendHealth, DecisionCandidate, DecisionKind, DecisionQuestion, DecisionRequest,
    DecisionResult, DecisionState, HostedJevAdapter, JevProtocolAdapter, JevWireRequest,
    JevWireResponse, ModelPolicy, Probability, PublicIngestDecisionRequest, ScoreLevel,
    validate_wire_response,
};
pub use sufficiency::{EvidenceChecklistInput, EvidenceSufficiencyReport, evaluate_sufficiency};
