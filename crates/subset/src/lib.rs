//! Deterministic seed-manifest subset builder, closure expander, verifier, and
//! diff reporter per `03-subset.md`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use frenchadmin_domain::{CanonicalHasher, Sha256Digest};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SUBSET_MANIFEST_SCHEMA: &str = "frenchadmin.subset/v1";
pub const SUBSET_BUILD_SCHEMA: &str = "frenchadmin.subset.build/v1";

#[derive(Debug, Error)]
pub enum SubsetError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("TOML parse error: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid subset manifest: {0}")]
    InvalidManifest(String),
    #[error("missing required seed entity {corpus}:{source_id}")]
    MissingSeed { corpus: String, source_id: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubsetManifest {
    pub schema: String,
    pub name: String,
    pub as_of: String,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub source_snapshot: BTreeMap<String, String>,
    #[serde(default)]
    pub seed_entities: Vec<SeedEntity>,
    #[serde(default)]
    pub closure: ClosureConfig,
    #[serde(default)]
    pub distractors: DistractorConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedEntity {
    pub corpus: String,
    pub source_id: String,
    pub reason: String,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClosureConfig {
    pub max_depth: u32,
    pub relation_types: Vec<String>,
    pub include_all_versions: bool,
    pub include_range_members: bool,
    pub include_relative_resolution_anchor: bool,
}

impl Default for ClosureConfig {
    fn default() -> Self {
        Self {
            max_depth: 2,
            relation_types: vec![
                "CITES".into(),
                "MODIFIES".into(),
                "REPEALS".into(),
                "COMMENTS".into(),
                "APPLIES".into(),
                "INTERPRETS".into(),
            ],
            include_all_versions: true,
            include_range_members: true,
            include_relative_resolution_anchor: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DistractorConfig {
    pub count_per_positive: usize,
    pub strategies: Vec<String>,
}

impl SubsetManifest {
    pub fn load(path: &Path) -> Result<Self, SubsetError> {
        let text = std::fs::read_to_string(path).map_err(|source| SubsetError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let manifest: Self = toml::from_str(&text)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), SubsetError> {
        if self.schema != SUBSET_MANIFEST_SCHEMA {
            return Err(SubsetError::InvalidManifest(format!(
                "expected schema {SUBSET_MANIFEST_SCHEMA:?}, got {:?}",
                self.schema
            )));
        }
        if self.name.trim().is_empty() {
            return Err(SubsetError::InvalidManifest(
                "name must not be empty".to_owned(),
            ));
        }
        if self.seed_entities.is_empty() {
            return Err(SubsetError::InvalidManifest(
                "seed_entities must not be empty".to_owned(),
            ));
        }
        let mut seen = BTreeSet::new();
        for seed in &self.seed_entities {
            if seed.source_id.trim().is_empty() {
                return Err(SubsetError::InvalidManifest(
                    "seed source_id must not be empty".to_owned(),
                ));
            }
            if !seen.insert((seed.corpus.as_str(), seed.source_id.as_str())) {
                return Err(SubsetError::InvalidManifest(format!(
                    "duplicate seed entity {}:{}",
                    seed.corpus, seed.source_id
                )));
            }
        }
        Ok(())
    }

    pub fn digest(&self) -> Result<Sha256Digest, SubsetError> {
        let mut hasher = CanonicalHasher::new("frenchadmin.subset_manifest/v1");
        hasher.field("manifest", &serde_json::to_vec(self)?);
        Ok(hasher.finish())
    }
}

/// Abstract graph edge input used by the deterministic closure algorithm.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SubsetEdgeInput {
    pub edge_id: String,
    pub source_id: String,
    pub target_id: String,
    pub relation_kind: String,
    pub evidence_kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsetMember {
    pub source_id: String,
    pub depth: u32,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsetAdjacency {
    pub edge_id: String,
    pub source_id: String,
    pub target_id: String,
    pub relation_kind: String,
    pub evidence_kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsetBuildArtifact {
    pub schema: String,
    pub name: String,
    pub manifest_digest: String,
    pub snapshot_digest: String,
    pub output_fingerprint: String,
    pub members: Vec<SubsetMember>,
    pub edges: Vec<SubsetAdjacency>,
    pub closure_cuts: Vec<String>,
    pub distractors: Vec<String>,
    pub missing_optional_seeds: Vec<String>,
}

/// Run deterministic BFS transitive closure + hash-ranked distractor selection
/// against an available entity set and edge list.
pub fn build_subset(
    manifest: &SubsetManifest,
    available_entities: &BTreeSet<String>,
    all_edges: &[SubsetEdgeInput],
) -> Result<SubsetBuildArtifact, SubsetError> {
    manifest.validate()?;
    let manifest_digest = manifest.digest()?;

    let mut snap_hasher = CanonicalHasher::new("frenchadmin.subset_snapshot/v1");
    for (k, v) in &manifest.source_snapshot {
        snap_hasher.field_str(k, v);
    }
    let snapshot_digest = snap_hasher.finish();

    let allowed_rels: BTreeSet<String> = manifest
        .closure
        .relation_types
        .iter()
        .map(|s| s.to_ascii_uppercase())
        .collect();

    let mut members: BTreeMap<String, SubsetMember> = BTreeMap::new();
    let mut missing_optional_seeds = Vec::new();
    let mut queue: VecDeque<(String, u32)> = VecDeque::new();

    for seed in &manifest.seed_entities {
        if !available_entities.contains(&seed.source_id) {
            if seed.optional {
                missing_optional_seeds.push(format!("{}:{}", seed.corpus, seed.source_id));
                continue;
            }
            return Err(SubsetError::MissingSeed {
                corpus: seed.corpus.clone(),
                source_id: seed.source_id.clone(),
            });
        }
        if !members.contains_key(&seed.source_id) {
            members.insert(
                seed.source_id.clone(),
                SubsetMember {
                    source_id: seed.source_id.clone(),
                    depth: 0,
                    reason: format!("seed:{}", seed.reason),
                },
            );
            queue.push_back((seed.source_id.clone(), 0));
        }
    }

    // Sort edges deterministically: (relation_kind, source_id, target_id, edge_id).
    let mut sorted_edges: Vec<&SubsetEdgeInput> = all_edges
        .iter()
        .filter(|e| {
            allowed_rels.is_empty() || allowed_rels.contains(&e.relation_kind.to_ascii_uppercase())
        })
        .collect();
    sorted_edges.sort_by(|a, b| {
        a.relation_kind
            .cmp(&b.relation_kind)
            .then_with(|| a.source_id.cmp(&b.source_id))
            .then_with(|| a.target_id.cmp(&b.target_id))
            .then_with(|| a.edge_id.cmp(&b.edge_id))
    });

    let mut selected_edges: BTreeMap<String, SubsetAdjacency> = BTreeMap::new();
    let mut closure_cuts: BTreeSet<String> = BTreeSet::new();

    while let Some((current, depth)) = queue.pop_front() {
        for edge in &sorted_edges {
            let neighbor = if edge.source_id == current {
                &edge.target_id
            } else if edge.target_id == current {
                &edge.source_id
            } else {
                continue;
            };
            if depth < manifest.closure.max_depth {
                if available_entities.contains(neighbor) {
                    if !members.contains_key(neighbor) {
                        members.insert(
                            neighbor.clone(),
                            SubsetMember {
                                source_id: neighbor.clone(),
                                depth: depth + 1,
                                reason: format!(
                                    "closure:{}:depth={}",
                                    edge.relation_kind,
                                    depth + 1
                                ),
                            },
                        );
                        queue.push_back((neighbor.clone(), depth + 1));
                    }
                    selected_edges
                        .entry(edge.edge_id.clone())
                        .or_insert_with(|| SubsetAdjacency {
                            edge_id: edge.edge_id.clone(),
                            source_id: edge.source_id.clone(),
                            target_id: edge.target_id.clone(),
                            relation_kind: edge.relation_kind.clone(),
                            evidence_kind: edge.evidence_kind.clone(),
                        });
                } else {
                    closure_cuts.insert(neighbor.clone());
                }
            } else if members.contains_key(neighbor) {
                selected_edges
                    .entry(edge.edge_id.clone())
                    .or_insert_with(|| SubsetAdjacency {
                        edge_id: edge.edge_id.clone(),
                        source_id: edge.source_id.clone(),
                        target_id: edge.target_id.clone(),
                        relation_kind: edge.relation_kind.clone(),
                        evidence_kind: edge.evidence_kind.clone(),
                    });
            } else {
                closure_cuts.insert(neighbor.clone());
            }
        }
    }

    // Deterministic hash-ranked distractor pool (never random).
    let mut distractors = Vec::new();
    let target_distractors = members
        .len()
        .saturating_mul(manifest.distractors.count_per_positive);
    if target_distractors > 0 {
        let mut candidates: Vec<(Sha256Digest, &String)> = available_entities
            .iter()
            .filter(|id| !members.contains_key(*id))
            .map(|id| {
                let mut h = CanonicalHasher::new("frenchadmin.subset_distractor/v1");
                h.field_str("snapshot", &snapshot_digest.to_hex())
                    .field_str("entity", id);
                (h.finish(), id)
            })
            .collect();
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        for (_, id) in candidates.into_iter().take(target_distractors) {
            distractors.push(id.clone());
        }
    }

    let member_list: Vec<SubsetMember> = members.into_values().collect();
    let edge_list: Vec<SubsetAdjacency> = selected_edges.into_values().collect();
    let cut_list: Vec<String> = closure_cuts.into_iter().collect();

    let output_fingerprint = compute_build_fingerprint(
        &manifest_digest,
        &snapshot_digest,
        &member_list,
        &edge_list,
        &cut_list,
        &distractors,
    );

    Ok(SubsetBuildArtifact {
        schema: SUBSET_BUILD_SCHEMA.to_owned(),
        name: manifest.name.clone(),
        manifest_digest: manifest_digest.to_hex(),
        snapshot_digest: snapshot_digest.to_hex(),
        output_fingerprint,
        members: member_list,
        edges: edge_list,
        closure_cuts: cut_list,
        distractors,
        missing_optional_seeds,
    })
}

fn compute_build_fingerprint(
    manifest_digest: &Sha256Digest,
    snapshot_digest: &Sha256Digest,
    members: &[SubsetMember],
    edges: &[SubsetAdjacency],
    cuts: &[String],
    distractors: &[String],
) -> String {
    let mut h = CanonicalHasher::new("frenchadmin.subset_build/v1");
    h.field_str("manifest_digest", &manifest_digest.to_hex())
        .field_str("snapshot_digest", &snapshot_digest.to_hex())
        .field("members", &serde_json::to_vec(members).unwrap_or_default())
        .field("edges", &serde_json::to_vec(edges).unwrap_or_default())
        .field("cuts", &serde_json::to_vec(cuts).unwrap_or_default())
        .field(
            "distractors",
            &serde_json::to_vec(distractors).unwrap_or_default(),
        );
    h.finish().to_hex()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsetVerifyReport {
    pub valid: bool,
    pub errors: Vec<String>,
    pub member_count: usize,
    pub edge_count: usize,
    pub closure_cut_count: usize,
    pub distractor_count: usize,
    pub output_fingerprint: String,
}

/// Strictly verify referential integrity, uniqueness, closure-cut completeness,
/// and deterministic fingerprint on a built subset artifact.
pub fn verify_subset(artifact: &SubsetBuildArtifact) -> SubsetVerifyReport {
    let mut errors = Vec::new();
    if artifact.schema != SUBSET_BUILD_SCHEMA {
        errors.push(format!("unexpected schema {:?}", artifact.schema));
    }
    let mut seen_members = BTreeSet::new();
    for m in &artifact.members {
        if !seen_members.insert(m.source_id.as_str()) {
            errors.push(format!("duplicate member {:?}", m.source_id));
        }
    }
    let cut_set: BTreeSet<&str> = artifact.closure_cuts.iter().map(String::as_str).collect();
    for e in &artifact.edges {
        if !seen_members.contains(e.source_id.as_str()) && !cut_set.contains(e.source_id.as_str()) {
            errors.push(format!(
                "edge {} references missing source {:?}",
                e.edge_id, e.source_id
            ));
        }
        if !seen_members.contains(e.target_id.as_str()) && !cut_set.contains(e.target_id.as_str()) {
            errors.push(format!(
                "edge {} references missing target {:?}",
                e.edge_id, e.target_id
            ));
        }
    }
    if let (Ok(md), Ok(sd)) = (
        Sha256Digest::parse_hex(&artifact.manifest_digest),
        Sha256Digest::parse_hex(&artifact.snapshot_digest),
    ) {
        let expected = compute_build_fingerprint(
            &md,
            &sd,
            &artifact.members,
            &artifact.edges,
            &artifact.closure_cuts,
            &artifact.distractors,
        );
        if expected != artifact.output_fingerprint {
            errors.push(format!(
                "output_fingerprint mismatch: stored {} != computed {}",
                artifact.output_fingerprint, expected
            ));
        }
    } else {
        errors.push("invalid hex in manifest_digest or snapshot_digest".to_owned());
    }

    SubsetVerifyReport {
        valid: errors.is_empty(),
        errors,
        member_count: artifact.members.len(),
        edge_count: artifact.edges.len(),
        closure_cut_count: artifact.closure_cuts.len(),
        distractor_count: artifact.distractors.len(),
        output_fingerprint: artifact.output_fingerprint.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsetDiffReport {
    pub fingerprint_changed: bool,
    pub added_members: Vec<String>,
    pub removed_members: Vec<String>,
    pub added_edges: Vec<String>,
    pub removed_edges: Vec<String>,
    pub added_distractors: Vec<String>,
    pub removed_distractors: Vec<String>,
}

pub fn diff_subsets(left: &SubsetBuildArtifact, right: &SubsetBuildArtifact) -> SubsetDiffReport {
    let lm: BTreeSet<&str> = left.members.iter().map(|m| m.source_id.as_str()).collect();
    let rm: BTreeSet<&str> = right.members.iter().map(|m| m.source_id.as_str()).collect();
    let le: BTreeSet<&str> = left.edges.iter().map(|e| e.edge_id.as_str()).collect();
    let re: BTreeSet<&str> = right.edges.iter().map(|e| e.edge_id.as_str()).collect();
    let ld: BTreeSet<&str> = left.distractors.iter().map(String::as_str).collect();
    let rd: BTreeSet<&str> = right.distractors.iter().map(String::as_str).collect();

    SubsetDiffReport {
        fingerprint_changed: left.output_fingerprint != right.output_fingerprint,
        added_members: rm.difference(&lm).map(|s| (*s).to_owned()).collect(),
        removed_members: lm.difference(&rm).map(|s| (*s).to_owned()).collect(),
        added_edges: re.difference(&le).map(|s| (*s).to_owned()).collect(),
        removed_edges: le.difference(&re).map(|s| (*s).to_owned()).collect(),
        added_distractors: rd.difference(&ld).map(|s| (*s).to_owned()).collect(),
        removed_distractors: ld.difference(&rd).map(|s| (*s).to_owned()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> SubsetManifest {
        SubsetManifest {
            schema: SUBSET_MANIFEST_SCHEMA.into(),
            name: "tiny-test".into(),
            as_of: "2026-12-25".into(),
            tier: Some("tiny".into()),
            source_snapshot: [("legi".into(), "sha256:aaa".into())].into_iter().collect(),
            seed_entities: vec![SeedEntity {
                corpus: "legi".into(),
                source_id: "A".into(),
                reason: "seed".into(),
                optional: false,
            }],
            closure: ClosureConfig {
                max_depth: 1,
                ..Default::default()
            },
            distractors: DistractorConfig {
                count_per_positive: 1,
                strategies: vec!["adjacent-tax-domain".into()],
            },
        }
    }

    #[test]
    fn builds_deterministic_closure_distractors_and_verifies() {
        let avail: BTreeSet<String> = ["A", "B", "D1", "D2", "D3"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let edges = vec![
            SubsetEdgeInput {
                edge_id: "e1".into(),
                source_id: "A".into(),
                target_id: "B".into(),
                relation_kind: "CITES".into(),
                evidence_kind: "source_metadata".into(),
            },
            SubsetEdgeInput {
                edge_id: "e2".into(),
                source_id: "B".into(),
                target_id: "EXTERNAL_C".into(),
                relation_kind: "CITES".into(),
                evidence_kind: "extracted_mention".into(),
            },
        ];
        let one = build_subset(&sample_manifest(), &avail, &edges).unwrap();
        let two = build_subset(&sample_manifest(), &avail, &edges).unwrap();
        assert_eq!(one.output_fingerprint, two.output_fingerprint);
        assert_eq!(one.members.len(), 2);
        assert_eq!(one.edges.len(), 1);
        assert_eq!(one.distractors.len(), 2);
        assert!(verify_subset(&one).valid);

        let mut tampered = one.clone();
        tampered.output_fingerprint = "00".repeat(32);
        assert!(!verify_subset(&tampered).valid);
    }

    #[test]
    fn diffs_subset_artifacts_cleanly() {
        let avail: BTreeSet<String> = ["A", "B", "C"].into_iter().map(str::to_owned).collect();
        let mut m1 = sample_manifest();
        m1.distractors.count_per_positive = 0;
        let edges = vec![SubsetEdgeInput {
            edge_id: "e1".into(),
            source_id: "A".into(),
            target_id: "B".into(),
            relation_kind: "CITES".into(),
            evidence_kind: "source_metadata".into(),
        }];
        let left = build_subset(&m1, &avail, &edges).unwrap();
        let mut m2 = m1.clone();
        m2.seed_entities.push(SeedEntity {
            corpus: "legi".into(),
            source_id: "C".into(),
            reason: "added".into(),
            optional: false,
        });
        let right = build_subset(&m2, &avail, &edges).unwrap();
        let diff = diff_subsets(&left, &right);
        assert!(diff.fingerprint_changed);
        assert_eq!(diff.added_members, vec!["C"]);
    }
}
