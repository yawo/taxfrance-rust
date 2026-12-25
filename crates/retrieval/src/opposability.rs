//! Deterministic opposability & temporal applicability auditor (LPF art. L. 80 A / L. 80 B).
//!
//! Pure rules over ingested document metadata (`publication_date`, `valid_from`, `valid_to`,
//! `status`, `opposable_l80a`, JADE `publi_recueil`). Never invents dates or assumes opposability
//! without explicit statutory publication metadata.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpposabilityStatus {
    Opposable,
    Applicable,
    ModifiedSinceFactsDate,
    NotYetInForce,
    Superseded,
    Abrogated,
    NotOpposableUnconfirmed,
    RetroactivePublication,
    UnknownDates,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionSnapshot {
    pub version_id: String,
    pub version_key: String,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
    pub publication_date: Option<NaiveDate>,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpposabilityEntry {
    pub corpus: String,
    pub source_id: String,
    pub title: Option<String>,
    pub facts_date: Option<String>,
    pub status: OpposabilityStatus,
    pub opposable_l80a: bool,
    pub retroactive_publication: bool,
    pub applicable_version: Option<VersionSnapshot>,
    pub publication_tier: Option<String>,
    pub later_backlinks_count: Option<usize>,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
    pub official_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpposabilityReport {
    pub facts_date: Option<String>,
    pub total_items: usize,
    pub opposable_count: usize,
    pub warning_count: usize,
    pub items: Vec<OpposabilityEntry>,
}

fn is_abrogated_status(status: Option<&str>) -> bool {
    let Some(s) = status else {
        return false;
    };
    let u = s.to_ascii_uppercase();
    u.contains("ABROGE") || u.contains("PERIME") || u.contains("ANNULE")
}

fn version_covers(v: &VersionSnapshot, date: NaiveDate) -> bool {
    match (v.valid_from, v.valid_to) {
        (Some(vf), Some(vt)) => date >= vf && date < vt,
        (Some(vf), None) => date >= vf,
        (None, _) => false,
    }
}

/// Evaluate opposability and temporal applicability for a core corpus document
/// (`legi`, `bofip`, `jade`).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_core_opposability(
    corpus: &str,
    source_id: &str,
    title: Option<String>,
    versions: &[VersionSnapshot],
    facts_date: Option<NaiveDate>,
    publication_tier: Option<String>,
    later_backlinks_count: Option<usize>,
    official_url: Option<String>,
) -> OpposabilityEntry {
    let mut warnings = Vec::new();
    let mut notes = Vec::new();
    let mut opposable_l80a = false;
    let mut retroactive_publication = false;

    if versions.is_empty() {
        warnings.push("Aucune version ingérée pour ce document.".to_owned());
        return OpposabilityEntry {
            corpus: corpus.to_owned(),
            source_id: source_id.to_owned(),
            title,
            facts_date: facts_date.map(|d| d.to_string()),
            status: OpposabilityStatus::UnknownDates,
            opposable_l80a: false,
            retroactive_publication: false,
            applicable_version: None,
            publication_tier,
            later_backlinks_count,
            warnings,
            notes,
            official_url,
        };
    }

    let latest = versions.last().cloned();
    let active = if let Some(d) = facts_date {
        versions
            .iter()
            .rev()
            .find(|v| version_covers(v, d))
            .cloned()
    } else {
        latest.clone()
    };

    let status = match corpus {
        "legi" => {
            if let Some(d) = facts_date {
                if let Some(ref v) = active {
                    if let Some(pub_d) = v.publication_date
                        && pub_d > d
                    {
                        retroactive_publication = true;
                        warnings.push(format!(
                            "Publication ({pub_d}) postérieure à la date des faits ({d}) : risque de rétroactivité."
                        ));
                    }
                    let has_later_version = versions.iter().any(|other| {
                        other.version_id != v.version_id
                            && other
                                .valid_from
                                .zip(v.valid_from)
                                .map(|(o, cur)| o > cur)
                                .unwrap_or(false)
                    });
                    if is_abrogated_status(v.status.as_deref()) {
                        warnings.push(
                            "La version applicable porte un statut abrogé/périmé.".to_owned(),
                        );
                        OpposabilityStatus::Abrogated
                    } else if retroactive_publication {
                        OpposabilityStatus::RetroactivePublication
                    } else if has_later_version {
                        notes.push(
                            "Une version ultérieure a modifié ce texte après la date des faits."
                                .to_owned(),
                        );
                        OpposabilityStatus::ModifiedSinceFactsDate
                    } else {
                        OpposabilityStatus::Applicable
                    }
                } else if versions
                    .iter()
                    .all(|v| v.valid_from.map(|vf| vf > d).unwrap_or(false))
                {
                    warnings.push(format!("Texte non encore en vigueur au {d}."));
                    OpposabilityStatus::NotYetInForce
                } else if versions.iter().all(|v| v.valid_from.is_none()) {
                    warnings.push(
                        "Dates d'effet (valid_from) absentes : applicabilité non vérifiable."
                            .to_owned(),
                    );
                    OpposabilityStatus::UnknownDates
                } else {
                    warnings.push(format!("Texte abrogé ou remplacé avant le {d}."));
                    OpposabilityStatus::Abrogated
                }
            } else {
                warnings.push(
                    "Aucune date des faits fournie : dernière version ingérée affichée.".to_owned(),
                );
                if active
                    .as_ref()
                    .and_then(|v| v.status.as_deref())
                    .map(|s| is_abrogated_status(Some(s)))
                    .unwrap_or(false)
                {
                    OpposabilityStatus::Abrogated
                } else if active.as_ref().and_then(|v| v.valid_from).is_none() {
                    OpposabilityStatus::UnknownDates
                } else {
                    OpposabilityStatus::Applicable
                }
            }
        }
        "bofip" => {
            if let Some(d) = facts_date {
                if let Some(ref v) = active {
                    if let Some(pub_d) = v.publication_date
                        && pub_d > d
                    {
                        retroactive_publication = true;
                        warnings.push(format!(
                            "BOFiP publié le {pub_d}, postérieur à la date des faits ({d})."
                        ));
                    }
                    let has_later_version = versions.iter().any(|other| {
                        other.version_id != v.version_id
                            && other
                                .valid_from
                                .zip(v.valid_from)
                                .map(|(o, cur)| o > cur)
                                .unwrap_or(false)
                    });
                    if is_abrogated_status(v.status.as_deref()) {
                        warnings.push(
                            "Doctrine retirée/rapportée : non opposable sur cette période."
                                .to_owned(),
                        );
                        OpposabilityStatus::Superseded
                    } else if retroactive_publication {
                        OpposabilityStatus::RetroactivePublication
                    } else {
                        opposable_l80a = true;
                        notes.push("Doctrine BOFiP opposable sur le fondement de LPF art. L. 80 A (sous réserve du respect exact de la situation visée).".to_owned());
                        if has_later_version {
                            notes.push("Doctrine modifiée ultérieurement : citer impérativement la version en vigueur à la date des faits.".to_owned());
                        }
                        OpposabilityStatus::Opposable
                    }
                } else if versions.iter().all(|v| v.valid_from.is_none()) {
                    warnings.push(
                        "Dates de validité BOFiP absentes : opposabilité L. 80 A non confirmée."
                            .to_owned(),
                    );
                    OpposabilityStatus::NotOpposableUnconfirmed
                } else {
                    warnings.push(format!("Aucune doctrine BOFiP en vigueur au {d} (supplantée ou non encore publiée)."));
                    OpposabilityStatus::Superseded
                }
            } else {
                warnings.push("Aucune date des faits fournie : opposabilité L. 80 A à vérifier à la date d'imposition/fait générateur.".to_owned());
                OpposabilityStatus::NotOpposableUnconfirmed
            }
        }
        _ => {
            // JADE / jurisprudence
            match publication_tier.as_deref() {
                Some(t) if t.contains("Publié") => {
                    notes.push("Décision publiée au Recueil Lebon.".to_owned());
                }
                Some(t) if t.contains("Mentionné") => {
                    notes.push("Décision mentionnée aux tables du Recueil Lebon.".to_owned());
                }
                _ => {
                    notes.push("Décision inédite / non classée au Recueil.".to_owned());
                }
            }
            if let Some(n) = later_backlinks_count
                && n > 0
            {
                notes.push(format!(
                    "{n} référence(s) entrante(s) postérieure(s) trouvée(s) dans le graphe."
                ));
            }
            if let Some(d) = facts_date
                && let Some(pub_d) = active.as_ref().and_then(|v| v.publication_date)
                && pub_d > d
            {
                notes.push(format!(
                    "Décision rendue/publiée le {pub_d}, postérieurement aux faits ({d}) : jurisprudence déclarative, non constitutive d'un droit L. 80 A."
                ));
            }
            OpposabilityStatus::Applicable
        }
    };

    OpposabilityEntry {
        corpus: corpus.to_owned(),
        source_id: source_id.to_owned(),
        title,
        facts_date: facts_date.map(|d| d.to_string()),
        status,
        opposable_l80a,
        retroactive_publication,
        applicable_version: active,
        publication_tier,
        later_backlinks_count,
        warnings,
        notes,
        official_url,
    }
}

/// Evaluate opposability and temporal applicability for a supplementary corpus document
/// (`rep_min`, `convention_fiscale`, `judilibre_cass`).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_ext_opposability(
    corpus: &str,
    source_id: &str,
    title: Option<String>,
    publication_date: Option<NaiveDate>,
    valid_from: Option<NaiveDate>,
    valid_to: Option<NaiveDate>,
    explicit_opposable_l80a: bool,
    facts_date: Option<NaiveDate>,
    official_url: Option<String>,
) -> OpposabilityEntry {
    let mut warnings = Vec::new();
    let mut notes = Vec::new();
    let mut opposable_l80a = false;
    let mut retroactive_publication = false;

    let version = VersionSnapshot {
        version_id: source_id.to_owned(),
        version_key: source_id.to_owned(),
        valid_from,
        valid_to,
        publication_date,
        status: None,
    };

    let status = match corpus {
        "rep_min" => {
            if !explicit_opposable_l80a {
                warnings.push(
                    "Date de publication au JO absente : opposabilité L. 80 A non confirmée."
                        .to_owned(),
                );
                OpposabilityStatus::NotOpposableUnconfirmed
            } else if let Some(d) = facts_date {
                if let Some(pd) = publication_date
                    && pd > d
                {
                    retroactive_publication = true;
                    warnings.push(format!(
                        "Réponse publiée au JO le {pd}, après la date des faits ({d}) : non opposable pour des faits antérieurs."
                    ));
                    OpposabilityStatus::RetroactivePublication
                } else if valid_to.map(|vt| d >= vt).unwrap_or(false) {
                    warnings.push(format!("Réponse ministérielle caduque avant le {d}."));
                    OpposabilityStatus::Superseded
                } else {
                    opposable_l80a = true;
                    notes.push("Réponse ministérielle publiée au JO : opposable sur le fondement de LPF art. L. 80 A.".to_owned());
                    OpposabilityStatus::Opposable
                }
            } else {
                opposable_l80a = true;
                notes.push(
                    "Publiée au JO (date de faits non fournie : vérifier antériorité).".to_owned(),
                );
                OpposabilityStatus::Opposable
            }
        }
        "convention_fiscale" => match facts_date {
            Some(d) => {
                if valid_from.map(|vf| d < vf).unwrap_or(false) {
                    warnings.push(format!("Convention non encore en vigueur au {d}."));
                    OpposabilityStatus::NotYetInForce
                } else if valid_to.map(|vt| d >= vt).unwrap_or(false) {
                    warnings.push(format!("Convention dénoncée/terminée avant le {d}."));
                    OpposabilityStatus::Abrogated
                } else if valid_from.is_none() {
                    warnings.push(
                        "Date d'entrée en vigueur absente : vérifier les textes officiels."
                            .to_owned(),
                    );
                    OpposabilityStatus::UnknownDates
                } else {
                    notes.push("Convention fiscale en vigueur à la date des faits (supériorité sur le droit interne, art. 55 Constitution).".to_owned());
                    OpposabilityStatus::Applicable
                }
            }
            None => {
                if valid_from.is_none() {
                    OpposabilityStatus::UnknownDates
                } else {
                    OpposabilityStatus::Applicable
                }
            }
        },
        _ => {
            // judilibre_cass
            notes.push("Jurisprudence de la Cour de cassation (Judilibre).".to_owned());
            if let Some(d) = facts_date
                && let Some(pd) = publication_date
                && pd > d
            {
                notes.push(format!(
                    "Arrêt rendu/publié le {pd}, postérieurement aux faits ({d})."
                ));
            }
            OpposabilityStatus::Applicable
        }
    };

    OpposabilityEntry {
        corpus: corpus.to_owned(),
        source_id: source_id.to_owned(),
        title,
        facts_date: facts_date.map(|d| d.to_string()),
        status,
        opposable_l80a,
        retroactive_publication,
        applicable_version: Some(version),
        publication_tier: None,
        later_backlinks_count: None,
        warnings,
        notes,
        official_url,
    }
}

pub fn build_opposability_report(
    facts_date: Option<NaiveDate>,
    items: Vec<OpposabilityEntry>,
) -> OpposabilityReport {
    let total_items = items.len();
    let opposable_count = items.iter().filter(|i| i.opposable_l80a).count();
    let warning_count = items.iter().filter(|i| !i.warnings.is_empty()).count();
    OpposabilityReport {
        facts_date: facts_date.map(|d| d.to_string()),
        total_items,
        opposable_count,
        warning_count,
        items,
    }
}

pub fn render_opposability_markdown(report: &OpposabilityReport) -> String {
    let mut out = String::new();
    out.push_str("## Contrôle d'opposabilité et d'applicabilité temporelle\n\n");
    if let Some(d) = &report.facts_date {
        out.push_str(&format!("- Date des faits : **{d}**\n"));
    } else {
        out.push_str("- Date des faits : *non précisée*\n");
    }
    out.push_str(&format!(
        "- Sources examinées : **{}** | Opposables L. 80 A : **{}** | Avec avertissement : **{}**\n\n",
        report.total_items, report.opposable_count, report.warning_count
    ));
    out.push_str("| Source | Statut | L. 80 A | Observations |\n|---|---|---|---|\n");
    for item in &report.items {
        let mut obs = Vec::new();
        obs.extend(item.warnings.iter().map(|w| format!("⚠ {w}")));
        obs.extend(item.notes.iter().cloned());
        let obs_s = obs.join(" — ").replace('|', "\\|");
        let label = format!("{}:{}", item.corpus, item.source_id);
        let status = serde_json::to_value(item.status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        out.push_str(&format!(
            "| `{label}` | `{status}` | {} | {obs_s} |\n",
            if item.opposable_l80a { "oui" } else { "non" }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn rep_min_without_jo_date_is_never_opposable() {
        let entry = evaluate_ext_opposability(
            "rep_min",
            "AN-16-1",
            Some("QE test".to_owned()),
            Some(d("2025-01-10")),
            Some(d("2025-01-10")),
            None,
            false,
            Some(d("2025-06-01")),
            None,
        );
        assert!(!entry.opposable_l80a);
        assert_eq!(entry.status, OpposabilityStatus::NotOpposableUnconfirmed);
    }

    #[test]
    fn flags_retroactive_legi_publication() {
        let vs = vec![VersionSnapshot {
            version_id: "v1".to_owned(),
            version_key: "v1".to_owned(),
            valid_from: Some(d("2025-01-01")),
            valid_to: None,
            publication_date: Some(d("2025-02-15")),
            status: Some("VIGUEUR".to_owned()),
        }];
        let entry = evaluate_core_opposability(
            "legi",
            "LEGIARTI1",
            Some("Art. test".to_owned()),
            &vs,
            Some(d("2025-01-15")),
            None,
            None,
            None,
        );
        assert!(entry.retroactive_publication);
        assert_eq!(entry.status, OpposabilityStatus::RetroactivePublication);
    }

    #[test]
    fn bofip_active_version_is_opposable_l80a() {
        let vs = vec![VersionSnapshot {
            version_id: "b1".to_owned(),
            version_key: "b1".to_owned(),
            valid_from: Some(d("2024-01-01")),
            valid_to: Some(d("2026-01-01")),
            publication_date: Some(d("2024-01-01")),
            status: Some("VIGUEUR".to_owned()),
        }];
        let entry = evaluate_core_opposability(
            "bofip",
            "BOI-IS-BASE-10",
            Some("IS Base".to_owned()),
            &vs,
            Some(d("2025-06-01")),
            None,
            None,
            None,
        );
        assert!(entry.opposable_l80a);
        assert_eq!(entry.status, OpposabilityStatus::Opposable);
    }
}
