//! Versioned, CGI-cited French tax calculators and *échéancier fiscal* for
//! entrepreneurs and tax practitioners.
//!
//! Every rate and threshold carries its explicit statutory reference and
//! validity window (`valid_from` / `valid_to`). No timeless magic numbers.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StatutoryCitation {
    pub code: &'static str,
    pub article: &'static str,
    pub valid_from: &'static str,
    pub valid_to: Option<&'static str>,
    pub source_note: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BracketBreakdown {
    pub from_eur: f64,
    pub to_eur: Option<f64>,
    pub rate: f64,
    pub taxable_in_bracket_eur: f64,
    pub tax_eur: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IrRequest {
    pub net_taxable_income_eur: f64,
    pub parts: f64,
    #[serde(default = "default_year_2026")]
    pub tax_year: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IrResult {
    pub tax_year: u32,
    pub parts: f64,
    pub quotient_eur: f64,
    pub total_tax_eur: f64,
    pub effective_rate: f64,
    pub marginal_rate: f64,
    pub brackets: Vec<BracketBreakdown>,
    pub citation: StatutoryCitation,
    pub warning: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IsRequest {
    pub fiscal_profit_eur: f64,
    pub turnover_ht_eur: f64,
    pub owned_75pct_by_individuals: bool,
    pub capital_fully_paid: bool,
    #[serde(default = "default_year_2026")]
    pub tax_year: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IsResult {
    pub eligible_pme_reduced_rate: bool,
    pub tax_at_15_eur: f64,
    pub tax_at_25_eur: f64,
    pub total_is_eur: f64,
    pub effective_rate: f64,
    pub ineligibility_reasons: Vec<&'static str>,
    pub citation: StatutoryCitation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    VenteMarchandises,
    ServicesBic,
    LiberaleBnc,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TvaFranchiseRequest {
    pub activity: ActivityKind,
    pub turnover_n_minus_1_eur: f64,
    pub turnover_n_eur: f64,
    #[serde(default = "default_year_2026")]
    pub tax_year: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TvaFranchiseResult {
    pub activity: ActivityKind,
    pub base_threshold_eur: f64,
    pub enhanced_threshold_eur: f64,
    pub status: &'static str,
    pub explanation: String,
    pub citation: StatutoryCitation,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MicroRequest {
    pub activity: ActivityKind,
    pub annual_turnover_eur: f64,
    #[serde(default = "default_year_2026")]
    pub tax_year: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MicroResult {
    pub activity: ActivityKind,
    pub eligible_micro: bool,
    pub threshold_eur: f64,
    pub abatement_rate: f64,
    pub abatement_eur: f64,
    pub taxable_profit_eur: f64,
    pub citation: StatutoryCitation,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PfuVsBaremeRequest {
    pub gross_dividend_eur: f64,
    /// Marginal income tax rate if electing the progressive scale (`0.0`, `0.11`, `0.30`, `0.41`, `0.45`).
    pub marginal_ir_rate: f64,
    #[serde(default = "default_year_2026")]
    pub tax_year: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PfuVsBaremeResult {
    pub tax_year: u32,
    pub pfu_ir_rate: f64,
    pub social_contrib_rate: f64,
    pub pfu_total_rate: f64,
    pub pfu_tax_eur: f64,
    pub bareme_taxable_after_40pct_eur: f64,
    pub bareme_ir_eur: f64,
    pub bareme_social_eur: f64,
    pub bareme_total_eur: f64,
    pub recommended: &'static str,
    pub saving_eur: f64,
    pub citation: StatutoryCitation,
    pub note: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TaxDeadline {
    pub id: &'static str,
    pub regime: &'static str,
    pub obligation: &'static str,
    pub form: &'static str,
    pub deadline_rule: &'static str,
    pub cgi_ref: &'static str,
}

fn default_year_2026() -> u32 {
    2026
}

fn require_non_negative(name: &str, v: f64) -> Result<f64, String> {
    if !v.is_finite() || v < 0.0 {
        return Err(format!("{name} must be a finite number >= 0"));
    }
    Ok(v)
}

/// Progressive income tax scale (barème IR 2026 sur revenus 2025, CGI art. 197).
pub fn calculate_ir(req: &IrRequest) -> Result<IrResult, String> {
    if req.parts < 1.0 || !req.parts.is_finite() {
        return Err("parts must be a finite number >= 1.0".to_owned());
    }
    let income = require_non_negative("net_taxable_income_eur", req.net_taxable_income_eur)?;
    let (brackets_def, valid_from, note) = match req.tax_year {
        2026 => (
            [
                (0.0, Some(11_600.0), 0.0),
                (11_600.0, Some(29_579.0), 0.11),
                (29_579.0, Some(84_577.0), 0.30),
                (84_577.0, Some(181_917.0), 0.41),
                (181_917.0, None, 0.45),
            ],
            "2026-01-01",
            "Barème IR 2026 sur revenus 2025 (economie.gouv.fr / service-public.gouv.fr)",
        ),
        other => {
            return Err(format!(
                "unsupported IR tax_year {other}; currently verified: [2026 (revenus 2025)]"
            ));
        }
    };

    let quotient = income / req.parts;
    let mut tax_one_part = 0.0;
    let mut marginal_rate = 0.0;
    let mut brackets = Vec::with_capacity(brackets_def.len());
    for (lo, hi_opt, rate) in brackets_def {
        let taxable = if quotient <= lo {
            0.0
        } else {
            let cap = hi_opt.unwrap_or(quotient);
            (quotient.min(cap) - lo).max(0.0)
        };
        if taxable > 0.0 {
            marginal_rate = rate;
        }
        let tax = taxable * rate;
        tax_one_part += tax;
        brackets.push(BracketBreakdown {
            from_eur: lo,
            to_eur: hi_opt,
            rate,
            taxable_in_bracket_eur: round2(taxable),
            tax_eur: round2(tax),
        });
    }
    let total_tax = round2(tax_one_part * req.parts);
    let effective_rate = if income > 0.0 {
        round4(total_tax / income)
    } else {
        0.0
    };
    Ok(IrResult {
        tax_year: req.tax_year,
        parts: req.parts,
        quotient_eur: round2(quotient),
        total_tax_eur: total_tax,
        effective_rate,
        marginal_rate,
        brackets,
        citation: StatutoryCitation {
            code: "CGI",
            article: "197",
            valid_from,
            valid_to: None,
            source_note: note,
        },
        warning: "Estimation indicative hors plafonnement du quotient familial, décote et CEHR.",
    })
}

/// Corporate income tax (IS) for SMEs — CGI art. 219 I-b (15% up to 42 500 €, 25% above).
pub fn calculate_is(req: &IsRequest) -> Result<IsResult, String> {
    if !(2023..=2026).contains(&req.tax_year) {
        return Err(format!(
            "unsupported IS tax_year {}; verified years: [2023..=2026]",
            req.tax_year
        ));
    }
    let profit = require_non_negative("fiscal_profit_eur", req.fiscal_profit_eur)?;
    let turnover = require_non_negative("turnover_ht_eur", req.turnover_ht_eur)?;
    let mut reasons = Vec::new();
    if turnover >= 10_000_000.0 {
        reasons.push("Chiffre d'affaires HT >= 10 000 000 €");
    }
    if !req.owned_75pct_by_individuals {
        reasons.push("Capital non détenu à >= 75 % par des personnes physiques");
    }
    if !req.capital_fully_paid {
        reasons.push("Capital non entièrement libéré");
    }
    let eligible = reasons.is_empty();
    let (base15, base25) = if eligible {
        (profit.min(42_500.0), (profit - 42_500.0).max(0.0))
    } else {
        (0.0, profit)
    };
    let tax15 = round2(base15 * 0.15);
    let tax25 = round2(base25 * 0.25);
    let total = round2(tax15 + tax25);
    Ok(IsResult {
        eligible_pme_reduced_rate: eligible,
        tax_at_15_eur: tax15,
        tax_at_25_eur: tax25,
        total_is_eur: total,
        effective_rate: if profit > 0.0 {
            round4(total / profit)
        } else {
            0.0
        },
        ineligibility_reasons: reasons,
        citation: StatutoryCitation {
            code: "CGI",
            article: "219 I-b",
            valid_from: "2023-01-01",
            valid_to: None,
            source_note: "Taux réduit PME 15 % jusqu'à 42 500 € par période de 12 mois ; taux normal 25 % au-delà.",
        },
    })
}

/// VAT small-business exemption (*franchise en base de TVA*) — CGI art. 293 B.
pub fn check_tva_franchise(req: &TvaFranchiseRequest) -> Result<TvaFranchiseResult, String> {
    if !(2025..=2026).contains(&req.tax_year) {
        return Err(format!(
            "unsupported TVA franchise tax_year {}; verified years: [2025, 2026]",
            req.tax_year
        ));
    }
    let ca_n1 = require_non_negative("turnover_n_minus_1_eur", req.turnover_n_minus_1_eur)?;
    let ca_n = require_non_negative("turnover_n_eur", req.turnover_n_eur)?;
    let (base, enhanced) = match req.activity {
        ActivityKind::VenteMarchandises => (85_000.0, 93_500.0),
        ActivityKind::ServicesBic | ActivityKind::LiberaleBnc => (37_500.0, 41_250.0),
    };
    let (status, explanation) = if ca_n > enhanced {
        (
            "assujetti_immediat",
            format!(
                "CA N ({ca_n:.0} €) > seuil majoré ({enhanced:.0} €) : perte immédiate de la franchise dès le dépassement."
            ),
        )
    } else if ca_n1 > base {
        (
            "assujetti_1er_janvier",
            format!(
                "CA N-1 ({ca_n1:.0} €) > seuil de base ({base:.0} €) : assujettissement à la TVA au 1er janvier de l'année N."
            ),
        )
    } else if ca_n > base {
        (
            "zone_tolerance",
            format!(
                "CA N ({ca_n:.0} €) entre {base:.0} € et {enhanced:.0} € : franchise maintenue en N, sortie prévue au 1er janvier N+1."
            ),
        )
    } else {
        (
            "franchise_applicable",
            format!(
                "CA N-1 ({ca_n1:.0} €) et CA N ({ca_n:.0} €) sous le seuil de base ({base:.0} €) : franchise en base applicable."
            ),
        )
    };
    Ok(TvaFranchiseResult {
        activity: req.activity,
        base_threshold_eur: base,
        enhanced_threshold_eur: enhanced,
        status,
        explanation,
        citation: StatutoryCitation {
            code: "CGI",
            article: "293 B",
            valid_from: "2025-01-01",
            valid_to: None,
            source_note: "Seuils franchise en base TVA (service-public.gouv.fr, 2025/2026).",
        },
    })
}

/// Micro-BIC / Micro-BNC thresholds and standard expense allowances — CGI art. 50-0 / 102 ter.
pub fn calculate_micro(req: &MicroRequest) -> Result<MicroResult, String> {
    if req.tax_year != 2026 {
        return Err(format!(
            "unsupported micro tax_year {}; verified year: [2026]",
            req.tax_year
        ));
    }
    let ca = require_non_negative("annual_turnover_eur", req.annual_turnover_eur)?;
    let (threshold, abatement, article) = match req.activity {
        ActivityKind::VenteMarchandises => (203_100.0, 0.71, "50-0"),
        ActivityKind::ServicesBic => (83_600.0, 0.50, "50-0"),
        ActivityKind::LiberaleBnc => (83_600.0, 0.34, "102 ter"),
    };
    let eligible = ca <= threshold;
    let abatement_eur = round2(ca * abatement);
    let taxable = round2((ca - abatement_eur).max(0.0));
    Ok(MicroResult {
        activity: req.activity,
        eligible_micro: eligible,
        threshold_eur: threshold,
        abatement_rate: abatement,
        abatement_eur,
        taxable_profit_eur: taxable,
        citation: StatutoryCitation {
            code: "CGI",
            article,
            valid_from: "2026-01-01",
            valid_to: None,
            source_note: "Plafonds et abattements micro-BIC / micro-BNC 2026 (impots.gouv.fr).",
        },
    })
}

/// Compare PFU (flat tax) vs progressive scale (*barème* with 40% dividend abatement).
pub fn compare_pfu_vs_bareme(req: &PfuVsBaremeRequest) -> Result<PfuVsBaremeResult, String> {
    let div = require_non_negative("gross_dividend_eur", req.gross_dividend_eur)?;
    if !req.marginal_ir_rate.is_finite() || !(0.0..=0.45).contains(&req.marginal_ir_rate) {
        return Err("marginal_ir_rate must be a finite rate between 0.0 and 0.45".to_owned());
    }
    let (social_rate, valid_from, valid_to, note) = match req.tax_year {
        2025 => (
            0.172,
            "2018-01-01",
            Some("2025-12-31"),
            "PFU 2025 : 12,8 % IR + 17,2 % prélèvements sociaux = 30,0 %.",
        ),
        2026 => (
            0.186,
            "2026-01-01",
            None,
            "PFU 2026 (dividendes/valeurs mobilières) : 12,8 % IR + 18,6 % prélèvements sociaux = 31,4 % (economie.gouv.fr).",
        ),
        other => {
            return Err(format!(
                "unsupported PFU tax_year {other}; verified years: [2025, 2026]"
            ));
        }
    };
    let pfu_ir_rate = 0.128;
    let pfu_total_rate = round4(pfu_ir_rate + social_rate);
    let pfu_tax = round2(div * pfu_total_rate);

    let bareme_taxable = round2(div * 0.60);
    let bareme_ir = round2(bareme_taxable * req.marginal_ir_rate);
    let bareme_social = round2(div * social_rate);
    let bareme_total = round2(bareme_ir + bareme_social);

    let (recommended, saving) = if bareme_total < pfu_tax {
        ("bareme", round2(pfu_tax - bareme_total))
    } else if pfu_tax < bareme_total {
        ("pfu", round2(bareme_total - pfu_tax))
    } else {
        ("equivalent", 0.0)
    };

    Ok(PfuVsBaremeResult {
        tax_year: req.tax_year,
        pfu_ir_rate,
        social_contrib_rate: social_rate,
        pfu_total_rate,
        pfu_tax_eur: pfu_tax,
        bareme_taxable_after_40pct_eur: bareme_taxable,
        bareme_ir_eur: bareme_ir,
        bareme_social_eur: bareme_social,
        bareme_total_eur: bareme_total,
        recommended,
        saving_eur: saving,
        citation: StatutoryCitation {
            code: "CGI",
            article: "200 A / 158, 3-2°",
            valid_from,
            valid_to,
            source_note: note,
        },
        note: "Hors CSG déductible (6,8 %) et contribution exceptionnelle sur les hauts revenus (CEHR).",
    })
}

/// Core recurring French business tax calendar (*échéancier fiscal*).
pub fn tax_calendar(regime_filter: Option<&str>) -> Vec<TaxDeadline> {
    let all = vec![
        TaxDeadline {
            id: "is-acomptes",
            regime: "IS",
            obligation: "Acomptes d'impôt sur les sociétés (si IS N-1 > 3 000 €)",
            form: "2571-SD",
            deadline_rule: "15 mars, 15 juin, 15 septembre, 15 décembre",
            cgi_ref: "CGI art. 1668",
        },
        TaxDeadline {
            id: "is-liasse",
            regime: "IS",
            obligation: "Liasse fiscale IS (clôture au 31/12)",
            form: "2065-SD",
            deadline_rule: "2e jour ouvré suivant le 1er mai (+ 15 jours EDI)",
            cgi_ref: "CGI art. 223",
        },
        TaxDeadline {
            id: "is-solde",
            regime: "IS",
            obligation: "Relevé de solde d'IS (clôture au 31/12)",
            form: "2572-SD",
            deadline_rule: "15 mai de l'année N+1 (ou 15 du 4e mois après clôture)",
            cgi_ref: "CGI art. 1668",
        },
        TaxDeadline {
            id: "tva-reel-normal",
            regime: "TVA",
            obligation: "Déclaration TVA régime réel normal (mensuelle ou trimestrielle)",
            form: "CA3 (3310-CA3-SD)",
            deadline_rule: "Entre le 15 et le 24 du mois suivant",
            cgi_ref: "CGI art. 287",
        },
        TaxDeadline {
            id: "tva-rsi",
            regime: "TVA",
            obligation: "Déclaration annuelle TVA régime simplifié",
            form: "CA12 (3517-S-SD)",
            deadline_rule: "2e jour ouvré suivant le 1er mai",
            cgi_ref: "CGI art. 287",
        },
        TaxDeadline {
            id: "ir-bic-bnc",
            regime: "IR",
            obligation: "Déclaration de résultats BIC / BNC",
            form: "2031-SD / 2035-SD",
            deadline_rule: "2e jour ouvré suivant le 1er mai (+ 15 jours EDI)",
            cgi_ref: "CGI art. 172 / 97",
        },
        TaxDeadline {
            id: "ir-2042",
            regime: "IR",
            obligation: "Déclaration d'ensemble des revenus du foyer",
            form: "2042 / 2042-C-PRO",
            deadline_rule: "Mai–juin selon le département (calendrier annuel impots.gouv.fr)",
            cgi_ref: "CGI art. 170",
        },
        TaxDeadline {
            id: "cfe-solde",
            regime: "CFE",
            obligation: "Solde de cotisation foncière des entreprises (acompte au 15/06 si > 3 000 €)",
            form: "Avis CFE dématérialisé",
            deadline_rule: "15 décembre",
            cgi_ref: "CGI art. 1679 quinquies",
        },
        TaxDeadline {
            id: "cvae-solde",
            regime: "CVAE",
            obligation: "Déclaration de valeur ajoutée et liquidation CVAE",
            form: "1330-CVAE / 1329-DEF",
            deadline_rule: "2e jour ouvré suivant le 1er mai (acomptes 15/06 et 15/09 si > 1 500 €)",
            cgi_ref: "CGI art. 1586 ter",
        },
    ];
    match regime_filter {
        Some(r) if !r.trim().is_empty() => all
            .into_iter()
            .filter(|d| d.regime.eq_ignore_ascii_case(r.trim()))
            .collect(),
        _ => all,
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ir_2026_scale_computes_expected_brackets() {
        let r = calculate_ir(&IrRequest {
            net_taxable_income_eur: 40_000.0,
            parts: 1.0,
            tax_year: 2026,
        })
        .unwrap();
        // (29579 - 11600)*0.11 + (40000 - 29579)*0.30 = 1977.69 + 3126.30 = 5103.99
        assert!((r.total_tax_eur - 5103.99).abs() < 0.02);
        assert_eq!(r.marginal_rate, 0.30);
    }

    #[test]
    fn is_pme_applies_15_then_25_when_eligible() {
        let r = calculate_is(&IsRequest {
            fiscal_profit_eur: 100_000.0,
            turnover_ht_eur: 500_000.0,
            owned_75pct_by_individuals: true,
            capital_fully_paid: true,
            tax_year: 2026,
        })
        .unwrap();
        assert!(r.eligible_pme_reduced_rate);
        assert_eq!(r.tax_at_15_eur, 6_375.0);
        assert_eq!(r.tax_at_25_eur, 14_375.0);
        assert_eq!(r.total_is_eur, 20_750.0);
    }

    #[test]
    fn pfu_2026_uses_31_4_percent_and_2025_uses_30_percent() {
        let r25 = compare_pfu_vs_bareme(&PfuVsBaremeRequest {
            gross_dividend_eur: 10_000.0,
            marginal_ir_rate: 0.30,
            tax_year: 2025,
        })
        .unwrap();
        let r26 = compare_pfu_vs_bareme(&PfuVsBaremeRequest {
            gross_dividend_eur: 10_000.0,
            marginal_ir_rate: 0.30,
            tax_year: 2026,
        })
        .unwrap();
        assert_eq!(r25.pfu_tax_eur, 3_000.0);
        assert_eq!(r26.pfu_tax_eur, 3_140.0);
        assert_eq!(r26.recommended, "pfu");

        let low = compare_pfu_vs_bareme(&PfuVsBaremeRequest {
            gross_dividend_eur: 10_000.0,
            marginal_ir_rate: 0.11,
            tax_year: 2026,
        })
        .unwrap();
        assert_eq!(low.recommended, "bareme");
    }

    #[test]
    fn tva_and_micro_thresholds_match_statutory_rules() {
        let tva = check_tva_franchise(&TvaFranchiseRequest {
            activity: ActivityKind::ServicesBic,
            turnover_n_minus_1_eur: 35_000.0,
            turnover_n_eur: 39_000.0,
            tax_year: 2026,
        })
        .unwrap();
        assert_eq!(tva.status, "zone_tolerance");

        let micro = calculate_micro(&MicroRequest {
            activity: ActivityKind::LiberaleBnc,
            annual_turnover_eur: 50_000.0,
            tax_year: 2026,
        })
        .unwrap();
        assert!(micro.eligible_micro);
        assert_eq!(micro.abatement_rate, 0.34);
        assert_eq!(micro.taxable_profit_eur, 33_000.0);
    }

    #[test]
    fn rejects_nan_negatives_and_unsupported_years() {
        assert!(
            calculate_ir(&IrRequest {
                net_taxable_income_eur: f64::NAN,
                parts: 1.0,
                tax_year: 2026,
            })
            .is_err()
        );
        assert!(
            calculate_is(&IsRequest {
                fiscal_profit_eur: 10_000.0,
                turnover_ht_eur: f64::NAN,
                owned_75pct_by_individuals: true,
                capital_fully_paid: true,
                tax_year: 2026,
            })
            .is_err()
        );
        assert!(
            calculate_is(&IsRequest {
                fiscal_profit_eur: 10_000.0,
                turnover_ht_eur: 100_000.0,
                owned_75pct_by_individuals: true,
                capital_fully_paid: true,
                tax_year: 2020,
            })
            .is_err()
        );
        assert!(
            check_tva_franchise(&TvaFranchiseRequest {
                activity: ActivityKind::ServicesBic,
                turnover_n_minus_1_eur: -1.0,
                turnover_n_eur: 10_000.0,
                tax_year: 2026,
            })
            .is_err()
        );
        assert!(
            compare_pfu_vs_bareme(&PfuVsBaremeRequest {
                gross_dividend_eur: 10_000.0,
                marginal_ir_rate: 0.90,
                tax_year: 2026,
            })
            .is_err()
        );
        assert!(
            calculate_micro(&MicroRequest {
                activity: ActivityKind::LiberaleBnc,
                annual_turnover_eur: 10_000.0,
                tax_year: 2025,
            })
            .is_err()
        );
    }
}
