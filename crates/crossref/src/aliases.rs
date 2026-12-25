//! Canonical French legal code aliases and tax-core family metadata.

use serde::{Deserialize, Serialize};

/// Canonical code families relevant to French tax law and cross-references.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CodeFamily {
    Cgi,
    CgiAnnexe1,
    CgiAnnexe2,
    CgiAnnexe3,
    CgiAnnexe4,
    Lpf,
    Cibs,
    CodeCivil,
    CodeCommerce,
    CodeTravail,
    CodePenal,
    CodeEducation,
    CodeJusticeAdmin,
    CodeSecuriteSociale,
    CodeDouanes,
    CodeMonetaireFinancier,
    CodeUrbanisme,
    CodeConstruction,
    CodeGeneralCollectivites,
    CodeEnvironnement,
    CodeSantePublique,
    CodeProprieteIntellectuelle,
    CodeAssurances,
    CodeConsommation,
    OtherCode,
}

impl CodeFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cgi => "CGI",
            Self::CgiAnnexe1 => "CGI_ANNEXE_1",
            Self::CgiAnnexe2 => "CGI_ANNEXE_2",
            Self::CgiAnnexe3 => "CGI_ANNEXE_3",
            Self::CgiAnnexe4 => "CGI_ANNEXE_4",
            Self::Lpf => "LPF",
            Self::Cibs => "CIBS",
            Self::CodeCivil => "CODE_CIVIL",
            Self::CodeCommerce => "CODE_COMMERCE",
            Self::CodeTravail => "CODE_TRAVAIL",
            Self::CodePenal => "CODE_PENAL",
            Self::CodeEducation => "CODE_EDUCATION",
            Self::CodeJusticeAdmin => "CJA",
            Self::CodeSecuriteSociale => "CSS",
            Self::CodeDouanes => "CODE_DOUANES",
            Self::CodeMonetaireFinancier => "CMF",
            Self::CodeUrbanisme => "CODE_URBANISME",
            Self::CodeConstruction => "CCH",
            Self::CodeGeneralCollectivites => "CGCT",
            Self::CodeEnvironnement => "CODE_ENVIRONNEMENT",
            Self::CodeSantePublique => "CSP",
            Self::CodeProprieteIntellectuelle => "CPI",
            Self::CodeAssurances => "CODE_ASSURANCES",
            Self::CodeConsommation => "CODE_CONSOMMATION",
            Self::OtherCode => "OTHER_CODE",
        }
    }

    pub fn is_tax_core(self) -> bool {
        matches!(self, Self::Cgi | Self::Lpf | Self::Cibs)
    }

    pub fn tax_core_priority(self) -> u8 {
        match self {
            Self::Cgi => 0,
            Self::Lpf => 1,
            Self::Cibs => 2,
            Self::CgiAnnexe1 | Self::CgiAnnexe2 | Self::CgiAnnexe3 | Self::CgiAnnexe4 => 3,
            Self::OtherCode => 255,
            _ => 10,
        }
    }

    pub fn legi_text_id(self) -> Option<&'static str> {
        match self {
            Self::Cgi => Some("LEGITEXT000006069577"),
            Self::CgiAnnexe1 => Some("LEGITEXT000006069574"),
            Self::CgiAnnexe2 => Some("LEGITEXT000006069568"),
            Self::CgiAnnexe3 => Some("LEGITEXT000006069576"),
            Self::CgiAnnexe4 => Some("LEGITEXT000006069569"),
            Self::Lpf => Some("LEGITEXT000006069583"),
            Self::Cibs => Some("LEGITEXT000044595989"),
            _ => None,
        }
    }
}

/// Core tax family prior matching Python `TAX_CORE_FAMILIES = {CGI, LPF, CIBS}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TaxCoreFamily {
    Cgi,
    Lpf,
    Cibs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeAlias {
    pub raw: String,
    pub family: CodeFamily,
    pub normalized: String,
}

/// Match a leading code alias at the start of `clause` (after optional French
/// preposition such as `du`, `de`, `au`, `de l'`, `des`) and return the alias
/// plus the exact byte length consumed in `clause`.
pub fn lookup_code_alias_prefix(clause: &str) -> Option<(CodeAlias, usize)> {
    let mut byte_map: Vec<usize> = Vec::with_capacity(clause.len() + 1);
    let mut folded = String::with_capacity(clause.len());
    let mut last_space = true;
    for (idx, ch) in clause.char_indices() {
        let lower_char = match ch {
            'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => {
                Some('a')
            }
            'Ç' | 'ç' => Some('c'),
            'È' | 'É' | 'Ê' | 'Ë' | 'è' | 'é' | 'ê' | 'ë' => Some('e'),
            'Ì' | 'Í' | 'Î' | 'Ï' | 'ì' | 'í' | 'î' | 'ï' => Some('i'),
            'Ñ' | 'ñ' => Some('n'),
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'ò' | 'ó' | 'ô' | 'õ' | 'ö' => Some('o'),
            'Ù' | 'Ú' | 'Û' | 'Ü' | 'ù' | 'ú' | 'û' | 'ü' => Some('u'),
            'Ý' | 'Ÿ' | 'ý' | 'ÿ' => Some('y'),
            '’' | '‘' | '`' | '\'' | '‑' | '–' | '—' | '-' | '.' | ',' => Some(' '),
            '\u{00a0}' | '\u{202f}' => Some(' '),
            other if other.is_whitespace() => Some(' '),
            other => {
                for lc in other.to_lowercase() {
                    let pos = folded.len();
                    folded.push(lc);
                    while byte_map.len() < folded.len() {
                        byte_map.push(idx + ch.len_utf8());
                    }
                    let _ = pos;
                }
                last_space = false;
                None
            }
        };
        if let Some(c) = lower_char {
            if c == ' ' {
                if !last_space {
                    folded.push(' ');
                    byte_map.push(idx + ch.len_utf8());
                    last_space = true;
                }
            } else {
                folded.push(c);
                byte_map.push(idx + ch.len_utf8());
                last_space = false;
            }
        }
    }
    let lead_trimmed_bytes = folded.len() - folded.trim_start().len();
    let folded_trim = &folded[lead_trimmed_bytes..];
    let after_prep = strip_leading_preposition(folded_trim);
    let prep_offset = lead_trimmed_bytes + (folded_trim.len() - after_prep.len());
    for (pattern, family) in ALIAS_TABLE {
        if after_prep == *pattern
            || after_prep
                .strip_prefix(pattern)
                .is_some_and(|rest| rest.starts_with(' '))
        {
            let folded_end = prep_offset + pattern.len();
            let raw_end = byte_map
                .get(folded_end.saturating_sub(1))
                .copied()
                .unwrap_or(clause.len());
            let raw = clause[..raw_end].trim_end().to_owned();
            return Some((
                CodeAlias {
                    raw: raw.clone(),
                    family: *family,
                    normalized: family.as_str().to_owned(),
                },
                raw.len(),
            ));
        }
    }
    None
}

/// Fold French accents and lowercase/normalize punctuation for alias lookup.
pub fn fold_alias_key(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_space = true;
    for ch in input.chars() {
        let lower = match ch {
            'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => {
                'a'
            }
            'Ç' | 'ç' => 'c',
            'È' | 'É' | 'Ê' | 'Ë' | 'è' | 'é' | 'ê' | 'ë' => 'e',
            'Ì' | 'Í' | 'Î' | 'Ï' | 'ì' | 'í' | 'î' | 'ï' => 'i',
            'Ñ' | 'ñ' => 'n',
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'Ù' | 'Ú' | 'Û' | 'Ü' | 'ù' | 'ú' | 'û' | 'ü' => 'u',
            'Ý' | 'Ÿ' | 'ý' | 'ÿ' => 'y',
            '’' | '‘' | '`' | '\'' | '‑' | '–' | '—' | '-' | '.' | ',' => ' ',
            '\u{00a0}' | '\u{202f}' => ' ',
            other if other.is_whitespace() => ' ',
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
                last_space = false;
                continue;
            }
        };
        if lower == ' ' {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(lower);
            last_space = false;
        }
    }
    out.trim().to_owned()
}

/// Ordered longest-prefix aliases first so `annexe iii au cgi` beats `cgi`.
const ALIAS_TABLE: &[(&str, CodeFamily)] = &[
    (
        "annexe iv au code general des impots",
        CodeFamily::CgiAnnexe4,
    ),
    (
        "annexe 4 au code general des impots",
        CodeFamily::CgiAnnexe4,
    ),
    (
        "annexe iii au code general des impots",
        CodeFamily::CgiAnnexe3,
    ),
    (
        "annexe 3 au code general des impots",
        CodeFamily::CgiAnnexe3,
    ),
    (
        "annexe ii au code general des impots",
        CodeFamily::CgiAnnexe2,
    ),
    (
        "annexe 2 au code general des impots",
        CodeFamily::CgiAnnexe2,
    ),
    (
        "annexe i au code general des impots",
        CodeFamily::CgiAnnexe1,
    ),
    (
        "annexe 1 au code general des impots",
        CodeFamily::CgiAnnexe1,
    ),
    ("code general des impots annexe iv", CodeFamily::CgiAnnexe4),
    ("code general des impots annexe iii", CodeFamily::CgiAnnexe3),
    ("code general des impots annexe ii", CodeFamily::CgiAnnexe2),
    ("code general des impots annexe i", CodeFamily::CgiAnnexe1),
    ("cgi ann iv", CodeFamily::CgiAnnexe4),
    ("cgi ann iii", CodeFamily::CgiAnnexe3),
    ("cgi ann ii", CodeFamily::CgiAnnexe2),
    ("cgi ann i", CodeFamily::CgiAnnexe1),
    ("cgi annexe iv", CodeFamily::CgiAnnexe4),
    ("cgi annexe iii", CodeFamily::CgiAnnexe3),
    ("cgi annexe ii", CodeFamily::CgiAnnexe2),
    ("cgi annexe i", CodeFamily::CgiAnnexe1),
    ("ann iv au cgi", CodeFamily::CgiAnnexe4),
    ("ann iii au cgi", CodeFamily::CgiAnnexe3),
    ("ann ii au cgi", CodeFamily::CgiAnnexe2),
    ("ann i au cgi", CodeFamily::CgiAnnexe1),
    ("annexe iv au cgi", CodeFamily::CgiAnnexe4),
    ("annexe iii au cgi", CodeFamily::CgiAnnexe3),
    ("annexe ii au cgi", CodeFamily::CgiAnnexe2),
    ("annexe i au cgi", CodeFamily::CgiAnnexe1),
    ("code general des impots", CodeFamily::Cgi),
    ("code des impots", CodeFamily::Cgi),
    ("cgi", CodeFamily::Cgi),
    ("livre des procedures fiscales", CodeFamily::Lpf),
    ("lpf", CodeFamily::Lpf),
    (
        "code des impositions sur les biens et services",
        CodeFamily::Cibs,
    ),
    ("cibs", CodeFamily::Cibs),
    (
        "code general des collectivites territoriales",
        CodeFamily::CodeGeneralCollectivites,
    ),
    ("cgct", CodeFamily::CodeGeneralCollectivites),
    (
        "code de la construction et de l habitation",
        CodeFamily::CodeConstruction,
    ),
    ("cch", CodeFamily::CodeConstruction),
    (
        "code monetaire et financier",
        CodeFamily::CodeMonetaireFinancier,
    ),
    ("cmf", CodeFamily::CodeMonetaireFinancier),
    (
        "code de la propriete intellectuelle",
        CodeFamily::CodeProprieteIntellectuelle,
    ),
    ("cpi", CodeFamily::CodeProprieteIntellectuelle),
    (
        "code de justice administrative",
        CodeFamily::CodeJusticeAdmin,
    ),
    ("cja", CodeFamily::CodeJusticeAdmin),
    (
        "code de la securite sociale",
        CodeFamily::CodeSecuriteSociale,
    ),
    ("css", CodeFamily::CodeSecuriteSociale),
    ("code de la sante publique", CodeFamily::CodeSantePublique),
    ("csp", CodeFamily::CodeSantePublique),
    ("code de l urbanisme", CodeFamily::CodeUrbanisme),
    ("code de l environnement", CodeFamily::CodeEnvironnement),
    ("code de l education", CodeFamily::CodeEducation),
    ("code de la consommation", CodeFamily::CodeConsommation),
    ("code des assurances", CodeFamily::CodeAssurances),
    ("code des douanes", CodeFamily::CodeDouanes),
    ("code de commerce", CodeFamily::CodeCommerce),
    ("code du travail", CodeFamily::CodeTravail),
    ("code penal", CodeFamily::CodePenal),
    ("code civil", CodeFamily::CodeCivil),
    ("c civ", CodeFamily::CodeCivil),
    ("c com", CodeFamily::CodeCommerce),
    ("c trav", CodeFamily::CodeTravail),
    ("c pen", CodeFamily::CodePenal),
    ("c educ", CodeFamily::CodeEducation),
];

/// Look up a code alias in a clause (exact match or prefix match after an
/// optional preposition such as `du`, `de`, `au`, `de l'`, `des`).
pub fn lookup_code_alias(clause: &str) -> Option<CodeAlias> {
    let folded = fold_alias_key(clause);
    let trimmed = strip_leading_preposition(&folded);
    for (pattern, family) in ALIAS_TABLE {
        if trimmed == *pattern
            || trimmed
                .strip_prefix(pattern)
                .is_some_and(|rest| rest.starts_with(' '))
        {
            return Some(CodeAlias {
                raw: clause.trim().to_owned(),
                family: *family,
                normalized: family.as_str().to_owned(),
            });
        }
    }
    // Check known suffix forms inside a trailing clause (`... dudit code` handled as relative).
    None
}

fn strip_leading_preposition(s: &str) -> &str {
    for prefix in [
        "de l ", "du ", "des ", "de la ", "de ", "au ", "aux ", "a l ", "a la ", "du meme ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest.trim_start();
        }
    }
    s
}

/// Detect any code alias appearing anywhere inside a context snippet,
/// returning the first longest match.
pub fn find_code_alias_in_context(context: &str) -> Option<CodeFamily> {
    let folded = fold_alias_key(context);
    for (pattern, family) in ALIAS_TABLE {
        if contains_word_boundary(&folded, pattern) {
            return Some(*family);
        }
    }
    None
}

fn contains_word_boundary(haystack: &str, needle: &str) -> bool {
    let mut offset = 0usize;
    while let Some(pos) = haystack[offset..].find(needle) {
        let start = offset + pos;
        let end = start + needle.len();
        let before_ok = start == 0 || !haystack[..start].ends_with(|c: char| c.is_alphanumeric());
        let after_ok =
            end == haystack.len() || !haystack[end..].starts_with(|c: char| c.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        offset = start + needle.len().max(1);
    }
    false
}
