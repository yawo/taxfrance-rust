//! Streaming JADE administrative-jurisprudence parser.
//!
//! JADE members are `CETATEXT` decision texts with root element
//! `TEXTE_JURI_ADMIN`. Field mapping follows the Python parity oracle
//! (`files_processing.py`): scalar metadata is captured by element local
//! name at any depth with first-occurrence-wins semantics (matching
//! ElementTree's `.//` lookup), the body is the first `CONTENU` under
//! `BLOC_TEXTUEL` (never the `CITATION_JP/CONTENU` citation block), and every
//! `ANA` analysis block is captured.
//!
//! Unlike the Python baseline — which replaces the body with `ANA` material
//! whenever an abstract exists — the body is always preserved when present,
//! and abstract and body are stored as **independent** text units
//! (`jade_abstract`, `jade_body`). That body-loss fix is the intentional,
//! versioned M2 change recorded by `JADE_NORMALIZER_VERSION`. The warning
//! `JADE_BODY_OMITTED` is emitted only for members that lack a body, never
//! because an abstract exists.
//!
//! Normalization (versioned by `JADE_NORMALIZER_VERSION`):
//! - scalar fields are whitespace-collapsed (`clean_inline`);
//! - `ANA` blocks are outer-trimmed and joined with `\n` in document order;
//! - the body keeps `<br/>`/`<p>` paragraph boundaries and is line-normalized
//!   like the LEGI body.
//!
//! Temporal semantics: a decision declares no validity interval, so the
//! version is `ValidityState::Unknown` with `DATE_DEC` preserved as
//! `publication_date` and raw metadata. `version_key` is the raw decision
//! date (or `undated`), never a guessed interval. Python's legacy chunk
//! context `title + "\n" + text` is represented by `title_context` plus the
//! indexed document title rather than by mutating chunk text.

use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, Utc};
use frenchadmin_domain::{
    Corpus, LegalDocument, LegalVersion, Sha256Digest, SourceArtifact, TextUnit, ValidityState,
    document_content_digest, document_id, unit_content_digest, unit_id, version_content_digest,
    version_id,
};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::chunker::{ChunkSpec, chunk_unit};
use crate::legi::{
    check_attributes, check_encoding_declaration, clean_inline, current_path, decode_reference,
    local_name, normalize_block,
};
use crate::limits::ParseLimits;
use crate::{ParseError, ParseReport, ParseWarning, ParsedDocument};

pub const JADE_NORMALIZER_VERSION: &str = "m2-jade-v1";

/// Scalar elements captured by local name anywhere in the member, first
/// occurrence wins (Python reads the same fields with `.//` lookups).
const SCALAR_FIELDS: [&str; 20] = [
    "ID",
    "ANCIEN_ID",
    "ORIGINE",
    "URL",
    "NATURE",
    "TITRE",
    "DATE_DEC",
    "JURIDICTION",
    "NUMERO",
    "SOLUTION",
    "FORMATION",
    "TYPE_REC",
    "PUBLI_RECUEIL",
    "DEMANDEUR",
    "DEFENDEUR",
    "PRESIDENT",
    "AVOCATS",
    "RAPPORTEUR",
    "COMMISSAIRE_GVT",
    "ECLI",
];

#[derive(Clone, Debug, Default)]
struct ScalarCapture {
    element: String,
    depth: usize,
    buffer: String,
}

#[derive(Clone, Debug, Default)]
struct BlockCapture {
    depth: usize,
    buffer: String,
}

#[derive(Default)]
struct JadeState {
    /// (element name, cleaned value); the first occurrence of a name is kept
    /// even when empty, mirroring ElementTree's first-match semantics.
    scalars: Vec<(String, String)>,
    capture: Option<ScalarCapture>,
    body: Option<BlockCapture>,
    body_text: Option<String>,
    body_element_path: Option<String>,
    ana: Option<BlockCapture>,
    ana_texts: Vec<String>,
    ana_element_path: Option<String>,
    text_bytes: u64,
    node_text_bytes: u64,
}

impl JadeState {
    fn scalar(&self, name: &str) -> Option<&str> {
        self.scalars
            .iter()
            .find(|(element, _)| element == name)
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    }

    fn scalar_present(&self, name: &str) -> bool {
        self.scalars.iter().any(|(element, _)| element == name)
    }
}

pub fn parse_jade_member(
    bytes: &[u8],
    source_path: &str,
    artifact: &SourceArtifact,
    retrieved_at: DateTime<Utc>,
    chunk_spec: &ChunkSpec,
    limits: &ParseLimits,
) -> Result<ParseReport, ParseError> {
    if bytes.len() as u64 > limits.max_member_bytes {
        return Err(ParseError::LimitExceeded {
            limit: "member bytes",
            value: bytes.len() as u64,
            max: limits.max_member_bytes,
        });
    }
    let xml = std::str::from_utf8(bytes)?;
    check_encoding_declaration(xml)?;
    let member_digest = Sha256Digest::of_bytes(bytes);

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let started = Instant::now();
    let max_wall_time = Duration::from_millis(limits.max_wall_time_ms);
    let mut state = JadeState::default();
    let mut stack: Vec<String> = Vec::new();
    let mut warnings = Vec::new();
    let mut buffer = Vec::new();

    loop {
        if started.elapsed() >= max_wall_time {
            return Err(ParseError::LimitExceeded {
                limit: "parser wall time ms",
                value: started.elapsed().as_millis() as u64,
                max: limits.max_wall_time_ms,
            });
        }
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|error| ParseError::Xml(error.to_string()))?;

        match event {
            Event::Start(ref element) => {
                let name = local_name(element.name().as_ref());
                if stack.len() + 1 > limits.max_depth {
                    return Err(ParseError::LimitExceeded {
                        limit: "element depth",
                        value: (stack.len() + 1) as u64,
                        max: limits.max_depth as u64,
                    });
                }
                check_attributes(element, limits)?;
                state.node_text_bytes = 0;

                if state.body.is_some() || state.ana.is_some() {
                    // Inside a block capture only paragraph breaks matter;
                    // nested markup text is preserved by the Text events.
                    if name == "br" || name == "p" {
                        if let Some(body) = state.body.as_mut() {
                            body.buffer.push('\n');
                        }
                        if let Some(ana) = state.ana.as_mut() {
                            ana.buffer.push('\n');
                        }
                    }
                } else if name == "CONTENU"
                    && stack.iter().any(|entry| entry == "BLOC_TEXTUEL")
                    && state.body_text.is_none()
                {
                    state.body_element_path = Some(current_path(&stack, &name));
                    state.body = Some(BlockCapture {
                        depth: stack.len() + 1,
                        buffer: String::new(),
                    });
                } else if name == "ANA" {
                    if state.ana_element_path.is_none() {
                        state.ana_element_path = Some(current_path(&stack, &name));
                    }
                    state.ana = Some(BlockCapture {
                        depth: stack.len() + 1,
                        buffer: String::new(),
                    });
                } else if SCALAR_FIELDS.contains(&name.as_str())
                    && !state.scalar_present(&name)
                    && state.capture.is_none()
                {
                    state.capture = Some(ScalarCapture {
                        element: name.clone(),
                        depth: stack.len() + 1,
                        buffer: String::new(),
                    });
                }

                stack.push(name);
            }
            Event::Empty(ref element) => {
                let name = local_name(element.name().as_ref());
                if stack.len() + 1 > limits.max_depth {
                    return Err(ParseError::LimitExceeded {
                        limit: "element depth",
                        value: (stack.len() + 1) as u64,
                        max: limits.max_depth as u64,
                    });
                }
                check_attributes(element, limits)?;
                state.node_text_bytes = 0;
                if (state.body.is_some() || state.ana.is_some()) && (name == "br" || name == "p") {
                    if let Some(body) = state.body.as_mut() {
                        body.buffer.push('\n');
                    }
                    if let Some(ana) = state.ana.as_mut() {
                        ana.buffer.push('\n');
                    }
                }
            }
            Event::Text(ref text) => {
                let value: &str = text.as_ref();
                account_text(&mut state, value.len(), limits)?;
                append_text(&mut state, value);
            }
            Event::GeneralRef(ref reference) => {
                let decoded = decode_reference(reference)?;
                account_text(&mut state, decoded.len(), limits)?;
                append_text(&mut state, &decoded);
            }
            Event::CData(ref cdata) => {
                let value: &str = cdata.as_ref();
                account_text(&mut state, value.len(), limits)?;
                append_text(&mut state, value);
            }
            Event::End(ref element) => {
                let name = local_name(element.name().as_ref());
                let depth = stack.len();
                state.node_text_bytes = 0;

                if let Some(body) = state.body.take() {
                    if name == "CONTENU" && depth == body.depth {
                        state.body_text = Some(body.buffer);
                    } else {
                        state.body = Some(body);
                    }
                } else if let Some(ana) = state.ana.take() {
                    if name == "ANA" && depth == ana.depth {
                        let trimmed = ana.buffer.trim();
                        if !trimmed.is_empty() {
                            state.ana_texts.push(trimmed.to_owned());
                        }
                    } else {
                        state.ana = Some(ana);
                    }
                } else if let Some(capture) = state.capture.take() {
                    if name == capture.element && depth == capture.depth {
                        state
                            .scalars
                            .push((capture.element, clean_inline(&capture.buffer)));
                    } else {
                        state.capture = Some(capture);
                    }
                }

                let popped = stack.pop();
                if popped.as_deref() != Some(name.as_str()) {
                    return Err(ParseError::Xml(format!("mismatched closing tag </{name}>")));
                }
            }
            Event::Eof => break,
            _ => {}
        }

        buffer.clear();
    }

    if state.body.is_some() || state.ana.is_some() || state.capture.is_some() {
        return Err(ParseError::Xml("unclosed JADE content element".to_owned()));
    }

    let Some(id) = state.scalar("ID").map(str::to_owned) else {
        return Err(ParseError::MissingField("META_COMMUN/ID"));
    };
    let parsed = finalize_decision(
        state,
        id,
        source_path,
        member_digest,
        artifact,
        retrieved_at,
        chunk_spec,
        &mut warnings,
    )?;

    Ok(ParseReport {
        source_path: source_path.to_owned(),
        member_digest,
        documents: vec![parsed],
        warnings,
    })
}

#[allow(clippy::too_many_arguments)]
fn finalize_decision(
    state: JadeState,
    id: String,
    source_path: &str,
    member_digest: Sha256Digest,
    artifact: &SourceArtifact,
    retrieved_at: DateTime<Utc>,
    chunk_spec: &ChunkSpec,
    warnings: &mut Vec<ParseWarning>,
) -> Result<ParsedDocument, ParseError> {
    let nature = state
        .scalar("NATURE")
        .map(str::to_owned)
        .unwrap_or_else(|| "Texte".to_owned());
    let title = state.scalar("TITRE").map(str::to_owned);
    let solution = state.scalar("SOLUTION");
    let raw_date = state.scalar("DATE_DEC").map(str::to_owned);
    let publication_date = raw_date
        .as_deref()
        .and_then(|value| NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").ok());
    let version_key = raw_date
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("undated")
        .to_owned();
    let status = solution
        .map(str::to_owned)
        .unwrap_or_else(|| "UNKNOWN".to_owned());

    let abstract_text = if state.ana_texts.is_empty() {
        None
    } else {
        Some(state.ana_texts.join("\n"))
    };
    let body_text = state
        .body_text
        .as_deref()
        .map(normalize_block)
        .filter(|value| !value.is_empty());
    if body_text.is_none() {
        warnings.push(ParseWarning {
            code: "JADE_BODY_OMITTED".to_owned(),
            message: format!(
                "decision {id} has no BLOC_TEXTUEL/CONTENU body; only abstract material, if any, is stored"
            ),
        });
    }

    let raw_metadata = serde_json::json!({
        "source_path": source_path,
        "meta_commun": {
            "id": id,
            "ancien_id": state.scalar("ANCIEN_ID"),
            "origine": state.scalar("ORIGINE"),
            "url": state.scalar("URL"),
            "nature": nature,
        },
        "meta_juri": {
            "date_dec": raw_date,
            "juridiction": state.scalar("JURIDICTION"),
            "numero": state.scalar("NUMERO"),
            "solution": solution,
        },
        "meta_juri_admin": {
            "formation": state.scalar("FORMATION"),
            "type_rec": state.scalar("TYPE_REC"),
            "publi_recueil": state.scalar("PUBLI_RECUEIL"),
            "demandeur": state.scalar("DEMANDEUR"),
            "defendeur": state.scalar("DEFENDEUR"),
            "president": state.scalar("PRESIDENT"),
            "avocats": state.scalar("AVOCATS"),
            "rapporteur": state.scalar("RAPPORTEUR"),
            "commissaire_gvt": state.scalar("COMMISSAIRE_GVT"),
            "ecli": state.scalar("ECLI"),
        },
        "ana_count": state.ana_texts.len(),
        "titre": title,
    });
    // Member path is provenance for the version/unit records only, exactly as
    // in the LEGI parser, so re-ingesting under another key is an exact
    // document duplicate rather than a conflicting rewrite.
    let mut document_raw_metadata = raw_metadata.clone();
    if let Some(object) = document_raw_metadata.as_object_mut() {
        object.remove("source_path");
    }

    let document_digest =
        document_content_digest(Corpus::Jade, &id, &nature, None, title.as_deref(), None);
    let doc_id = document_id(Corpus::Jade, &id);

    let version_digest = version_content_digest(
        doc_id,
        &version_key,
        None,
        None,
        ValidityState::Unknown,
        publication_date,
        &status,
        &artifact.artifact_id,
        &raw_metadata,
    );
    let ver_id = version_id(doc_id, &version_key, version_digest);

    let document = LegalDocument {
        document_id: doc_id,
        corpus: Corpus::Jade,
        source_id: id.clone(),
        document_kind: nature,
        parent_source_id: None,
        title: title.clone(),
        // The official Légifrance URL scheme for JADE identifiers is not yet
        // verified; canonical_uri stays absent rather than guessed. Adding it
        // later is a documented identity-changing decision.
        canonical_uri: None,
        raw_metadata: document_raw_metadata,
        first_seen_at: retrieved_at,
        content_digest: document_digest,
    };

    let version = LegalVersion {
        version_id: ver_id,
        document_id: doc_id,
        version_key: version_key.clone(),
        valid_from: None,
        valid_to: None,
        validity_state: ValidityState::Unknown,
        publication_date,
        status,
        source_artifact_id: artifact.artifact_id.clone(),
        content_digest: version_digest,
        raw_metadata: raw_metadata.clone(),
    };

    let title_context = title.filter(|value| !value.is_empty());
    let mut units = Vec::new();
    let mut chunks = Vec::new();
    for (unit_kind, ordinal, element_path, display_text) in [
        (
            "jade_abstract",
            1_u32,
            state
                .ana_element_path
                .clone()
                .unwrap_or_else(|| "ANA".to_owned()),
            abstract_text,
        ),
        (
            "jade_body",
            1_u32,
            state
                .body_element_path
                .clone()
                .unwrap_or_else(|| "BLOC_TEXTUEL/CONTENU".to_owned()),
            body_text,
        ),
    ] {
        let Some(display_text) = display_text else {
            continue;
        };
        if display_text.trim().is_empty() {
            continue;
        }
        let unit_digest = unit_content_digest(
            unit_kind,
            ordinal,
            source_path,
            &element_path,
            member_digest,
            &display_text,
            JADE_NORMALIZER_VERSION,
        );
        let uid = unit_id(ver_id, unit_kind, ordinal, unit_digest);
        let unit = TextUnit {
            unit_id: uid,
            version_id: Some(ver_id),
            document_id: doc_id,
            unit_kind: unit_kind.to_owned(),
            ordinal,
            source_path: source_path.to_owned(),
            source_element_path: element_path,
            source_member_digest: member_digest,
            raw_start: None,
            raw_end: None,
            title_context: title_context.clone(),
            raw_text: Some(display_text.clone()),
            display_text,
            content_digest: unit_digest,
            normalizer_version: JADE_NORMALIZER_VERSION.to_owned(),
        };
        chunks.extend(chunk_unit(uid, &unit.display_text, chunk_spec)?);
        units.push(unit);
    }

    Ok(ParsedDocument {
        document,
        version,
        units,
        chunks,
    })
}

fn account_text(
    state: &mut JadeState,
    bytes: usize,
    limits: &ParseLimits,
) -> Result<(), ParseError> {
    state.node_text_bytes = state.node_text_bytes.saturating_add(bytes as u64);
    if state.node_text_bytes > limits.max_text_node_bytes as u64 {
        return Err(ParseError::LimitExceeded {
            limit: "text node bytes",
            value: state.node_text_bytes,
            max: limits.max_text_node_bytes as u64,
        });
    }
    state.text_bytes = state.text_bytes.saturating_add(bytes as u64);
    if state.text_bytes > limits.max_total_text_bytes as u64 {
        return Err(ParseError::LimitExceeded {
            limit: "total text bytes",
            value: state.text_bytes,
            max: limits.max_total_text_bytes as u64,
        });
    }
    Ok(())
}

fn append_text(state: &mut JadeState, value: &str) {
    if let Some(body) = state.body.as_mut() {
        body.buffer.push_str(value);
    } else if let Some(ana) = state.ana.as_mut() {
        ana.buffer.push_str(value);
    } else if let Some(capture) = state.capture.as_mut() {
        capture.buffer.push_str(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frenchadmin_domain::ArtifactId;

    fn artifact() -> SourceArtifact {
        SourceArtifact {
            artifact_id: ArtifactId("sha256:test".into()),
            corpus: Corpus::Jade,
            source_key: "fixture.xml".into(),
            source_url: "https://example.invalid/fixture.xml".into(),
            source_digest: None,
            sha256: Sha256Digest::of_bytes(b"fixture"),
            byte_length: 0,
            retrieved_at: Utc::now(),
            source_published_at: None,
            license_id: "test".into(),
            local_path: "fixture.xml".into(),
        }
    }

    fn parse(xml: &[u8], name: &str) -> Result<ParseReport, ParseError> {
        parse_jade_member(
            xml,
            name,
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
    }

    #[test]
    fn parses_golden_fixture_with_independent_abstract_and_body() {
        let bytes = include_bytes!("../../../fixtures/jade/CETATEXT000054993130.xml");
        let report = parse(bytes, "CETATEXT000054993130.xml").unwrap();
        assert_eq!(report.documents.len(), 1);
        let parsed = &report.documents[0];
        assert_eq!(parsed.document.source_id, "CETATEXT000054993130");
        assert_eq!(parsed.document.document_kind, "Texte");
        assert_eq!(
            parsed.document.title.as_deref(),
            Some("Conseil d'État, 4ème et 1ère chambres réunies, 16/10/2026, 507262")
        );
        assert_eq!(parsed.version.status, "Rejet");
        assert_eq!(parsed.version.validity_state, ValidityState::Unknown);
        assert_eq!(
            parsed.version.publication_date,
            NaiveDate::from_ymd_opt(2026, 10, 16)
        );
        assert_eq!(parsed.version.version_key, "2026-10-16");
        assert_eq!(
            parsed.document.raw_metadata["meta_commun"]["ancien_id"],
            "JG_L_2026_10_000000507262"
        );
        assert_eq!(
            parsed.document.raw_metadata["meta_juri"]["juridiction"],
            "Conseil d'État"
        );
        assert_eq!(
            parsed.document.raw_metadata["meta_juri_admin"]["formation"],
            "4ème et 1ère chambres réunies"
        );
        assert!(
            parsed.document.raw_metadata["meta_juri_admin"]["ecli"]
                .as_str()
                .unwrap()
                .starts_with("ECLI:FR:CECHR:")
        );
        assert!(parsed.document.raw_metadata.get("source_path").is_none());
        assert_eq!(
            parsed.version.raw_metadata["source_path"],
            "CETATEXT000054993130.xml"
        );

        // The M2 body-loss fix: abstract and body are both stored, independently.
        assert_eq!(parsed.units.len(), 2);
        let kinds: Vec<&str> = parsed
            .units
            .iter()
            .map(|unit| unit.unit_kind.as_str())
            .collect();
        assert_eq!(kinds, vec!["jade_abstract", "jade_body"]);
        let abstract_unit = &parsed.units[0];
        let body_unit = &parsed.units[1];
        assert_eq!(
            abstract_unit.source_element_path,
            "TEXTE_JURI_ADMIN/TEXTE/SOMMAIRE/ANA"
        );
        assert_eq!(
            body_unit.source_element_path,
            "TEXTE_JURI_ADMIN/TEXTE/BLOC_TEXTUEL/CONTENU"
        );
        assert!(
            abstract_unit
                .display_text
                .contains("Il résulte des articles L. 713-1")
        );
        assert!(body_unit.display_text.contains("Vu la procédure suivante"));
        assert!(
            !body_unit.display_text.contains("[RJ1]"),
            "CITATION_JP content leaked into the body: {}",
            &body_unit.display_text[..80.min(body_unit.display_text.len())]
        );
        assert!(
            !abstract_unit
                .display_text
                .contains("Vu la procédure suivante")
        );
        assert_eq!(abstract_unit.title_context, parsed.document.title);
        assert_eq!(body_unit.title_context, parsed.document.title);
        assert_eq!(abstract_unit.normalizer_version, JADE_NORMALIZER_VERSION);
        assert!(!parsed.chunks.is_empty());
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    }

    #[test]
    fn body_only_member_keeps_body_without_warning() {
        let bytes = include_bytes!("../../../fixtures/jade/CETATEXT000054987858.xml");
        let report = parse(bytes, "CETATEXT000054987858.xml").unwrap();
        let parsed = &report.documents[0];
        assert_eq!(parsed.units.len(), 1);
        assert_eq!(parsed.units[0].unit_kind, "jade_body");
        assert!(parsed.units[0].display_text.contains("Considérant"));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(
            parsed.version.raw_metadata["ana_count"],
            serde_json::json!(0)
        );
    }

    #[test]
    fn ana_only_member_preserves_abstract_and_warns_body_omitted() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<TEXTE_JURI_ADMIN>
  <META><META_COMMUN><ID>CETATEXTTESTANAONLY</ID><NATURE>Texte</NATURE></META_COMMUN></META>
  <TEXTE>
    <SOMMAIRE><ANA ID="9A">Analyse de la décision.</ANA></SOMMAIRE>
  </TEXTE>
</TEXTE_JURI_ADMIN>"#;
        let report = parse(xml.as_bytes(), "ana-only.xml").unwrap();
        let parsed = &report.documents[0];
        assert_eq!(parsed.units.len(), 1);
        assert_eq!(parsed.units[0].unit_kind, "jade_abstract");
        assert_eq!(parsed.units[0].display_text, "Analyse de la décision.");
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(report.warnings[0].code, "JADE_BODY_OMITTED");
    }

    #[test]
    fn missing_id_is_rejected() {
        let xml = r#"<TEXTE_JURI_ADMIN><META><META_COMMUN><NATURE>Texte</NATURE></META_COMMUN></META></TEXTE_JURI_ADMIN>"#;
        let error = parse(xml.as_bytes(), "no-id.xml").unwrap_err();
        assert!(
            matches!(error, ParseError::MissingField("META_COMMUN/ID")),
            "{error}"
        );
        assert_eq!(error.code(), "MISSING_FIELD");
    }

    #[test]
    fn malformed_decision_date_is_preserved_not_parsed() {
        let xml = r#"<TEXTE_JURI_ADMIN>
          <META><META_COMMUN><ID>CETATEXTTESTBADDATE</ID><NATURE>Texte</NATURE></META_COMMUN>
          <META_SPEC><META_JURI><TITRE>Test</TITRE><DATE_DEC>2026-13-45</DATE_DEC><SOLUTION>Rejet</SOLUTION></META_JURI></META_SPEC></META>
        </TEXTE_JURI_ADMIN>"#;
        let report = parse(xml.as_bytes(), "bad-date.xml").unwrap();
        let parsed = &report.documents[0];
        assert_eq!(parsed.version.publication_date, None);
        assert_eq!(parsed.version.version_key, "2026-13-45");
        assert_eq!(
            parsed.version.raw_metadata["meta_juri"]["date_dec"],
            "2026-13-45"
        );
        assert_eq!(parsed.version.validity_state, ValidityState::Unknown);
    }

    #[test]
    fn missing_date_uses_undated_version_key() {
        let xml = r#"<TEXTE_JURI_ADMIN>
          <META><META_COMMUN><ID>CETATEXTTESTNODATE</ID></META_COMMUN>
          <META_SPEC><META_JURI><SOLUTION>Rejet</SOLUTION></META_JURI></META_SPEC></META>
        </TEXTE_JURI_ADMIN>"#;
        let report = parse(xml.as_bytes(), "no-date.xml").unwrap();
        let parsed = &report.documents[0];
        assert_eq!(parsed.version.version_key, "undated");
        assert_eq!(parsed.version.publication_date, None);
        assert_eq!(parsed.document.document_kind, "Texte");
        assert_eq!(parsed.version.status, "Rejet");
    }

    #[test]
    fn multiple_ana_blocks_are_concatenated_in_document_order() {
        let xml = r#"<TEXTE_JURI_ADMIN>
          <META><META_COMMUN><ID>CETATEXTTESTMULTIANA</ID></META_COMMUN></META>
          <TEXTE>
            <SOMMAIRE>
              <ANA>Premier point d'analyse.</ANA>
              <ANA>Deuxième point d'analyse.</ANA>
            </SOMMAIRE>
            <BLOC_TEXTUEL><CONTENU><p>Corps de la décision.</p></CONTENU></BLOC_TEXTUEL>
          </TEXTE>
        </TEXTE_JURI_ADMIN>"#;
        let report = parse(xml.as_bytes(), "multi-ana.xml").unwrap();
        let parsed = &report.documents[0];
        assert_eq!(parsed.units.len(), 2);
        assert_eq!(
            parsed.units[0].display_text,
            "Premier point d'analyse.\nDeuxième point d'analyse."
        );
        assert_eq!(
            parsed.version.raw_metadata["ana_count"],
            serde_json::json!(2)
        );
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn first_occurrence_of_scalar_fields_wins() {
        let xml = r#"<TEXTE_JURI_ADMIN>
          <META><META_COMMUN><ID>CETATEXTTESTFIRST</ID><TITRE>Premier titre</TITRE></META_COMMUN></META>
          <TEXTE><BLOC_TEXTUEL><CONTENU><TITRE>Second titre</TITRE>Corps.</CONTENU></BLOC_TEXTUEL></TEXTE>
        </TEXTE_JURI_ADMIN>"#;
        let report = parse(xml.as_bytes(), "first-wins.xml").unwrap();
        let parsed = &report.documents[0];
        assert_eq!(parsed.document.title.as_deref(), Some("Premier titre"));
        // Text inside the body stays part of the body text.
        assert!(parsed.units[0].display_text.contains("Second titre"));
    }

    #[test]
    fn entities_and_french_text_are_preserved() {
        let xml = r#"<TEXTE_JURI_ADMIN>
          <META><META_COMMUN><ID>CETATEXTTESTENTITIES</ID></META_COMMUN></META>
          <TEXTE>
            <SOMMAIRE><ANA>Articles L. 80 A &amp; L. 238 bis &#233;valu&#xE9;s.</ANA></SOMMAIRE>
            <BLOC_TEXTUEL><CONTENU><p>Décision "motivée".</p></CONTENU></BLOC_TEXTUEL>
          </TEXTE>
        </TEXTE_JURI_ADMIN>"#;
        let report = parse(xml.as_bytes(), "entities.xml").unwrap();
        let parsed = &report.documents[0];
        assert!(
            parsed.units[0]
                .display_text
                .contains("L. 80 A & L. 238 bis évalués"),
            "{:?}",
            parsed.units[0].display_text
        );
        assert!(
            parsed.units[1]
                .display_text
                .contains("Décision \"motivée\"."),
            "{:?}",
            parsed.units[1].display_text
        );
    }

    #[test]
    fn enforces_text_node_limit() {
        let xml = r#"<TEXTE_JURI_ADMIN>
          <META><META_COMMUN><ID>CETATEXTTESTLIMIT</ID></META_COMMUN></META>
          <TEXTE><BLOC_TEXTUEL><CONTENU>123456789</CONTENU></BLOC_TEXTUEL></TEXTE>
        </TEXTE_JURI_ADMIN>"#;
        let limits = ParseLimits {
            max_text_node_bytes: 4,
            ..ParseLimits::default()
        };
        let error = parse_jade_member(
            xml.as_bytes(),
            "limit.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &limits,
        )
        .unwrap_err();
        assert!(
            matches!(
                error,
                ParseError::LimitExceeded {
                    limit: "text node bytes",
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn citation_block_is_never_stored_as_body() {
        let xml = r#"<TEXTE_JURI_ADMIN>
          <META><META_COMMUN><ID>CETATEXTTESTCITATION</ID></META_COMMUN></META>
          <TEXTE>
            <CITATION_JP><CONTENU>[RJ1] Citation uniquement.</CONTENU></CITATION_JP>
          </TEXTE>
        </TEXTE_JURI_ADMIN>"#;
        let report = parse(xml.as_bytes(), "citation-only.xml").unwrap();
        let parsed = &report.documents[0];
        assert!(parsed.units.is_empty());
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(report.warnings[0].code, "JADE_BODY_OMITTED");
    }
}
