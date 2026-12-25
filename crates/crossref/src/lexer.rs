//! Hand-written, backtracking-free French legal reference lexer and AST parser.
//!
//! Handles:
//! - Explicit single references (`art. L. 80 A`, `article 238 quater C du CGI`, `art. 150-0 B ter`)
//! - Enumerations (`articles 201, 202 et 238 quater B du CGI`) sharing a trailing code alias
//! - Ranges (`articles 150 U à 150 UC du CGI`, `art. L. 10 à L. 12`)
//! - Relative discourse references (`le même article`, `au premier alinéa`, `au 2e alinéa`, `ci-dessus`, `ci-dessous`)
//! - External references (`directive (UE) 2016/1164`, `règlement (CE) n° ...`, `convention fiscale franco-...`, `TFUE`)
//!
//! Every `ReferenceSpan` is a non-empty half-open UTF-8 byte range `[start, end)`
//! pointing directly into the input `display_text`.

use chrono::NaiveDate;
use frenchadmin_domain::{CanonicalHasher, UnitId};
use uuid::Uuid;

use crate::aliases::{CodeFamily, lookup_code_alias_prefix};
use crate::model::{
    ArticleRef, ExternalRefKind, Mention, MentionId, ParseStatus, ParsedExpression, RangeSpec,
    ReferenceSpan, RelativeKind,
};
use crate::normalize::{extract_prefix, normalize_article_number, normalize_article_number_loose};

pub const CROSSREF_LEXER_VERSION: &str = "m3-lexer-v1";
pub const DEFAULT_MAX_RANGE_EXPANSION: usize = 50;

/// Compute a deterministic content-addressed mention ID.
pub fn compute_mention_id(
    source_unit_id: Option<UnitId>,
    span: ReferenceSpan,
    raw_surface: &str,
    resolver_version: &str,
) -> MentionId {
    let mut hasher = CanonicalHasher::new("frenchadmin.mention/v1");
    hasher
        .field_opt_str(
            "unit_id",
            source_unit_id.map(|id| id.to_string()).as_deref(),
        )
        .field_u64("start", span.start as u64)
        .field_u64("end", span.end as u64)
        .field_str("raw_surface", raw_surface)
        .field_str("resolver_version", resolver_version);
    let digest = hasher.finish();
    MentionId(Uuid::from_slice(&digest.as_bytes()[..16]).expect("16 bytes"))
}

/// Parse a standalone reference string (e.g. `"art. L. 80 A du LPF"` or
/// `"articles 150 U à 150 UC du CGI"`) into a typed `ParsedExpression`.
pub fn parse_reference_expression(input: &str) -> Option<ParsedExpression> {
    let mentions = extract_mentions(input, None, None, &[], false);
    mentions.into_iter().next().map(|m| m.expression)
}

/// Extract all legal reference mentions from `display_text`.
pub fn extract_mentions(
    display_text: &str,
    source_unit_id: Option<UnitId>,
    source_date: Option<NaiveDate>,
    parent_text_ids: &[String],
    in_vu_section: bool,
) -> Vec<Mention> {
    let mut mentions = Vec::new();
    let mut pos = 0usize;

    while pos < display_text.len() {
        if !display_text.is_char_boundary(pos) {
            pos += 1;
            continue;
        }
        let rest = &display_text[pos..];

        // 1. Check relative discourse phrases
        if let Some((end_rel, rel_kind, ord)) = match_relative(rest) {
            let end = pos + end_rel;
            let raw = &display_text[pos..end];
            if is_word_start(display_text, pos) && is_word_end(display_text, end) {
                let span = ReferenceSpan { start: pos, end };
                mentions.push(build_mention(
                    source_unit_id,
                    span,
                    raw,
                    ParsedExpression::Relative {
                        relative_kind: rel_kind,
                        paragraph_ordinal: ord,
                    },
                    ParseStatus::Ok,
                    context_window(display_text, pos, end, 200),
                    source_date,
                    parent_text_ids,
                    in_vu_section,
                ));
                pos = end;
                continue;
            }
        }

        // 2. Check external EU/treaty references
        if let Some((end_rel, ext_kind, identifier)) = match_external(rest) {
            let end = pos + end_rel;
            let raw = &display_text[pos..end];
            if is_word_start(display_text, pos) {
                let span = ReferenceSpan { start: pos, end };
                mentions.push(build_mention(
                    source_unit_id,
                    span,
                    raw,
                    ParsedExpression::External {
                        external_kind: ext_kind,
                        identifier,
                    },
                    ParseStatus::Ok,
                    context_window(display_text, pos, end, 200),
                    source_date,
                    parent_text_ids,
                    in_vu_section,
                ));
                pos = end;
                continue;
            }
        }

        // 3. Check explicit `article(s)` / `art.` anchors
        if is_word_start(display_text, pos)
            && let Some(anchor_len) = match_article_anchor(rest)
        {
            let after_anchor = pos + anchor_len;
            if let Some((consumed, mut extracted)) =
                parse_article_clause(display_text, after_anchor, pos)
            {
                let clause_end = after_anchor + consumed;
                let window = context_window(display_text, pos, clause_end, 200);
                let clause_code = extracted.iter().find_map(|(_, _, expr)| match expr {
                    ParsedExpression::Explicit(r) => r.code_family.zip(r.raw_code_alias.clone()),
                    ParsedExpression::Range(r) => {
                        r.start.code_family.zip(r.start.raw_code_alias.clone())
                    }
                    _ => None,
                });

                for (s, e, expr) in extracted.drain(..) {
                    let mut expr = expr;
                    // Backfill trailing clause code alias onto earlier items in an enumeration.
                    if let Some((family, raw_alias)) = &clause_code {
                        apply_code_if_missing(&mut expr, *family, Some(raw_alias.clone()));
                    }
                    let span = ReferenceSpan { start: s, end: e };
                    let raw = &display_text[s..e];
                    if !raw.is_empty() {
                        mentions.push(build_mention(
                            source_unit_id,
                            span,
                            raw,
                            expr,
                            ParseStatus::Ok,
                            window.clone(),
                            source_date,
                            parent_text_ids,
                            in_vu_section,
                        ));
                    }
                }
                pos = clause_end.max(after_anchor);
                continue;
            }
        }

        // Advance to next UTF-8 character boundary.
        let ch = rest.chars().next().unwrap();
        pos += ch.len_utf8();
    }

    mentions
}

fn apply_code_if_missing(expr: &mut ParsedExpression, family: CodeFamily, raw: Option<String>) {
    match expr {
        ParsedExpression::Explicit(r) => {
            if r.code_family.is_none() {
                r.code_family = Some(family);
                if r.raw_code_alias.is_none() {
                    r.raw_code_alias = raw;
                }
            }
        }
        ParsedExpression::Range(range) => {
            if range.start.code_family.is_none() {
                range.start.code_family = Some(family);
                range.start.raw_code_alias = raw.clone();
            }
            if range.end.code_family.is_none() {
                range.end.code_family = Some(family);
                range.end.raw_code_alias = raw;
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn build_mention(
    source_unit_id: Option<UnitId>,
    span: ReferenceSpan,
    raw_surface: &str,
    expression: ParsedExpression,
    parse_status: ParseStatus,
    context_window: String,
    source_date: Option<NaiveDate>,
    parent_text_ids: &[String],
    in_vu_section: bool,
) -> Mention {
    let normalized_surface = match &expression {
        ParsedExpression::Explicit(r) => r.normalized_number.clone(),
        ParsedExpression::Range(r) => {
            format!(
                "{} à {}",
                r.start.normalized_number, r.end.normalized_number
            )
        }
        ParsedExpression::Relative { .. } | ParsedExpression::External { .. } => {
            raw_surface.split_whitespace().collect::<Vec<_>>().join(" ")
        }
    };
    let mention_id = compute_mention_id(source_unit_id, span, raw_surface, CROSSREF_LEXER_VERSION);
    Mention {
        mention_id,
        source_unit_id,
        span,
        raw_surface: raw_surface.to_owned(),
        normalized_surface,
        expression,
        parse_status,
        context_window,
        source_date,
        parent_text_ids: parent_text_ids.to_vec(),
        in_vu_section,
        resolver_version: CROSSREF_LEXER_VERSION.to_owned(),
    }
}

fn match_article_anchor(s: &str) -> Option<usize> {
    for (kw, require_space) in [
        ("articles", true),
        ("article", true),
        ("art.", false),
        ("art", true),
    ] {
        let len = kw.len();
        if s.get(..len).is_some_and(|p| p.eq_ignore_ascii_case(kw)) {
            let next = s[len..].chars().next();
            if let Some(ch) = next {
                if ch.is_whitespace() || ch == '\u{00a0}' || ch == '\u{202f}' {
                    let ws_len = s[len..]
                        .chars()
                        .take_while(|c| c.is_whitespace())
                        .map(char::len_utf8)
                        .sum::<usize>();
                    return Some(len + ws_len);
                }
                if !require_space && (ch.is_ascii_digit() || matches!(ch, 'L' | 'R' | 'D' | 'A')) {
                    return Some(len);
                }
            }
        }
    }
    None
}

type ParsedClauseItem = (usize, usize, ParsedExpression);

fn parse_article_clause(
    full: &str,
    start_after_anchor: usize,
    anchor_start: usize,
) -> Option<(usize, Vec<ParsedClauseItem>)> {
    let mut cursor = start_after_anchor;
    let mut items: Vec<(usize, usize, ParsedExpression)> = Vec::new();
    let mut first = true;

    loop {
        let ws = skip_ws(full, cursor);
        cursor += ws;
        let Some((token_len, first_num)) = read_article_token(&full[cursor..]) else {
            break;
        };
        let item_start = if first { anchor_start } else { cursor };
        let num_end = cursor + token_len;
        cursor = num_end;

        // Check for range `à` / `au` / `-` between two article numbers.
        let mut range_end_opt = None;
        let ws_after = skip_ws(full, cursor);
        let after_ws = &full[cursor + ws_after..];
        if let Some(range_kw_len) = match_range_connector(after_ws) {
            let rhs_start = cursor + ws_after + range_kw_len;
            let rhs_ws = skip_ws(full, rhs_start);
            if let Some((rhs_len, rhs_num)) = read_article_token(&full[rhs_start + rhs_ws..]) {
                let rhs_end = rhs_start + rhs_ws + rhs_len;
                range_end_opt = Some((rhs_num, rhs_end));
                cursor = rhs_end;
            }
        }

        // Check for an immediate trailing code alias (`du CGI`, `de l'LPF`, etc.).
        let trailing_code = read_trailing_code(full, cursor);
        let (code_family, raw_code_alias, item_end) = match trailing_code {
            Some((family, alias_raw, consumed_code)) => {
                cursor += consumed_code;
                (Some(family), Some(alias_raw), cursor)
            }
            None => (None, None, cursor),
        };

        let expr = if let Some((rhs_num, _)) = range_end_opt {
            let start_ref = make_article_ref(&first_num, code_family, raw_code_alias.clone());
            let end_ref = make_article_ref(&rhs_num, code_family, raw_code_alias);
            ParsedExpression::Range(RangeSpec {
                start: start_ref,
                end: end_ref,
                max_expansion: DEFAULT_MAX_RANGE_EXPANSION,
            })
        } else {
            ParsedExpression::Explicit(make_article_ref(&first_num, code_family, raw_code_alias))
        };
        items.push((item_start, item_end, expr));
        first = false;

        // Enumeration continuation: `,`, `et`, `ou`.
        let ws_cont = skip_ws(full, cursor);
        let cont = &full[cursor + ws_cont..];
        if let Some(sep_len) = match_list_separator(cont) {
            let probe = cursor + ws_cont + sep_len;
            let probe_ws = skip_ws(full, probe);
            if read_article_token(&full[probe + probe_ws..]).is_some() {
                cursor = probe;
                continue;
            }
        }
        break;
    }

    if items.is_empty() {
        None
    } else {
        Some((cursor - start_after_anchor, items))
    }
}

fn make_article_ref(
    raw_num: &str,
    code_family: Option<CodeFamily>,
    raw_code_alias: Option<String>,
) -> ArticleRef {
    let normalized = normalize_article_number(raw_num);
    let loose = normalize_article_number_loose(raw_num);
    let prefix = extract_prefix(&normalized);
    ArticleRef {
        code_family,
        raw_code_alias,
        prefix,
        normalized_number: normalized,
        loose_number: loose,
        paragraph: None,
        version_qualifier: None,
    }
}

fn read_article_token(s: &str) -> Option<(usize, String)> {
    let mut i = 0usize;
    // Optional prefix `L.`, `R.`, `D.`, `A.` (or `L ` / `L` before digit)
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'L' | b'R' | b'D' | b'A') {
        if bytes[1] == b'.' {
            i = 2 + skip_ws(s, 2);
        } else if bytes[1].is_ascii_digit() {
            i = 1;
        }
    }
    // Must start with a digit sequence (optionally with `-digit` like `150-0` or `713-1`).
    let digit_start = i;
    while i < s.len() && s.as_bytes()[i].is_ascii_digit() {
        i += 1;
    }
    if i == digit_start {
        return None;
    }
    // Allow hyphenated numeric segments (`150-0`, `713-1`, `80-0`).
    while i < s.len() && s.as_bytes()[i] == b'-' {
        let j = i + 1;
        let mut k = j;
        while k < s.len() && s.as_bytes()[k].is_ascii_digit() {
            k += 1;
        }
        if k > j {
            i = k;
        } else {
            break;
        }
    }

    // Consume optional French article suffixes: bis, ter, quater, ..., and uppercase letter suffixes (A..Z, AA..ZZ, UC).
    let mut end = i;
    loop {
        let ws = skip_ws(s, end);
        if ws == 0 {
            break;
        }
        let next = &s[end + ws..];
        let word_len = next
            .chars()
            .take_while(|c| c.is_ascii_alphabetic() || *c == '-')
            .map(char::len_utf8)
            .sum::<usize>();
        if word_len == 0 {
            break;
        }
        let word = &next[..word_len];
        // Ensure word ends at non-alphanumeric boundary
        let after = next[word_len..].chars().next();
        if after.is_some_and(|c| c.is_alphanumeric()) {
            break;
        }
        if is_article_suffix_word(word) {
            end = end + ws + word_len;
            continue;
        }
        break;
    }

    let raw = s[..end].trim_end();
    Some((raw.len(), raw.to_owned()))
}

fn is_article_suffix_word(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "bis"
            | "ter"
            | "quater"
            | "quinquies"
            | "sexies"
            | "septies"
            | "octies"
            | "nonies"
            | "decies"
            | "undecies"
            | "duodecies"
            | "terdecies"
            | "quaterdecies"
            | "quindecies"
            | "sexdecies"
            | "septdecies"
            | "octodecies"
            | "novodecies"
            | "vicies"
            | "unvicies"
            | "duovicies"
            | "tervicies"
            | "quatervicies"
            | "quinvicies"
            | "sexvicies"
            | "septvicies"
            | "octovicies"
            | "novovicies"
    ) {
        return true;
    }
    // Single or double/triple uppercase suffix letters (e.g. `A`, `B`, `U`, `UC`, `AA`, `0A`).
    // Exclude common French words in uppercase? Only accept if length 1..=2 and all ASCII uppercase.
    let len = word.len();
    if (1..=2).contains(&len) && word.bytes().all(|b| b.is_ascii_uppercase()) {
        // Avoid swallowing French conjunction/preposition `A`? Wait: `art. L. 80 A` IS valid!
        // `À` is non-ASCII, so `à` won't match here. Exclude `ET`/`OU`/`DU`/`DE`/`AU`/`EN`/`LE`/`LA`/`UN`.
        return !matches!(
            word,
            "ET" | "OU" | "DU" | "DE" | "AU" | "EN" | "LE" | "LA" | "UN"
        );
    }
    false
}

fn match_range_connector(s: &str) -> Option<usize> {
    if let Some(rest) = s.strip_prefix("à") {
        let next = rest.chars().next();
        if next.is_some_and(char::is_whitespace) {
            return Some("à".len());
        }
    }
    if let Some(rest) = s.strip_prefix("À") {
        let next = rest.chars().next();
        if next.is_some_and(char::is_whitespace) {
            return Some("À".len());
        }
    }
    for kw in ["jusqu'à", "jusqu’à", "au"] {
        if s.get(..kw.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(kw))
        {
            let next = s[kw.len()..].chars().next();
            if kw != "au" && next.is_some_and(char::is_whitespace) {
                return Some(kw.len());
            }
        }
    }
    None
}

fn match_list_separator(s: &str) -> Option<usize> {
    if s.starts_with(',') {
        return Some(1);
    }
    for kw in ["et ", "ou ", "et\u{00a0}", "ou\u{00a0}"] {
        if s.get(..kw.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(kw))
        {
            return Some(kw.len());
        }
    }
    None
}

fn read_trailing_code(full: &str, cursor: usize) -> Option<(CodeFamily, String, usize)> {
    let ws = skip_ws(full, cursor);
    let rest = &full[cursor + ws..];
    // Limit lookahead window to 80 chars.
    let mut end = 0usize;
    for (chars, ch) in rest.chars().enumerate() {
        if chars >= 80 || matches!(ch, ';' | '.' | '?' | '!' | '\n' | '(' | ')') {
            break;
        }
        end += ch.len_utf8();
    }
    let snippet = rest[..end].trim_end_matches([',', ' ']);
    // Require leading preposition (`du`, `de`, `au`, `de l'`, `des`, `de la`).
    let alias_lower = snippet.chars().take(12).collect::<String>().to_lowercase();
    let has_prep = ["du ", "de ", "au ", "aux ", "des ", "de l'", "de l’"]
        .iter()
        .any(|p| alias_lower.starts_with(p));
    if !has_prep {
        return None;
    }
    let (alias, consumed) = lookup_code_alias_prefix(snippet)?;
    Some((alias.family, alias.raw, ws + consumed))
}

fn match_relative(s: &str) -> Option<(usize, RelativeKind, Option<u32>)> {
    let lower = s.chars().take(48).collect::<String>().to_lowercase();
    let patterns: &[(&str, RelativeKind, Option<u32>)] = &[
        ("le même article", RelativeKind::SameArticle, None),
        ("du même article", RelativeKind::SameArticle, None),
        ("au même article", RelativeKind::SameArticle, None),
        ("cet article", RelativeKind::SameArticle, None),
        ("au premier alinéa", RelativeKind::FirstParagraph, Some(1)),
        ("le premier alinéa", RelativeKind::FirstParagraph, Some(1)),
        ("au 1er alinéa", RelativeKind::FirstParagraph, Some(1)),
        ("premier alinéa", RelativeKind::FirstParagraph, Some(1)),
        (
            "au deuxième alinéa",
            RelativeKind::OrdinalParagraph,
            Some(2),
        ),
        ("au 2e alinéa", RelativeKind::OrdinalParagraph, Some(2)),
        (
            "au troisième alinéa",
            RelativeKind::OrdinalParagraph,
            Some(3),
        ),
        ("au 3e alinéa", RelativeKind::OrdinalParagraph, Some(3)),
        ("ci-dessus", RelativeKind::Above, None),
        ("ci-dessous", RelativeKind::Below, None),
    ];
    for (pat, kind, ord) in patterns {
        if lower.starts_with(pat) {
            // Map character length back to byte length in original `s`.
            let char_count = pat.chars().count();
            let byte_len = s
                .chars()
                .take(char_count)
                .map(char::len_utf8)
                .sum::<usize>();
            return Some((byte_len, *kind, *ord));
        }
    }
    None
}

fn match_external(s: &str) -> Option<(usize, ExternalRefKind, String)> {
    let lower = s.chars().take(64).collect::<String>().to_lowercase();
    if lower.starts_with("directive ") {
        let len = scan_external_identifier(s, "directive ".len());
        if len > 0 {
            let end = "directive ".len() + len;
            return Some((
                end,
                ExternalRefKind::EuDirective,
                s[..end].trim().to_owned(),
            ));
        }
    }
    if lower.starts_with("règlement (") || lower.starts_with("reglement (") {
        let prefix_len = if lower.starts_with("règlement") {
            "règlement ".len()
        } else {
            "reglement ".len()
        };
        let len = scan_external_identifier(s, prefix_len);
        if len > 0 {
            let end = prefix_len + len;
            return Some((
                end,
                ExternalRefKind::EuRegulation,
                s[..end].trim().to_owned(),
            ));
        }
    }
    if lower.starts_with("convention fiscale ") {
        let len = scan_until_punct(s, "convention fiscale ".len(), 48);
        if len > 0 {
            let end = "convention fiscale ".len() + len;
            return Some((end, ExternalRefKind::TaxTreaty, s[..end].trim().to_owned()));
        }
    }
    // BOFiP doctrine identifiers (e.g., BOI-IS-BASE-10-10)
    if s.starts_with("BOI-") {
        let len = scan_bofip_identifier(s);
        if len >= 7 {
            let ident = s[..len].trim_end_matches(['-', '.']).to_owned();
            if ident.matches('-').count() >= 2 {
                return Some((ident.len(), ExternalRefKind::BofipRef, ident));
            }
        }
    }
    // Rescrit public identifiers (e.g., RES N°2024/12, RES N° 2019/01)
    if lower.starts_with("res n°")
        || lower.starts_with("res n° ")
        || lower.starts_with("rescrit n°")
    {
        let len = scan_case_or_res_identifier(s);
        if len > 0 {
            let ident = s[..len].trim().to_owned();
            return Some((len, ExternalRefKind::Rescrit, ident));
        }
    }
    // Lois / décrets with numeric ID (e.g., loi n° 2024-1234, décret n° 2025-123)
    if lower.starts_with("loi n°")
        || lower.starts_with("décret n°")
        || lower.starts_with("decret n°")
    {
        let prefix_len = if lower.starts_with("loi") {
            "loi n°".len()
        } else if lower.starts_with("décret") {
            "décret n°".len()
        } else {
            "decret n°".len()
        };
        let mut cursor = prefix_len + skip_ws(s, prefix_len);
        let start_num = cursor;
        while cursor < s.len() {
            let ch = s[cursor..].chars().next().unwrap();
            if ch.is_ascii_digit() || ch == '-' {
                cursor += ch.len_utf8();
            } else {
                break;
            }
        }
        let num = &s[start_num..cursor];
        if num.contains('-') && num.chars().filter(|c| c.is_ascii_digit()).count() >= 5 {
            let ident = s[..cursor].trim().to_owned();
            return Some((cursor, ExternalRefKind::FinanceLaw, ident));
        }
    }
    // Administrative case law (e.g., CE, 9e-10e ch., 12 juin 2024, n° 471234; CAA Paris n° 22PA01234)
    if let Some((end, ident)) = match_admin_case_law(s) {
        return Some((end, ExternalRefKind::AdminCaseLaw, ident));
    }
    for treaty in ["TFUE", "TUE", "CEDH"] {
        if s.starts_with(treaty) && is_word_end(s, treaty.len()) {
            return Some((treaty.len(), ExternalRefKind::Treaty, treaty.to_owned()));
        }
    }
    None
}

fn scan_bofip_identifier(s: &str) -> usize {
    let mut len = 0usize;
    for ch in s.chars() {
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '-' {
            len += ch.len_utf8();
        } else {
            break;
        }
    }
    len
}

fn scan_case_or_res_identifier(s: &str) -> usize {
    let Some(idx) = s.find('°') else {
        return 0;
    };
    let after_deg = idx + '°'.len_utf8();
    let mut cursor = after_deg + skip_ws(s, after_deg);
    let start_num = cursor;
    while cursor < s.len() {
        let ch = s[cursor..].chars().next().unwrap();
        if ch.is_ascii_alphanumeric() || matches!(ch, '/' | '-') {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    if s[start_num..cursor].chars().any(|c| c.is_ascii_digit()) {
        cursor
    } else {
        0
    }
}

fn match_admin_case_law(s: &str) -> Option<(usize, String)> {
    let court_ok = (s.starts_with("CE,") || s.starts_with("CE "))
        || s.starts_with("CAA ")
        || s.starts_with("TA ");
    if !court_ok {
        return None;
    }
    // Look within a bounded window of 96 bytes for `n° <digits>`, stopping at
    // sentence/clause terminators so unrelated citations are not swallowed.
    let mut limit = s.len().min(96);
    while !s.is_char_boundary(limit) {
        limit -= 1;
    }
    let mut window = &s[..limit];
    for (idx, ch) in window.char_indices() {
        if matches!(ch, ';' | '\n') {
            window = &window[..idx];
            break;
        }
        if ch == '.' {
            let next = window[idx + 1..].chars().next();
            if next.is_some_and(char::is_whitespace) && idx > 0 {
                // Allow abbreviations like `ch.,` or `art.` only if followed by lowercase/comma
                let prev = window[..idx].chars().last().unwrap_or(' ');
                if !prev.is_ascii_lowercase()
                    && window[idx + 1..]
                        .trim_start()
                        .starts_with(|c: char| c.is_uppercase())
                {
                    window = &window[..idx];
                    break;
                }
            }
        }
    }
    if window.to_lowercase().contains("loi n°") || window.to_lowercase().contains("décret n°") {
        return None;
    }
    let n_pos = window.find("n°").or_else(|| window.find("N°"))?;
    let n_end = n_pos + "n°".len();
    let after_deg = n_end + skip_ws(window, n_end);
    let mut cursor = after_deg;
    while cursor < window.len() {
        let ch = window[cursor..].chars().next().unwrap();
        if ch.is_ascii_alphanumeric() || ch == '-' {
            cursor += ch.len_utf8();
        } else {
            break;
        }
    }
    let docket = &window[after_deg..cursor];
    let digits = docket.chars().filter(|c| c.is_ascii_digit()).count();
    if digits >= 5 {
        Some((cursor, s[..cursor].trim().to_owned()))
    } else {
        None
    }
}

fn scan_external_identifier(s: &str, start: usize) -> usize {
    let rest = &s[start..];
    let mut len = 0usize;
    let mut seen_digit = false;
    let mut in_parens = false;
    for ch in rest.chars() {
        if matches!(ch, ',' | ';' | '.' | '\n') || len > 40 {
            break;
        }
        if ch == '(' {
            in_parens = true;
        } else if ch == ')' {
            if !in_parens {
                break;
            }
            in_parens = false;
        } else if ch.is_ascii_digit() {
            seen_digit = true;
        } else if seen_digit && !in_parens && !matches!(ch, '/' | '-' | '0'..='9' | 'A'..='Z') {
            // Stop once the numeric/code identifier token finishes (do not swallow trailing prose).
            if ch.is_whitespace() {
                break;
            }
            break;
        }
        len += ch.len_utf8();
    }
    if seen_digit { len } else { 0 }
}

fn scan_until_punct(s: &str, start: usize, max_chars: usize) -> usize {
    let rest = &s[start..];
    let mut len = 0usize;
    for (count, ch) in rest.chars().enumerate() {
        if count >= max_chars || matches!(ch, ',' | ';' | '.' | '(' | ')' | '\n') {
            break;
        }
        len += ch.len_utf8();
    }
    len
}

fn skip_ws(s: &str, start: usize) -> usize {
    s[start..]
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(char::len_utf8)
        .sum()
}

fn is_word_start(s: &str, pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    !s[..pos].ends_with(|c: char| c.is_alphanumeric())
}

fn is_word_end(s: &str, pos: usize) -> bool {
    if pos >= s.len() {
        return true;
    }
    !s[pos..].starts_with(|c: char| c.is_alphanumeric())
}

fn context_window(text: &str, start: usize, end: usize, radius_chars: usize) -> String {
    let before_start = text[..start]
        .char_indices()
        .rev()
        .nth(radius_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let after_end = text[end..]
        .char_indices()
        .nth(radius_chars)
        .map(|(idx, _)| end + idx)
        .unwrap_or(text.len());
    text[before_start..after_end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_explicit_article_with_code_and_valid_spans() {
        let text = "Conformément à l'art. L. 80 A du LPF et à l'article 238 quater C du CGI.";
        let mentions = extract_mentions(text, None, None, &[], false);
        assert_eq!(mentions.len(), 2, "{mentions:#?}");
        assert_eq!(
            mentions[0].span.slice(text),
            Some(mentions[0].raw_surface.as_str())
        );
        assert_eq!(
            mentions[1].span.slice(text),
            Some(mentions[1].raw_surface.as_str())
        );
        match &mentions[0].expression {
            ParsedExpression::Explicit(r) => {
                assert_eq!(r.normalized_number, "L. 80 A");
                assert_eq!(r.code_family, Some(CodeFamily::Lpf));
            }
            other => panic!("expected explicit, got {other:?}"),
        }
        match &mentions[1].expression {
            ParsedExpression::Explicit(r) => {
                assert_eq!(r.normalized_number, "238 QUATER C");
                assert_eq!(r.code_family, Some(CodeFamily::Cgi));
            }
            other => panic!("expected explicit, got {other:?}"),
        }
    }

    #[test]
    fn extracts_ranges_and_propagates_trailing_code() {
        let text = "Les articles 150 U à 150 UC du CGI définissent le régime des plus-values.";
        let mentions = extract_mentions(text, None, None, &[], false);
        assert_eq!(mentions.len(), 1, "{mentions:#?}");
        match &mentions[0].expression {
            ParsedExpression::Range(r) => {
                assert_eq!(r.start.normalized_number, "150 U");
                assert_eq!(r.end.normalized_number, "150 UC");
                assert_eq!(r.start.code_family, Some(CodeFamily::Cgi));
                assert_eq!(r.end.code_family, Some(CodeFamily::Cgi));
            }
            other => panic!("expected range, got {other:?}"),
        }
    }

    #[test]
    fn extracts_enumerations_sharing_code_alias() {
        let text = "Vu les articles 201, 202 et 238 quater B du CGI.";
        let mentions = extract_mentions(text, None, None, &[], true);
        assert_eq!(mentions.len(), 3, "{mentions:#?}");
        for m in &mentions {
            assert!(m.in_vu_section);
            match &m.expression {
                ParsedExpression::Explicit(r) => assert_eq!(r.code_family, Some(CodeFamily::Cgi)),
                other => panic!("expected explicit, got {other:?}"),
            }
        }
    }

    #[test]
    fn extracts_relative_and_external_mentions() {
        let text = "Selon le même article, au premier alinéa, et la directive (UE) 2016/1164 ainsi que le TFUE.";
        let mentions = extract_mentions(text, None, None, &[], false);
        assert!(mentions.iter().any(|m| matches!(
            m.expression,
            ParsedExpression::Relative {
                relative_kind: RelativeKind::SameArticle,
                ..
            }
        )));
        assert!(mentions.iter().any(|m| matches!(
            m.expression,
            ParsedExpression::Relative {
                relative_kind: RelativeKind::FirstParagraph,
                paragraph_ordinal: Some(1)
            }
        )));
        assert!(mentions.iter().any(|m| matches!(
            m.expression,
            ParsedExpression::External {
                external_kind: ExternalRefKind::EuDirective,
                ..
            }
        )));
        assert!(mentions.iter().any(|m| matches!(
            m.expression,
            ParsedExpression::External {
                external_kind: ExternalRefKind::Treaty,
                ..
            }
        )));
    }

    #[test]
    fn handles_unicode_and_malformed_inputs_without_panicking() {
        let cases = [
            "art. ",
            "L.80 à ",
            "articles 1 à 999999999 du CGI",
            "article ééé L. 80 A du CGI\u{00a0}!",
            "directive ",
            "art. ((((",
        ];
        for case in cases {
            let mentions = extract_mentions(case, None, None, &[], false);
            for m in mentions {
                assert!(m.span.slice(case).is_some(), "invalid span for {case:?}");
            }
        }
    }

    #[test]
    fn extracts_bofip_caselaw_rescrit_and_finance_law() {
        let text = "Voir BOI-IS-BASE-10-10, RES N°2024/12, loi n° 2024-1234 et CE, 9e-10e ch., 12 juin 2024, n° 471234.";
        let mentions = extract_mentions(text, None, None, &[], false);
        let has = |kind: ExternalRefKind, needle: &str| {
            mentions.iter().any(|m| matches!(&m.expression, ParsedExpression::External { external_kind, identifier } if *external_kind == kind && identifier.contains(needle)))
        };
        assert!(
            has(ExternalRefKind::BofipRef, "BOI-IS-BASE-10-10"),
            "mentions={mentions:?}"
        );
        assert!(
            has(ExternalRefKind::Rescrit, "2024/12"),
            "mentions={mentions:?}"
        );
        assert!(
            has(ExternalRefKind::FinanceLaw, "2024-1234"),
            "mentions={mentions:?}"
        );
        assert!(
            has(ExternalRefKind::AdminCaseLaw, "471234"),
            "mentions={mentions:?}"
        );
        assert!(
            crate::model::external_official_url(ExternalRefKind::BofipRef, "BOI-IS-BASE-10-10")
                .unwrap()
                .contains("bofip.impots.gouv.fr")
        );
        assert!(
            crate::model::external_official_url(
                ExternalRefKind::EuDirective,
                "directive 2006/112/CE"
            )
            .unwrap()
            .contains("eur-lex.europa.eu")
        );
    }

    #[test]
    fn admin_case_law_does_not_swallow_subsequent_loi() {
        let text = "Le CE rappelle le principe. Voir la loi n° 2024-1234 du 30 décembre 2024.";
        let mentions = extract_mentions(text, None, None, &[], false);
        assert!(
            !mentions.iter().any(|m| matches!(
                &m.expression,
                ParsedExpression::External {
                    external_kind: ExternalRefKind::AdminCaseLaw,
                    ..
                }
            )),
            "false positive AdminCaseLaw in {mentions:?}"
        );
        assert!(mentions.iter().any(|m| matches!(
            &m.expression,
            ParsedExpression::External {
                external_kind: ExternalRefKind::FinanceLaw,
                identifier
            } if identifier.contains("2024-1234")
        )));
    }
}
