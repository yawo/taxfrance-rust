//! Deterministic French tax litigation & procedure calculators (LPF & CGI).
//!
//! Verified statutory sources:
//! - Droit de reprise : LPF art. L. 169 (IR/IS 3 ans, activité occulte 10 ans), L. 176 (TVA 3 ans /
//!   10 ans occulte), L. 173/L. 174 (CFE/CVAE), L. 180/L. 186 (IFI / droits d'enregistrement 3 ans
//!   ou 6 ans en l'absence de déclaration / omission).
//! - Réclamation contentieuse : LPF art. R.* 196-1 (31 déc. N+2 suivant mise en recouvrement/versement)
//!   & mention sursis de paiement (LPF art. L. 277).
//! - Proposition de rectification : LPF art. L. 57 (30 j + prorogation 30 j en contradictoire ;
//!   30 j fixe hors contradictoire / taxation d'office).
//! - Intérêt de retard : CGI art. 1727 (0,20 %/mois ; -50 % en régularisation spontanée art. 1727 V).
//! - Majorations : CGI art. 1728 (10 % / 40 % / 80 %) & art. 1729 (40 % manquement délibéré /
//!   80 % manœuvres frauduleuses ou abus de droit).

use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::calculators::StatutoryCitation;

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn require_non_negative(name: &str, v: f64) -> Result<f64, String> {
    if !v.is_finite() || v < 0.0 {
        return Err(format!("{name} must be a finite number >= 0"));
    }
    Ok(v)
}

#[derive(Clone, Debug, Deserialize)]
pub struct RepriseRequest {
    /// Tax category: `ir`, `is`, `tva`, `cfe`, `cvae`, `ifi`, `enregistrement`.
    pub tax_type: String,
    /// Tax year to which the imposition relates (e.g., 2024).
    pub tax_year: i32,
    /// True for *activité occulte* / non-déclaration d'avoirs étrangers (extends reprise to 10 ans for IR/IS/TVA).
    #[serde(default)]
    pub activite_occulte: bool,
    /// True when IFI / enregistrement return was omitted or incomplete (extends to 6 ans under L. 186).
    #[serde(default)]
    pub omission_declaration: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct RepriseResult {
    pub tax_type: String,
    pub tax_year: i32,
    pub years: i32,
    pub expires_on: String,
    pub citation: StatutoryCitation,
    pub note: &'static str,
}

pub fn calculate_reprise(req: &RepriseRequest) -> Result<RepriseResult, String> {
    if !(1990..=2100).contains(&req.tax_year) {
        return Err("tax_year must be between 1990 and 2100".to_owned());
    }
    let kind = req.tax_type.trim().to_ascii_lowercase();
    let (years, article, note) = match kind.as_str() {
        "ir" | "is" => {
            if req.activite_occulte {
                (
                    10,
                    "L. 169 al. 3",
                    "Extension à 10 ans en cas d'activité occulte ou de manquement aux obligations déclaratives (comptes étrangers, etc.).",
                )
            } else {
                (
                    3,
                    "L. 169 al. 1",
                    "Délai général de reprise : jusqu'à la fin de la 3e année suivant celle au titre de laquelle l'impôt est dû.",
                )
            }
        }
        "tva" => {
            if req.activite_occulte {
                (
                    10,
                    "L. 176 al. 2",
                    "Extension à 10 ans en cas d'activité occulte.",
                )
            } else {
                (
                    3,
                    "L. 176 al. 1",
                    "Délai général TVA : jusqu'à la fin de la 3e année suivant celle au cours de laquelle la taxe est devenue exigible.",
                )
            }
        }
        "cfe" | "cvae" => (
            3,
            "L. 173 / L. 174",
            "Impôts directs locaux (CFE/CVAE) : principe 3 ans suivant l'année d'imposition (vérifier exceptions spécifiques).",
        ),
        "ifi" | "enregistrement" => {
            if req.omission_declaration {
                (
                    6,
                    "L. 186",
                    "Délai de reprise de 6 ans en l'absence de déclaration ou si l'exigibilité n'est pas suffisamment révélée.",
                )
            } else {
                (
                    3,
                    "L. 180",
                    "Délai abrégé de 3 ans lorsque l'exigibilité des droits est suffisamment révélée par la déclaration.",
                )
            }
        }
        other => {
            return Err(format!(
                "unsupported tax_type {other:?}; expected ir, is, tva, cfe, cvae, ifi, or enregistrement"
            ));
        }
    };
    let expires_on = NaiveDate::from_ymd_opt(req.tax_year + years, 12, 31)
        .ok_or_else(|| "invalid computed expiration date".to_owned())?;
    Ok(RepriseResult {
        tax_type: kind,
        tax_year: req.tax_year,
        years,
        expires_on: expires_on.to_string(),
        citation: StatutoryCitation {
            code: "LPF",
            article,
            valid_from: "2020-01-01",
            valid_to: None,
            source_note: "legifrance.gouv.fr (LPF livre I, contrôle de l'impôt)",
        },
        note,
    })
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReclamationRequest {
    /// ISO date (`YYYY-MM-DD`) of payment, collection notice (*mise en recouvrement*), or event.
    pub event_date: String,
    /// Optional: true if taxpayer requests *sursis de paiement* (LPF art. L. 277).
    #[serde(default)]
    pub request_sursis: bool,
    /// Optional: true for local taxes (CFE/taxe foncière) which use N+1 instead of N+2 under R.* 196-2.
    #[serde(default)]
    pub local_tax: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReclamationResult {
    pub event_date: String,
    pub deadline_date: String,
    pub sursis_note: Option<&'static str>,
    pub citation: StatutoryCitation,
    pub warning: &'static str,
}

pub fn calculate_reclamation_deadline(
    req: &ReclamationRequest,
) -> Result<ReclamationResult, String> {
    let event = NaiveDate::parse_from_str(req.event_date.trim(), "%Y-%m-%d").map_err(|_| {
        format!(
            "invalid event_date {:?}; expected YYYY-MM-DD",
            req.event_date
        )
    })?;
    let (years_add, article) = if req.local_tax {
        (1, "R.* 196-2")
    } else {
        (2, "R.* 196-1")
    };
    let deadline = NaiveDate::from_ymd_opt(event.year() + years_add, 12, 31)
        .ok_or_else(|| "invalid computed reclamation deadline".to_owned())?;
    let sursis_note = if req.request_sursis {
        Some(
            "Le sursis de paiement (LPF art. L. 277) doit être demandé expressément dans la réclamation ; des garanties peuvent être exigées au-delà de 4 500 €.",
        )
    } else {
        None
    };
    Ok(ReclamationResult {
        event_date: event.to_string(),
        deadline_date: deadline.to_string(),
        sursis_note,
        citation: StatutoryCitation {
            code: "LPF",
            article,
            valid_from: "2020-01-01",
            valid_to: None,
            source_note: "legifrance.gouv.fr (délai de réclamation contentieuse)",
        },
        warning: "Cas spéciaux (délai de reprise propre après rectification R.* 196-3, retenue à la source, etc.) à vérifier séparément.",
    })
}

#[derive(Clone, Debug, Deserialize)]
pub struct RectificationRequest {
    /// ISO date (`YYYY-MM-DD`) of receipt (*réception*) of the *proposition de rectification*.
    pub received_date: String,
    /// `contradictoire` (LPF art. L. 57, eligible for +30 day extension) or `office` (fixed 30 days).
    #[serde(default = "default_procedure")]
    pub procedure: String,
    /// Request the statutory 30-day prorogation (only valid for `contradictoire`).
    #[serde(default)]
    pub request_prorogation: bool,
}

fn default_procedure() -> String {
    "contradictoire".to_owned()
}

#[derive(Clone, Debug, Serialize)]
pub struct RectificationResult {
    pub received_date: String,
    pub procedure: String,
    pub base_deadline_date: String,
    pub extended_deadline_date: Option<String>,
    pub effective_deadline_date: String,
    pub total_days: i64,
    pub citation: StatutoryCitation,
    pub warning: &'static str,
}

pub fn calculate_rectification_deadline(
    req: &RectificationRequest,
) -> Result<RectificationResult, String> {
    let received =
        NaiveDate::parse_from_str(req.received_date.trim(), "%Y-%m-%d").map_err(|_| {
            format!(
                "invalid received_date {:?}; expected YYYY-MM-DD",
                req.received_date
            )
        })?;
    let proc_kind = req.procedure.trim().to_ascii_lowercase();
    let (article, allow_ext) = match proc_kind.as_str() {
        "contradictoire" => ("L. 57", true),
        "office" | "taxation_office" => ("L. 66 / L. 76", false),
        other => {
            return Err(format!(
                "unsupported procedure {other:?}; expected contradictoire or office"
            ));
        }
    };
    let base_deadline = received + Duration::days(30);
    let extended_deadline = if allow_ext && req.request_prorogation {
        Some(received + Duration::days(60))
    } else {
        None
    };
    let effective = extended_deadline.unwrap_or(base_deadline);
    let total_days = if extended_deadline.is_some() { 60 } else { 30 };
    Ok(RectificationResult {
        received_date: received.to_string(),
        procedure: proc_kind,
        base_deadline_date: base_deadline.to_string(),
        extended_deadline_date: extended_deadline.map(|d| d.to_string()),
        effective_deadline_date: effective.to_string(),
        total_days,
        citation: StatutoryCitation {
            code: "LPF",
            article,
            valid_from: "2020-01-01",
            valid_to: None,
            source_note: "legifrance.gouv.fr (observations sur proposition de rectification)",
        },
        warning: "Délai franc calculé en jours calendaires à compter de la réception. Si l'échéance tombe un samedi, dimanche ou jour férié, report au premier jour ouvrable suivant.",
    })
}

#[derive(Clone, Debug, Deserialize)]
pub struct PenaltiesRequest {
    /// Principal tax adjustment / unpaid tax base in EUR.
    pub principal_eur: f64,
    /// Number of full months of delay (CGI art. 1727).
    pub months_late: u32,
    /// Spontaneous good-faith regularization (50 % reduction on interest under CGI art. 1727 V).
    #[serde(default)]
    pub spontaneous_regularization: bool,
    /// Majoration kind: `none`, `retard_10` (1728), `non_depot_40` (1728), `occulte_80` (1728),
    /// `manquement_delibere_40` (1729), `manoeuvres_80` (1729).
    #[serde(default = "default_maj")]
    pub majoration_kind: String,
}

fn default_maj() -> String {
    "none".to_owned()
}

#[derive(Clone, Debug, Serialize)]
pub struct PenaltiesResult {
    pub principal_eur: f64,
    pub months_late: u32,
    pub monthly_interest_rate: f64,
    pub interest_eur: f64,
    pub majoration_rate: f64,
    pub majoration_eur: f64,
    pub total_due_eur: f64,
    pub interest_citation: StatutoryCitation,
    pub majoration_citation: Option<StatutoryCitation>,
}

pub fn calculate_penalties(req: &PenaltiesRequest) -> Result<PenaltiesResult, String> {
    let principal = require_non_negative("principal_eur", req.principal_eur)?;
    if req.months_late > 240 {
        return Err("months_late must be <= 240".to_owned());
    }
    let monthly_rate = if req.spontaneous_regularization {
        0.001 // 50% reduction of 0.20%/month per CGI art. 1727 V
    } else {
        0.002 // 0.20%/month per CGI art. 1727
    };
    let interest_eur = round2(principal * monthly_rate * (req.months_late as f64));
    let maj_key = req.majoration_kind.trim().to_ascii_lowercase();
    let (maj_rate, maj_article): (f64, Option<&'static str>) = match maj_key.as_str() {
        "none" | "" => (0.0, None),
        "retard_10" => (0.10, Some("1728 1-a")),
        "non_depot_40" => (0.40, Some("1728 1-b")),
        "occulte_80" => (0.80, Some("1728 1-c")),
        "manquement_delibere_40" => (0.40, Some("1729 a")),
        "manoeuvres_80" => (0.80, Some("1729 b/c")),
        other => {
            return Err(format!(
                "unsupported majoration_kind {other:?}; expected none, retard_10, non_depot_40, occulte_80, manquement_delibere_40, or manoeuvres_80"
            ));
        }
    };
    let majoration_eur = round2(principal * maj_rate);
    let total_due_eur = round2(principal + interest_eur + majoration_eur);
    Ok(PenaltiesResult {
        principal_eur: round2(principal),
        months_late: req.months_late,
        monthly_interest_rate: monthly_rate,
        interest_eur,
        majoration_rate: maj_rate,
        majoration_eur,
        total_due_eur,
        interest_citation: StatutoryCitation {
            code: "CGI",
            article: if req.spontaneous_regularization {
                "1727 V"
            } else {
                "1727"
            },
            valid_from: "2018-01-01",
            valid_to: None,
            source_note: "legifrance.gouv.fr / impots.gouv.fr (0,20 %/mois ; -50 % si régularisation spontanée)",
        },
        majoration_citation: maj_article.map(|article| StatutoryCitation {
            code: "CGI",
            article,
            valid_from: "2018-01-01",
            valid_to: None,
            source_note: "legifrance.gouv.fr (majorations pour retard ou insuffisance)",
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_reprise_and_reclamation_and_rectification() {
        let rep = calculate_reprise(&RepriseRequest {
            tax_type: "is".to_owned(),
            tax_year: 2024,
            activite_occulte: false,
            omission_declaration: false,
        })
        .unwrap();
        assert_eq!(rep.expires_on, "2027-12-31");

        let rep_occ = calculate_reprise(&RepriseRequest {
            tax_type: "ir".to_owned(),
            tax_year: 2024,
            activite_occulte: true,
            omission_declaration: false,
        })
        .unwrap();
        assert_eq!(rep_occ.expires_on, "2034-12-31");

        let rec = calculate_reclamation_deadline(&ReclamationRequest {
            event_date: "2025-04-10".to_owned(),
            request_sursis: true,
            local_tax: false,
        })
        .unwrap();
        assert_eq!(rec.deadline_date, "2027-12-31");
        assert!(rec.sursis_note.is_some());

        let rect = calculate_rectification_deadline(&RectificationRequest {
            received_date: "2026-03-01".to_owned(),
            procedure: "contradictoire".to_owned(),
            request_prorogation: true,
        })
        .unwrap();
        assert_eq!(rect.base_deadline_date, "2026-03-31");
        assert_eq!(rect.effective_deadline_date, "2026-04-30");
    }

    #[test]
    fn computes_penalties_with_spontaneous_reduction() {
        let p = calculate_penalties(&PenaltiesRequest {
            principal_eur: 10_000.0,
            months_late: 12,
            spontaneous_regularization: false,
            majoration_kind: "manquement_delibere_40".to_owned(),
        })
        .unwrap();
        assert_eq!(p.interest_eur, 240.0);
        assert_eq!(p.majoration_eur, 4_000.0);
        assert_eq!(p.total_due_eur, 14_240.0);

        let sp = calculate_penalties(&PenaltiesRequest {
            principal_eur: 10_000.0,
            months_late: 12,
            spontaneous_regularization: true,
            majoration_kind: "none".to_owned(),
        })
        .unwrap();
        assert_eq!(sp.interest_eur, 120.0);
    }
}
