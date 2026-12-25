//! Local stdio MCP (JSON-RPC 2.0) server exposing the typed tools from
//! `04-specs/api-mcp.md` backed directly by `SqliteStore`.

use std::io::{self, BufRead, Write};

use chrono::NaiveDate;
use frenchadmin_crossref::{RelationKind, ReviewAction, ReviewItemState};
use frenchadmin_domain::Corpus;
use frenchadmin_store_sqlite::SqliteStore;
use frenchadmin_store_sqlite::extensions::SubmitReviewRequest;
use serde_json::{Value, json};

use crate::store::AppStore;

pub fn run_mcp_stdio(store: &SqliteStore) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(err) => {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {err}") }
                });
                writeln!(out, "{resp}")?;
                out.flush()?;
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        let resp = match handle_method(store, method, &params) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, msg)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })
            }
        };
        if !id.is_null() {
            writeln!(out, "{resp}")?;
            out.flush()?;
        }
    }
    Ok(())
}

pub async fn run_mcp_stdio_app_store(store: &AppStore) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(err) => {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {err}") }
                });
                writeln!(out, "{resp}")?;
                out.flush()?;
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        let resp = match handle_method_async(store, method, &params).await {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, msg)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })
            }
        };
        if !id.is_null() {
            writeln!(out, "{resp}")?;
            out.flush()?;
        }
    }
    Ok(())
}

pub async fn handle_method_async(
    store: &AppStore,
    method: &str,
    params: &Value,
) -> Result<Value, (i32, String)> {
    if let Some(sqlite) = store.as_sqlite() {
        return handle_method(sqlite, method, params);
    }
    match method {
        "initialize" | "tools/list" => Ok(static_mcp_response(method)),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .ok_or((-32602, "missing tool name".to_owned()))?;
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let payload = call_tool_async(store, name, &args).await?;
            Ok(json!({
                "content": [{ "type": "text", "text": serde_json::to_string(&payload).unwrap_or_default() }],
                "isError": false
            }))
        }
        other => Err((-32601, format!("method not found: {other}"))),
    }
}

fn static_mcp_response(method: &str) -> Value {
    match method {
        "initialize" => json!({
            "protocolVersion": "2024-11-05",
            "serverInfo": { "name": "frenchadmin-mcp", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": { "tools": {} }
        }),
        _ => json!({
            "tools": [
                { "name": "search_legal_sources", "description": "Search French tax law corpora (LEGI, BOFiP, JADE). Pass facts_date (YYYY-MM-DD) for applicability conclusions." },
                { "name": "get_document", "description": "Fetch canonical document, versions, units, and provenance." },
                { "name": "get_document_versions", "description": "Fetch the temporal version timeline for a document." },
                { "name": "get_graph_neighborhood", "description": "Expand relation graph neighborhood with depth, relation, and date filters." },
                { "name": "get_corpus_status", "description": "Return corpus counts, schema version, and database fingerprint." },
                { "name": "list_review_items", "description": "List public-corpus human review queue items." },
                { "name": "submit_review", "description": "Append an immutable human review event for a public-corpus item." },
                {
                    "name": "diff_document_versions",
                    "description": "Compute deterministic line diff between two versions of a legal document.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "corpus": { "type": "string", "enum": ["legi", "bofip", "jade"] },
                            "source_id": { "type": "string" },
                            "from": { "type": "string" },
                            "to": { "type": "string" }
                        },
                        "required": ["corpus", "source_id"]
                    }
                },
                {
                    "name": "get_reverse_citations",
                    "description": "List incoming BOFiP/JADE/LEGI citations pointing at a document, optionally filtered by facts_date.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "entity_id": { "type": "string" },
                            "facts_date": { "type": "string" },
                            "limit": { "type": "integer" }
                        },
                        "required": ["entity_id"]
                    }
                },
                {
                    "name": "lookup_citation",
                    "description": "Direct citation jump lookup (LEGIARTI, BOI-..., docket number, or article title).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "q": { "type": "string" },
                            "limit": { "type": "integer" }
                        },
                        "required": ["q"]
                    }
                },
                {
                    "name": "build_evidence_pack",
                    "description": "Build a deterministic local evidence pack (no remote synthesis) with provenance and L. 80 A notes.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string" },
                            "facts_date": { "type": "string" },
                            "limit": { "type": "integer" }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "audit_citations",
                    "description": "Extract and audit every legal citation in a draft text against the local corpus at facts_date (never persists draft text).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "text": { "type": "string" },
                            "facts_date": { "type": "string" }
                        },
                        "required": ["text"]
                    }
                },
                {
                    "name": "check_opposability",
                    "description": "Check L. 80 A / L. 80 B opposability and temporal applicability for a list of cited (corpus, source_id) references.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "refs": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "corpus": { "type": "string" },
                                        "source_id": { "type": "string" }
                                    },
                                    "required": ["corpus", "source_id"]
                                }
                            },
                            "facts_date": { "type": "string" }
                        },
                        "required": ["refs"]
                    }
                },
                {
                    "name": "get_article_bundle",
                    "description": "Return a 360-degree hierarchical view of a public legal document (text, opposability, BOFiP/rep_min doctrine, JADE/Judilibre rulings, treaties). Private cabinet notes are never exposed via MCP.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "corpus": { "type": "string" },
                            "source_id": { "type": "string" },
                            "facts_date": { "type": "string" }
                        },
                        "required": ["corpus", "source_id"]
                    }
                }
            ]
        }),
    }
}

async fn call_tool_async(
    store: &AppStore,
    name: &str,
    args: &Value,
) -> Result<Value, (i32, String)> {
    match name {
        "search_legal_sources" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or((-32602, "query is required".to_owned()))?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(10)
                .clamp(1, 50) as usize;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let hits = store
                .search(query.to_owned(), limit, facts_date)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(json!({ "hits": hits }))
        }
        "get_document" | "get_document_versions" => {
            let corpus_s = args
                .get("corpus")
                .and_then(Value::as_str)
                .ok_or((-32602, "corpus is required".to_owned()))?;
            let corpus: Corpus = corpus_s
                .parse()
                .map_err(|_| (-32602, format!("unknown corpus {corpus_s:?}")))?;
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "source_id is required".to_owned()))?;
            let view = store
                .get_document(corpus, source_id.to_owned())
                .await
                .map_err(|e| (-32000, e.to_string()))?
                .ok_or((-32004, "document not found".to_owned()))?;
            if name == "get_document_versions" {
                Ok(json!({ "document": view.document, "versions": view.versions }))
            } else {
                Ok(serde_json::to_value(view).unwrap_or(Value::Null))
            }
        }
        "get_graph_neighborhood" => {
            let seeds: Vec<String> = args
                .get("entity_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let depth = args.get("max_depth").and_then(Value::as_u64).unwrap_or(1) as u32;
            let n = store
                .graph_neighborhood(seeds, depth, 100, None, None, None)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(serde_json::to_value(n).unwrap_or(Value::Null))
        }
        "get_corpus_status" => {
            let status = store
                .database_status()
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(serde_json::to_value(status).unwrap_or(Value::Null))
        }
        "list_review_items" => {
            let state = match args.get("state").and_then(Value::as_str) {
                Some("pending") => Some(ReviewItemState::Pending),
                Some("claimed") => Some(ReviewItemState::Claimed),
                Some("resolved") => Some(ReviewItemState::Resolved),
                Some("deferred") => Some(ReviewItemState::Deferred),
                _ => None,
            };
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let items = store
                .list_review_items(state, limit)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(json!({ "items": items }))
        }
        "submit_review" => {
            let item_id = args
                .get("item_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "item_id is required".to_owned()))?;
            let reviewer_id = args
                .get("reviewer_id")
                .and_then(Value::as_str)
                .unwrap_or("mcp-reviewer");
            let action = match args.get("decision").and_then(Value::as_str).unwrap_or("") {
                "accept" => ReviewAction::Accept,
                "reject" => ReviewAction::Reject,
                "correct" => ReviewAction::Correct,
                "defer" => ReviewAction::Defer,
                other => return Err((-32602, format!("invalid decision {other:?}"))),
            };
            let rel: Option<RelationKind> = args
                .get("relation_kind")
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok());
            let note = args.get("note").and_then(Value::as_str).unwrap_or("");
            let input_digest = args
                .get("input_digest")
                .and_then(Value::as_str)
                .unwrap_or("mcp");
            let event = store
                .submit_review_event(
                    item_id.to_owned(),
                    reviewer_id.to_owned(),
                    action,
                    args.get("corrected_target")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    rel,
                    note.to_owned(),
                    input_digest.to_owned(),
                    args.get("idempotency_key")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                )
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(serde_json::to_value(event).unwrap_or(Value::Null))
        }
        "diff_document_versions" => {
            let corpus_s = args
                .get("corpus")
                .and_then(Value::as_str)
                .ok_or((-32602, "corpus is required".to_owned()))?;
            let corpus: Corpus = corpus_s
                .parse()
                .map_err(|_| (-32602, format!("unknown corpus {corpus_s:?}")))?;
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "source_id is required".to_owned()))?;
            let view = store
                .get_document(corpus, source_id.to_owned())
                .await
                .map_err(|e| (-32000, e.to_string()))?
                .ok_or((-32004, "document not found".to_owned()))?;
            let from_key = args.get("from").and_then(Value::as_str);
            let to_key = args.get("to").and_then(Value::as_str);
            build_version_diff_json(&view, from_key, to_key)
        }
        "get_reverse_citations" => {
            let entity_id = args
                .get("entity_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "entity_id is required".to_owned()))?;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            let mut backlinks = store
                .incoming_citations(entity_id.to_owned(), facts_date, limit)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            if backlinks.is_empty()
                && let Some((_, bare)) = entity_id.split_once(':')
            {
                backlinks = store
                    .incoming_citations(bare.to_owned(), facts_date, limit)
                    .await
                    .map_err(|e| (-32000, e.to_string()))?;
            }
            Ok(json!({ "entity_id": entity_id, "count": backlinks.len(), "backlinks": backlinks }))
        }
        "lookup_citation" => {
            let q = args
                .get("q")
                .and_then(Value::as_str)
                .ok_or((-32602, "q is required".to_owned()))?;
            let parsed = frenchadmin_retrieval::parse_lookup_query(q);
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
            let mut matches = store
                .lookup_documents(parsed.normalized.clone(), limit)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            if matches.is_empty() && parsed.normalized != q.trim() {
                matches = store
                    .lookup_documents(q.trim().to_owned(), limit)
                    .await
                    .map_err(|e| (-32000, e.to_string()))?;
            }
            Ok(json!({ "parsed": parsed, "matches": matches }))
        }
        "build_evidence_pack" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or((-32602, "query is required".to_owned()))?;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(8)
                .clamp(1, 20) as usize;
            let hits = store
                .search(query.to_owned(), limit, facts_date)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            let status = store
                .database_status()
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(build_mcp_evidence_pack(
                query,
                facts_date,
                &status.fingerprint,
                hits,
            ))
        }
        "audit_citations" => {
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or((-32602, "text is required".to_owned()))?;
            if text.len() > frenchadmin_retrieval::MAX_AUDIT_INPUT_BYTES {
                return Err((-32602, "text exceeds 256 KiB limit".to_owned()));
            }
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let report = crate::routes_practitioner::run_citation_audit(store, text, facts_date)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(serde_json::to_value(report).unwrap_or(Value::Null))
        }
        "check_opposability" => {
            let refs_val = args
                .get("refs")
                .cloned()
                .ok_or((-32602, "refs is required".to_owned()))?;
            let refs: Vec<crate::routes_practitioner::OpposabilityRef> =
                serde_json::from_value(refs_val).map_err(|e| (-32602, e.to_string()))?;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let report =
                crate::routes_practitioner::run_opposability_audit(store, &refs, facts_date)
                    .await
                    .map_err(|e| (-32000, e.to_string()))?;
            Ok(serde_json::to_value(report).unwrap_or(Value::Null))
        }
        "get_article_bundle" => {
            let corpus_s = args
                .get("corpus")
                .and_then(Value::as_str)
                .ok_or((-32602, "corpus is required".to_owned()))?;
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "source_id is required".to_owned()))?;
            let corpus: Corpus = corpus_s
                .parse()
                .map_err(|_| (-32602, format!("unknown corpus {corpus_s:?}")))?;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let view = store
                .get_document(corpus, source_id.to_owned())
                .await
                .map_err(|e| (-32000, e.to_string()))?
                .ok_or((-32004, "document not found".to_owned()))?;
            let entity_id = format!("{}:{source_id}", corpus.as_str());
            let mut bl = store
                .incoming_citations(entity_id.clone(), facts_date, 100)
                .await
                .unwrap_or_default();
            if bl.is_empty() {
                bl = store
                    .incoming_citations(source_id.to_owned(), facts_date, 100)
                    .await
                    .unwrap_or_default();
            }
            let bofip: Vec<_> = bl
                .iter()
                .filter(|b| b.source_corpus.as_deref() == Some("bofip"))
                .cloned()
                .collect();
            let jade: Vec<_> = bl
                .iter()
                .filter(|b| b.source_corpus.as_deref() == Some("jade"))
                .cloned()
                .collect();
            let ext_q = view
                .document
                .title
                .clone()
                .unwrap_or_else(|| source_id.to_owned());
            let ext = store
                .search_ext_documents(ext_q, None, 12)
                .await
                .unwrap_or_default();
            let rep_min: Vec<_> = ext
                .iter()
                .filter(|e| e.corpus == "rep_min")
                .cloned()
                .collect();
            let conventions: Vec<_> = ext
                .iter()
                .filter(|e| e.corpus == "convention_fiscale")
                .cloned()
                .collect();
            let judilibre: Vec<_> = ext
                .iter()
                .filter(|e| e.corpus == "judilibre_cass")
                .cloned()
                .collect();
            let opp = crate::routes_practitioner::run_opposability_audit(
                store,
                &[crate::routes_practitioner::OpposabilityRef {
                    corpus: corpus_s.to_owned(),
                    source_id: source_id.to_owned(),
                }],
                facts_date,
            )
            .await
            .map_err(|e| (-32000, e.to_string()))?;
            Ok(json!({
                "entity_id": entity_id,
                "facts_date": facts_date.map(|d| d.to_string()),
                "texte": { "document": view.document, "version_count": view.versions.len(), "opposability": opp.items.first() },
                "doctrine_opposable": { "bofip": bofip, "rep_min": rep_min },
                "jurisprudence": { "jade": jade, "judilibre_cass": judilibre },
                "conventions_fiscales": conventions,
                "cabinet_notes_included": false,
            }))
        }
        other => Err((-32601, format!("unknown tool: {other}"))),
    }
}

pub fn handle_method(
    store: &SqliteStore,
    method: &str,
    params: &Value,
) -> Result<Value, (i32, String)> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "serverInfo": { "name": "frenchadmin-mcp", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": { "tools": {} }
        })),
        "tools/list" => Ok(json!({
            "tools": [
                {
                    "name": "search_legal_sources",
                    "description": "Search French tax law corpora (LEGI, BOFiP, JADE). Pass facts_date (YYYY-MM-DD) for applicability conclusions."
                },
                {
                    "name": "get_document",
                    "description": "Fetch canonical document, versions, units, and provenance."
                },
                {
                    "name": "get_document_versions",
                    "description": "Fetch the temporal version timeline for a document."
                },
                {
                    "name": "get_graph_neighborhood",
                    "description": "Expand relation graph neighborhood with depth, relation, and date filters."
                },
                {
                    "name": "get_corpus_status",
                    "description": "Return corpus counts, schema version, and database fingerprint."
                },
                {
                    "name": "list_review_items",
                    "description": "List public-corpus human review queue items."
                },
                {
                    "name": "submit_review",
                    "description": "Append an immutable human review event for a public-corpus item."
                },
                {
                    "name": "diff_document_versions",
                    "description": "Compute deterministic line diff between two versions of a legal document.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "corpus": { "type": "string", "enum": ["legi", "bofip", "jade"] },
                            "source_id": { "type": "string" },
                            "from": { "type": "string" },
                            "to": { "type": "string" }
                        },
                        "required": ["corpus", "source_id"]
                    }
                },
                {
                    "name": "get_reverse_citations",
                    "description": "List incoming BOFiP/JADE/LEGI citations pointing at a document, optionally filtered by facts_date.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "entity_id": { "type": "string" },
                            "facts_date": { "type": "string" },
                            "limit": { "type": "integer" }
                        },
                        "required": ["entity_id"]
                    }
                },
                {
                    "name": "lookup_citation",
                    "description": "Direct citation jump lookup (LEGIARTI, BOI-..., docket number, or article title).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "q": { "type": "string" },
                            "limit": { "type": "integer" }
                        },
                        "required": ["q"]
                    }
                },
                {
                    "name": "build_evidence_pack",
                    "description": "Build a deterministic local evidence pack (no remote synthesis) with provenance and L. 80 A notes.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string" },
                            "facts_date": { "type": "string" },
                            "limit": { "type": "integer" }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "audit_citations",
                    "description": "Extract and audit every legal citation in a draft text against the local corpus at facts_date (never persists draft text).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "text": { "type": "string" },
                            "facts_date": { "type": "string" }
                        },
                        "required": ["text"]
                    }
                },
                {
                    "name": "check_opposability",
                    "description": "Check L. 80 A / L. 80 B opposability and temporal applicability for a list of cited (corpus, source_id) references.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "refs": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "corpus": { "type": "string" },
                                        "source_id": { "type": "string" }
                                    },
                                    "required": ["corpus", "source_id"]
                                }
                            },
                            "facts_date": { "type": "string" }
                        },
                        "required": ["refs"]
                    }
                },
                {
                    "name": "get_article_bundle",
                    "description": "Return a 360-degree hierarchical view of a public legal document (text, opposability, BOFiP/rep_min doctrine, JADE/Judilibre rulings, treaties). Private cabinet notes are never exposed via MCP.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "corpus": { "type": "string" },
                            "source_id": { "type": "string" },
                            "facts_date": { "type": "string" }
                        },
                        "required": ["corpus", "source_id"]
                    }
                }
            ]
        })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .ok_or((-32602, "missing tool name".to_owned()))?;
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let payload = call_tool(store, name, &args)?;
            Ok(json!({
                "content": [{ "type": "text", "text": serde_json::to_string(&payload).unwrap_or_default() }],
                "isError": false
            }))
        }
        other => Err((-32601, format!("method not found: {other}"))),
    }
}

fn call_tool(store: &SqliteStore, name: &str, args: &Value) -> Result<Value, (i32, String)> {
    match name {
        "search_legal_sources" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or((-32602, "query is required".to_owned()))?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(10)
                .clamp(1, 50) as usize;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let hits = store
                .search(query, limit, facts_date)
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(json!({ "hits": hits }))
        }
        "get_document" | "get_document_versions" => {
            let corpus_s = args
                .get("corpus")
                .and_then(Value::as_str)
                .ok_or((-32602, "corpus is required".to_owned()))?;
            let corpus: Corpus = corpus_s
                .parse()
                .map_err(|_| (-32602, format!("unknown corpus {corpus_s:?}")))?;
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "source_id is required".to_owned()))?;
            let view = store
                .get_document(corpus, source_id)
                .map_err(|e| (-32000, e.to_string()))?
                .ok_or((-32004, "document not found".to_owned()))?;
            if name == "get_document_versions" {
                Ok(json!({ "document": view.document, "versions": view.versions }))
            } else {
                Ok(serde_json::to_value(view).unwrap_or(Value::Null))
            }
        }
        "get_graph_neighborhood" => {
            let seeds: Vec<String> = args
                .get("entity_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let depth = args.get("max_depth").and_then(Value::as_u64).unwrap_or(1) as u32;
            let n = store
                .graph_neighborhood(&seeds, depth, 100, None, None, None)
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(serde_json::to_value(n).unwrap_or(Value::Null))
        }
        "get_corpus_status" => {
            let mut status = store
                .database_status()
                .map_err(|e| (-32000, e.to_string()))?;
            status.corpora = store.corpus_status().map_err(|e| (-32000, e.to_string()))?;
            Ok(serde_json::to_value(status).unwrap_or(Value::Null))
        }
        "list_review_items" => {
            let state = match args.get("state").and_then(Value::as_str) {
                Some("pending") => Some(ReviewItemState::Pending),
                Some("claimed") => Some(ReviewItemState::Claimed),
                Some("resolved") => Some(ReviewItemState::Resolved),
                Some("deferred") => Some(ReviewItemState::Deferred),
                _ => None,
            };
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let items = store
                .list_review_items(state, limit)
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(json!({ "items": items }))
        }
        "submit_review" => {
            let item_id = args
                .get("item_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "item_id is required".to_owned()))?;
            let reviewer_id = args
                .get("reviewer_id")
                .and_then(Value::as_str)
                .unwrap_or("mcp-reviewer");
            let action = match args.get("decision").and_then(Value::as_str).unwrap_or("") {
                "accept" => ReviewAction::Accept,
                "reject" => ReviewAction::Reject,
                "correct" => ReviewAction::Correct,
                "defer" => ReviewAction::Defer,
                other => return Err((-32602, format!("invalid decision {other:?}"))),
            };
            let rel: Option<RelationKind> = args
                .get("relation_kind")
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok());
            let note = args.get("note").and_then(Value::as_str).unwrap_or("");
            let input_digest = args
                .get("input_digest")
                .and_then(Value::as_str)
                .unwrap_or("mcp");
            let event = store
                .submit_review_event(&SubmitReviewRequest {
                    item_id,
                    reviewer_id,
                    action,
                    corrected_target_id: args.get("corrected_target").and_then(Value::as_str),
                    corrected_relation_kind: rel,
                    reason: note,
                    input_digest,
                    idempotency_key: args.get("idempotency_key").and_then(Value::as_str),
                })
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(serde_json::to_value(event).unwrap_or(Value::Null))
        }
        "diff_document_versions" => {
            let corpus_s = args
                .get("corpus")
                .and_then(Value::as_str)
                .ok_or((-32602, "corpus is required".to_owned()))?;
            let corpus: Corpus = corpus_s
                .parse()
                .map_err(|_| (-32602, format!("unknown corpus {corpus_s:?}")))?;
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "source_id is required".to_owned()))?;
            let view = store
                .get_document(corpus, source_id)
                .map_err(|e| (-32000, e.to_string()))?
                .ok_or((-32004, "document not found".to_owned()))?;
            let from_key = args.get("from").and_then(Value::as_str);
            let to_key = args.get("to").and_then(Value::as_str);
            build_version_diff_json(&view, from_key, to_key)
        }
        "get_reverse_citations" => {
            let entity_id = args
                .get("entity_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "entity_id is required".to_owned()))?;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            let mut backlinks = store
                .incoming_citations(entity_id, facts_date, limit)
                .map_err(|e| (-32000, e.to_string()))?;
            if backlinks.is_empty()
                && let Some((_, bare)) = entity_id.split_once(':')
            {
                backlinks = store
                    .incoming_citations(bare, facts_date, limit)
                    .map_err(|e| (-32000, e.to_string()))?;
            }
            Ok(json!({ "entity_id": entity_id, "count": backlinks.len(), "backlinks": backlinks }))
        }
        "lookup_citation" => {
            let q = args
                .get("q")
                .and_then(Value::as_str)
                .ok_or((-32602, "q is required".to_owned()))?;
            let parsed = frenchadmin_retrieval::parse_lookup_query(q);
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
            let mut matches = store
                .lookup_documents(&parsed.normalized, limit)
                .map_err(|e| (-32000, e.to_string()))?;
            if matches.is_empty() && parsed.normalized != q.trim() {
                matches = store
                    .lookup_documents(q.trim(), limit)
                    .map_err(|e| (-32000, e.to_string()))?;
            }
            Ok(json!({ "parsed": parsed, "matches": matches }))
        }
        "build_evidence_pack" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or((-32602, "query is required".to_owned()))?;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(8)
                .clamp(1, 20) as usize;
            let hits = store
                .search(query, limit, facts_date)
                .map_err(|e| (-32000, e.to_string()))?;
            let status = store
                .database_status()
                .map_err(|e| (-32000, e.to_string()))?;
            Ok(build_mcp_evidence_pack(
                query,
                facts_date,
                &status.fingerprint,
                hits,
            ))
        }
        "audit_citations" => {
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or((-32602, "text is required".to_owned()))?;
            if text.len() > frenchadmin_retrieval::MAX_AUDIT_INPUT_BYTES {
                return Err((-32602, "text exceeds 256 KiB limit".to_owned()));
            }
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            Ok(audit_citations_sync(store, text, facts_date)?)
        }
        "check_opposability" => {
            let refs_val = args
                .get("refs")
                .cloned()
                .ok_or((-32602, "refs is required".to_owned()))?;
            let refs: Vec<crate::routes_practitioner::OpposabilityRef> =
                serde_json::from_value(refs_val).map_err(|e| (-32602, e.to_string()))?;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            Ok(check_opposability_sync(store, &refs, facts_date)?)
        }
        "get_article_bundle" => {
            let corpus_s = args
                .get("corpus")
                .and_then(Value::as_str)
                .ok_or((-32602, "corpus is required".to_owned()))?;
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .ok_or((-32602, "source_id is required".to_owned()))?;
            let corpus: Corpus = corpus_s
                .parse()
                .map_err(|_| (-32602, format!("unknown corpus {corpus_s:?}")))?;
            let facts_date = match args.get("facts_date").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(
                    NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_err(|_| (-32602, format!("invalid facts_date {s:?}")))?,
                ),
                _ => None,
            };
            let view = store
                .get_document(corpus, source_id)
                .map_err(|e| (-32000, e.to_string()))?
                .ok_or((-32004, "document not found".to_owned()))?;
            let entity_id = format!("{}:{source_id}", corpus.as_str());
            let mut bl = store
                .incoming_citations(&entity_id, facts_date, 100)
                .unwrap_or_default();
            if bl.is_empty() {
                bl = store
                    .incoming_citations(source_id, facts_date, 100)
                    .unwrap_or_default();
            }
            let bofip: Vec<_> = bl
                .iter()
                .filter(|b| b.source_corpus.as_deref() == Some("bofip"))
                .cloned()
                .collect();
            let jade: Vec<_> = bl
                .iter()
                .filter(|b| b.source_corpus.as_deref() == Some("jade"))
                .cloned()
                .collect();
            let ext_q = view
                .document
                .title
                .clone()
                .unwrap_or_else(|| source_id.to_owned());
            let ext = store
                .search_ext_documents(&ext_q, None, 12)
                .unwrap_or_default();
            let rep_min: Vec<_> = ext
                .iter()
                .filter(|e| e.corpus == "rep_min")
                .cloned()
                .collect();
            let conventions: Vec<_> = ext
                .iter()
                .filter(|e| e.corpus == "convention_fiscale")
                .cloned()
                .collect();
            let judilibre: Vec<_> = ext
                .iter()
                .filter(|e| e.corpus == "judilibre_cass")
                .cloned()
                .collect();
            let opp = check_opposability_sync(
                store,
                &[crate::routes_practitioner::OpposabilityRef {
                    corpus: corpus_s.to_owned(),
                    source_id: source_id.to_owned(),
                }],
                facts_date,
            )?;
            Ok(json!({
                "entity_id": entity_id,
                "facts_date": facts_date.map(|d| d.to_string()),
                "texte": { "document": view.document, "version_count": view.versions.len(), "opposability": opp.get("items").and_then(|v| v.get(0)) },
                "doctrine_opposable": { "bofip": bofip, "rep_min": rep_min },
                "jurisprudence": { "jade": jade, "judilibre_cass": judilibre },
                "conventions_fiscales": conventions,
                "cabinet_notes_included": false,
            }))
        }
        other => Err((-32601, format!("unknown tool: {other}"))),
    }
}

fn build_mcp_evidence_pack(
    query: &str,
    facts_date: Option<NaiveDate>,
    db_fingerprint: &str,
    hits: Vec<frenchadmin_store_sqlite::SearchHitRecord>,
) -> Value {
    let mut warnings = Vec::new();
    if facts_date.is_none() {
        warnings
            .push("facts_date not provided: temporal applicability was not filtered.".to_owned());
    }
    let items: Vec<frenchadmin_retrieval::ExportEvidenceItem> = hits
        .into_iter()
        .map(|h| {
            let auth = match h.document.corpus.as_str() {
                "legi" => frenchadmin_retrieval::legi_authority_profile(&h.version.status),
                "bofip" => {
                    let pd = h.version.publication_date.map(|d| d.to_string());
                    frenchadmin_retrieval::bofip_authority_profile(pd.as_deref())
                }
                _ => frenchadmin_retrieval::jade_authority_profile(
                    h.version
                        .raw_metadata
                        .pointer("/meta_juri/juridiction")
                        .and_then(Value::as_str),
                    h.version
                        .raw_metadata
                        .pointer("/meta_juri_admin/formation")
                        .and_then(Value::as_str),
                    h.version
                        .raw_metadata
                        .pointer("/meta_juri_admin/publi_recueil")
                        .or_else(|| h.version.raw_metadata.pointer("/meta_juri/publie"))
                        .and_then(Value::as_str),
                ),
            };
            frenchadmin_retrieval::ExportEvidenceItem {
                corpus: h.document.corpus.to_string(),
                source_id: h.document.source_id,
                title: h.document.title,
                text: h.chunk.text,
                valid_from: h.version.valid_from.map(|d| d.to_string()),
                valid_to: h.version.valid_to.map(|d| d.to_string()),
                publication_date: h.version.publication_date.map(|d| d.to_string()),
                authority_label: auth.role_label.to_owned(),
                opposability_note: auth.opposability_note,
                canonical_uri: h.document.canonical_uri,
                artifact_sha256: Some(
                    h.version
                        .source_artifact_id
                        .0
                        .strip_prefix("sha256:")
                        .unwrap_or(&h.version.source_artifact_id.0)
                        .to_owned(),
                ),
            }
        })
        .collect();
    let pack = frenchadmin_retrieval::ExportPackInput {
        title: format!("Note de recherche fiscale — {query}"),
        query: query.to_owned(),
        facts_date: facts_date.map(|d| d.to_string()),
        generated_at: chrono::Utc::now().to_rfc3339(),
        db_fingerprint: db_fingerprint.to_owned(),
        sufficient: facts_date.is_some() && !items.is_empty(),
        warnings,
        items,
        opposability: None,
    };
    json!({
        "mode": "evidence_pack_only",
        "pack": pack,
        "markdown": frenchadmin_retrieval::render_evidence_markdown(&pack),
    })
}

fn build_version_diff_json(
    view: &frenchadmin_domain::DocumentView,
    from_key: Option<&str>,
    to_key: Option<&str>,
) -> Result<Value, (i32, String)> {
    if view.versions.is_empty() {
        return Err((-32004, "document has no versions".to_owned()));
    }
    let find_ver = |key: Option<&str>, fallback: usize| {
        if let Some(k) = key.filter(|s| !s.trim().is_empty()) {
            view.versions
                .iter()
                .find(|v| {
                    v.version_key == k
                        || v.version_id.to_string() == k
                        || v.valid_from.map(|d| d.to_string()).as_deref() == Some(k)
                })
                .ok_or((-32004, format!("version {k:?} not found")))
        } else {
            Ok(&view.versions[fallback.min(view.versions.len() - 1)])
        }
    };
    let from_idx = view.versions.len().saturating_sub(2);
    let to_idx = view.versions.len().saturating_sub(1);
    let from_v = find_ver(from_key, from_idx)?;
    let to_v = find_ver(to_key, to_idx)?;
    let body_for = |vid| {
        view.units
            .iter()
            .filter(|u| u.unit.version_id == Some(vid))
            .map(|u| u.unit.display_text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let diff =
        frenchadmin_domain::diff_text(&body_for(from_v.version_id), &body_for(to_v.version_id));
    Ok(json!({
        "from_version": from_v.version_key,
        "to_version": to_v.version_key,
        "diff": diff,
    }))
}

fn audit_citations_sync(
    store: &SqliteStore,
    text: &str,
    facts_date: Option<NaiveDate>,
) -> Result<Value, (i32, String)> {
    use frenchadmin_retrieval::{
        AuditCandidate, CitationAuditItem, CitationAuditStatus, build_audit_report,
        classify_core_version_for_audit, external_audit_item, lookup_key_for_mention,
    };
    let mentions = frenchadmin_crossref::extract_mentions(text, None, facts_date, &[], false);
    let mut items = Vec::with_capacity(mentions.len());
    for m in &mentions {
        if let Some(ext) = external_audit_item(m) {
            items.push(ext);
            continue;
        }
        let Some(lookup_key) = lookup_key_for_mention(m) else {
            continue;
        };
        let mut matches = store
            .lookup_documents(&lookup_key, 5)
            .map_err(|e| (-32000, e.to_string()))?;
        if matches.is_empty() && m.normalized_surface != lookup_key {
            matches = store
                .lookup_documents(&m.normalized_surface, 5)
                .map_err(|e| (-32000, e.to_string()))?;
        }
        if matches.is_empty() {
            items.push(CitationAuditItem {
                start: m.span.start,
                end: m.span.end,
                raw_surface: m.raw_surface.clone(),
                normalized_surface: m.normalized_surface.clone(),
                status: CitationAuditStatus::Unresolved,
                corpus: None,
                source_id: None,
                title: None,
                version_status: None,
                valid_from: None,
                valid_to: None,
                publication_date: None,
                official_url: None,
                warnings: vec!["Référence introuvable dans le corpus local.".to_owned()],
                candidates: Vec::new(),
            });
            continue;
        }
        if matches.len() > 1
            && matches[0].corpus == matches[1].corpus
            && !m
                .raw_surface
                .to_ascii_uppercase()
                .contains(&matches[0].source_id.to_ascii_uppercase())
        {
            let candidates: Vec<AuditCandidate> = matches
                .iter()
                .map(|c| AuditCandidate {
                    corpus: c.corpus.clone(),
                    source_id: c.source_id.clone(),
                    title: c.title.clone(),
                })
                .collect();
            items.push(CitationAuditItem {
                start: m.span.start,
                end: m.span.end,
                raw_surface: m.raw_surface.clone(),
                normalized_surface: m.normalized_surface.clone(),
                status: CitationAuditStatus::Ambiguous,
                corpus: None,
                source_id: None,
                title: None,
                version_status: None,
                valid_from: None,
                valid_to: None,
                publication_date: None,
                official_url: None,
                warnings: vec![format!("{} candidats correspondent.", candidates.len())],
                candidates,
            });
            continue;
        }
        let top = &matches[0];
        if let Ok(corpus) = top.corpus.parse::<Corpus>()
            && let Some(view) = store
                .get_document(corpus, &top.source_id)
                .map_err(|e| (-32000, e.to_string()))?
        {
            let snaps = crate::routes_practitioner::to_version_snapshots(&view.versions);
            items.push(classify_core_version_for_audit(
                m,
                &top.corpus,
                &top.source_id,
                view.document.title.clone(),
                &snaps,
                facts_date,
                view.document.canonical_uri.clone(),
            ));
            continue;
        }
        items.push(CitationAuditItem {
            start: m.span.start,
            end: m.span.end,
            raw_surface: m.raw_surface.clone(),
            normalized_surface: m.normalized_surface.clone(),
            status: CitationAuditStatus::Active,
            corpus: Some(top.corpus.clone()),
            source_id: Some(top.source_id.clone()),
            title: top.title.clone(),
            version_status: None,
            valid_from: None,
            valid_to: None,
            publication_date: None,
            official_url: top.canonical_uri.clone(),
            warnings: Vec::new(),
            candidates: Vec::new(),
        });
    }
    Ok(serde_json::to_value(build_audit_report(facts_date, items)).unwrap_or(Value::Null))
}

fn check_opposability_sync(
    store: &SqliteStore,
    refs: &[crate::routes_practitioner::OpposabilityRef],
    facts_date: Option<NaiveDate>,
) -> Result<Value, (i32, String)> {
    use frenchadmin_retrieval::{
        OpposabilityEntry, OpposabilityStatus, build_opposability_report,
        evaluate_core_opposability, evaluate_ext_opposability,
    };
    let mut entries = Vec::with_capacity(refs.len());
    for r in refs.iter().take(100) {
        let corpus_s = r.corpus.trim().to_ascii_lowercase();
        let source_id = r.source_id.trim();
        if source_id.is_empty() {
            continue;
        }
        if let Ok(corpus) = corpus_s.parse::<Corpus>() {
            if let Some(view) = store
                .get_document(corpus, source_id)
                .map_err(|e| (-32000, e.to_string()))?
            {
                let snaps = crate::routes_practitioner::to_version_snapshots(&view.versions);
                let tier = if corpus_s == "jade" {
                    view.versions.last().and_then(|v| {
                        crate::routes_practitioner::jade_publication_tier(&v.raw_metadata)
                    })
                } else {
                    None
                };
                let bl = if corpus_s == "jade" {
                    store
                        .incoming_citations(&format!("{corpus_s}:{source_id}"), facts_date, 50)
                        .ok()
                        .map(|b| b.len())
                } else {
                    None
                };
                entries.push(evaluate_core_opposability(
                    &corpus_s,
                    source_id,
                    view.document.title.clone(),
                    &snaps,
                    facts_date,
                    tier,
                    bl,
                    view.document.canonical_uri.clone(),
                ));
                continue;
            }
        } else if let Ok(ext_corpus) = corpus_s.parse::<frenchadmin_parser::ExtCorpus>()
            && let Some(ext) = store
                .get_ext_document(ext_corpus, source_id)
                .map_err(|e| (-32000, e.to_string()))?
        {
            let pd = ext
                .publication_date
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            let vf = ext
                .valid_from
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            let vt = ext
                .valid_to
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            entries.push(evaluate_ext_opposability(
                &ext.corpus,
                &ext.source_id,
                Some(ext.title),
                pd,
                vf,
                vt,
                ext.opposable_l80a,
                facts_date,
                ext.canonical_uri,
            ));
            continue;
        }
        entries.push(OpposabilityEntry {
            corpus: corpus_s,
            source_id: source_id.to_owned(),
            title: None,
            facts_date: facts_date.map(|d| d.to_string()),
            status: OpposabilityStatus::UnknownDates,
            opposable_l80a: false,
            retroactive_publication: false,
            applicable_version: None,
            publication_tier: None,
            later_backlinks_count: None,
            warnings: vec!["Document introuvable dans le corpus local.".to_owned()],
            notes: Vec::new(),
            official_url: None,
        });
    }
    Ok(serde_json::to_value(build_opposability_report(facts_date, entries)).unwrap_or(Value::Null))
}
