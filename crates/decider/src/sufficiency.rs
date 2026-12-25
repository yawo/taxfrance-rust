//! Mandatory deterministic 6-condition evidence-sufficiency checklist from
//! `04-specs/decision-points.md`. No model score can waive a failed item.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceChecklistInput {
    pub facts_date_known: bool,
    pub law_version_resolved_without_conflict: bool,
    pub all_material_claims_have_cited_spans: bool,
    pub source_roles_labeled: bool,
    pub missing_key_facts: Vec<String>,
    pub source_coverage_truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSufficiencyReport {
    pub sufficient: bool,
    pub failed_conditions: Vec<String>,
    pub missing_facts: Vec<String>,
    pub refusal_code: Option<String>,
}

pub fn evaluate_sufficiency(input: &EvidenceChecklistInput) -> EvidenceSufficiencyReport {
    let mut failed = Vec::new();
    let mut missing = input.missing_key_facts.clone();

    if !input.facts_date_known {
        failed.push("facts_date_missing".to_owned());
        missing.push("facts_date (YYYY-MM-DD) or tax_period".to_owned());
    }
    if !input.law_version_resolved_without_conflict {
        failed.push("temporal_version_conflict".to_owned());
    }
    if !input.all_material_claims_have_cited_spans {
        failed.push("uncited_material_claim".to_owned());
    }
    if !input.source_roles_labeled {
        failed.push("unlabeled_source_roles".to_owned());
    }
    if !input.missing_key_facts.is_empty() {
        failed.push("missing_key_facts".to_owned());
    }
    if input.source_coverage_truncated {
        failed.push("truncated_source_coverage".to_owned());
    }

    let refusal_code = if failed.is_empty() {
        None
    } else if !input.facts_date_known {
        Some("MISSING_FACTS_DATE".to_owned())
    } else if !input.law_version_resolved_without_conflict {
        Some("TEMPORAL_CONFLICT".to_owned())
    } else {
        Some("INSUFFICIENT_EVIDENCE".to_owned())
    };

    EvidenceSufficiencyReport {
        sufficient: failed.is_empty(),
        failed_conditions: failed,
        missing_facts: missing,
        refusal_code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::evaluate_target_relation_gate;
    use crate::policy::*;
    use crate::protocol::*;

    struct MockAdapter(JevWireResponse);
    impl JevProtocolAdapter for MockAdapter {
        fn backend_id(&self) -> &str {
            "mock-jev"
        }
        fn protocol_revision(&self) -> &str {
            JEV_SUPPORTED_PROTOCOL_REVISION
        }
        fn invoke(
            &self,
            _req: &JevWireRequest,
            _p: &ModelPolicy,
        ) -> Result<JevWireResponse, DecisionError> {
            Ok(self.0.clone())
        }
        fn health(&self) -> Result<BackendHealth, DecisionError> {
            Ok(BackendHealth {
                backend_id: "mock-jev".into(),
                healthy: true,
                message: "ok".into(),
            })
        }
    }

    fn base_req(public_only: bool, allow_hosted: bool) -> DecisionRequest {
        DecisionRequest {
            decision_id: "d-1".into(),
            state: DecisionState {
                text: "art. 200 CGI".into(),
                corpus_snapshot: Some("snap-1".into()),
                source_date: Some("2025-01-01".into()),
                public_corpus_only: public_only,
            },
            question: DecisionQuestion {
                kind: DecisionKind::Choice,
                prompt: "Choose target".into(),
                schema_digest: "sha256:abc".into(),
            },
            candidates: vec![
                DecisionCandidate {
                    id: "c1".into(),
                    label: "CGI 200".into(),
                    metadata: serde_json::json!({}),
                },
                DecisionCandidate {
                    id: "c2".into(),
                    label: "LPF 200".into(),
                    metadata: serde_json::json!({}),
                },
            ],
            model_policy: ModelPolicy {
                policy_version: "p-1".into(),
                backend_digest: "sha256:def".into(),
                timeout_ms: 1000,
                allow_hosted_public_ingest: allow_hosted,
            },
        }
    }

    #[test]
    fn privacy_boundary_blocks_non_public_state_for_hosted_jev() {
        assert!(PublicIngestDecisionRequest::try_new(base_req(false, true)).is_err());
        assert!(PublicIngestDecisionRequest::try_new(base_req(true, false)).is_err());
        assert!(PublicIngestDecisionRequest::try_new(base_req(true, true)).is_ok());
    }

    #[test]
    fn rejects_box_response_and_enforces_margins() {
        let box_adapter = MockAdapter(JevWireResponse::Box {
            payload: serde_json::json!({}),
        });
        let engine = DecisionPolicyEngine::new(&box_adapter);
        let thresholds = PolicyThresholds {
            min_probability: 0.90,
            min_margin: 0.15,
            calibration_approved: true,
        };
        let err = engine
            .decide_with_policy(
                DecisionTask::TargetResolution,
                &base_req(true, false),
                &thresholds,
                None,
                Some("cal-1"),
            )
            .unwrap_err();
        assert!(matches!(err, DecisionError::UnsupportedKind(_)));

        let close_adapter = MockAdapter(JevWireResponse::Choice {
            selected: "c1".into(),
            probabilities: vec![
                Probability {
                    id: "c1".into(),
                    p: 0.92,
                },
                Probability {
                    id: "c2".into(),
                    p: 0.85,
                },
            ],
            confidence: Some(0.92),
        });
        let close_engine = DecisionPolicyEngine::new(&close_adapter);
        let (outcome, record) = close_engine
            .decide_with_policy(
                DecisionTask::TargetResolution,
                &base_req(true, false),
                &thresholds,
                None,
                Some("cal-1"),
            )
            .unwrap();
        assert!(outcome.accepted.is_none());
        assert_eq!(
            outcome.abstain_reason,
            Some(AbstainReason::InsufficientMargin)
        );
        assert_eq!(record.outcome, "abstain");
    }

    #[test]
    fn promotion_gate_requires_precision_lcb_and_ece() {
        let samples: Vec<crate::metrics::TaskEvalSample> = (0..120)
            .map(|_| crate::metrics::TaskEvalSample {
                probability: 0.995,
                correct: true,
            })
            .collect();
        let gate = evaluate_target_relation_gate(&samples, 0.99);
        assert!(gate.approved, "{:?}", gate.reasons);

        let overconfident = vec![
            crate::metrics::TaskEvalSample {
                probability: 0.995,
                correct: false,
            },
            crate::metrics::TaskEvalSample {
                probability: 0.995,
                correct: true,
            },
        ];
        assert!(!evaluate_target_relation_gate(&overconfident, 0.99).approved);
    }

    #[test]
    fn sufficiency_checklist_never_passes_missing_facts_date() {
        let r = evaluate_sufficiency(&EvidenceChecklistInput {
            facts_date_known: false,
            law_version_resolved_without_conflict: true,
            all_material_claims_have_cited_spans: true,
            source_roles_labeled: true,
            missing_key_facts: Vec::new(),
            source_coverage_truncated: false,
        });
        assert!(!r.sufficient);
        assert_eq!(r.refusal_code.as_deref(), Some("MISSING_FACTS_DATE"));
    }
}
