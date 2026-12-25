//! Jurisprudence and corpus search facets filtering (#8).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Aggregated facet counts computed over a candidate result set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FacetCounts {
    pub corpora: BTreeMap<String, usize>,
    pub jurisdictions: BTreeMap<String, usize>,
    pub formations: BTreeMap<String, usize>,
    pub publication_selections: BTreeMap<String, usize>,
    pub outcomes: BTreeMap<String, usize>,
}

impl FacetCounts {
    pub fn record(&mut self, corpus: &str, raw_metadata: &Value) {
        *self.corpora.entry(corpus.to_owned()).or_insert(0) += 1;
        if let Some(j) = raw_metadata
            .pointer("/meta_juri/juridiction")
            .or_else(|| raw_metadata.get("jurisdiction"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *self.jurisdictions.entry(j.to_owned()).or_insert(0) += 1;
        }
        if let Some(f) = raw_metadata
            .pointer("/meta_juri_admin/formation")
            .or_else(|| raw_metadata.get("formation"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *self.formations.entry(f.to_owned()).or_insert(0) += 1;
        }
        if let Some(p) = raw_metadata
            .pointer("/meta_juri_admin/publi_recueil")
            .or_else(|| raw_metadata.pointer("/meta_juri/publie"))
            .or_else(|| raw_metadata.pointer("/meta_juri_admin/publication_recueil"))
            .or_else(|| raw_metadata.get("publication"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *self.publication_selections.entry(p.to_owned()).or_insert(0) += 1;
        }
        if let Some(o) = raw_metadata
            .pointer("/meta_juri/solution")
            .or_else(|| raw_metadata.get("solution"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *self.outcomes.entry(o.to_owned()).or_insert(0) += 1;
        }
    }
}

/// Build an HTML-escaped snippet containing `<mark>` highlights for query terms (`len >= 2`).
pub fn build_highlighted_html_snippet(text: &str, query: &str, max_chars: usize) -> String {
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .map(|t| t.trim().to_lowercase())
        .filter(|t| t.chars().count() >= 2)
        .collect();
    let lower = text.to_lowercase();
    let mut first_hit_char = 0usize;
    if let Some(pos) = terms.iter().filter_map(|t| lower.find(t)).min() {
        first_hit_char = text[..pos].chars().count().saturating_sub(40);
    }
    let chars: Vec<char> = text.chars().collect();
    let start = first_hit_char.min(chars.len());
    let end = (start + max_chars).min(chars.len());
    let slice: String = chars[start..end].iter().collect();
    let slice_lower = slice.to_lowercase();
    if terms.is_empty() {
        return crate::export::escape_html(&slice);
    }
    // Collect non-overlapping byte match spans inside `slice_lower` only when byte lengths align
    // safely on char boundaries; otherwise fall back to clean escaped slice.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for term in &terms {
        let mut cursor = 0usize;
        while let Some(rel) = slice_lower[cursor..].find(term) {
            let s = cursor + rel;
            let e = s + term.len();
            if slice.is_char_boundary(s) && slice.is_char_boundary(e) {
                spans.push((s, e));
            }
            cursor = e.max(cursor + 1);
        }
    }
    spans.sort_by_key(|&(s, e)| (s, std::cmp::Reverse(e)));
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (s, e) in spans {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            if e > last.1 {
                last.1 = e;
            }
            continue;
        }
        merged.push((s, e));
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    let mut pos = 0usize;
    for (s, e) in merged {
        out.push_str(&crate::export::escape_html(&slice[pos..s]));
        out.push_str("<mark>");
        out.push_str(&crate::export::escape_html(&slice[s..e]));
        out.push_str("</mark>");
        pos = e;
    }
    out.push_str(&crate::export::escape_html(&slice[pos..]));
    if end < chars.len() {
        out.push('…');
    }
    out
}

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
    pub fn matches(&self, corpus: &str, raw_metadata: &Value, _display_text: &str) -> bool {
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
                .pointer("/meta_juri_admin/publi_recueil")
                .or_else(|| raw_metadata.pointer("/meta_juri/publie"))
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
            if !meta_o.to_lowercase().contains(&o.to_lowercase()) {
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
