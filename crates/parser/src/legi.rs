//! Streaming LEGI article parser.
//!
//! The parser reads DILA `ARTICLE` members with local-name matching so the
//! official namespace prefixes can change without breaking the mapping. It
//! preserves raw dates, source links and hierarchy metadata in `raw_metadata`
//! while producing the canonical document/version/text-unit records.

use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, Utc};
use frenchadmin_domain::{
    Corpus, LegalDocument, LegalVersion, SourceArtifact, TextUnit, ValidityState,
    document_content_digest, document_id, unit_content_digest, unit_id, version_content_digest,
    version_id,
};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde::{Deserialize, Serialize};

use crate::chunker::{ChunkSpec, chunk_unit};
use crate::limits::ParseLimits;
use crate::{ParseError, ParseReport, ParseWarning, ParsedDocument};

pub const LEGI_NORMALIZER_VERSION: &str = "m0-legi-v1";
const LEGI_END_SENTINEL: &str = "2999-01-01";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SourceLink {
    pub text_doc_id: Option<String>,
    pub text_signature_date: Option<String>,
    pub doc_id: Option<String>,
    pub category: Option<String>,
    pub nor: Option<String>,
    pub number: Option<String>,
    pub text_number: Option<String>,
    pub link_direction: Option<String>,
    pub link_type: Option<String>,
    pub title: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VersionLink {
    pub id: Option<String>,
    pub state: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub number: Option<String>,
    pub origin: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct TexteAttrs {
    cid: Option<String>,
    ministere: Option<String>,
    nature: Option<String>,
    date_publi: Option<String>,
    date_signature: Option<String>,
    nor: Option<String>,
    num: Option<String>,
    num_parution_jo: Option<String>,
    autorite: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TitleText {
    text: String,
    short: Option<String>,
    id_txt: Option<String>,
    start: Option<String>,
    end: Option<String>,
}

#[derive(Clone, Debug)]
enum CaptureKind {
    Id,
    AncienId,
    Origine,
    Url,
    Nature,
    Num,
    Etat,
    DateDebut,
    DateFin,
    Type,
    Subtitle,
    TitleText,
    LinkText,
}

#[derive(Clone, Debug)]
struct Capture {
    element: String,
    depth: usize,
    kind: CaptureKind,
    buffer: String,
}

#[derive(Default)]
struct LegiState {
    id: Option<String>,
    ancien_id: Option<String>,
    origine: Option<String>,
    url: Option<String>,
    nature: Option<String>,
    num: Option<String>,
    etat: Option<String>,
    date_debut: Option<String>,
    date_fin: Option<String>,
    article_type: Option<String>,
    texte: TexteAttrs,
    titles: Vec<TitleText>,
    subtitles: Vec<String>,
    nota: String,
    body: String,
    links: Vec<SourceLink>,
    versions: Vec<VersionLink>,
    body_mode: bool,
    nota_mode: bool,
    text_bytes: u64,
    node_text_bytes: u64,
    capture: Option<Capture>,
    pending_title: Option<TitleText>,
    pending_link: Option<SourceLink>,
}

pub fn parse_legi_member(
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
    let member_digest = frenchadmin_domain::Sha256Digest::of_bytes(bytes);

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let started = Instant::now();
    let max_wall_time = Duration::from_millis(limits.max_wall_time_ms);
    let mut document_count = 0usize;
    let mut stack: Vec<String> = Vec::new();
    let mut state: Option<LegiState> = None;
    let mut carried_text_bytes = 0u64;
    let mut documents = Vec::new();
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
                if name == "ARTICLE" {
                    document_count += 1;
                    if document_count > limits.max_documents {
                        return Err(ParseError::LimitExceeded {
                            limit: "document count",
                            value: document_count as u64,
                            max: limits.max_documents as u64,
                        });
                    }
                }
                let path = current_path(&stack, &name);
                check_attributes(element, limits)?;

                let top_level_article = stack.is_empty() && name == "ARTICLE";
                if top_level_article {
                    state = Some(LegiState {
                        text_bytes: carried_text_bytes,
                        ..LegiState::default()
                    });
                }

                if let Some(current) = state.as_mut() {
                    current.node_text_bytes = 0;

                    if path == "ARTICLE/CONTEXTE/TEXTE" {
                        current.texte = read_texte_attrs(element, &reader)?;
                    }

                    if current.capture.is_none()
                        && let Some(kind) = capture_kind(&path)
                    {
                        current.capture = Some(Capture {
                            element: name.clone(),
                            depth: stack.len() + 1,
                            kind,
                            buffer: String::new(),
                        });
                    }

                    if is_titre_txt_path(&path) {
                        current.pending_title = Some(TitleText {
                            text: String::new(),
                            short: attribute(element, &reader, "c_titre_court")?,
                            id_txt: attribute(element, &reader, "id_txt")?,
                            start: attribute(element, &reader, "debut")?,
                            end: attribute(element, &reader, "fin")?,
                        });
                    }

                    if path == "ARTICLE/LIENS/LIEN" {
                        current.pending_link = Some(read_link(element, &reader)?);
                    }

                    if path == "ARTICLE/BLOC_TEXTUEL/CONTENU" {
                        current.body_mode = true;
                        current.body.push('\n');
                    } else if path == "ARTICLE/NOTA/CONTENU" {
                        current.nota_mode = true;
                        current.nota.push('\n');
                    } else if current.body_mode && name == "p" {
                        current.body.push('\n');
                    } else if current.nota_mode && name == "p" {
                        current.nota.push('\n');
                    }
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
                if name == "ARTICLE" {
                    document_count += 1;
                    if document_count > limits.max_documents {
                        return Err(ParseError::LimitExceeded {
                            limit: "document count",
                            value: document_count as u64,
                            max: limits.max_documents as u64,
                        });
                    }
                    if stack.is_empty() {
                        return Err(ParseError::MissingField("META_COMMUN/ID"));
                    }
                }
                let path = current_path(&stack, &name);
                check_attributes(element, limits)?;

                if let Some(current) = state.as_mut() {
                    current.node_text_bytes = 0;

                    if current.body_mode && name == "br" {
                        current.body.push('\n');
                    }
                    if current.nota_mode && name == "br" {
                        current.nota.push('\n');
                    }

                    if path == "ARTICLE/LIENS/LIEN" {
                        current.links.push(read_link(element, &reader)?);
                    }

                    if path == "ARTICLE/VERSIONS/VERSION/LIEN_ART" {
                        current.versions.push(read_version_link(element, &reader)?);
                    }

                    if is_titre_txt_path(&path) {
                        current.titles.push(TitleText {
                            text: String::new(),
                            short: attribute(element, &reader, "c_titre_court")?,
                            id_txt: attribute(element, &reader, "id_txt")?,
                            start: attribute(element, &reader, "debut")?,
                            end: attribute(element, &reader, "fin")?,
                        });
                    }
                }
            }
            Event::Text(ref text) => {
                let value: &str = text.as_ref();
                if let Some(current) = state.as_mut() {
                    account_text(current, value.len(), limits)?;
                    append_text(current, value);
                }
            }
            Event::GeneralRef(ref reference) => {
                let decoded = decode_reference(reference)?;
                if let Some(current) = state.as_mut() {
                    account_text(current, decoded.len(), limits)?;
                    append_text(current, &decoded);
                }
            }
            Event::CData(ref cdata) => {
                let value: &str = cdata.as_ref();
                if let Some(current) = state.as_mut() {
                    account_text(current, value.len(), limits)?;
                    append_text(current, value);
                }
            }
            Event::End(ref element) => {
                let name = local_name(element.name().as_ref());
                let depth = stack.len();
                if let Some(current) = state.as_mut() {
                    let closing_path = stack.join("/");
                    if closing_path == "ARTICLE/BLOC_TEXTUEL/CONTENU" {
                        current.body_mode = false;
                    }
                    if closing_path == "ARTICLE/NOTA/CONTENU" {
                        current.nota_mode = false;
                    }

                    if let Some(capture) = current.capture.clone()
                        && capture.element == name
                        && capture.depth == depth
                    {
                        finalize_capture(current, capture)?;
                        current.capture = None;
                    }
                    current.node_text_bytes = 0;
                }

                let popped = stack.pop();
                if popped.as_deref() != Some(name.as_str()) {
                    return Err(ParseError::Xml(format!("mismatched closing tag </{name}>")));
                }

                if name == "ARTICLE"
                    && depth == 1
                    && let Some(finished) = state.take()
                {
                    carried_text_bytes = finished.text_bytes;
                    documents.push(finalize_article(
                        finished,
                        source_path,
                        artifact,
                        retrieved_at,
                        chunk_spec,
                        member_digest,
                        &mut warnings,
                    )?);
                }
            }
            Event::Eof => break,
            _ => {}
        }

        buffer.clear();
    }

    if state.is_some() {
        return Err(ParseError::Xml("unclosed ARTICLE element".to_owned()));
    }
    if documents.is_empty() {
        return Err(ParseError::MissingField("META_COMMUN/ID"));
    }

    Ok(ParseReport {
        source_path: source_path.to_owned(),
        member_digest,
        documents,
        warnings,
    })
}

fn append_text(state: &mut LegiState, value: &str) {
    if state.body_mode {
        state.body.push_str(value);
    } else if state.nota_mode {
        state.nota.push_str(value);
    } else if let Some(capture) = state.capture.as_mut() {
        capture.buffer.push_str(value);
    }
}

fn read_link(element: &BytesStart<'_>, reader: &Reader<&[u8]>) -> Result<SourceLink, ParseError> {
    Ok(SourceLink {
        text_doc_id: attribute(element, reader, "cidtexte")?,
        text_signature_date: attribute(element, reader, "datesignatexte")?,
        doc_id: attribute(element, reader, "id")?,
        category: attribute(element, reader, "naturetexte")?,
        nor: attribute(element, reader, "nortexte")?,
        number: attribute(element, reader, "num")?,
        text_number: attribute(element, reader, "numtexte")?,
        link_direction: attribute(element, reader, "sens")?,
        link_type: attribute(element, reader, "typelien")?,
        title: None,
    })
}

fn read_version_link(
    element: &BytesStart<'_>,
    reader: &Reader<&[u8]>,
) -> Result<VersionLink, ParseError> {
    Ok(VersionLink {
        id: attribute(element, reader, "id")?,
        state: attribute(element, reader, "etat")?,
        start: attribute(element, reader, "debut")?,
        end: attribute(element, reader, "fin")?,
        number: attribute(element, reader, "num")?,
        origin: attribute(element, reader, "origine")?,
    })
}

fn finalize_article(
    state: LegiState,
    source_path: &str,
    artifact: &SourceArtifact,
    retrieved_at: DateTime<Utc>,
    chunk_spec: &ChunkSpec,
    member_digest: frenchadmin_domain::Sha256Digest,
    warnings: &mut Vec<ParseWarning>,
) -> Result<ParsedDocument, ParseError> {
    let Some(id) = state.id.clone().filter(|id| !id.is_empty()) else {
        return Err(ParseError::MissingField("META_COMMUN/ID"));
    };
    let nature = state
        .nature
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "Article".to_owned());
    let title_text = choose_title(&state.titles, state.texte.cid.as_deref());
    let short_title = title_text.as_ref().and_then(|title| title.short.clone());
    let title = title_text
        .as_ref()
        .map(|title| clean_inline(&title.text))
        .filter(|value| !value.is_empty())
        .or_else(|| short_title.clone());
    let subtitles: Vec<String> = state
        .subtitles
        .iter()
        .map(|value| clean_inline(value))
        .filter(|value| !value.is_empty())
        .collect();
    let full_title = match (&title, subtitles.is_empty()) {
        (Some(title), false) => format!("{title} {}", subtitles.join(" - ")),
        (Some(title), true) => title.clone(),
        (None, false) => subtitles.join(" - "),
        (None, true) => id.clone(),
    };

    let raw_start = state.date_debut.clone();
    let raw_end = state.date_fin.clone();
    let (valid_from, valid_to, validity_state) = normalize_validity(&raw_start, &raw_end);
    let publication_date = parse_date(state.texte.date_publi.as_deref());
    let status = state
        .etat
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "UNKNOWN".to_owned());
    let body = normalize_block(&state.body);
    let nota = normalize_block(&state.nota);

    let raw_metadata = serde_json::json!({
        "source_path": source_path,
        "source_url": state.url,
        "meta_commun": {
            "id": id,
            "ancien_id": state.ancien_id,
            "origine": state.origine,
            "url": state.url,
            "nature": nature,
        },
        "meta_article": {
            "num": state.num,
            "etat": state.etat,
            "raw_date_debut": raw_start,
            "raw_date_fin": raw_end,
            "type": state.article_type,
        },
        "texte": {
            "cid": state.texte.cid,
            "ministere": state.texte.ministere,
            "nature": state.texte.nature,
            "date_publi": state.texte.date_publi,
            "date_signature": state.texte.date_signature,
            "nor": state.texte.nor,
            "num": state.texte.num,
            "num_parution_jo": state.texte.num_parution_jo,
            "autorite": state.texte.autorite,
        },
        "titles": state.titles,
        "subtitles": subtitles,
        "nota": if nota.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(nota.clone()) },
        "links": state.links,
        "versions": state.versions,
    });
    // Document metadata belongs to the canonical document identity. The
    // member path is provenance for the version/unit records, so a member
    // ingested from another provenance is an exact document duplicate rather
    // than a conflicting document rewrite.
    let mut document_raw_metadata = raw_metadata.clone();
    if let Some(object) = document_raw_metadata.as_object_mut() {
        object.remove("source_path");
    }

    let document_digest = document_content_digest(
        Corpus::Legi,
        &id,
        &nature,
        state.texte.cid.as_deref(),
        title.as_deref(),
        Some(&legifrance_uri(&id)),
    );
    let doc_id = document_id(Corpus::Legi, &id);

    let version_key = format!(
        "{}|{}",
        raw_start.as_deref().unwrap_or(""),
        raw_end.as_deref().unwrap_or("")
    );
    let version_digest = version_content_digest(
        doc_id,
        &version_key,
        valid_from,
        valid_to,
        validity_state,
        publication_date,
        &status,
        &artifact.artifact_id,
        &raw_metadata,
    );
    let ver_id = version_id(doc_id, &version_key, version_digest);

    let document = LegalDocument {
        document_id: doc_id,
        corpus: Corpus::Legi,
        source_id: id.clone(),
        document_kind: nature,
        parent_source_id: state.texte.cid.clone(),
        title: title.clone(),
        canonical_uri: Some(legifrance_uri(&id)),
        raw_metadata: document_raw_metadata,
        first_seen_at: retrieved_at,
        content_digest: document_digest,
    };

    let version = LegalVersion {
        version_id: ver_id,
        document_id: doc_id,
        version_key,
        valid_from,
        valid_to,
        validity_state,
        publication_date,
        status,
        source_artifact_id: artifact.artifact_id.clone(),
        content_digest: version_digest,
        raw_metadata: raw_metadata.clone(),
    };

    let mut units = Vec::new();
    let mut chunks = Vec::new();

    if body.is_empty() {
        warnings.push(ParseWarning {
            code: "LEGI_EMPTY_BODY".to_owned(),
            message: format!("article {id} has no BLOC_TEXTUEL/CONTENU text"),
        });
    } else {
        let unit_digest = unit_content_digest(
            "article_body",
            1,
            source_path,
            "ARTICLE/BLOC_TEXTUEL/CONTENU",
            member_digest,
            &body,
            LEGI_NORMALIZER_VERSION,
        );
        let uid = unit_id(ver_id, "article_body", 1, unit_digest);
        let unit = TextUnit {
            unit_id: uid,
            version_id: Some(ver_id),
            document_id: doc_id,
            unit_kind: "article_body".to_owned(),
            ordinal: 1,
            source_path: source_path.to_owned(),
            source_element_path: "ARTICLE/BLOC_TEXTUEL/CONTENU".to_owned(),
            source_member_digest: member_digest,
            raw_start: None,
            raw_end: None,
            title_context: Some(full_title),
            raw_text: Some(body.clone()),
            display_text: body,
            content_digest: unit_digest,
            normalizer_version: LEGI_NORMALIZER_VERSION.to_owned(),
        };
        chunks = chunk_unit(uid, &unit.display_text, chunk_spec)?;
        units.push(unit);
    }

    Ok(ParsedDocument {
        document,
        version,
        units,
        chunks,
    })
}

pub(crate) fn check_encoding_declaration(xml: &str) -> Result<(), ParseError> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader
            .read_event()
            .map_err(|error| ParseError::Xml(error.to_string()))?
        {
            Event::Decl(declaration) => {
                if let Some(encoding) = declaration.encoding() {
                    let encoding = encoding.map_err(|error| ParseError::Xml(error.to_string()))?;
                    let encoding = encoding.trim();
                    if !encoding.eq_ignore_ascii_case("utf-8") {
                        return Err(ParseError::UnsupportedEncoding(encoding.to_owned()));
                    }
                }
                return Ok(());
            }
            Event::Comment(_) | Event::PI(_) => continue,
            Event::Eof => return Ok(()),
            _ => return Ok(()),
        }
    }
}

pub(crate) fn decode_reference(reference: &BytesRef<'_>) -> Result<String, ParseError> {
    let raw = reference.as_ref();
    if let Some(character) = reference
        .resolve_char_ref()
        .map_err(|error| ParseError::Xml(error.to_string()))?
    {
        return Ok(character.to_string());
    }
    let decoded = match raw {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        _ => None,
    };
    Ok(decoded
        .map(str::to_owned)
        .unwrap_or_else(|| format!("&{raw};")))
}

fn finalize_capture(state: &mut LegiState, capture: Capture) -> Result<(), ParseError> {
    let value = clean_inline(&capture.buffer);
    match capture.kind {
        CaptureKind::Id => state.id = Some(value),
        CaptureKind::AncienId => state.ancien_id = Some(value),
        CaptureKind::Origine => state.origine = Some(value),
        CaptureKind::Url => state.url = Some(value),
        CaptureKind::Nature => state.nature = Some(value),
        CaptureKind::Num => state.num = Some(value),
        CaptureKind::Etat => state.etat = Some(value),
        CaptureKind::DateDebut => state.date_debut = Some(value),
        CaptureKind::DateFin => state.date_fin = Some(value),
        CaptureKind::Type => state.article_type = Some(value),
        CaptureKind::Subtitle => {
            if !value.is_empty() {
                state.subtitles.push(value);
            }
        }
        CaptureKind::TitleText => {
            if let Some(mut title) = state.pending_title.take() {
                title.text = value;
                state.titles.push(title);
            }
        }
        CaptureKind::LinkText => {
            if let Some(mut link) = state.pending_link.take() {
                link.title = if value.is_empty() { None } else { Some(value) };
                state.links.push(link);
            }
        }
    }
    Ok(())
}

fn capture_kind(path: &str) -> Option<CaptureKind> {
    match path {
        "ARTICLE/META/META_COMMUN/ID" => Some(CaptureKind::Id),
        "ARTICLE/META/META_COMMUN/ANCIEN_ID" => Some(CaptureKind::AncienId),
        "ARTICLE/META/META_COMMUN/ORIGINE" => Some(CaptureKind::Origine),
        "ARTICLE/META/META_COMMUN/URL" => Some(CaptureKind::Url),
        "ARTICLE/META/META_COMMUN/NATURE" => Some(CaptureKind::Nature),
        "ARTICLE/META/META_SPEC/META_ARTICLE/NUM" => Some(CaptureKind::Num),
        "ARTICLE/META/META_SPEC/META_ARTICLE/ETAT" => Some(CaptureKind::Etat),
        "ARTICLE/META/META_SPEC/META_ARTICLE/DATE_DEBUT" => Some(CaptureKind::DateDebut),
        "ARTICLE/META/META_SPEC/META_ARTICLE/DATE_FIN" => Some(CaptureKind::DateFin),
        "ARTICLE/META/META_SPEC/META_ARTICLE/TYPE" => Some(CaptureKind::Type),
        "ARTICLE/CONTEXTE/TEXTE/TITRE_TXT" => Some(CaptureKind::TitleText),
        "ARTICLE/LIENS/LIEN" => Some(CaptureKind::LinkText),
        path if is_titre_tm_path(path) => Some(CaptureKind::Subtitle),
        _ => None,
    }
}

pub(crate) fn check_attributes(
    element: &BytesStart<'_>,
    limits: &ParseLimits,
) -> Result<(), ParseError> {
    for attribute in element.attributes().with_checks(false) {
        let attribute = attribute.map_err(|error| ParseError::Xml(error.to_string()))?;
        let key_len = attribute.key.as_ref().len() as u64;
        let value_len = attribute.value.len() as u64;
        if key_len > limits.max_attribute_bytes as u64 {
            return Err(ParseError::LimitExceeded {
                limit: "attribute name bytes",
                value: key_len,
                max: limits.max_attribute_bytes as u64,
            });
        }
        if value_len > limits.max_attribute_bytes as u64 {
            return Err(ParseError::LimitExceeded {
                limit: "attribute value bytes",
                value: value_len,
                max: limits.max_attribute_bytes as u64,
            });
        }
    }
    Ok(())
}

fn account_text(
    state: &mut LegiState,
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

fn is_titre_txt_path(path: &str) -> bool {
    path == "ARTICLE/CONTEXTE/TEXTE/TITRE_TXT"
}

fn is_titre_tm_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("ARTICLE/CONTEXTE/TEXTE/") else {
        return false;
    };
    if rest == "TITRE_TM" {
        return true;
    }
    let Some(prefix) = rest.strip_suffix("/TITRE_TM") else {
        return false;
    };
    !prefix.is_empty() && prefix.split('/').all(|part| part == "TM")
}

fn read_texte_attrs(
    element: &BytesStart<'_>,
    reader: &Reader<&[u8]>,
) -> Result<TexteAttrs, ParseError> {
    Ok(TexteAttrs {
        cid: attribute(element, reader, "cid")?,
        ministere: attribute(element, reader, "ministere")?,
        nature: attribute(element, reader, "nature")?,
        date_publi: attribute(element, reader, "date_publi")?,
        date_signature: attribute(element, reader, "date_signature")?,
        nor: attribute(element, reader, "nor")?,
        num: attribute(element, reader, "num")?,
        num_parution_jo: attribute(element, reader, "num_parution_jo")?,
        autorite: attribute(element, reader, "autorite")?,
    })
}

fn attribute(
    element: &BytesStart<'_>,
    _reader: &Reader<&[u8]>,
    name: &str,
) -> Result<Option<String>, ParseError> {
    for attribute in element.attributes().with_checks(false) {
        let attribute = attribute.map_err(|error| ParseError::Xml(error.to_string()))?;
        let key = local_name(attribute.key.as_ref());
        if key == name {
            let value = attribute
                .normalized_value(XmlVersion::Explicit1_0)
                .map_err(|error| ParseError::Xml(error.to_string()))?;
            let value = value.trim().to_owned();
            return Ok(if value.is_empty() { None } else { Some(value) });
        }
    }
    Ok(None)
}

pub(crate) fn local_name(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_owned()
}

pub(crate) fn current_path(stack: &[String], name: &str) -> String {
    let mut path = stack.join("/");
    if !path.is_empty() {
        path.push('/');
    }
    path.push_str(name);
    path
}

fn choose_title(titles: &[TitleText], cid: Option<&str>) -> Option<TitleText> {
    if let Some(cid) = cid
        && let Some(title) = titles
            .iter()
            .find(|title| title.id_txt.as_deref() == Some(cid))
    {
        return Some(title.clone());
    }
    titles.first().cloned()
}

fn legifrance_uri(id: &str) -> String {
    if id.starts_with("LEGIARTI") {
        format!("https://www.legifrance.gouv.fr/codes/article_lc/{id}")
    } else {
        format!("https://www.legifrance.gouv.fr/legi/id/{id}")
    }
}

fn parse_date(value: Option<&str>) -> Option<NaiveDate> {
    let value = value?.trim();
    if value.is_empty() || value == LEGI_END_SENTINEL {
        return None;
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

fn normalize_validity(
    raw_start: &Option<String>,
    raw_end: &Option<String>,
) -> (Option<NaiveDate>, Option<NaiveDate>, ValidityState) {
    let start = parse_date(raw_start.as_deref());
    let end = parse_date(raw_end.as_deref());

    match (start, end) {
        (Some(start), Some(end)) if end > start => (Some(start), Some(end), ValidityState::Bounded),
        (Some(start), None) if raw_end.as_deref() == Some(LEGI_END_SENTINEL) => {
            (Some(start), None, ValidityState::OpenEnd)
        }
        // Inconsistent or incomplete source dates are preserved in raw metadata
        // but never normalized into a guessed interval.
        _ => (None, None, ValidityState::Unknown),
    }
}

pub(crate) fn clean_inline(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn normalize_block(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use frenchadmin_domain::{ArtifactId, Sha256Digest};

    fn artifact() -> SourceArtifact {
        SourceArtifact {
            artifact_id: ArtifactId("sha256:test".into()),
            corpus: Corpus::Legi,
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

    #[test]
    fn parses_real_cgi_fixture() {
        let bytes = include_bytes!("../../../fixtures/legi/LEGIARTI000020194702.xml");
        let report = parse_legi_member(
            bytes,
            "LEGIARTI000020194702.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        assert_eq!(report.documents.len(), 1);
        let parsed = &report.documents[0];
        assert_eq!(parsed.document.source_id, "LEGIARTI000020194702");
        assert_eq!(
            parsed.document.parent_source_id.as_deref(),
            Some("LEGITEXT000006069577")
        );
        assert_eq!(parsed.version.status, "VIGUEUR");
        assert_eq!(parsed.version.validity_state, ValidityState::OpenEnd);
        assert!(parsed.version.valid_from.is_some());
        assert!(parsed.version.valid_to.is_none());
        assert_eq!(parsed.units.len(), 1);
        assert!(
            parsed.units[0]
                .display_text
                .contains("patrimoine fiduciaire")
        );
        assert!(!parsed.chunks.is_empty());
        assert_eq!(parsed.chunks[0].byte_start, 0);
        assert_eq!(
            parsed.chunks.last().unwrap().byte_end as usize,
            parsed.units[0].display_text.len()
        );
    }

    #[test]
    fn inconsistent_dates_are_unknown_and_never_normalized() {
        let xml = br#"<ARTICLE>
          <META>
            <META_COMMUN>
              <ID>LEGIARTI_TEST</ID>
              <NATURE>Article</NATURE>
            </META_COMMUN>
            <META_SPEC>
              <META_ARTICLE>
                <NUM>1</NUM>
                <ETAT>VIGUEUR</ETAT>
                <DATE_DEBUT>2009-02-01</DATE_DEBUT>
                <DATE_FIN>2009-01-01</DATE_FIN>
              </META_ARTICLE>
            </META_SPEC>
          </META>
          <BLOC_TEXTUEL><CONTENU><p>Texte de test.</p></CONTENU></BLOC_TEXTUEL>
        </ARTICLE>"#;
        let report = parse_legi_member(
            xml,
            "inconsistent.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        let version = &report.documents[0].version;
        assert_eq!(version.validity_state, ValidityState::Unknown);
        assert!(version.valid_from.is_none());
        assert!(version.valid_to.is_none());
        assert_eq!(
            version.raw_metadata["meta_article"]["raw_date_debut"],
            "2009-02-01"
        );
        assert_eq!(
            version.raw_metadata["meta_article"]["raw_date_fin"],
            "2009-01-01"
        );
    }

    #[test]
    fn missing_end_date_is_unknown_not_open_ended() {
        let xml = br#"<ARTICLE>
          <META>
            <META_COMMUN>
              <ID>LEGIARTI_TEST2</ID>
              <NATURE>Article</NATURE>
            </META_COMMUN>
            <META_SPEC>
              <META_ARTICLE>
                <NUM>2</NUM>
                <ETAT>VIGUEUR</ETAT>
                <DATE_DEBUT>2009-02-01</DATE_DEBUT>
              </META_ARTICLE>
            </META_SPEC>
          </META>
          <BLOC_TEXTUEL><CONTENU><p>Texte de test.</p></CONTENU></BLOC_TEXTUEL>
        </ARTICLE>"#;
        let report = parse_legi_member(
            xml,
            "missing-end.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        let version = &report.documents[0].version;
        assert_eq!(version.validity_state, ValidityState::Unknown);
        assert!(version.valid_from.is_none());
        assert!(version.valid_to.is_none());
    }

    #[test]
    fn rejects_empty_identity_and_defaults_empty_kind_or_status() {
        let missing_id =
            br#"<ARTICLE><META><META_COMMUN><ID>   </ID></META_COMMUN></META></ARTICLE>"#;
        let error = parse_legi_member(
            missing_id,
            "empty-id.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap_err();
        assert!(
            matches!(error, ParseError::MissingField("META_COMMUN/ID")),
            "{error}"
        );

        let empty_metadata = br#"<ARTICLE>
          <META>
            <META_COMMUN><ID>LEGIARTI_EMPTY_META</ID><NATURE></NATURE></META_COMMUN>
            <META_SPEC><META_ARTICLE><ETAT/></META_ARTICLE></META_SPEC>
          </META>
        </ARTICLE>"#;
        let report = parse_legi_member(
            empty_metadata,
            "empty-metadata.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        assert_eq!(report.documents[0].document.document_kind, "Article");
        assert_eq!(report.documents[0].version.status, "UNKNOWN");
        assert_eq!(
            report.documents[0].version.validity_state,
            ValidityState::Unknown
        );
    }

    #[test]
    fn enforces_member_text_and_attribute_limits() {
        let limits = ParseLimits {
            max_member_bytes: 4,
            ..ParseLimits::default()
        };
        let error = parse_legi_member(
            b"12345",
            "too-large.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &limits,
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::LimitExceeded { .. }), "{error}");

        let limits = ParseLimits {
            max_text_node_bytes: 4,
            ..ParseLimits::default()
        };
        let xml = br#"<ARTICLE><BLOC_TEXTUEL><CONTENU>12345</CONTENU></BLOC_TEXTUEL></ARTICLE>"#;
        let error = parse_legi_member(
            xml,
            "text-too-large.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &limits,
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::LimitExceeded { .. }), "{error}");

        let limits = ParseLimits {
            max_attribute_bytes: 4,
            ..ParseLimits::default()
        };
        let xml = br#"<ARTICLE data-too-long="12345"></ARTICLE>"#;
        let error = parse_legi_member(
            xml,
            "attribute-too-large.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &limits,
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::LimitExceeded { .. }), "{error}");
    }

    #[test]
    fn enforces_element_depth_limit() {
        let limits = ParseLimits {
            max_depth: 3,
            ..ParseLimits::default()
        };
        let xml = br#"<ARTICLE><A><B><C/></B></A></ARTICLE>"#;
        let error = parse_legi_member(
            xml,
            "deep.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &limits,
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::LimitExceeded { .. }), "{error}");
    }

    #[test]
    fn preserves_predefined_numeric_and_unknown_entities() {
        let xml = br#"<ARTICLE>
          <META>
            <META_COMMUN><ID>LEGIARTI_ENTITIES</ID><NATURE>Article</NATURE></META_COMMUN>
            <META_SPEC><META_ARTICLE>
              <NUM>1</NUM><ETAT>VIGUEUR</ETAT>
              <DATE_DEBUT>2009-02-01</DATE_DEBUT><DATE_FIN>2999-01-01</DATE_FIN>
            </META_ARTICLE></META_SPEC>
          </META>
          <BLOC_TEXTUEL><CONTENU><p>L. 80 A &amp; &#233;t&#xE9; &lt;test&gt; &unknown; &quot;ok&quot; &apos;x&apos;</p></CONTENU></BLOC_TEXTUEL>
        </ARTICLE>"#;
        let report = parse_legi_member(
            xml,
            "entities.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        let text = &report.documents[0].units[0].display_text;
        assert!(
            text.contains("L. 80 A & été <test> &unknown; \"ok\" 'x'"),
            "{text}"
        );
    }

    #[test]
    fn rejects_unsupported_encoding_declaration_and_invalid_utf8() {
        let mut xml = br#"<?xml version="1.0" encoding="ISO-8859-1"?><ARTICLE><META><META_COMMUN><ID>X</ID></META_COMMUN></META></ARTICLE>"#.to_vec();
        let error = parse_legi_member(
            &xml,
            "latin1.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap_err();
        assert!(
            matches!(error, ParseError::UnsupportedEncoding(_)),
            "{error}"
        );
        assert_eq!(error.code(), "UNSUPPORTED_ENCODING");

        xml.clear();
        xml.extend_from_slice(b"<ARTICLE>\xff\xfe</ARTICLE>");
        let error = parse_legi_member(
            &xml,
            "invalid-utf8.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::Utf8(_)), "{error}");
    }

    #[test]
    fn enforces_document_count_and_wall_time_limits() {
        let limits = ParseLimits {
            max_documents: 1,
            ..ParseLimits::default()
        };
        let xml = br#"<ARTICLE><META><META_COMMUN><ID>ONE</ID></META_COMMUN></META></ARTICLE><ARTICLE><META><META_COMMUN><ID>TWO</ID></META_COMMUN></META></ARTICLE>"#;
        let error = parse_legi_member(
            xml,
            "two.xml",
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
                    limit: "document count",
                    ..
                }
            ),
            "{error}"
        );

        let limits = ParseLimits {
            max_wall_time_ms: 0,
            ..ParseLimits::default()
        };
        assert!(
            limits
                .validate()
                .iter()
                .any(|error| error.contains("max_wall_time_ms"))
        );
        let xml = br#"<ARTICLE><ID>ONE</ID></ARTICLE>"#;
        let error = parse_legi_member(
            xml,
            "timeout.xml",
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
                    limit: "parser wall time ms",
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn preserves_links_and_subtitles() {
        let bytes = include_bytes!("../../../fixtures/legi/LEGIARTI000006304057.xml");
        let report = parse_legi_member(
            bytes,
            "LEGIARTI000006304057.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        let parsed = &report.documents[0];
        let links = parsed.document.raw_metadata["links"].as_array().unwrap();
        assert_eq!(links.len(), 3);
        let subtitles = parsed.document.raw_metadata["subtitles"]
            .as_array()
            .unwrap();
        assert!(!subtitles.is_empty());
        assert!(
            parsed.units[0]
                .display_text
                .contains("associations d'avocats")
        );
    }

    fn compact_article(id: &str, body: &str) -> String {
        format!(
            "<ARTICLE><META><META_COMMUN><ID>{id}</ID><NATURE>Article</NATURE></META_COMMUN><META_SPEC><META_ARTICLE><NUM>1</NUM><ETAT>VIGUEUR</ETAT><DATE_DEBUT>2020-01-01</DATE_DEBUT><DATE_FIN>2999-01-01</DATE_FIN></META_ARTICLE></META_SPEC></META><BLOC_TEXTUEL><CONTENU>{body}</CONTENU></BLOC_TEXTUEL></ARTICLE>"
        )
    }

    #[test]
    fn parses_multiple_top_level_articles_with_distinct_identities() {
        let xml = format!(
            "{}{}",
            compact_article("LEGIARTI_ONE", "Premier article"),
            compact_article("LEGIARTI_TWO", "Deuxieme article")
        );
        let report = parse_legi_member(
            xml.as_bytes(),
            "multi.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        assert_eq!(report.documents.len(), 2);
        assert_eq!(report.documents[0].document.source_id, "LEGIARTI_ONE");
        assert_eq!(report.documents[1].document.source_id, "LEGIARTI_TWO");
        assert_ne!(
            report.documents[0].document.document_id,
            report.documents[1].document.document_id
        );
        assert_ne!(
            report.documents[0].version.version_id,
            report.documents[1].version.version_id
        );
        assert_ne!(
            report.documents[0].units[0].unit_id,
            report.documents[1].units[0].unit_id
        );
        assert_eq!(
            report.documents[1].units[0].display_text,
            "Deuxieme article"
        );
        assert_eq!(report.warnings.len(), 0);

        let limits = ParseLimits {
            max_text_node_bytes: 32,
            max_total_text_bytes: 20,
            ..ParseLimits::default()
        };
        let error = parse_legi_member(
            xml.as_bytes(),
            "multi-total.xml",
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
                    limit: "total text bytes",
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn counts_nested_and_empty_article_elements() {
        let limits = ParseLimits {
            max_documents: 1,
            ..ParseLimits::default()
        };
        let nested_empty =
            br#"<ARTICLE><META><META_COMMUN><ID>ONE</ID></META_COMMUN></META><ARTICLE/></ARTICLE>"#;
        let error = parse_legi_member(
            nested_empty,
            "nested-empty.xml",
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
                    limit: "document count",
                    ..
                }
            ),
            "{error}"
        );

        let nested_start = br#"<ARTICLE><META><META_COMMUN><ID>ONE</ID></META_COMMUN></META><ARTICLE></ARTICLE></ARTICLE>"#;
        let error = parse_legi_member(
            nested_start,
            "nested-start.xml",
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
                    limit: "document count",
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn text_node_limit_spans_entities_cdata_and_resets_at_elements() {
        let limits = ParseLimits {
            max_text_node_bytes: 4,
            ..ParseLimits::default()
        };
        let minimal = |body: &str| {
            format!(
                "<ARTICLE><META><META_COMMUN><ID>A</ID></META_COMMUN></META><BLOC_TEXTUEL><CONTENU>{body}</CONTENU></BLOC_TEXTUEL></ARTICLE>"
            )
        };
        for (name, body) in [
            ("entity.xml", "abc&amp;d"),
            ("cdata.xml", "abc<![CDATA[de]]>"),
        ] {
            let xml = minimal(body);
            let error = parse_legi_member(
                xml.as_bytes(),
                name,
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
                "{name}: {error}"
            );
        }

        let xml = minimal("<p>abcd</p><p>efgh</p>");
        let report = parse_legi_member(
            xml.as_bytes(),
            "siblings.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &limits,
        )
        .unwrap();
        assert_eq!(report.documents.len(), 1);
        assert_eq!(report.documents[0].units[0].display_text, "abcd\nefgh");
    }

    #[test]
    fn handles_self_closing_titles_and_links() {
        let xml = br#"<ARTICLE><META><META_COMMUN><ID>LEGIARTI_EMPTY_CHILDREN</ID><NATURE>Article</NATURE></META_COMMUN><META_SPEC><META_ARTICLE><NUM>1</NUM><ETAT>VIGUEUR</ETAT><DATE_DEBUT>2020-01-01</DATE_DEBUT><DATE_FIN>2999-01-01</DATE_FIN></META_ARTICLE></META_SPEC></META><CONTEXTE><TEXTE cid="CID1"><TITRE_TXT id_txt="CID1" c_titre_court="Titre court"/></TEXTE></CONTEXTE><LIENS><LIEN id="LINK1" typelien="CITATION"/></LIENS><VERSIONS><VERSION etat="VIGUEUR"><LIEN_ART id="V1"/></VERSION></VERSIONS></ARTICLE>"#;
        let report = parse_legi_member(
            xml,
            "empty-children.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap();
        let parsed = &report.documents[0];
        assert_eq!(parsed.document.title.as_deref(), Some("Titre court"));
        assert_eq!(parsed.version.status, "VIGUEUR");
        let links = parsed.document.raw_metadata["links"].as_array().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["doc_id"], "LINK1");
        assert!(links[0]["title"].is_null());
        let versions = parsed.document.raw_metadata["versions"].as_array().unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0]["id"], "V1");
        assert_eq!(parsed.units.len(), 0);
        assert_eq!(report.warnings.len(), 1);
    }
}
