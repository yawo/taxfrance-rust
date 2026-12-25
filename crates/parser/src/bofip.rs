//! BOFiP document parser (`document.xml` + `data.html` pairs).
//!
//! A BOFiP member is a directory pair: `document.xml` (Dublin Core/BOFiP
//! metadata) and `data.html` (the doctrinal body). Both parts are parsed
//! together by [`parse_bofip_member`]; the combined pair digest is the member
//! digest for [`ParseReport`] and every text unit.
//!
//! Field mapping follows the Python parity oracle (`files_processing.py`):
//! metadata is read from `dc:` elements (title, date, creator, identifiers,
//! subjects, relations) and `bofip:` elements (`contenu_id`,
//! `contenu_type`, …) with last-identifier-wins semantics; the canonical
//! source ID resolution order is `document_number`, then the `/bofip/` URL
//! segment, then `identifiant=`, then `contenu_id`, then the path. Subjects
//! are deduplicated first-seen then sorted, and the archive path taxonomy is
//! derived exactly like `_parse_bofip_path`.
//!
//! Intentional, versioned M2 fixes (recorded by `BOFIP_NORMALIZER_VERSION`):
//!
//! - **Relation parsing.** The Python baseline runs
//!   `el.text.strip().split(":")[1]`, which crashes on values without a
//!   colon and drops every relation outside
//!   `{references, isReferencedBy}`. Here each `dc:relation` value is parsed
//!   strictly as `Nature:Identifier`; malformed values become
//!   `BOFIP_MALFORMED_RELATION` warnings (never silently dropped, never a
//!   crash) and **every** relation type is preserved with its direction.
//! - **HTML text extraction.** The baseline's
//!   `soup.get_text(separator="\n")` inserts a newline at every inline tag
//!   boundary and duplicates the `<head><title>` into the body. Here text is
//!   extracted with `scraper` (html5ever) over allowlisted block boundaries
//!   only; `head`/`script`/`style` and other active or non-content subtrees
//!   are skipped entirely, inline text stays inline, and link targets are
//!   kept as metadata only after validation (`BOFIP_UNSAFE_LINK` otherwise).
//! - **Temporal semantics.** `dc:date` is preserved as the publication date;
//!   a BOFiP document declares no validity interval, so the version is
//!   `ValidityState::Unknown` — never a guessed open end.
//! - **Version identity.** The `data.html` SHA-256 is part of version
//!   metadata so two publications with equal XML metadata but different
//!   bodies can never collapse into one version identity.
//!
//! Python's legacy embedding context (`title`, `Type:`, `Domaine:`,
//! `Chemin:`, `Date de publication:` prefix) is preserved as unit
//! `title_context` metadata instead of being concatenated into chunk text;
//! the exact embedding template becomes versioned rule-pack data in M4.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, Utc};
use frenchadmin_domain::{
    CanonicalHasher, Corpus, LegalDocument, LegalVersion, Sha256Digest, SourceArtifact, TextUnit,
    ValidityState, document_content_digest, document_id, unit_content_digest, unit_id,
    version_content_digest, version_id,
};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use scraper::Html;
use scraper::node::Node as HtmlNode;

use crate::chunker::{ChunkSpec, chunk_unit};
use crate::legi::{check_attributes, check_encoding_declaration, clean_inline, decode_reference};
use crate::limits::ParseLimits;
use crate::{ParseError, ParseReport, ParseWarning, ParsedDocument};

pub const BOFIP_NORMALIZER_VERSION: &str = "m2-bofip-v1";

const DC_NAMESPACE: &str = "http://purl.org/dc/elements/1.1";
const BOFIP_NAMESPACE: &str = "https://bofip.impots.gouv.fr";
const DEFAULT_DATA_REF: &str = "data.html";

/// Subtrees that are never extracted as body text: document metadata and any
/// active or embedded content. Nothing inside them is executed or retained.
const SKIPPED_HTML_TAGS: [&str; 13] = [
    "head", "title", "meta", "link", "script", "style", "noscript", "template", "iframe", "object",
    "embed", "svg", "math",
];

/// Elements that open a new output line before and after their subtree.
const BLOCK_HTML_TAGS: [&str; 32] = [
    "p",
    "div",
    "br",
    "hr",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "caption",
    "blockquote",
    "pre",
    "section",
    "article",
    "header",
    "footer",
    "nav",
    "figure",
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct RawRelation {
    relation_type: Option<String>,
    value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct ParsedRelation {
    relation_type: Option<String>,
    nature: String,
    id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct MalformedRelation {
    value: String,
    reason: String,
}

#[derive(Clone, Debug, Default)]
struct BofipPathInfo {
    category_path: String,
    document_type: Option<String>,
    domain: Option<String>,
    document_number: Option<String>,
    version_date: Option<String>,
}

/// One BOFiP member: the `document.xml` metadata plus the `data.html` body.
#[derive(Default)]
struct BofipDoc {
    scalars: HashMap<String, String>,
    identifiers: Vec<String>,
    subjects: Vec<String>,
    relations: Vec<RawRelation>,
    document_type_attr: Option<String>,
}

impl BofipDoc {
    fn scalar(&self, key: &str) -> Option<&str> {
        self.scalars.get(key).map(String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum XmlTarget {
    Scalar(String),
    Identifier,
    Subject,
    Relation,
}

struct XmlCapture {
    depth: usize,
    target: XmlTarget,
    relation_type: Option<String>,
    buffer: String,
}

struct TextBudget {
    node_bytes: u64,
    total_bytes: u64,
}

impl TextBudget {
    fn account_node(&mut self, bytes: usize, limits: &ParseLimits) -> Result<(), ParseError> {
        self.node_bytes = self.node_bytes.saturating_add(bytes as u64);
        if self.node_bytes > limits.max_text_node_bytes as u64 {
            return Err(ParseError::LimitExceeded {
                limit: "text node bytes",
                value: self.node_bytes,
                max: limits.max_text_node_bytes as u64,
            });
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes as u64);
        if self.total_bytes > limits.max_total_text_bytes as u64 {
            return Err(ParseError::LimitExceeded {
                limit: "total text bytes",
                value: self.total_bytes,
                max: limits.max_total_text_bytes as u64,
            });
        }
        Ok(())
    }

    fn reset_node(&mut self) {
        self.node_bytes = 0;
    }
}

/// Parse one BOFiP `document.xml` + `data.html` pair into canonical records.
pub fn parse_bofip_member(
    xml_bytes: &[u8],
    html_bytes: &[u8],
    source_path: &str,
    artifact: &SourceArtifact,
    retrieved_at: DateTime<Utc>,
    chunk_spec: &ChunkSpec,
    limits: &ParseLimits,
) -> Result<ParseReport, ParseError> {
    if xml_bytes.len() as u64 > limits.max_member_bytes {
        return Err(ParseError::LimitExceeded {
            limit: "member bytes",
            value: xml_bytes.len() as u64,
            max: limits.max_member_bytes,
        });
    }
    if html_bytes.len() as u64 > limits.max_member_bytes {
        return Err(ParseError::LimitExceeded {
            limit: "member bytes",
            value: html_bytes.len() as u64,
            max: limits.max_member_bytes,
        });
    }
    let xml = std::str::from_utf8(xml_bytes)?;
    check_encoding_declaration(xml)?;
    let html = std::str::from_utf8(html_bytes)?;

    // The member identity covers both parts of the pair; length-prefixed
    // hashing keeps `xml + html` concatenations from colliding.
    let mut member_hasher = CanonicalHasher::new("frenchadmin.bofip_member/v1");
    member_hasher
        .field("document_xml", xml_bytes)
        .field("data_html", html_bytes);
    let member_digest = member_hasher.finish();

    let started = Instant::now();
    let max_wall_time = Duration::from_millis(limits.max_wall_time_ms);
    let mut budget = TextBudget {
        node_bytes: 0,
        total_bytes: 0,
    };
    let mut warnings = Vec::new();
    let doc = parse_document_xml(
        xml,
        source_path,
        limits,
        &mut budget,
        &started,
        &mut warnings,
    )?;

    let mut extractor = HtmlTextExtractor::new(limits);
    // The text budget is shared across both parts of the pair.
    extractor.budget.total_bytes = budget.total_bytes;
    extractor.extract(html, &started, max_wall_time)?;

    let parsed = finalize_document(
        doc,
        extractor,
        html_bytes,
        source_path,
        artifact,
        retrieved_at,
        member_digest,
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

fn parse_document_xml(
    xml: &str,
    source_path: &str,
    limits: &ParseLimits,
    budget: &mut TextBudget,
    started: &Instant,
    warnings: &mut Vec<ParseWarning>,
) -> Result<BofipDoc, ParseError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut doc = BofipDoc::default();
    let mut ns_scopes: Vec<HashMap<String, String>> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut capture: Option<XmlCapture> = None;
    let mut buffer = Vec::new();

    loop {
        if started.elapsed() >= Duration::from_millis(limits.max_wall_time_ms) {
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
                let qualified = qualified_name(element.name());
                if stack.len() + 1 > limits.max_depth {
                    return Err(ParseError::LimitExceeded {
                        limit: "element depth",
                        value: (stack.len() + 1) as u64,
                        max: limits.max_depth as u64,
                    });
                }
                check_attributes(element, limits)?;

                // Namespace declarations on this element scope its whole
                // subtree (and itself).
                let declared = namespace_declarations(element);
                if declared.is_empty() {
                    ns_scopes.push(HashMap::new());
                } else {
                    ns_scopes.push(declared);
                }

                budget.reset_node();
                let namespace = resolve_namespace(&ns_scopes, &qualified);
                let local = qualified.rsplit(':').next().unwrap_or(&qualified);

                if stack.is_empty() && namespace.is_none() && local == "document" {
                    doc.document_type_attr = raw_attribute(element, "type");
                }

                if capture.is_none()
                    && let Some(target) = xml_target(namespace.as_deref(), local)
                {
                    let relation_type = if target == XmlTarget::Relation {
                        raw_attribute(element, "type")
                    } else {
                        None
                    };
                    capture = Some(XmlCapture {
                        depth: stack.len() + 1,
                        target,
                        relation_type,
                        buffer: String::new(),
                    });
                }

                stack.push(qualified);
            }
            Event::Text(ref text) => {
                let value: &str = text.as_ref();
                budget.account_node(value.len(), limits)?;
                if let Some(capture) = capture.as_mut() {
                    capture.buffer.push_str(value);
                }
            }
            Event::GeneralRef(ref reference) => {
                let decoded = decode_reference(reference)?;
                budget.account_node(decoded.len(), limits)?;
                if let Some(capture) = capture.as_mut() {
                    capture.buffer.push_str(&decoded);
                }
            }
            Event::CData(ref cdata) => {
                let value: &str = cdata.as_ref();
                budget.account_node(value.len(), limits)?;
                if let Some(capture) = capture.as_mut() {
                    capture.buffer.push_str(value);
                }
            }
            Event::End(ref element) => {
                let qualified = qualified_name(element.name());
                let depth = stack.len();
                let namespace = resolve_namespace(&ns_scopes, &qualified);
                let local = qualified.rsplit(':').next().unwrap_or(&qualified);
                budget.reset_node();

                if let Some(finished) = capture.take() {
                    let end_target = xml_target(namespace.as_deref(), local);
                    if end_target.as_ref() == Some(&finished.target) && finished.depth == depth {
                        finalize_xml_capture(&mut doc, finished);
                    } else {
                        capture = Some(finished);
                    }
                }

                let popped = stack.pop();
                if popped.as_deref() != Some(qualified.as_str()) {
                    return Err(ParseError::Xml(format!(
                        "mismatched closing tag </{qualified}>"
                    )));
                }
                ns_scopes.pop();
            }
            Event::Eof => break,
            _ => {}
        }

        buffer.clear();
    }

    if capture.is_some() {
        return Err(ParseError::Xml(
            "unclosed BOFiP metadata element".to_owned(),
        ));
    }
    if doc.scalar("title").is_none() {
        warnings.push(ParseWarning {
            code: "BOFIP_MISSING_TITLE".to_owned(),
            message: format!("document {source_path:?} has no dc:title"),
        });
    }
    Ok(doc)
}

fn finalize_xml_capture(doc: &mut BofipDoc, capture: XmlCapture) {
    match capture.target {
        XmlTarget::Scalar(key) => {
            let value = clean_inline(&capture.buffer);
            if !value.is_empty() {
                doc.scalars.entry(key).or_insert(value);
            }
        }
        XmlTarget::Identifier => {
            let value = clean_inline(&capture.buffer);
            if !value.is_empty() {
                doc.identifiers.push(value);
            }
        }
        XmlTarget::Subject => {
            let value = clean_inline(&capture.buffer);
            if !value.is_empty() {
                doc.subjects.push(value);
            }
        }
        XmlTarget::Relation => {
            let value = capture.buffer.trim().to_owned();
            if !value.is_empty() {
                doc.relations.push(RawRelation {
                    relation_type: capture.relation_type,
                    value,
                });
            }
        }
    }
}

fn xml_target(namespace: Option<&str>, local: &str) -> Option<XmlTarget> {
    let Some(namespace) = namespace else {
        return match local {
            "dataRef" | "dataType" => Some(XmlTarget::Scalar(local.to_owned())),
            _ => None,
        };
    };
    if namespace == DC_NAMESPACE {
        match local {
            "title" | "date" | "creator" | "publisher" | "format" | "source" | "language"
            | "coverage" | "rights" => Some(XmlTarget::Scalar(local.to_owned())),
            "identifier" => Some(XmlTarget::Identifier),
            "subject" => Some(XmlTarget::Subject),
            "relation" => Some(XmlTarget::Relation),
            _ => None,
        }
    } else if namespace == BOFIP_NAMESPACE {
        match local {
            "contenu_id"
            | "contenu_type"
            | "contenu_niveau"
            | "contenu_directeur_publication"
            | "contenu_isbn" => Some(XmlTarget::Scalar(local.to_owned())),
            _ => None,
        }
    } else {
        None
    }
}

/// The qualified element name exactly as written (for example `dc:title`).
fn qualified_name(name: impl AsRef<str>) -> String {
    name.as_ref().to_owned()
}

/// Collect `xmlns:prefix="uri"` (and default `xmlns="uri"`) declarations.
fn namespace_declarations(element: &BytesStart<'_>) -> HashMap<String, String> {
    let mut declarations = HashMap::new();
    for attribute in element.attributes().with_checks(false) {
        let Ok(attribute) = attribute else {
            continue;
        };
        let key: &str = attribute.key.as_ref();
        let value = attribute.value.clone().into_owned();
        if let Some(prefix) = key.strip_prefix("xmlns:") {
            declarations.insert(prefix.to_owned(), value);
        } else if key == "xmlns" {
            declarations.insert(String::new(), value);
        }
    }
    declarations
}

/// Resolve a prefix ("" for unprefixed names) against the scope stack,
/// innermost declaration first. `None` means the element is in no namespace.
fn resolve_namespace(scopes: &[HashMap<String, String>], qualified: &str) -> Option<String> {
    let prefix = qualified
        .split_once(':')
        .map(|(prefix, _)| prefix)
        .unwrap_or("");
    for scope in scopes.iter().rev() {
        if let Some(uri) = scope.get(prefix) {
            return Some(uri.clone());
        }
    }
    None
}

fn raw_attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    for attribute in element.attributes().with_checks(false) {
        let Ok(attribute) = attribute else {
            continue;
        };
        let key: &str = attribute.key.as_ref();
        if key.rsplit(':').next().unwrap_or(key) == name {
            let value = attribute.value.trim().to_owned();
            return if value.is_empty() { None } else { Some(value) };
        }
    }
    None
}

struct HtmlTextExtractor {
    lines: Vec<String>,
    current: String,
    pending_space: bool,
    link_targets: Vec<String>,
    seen_targets: HashSet<String>,
    warnings: Vec<ParseWarning>,
    max_depth: usize,
    limits: ParseLimits,
    budget: TextBudget,
}

impl HtmlTextExtractor {
    fn new(limits: &ParseLimits) -> Self {
        Self {
            lines: Vec::new(),
            current: String::new(),
            pending_space: false,
            link_targets: Vec::new(),
            seen_targets: HashSet::new(),
            warnings: Vec::new(),
            max_depth: limits.max_depth,
            limits: limits.clone(),
            budget: TextBudget {
                node_bytes: 0,
                total_bytes: 0,
            },
        }
    }

    fn extract(
        &mut self,
        html: &str,
        started: &Instant,
        max_wall_time: Duration,
    ) -> Result<(), ParseError> {
        let document = Html::parse_document(html);
        let root = document.tree.root();
        for child in root.children() {
            self.walk(child, 0, started, max_wall_time)?;
        }
        self.flush_line();
        Ok(())
    }

    fn walk(
        &mut self,
        node: ego_tree::NodeRef<'_, HtmlNode>,
        depth: usize,
        started: &Instant,
        max_wall_time: Duration,
    ) -> Result<(), ParseError> {
        if started.elapsed() >= max_wall_time {
            return Err(ParseError::LimitExceeded {
                limit: "parser wall time ms",
                value: started.elapsed().as_millis() as u64,
                max: self.limits.max_wall_time_ms,
            });
        }
        if depth > self.max_depth {
            return Err(ParseError::LimitExceeded {
                limit: "element depth",
                value: depth as u64,
                max: self.max_depth as u64,
            });
        }
        match node.value() {
            HtmlNode::Element(element) => {
                let name = element.name();
                if SKIPPED_HTML_TAGS.contains(&name) {
                    return Ok(());
                }
                if name == "a"
                    && let Some(href) = element.attr("href")
                {
                    self.record_link(href);
                }
                let block = BLOCK_HTML_TAGS.contains(&name);
                if block {
                    self.flush_line();
                    self.budget.reset_node();
                }
                for child in node.children() {
                    self.walk(child, depth + 1, started, max_wall_time)?;
                }
                if block {
                    self.flush_line();
                }
            }
            HtmlNode::Text(text) => {
                let value: &str = text;
                self.append_text(value)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn append_text(&mut self, raw: &str) -> Result<(), ParseError> {
        self.budget.account_node(raw.len(), &self.limits)?;
        let at_line_start = self.current.is_empty() && !self.pending_space;
        let body = if at_line_start { raw.trim_start() } else { raw };
        let trimmed = body.trim_end();
        if !trimmed.is_empty() {
            if self.pending_space && !self.current.is_empty() {
                self.current.push(' ');
            }
            self.pending_space = false;
            self.current.push_str(trimmed);
        }
        if body.len() != trimmed.len() {
            // Trailing (or entirely) whitespace requires a separator before
            // the next text node.
            self.pending_space = true;
        }
        Ok(())
    }

    fn flush_line(&mut self) {
        if !self.current.is_empty() {
            self.lines.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
        self.pending_space = false;
    }

    fn record_link(&mut self, href: &str) {
        match validate_link_target(href) {
            Ok(()) => {
                let target = href.trim().to_owned();
                if self.seen_targets.insert(target.clone()) {
                    self.link_targets.push(target);
                }
            }
            Err(reason) => self.warnings.push(ParseWarning {
                code: "BOFIP_UNSAFE_LINK".to_owned(),
                message: format!("rejected link target {href:?}: {reason}"),
            }),
        }
    }
}

/// Validate an HTML link target. Absolute http(s)/mailto URLs and internal
/// `Nature:Identifier[#anchor]` references are kept as metadata; everything
/// else — unsafe schemes, absolute paths, parent traversal, control
/// characters, malformed internal references — is rejected.
fn validate_link_target(href: &str) -> Result<(), String> {
    let href = href.trim();
    if href.is_empty() {
        return Err("link target is empty".to_owned());
    }
    if href.chars().any(char::is_control) {
        return Err("link target contains control characters".to_owned());
    }
    if href.contains('\\') {
        return Err("link target contains a backslash".to_owned());
    }
    let lower = href.to_ascii_lowercase();
    if let Some((scheme, _)) = lower.split_once(':')
        && matches!(
            scheme,
            "javascript" | "file" | "data" | "vbscript" | "blob" | "about"
        )
    {
        return Err(format!("link target uses the unsafe scheme {scheme:?}"));
    }
    if href.starts_with("//") {
        return Err("link target is a protocol-relative URL".to_owned());
    }
    if href.starts_with('/') {
        return Err("link target is an absolute path".to_owned());
    }
    if href.split('/').any(|segment| segment == "..") {
        return Err("link target traverses parent directories".to_owned());
    }
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
    {
        return Ok(());
    }
    let Some((nature, rest)) = href.split_once(':') else {
        return Err(
            "link target is neither an absolute URL nor a Nature:Identifier reference".to_owned(),
        );
    };
    if nature.is_empty() {
        return Err("link target has an empty nature".to_owned());
    }
    if rest.is_empty() {
        return Err("link target has an empty identifier".to_owned());
    }
    if rest.contains(':') {
        return Err("link target contains more than one ':' separator".to_owned());
    }
    let identifier = rest.split('#').next().unwrap_or("");
    if identifier.is_empty() {
        return Err("link target has an empty internal identifier".to_owned());
    }
    if identifier.contains("..") {
        return Err("link target identifier traverses parent paths".to_owned());
    }
    Ok(())
}

/// Parse a `dc:relation` value strictly as `Nature:Identifier`.
fn parse_relation_value(raw: &str) -> Result<ParsedRelation, String> {
    let Some((nature, id)) = raw.split_once(':') else {
        return Err("relation value has no Nature:Identifier separator".to_owned());
    };
    if nature.is_empty() {
        return Err("relation value has an empty nature".to_owned());
    }
    if id.is_empty() {
        return Err("relation value has an empty identifier".to_owned());
    }
    if id.contains(':') {
        return Err("relation value contains more than one ':' separator".to_owned());
    }
    if id.contains('\\') || id.contains("..") || id.chars().any(char::is_control) {
        return Err("relation identifier is not a safe internal reference".to_owned());
    }
    Ok(ParsedRelation {
        relation_type: None,
        nature: nature.to_owned(),
        id: id.to_owned(),
    })
}

/// Port of the Python `_parse_bofip_path` taxonomy derivation, including its
/// fallbacks when the archive layout is not the canonical feed layout.
fn parse_bofip_path(file_path: &str) -> BofipPathInfo {
    let normalized = file_path.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').collect();
    let dir_parts: &[&str] = if parts.is_empty() {
        &[]
    } else {
        &parts[..parts.len() - 1]
    };

    let Some(contenu_index) = dir_parts.iter().position(|part| *part == "Contenu") else {
        return BofipPathInfo {
            category_path: dir_parts.join("/"),
            document_type: None,
            domain: None,
            document_number: dir_parts
                .len()
                .checked_sub(2)
                .map(|index| dir_parts[index].to_owned()),
            version_date: dir_parts.last().map(|part| (*part).to_owned()),
        };
    };

    let post: &[&str] = &dir_parts[contenu_index + 1..];
    let docs_index = dir_parts
        .iter()
        .position(|part| part.eq_ignore_ascii_case("documents"))
        .unwrap_or(contenu_index);
    BofipPathInfo {
        category_path: dir_parts[docs_index..].join("/"),
        document_type: post.first().map(|part| (*part).to_owned()),
        domain: if post.len() >= 4 {
            Some(post[1].to_owned())
        } else {
            None
        },
        document_number: post
            .len()
            .checked_sub(2)
            .map(|index| post[index].to_owned()),
        version_date: post.last().map(|part| (*part).to_owned()),
    }
}

/// Canonical source-ID resolution, in the Python order: document number,
/// `/bofip/` URL segment, `identifiant=` URL parameter, `contenu_id`, then
/// the path-derived fallback.
fn resolve_source_id(
    document_number: Option<&str>,
    bofip_url: Option<&str>,
    contenu_id: Option<&str>,
    source_path: &str,
) -> Result<String, ParseError> {
    if let Some(number) = document_number {
        return Ok(number.to_owned());
    }
    if let Some(url) = bofip_url
        && url.contains("/bofip/")
    {
        let segment = url.rsplit('/').nth(1).unwrap_or("");
        let id = segment.split('.').next().unwrap_or("");
        if !id.is_empty() {
            return Ok(id.to_owned());
        }
    }
    if let Some(url) = bofip_url
        && let Some((_, id)) = url.split_once("identifiant=")
        && !id.is_empty()
    {
        return Ok(id.to_owned());
    }
    if let Some(contenu_id) = contenu_id {
        return Ok(contenu_id.to_owned());
    }
    let derived = source_path
        .replace("/document.xml", "")
        .replace('\\', "/")
        .replace('/', "_");
    if derived.is_empty() {
        return Err(ParseError::MissingField("dc:identifier"));
    }
    Ok(derived)
}

#[allow(clippy::too_many_arguments)]
fn finalize_document(
    doc: BofipDoc,
    extractor: HtmlTextExtractor,
    html_bytes: &[u8],
    source_path: &str,
    artifact: &SourceArtifact,
    retrieved_at: DateTime<Utc>,
    member_digest: Sha256Digest,
    chunk_spec: &ChunkSpec,
    warnings: &mut Vec<ParseWarning>,
) -> Result<ParsedDocument, ParseError> {
    warnings.extend(extractor.warnings);
    let title = doc.scalar("title").map(str::to_owned);
    let raw_date = doc.scalar("date").map(str::to_owned);
    let publication_date = raw_date
        .as_deref()
        .and_then(|value| NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").ok());

    // Last http identifier is the URL, last non-http one the document number
    // (matching the Python oracle's overwrite semantics).
    let mut document_number: Option<String> = None;
    let mut bofip_url: Option<String> = None;
    for identifier in &doc.identifiers {
        if identifier.starts_with("http") {
            bofip_url = Some(identifier.clone());
        } else {
            document_number = Some(identifier.clone());
        }
    }

    // Deduplicate subjects first-seen, then sort (Python parity).
    let mut seen = HashSet::new();
    let mut subjects: Vec<String> = Vec::new();
    for subject in &doc.subjects {
        if seen.insert(subject.clone()) {
            subjects.push(subject.clone());
        }
    }
    subjects.sort();

    let mut relations = Vec::new();
    let mut malformed = Vec::new();
    for raw in &doc.relations {
        match parse_relation_value(&raw.value) {
            Ok(mut parsed) => {
                parsed.relation_type = raw.relation_type.clone();
                relations.push(parsed);
            }
            Err(reason) => malformed.push(MalformedRelation {
                value: raw.value.clone(),
                reason,
            }),
        }
    }
    if !malformed.is_empty() {
        warnings.push(ParseWarning {
            code: "BOFIP_MALFORMED_RELATION".to_owned(),
            message: format!(
                "document {source_path:?} has {} malformed dc:relation value(s)",
                malformed.len()
            ),
        });
    }

    let contenu_id = doc.scalar("contenu_id").map(str::to_owned);
    let contenu_type = doc.scalar("contenu_type").map(str::to_owned);
    let path_info = parse_bofip_path(source_path);
    let data_ref = doc.scalar("dataRef").map(str::to_owned);
    if data_ref.is_none() {
        warnings.push(ParseWarning {
            code: "BOFIP_MISSING_DATAREF".to_owned(),
            message: format!("document {source_path:?} declares no parts/part/dataRef"),
        });
    } else if data_ref.as_deref() != Some(DEFAULT_DATA_REF) {
        warnings.push(ParseWarning {
            code: "BOFIP_UNEXPECTED_DATAREF".to_owned(),
            message: format!(
                "document {source_path:?} references data part {data_ref:?}, not {DEFAULT_DATA_REF:?}"
            ),
        });
    }
    let element_path = data_ref
        .clone()
        .unwrap_or_else(|| DEFAULT_DATA_REF.to_owned());

    let source_id = resolve_source_id(
        document_number.as_deref(),
        bofip_url.as_deref(),
        contenu_id.as_deref(),
        source_path,
    )?;

    let document_kind = contenu_type
        .clone()
        .or_else(|| doc.document_type_attr.clone())
        .unwrap_or_else(|| "Contenu".to_owned());

    // Python's legacy embedding-context prefix, preserved as unit metadata.
    let mut context_parts: Vec<String> = Vec::new();
    if let Some(title) = &title {
        context_parts.push(title.clone());
    }
    if let Some(contenu_type) = &contenu_type {
        context_parts.push(format!("Type: {contenu_type}"));
    }
    if !subjects.is_empty() {
        context_parts.push(format!("Domaine: {}", subjects.join("_")));
    }
    if !path_info.category_path.is_empty() {
        context_parts.push(format!("Chemin: {}", path_info.category_path));
    }
    if let Some(raw_date) = &raw_date {
        context_parts.push(format!("Date de publication: {raw_date}"));
    }
    let title_context = if context_parts.is_empty() {
        None
    } else {
        Some(context_parts.join("\n"))
    };

    let body_text = extractor.lines.join("\n");
    let body_text = if body_text.trim().is_empty() {
        None
    } else {
        Some(body_text)
    };
    if body_text.is_none() {
        warnings.push(ParseWarning {
            code: "BOFIP_EMPTY_BODY".to_owned(),
            message: format!("document {source_path:?} has no extractable data.html body"),
        });
    }

    let data_html_sha256 = Sha256Digest::of_bytes(html_bytes).to_hex();
    let raw_metadata = serde_json::json!({
        "source_path": source_path,
        "title": title,
        "publication_date": raw_date,
        "creator": doc.scalar("creator"),
        "publisher": doc.scalar("publisher"),
        "format": doc.scalar("format"),
        "source": doc.scalar("source"),
        "language": doc.scalar("language"),
        "coverage": doc.scalar("coverage"),
        "rights": doc.scalar("rights"),
        "identifiers": doc.identifiers,
        "document_number": document_number,
        "bofip_url": bofip_url,
        "subjects": subjects,
        "relations": relations,
        "relations_malformed": malformed,
        "contenu_id": contenu_id,
        "contenu_type": contenu_type,
        "contenu_niveau": doc.scalar("contenu_niveau"),
        "contenu_directeur_publication": doc.scalar("contenu_directeur_publication"),
        "contenu_isbn": doc.scalar("contenu_isbn"),
        "document_type": doc.document_type_attr,
        "data_ref": data_ref,
        "data_type": doc.scalar("dataType"),
        "category_path": path_info.category_path,
        "taxonomy": {
            "document_type": path_info.document_type,
            "domain": path_info.domain,
            "document_number": path_info.document_number,
            "version_date": path_info.version_date,
        },
        "data_html_sha256": data_html_sha256,
        "link_targets": extractor.link_targets,
    });
    let mut document_raw_metadata = raw_metadata.clone();
    if let Some(object) = document_raw_metadata.as_object_mut() {
        object.remove("source_path");
    }

    let document_digest = document_content_digest(
        Corpus::Bofip,
        &source_id,
        &document_kind,
        None,
        title.as_deref(),
        bofip_url.as_deref(),
    );
    let doc_id = document_id(Corpus::Bofip, &source_id);

    let version_key = raw_date
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("undated")
        .to_owned();
    let version_digest = version_content_digest(
        doc_id,
        &version_key,
        None,
        None,
        ValidityState::Unknown,
        publication_date,
        "UNKNOWN",
        &artifact.artifact_id,
        &raw_metadata,
    );
    let ver_id = version_id(doc_id, &version_key, version_digest);

    let document = LegalDocument {
        document_id: doc_id,
        corpus: Corpus::Bofip,
        source_id: source_id.clone(),
        document_kind,
        parent_source_id: None,
        title: title.clone(),
        canonical_uri: bofip_url.clone(),
        raw_metadata: document_raw_metadata,
        first_seen_at: retrieved_at,
        content_digest: document_digest,
    };

    let version = LegalVersion {
        version_id: ver_id,
        document_id: doc_id,
        version_key,
        valid_from: None,
        valid_to: None,
        validity_state: ValidityState::Unknown,
        publication_date,
        status: "UNKNOWN".to_owned(),
        source_artifact_id: artifact.artifact_id.clone(),
        content_digest: version_digest,
        raw_metadata: raw_metadata.clone(),
    };

    let mut units = Vec::new();
    let mut chunks = Vec::new();
    if let Some(body_text) = body_text {
        let unit_digest = unit_content_digest(
            "bofip_body",
            1,
            source_path,
            &element_path,
            member_digest,
            &body_text,
            BOFIP_NORMALIZER_VERSION,
        );
        let uid = unit_id(ver_id, "bofip_body", 1, unit_digest);
        let unit = TextUnit {
            unit_id: uid,
            version_id: Some(ver_id),
            document_id: doc_id,
            unit_kind: "bofip_body".to_owned(),
            ordinal: 1,
            source_path: source_path.to_owned(),
            source_element_path: element_path,
            source_member_digest: member_digest,
            raw_start: None,
            raw_end: None,
            title_context,
            raw_text: Some(body_text.clone()),
            display_text: body_text,
            content_digest: unit_digest,
            normalizer_version: BOFIP_NORMALIZER_VERSION.to_owned(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use frenchadmin_domain::ArtifactId;

    fn artifact() -> SourceArtifact {
        SourceArtifact {
            artifact_id: ArtifactId("sha256:test".into()),
            corpus: Corpus::Bofip,
            source_key: "document.xml".into(),
            source_url: "https://example.invalid/document.xml".into(),
            source_digest: None,
            sha256: Sha256Digest::of_bytes(b"fixture"),
            byte_length: 0,
            retrieved_at: Utc::now(),
            source_published_at: None,
            license_id: "test".into(),
            local_path: "document.xml".into(),
        }
    }

    const GOLDEN_PATH_3891: &str =
        "BOFiP/documents/Contenu/Commentaire/IF/3891-PGP/2026-12-09/document.xml";
    const GOLDEN_PATH_117: &str =
        "BOFiP/documents/Contenu/Commentaire/IF/117-PGP/2026-12-09/document.xml";

    fn parse_pair(xml: &[u8], html: &[u8], source_path: &str) -> Result<ParseReport, ParseError> {
        parse_bofip_member(
            xml,
            html,
            source_path,
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
    }

    fn golden(number: &str, source_path: &str) -> (Vec<u8>, Vec<u8>) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/bofip")
            .join(number);
        let xml = std::fs::read(dir.join("document.xml")).unwrap();
        let html = std::fs::read(dir.join("data.html")).unwrap();
        let _ = source_path;
        (xml, html)
    }

    use std::path::PathBuf;

    fn metadata_xml(body: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<document type="Contenu">
  <parts><part>
    <dataType>text/html</dataType>
    <dataRef>data.html</dataRef>
  </part></parts>
  <dc:dublincore xmlns:dc="http://purl.org/dc/elements/1.1">{body}</dc:dublincore>
  <bofip:bodgfip xmlns:bofip="https://bofip.impots.gouv.fr">
    <bofip:contenu_type>Commentaire</bofip:contenu_type>
    <bofip:contenu_id>BOI-TEST-ID</bofip:contenu_id>
  </bofip:bodgfip>
</document>"#
        )
    }

    const SIMPLE_HTML: &[u8] =
        b"<html><head><title>head</title></head><body><p>Corps du document.</p></body></html>";

    #[test]
    fn parses_golden_pair_with_metadata_relations_and_body() {
        let (xml, html) = golden("3891-PGP", GOLDEN_PATH_3891);
        let report = parse_pair(&xml, &html, GOLDEN_PATH_3891).unwrap();
        assert_eq!(report.documents.len(), 1);
        assert!(report.warnings.is_empty(), "{:#?}", report.warnings);
        let parsed = &report.documents[0];

        assert_eq!(parsed.document.source_id, "3891-PGP");
        assert_eq!(parsed.document.document_kind, "Commentaire");
        assert_eq!(parsed.document.corpus, Corpus::Bofip);
        assert_eq!(
            parsed.document.title.as_deref(),
            Some(
                "IF - Taxe foncière sur les propriétés non bâties - Champ d’application et territorialité - Propriétés imposables"
            )
        );
        assert_eq!(
            parsed.document.canonical_uri.as_deref(),
            Some(
                "https://bofip.impots.gouv.fr/bofip/3891-PGP.html/identifiant=BOI-IF-TFNB-10-30-20261209"
            )
        );
        assert!(parsed.document.raw_metadata.get("source_path").is_none());

        assert_eq!(parsed.version.version_key, "2026-12-09");
        assert_eq!(
            parsed.version.publication_date,
            NaiveDate::from_ymd_opt(2026, 12, 9)
        );
        assert_eq!(parsed.version.validity_state, ValidityState::Unknown);
        assert_eq!(parsed.version.status, "UNKNOWN");
        assert_eq!(
            parsed.version.raw_metadata["contenu_id"],
            "BOI-IF-TFNB-10-30-20261209"
        );
        assert_eq!(
            parsed.version.raw_metadata["category_path"],
            "documents/Contenu/Commentaire/IF/3891-PGP/2026-12-09"
        );
        assert_eq!(parsed.version.raw_metadata["taxonomy"]["domain"], "IF");
        assert_eq!(
            parsed.version.raw_metadata["taxonomy"]["document_type"],
            "Commentaire"
        );
        assert_eq!(
            parsed.version.raw_metadata["taxonomy"]["version_date"],
            "2026-12-09"
        );
        assert_eq!(
            parsed.version.raw_metadata["subjects"],
            serde_json::json!(["IF", "TFNB"])
        );
        // Every relation type is preserved with its direction, including the
        // non-Contenu reference Python's colon-splitting mishandles.
        let relations = parsed.version.raw_metadata["relations"].as_array().unwrap();
        assert_eq!(relations.len(), 9);
        assert!(
            relations
                .iter()
                .all(|relation| relation["relation_type"] == "references")
        );
        assert!(
            relations
                .iter()
                .any(|relation| relation["nature"] == "Contenu" && relation["id"] == "117-PGP")
        );
        assert!(
            relations
                .iter()
                .any(|relation| relation["nature"] == "Actualite" && relation["id"] == "15188-PGP")
        );

        // The data.html digest binds body content into version identity.
        assert_eq!(
            parsed.version.raw_metadata["data_html_sha256"],
            Sha256Digest::of_bytes(&html).to_hex()
        );

        // Body extraction: head skipped, inline text stays inline, block
        // boundaries produce lines.
        assert_eq!(parsed.units.len(), 1);
        let unit = &parsed.units[0];
        assert_eq!(unit.unit_kind, "bofip_body");
        assert_eq!(unit.source_element_path, "data.html");
        assert_eq!(unit.normalizer_version, BOFIP_NORMALIZER_VERSION);
        assert_eq!(unit.source_member_digest, report.member_digest);
        let text = &unit.display_text;
        assert!(
            text.starts_with("Actualité liée : [node:date:15188-PGP] :"),
            "{}",
            &text[..80.min(text.len())]
        );
        assert!(
            text.contains("En application de l’article 1393 du code général des impôts (CGI), la taxe foncière"),
            "inline span text was split: {}",
            &text[..200.min(text.len())]
        );
        assert!(text.contains("\nles terres en friches (CE, décision du 24 avril 1974) ;"));
        assert!(
            !text.contains("Propriétés imposables</title>") && !text.contains("<title>"),
            "head content leaked into body"
        );
        assert!(!parsed.chunks.is_empty());

        // The Python legacy context prefix lives in title_context metadata.
        let context = unit.title_context.as_deref().unwrap();
        assert!(context.contains("Chemin: documents/Contenu/Commentaire/IF/3891-PGP/2026-12-09"));
        assert!(context.contains("Domaine: IF_TFNB"));
        assert!(context.contains("Type: Commentaire"));

        // Link targets are validated metadata.
        let targets = parsed.version.raw_metadata["link_targets"]
            .as_array()
            .unwrap();
        assert_eq!(targets.len(), 12);
        assert!(targets.iter().any(|t| t == "Actualit%C3%A9:15188-PGP"));
    }

    #[test]
    fn golden_pair_117_references_sibling_document() {
        let (xml, html) = golden("117-PGP", GOLDEN_PATH_117);
        let report = parse_pair(&xml, &html, GOLDEN_PATH_117).unwrap();
        assert!(report.warnings.is_empty(), "{:#?}", report.warnings);
        let parsed = &report.documents[0];
        assert_eq!(parsed.document.source_id, "117-PGP");
        assert_eq!(
            parsed.version.raw_metadata["subjects"],
            serde_json::json!(["IF", "TFB"])
        );
        let relations = parsed.version.raw_metadata["relations"].as_array().unwrap();
        assert_eq!(relations.len(), 5);
        assert!(
            relations
                .iter()
                .any(|relation| relation["id"] == "3891-PGP")
        );
        assert_eq!(parsed.units.len(), 1);
    }

    #[test]
    fn relation_parsing_is_strict_and_preserves_all_directions() {
        let metadata = metadata_xml(
            r#"
    <dc:title>Test</dc:title>
    <dc:date>2026-01-01</dc:date>
    <dc:relation type="references">Contenu:100-PGP</dc:relation>
    <dc:relation type="isReferencedBy">Contenu:101-PGP</dc:relation>
    <dc:relation type="requires">Contenu:102-PGP</dc:relation>
    <dc:relation type="isRequiredBy">Contenu:103-PGP</dc:relation>
    <dc:relation>Contenu:104-PGP</dc:relation>
    <dc:relation type="references">no-colon-here</dc:relation>
    <dc:relation type="references">:100-PGP</dc:relation>
    <dc:relation type="references">Contenu:</dc:relation>
    <dc:relation type="references">Contenu:10:4-PGP</dc:relation>
    <dc:relation type="references">Contenu:../etc</dc:relation>"#,
        );
        let report = parse_pair(metadata.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap();
        let parsed = &report.documents[0];
        let relations = parsed.version.raw_metadata["relations"].as_array().unwrap();
        // All five well-formed relations survive, with direction.
        assert_eq!(relations.len(), 5);
        assert!(relations.iter().any(|r| r["relation_type"] == "requires"));
        assert!(
            relations
                .iter()
                .any(|r| r["relation_type"] == serde_json::Value::Null)
        );
        // Malformed values warn and are preserved for review, never dropped.
        let malformed = parsed.version.raw_metadata["relations_malformed"]
            .as_array()
            .unwrap();
        assert_eq!(malformed.len(), 5);
        assert!(malformed.iter().any(|r| r["value"] == "no-colon-here"));
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.code == "BOFIP_MALFORMED_RELATION")
        );
    }

    #[test]
    fn source_id_resolution_matches_the_parity_order() {
        // document number wins.
        let metadata = metadata_xml(
            r#"
    <dc:title>T</dc:title>
    <dc:identifier>DOC-1</dc:identifier>
    <dc:identifier>https://bofip.impots.gouv.fr/bofip/77-PGP.html/identifiant=BOI-X</dc:identifier>"#,
        );
        let report = parse_pair(metadata.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap();
        assert_eq!(report.documents[0].document.source_id, "DOC-1");

        // Then the /bofip/ URL segment.
        let metadata = metadata_xml(
            r#"
    <dc:title>T</dc:title>
    <dc:identifier>https://bofip.impots.gouv.fr/bofip/77-PGP.html/identifiant=BOI-X</dc:identifier>"#,
        );
        let report = parse_pair(metadata.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap();
        assert_eq!(report.documents[0].document.source_id, "77-PGP");

        // Then identifiant=.
        let metadata = metadata_xml(
            r#"
    <dc:title>T</dc:title>
    <dc:identifier>https://example.fr/doc?identifiant=BOI-ID-1</dc:identifier>"#,
        );
        let report = parse_pair(metadata.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap();
        assert_eq!(report.documents[0].document.source_id, "BOI-ID-1");

        // Then contenu_id.
        let metadata = metadata_xml(
            r#"
    <dc:title>T</dc:title>"#,
        );
        let report = parse_pair(metadata.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap();
        assert_eq!(report.documents[0].document.source_id, "BOI-TEST-ID");

        // Finally the path-derived fallback, exactly like Python — no
        // identifiers and no contenu_id at all.
        let bare = r#"<?xml version="1.0" encoding="UTF-8"?>
<document type="Contenu">
  <dc:dublincore xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></dc:dublincore>
</document>"#;
        let report = parse_pair(
            bare.as_bytes(),
            SIMPLE_HTML,
            "BOFiP/documents/Contenu/Commentaire/IF/5-PGP/2026-01-01/document.xml",
        )
        .unwrap();
        assert_eq!(
            report.documents[0].document.source_id,
            "BOFiP_documents_Contenu_Commentaire_IF_5-PGP_2026-01-01"
        );
    }

    #[test]
    fn subjects_are_deduplicated_first_seen_then_sorted() {
        let metadata = metadata_xml(
            r#"
    <dc:title>T</dc:title>
    <dc:subject>ZZ</dc:subject>
    <dc:subject>AA</dc:subject>
    <dc:subject>ZZ</dc:subject>
    <dc:subject>MM</dc:subject>"#,
        );
        let report = parse_pair(metadata.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap();
        assert_eq!(
            report.documents[0].version.raw_metadata["subjects"],
            serde_json::json!(["AA", "MM", "ZZ"])
        );
    }

    #[test]
    fn html_extraction_skips_active_content_and_keeps_inline_text() {
        let html = br#"<html><head><title>Ignored head title</title><script>var ignored = 1;</script><style>.a { color: red }</style></head>
<body><p>First <span>inline</span> part.</p><ul><li>one</li><li>two</li></ul><script>gone()</script><p>Second<br/>line</p></body></html>"#;
        let report = parse_pair(
            metadata_xml("<dc:title>T</dc:title>").as_bytes(),
            html,
            "BOFiP/x/document.xml",
        )
        .unwrap();
        let unit = &report.documents[0].units[0];
        let lines: Vec<&str> = unit.display_text.split('\n').collect();
        assert_eq!(
            lines,
            vec!["First inline part.", "one", "two", "Second", "line"]
        );
        assert!(!unit.display_text.contains("ignored"));
        assert!(!unit.display_text.contains("Ignored head title"));
    }

    #[test]
    fn unsafe_link_targets_are_rejected_with_warnings() {
        let html = br#"<html><body><p>Text
        <a href="javascript:alert(1)">a</a>
        <a href="../secret">b</a>
        <a href="/absolute">c</a>
        <a href="bad\path">d</a>
        <a href="Contenu:312-PGP#anchor">ok</a>
        <a href="https://example.fr/x">url</a>
        </p></body></html>"#;
        let report = parse_pair(
            metadata_xml("<dc:title>T</dc:title>").as_bytes(),
            html,
            "BOFiP/x/document.xml",
        )
        .unwrap();
        let parsed = &report.documents[0];
        let targets = parsed.version.raw_metadata["link_targets"]
            .as_array()
            .unwrap();
        assert_eq!(targets.len(), 2);
        assert!(targets.iter().any(|t| t == "Contenu:312-PGP#anchor"));
        assert!(targets.iter().any(|t| t == "https://example.fr/x"));
        let unsafe_count = report
            .warnings
            .iter()
            .filter(|w| w.code == "BOFIP_UNSAFE_LINK")
            .count();
        assert_eq!(unsafe_count, 4, "{:#?}", report.warnings);
    }

    #[test]
    fn missing_and_unexpected_data_refs_warn() {
        let no_parts = r#"<?xml version="1.0" encoding="UTF-8"?>
<document type="Contenu">
  <dc:dublincore xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></dc:dublincore>
</document>"#;
        let report = parse_pair(no_parts.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap();
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.code == "BOFIP_MISSING_DATAREF")
        );
        assert_eq!(
            report.documents[0].units[0].source_element_path,
            "data.html"
        );

        let other_ref = r#"<?xml version="1.0" encoding="UTF-8"?>
<document type="Contenu">
  <parts><part><dataType>text/html</dataType><dataRef>other.html</dataRef></part></parts>
  <dc:dublincore xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></dc:dublincore>
</document>"#;
        let report = parse_pair(other_ref.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap();
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.code == "BOFIP_UNEXPECTED_DATAREF")
        );
        assert_eq!(
            report.documents[0].units[0].source_element_path,
            "other.html"
        );
    }

    #[test]
    fn missing_title_warns_and_non_utf8_parts_are_rejected() {
        let report = parse_pair(
            metadata_xml("<dc:date>2026-01-01</dc:date>").as_bytes(),
            SIMPLE_HTML,
            "BOFiP/x/document.xml",
        )
        .unwrap();
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.code == "BOFIP_MISSING_TITLE")
        );

        let error = parse_pair(
            metadata_xml("<dc:title>T</dc:title>").as_bytes(),
            &b"<html><body>\xff\xfe</body></html>"[..],
            "BOFiP/x/document.xml",
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::Utf8(_)), "{error}");

        let latin1 = r#"<?xml version="1.0" encoding="ISO-8859-1"?>
<document type="Contenu">
  <dc:dublincore xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>T</dc:title></dc:dublincore>
</document>"#;
        let error = parse_pair(latin1.as_bytes(), SIMPLE_HTML, "BOFiP/x/document.xml").unwrap_err();
        assert!(
            matches!(error, ParseError::UnsupportedEncoding(_)),
            "{error}"
        );
    }

    #[test]
    fn empty_body_warns_and_produces_no_units() {
        let html = b"<html><body><p>  </p><div></div></body></html>";
        let report = parse_pair(
            metadata_xml("<dc:title>T</dc:title>").as_bytes(),
            html,
            "BOFiP/x/document.xml",
        )
        .unwrap();
        let parsed = &report.documents[0];
        assert!(parsed.units.is_empty());
        assert!(parsed.chunks.is_empty());
        assert!(report.warnings.iter().any(|w| w.code == "BOFIP_EMPTY_BODY"));
    }

    #[test]
    fn member_digest_covers_both_parts_and_binds_version_identity() {
        let (xml, html) = golden("3891-PGP", GOLDEN_PATH_3891);
        let first = parse_pair(&xml, &html, GOLDEN_PATH_3891).unwrap();
        let second = parse_pair(&xml, &html, GOLDEN_PATH_3891).unwrap();
        assert_eq!(first.member_digest, second.member_digest);

        let mut changed_html = html.clone();
        changed_html.extend_from_slice(b"<!-- late edit -->");
        let changed = parse_pair(&xml, &changed_html, GOLDEN_PATH_3891).unwrap();
        assert_ne!(first.member_digest, changed.member_digest);
        assert_ne!(
            first.documents[0].version.version_id, changed.documents[0].version.version_id,
            "a body change must not collapse into the same version identity"
        );
        assert_eq!(
            first.documents[0].document.document_id,
            changed.documents[0].document.document_id
        );
    }

    #[test]
    fn enforces_member_and_text_limits() {
        let (xml, html) = golden("3891-PGP", GOLDEN_PATH_3891);
        let limits = ParseLimits {
            max_total_text_bytes: 64,
            ..ParseLimits::default()
        };
        let error = parse_bofip_member(
            &xml,
            &html,
            GOLDEN_PATH_3891,
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &limits,
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::LimitExceeded { .. }), "{error}");

        let limits = ParseLimits {
            max_member_bytes: 100,
            ..ParseLimits::default()
        };
        let error = parse_bofip_member(
            &xml,
            &html,
            GOLDEN_PATH_3891,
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
                    limit: "member bytes",
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn parse_member_rejects_the_single_bytes_contract_for_bofip() {
        let error = crate::parse_member(
            Corpus::Bofip,
            b"<document/>",
            "document.xml",
            &artifact(),
            Utc::now(),
            &ChunkSpec::default(),
            &ParseLimits::default(),
        )
        .unwrap_err();
        assert!(matches!(error, ParseError::UnsupportedCorpus(_)), "{error}");
        assert!(error.to_string().contains("parse_bofip_member"));
    }
}
