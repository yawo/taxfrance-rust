//! Retrieval evaluation metrics: Recall@k, MRR@k, nDCG@k (`04-specs/parity-evaluation.md`).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryQrels {
    pub query_id: String,
    pub relevant_ids: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetrievalMetrics {
    pub query_count: usize,
    pub recall_at_5: f64,
    pub recall_at_10: f64,
    pub recall_at_20: f64,
    pub mrr_at_10: f64,
    pub ndcg_at_10: f64,
}

pub fn recall_at_k(ranked: &[String], relevant: &HashSet<String>, k: usize) -> f64 {
    if relevant.is_empty() {
        return 0.0;
    }
    let hits = ranked
        .iter()
        .take(k)
        .filter(|id| relevant.contains(*id))
        .count();
    hits as f64 / relevant.len() as f64
}

pub fn mrr_at_k(ranked: &[String], relevant: &HashSet<String>, k: usize) -> f64 {
    for (i, id) in ranked.iter().take(k).enumerate() {
        if relevant.contains(id) {
            return 1.0 / (i + 1) as f64;
        }
    }
    0.0
}

pub fn ndcg_at_k(ranked: &[String], relevant: &HashSet<String>, k: usize) -> f64 {
    if relevant.is_empty() {
        return 0.0;
    }
    let dcg: f64 = ranked
        .iter()
        .take(k)
        .enumerate()
        .filter(|(_, id)| relevant.contains(*id))
        .map(|(i, _)| 1.0 / ((i + 2) as f64).log2())
        .sum();
    let ideal_hits = relevant.len().min(k);
    let idcg: f64 = (0..ideal_hits).map(|i| 1.0 / ((i + 2) as f64).log2()).sum();
    if idcg == 0.0 { 0.0 } else { dcg / idcg }
}

pub fn evaluate_retrieval(runs: &[(Vec<String>, &QueryQrels)]) -> RetrievalMetrics {
    if runs.is_empty() {
        return RetrievalMetrics {
            query_count: 0,
            recall_at_5: 0.0,
            recall_at_10: 0.0,
            recall_at_20: 0.0,
            mrr_at_10: 0.0,
            ndcg_at_10: 0.0,
        };
    }
    let n = runs.len() as f64;
    RetrievalMetrics {
        query_count: runs.len(),
        recall_at_5: runs
            .iter()
            .map(|(r, q)| recall_at_k(r, &q.relevant_ids, 5))
            .sum::<f64>()
            / n,
        recall_at_10: runs
            .iter()
            .map(|(r, q)| recall_at_k(r, &q.relevant_ids, 10))
            .sum::<f64>()
            / n,
        recall_at_20: runs
            .iter()
            .map(|(r, q)| recall_at_k(r, &q.relevant_ids, 20))
            .sum::<f64>()
            / n,
        mrr_at_10: runs
            .iter()
            .map(|(r, q)| mrr_at_k(r, &q.relevant_ids, 10))
            .sum::<f64>()
            / n,
        ndcg_at_10: runs
            .iter()
            .map(|(r, q)| ndcg_at_k(r, &q.relevant_ids, 10))
            .sum::<f64>()
            / n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::citation::*;
    use crate::fusion::*;
    use crate::query::*;
    use crate::vector::*;
    use frenchadmin_domain::{Sha256Digest, UnitId};
    use uuid::Uuid;

    #[test]
    fn expands_french_tax_acronyms_without_losing_original() {
        let q = normalize_query("TFPB art. 1380 CGI");
        assert!(q.expanded.contains("TFPB"));
        assert!(
            q.expanded
                .contains("taxe foncière sur les propriétés bâties")
        );
        assert!(q.expanded.contains("code général des impôts"));
        assert_eq!(q.detected_article_ids, vec!["1380"]);
    }

    #[test]
    fn rrf_fuses_ranks_deterministically() {
        let lex = vec![
            RankedHit {
                id: "a".into(),
                score: 5.0,
            },
            RankedHit {
                id: "b".into(),
                score: 3.0,
            },
        ];
        let dense = vec![
            RankedHit {
                id: "b".into(),
                score: 0.9,
            },
            RankedHit {
                id: "c".into(),
                score: 0.8,
            },
        ];
        let fused = rrf_fuse(&lex, &dense, &[], 60.0, 1.0, 1.0, 1.0);
        assert_eq!(fused[0].id, "b");
        assert_eq!(fused[0].scores.lexical_rank, Some(2));
        assert_eq!(fused[0].scores.dense_rank, Some(1));
    }

    #[test]
    fn vector_math_and_citation_validation() {
        let mut a = vec![3.0_f32, 4.0];
        let norm = l2_normalize(&mut a);
        assert!((norm - 5.0).abs() < 1e-5);
        assert!((cosine_similarity(&a, &[0.6, 0.8]).unwrap() - 1.0).abs() < 1e-5);
        assert!(validate_dense_vector(&[f32::NAN], 1).is_err());
        assert!(
            (sparse_dot_product(&[(1, 0.5), (2, 2.0)], &[(2, 3.0), (4, 1.0)]) - 6.0).abs() < 1e-5
        );

        let text = "Impôt sur le revenu — art. 200";
        let span = EvidenceSpan {
            text_unit_id: UnitId(Uuid::nil()),
            display_text_digest: Sha256Digest::of_bytes(text.as_bytes()),
            start_utf8_byte: 0,
            end_utf8_byte: 6,
            artifact_digest: Sha256Digest::of_bytes(b"raw"),
            member_path: "a.xml".into(),
            element_path: "CONTENU".into(),
            raw_member_range: None,
        };
        assert_eq!(validate_evidence_span(&span, text).unwrap(), "Impôt");
        let bad_utf8 = EvidenceSpan {
            end_utf8_byte: 4,
            ..span.clone()
        };
        assert!(matches!(
            validate_evidence_span(&bad_utf8, text),
            Err(CitationError::InvalidUtf8Boundary { .. })
        ));
    }

    #[test]
    fn retrieval_metrics_compute_expected_values() {
        let rel: HashSet<String> = ["d1".into(), "d3".into()].into_iter().collect();
        let ranked = vec!["d2".into(), "d1".into(), "d4".into(), "d3".into()];
        assert!((recall_at_k(&ranked, &rel, 2) - 0.5).abs() < 1e-9);
        assert!((mrr_at_k(&ranked, &rel, 10) - 0.5).abs() < 1e-9);
        let ndcg = ndcg_at_k(&ranked, &rel, 10);
        assert!(ndcg > 0.6 && ndcg < 0.8);
    }
}
