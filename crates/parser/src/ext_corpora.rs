//! Parsers for supplementary official Open Licence 2.0 French tax corpora:
//! - `rep_min`: *Réponses ministérielles* (Assemblée nationale / Sénat, L. 80 A when JO-published)
//! - `convention_fiscale`: Bilateral tax treaties (*conventions fiscales*)
//! - `judilibre_cass`: Cour de cassation decisions (Judilibre JSON schema)
//!
//! Kept separate from the core `legi`/`bofip`/`jade` canonical tables so the
//! v4 corpus CHECK constraint and 302-check parity fingerprint stay untouched.

use std::fmt;
use std::str::FromStr;

use chrono::NaiveDate;
use frenchadmin_domain::Sha256Digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtCorpus {
    RepMin,
    ConventionFiscale,
    JudilibreCass,
}

impl ExtCorpus {
    pub const ALL: [ExtCorpus; 3] = [
        ExtCorpus::RepMin,
        ExtCorpus::ConventionFiscale,
        ExtCorpus::JudilibreCass,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::RepMin => "rep_min",
            Self::ConventionFiscale => "convention_fiscale",
            Self::JudilibreCass => "judilibre_cass",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::RepMin => "Réponses ministérielles (AN/Sénat)",
            Self::ConventionFiscale => "Conventions fiscales bilatérales",
            Self::JudilibreCass => "Cour de cassation (Judilibre)",
        }
    }

    pub fn license_id(self) -> &'static str {
        "etalab-2.0"
    }
}

impl fmt::Display for ExtCorpus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ExtCorpus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "rep_min" | "repmin" | "rm" => Ok(Self::RepMin),
            "convention_fiscale" | "convention" | "treaty" => Ok(Self::ConventionFiscale),
            "judilibre_cass" | "judilibre" | "cass" => Ok(Self::JudilibreCass),
            other => Err(format!(
                "unknown supplementary corpus {other:?}; expected rep_min, convention_fiscale, or judilibre_cass"
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtDocumentRecord {
    pub corpus: ExtCorpus,
    pub source_id: String,
    pub title: String,
    pub body_text: String,
    pub publication_date: Option<NaiveDate>,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
    pub canonical_uri: Option<String>,
    /// True only when statutory opposability criteria are explicitly documented
    /// (e.g., JO-published *réponse ministérielle* under LPF art. L. 80 A).
    pub opposable_l80a: bool,
    pub license_id: String,
    pub content_digest: String,
    pub metadata: Value,
}

#[derive(Debug, Error)]
pub enum ExtParseError {
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("missing required field `{0}`")]
    MissingField(&'static str),
    #[error("invalid ISO date in `{field}`: {value:?}")]
    InvalidDate { field: &'static str, value: String },
}

/// Parse one or many records from a JSON payload (single object, array, or
/// Judilibre paginated `{ "results": [...] }` envelope).
pub fn parse_ext_json(
    corpus: ExtCorpus,
    bytes: &[u8],
) -> Result<Vec<ExtDocumentRecord>, ExtParseError> {
    let val: Value = serde_json::from_slice(bytes)?;
    let items: Vec<&Value> = match &val {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(map) => {
            if let Some(Value::Array(results)) = map.get("results") {
                results.iter().collect()
            } else {
                vec![&val]
            }
        }
        _ => return Err(ExtParseError::MissingField("object_or_array")),
    };
    items
        .into_iter()
        .map(|item| match corpus {
            ExtCorpus::RepMin => parse_rep_min_item(item),
            ExtCorpus::ConventionFiscale => parse_convention_item(item),
            ExtCorpus::JudilibreCass => parse_judilibre_item(item),
        })
        .collect()
}

fn parse_rep_min_item(v: &Value) -> Result<ExtDocumentRecord, ExtParseError> {
    let id = req_str(v, &["question_id", "id", "uid"])?;
    let chamber = opt_str(v, &["chamber", "chambre"]).unwrap_or_else(|| "AN".to_owned());
    let title = opt_str(v, &["title", "titre", "rubrique"])
        .unwrap_or_else(|| format!("Réponse ministérielle {chamber} n° {id}"));
    let question = opt_str(v, &["question_text", "question"]).unwrap_or_default();
    let answer = opt_str(v, &["answer_text", "reponse", "answer"]).unwrap_or_default();
    if question.is_empty() && answer.is_empty() {
        return Err(ExtParseError::MissingField("question_text|answer_text"));
    }
    let body = if !question.is_empty() && !answer.is_empty() {
        format!("Question :\n{question}\n\nRéponse ministérielle :\n{answer}")
    } else if !answer.is_empty() {
        answer.clone()
    } else {
        question
    };
    let jo_date = opt_date(v, &["jo_publication_date", "date_jo"])?;
    let pub_date = jo_date.or(opt_date(v, &["publication_date"])?);
    let opposable = jo_date.is_some() && !answer.is_empty();
    let canonical_uri = opt_str(v, &["source_url", "url"]);
    let metadata = json!({
        "chamber": chamber,
        "legislature": v.get("legislature"),
        "author": v.get("author").or_else(|| v.get("auteur")),
        "ministry": v.get("ministry").or_else(|| v.get("ministere")),
        "jo_publication_date": jo_date.map(|d| d.to_string()),
        "opposable_note": if opposable {
            "Publiée au JO : potentiellement opposable sous LPF art. L. 80 A al. 2 si la situation du contribuable correspond strictement."
        } else {
            "Non publiée au JO (date JO absente) ou réponse manquante : opposabilité L. 80 A non confirmée."
        },
    });
    let digest = Sha256Digest::of_bytes(format!("rep_min:{id}:{body}").as_bytes()).to_hex();
    Ok(ExtDocumentRecord {
        corpus: ExtCorpus::RepMin,
        source_id: id,
        title,
        body_text: body,
        publication_date: pub_date,
        valid_from: jo_date,
        valid_to: None,
        canonical_uri,
        opposable_l80a: opposable,
        license_id: ExtCorpus::RepMin.license_id().to_owned(),
        content_digest: digest,
        metadata,
    })
}

fn parse_convention_item(v: &Value) -> Result<ExtDocumentRecord, ExtParseError> {
    let id = req_str(v, &["treaty_id", "id", "source_id"])?;
    let country_a = opt_str(v, &["country_a", "etat_a"]).unwrap_or_else(|| "FR".to_owned());
    let country_b = opt_str(v, &["country_b", "etat_b"]).unwrap_or_default();
    let title = opt_str(v, &["title", "titre"])
        .unwrap_or_else(|| format!("Convention fiscale {country_a}-{country_b} ({id})"));
    let body = req_str(v, &["body_text", "text", "texte"])?;
    let signed = opt_date(v, &["signed_date", "date_signature"])?;
    let effective = opt_date(
        v,
        &["effective_date", "valid_from", "date_entree_en_vigueur"],
    )?;
    let terminated = opt_date(v, &["terminated_date", "valid_to", "date_denonciation"])?;
    let metadata = json!({
        "country_a": country_a,
        "country_b": country_b,
        "oecd_article": v.get("oecd_article"),
        "signed_date": signed.map(|d| d.to_string()),
    });
    let digest =
        Sha256Digest::of_bytes(format!("convention_fiscale:{id}:{body}").as_bytes()).to_hex();
    Ok(ExtDocumentRecord {
        corpus: ExtCorpus::ConventionFiscale,
        source_id: id,
        title,
        body_text: body,
        publication_date: signed,
        valid_from: effective,
        valid_to: terminated,
        canonical_uri: opt_str(v, &["source_url", "url"]),
        opposable_l80a: false,
        license_id: ExtCorpus::ConventionFiscale.license_id().to_owned(),
        content_digest: digest,
        metadata,
    })
}

fn parse_judilibre_item(v: &Value) -> Result<ExtDocumentRecord, ExtParseError> {
    let id = req_str(v, &["id", "source_id"])?;
    let number = opt_str(v, &["number", "pourvoi"]).unwrap_or_else(|| id.clone());
    let chamber = opt_str(v, &["chamber", "chambre"]).unwrap_or_default();
    let title = opt_str(v, &["title", "titre"]).unwrap_or_else(|| {
        if chamber.is_empty() {
            format!("Cour de cassation, n° {number}")
        } else {
            format!("Cour de cassation, {chamber}, n° {number}")
        }
    });
    let body = req_str(v, &["text", "body_text", "texte"])?;
    let decision_date = opt_date(v, &["decision_date", "date_decision"])?;
    let ecli = opt_str(v, &["ecli"]);
    let canonical_uri = opt_str(v, &["source_url", "url"]).or_else(|| {
        ecli.as_ref()
            .map(|e| format!("https://www.courdecassation.fr/decision/{id}#{e}"))
    });
    let metadata = json!({
        "jurisdiction": "Cour de cassation",
        "chamber": chamber,
        "formation": v.get("formation"),
        "solution": v.get("solution"),
        "publication": v.get("publication"),
        "ecli": ecli,
        "number": number,
        "themes": v.get("themes"),
    });
    let digest = Sha256Digest::of_bytes(format!("judilibre_cass:{id}:{body}").as_bytes()).to_hex();
    Ok(ExtDocumentRecord {
        corpus: ExtCorpus::JudilibreCass,
        source_id: id,
        title,
        body_text: body,
        publication_date: decision_date,
        valid_from: None,
        valid_to: None,
        canonical_uri,
        opposable_l80a: false,
        license_id: ExtCorpus::JudilibreCass.license_id().to_owned(),
        content_digest: digest,
        metadata,
    })
}

fn req_str(v: &Value, keys: &[&'static str]) -> Result<String, ExtParseError> {
    opt_str(v, keys).ok_or(ExtParseError::MissingField(keys[0]))
}

fn opt_str(v: &Value, keys: &[&'static str]) -> Option<String> {
    for key in keys {
        if let Some(s) = v.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn opt_date(v: &Value, keys: &[&'static str]) -> Result<Option<NaiveDate>, ExtParseError> {
    for key in keys {
        if let Some(s) = v.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                continue;
            }
            let date_part = trimmed.get(..10).unwrap_or(trimmed);
            let parsed = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").map_err(|_| {
                ExtParseError::InvalidDate {
                    field: key,
                    value: trimmed.to_owned(),
                }
            })?;
            return Ok(Some(parsed));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rep_min_and_marks_jo_published_opposable() {
        let json = r#"[{
            "question_id": "AN-16-12345",
            "chamber": "AN",
            "title": "RM - Holding animatrice et pacte Dutreil",
            "question_text": "Quelle est la portée de l'article 787 B ?",
            "answer_text": "La société doit exercer une activité principale opérationnelle.",
            "jo_publication_date": "2025-04-08",
            "ministry": "Économie et finances"
        }]"#
        .as_bytes();
        let docs = parse_ext_json(ExtCorpus::RepMin, json).unwrap();
        assert_eq!(docs.len(), 1);
        assert!(docs[0].opposable_l80a);
        assert_eq!(
            docs[0].publication_date,
            Some(NaiveDate::from_ymd_opt(2025, 4, 8).unwrap())
        );

        let non_jo = r#"[{
            "question_id": "AN-16-54321",
            "question_text": "Question sans JO ?",
            "answer_text": "Réponse interne non publiée au JO.",
            "publication_date": "2025-04-08"
        }]"#
        .as_bytes();
        let non_jo_docs = parse_ext_json(ExtCorpus::RepMin, non_jo).unwrap();
        assert!(!non_jo_docs[0].opposable_l80a);
        assert_eq!(non_jo_docs[0].valid_from, None);
    }

    #[test]
    fn parses_convention_and_judilibre_envelopes() {
        let conv = r#"{
            "treaty_id": "FR-DE-ART-10",
            "country_a": "FR",
            "country_b": "DE",
            "oecd_article": "10",
            "signed_date": "1959-07-21",
            "effective_date": "1961-11-04",
            "body_text": "Les dividendes payés par une société résidente..."
        }"#
        .as_bytes();
        let cdocs = parse_ext_json(ExtCorpus::ConventionFiscale, conv).unwrap();
        assert_eq!(cdocs.len(), 1);
        assert_eq!(cdocs[0].source_id, "FR-DE-ART-10");
        assert!(!cdocs[0].opposable_l80a);

        let judi = r#"{
            "results": [{
                "id": "cass-com-24-12345",
                "chamber": "com",
                "number": "23-10.123",
                "decision_date": "2024-06-12",
                "solution": "cassation",
                "publication": "B",
                "ecli": "ECLI:FR:CCASS:2024:CO00123",
                "text": "Vu l'article L. 64 du livre des procédures fiscales..."
            }]
        }"#
        .as_bytes();
        let jdocs = parse_ext_json(ExtCorpus::JudilibreCass, judi).unwrap();
        assert_eq!(jdocs.len(), 1);
        assert_eq!(jdocs[0].metadata["solution"], "cassation");
        assert_eq!(jdocs[0].valid_from, None);
    }
}
