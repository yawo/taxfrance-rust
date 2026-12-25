//! Transparent, versioned French tax concept & acronym synonym dictionary.
//!
//! Bridges everyday entrepreneur vocabulary to statutory CGI/LPF terminology without any ML model.
//! Expanded terms are returned explicitly so `/api/v1/search/debug` shows every addition.

use serde::{Deserialize, Serialize};

pub const DICTIONARY_VERSION: &str = "2026.1";

struct ConceptRule {
    concept: &'static str,
    triggers: &'static [&'static str],
    expansions: &'static [&'static str],
}

const CONCEPTS: &[ConceptRule] = &[
    ConceptRule {
        concept: "pfu_flat_tax",
        triggers: &["flat tax", "pfu", "prelevement forfaitaire unique"],
        expansions: &["PFU", "200 A", "prélèvement forfaitaire unique"],
    },
    ConceptRule {
        concept: "micro_entrepreneur",
        triggers: &[
            "auto-entrepreneur",
            "autoentrepreneur",
            "micro-entreprise",
            "micro entrepreneur",
        ],
        expansions: &["micro-BIC", "micro-BNC", "50-0", "102 ter"],
    },
    ConceptRule {
        concept: "apport_cession",
        triggers: &["apport-cession", "apport cession", "holding de cession"],
        expansions: &["150-0 B ter", "report d'imposition"],
    },
    ConceptRule {
        concept: "pacte_dutreil",
        triggers: &["dutreil", "pacte dutreil"],
        expansions: &["787 B", "exonération partielle", "engagement collectif"],
    },
    ConceptRule {
        concept: "bspce",
        triggers: &["bspce"],
        expansions: &[
            "163 bis G",
            "bons de souscription de parts de créateur d'entreprise",
        ],
    },
    ConceptRule {
        concept: "lmnp",
        triggers: &[
            "lmnp",
            "loueur en meuble non professionnel",
            "location meublee non professionnelle",
        ],
        expansions: &["LMNP", "location meublée", "BIC"],
    },
    ConceptRule {
        concept: "sci_is",
        triggers: &["sci a l'is", "sci is"],
        expansions: &["206", "impôt sur les sociétés", "société civile"],
    },
    ConceptRule {
        concept: "ifi",
        triggers: &["ifi", "fortune immobiliere"],
        expansions: &["impôt sur la fortune immobilière", "964"],
    },
    ConceptRule {
        concept: "tva_intracom",
        triggers: &["tva intracom", "tva intracommunautaire"],
        expansions: &[
            "acquisition intracommunautaire",
            "livraison intracommunautaire",
            "256 bis",
        ],
    },
    ConceptRule {
        concept: "cehr",
        triggers: &["cehr", "hauts revenus"],
        expansions: &[
            "223 sexies",
            "contribution exceptionnelle sur les hauts revenus",
        ],
    },
    ConceptRule {
        concept: "franchise_tva",
        triggers: &["franchise tva", "franchise en base"],
        expansions: &["293 B", "franchise en base de TVA"],
    },
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpandedQuery {
    pub original: String,
    pub expanded: String,
    pub added_terms: Vec<String>,
    pub matched_concepts: Vec<String>,
    pub dictionary_version: String,
}

fn fold_ascii_lower(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'à' | 'â' | 'ä' | 'À' | 'Â' | 'Ä' => 'a',
            'î' | 'ï' | 'Î' | 'Ï' => 'i',
            'ô' | 'ö' | 'Ô' | 'Ö' => 'o',
            'ù' | 'û' | 'ü' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

fn contains_phrase(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let before_ok = abs == 0
            || !haystack[..abs]
                .chars()
                .next_back()
                .map(|c| c.is_alphanumeric())
                .unwrap_or(false);
        let after_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .map(|c| c.is_alphanumeric())
                .unwrap_or(false);
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle.len().max(1);
    }
    false
}

/// Expand everyday French tax terminology in `raw` into statutory search terms.
/// Never drops the original query; returns added terms transparently.
pub fn expand_concepts(raw: &str) -> ExpandedQuery {
    let trimmed = raw.trim();
    let folded = fold_ascii_lower(trimmed);
    let mut matched_concepts = Vec::new();
    let mut added_terms = Vec::new();
    let mut seen_folded = std::collections::BTreeSet::new();

    for rule in CONCEPTS {
        if rule.triggers.iter().any(|t| contains_phrase(&folded, t)) {
            matched_concepts.push(rule.concept.to_owned());
            for term in rule.expansions {
                let tf = fold_ascii_lower(term);
                if !contains_phrase(&folded, &tf) && seen_folded.insert(tf) {
                    added_terms.push((*term).to_owned());
                }
            }
        }
    }

    let expanded = if added_terms.is_empty() {
        trimmed.to_owned()
    } else {
        format!("{trimmed} {}", added_terms.join(" "))
    };
    ExpandedQuery {
        original: trimmed.to_owned(),
        expanded,
        added_terms,
        matched_concepts,
        dictionary_version: DICTIONARY_VERSION.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_entrepreneur_terms_without_false_positives() {
        let e = expand_concepts("imposition flat tax dividendes");
        assert!(e.matched_concepts.contains(&"pfu_flat_tax".to_owned()));
        assert!(e.added_terms.iter().any(|t| t == "200 A"));

        let ac = expand_concepts("schéma apport-cession");
        assert!(ac.added_terms.iter().any(|t| t == "150-0 B ter"));

        // Ensure "ifi" does not trigger inside "notification" or "vérification"
        let neg = expand_concepts("notification de vérification fiscale");
        assert!(neg.matched_concepts.is_empty());
        assert!(neg.added_terms.is_empty());
    }
}
