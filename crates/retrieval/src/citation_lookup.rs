//! Direct citation jump parser for `Ctrl+K` / `GET /api/v1/lookup?q=...`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitationTargetKind {
    LegiId,
    JadeId,
    BofipSeries,
    CaseDocket,
    ArticleNumber,
    FreeText,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedLookupQuery {
    pub raw: String,
    pub kind: CitationTargetKind,
    pub normalized: String,
}

/// Classify a quick-jump input (e.g., `150-0 B ter`, `L. 80 A`, `BOI-IS-BASE-10-10`,
/// `471234`, `LEGIARTI000020194702`).
pub fn parse_lookup_query(input: &str) -> ParsedLookupQuery {
    let raw = input.trim().to_owned();
    let upper = raw.to_ascii_uppercase();
    if upper.starts_with("LEGIARTI") || upper.starts_with("LEGITEXT") {
        return ParsedLookupQuery {
            raw,
            kind: CitationTargetKind::LegiId,
            normalized: upper,
        };
    }
    if upper.starts_with("CETATEXT") || upper.starts_with("JADETEXT") {
        return ParsedLookupQuery {
            raw,
            kind: CitationTargetKind::JadeId,
            normalized: upper,
        };
    }
    if upper.starts_with("BOI-") {
        return ParsedLookupQuery {
            raw,
            kind: CitationTargetKind::BofipSeries,
            normalized: upper,
        };
    }
    let digits_only = raw.len() >= 5 && raw.chars().all(|c| c.is_ascii_digit());
    if digits_only {
        return ParsedLookupQuery {
            raw,
            kind: CitationTargetKind::CaseDocket,
            normalized: upper,
        };
    }
    let starts_like_article = raw
        .chars()
        .next()
        .map(|c| c.is_ascii_digit() || matches!(c, 'L' | 'R' | 'D' | 'A' | 'l' | 'r' | 'd' | 'a'))
        .unwrap_or(false)
        && raw.chars().any(|c| c.is_ascii_digit())
        && raw.len() <= 24;
    if starts_like_article {
        let stripped = raw
            .replace("art.", "")
            .replace("ART.", "")
            .replace("article", "")
            .replace("ARTICLE", "");
        return ParsedLookupQuery {
            raw,
            kind: CitationTargetKind::ArticleNumber,
            normalized: stripped.split_whitespace().collect::<Vec<_>>().join(" "),
        };
    }
    ParsedLookupQuery {
        normalized: raw.clone(),
        raw,
        kind: CitationTargetKind::FreeText,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_tax_quick_jump_inputs() {
        assert_eq!(
            parse_lookup_query("LEGIARTI000020194702").kind,
            CitationTargetKind::LegiId
        );
        assert_eq!(
            parse_lookup_query("BOI-IS-BASE-10-10").kind,
            CitationTargetKind::BofipSeries
        );
        assert_eq!(
            parse_lookup_query("471234").kind,
            CitationTargetKind::CaseDocket
        );
        assert_eq!(
            parse_lookup_query("150-0 B ter").kind,
            CitationTargetKind::ArticleNumber
        );
        assert_eq!(
            parse_lookup_query("L. 80 A").kind,
            CitationTargetKind::ArticleNumber
        );
    }
}
