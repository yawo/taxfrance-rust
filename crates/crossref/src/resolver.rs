//! Deterministic-first cross-reference resolver implementing the Python A–E
//! cascade parity plus range expansion, discourse-relative anchors, external
//! entities, and explicit abstention.
//!
//! Parity constants from `crossreference/{resolver,fuzzy_resolver,semantic_resolver,confidence}.py`:
//! - Cascade A: exact scoped (`0.99` explicit code, `0.96` temporal unique)
//! - Cascade B: loose exact (`0.92` explicit code, `0.85` loose)
//! - Cascade C: tax-core family prior `{CGI, LPF, CIBS}`, rejects generic `\d{1,2}(?: BIS|TER)?` (`0.84`)
//! - Cascade D: fuzzy scoped (min score 96.0, top-2 delta >= 2.0 or single >= 99.0; base `0.78`)
//! - Cascade E: optional semantic scoped (min cosine 0.75 with alias / 0.85 without; base `0.65`)
//! - Edge acceptance threshold: `0.55` (heuristic `ScoreKind::RuleScoped` / `UncalibratedScore`).

use std::collections::HashMap;

use chrono::NaiveDate;
use frenchadmin_domain::{DocumentId, VersionId};
use serde::{Deserialize, Serialize};

use crate::aliases::CodeFamily;
use crate::model::{
    ArticleRef, Confidence, Mention, ParsedExpression, Resolution, ResolutionRoute,
    ResolutionStatus,
};
use crate::normalize::{
    is_generic_article_number, normalize_article_number, normalize_article_number_loose,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub document_id: DocumentId,
    pub version_id: Option<VersionId>,
    pub source_id: String,
    pub parent_text_id: String,
    pub code_family: CodeFamily,
    pub normalized_number: String,
    pub loose_number: String,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
}

impl CatalogEntry {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        document_id: DocumentId,
        version_id: Option<VersionId>,
        source_id: impl Into<String>,
        parent_text_id: impl Into<String>,
        code_family: CodeFamily,
        raw_number: &str,
        valid_from: Option<NaiveDate>,
        valid_to: Option<NaiveDate>,
    ) -> Self {
        Self {
            document_id,
            version_id,
            source_id: source_id.into(),
            parent_text_id: parent_text_id.into(),
            code_family,
            normalized_number: normalize_article_number(raw_number),
            loose_number: normalize_article_number_loose(raw_number),
            valid_from,
            valid_to,
        }
    }

    pub fn applies_on(&self, date: Option<NaiveDate>) -> bool {
        let Some(d) = date else {
            return true;
        };
        if let Some(from) = self.valid_from
            && d < from
        {
            return false;
        }
        if let Some(to) = self.valid_to
            && d >= to
        {
            return false;
        }
        true
    }
}

/// In-memory LEGI reference catalog indexed by normalized and loose article numbers.
#[derive(Clone, Debug, Default)]
pub struct ReferenceCatalog {
    entries: Vec<CatalogEntry>,
    by_exact: HashMap<String, Vec<usize>>,
    by_loose: HashMap<String, Vec<usize>>,
}

impl ReferenceCatalog {
    #[allow(clippy::too_many_arguments)]
    pub fn new(entries: Vec<CatalogEntry>) -> Self {
        let mut by_exact: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_loose: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, entry) in entries.iter().enumerate() {
            by_exact
                .entry(entry.normalized_number.clone())
                .or_default()
                .push(idx);
            by_loose
                .entry(entry.loose_number.clone())
                .or_default()
                .push(idx);
        }
        Self {
            entries,
            by_exact,
            by_loose,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[CatalogEntry] {
        &self.entries
    }

    fn scoped_candidates(
        &self,
        parent_text_ids: &[String],
        code_family: Option<CodeFamily>,
        source_date: Option<NaiveDate>,
        use_tax_core_only: bool,
    ) -> Vec<&CatalogEntry> {
        self.entries
            .iter()
            .filter(|e| e.applies_on(source_date))
            .filter(|e| {
                if !parent_text_ids.is_empty() {
                    parent_text_ids.contains(&e.parent_text_id)
                } else if let Some(fam) = code_family {
                    e.code_family == fam
                } else if use_tax_core_only {
                    e.code_family.is_tax_core()
                } else {
                    false
                }
            })
            .collect()
    }
}

/// Optional semantic candidate provider (cascade E).
pub trait SemanticCandidateProvider: Send + Sync {
    fn search_scoped(
        &self,
        context_window: &str,
        allowed_source_ids: &[String],
        top_k: usize,
    ) -> Vec<(String, f32)>;
}

/// Resolution policy carrying explicit Python parity constants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResolutionPolicy {
    pub fuzzy_min_score: f32,
    pub fuzzy_top2_delta: f32,
    pub fuzzy_single_min_score: f32,
    pub semantic_min_with_alias: f32,
    pub semantic_min_without_alias: f32,
    pub edge_accept_threshold: f32,
    pub max_range_expansion: usize,
    pub repeated_mention_source_bonus: f32,
    pub enable_fuzzy: bool,
    pub enable_semantic: bool,
}

impl Default for ResolutionPolicy {
    fn default() -> Self {
        Self {
            fuzzy_min_score: 96.0,
            fuzzy_top2_delta: 2.0,
            fuzzy_single_min_score: 99.0,
            semantic_min_with_alias: 0.75,
            semantic_min_without_alias: 0.85,
            edge_accept_threshold: 0.55,
            max_range_expansion: 50,
            repeated_mention_source_bonus: 0.05,
            enable_fuzzy: true,
            enable_semantic: false,
        }
    }
}

/// Resolve a sequence of ordered mentions from one text unit against `catalog`.
/// Order matters for discourse-relative mentions (`le même article`, etc.).
pub fn resolve_mentions(
    mentions: &[Mention],
    catalog: &ReferenceCatalog,
    policy: &ResolutionPolicy,
    semantic: Option<&dyn SemanticCandidateProvider>,
) -> Vec<Resolution> {
    // Count repeated normalized surfaces for Python's +0.05 multi-occurrence adjustment.
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for m in mentions {
        *counts.entry(m.normalized_surface.as_str()).or_default() += 1;
    }

    let mut last_resolved_anchor: Option<&CatalogEntry> = None;
    let mut results = Vec::with_capacity(mentions.len());

    for mention in mentions {
        let repeated = counts
            .get(mention.normalized_surface.as_str())
            .copied()
            .unwrap_or(1)
            > 1;
        let res = match &mention.expression {
            ParsedExpression::External {
                external_kind,
                identifier,
            } => Resolution {
                mention_id: mention.mention_id,
                status: ResolutionStatus::External,
                route: ResolutionRoute::External,
                target_document_id: None,
                target_version_id: None,
                target_source_id: None,
                candidate_ids: Vec::new(),
                expanded_targets: Vec::new(),
                truncated_expansion: false,
                confidence: Confidence::RuleExact(1.0),
                explain: format!("external reference ({external_kind:?}): {identifier}"),
                source_date: mention.source_date,
                accepted_as_edge: false,
                abstain_reason: None,
            },
            ParsedExpression::Relative { relative_kind, .. } => {
                if let Some(anchor) = last_resolved_anchor {
                    let score = 0.85_f32;
                    Resolution {
                        mention_id: mention.mention_id,
                        status: ResolutionStatus::Resolved,
                        route: ResolutionRoute::RelativeAnchor,
                        target_document_id: Some(anchor.document_id),
                        target_version_id: anchor.version_id,
                        target_source_id: Some(anchor.source_id.clone()),
                        candidate_ids: vec![anchor.source_id.clone()],
                        expanded_targets: Vec::new(),
                        truncated_expansion: false,
                        confidence: Confidence::RuleScoped(score),
                        explain: format!(
                            "relative {relative_kind:?} resolved to preceding anchor {}",
                            anchor.source_id
                        ),
                        source_date: mention.source_date,
                        accepted_as_edge: score >= policy.edge_accept_threshold,
                        abstain_reason: None,
                    }
                } else {
                    unresolved(
                        mention,
                        format!("relative {relative_kind:?} has no valid preceding anchor"),
                        "missing_discourse_anchor",
                    )
                }
            }
            ParsedExpression::Range(range) => {
                let start_res = resolve_single_article(
                    mention,
                    &range.start,
                    catalog,
                    policy,
                    semantic,
                    repeated,
                );
                let end_res = resolve_single_article(
                    mention, &range.end, catalog, policy, semantic, repeated,
                );
                if let (Some(s_id), Some(e_id)) =
                    (&start_res.target_source_id, &end_res.target_source_id)
                {
                    let (mut expanded, truncated) = expand_range_in_catalog(
                        catalog,
                        &range.start,
                        &range.end,
                        mention.source_date,
                        policy.max_range_expansion.min(range.max_expansion),
                    );
                    if expanded.is_empty() {
                        expanded = vec![s_id.clone(), e_id.clone()];
                    }
                    let score = start_res.confidence.value().min(end_res.confidence.value());
                    Resolution {
                        mention_id: mention.mention_id,
                        status: ResolutionStatus::Resolved,
                        route: ResolutionRoute::RangeExpanded,
                        target_document_id: start_res.target_document_id,
                        target_version_id: start_res.target_version_id,
                        target_source_id: Some(s_id.clone()),
                        candidate_ids: expanded.clone(),
                        expanded_targets: expanded,
                        truncated_expansion: truncated,
                        confidence: Confidence::RuleScoped(score),
                        explain: format!("range {}..{} expanded", s_id, e_id),
                        source_date: mention.source_date,
                        accepted_as_edge: score >= policy.edge_accept_threshold,
                        abstain_reason: None,
                    }
                } else {
                    unresolved(
                        mention,
                        format!(
                            "range endpoints unresolved: start={:?}, end={:?}",
                            start_res.status, end_res.status
                        ),
                        "range_endpoint_unresolved",
                    )
                }
            }
            ParsedExpression::Explicit(article) => {
                let res =
                    resolve_single_article(mention, article, catalog, policy, semantic, repeated);
                if res.status == ResolutionStatus::Resolved
                    && let Some(sid) = &res.target_source_id
                {
                    last_resolved_anchor = catalog.entries.iter().find(|e| &e.source_id == sid);
                }
                res
            }
        };
        results.push(res);
    }

    results
}

fn expand_range_in_catalog(
    catalog: &ReferenceCatalog,
    start: &ArticleRef,
    end: &ArticleRef,
    source_date: Option<NaiveDate>,
    cap: usize,
) -> (Vec<String>, bool) {
    let Some(fam) = start.code_family.or(end.code_family) else {
        return (Vec::new(), false);
    };
    let mut series: Vec<&CatalogEntry> = catalog
        .entries
        .iter()
        .filter(|e| e.code_family == fam && e.applies_on(source_date))
        .collect();
    series.sort_by(|a, b| a.normalized_number.cmp(&b.normalized_number));
    let mut out = Vec::new();
    let mut truncated = false;
    for entry in series {
        if entry.normalized_number >= start.normalized_number
            && entry.normalized_number <= end.normalized_number
        {
            if out.len() >= cap {
                truncated = true;
                break;
            }
            out.push(entry.source_id.clone());
        }
    }
    (out, truncated)
}

fn resolve_single_article(
    mention: &Mention,
    article: &ArticleRef,
    catalog: &ReferenceCatalog,
    policy: &ResolutionPolicy,
    semantic: Option<&dyn SemanticCandidateProvider>,
    repeated: bool,
) -> Resolution {
    let has_explicit_alias = article.code_family.is_some();
    let has_scope = has_explicit_alias || !mention.parent_text_ids.is_empty();

    // Cascade A — exact scoped.
    if has_scope {
        let mut hits = exact_scoped(
            catalog,
            &article.normalized_number,
            mention,
            article.code_family,
        );
        if hits.len() == 1 {
            return make_resolved(
                mention,
                hits[0],
                ResolutionRoute::ExactScoped,
                if has_explicit_alias { 0.99 } else { 0.96 },
                if has_explicit_alias {
                    Confidence::RuleExact
                } else {
                    Confidence::RuleScoped
                },
                "exact_number_and_explicit_code_or_temporal_unique",
                mention.in_vu_section,
                repeated,
                has_explicit_alias,
                false,
                policy,
            );
        }
        if hits.len() > 1 {
            hits.sort_by_key(|e| e.code_family.tax_core_priority());
            let first_prio = hits[0].code_family.tax_core_priority();
            let top: Vec<&CatalogEntry> = hits
                .into_iter()
                .filter(|e| e.code_family.tax_core_priority() == first_prio)
                .collect();
            if top.len() == 1 {
                return make_resolved(
                    mention,
                    top[0],
                    ResolutionRoute::ExactScoped,
                    0.96,
                    Confidence::RuleScoped,
                    "exact_number_and_family_tier_unique",
                    mention.in_vu_section,
                    repeated,
                    has_explicit_alias,
                    false,
                    policy,
                );
            }
            return ambiguous(
                mention,
                top.iter().map(|e| e.source_id.clone()).collect(),
                "multiple scoped exact candidates remain",
            );
        }
    }

    // Cascade B — loose exact scoped.
    if has_scope {
        let hits = loose_scoped(catalog, &article.loose_number, mention, article.code_family);
        if hits.len() == 1 {
            return make_resolved(
                mention,
                hits[0],
                ResolutionRoute::LooseExact,
                if has_explicit_alias { 0.92 } else { 0.85 },
                Confidence::RuleScoped,
                if has_explicit_alias {
                    "exact_loose_and_explicit_code"
                } else {
                    "exact_loose"
                },
                mention.in_vu_section,
                repeated,
                has_explicit_alias,
                false,
                policy,
            );
        }
        if hits.len() > 1 {
            return ambiguous(
                mention,
                hits.iter().map(|e| e.source_id.clone()).collect(),
                "multiple loose scoped candidates remain",
            );
        }
    }

    // Cascade C — tax-core family prior when NO explicit code family was detected.
    if !has_explicit_alias {
        let is_generic = is_generic_article_number(&article.normalized_number);
        if !is_generic {
            let mut core_hits: Vec<&CatalogEntry> = catalog
                .by_exact
                .get(&article.normalized_number)
                .into_iter()
                .flatten()
                .map(|&idx| &catalog.entries[idx])
                .filter(|e| e.applies_on(mention.source_date) && e.code_family.is_tax_core())
                .collect();
            if !core_hits.is_empty() {
                core_hits.sort_by_key(|e| e.code_family.tax_core_priority());
                let best_prio = core_hits[0].code_family.tax_core_priority();
                let top: Vec<&CatalogEntry> = core_hits
                    .into_iter()
                    .filter(|e| e.code_family.tax_core_priority() == best_prio)
                    .collect();
                if top.len() == 1 {
                    return make_resolved(
                        mention,
                        top[0],
                        ResolutionRoute::FamilyPrior,
                        0.84,
                        Confidence::UncalibratedScore,
                        "exact_number_core_family_only",
                        mention.in_vu_section,
                        repeated,
                        false,
                        is_generic,
                        policy,
                    );
                }
                return ambiguous(
                    mention,
                    top.iter().map(|e| e.source_id.clone()).collect(),
                    "multiple tax-core candidates remain under family prior",
                );
            }
        }
    }

    // Cascade D — fuzzy scoped matching.
    if policy.enable_fuzzy {
        let scope = catalog.scoped_candidates(
            &mention.parent_text_ids,
            article.code_family,
            mention.source_date,
            !has_explicit_alias,
        );
        let mut scored: Vec<(&CatalogEntry, f32)> = scope
            .into_iter()
            .filter(|e| !structural_mismatch(&article.loose_number, &e.loose_number))
            .map(|e| {
                (
                    e,
                    similarity_percent(&article.loose_number, &e.loose_number),
                )
            })
            .filter(|(_, s)| *s >= policy.fuzzy_min_score)
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        if let Some(&(best, best_score)) = scored.first() {
            let unique_ok = if scored.len() == 1 {
                best_score >= policy.fuzzy_single_min_score
            } else {
                best_score - scored[1].1 >= policy.fuzzy_top2_delta
            };
            if unique_ok {
                return make_resolved(
                    mention,
                    best,
                    ResolutionRoute::FuzzyScoped,
                    0.78,
                    Confidence::UncalibratedScore,
                    &format!("fuzzy_scoped ({best_score:.1})"),
                    mention.in_vu_section,
                    repeated,
                    has_explicit_alias,
                    false,
                    policy,
                );
            }
            return ambiguous(
                mention,
                scored
                    .iter()
                    .take(5)
                    .map(|(e, _)| e.source_id.clone())
                    .collect(),
                "fuzzy candidates within top-2 margin",
            );
        }
    }

    // Cascade E — optional semantic scoped fallback.
    if policy.enable_semantic
        && let Some(provider) = semantic
    {
        let scope = catalog.scoped_candidates(
            &mention.parent_text_ids,
            article.code_family,
            mention.source_date,
            !has_explicit_alias,
        );
        let allowed_ids: Vec<String> = scope.iter().map(|e| e.source_id.clone()).collect();
        if !allowed_ids.is_empty() {
            let min_sim = if has_explicit_alias {
                policy.semantic_min_with_alias
            } else {
                policy.semantic_min_without_alias
            };
            let hits = provider.search_scoped(&mention.context_window, &allowed_ids, 5);
            if let Some((best_id, sim)) = hits.first()
                && *sim >= min_sim
                && let Some(entry) = scope.iter().copied().find(|e| &e.source_id == best_id)
            {
                let boost = if *sim >= 0.92 {
                    0.35
                } else if *sim >= 0.85 {
                    0.25
                } else {
                    0.15
                };
                return make_resolved(
                    mention,
                    entry,
                    ResolutionRoute::SemanticScoped,
                    0.65 + boost,
                    Confidence::UncalibratedScore,
                    &format!("semantic_scoped (cos={sim:.3})"),
                    mention.in_vu_section,
                    repeated,
                    has_explicit_alias,
                    false,
                    policy,
                );
            }
        }
    }

    unresolved(
        mention,
        "no scoped candidate matched cascade A-E",
        "no_candidate",
    )
}

fn exact_scoped<'a>(
    catalog: &'a ReferenceCatalog,
    normalized: &str,
    mention: &Mention,
    code_family: Option<CodeFamily>,
) -> Vec<&'a CatalogEntry> {
    catalog
        .by_exact
        .get(normalized)
        .into_iter()
        .flatten()
        .map(|&idx| &catalog.entries[idx])
        .filter(|e| e.applies_on(mention.source_date))
        .filter(|e| {
            if !mention.parent_text_ids.is_empty() {
                mention.parent_text_ids.contains(&e.parent_text_id)
            } else if let Some(fam) = code_family {
                e.code_family == fam
            } else {
                false
            }
        })
        .collect()
}

fn loose_scoped<'a>(
    catalog: &'a ReferenceCatalog,
    loose: &str,
    mention: &Mention,
    code_family: Option<CodeFamily>,
) -> Vec<&'a CatalogEntry> {
    catalog
        .by_loose
        .get(loose)
        .into_iter()
        .flatten()
        .map(|&idx| &catalog.entries[idx])
        .filter(|e| e.applies_on(mention.source_date))
        .filter(|e| {
            if !mention.parent_text_ids.is_empty() {
                mention.parent_text_ids.contains(&e.parent_text_id)
            } else if let Some(fam) = code_family {
                e.code_family == fam
            } else {
                false
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn make_resolved(
    mention: &Mention,
    entry: &CatalogEntry,
    route: ResolutionRoute,
    base: f32,
    ctor: fn(f32) -> Confidence,
    reason: &str,
    in_vu: bool,
    repeated: bool,
    has_alias: bool,
    generic: bool,
    policy: &ResolutionPolicy,
) -> Resolution {
    let mut score = base;
    let mut adjustments = Vec::new();
    if in_vu {
        score += 0.05;
        adjustments.push("vu+0.05");
    }
    if repeated {
        score += policy.repeated_mention_source_bonus;
        adjustments.push("repeat+0.05");
    }
    if !has_alias {
        score -= 0.05;
        adjustments.push("no_alias-0.05");
    }
    if generic {
        score -= 0.10;
        adjustments.push("generic-0.10");
    }
    let score = score.clamp(0.0, 1.0);
    let explain = if adjustments.is_empty() {
        format!("{reason} => {score:.2}")
    } else {
        format!("{reason} [{}] => {score:.2}", adjustments.join(", "))
    };
    Resolution {
        mention_id: mention.mention_id,
        status: ResolutionStatus::Resolved,
        route,
        target_document_id: Some(entry.document_id),
        target_version_id: entry.version_id,
        target_source_id: Some(entry.source_id.clone()),
        candidate_ids: vec![entry.source_id.clone()],
        expanded_targets: Vec::new(),
        truncated_expansion: false,
        confidence: ctor(score),
        explain,
        source_date: mention.source_date,
        accepted_as_edge: score >= policy.edge_accept_threshold,
        abstain_reason: None,
    }
}

fn ambiguous(mention: &Mention, candidates: Vec<String>, explain: &str) -> Resolution {
    Resolution {
        mention_id: mention.mention_id,
        status: ResolutionStatus::Ambiguous,
        route: ResolutionRoute::Unresolved,
        target_document_id: None,
        target_version_id: None,
        target_source_id: None,
        candidate_ids: candidates,
        expanded_targets: Vec::new(),
        truncated_expansion: false,
        confidence: Confidence::UncalibratedScore(0.0),
        explain: explain.to_owned(),
        source_date: mention.source_date,
        accepted_as_edge: false,
        abstain_reason: Some("ambiguous_candidates".to_owned()),
    }
}

fn unresolved(mention: &Mention, explain: impl Into<String>, reason: &str) -> Resolution {
    Resolution {
        mention_id: mention.mention_id,
        status: ResolutionStatus::Unresolved,
        route: ResolutionRoute::Unresolved,
        target_document_id: None,
        target_version_id: None,
        target_source_id: None,
        candidate_ids: Vec::new(),
        expanded_targets: Vec::new(),
        truncated_expansion: false,
        confidence: Confidence::UncalibratedScore(0.0),
        explain: explain.into(),
        source_date: mention.source_date,
        accepted_as_edge: false,
        abstain_reason: Some(reason.to_owned()),
    }
}

/// Reject fuzzy matches whose leading digit sequence differs (e.g. `201` vs `202`).
fn structural_mismatch(a: &str, b: &str) -> bool {
    let digits_a: String = a.chars().take_while(|c| c.is_ascii_digit()).collect();
    let digits_b: String = b.chars().take_while(|c| c.is_ascii_digit()).collect();
    !digits_a.is_empty() && !digits_b.is_empty() && digits_a != digits_b
}

/// Normalized Levenshtein similarity in `[0.0, 100.0]`.
fn similarity_percent(a: &str, b: &str) -> f32 {
    if a == b {
        return 100.0;
    }
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let max_len = ac.len().max(bc.len());
    if max_len == 0 {
        return 100.0;
    }
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut curr = vec![0usize; bc.len() + 1];
    for (i, &ca) in ac.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    let dist = prev[bc.len()];
    (1.0 - (dist as f32 / max_len as f32)) * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::extract_mentions;
    use frenchadmin_domain::{Corpus, document_id};

    fn entry(source_id: &str, family: CodeFamily, num: &str) -> CatalogEntry {
        CatalogEntry::new(
            document_id(Corpus::Legi, source_id),
            None,
            source_id,
            family.legi_text_id().unwrap_or("OTHER"),
            family,
            num,
            NaiveDate::from_ymd_opt(2020, 1, 1),
            None,
        )
    }

    #[test]
    fn resolves_cascade_a_exact_scoped_and_c_family_prior() {
        let catalog = ReferenceCatalog::new(vec![
            entry("LEGI_CGI_200", CodeFamily::Cgi, "200"),
            entry("LEGI_LPF_L80A", CodeFamily::Lpf, "L. 80 A"),
            entry("LEGI_CC_12", CodeFamily::CodeCivil, "12"),
        ]);
        let mentions = extract_mentions(
            "Voir art. L. 80 A du LPF, l'art. 200, et l'art. 12.",
            None,
            NaiveDate::from_ymd_opt(2025, 1, 1),
            &[],
            false,
        );
        let res = resolve_mentions(&mentions, &catalog, &ResolutionPolicy::default(), None);
        assert_eq!(res.len(), 3);
        assert_eq!(res[0].route, ResolutionRoute::ExactScoped);
        assert_eq!(res[0].target_source_id.as_deref(), Some("LEGI_LPF_L80A"));
        assert_eq!(res[1].route, ResolutionRoute::FamilyPrior);
        assert_eq!(res[1].target_source_id.as_deref(), Some("LEGI_CGI_200"));
        // Generic article `12` without explicit code must abstain!
        assert_eq!(res[2].status, ResolutionStatus::Unresolved);
        assert_eq!(res[2].abstain_reason.as_deref(), Some("no_candidate"));
    }

    #[test]
    fn resolves_relative_anchor_and_abstains_without_one() {
        let catalog = ReferenceCatalog::new(vec![entry("LEGI_CGI_200", CodeFamily::Cgi, "200")]);
        let orphan = extract_mentions("Selon le même article.", None, None, &[], false);
        let orphan_res = resolve_mentions(&orphan, &catalog, &ResolutionPolicy::default(), None);
        assert_eq!(orphan_res[0].status, ResolutionStatus::Unresolved);
        assert_eq!(
            orphan_res[0].abstain_reason.as_deref(),
            Some("missing_discourse_anchor")
        );

        let anchored = extract_mentions(
            "Selon l'art. 200 du CGI, et le même article alinéa 2.",
            None,
            None,
            &[],
            false,
        );
        let anchored_res =
            resolve_mentions(&anchored, &catalog, &ResolutionPolicy::default(), None);
        assert_eq!(anchored_res[1].route, ResolutionRoute::RelativeAnchor);
        assert_eq!(
            anchored_res[1].target_source_id.as_deref(),
            Some("LEGI_CGI_200")
        );
    }

    #[test]
    fn expands_ranges_with_cap() {
        let catalog = ReferenceCatalog::new(vec![
            entry("LEGI_150U", CodeFamily::Cgi, "150 U"),
            entry("LEGI_150UA", CodeFamily::Cgi, "150 UA"),
            entry("LEGI_150UB", CodeFamily::Cgi, "150 UB"),
            entry("LEGI_150UC", CodeFamily::Cgi, "150 UC"),
        ]);
        let mentions = extract_mentions("Articles 150 U à 150 UC du CGI.", None, None, &[], false);
        let policy = ResolutionPolicy {
            max_range_expansion: 2,
            ..Default::default()
        };
        let res = resolve_mentions(&mentions, &catalog, &policy, None);
        assert_eq!(res[0].route, ResolutionRoute::RangeExpanded);
        assert_eq!(res[0].expanded_targets.len(), 2);
        assert!(res[0].truncated_expansion);
    }
}
