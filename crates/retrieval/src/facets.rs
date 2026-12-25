//! Jurisprudence and corpus search facets filtering (#8).

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchFacets {
    #[serde(default)]
    pub corpora: Vec<String>,
    #[serde(default)]
    pub jurisdiction: Option<String>,
    #[serde(default)]
    pub formation: Option<String>,
    #[serde(default)]
    pub publication_selection: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
}

impl SearchFacets {
    pub fn is_empty(&self) -> bool {
        self.corpora.is_empty()
            && self.jurisdiction.as_deref().unwrap_or("").trim().is_empty()
            && self.formation.as_deref().unwrap_or("").trim().is_empty()
            && self
                .publication_selection
                .as_deref()
                .unwrap_or("")
                .trim()
                .is_empty()
            && self.outcome.as_deref().unwrap_or("").trim().is_empty()
    }

    /// Return true if a candidate document matches every non-empty facet.
    pub fn matches(&self, corpus: &str, raw_metadata: &Value, display_text: &str) -> bool {
        if !self.corpora.is_empty() && !self.corpora.iter().any(|c| c.eq_ignore_ascii_case(corpus))
        {
            return false;
        }
        if let Some(j) = non_empty(&self.jurisdiction) {
            let meta_j = raw_metadata
                .pointer("/meta_juri/juridiction")
                .or_else(|| raw_metadata.get("jurisdiction"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !meta_j.to_lowercase().contains(&j.to_lowercase()) {
                return false;
            }
        }
        if let Some(f) = non_empty(&self.formation) {
            let meta_f = raw_metadata
                .pointer("/meta_juri_admin/formation")
                .or_else(|| raw_metadata.get("formation"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !meta_f.to_lowercase().contains(&f.to_lowercase()) {
                return false;
            }
        }
        if let Some(p) = non_empty(&self.publication_selection) {
            let meta_p = raw_metadata
                .pointer("/meta_juri/publie")
                .or_else(|| raw_metadata.pointer("/meta_juri_admin/publication_recueil"))
                .or_else(|| raw_metadata.get("publication"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !meta_p.eq_ignore_ascii_case(p) && !meta_p.to_lowercase().contains(&p.to_lowercase())
            {
                return false;
            }
        }
        if let Some(o) = non_empty(&self.outcome) {
            let meta_o = raw_metadata
                .pointer("/meta_juri/solution")
                .or_else(|| raw_metadata.get("solution"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let needle = o.to_lowercase();
            if !meta_o.to_lowercase().contains(&needle)
                && !display_text.to_lowercase().contains(&needle)
            {
                return false;
            }
        }
        true
    }
}

fn non_empty(opt: &Option<String>) -> Option<&str> {
    opt.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filters_jade_metadata_facets() {
        let meta = json!({
            "meta_juri": { "juridiction": "Conseil d'État", "publie": "A", "solution": "annulation" },
            "meta_juri_admin": { "formation": "Plénière fiscale" }
        });
        let f = SearchFacets {
            corpora: vec!["jade".to_owned()],
            jurisdiction: Some("conseil".to_owned()),
            formation: Some("plénière".to_owned()),
            publication_selection: Some("A".to_owned()),
            outcome: Some("annulation".to_owned()),
        };
        assert!(f.matches("jade", &meta, ""));
        assert!(!f.matches("legi", &meta, ""));
        let wrong = SearchFacets {
            publication_selection: Some("C".to_owned()),
            ..f
        };
        assert!(!wrong.matches("jade", &meta, ""));
    }
}
