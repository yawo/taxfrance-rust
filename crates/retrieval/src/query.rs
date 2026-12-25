//! French tax-law query normalization and whole-word acronym expansion.
//! Keeps the original query untouched for exact-text and sparse signals.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedQuery {
    pub original: String,
    pub expanded: String,
    pub expansions_applied: Vec<String>,
    pub detected_article_ids: Vec<String>,
}

const TAX_ACRONYMS: &[(&str, &str)] = &[
    ("CGI", "code général des impôts"),
    ("LPF", "livre des procédures fiscales"),
    ("CIBS", "code des impositions sur les biens et services"),
    ("IR", "impôt sur le revenu"),
    ("IS", "impôt sur les sociétés"),
    ("TVA", "taxe sur la valeur ajoutée"),
    ("IFI", "impôt sur la fortune immobilière"),
    ("TFPB", "taxe foncière sur les propriétés bâties"),
    ("TFNB", "taxe foncière sur les propriétés non bâties"),
    ("CFE", "cotisation foncière des entreprises"),
    ("CVAE", "cotisation sur la valeur ajoutée des entreprises"),
    ("CET", "contribution économique territoriale"),
    ("BIC", "bénéfices industriels et commerciaux"),
    ("BNC", "bénéfices non commerciaux"),
    ("BA", "bénéfices agricoles"),
    ("PFU", "prélèvement forfaitaire unique"),
    ("CSG", "contribution sociale généralisée"),
    ("CRDS", "contribution au remboursement de la dette sociale"),
    ("CIR", "crédit d'impôt recherche"),
    ("BOFIP", "bulletin officiel des finances publiques"),
];

pub fn normalize_query(raw: &str) -> NormalizedQuery {
    let original = raw.trim().to_owned();
    let (expanded, expansions_applied) = expand_french_tax_query(&original);
    let detected_article_ids = detect_article_tokens(&original);
    NormalizedQuery {
        original,
        expanded,
        expansions_applied,
        detected_article_ids,
    }
}

/// Whole-word acronym expansion matching the Python query-expansion behavior
/// while never dropping the original acronym.
pub fn expand_french_tax_query(query: &str) -> (String, Vec<String>) {
    let mut additions = Vec::new();
    let mut applied = Vec::new();
    for word in query.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        let upper = word.to_ascii_uppercase();
        if let Some((_, full)) = TAX_ACRONYMS.iter().find(|(acr, _)| *acr == upper) {
            let entry = format!("{upper} -> {full}");
            if !applied.contains(&entry) {
                applied.push(entry);
                additions.push((*full).to_owned());
            }
        }
    }
    if additions.is_empty() {
        (query.to_owned(), applied)
    } else {
        (format!("{query} {}", additions.join(" ")), applied)
    }
}

fn detect_article_tokens(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let tokens: Vec<&str> = query.split_whitespace().collect();
    for (i, tok) in tokens.iter().enumerate() {
        let lower = tok.to_ascii_lowercase();
        if matches!(lower.as_str(), "art." | "art" | "article" | "articles")
            && let Some(next) = tokens.get(i + 1)
        {
            out.push((*next).trim_end_matches([',', ';', '.']).to_owned());
        }
    }
    out
}
