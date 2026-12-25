//! Authority-aware ranking profiles preserving source role, court/formation,
//! publication status, and BOFiP conditional opposability (`05-retrieval.md`).
//! Never labels all BOFiP doctrine as unconditionally "binding".

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceRole {
    PrimaryLegislation,
    OfficialDoctrineConditional,
    AdministrativeJurisprudence,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuthorityProfile {
    pub role: SourceRole,
    pub role_label: String,
    pub jurisdiction: Option<String>,
    pub formation: Option<String>,
    pub publication_selection: Option<String>,
    pub formal_status: String,
    /// Explicitly false for BOFiP unless statutory L.80 A conditions are verified.
    pub unconditionally_binding: bool,
    pub opposability_note: Option<String>,
    pub ranking_weight: f64,
}

pub fn legi_authority_profile(status: &str) -> AuthorityProfile {
    AuthorityProfile {
        role: SourceRole::PrimaryLegislation,
        role_label: "législation primaire".to_owned(),
        jurisdiction: None,
        formation: None,
        publication_selection: None,
        formal_status: status.to_owned(),
        unconditionally_binding: false,
        opposability_note: None,
        ranking_weight: 1.0,
    }
}

pub fn bofip_authority_profile(publication_date: Option<&str>) -> AuthorityProfile {
    AuthorityProfile {
        role: SourceRole::OfficialDoctrineConditional,
        role_label: "doctrine administrative officielle (opposabilité conditionnelle)".to_owned(),
        jurisdiction: None,
        formation: None,
        publication_selection: publication_date.map(str::to_owned),
        formal_status: "PUBLIÉ".to_owned(),
        unconditionally_binding: false,
        opposability_note: Some(
            "Opposabilité conditionnelle selon l'art. L. 80 A du LPF (vérifier date, version et conditions formelles)."
                .to_owned(),
        ),
        ranking_weight: 0.85,
    }
}

pub fn jade_authority_profile(
    jurisdiction: Option<&str>,
    formation: Option<&str>,
    publication: Option<&str>,
) -> AuthorityProfile {
    let is_ce = jurisdiction.is_some_and(|j| {
        j.to_ascii_lowercase().contains("conseil d'etat")
            || j.to_ascii_lowercase().contains("conseil d’etat")
    });
    let is_pub = publication
        .is_some_and(|p| p.eq_ignore_ascii_case("publie") || p.eq_ignore_ascii_case("publié"));
    let weight = match (is_ce, is_pub) {
        (true, true) => 0.90,
        (true, false) => 0.78,
        (false, true) => 0.74,
        (false, false) => 0.65,
    };
    AuthorityProfile {
        role: SourceRole::AdministrativeJurisprudence,
        role_label: "jurisprudence administrative".to_owned(),
        jurisdiction: jurisdiction.map(str::to_owned),
        formation: formation.map(str::to_owned),
        publication_selection: publication.map(str::to_owned),
        formal_status: publication.unwrap_or("INEDIT").to_owned(),
        unconditionally_binding: false,
        opposability_note: None,
        ranking_weight: weight,
    }
}
