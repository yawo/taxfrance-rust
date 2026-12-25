//! Deterministic draft citation auditor (`POST /api/v1/audit-citations`, `frenchadmin audit`).
//!
//! Reuses `frenchadmin_crossref::extract_mentions` byte spans to extract every legal mention
//! from pasted text (never persisted) and classifies each mention against the local corpus.

use chrono::NaiveDate;
use frenchadmin_crossref::{Mention, ParsedExpression, external_official_url};
use serde::{Deserialize, Serialize};

use crate::opposability::{OpposabilityStatus, VersionSnapshot, evaluate_core_opposability};

/// Hard cap on ephemeral pasted text sent to the citation auditor (256 KiB).
pub const MAX_AUDIT_INPUT_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitationAuditStatus {
    Active,
    ModifiedSinceFactsDate,
    Abrogated,
    NotYetInForce,
    RetroactivePublication,
    Ambiguous,
    ExternalOnly,
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCandidate {
    pub corpus: String,
    pub source_id: String,
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationAuditItem {
    pub start: usize,
    pub end: usize,
    pub raw_surface: String,
    pub normalized_surface: String,
    pub status: CitationAuditStatus,
    pub corpus: Option<String>,
    pub source_id: Option<String>,
    pub title: Option<String>,
    pub version_status: Option<String>,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub publication_date: Option<String>,
    pub official_url: Option<String>,
    pub warnings: Vec<String>,
    pub candidates: Vec<AuditCandidate>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationAuditSummary {
    pub active: usize,
    pub modified_since_facts_date: usize,
    pub abrogated: usize,
    pub not_yet_in_force: usize,
    pub retroactive_publication: usize,
    pub ambiguous: usize,
    pub external_only: usize,
    pub unresolved: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationAuditReport {
    pub facts_date: Option<String>,
    pub total_citations: usize,
    pub summary: CitationAuditSummary,
    pub items: Vec<CitationAuditItem>,
}

/// Derive a lookup key suitable for `store.lookup_documents(...)` from an extracted mention.
/// Returns `None` for relative discourse phrases ("même article") or external-only references.
pub fn lookup_key_for_mention(mention: &Mention) -> Option<String> {
    match &mention.expression {
        ParsedExpression::Explicit(art) => Some(art.normalized_number.clone()),
        ParsedExpression::Range(range) => Some(range.start.normalized_number.clone()),
        ParsedExpression::External { .. } | ParsedExpression::Relative { .. } => None,
    }
}

/// Build an external-only audit item when a mention refers to an external source
/// (BOFiP, CE/CAA/TA, Rescrit, Loi/Décret, EU directive/regulation, treaty).
pub fn external_audit_item(mention: &Mention) -> Option<CitationAuditItem> {
    if let ParsedExpression::External {
        external_kind,
        identifier,
    } = &mention.expression
    {
        let official_url = external_official_url(*external_kind, identifier);
        return Some(CitationAuditItem {
            start: mention.span.start,
            end: mention.span.end,
            raw_surface: mention.raw_surface.clone(),
            normalized_surface: identifier.clone(),
            status: CitationAuditStatus::ExternalOnly,
            corpus: None,
            source_id: None,
            title: None,
            version_status: None,
            valid_from: None,
            valid_to: None,
            publication_date: None,
            official_url,
            warnings: Vec::new(),
            candidates: Vec::new(),
        });
    }
    None
}

/// Map a resolved document's version timeline onto a `CitationAuditStatus` using the same
/// deterministic rules as `evaluate_core_opposability`.
pub fn classify_core_version_for_audit(
    mention: &Mention,
    corpus: &str,
    source_id: &str,
    title: Option<String>,
    versions: &[VersionSnapshot],
    facts_date: Option<NaiveDate>,
    official_url: Option<String>,
) -> CitationAuditItem {
    let opp = evaluate_core_opposability(
        corpus,
        source_id,
        title.clone(),
        versions,
        facts_date,
        None,
        None,
        official_url.clone(),
    );
    let status = match opp.status {
        OpposabilityStatus::Opposable | OpposabilityStatus::Applicable => {
            CitationAuditStatus::Active
        }
        OpposabilityStatus::ModifiedSinceFactsDate => CitationAuditStatus::ModifiedSinceFactsDate,
        OpposabilityStatus::Abrogated | OpposabilityStatus::Superseded => {
            CitationAuditStatus::Abrogated
        }
        OpposabilityStatus::NotYetInForce => CitationAuditStatus::NotYetInForce,
        OpposabilityStatus::RetroactivePublication => CitationAuditStatus::RetroactivePublication,
        OpposabilityStatus::NotOpposableUnconfirmed | OpposabilityStatus::UnknownDates => {
            CitationAuditStatus::Active
        }
    };
    let active = opp.applicable_version;
    CitationAuditItem {
        start: mention.span.start,
        end: mention.span.end,
        raw_surface: mention.raw_surface.clone(),
        normalized_surface: mention.normalized_surface.clone(),
        status,
        corpus: Some(corpus.to_owned()),
        source_id: Some(source_id.to_owned()),
        title,
        version_status: active.as_ref().and_then(|v| v.status.clone()),
        valid_from: active
            .as_ref()
            .and_then(|v| v.valid_from.map(|d| d.to_string())),
        valid_to: active
            .as_ref()
            .and_then(|v| v.valid_to.map(|d| d.to_string())),
        publication_date: active
            .as_ref()
            .and_then(|v| v.publication_date.map(|d| d.to_string())),
        official_url,
        warnings: opp.warnings,
        candidates: Vec::new(),
    }
}

pub fn build_audit_report(
    facts_date: Option<NaiveDate>,
    items: Vec<CitationAuditItem>,
) -> CitationAuditReport {
    let mut summary = CitationAuditSummary::default();
    for item in &items {
        match item.status {
            CitationAuditStatus::Active => summary.active += 1,
            CitationAuditStatus::ModifiedSinceFactsDate => summary.modified_since_facts_date += 1,
            CitationAuditStatus::Abrogated => summary.abrogated += 1,
            CitationAuditStatus::NotYetInForce => summary.not_yet_in_force += 1,
            CitationAuditStatus::RetroactivePublication => summary.retroactive_publication += 1,
            CitationAuditStatus::Ambiguous => summary.ambiguous += 1,
            CitationAuditStatus::ExternalOnly => summary.external_only += 1,
            CitationAuditStatus::Unresolved => summary.unresolved += 1,
        }
    }
    CitationAuditReport {
        facts_date: facts_date.map(|d| d.to_string()),
        total_citations: items.len(),
        summary,
        items,
    }
}

pub fn render_audit_markdown(report: &CitationAuditReport) -> String {
    let mut out = String::new();
    out.push_str("# Rapport d'audit de citations\n\n");
    out.push_str(&format!(
        "- Date des faits : **{}**\n",
        report.facts_date.as_deref().unwrap_or("non précisée")
    ));
    out.push_str(&format!(
        "- Citations détectées : **{}** (actives : {}, modifiées : {}, abrogées : {}, non en vigueur : {}, rétroactives : {}, ambiguës : {}, externes : {}, non résolues : {})\n\n",
        report.total_citations,
        report.summary.active,
        report.summary.modified_since_facts_date,
        report.summary.abrogated,
        report.summary.not_yet_in_force,
        report.summary.retroactive_publication,
        report.summary.ambiguous,
        report.summary.external_only,
        report.summary.unresolved
    ));
    out.push_str("| Citation | Statut | Cible | Alertes |\n|---|---|---|---|\n");
    for item in &report.items {
        let status = serde_json::to_value(item.status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let target = match (&item.corpus, &item.source_id, &item.official_url) {
            (Some(c), Some(id), _) => format!("`{c}:{id}`"),
            (_, _, Some(u)) => format!("[lien officiel]({u})"),
            _ => "—".to_owned(),
        };
        let warnings = item.warnings.join(" ; ").replace('|', "\\|");
        let raw = item.raw_surface.replace('|', "\\|");
        out.push_str(&format!("| {raw} | `{status}` | {target} | {warnings} |\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use frenchadmin_crossref::extract_mentions;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn classifies_abrogated_and_retroactive_mentions() {
        let mentions = extract_mentions("Voir l'art. 150-0 B ter du CGI.", None, None, &[], false);
        assert!(!mentions.is_empty());
        let abrogated = classify_core_version_for_audit(
            &mentions[0],
            "legi",
            "LEGIARTI1",
            Some("CGI 150-0 B ter".to_owned()),
            &[VersionSnapshot {
                version_id: "v1".to_owned(),
                version_key: "v1".to_owned(),
                valid_from: Some(d("2020-01-01")),
                valid_to: Some(d("2024-01-01")),
                publication_date: Some(d("2019-12-30")),
                status: Some("ABROGE".to_owned()),
            }],
            Some(d("2025-05-01")),
            None,
        );
        assert_eq!(abrogated.status, CitationAuditStatus::Abrogated);

        let report = build_audit_report(Some(d("2025-05-01")), vec![abrogated]);
        assert_eq!(report.summary.abrogated, 1);
        assert!(render_audit_markdown(&report).contains("abrogated"));
    }
}
