//! Reciprocal Rank Fusion (fixed `k=60`) with explicit per-source score
//! breakdown (`05-retrieval.md`).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RankedHit {
    pub id: String,
    pub score: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScoreBreakdown {
    pub lexical_rank: Option<usize>,
    pub lexical_score: Option<f64>,
    pub dense_rank: Option<usize>,
    pub dense_score: Option<f64>,
    pub sparse_rank: Option<usize>,
    pub sparse_score: Option<f64>,
    pub graph_bonus: f64,
    pub exact_id_bonus: f64,
    pub authority_bonus: f64,
    pub rerank_raw: Option<f64>,
    pub fused_rrf: f64,
    pub final_score: f64,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FusedCandidate {
    pub id: String,
    pub scores: ScoreBreakdown,
}

/// Weighted Reciprocal Rank Fusion preserving every input rank and raw score.
/// Default `k = 60.0` per `05-retrieval.md`.
pub fn rrf_fuse(
    lexical: &[RankedHit],
    dense: &[RankedHit],
    sparse: &[RankedHit],
    k: f64,
    w_lexical: f64,
    w_dense: f64,
    w_sparse: f64,
) -> Vec<FusedCandidate> {
    let k = if k > 0.0 && k.is_finite() { k } else { 60.0 };
    let mut map: HashMap<String, ScoreBreakdown> = HashMap::new();

    for (idx, hit) in lexical.iter().enumerate() {
        let rank = idx + 1;
        let entry = map.entry(hit.id.clone()).or_default();
        entry.lexical_rank = Some(rank);
        entry.lexical_score = Some(hit.score);
        entry.fused_rrf += w_lexical / (k + rank as f64);
    }
    for (idx, hit) in dense.iter().enumerate() {
        let rank = idx + 1;
        let entry = map.entry(hit.id.clone()).or_default();
        entry.dense_rank = Some(rank);
        entry.dense_score = Some(hit.score);
        entry.fused_rrf += w_dense / (k + rank as f64);
    }
    for (idx, hit) in sparse.iter().enumerate() {
        let rank = idx + 1;
        let entry = map.entry(hit.id.clone()).or_default();
        entry.sparse_rank = Some(rank);
        entry.sparse_score = Some(hit.score);
        entry.fused_rrf += w_sparse / (k + rank as f64);
    }

    let mut out: Vec<FusedCandidate> = map
        .into_iter()
        .map(|(id, mut scores)| {
            scores.final_score = scores.fused_rrf
                + scores.graph_bonus
                + scores.exact_id_bonus
                + scores.authority_bonus;
            FusedCandidate { id, scores }
        })
        .collect();
    out.sort_by(|a, b| {
        b.scores
            .final_score
            .total_cmp(&a.scores.final_score)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}
