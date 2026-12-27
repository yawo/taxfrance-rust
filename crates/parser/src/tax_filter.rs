//! Official French tax corpus scope filters for LEGI and JADE.
//!
//! Matches the exact tax-only scope used by FrenchAdmin:
//! - **LEGI**: the 7 core French tax codes (CGI, CGI Annexes I–IV, LPF, CIBS).
//! - **JADE**: Conseil d'État / CAA / TA decisions tagged with plan-de-classement
//!   code `19-` (*Contributions et taxes*) inside `<SCT ...>19-`.

/// Official DILA `LEGITEXT*` identifiers for the 7 French tax codes.
pub const TAX_LEGITEXT_IDS: &[&str] = &[
    "LEGITEXT000006069577", // Code général des impôts (CGI)
    "LEGITEXT000006069583", // Livre des procédures fiscales (LPF)
    "LEGITEXT000006069574", // CGI, annexe I
    "LEGITEXT000006069568", // CGI, annexe II
    "LEGITEXT000006069576", // CGI, annexe III
    "LEGITEXT000006069569", // CGI, annexe IV
    "LEGITEXT000044595989", // Code des impositions sur les biens et services (CIBS)
];

/// Returns `true` when `parent_id` is one of the 7 French tax `LEGITEXT` codes.
pub fn is_tax_legi_parent(parent_id: Option<&str>) -> bool {
    let Some(id) = parent_id else {
        return false;
    };
    let trimmed = id.trim();
    TAX_LEGITEXT_IDS.contains(&trimmed)
}

/// Fast path-level pre-check for DILA LEGI archive member paths.
///
/// If the path contains one of the 7 tax `LEGITEXT` IDs, returns `true`.
/// If it contains another `LEGITEXT` / `JORFTEXT` identifier, returns `false`.
/// If no text identifier appears in the path, returns `true` so XML parsing can
/// decide using `parent_source_id`.
pub fn is_tax_legi_archive_path(path: &str) -> bool {
    if TAX_LEGITEXT_IDS.iter().any(|id| path.contains(id)) {
        return true;
    }
    if path.contains("/LEGITEXT")
        || path.starts_with("LEGITEXT")
        || path.contains("/JORFTEXT")
        || path.starts_with("JORFTEXT")
    {
        return false;
    }
    true
}

/// Returns `true` when a JADE XML decision carries an `<SCT ...>19-` tag
/// (official Conseil d'État *Contributions et taxes* taxonomy) outside
/// `<BLOC_TEXTUEL>...</BLOC_TEXTUEL>`, XML comments, and CDATA.
///
/// Note: in official DILA JADE XMLs, `<SOMMAIRE><SCT ...>19-...` appears
/// *after* `<BLOC_TEXTUEL>...</BLOC_TEXTUEL>`.
pub fn is_tax_jade_xml(xml: &[u8]) -> bool {
    contains_sct_19_bytes(xml)
}

fn contains_sct_19_bytes(bytes: &[u8]) -> bool {
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel) = bytes[pos..].iter().position(|&b| b == b'<') else {
            return false;
        };
        let lt = pos + rel;
        if bytes[lt..].starts_with(b"<!--") {
            let Some(end_rel) = bytes[lt + 4..].windows(3).position(|w| w == b"-->") else {
                return false;
            };
            pos = lt + 4 + end_rel + 3;
            continue;
        }
        if bytes[lt..].starts_with(b"<![CDATA[") {
            let Some(end_rel) = bytes[lt + 9..].windows(3).position(|w| w == b"]]>") else {
                return false;
            };
            pos = lt + 9 + end_rel + 3;
            continue;
        }
        if bytes[lt..].starts_with(b"<BLOC_TEXTUEL") {
            let close_tag = b"</BLOC_TEXTUEL>";
            let Some(end_rel) = bytes[lt + 13..]
                .windows(close_tag.len())
                .position(|w| w == close_tag)
            else {
                return false;
            };
            pos = lt + 13 + end_rel + close_tag.len();
            continue;
        }
        if !bytes[lt..].starts_with(b"<SCT") {
            pos = lt + 1;
            continue;
        }
        let after_tag = lt + 4;
        if after_tag >= bytes.len() {
            return false;
        }
        let delim = bytes[after_tag];
        if delim != b' ' && delim != b'>' && delim != b'\t' && delim != b'\n' && delim != b'\r' {
            pos = after_tag;
            continue;
        }
        let Some(close_rel) = bytes[after_tag..].iter().position(|&b| b == b'>') else {
            return false;
        };
        let mut body_start = after_tag + close_rel + 1;
        while body_start < bytes.len() && bytes[body_start].is_ascii_whitespace() {
            body_start += 1;
        }
        if bytes[body_start..].starts_with(b"19-") {
            return true;
        }
        pos = body_start;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_legi_tax_codes_and_paths() {
        assert!(is_tax_legi_parent(Some("LEGITEXT000006069577")));
        assert!(is_tax_legi_parent(Some("LEGITEXT000006069583")));
        assert!(is_tax_legi_parent(Some("LEGITEXT000044595989")));
        assert!(!is_tax_legi_parent(Some("LEGITEXT000006072026")));
        assert!(!is_tax_legi_parent(None));

        assert!(is_tax_legi_archive_path(
            "legi/global/code_et_TNC_en_vigueur/code_en_vigueur/LEGI/TEXT/00/00/06/06/95/LEGITEXT000006069577/article/LEGI/ARTI/00/00/06/30/40/LEGIARTI000006304057.xml"
        ));
        assert!(!is_tax_legi_archive_path(
            "legi/global/code_et_TNC_non_vigueur/TNC_non_vigueur/JORF/TEXT/00/00/00/54/66/JORFTEXT000000546652/article/LEGI/ARTI/00/00/06/85/03/LEGIARTI000006850357.xml"
        ));
        assert!(!is_tax_legi_archive_path(
            "legi/global/code_et_TNC_en_vigueur/code_en_vigueur/LEGI/TEXT/00/00/06/07/20/LEGITEXT000006072026/article/LEGIARTI1.xml"
        ));
        assert!(!is_tax_legi_archive_path(
            "LEGITEXT000006072026/article/LEGIARTI1.xml"
        ));
        assert!(!is_tax_legi_archive_path(
            "JORFTEXT000000546652/article/LEGIARTI1.xml"
        ));
        assert!(is_tax_legi_archive_path("LEGIARTI000006304057.xml"));
    }

    #[test]
    fn filters_jade_tax_decisions_by_sct_19() {
        let tax = br#"<SOMMAIRE><SCT ID="1A" TYPE="PRINCIPAL">19-04-02-01 CONTRIBUTIONS ET TAXES.</SCT></SOMMAIRE>"#;
        let tax_ws = br#"<SOMMAIRE><SCT>  19-01-01 GENERALITES.</SCT></SOMMAIRE>"#;
        let non_tax =
            br#"<SOMMAIRE><SCT ID="8A" TYPE="PRINCIPAL">30-02-05 ENSEIGNEMENT.</SCT></SOMMAIRE>"#;
        let mention_only = br#"<BLOC_TEXTUEL><CONTENU>19-04-02-01</CONTENU></BLOC_TEXTUEL>"#;
        let dila_order = br#"<TEXTE_JURI_ADMIN><TEXTE><BLOC_TEXTUEL><CONTENU>Vu la requete...</CONTENU></BLOC_TEXTUEL><SOMMAIRE><SCT ID="8AA" TYPE="PRINCIPAL">19-01-05-02-03 CONTRIBUTIONS ET TAXES.</SCT></SOMMAIRE></TEXTE></TEXTE_JURI_ADMIN>"#;
        let fake_in_body = br#"<BLOC_TEXTUEL><CONTENU><SCT>19-01</SCT></CONTENU></BLOC_TEXTUEL><SOMMAIRE><SCT>30-01</SCT></SOMMAIRE>"#;
        let fake_in_comment = br#"<SOMMAIRE><!-- <SCT>19-01</SCT> --><SCT>30-01</SCT></SOMMAIRE>"#;
        let fake_in_cdata = br#"<SOMMAIRE><![CDATA[<SCT>19-01</SCT>]]><SCT>30-01</SCT></SOMMAIRE>"#;
        assert!(is_tax_jade_xml(tax));
        assert!(is_tax_jade_xml(tax_ws));
        assert!(is_tax_jade_xml(dila_order));
        assert!(!is_tax_jade_xml(non_tax));
        assert!(!is_tax_jade_xml(mention_only));
        assert!(!is_tax_jade_xml(fake_in_body));
        assert!(!is_tax_jade_xml(fake_in_comment));
        assert!(!is_tax_jade_xml(fake_in_cdata));
    }
}
