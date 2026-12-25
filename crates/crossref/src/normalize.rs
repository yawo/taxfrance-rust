//! French legal article-number normalization matching the Python parity rules
//! (`crossreference/normalizer.py`).

/// Normalize an article number preserving prefix, digits, suffix words, and letters.
/// Examples:
/// - `"L.80  A"` -> `"L. 80 A"`
/// - `"150-0 B ter"` -> `"150-0 B TER"`
/// - `"art. 238 quater C"` -> `"238 QUATER C"`
pub fn normalize_article_number(raw: &str) -> String {
    let cleaned = raw
        .replace(['\u{00a0}', '\u{202f}'], " ")
        .replace(['’', '‘', '`'], "'")
        .replace(['–', '—', '‑'], "-");
    let mut s = cleaned.trim().to_owned();
    let lower = s.to_ascii_lowercase();
    for prefix in ["articles ", "article ", "art. ", "art "] {
        if lower.starts_with(prefix) {
            s = s[prefix.len()..].trim().to_owned();
            break;
        }
    }

    let mut tokens = Vec::new();
    for part in s.split_whitespace() {
        let p = part.trim_matches(|c: char| matches!(c, ',' | ';' | ')' | '('));
        if p.is_empty() {
            continue;
        }
        // Normalize prefixes like `L.80` -> `L.` + `80`
        if let Some((lead, rest)) = split_code_prefix(p) {
            tokens.push(format!("{lead}."));
            if !rest.is_empty() {
                tokens.push(normalize_token(rest));
            }
        } else {
            tokens.push(normalize_token(p));
        }
    }
    tokens.join(" ")
}

fn split_code_prefix(token: &str) -> Option<(char, &str)> {
    let bytes = token.as_bytes();
    if bytes.len() >= 2
        && matches!(
            bytes[0],
            b'L' | b'R' | b'D' | b'A' | b'l' | b'r' | b'd' | b'a'
        )
    {
        if bytes[1] == b'.' {
            return Some((bytes[0].to_ascii_uppercase() as char, &token[2..]));
        }
        if bytes[1].is_ascii_digit() {
            return Some((bytes[0].to_ascii_uppercase() as char, &token[1..]));
        }
    }
    None
}

fn normalize_token(token: &str) -> String {
    token.to_ascii_uppercase()
}

/// Produce the loose normalized article key used by cascade step B
/// (uppercase alphanumerics only, preserving structure).
pub fn normalize_article_number_loose(raw: &str) -> String {
    normalize_article_number(raw)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Extract optional legislative/regulatory prefix (`L`, `R`, `D`, `A`).
pub fn extract_prefix(normalized: &str) -> Option<String> {
    let first = normalized.split_whitespace().next()?;
    let trimmed = first.trim_end_matches('.');
    if matches!(trimmed, "L" | "R" | "D" | "A") {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// Python cascade C generic-article filter: rejects `\d{1,2}(?:\s+BIS/TER)?`
/// when no explicit code family was detected (too ambiguous across codes).
pub fn is_generic_article_number(normalized: &str) -> bool {
    let mut parts = normalized.split_whitespace();
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || first.len() > 2 || !first.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(suffix) => matches!(suffix, "BIS" | "TER") && parts.next().is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_french_tax_article_numbers() {
        assert_eq!(normalize_article_number("art. L.80 A"), "L. 80 A");
        assert_eq!(
            normalize_article_number("Article 150-0 B ter"),
            "150-0 B TER"
        );
        assert_eq!(
            normalize_article_number("238\u{00a0}quater C"),
            "238 QUATER C"
        );
        assert_eq!(normalize_article_number_loose("L. 80 A"), "L80A");
        assert_eq!(extract_prefix("L. 80 A").as_deref(), Some("L"));
        assert_eq!(extract_prefix("238 QUATER C"), None);
    }

    #[test]
    fn identifies_generic_article_numbers() {
        assert!(is_generic_article_number("1"));
        assert!(is_generic_article_number("42"));
        assert!(is_generic_article_number("12 BIS"));
        assert!(is_generic_article_number("7 TER"));
        assert!(!is_generic_article_number("200"));
        assert!(!is_generic_article_number("L. 80 A"));
        assert!(!is_generic_article_number("12 QUATER"));
    }
}
