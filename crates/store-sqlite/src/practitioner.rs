//! Practitioner & entrepreneur SQLite store extensions:
//! - Reverse citations / backlinks (#2)
//! - Direct citation lookup (#3)
//! - Watchlists & post-ingest delta diff (#5)
//! - Supplementary Open Licence 2.0 corpora (#11–#13)
//! - Strictly isolated private cabinet notes (#14)

use chrono::{NaiveDate, Utc};
use frenchadmin_parser::{ExtCorpus, ExtDocumentRecord};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{SqliteStore, StoreError};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacklinkRow {
    pub edge_id: String,
    pub source_entity_id: String,
    pub source_corpus: Option<String>,
    pub source_id: Option<String>,
    pub source_title: Option<String>,
    pub relation_kind: String,
    pub evidence_kind: String,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookupMatch {
    pub kind: String,
    pub corpus: String,
    pub source_id: String,
    pub title: Option<String>,
    pub canonical_uri: Option<String>,
    pub opposable_l80a: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistEntry {
    pub watch_id: String,
    pub kind: String,
    pub pattern: String,
    pub label: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchDiffItem {
    pub watch_id: String,
    pub label: String,
    pub pattern: String,
    pub match_reason: String,
    pub corpus: String,
    pub source_id: String,
    pub title: Option<String>,
    pub observed_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CabinetNote {
    pub note_id: String,
    pub entity_id: String,
    pub author: String,
    pub body: String,
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtSearchHit {
    pub corpus: String,
    pub source_id: String,
    pub title: String,
    pub snippet: String,
    pub publication_date: Option<String>,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub canonical_uri: Option<String>,
    pub opposable_l80a: bool,
    pub license_id: String,
    pub content_digest: String,
    pub metadata: serde_json::Value,
}

impl SqliteStore {
    /// Return incoming relation edges pointing at `target_entity_id` (e.g. `legi:LEGIARTI...`),
    /// enriched with source document titles when available. When `facts_date` is supplied,
    /// filtering runs in SQL before `LIMIT` and excludes edges with unknown (`NULL`) `valid_from`
    /// so missing endpoints are never silently treated as universally applicable.
    pub fn incoming_citations(
        &self,
        target_entity_id: &str,
        facts_date: Option<NaiveDate>,
        limit: usize,
    ) -> Result<Vec<BacklinkRow>, StoreError> {
        let cap = limit.clamp(1, 200) as i64;
        let date_s = facts_date.map(|d| d.to_string());
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT e.edge_id, e.source_entity_id, e.relation_kind, e.evidence_kind,
                        e.valid_from, e.valid_to, d.corpus, d.source_id, d.title
                 FROM relation_edge e
                 LEFT JOIN legal_document d
                   ON (e.source_entity_id = d.corpus || ':' || d.source_id
                       OR e.source_entity_id = d.source_id)
                 WHERE e.target_entity_id = ?1
                   AND (?2 IS NULL OR (
                       e.valid_from IS NOT NULL AND e.valid_from <= ?2
                       AND (e.valid_to IS NULL OR ?2 < e.valid_to)
                   ))
                 ORDER BY e.relation_kind ASC, e.source_entity_id ASC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![target_entity_id, date_s, cap], |row| {
                Ok(BacklinkRow {
                    edge_id: row.get(0)?,
                    source_entity_id: row.get(1)?,
                    relation_kind: row.get(2)?,
                    evidence_kind: row.get(3)?,
                    valid_from: row.get(4)?,
                    valid_to: row.get(5)?,
                    source_corpus: row.get(6)?,
                    source_id: row.get(7)?,
                    source_title: row.get(8)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Direct citation lookup across core (`legal_document`) and supplementary corpora.
    pub fn lookup_documents(
        &self,
        raw_query: &str,
        limit: usize,
    ) -> Result<Vec<LookupMatch>, StoreError> {
        let q = raw_query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let like = format!("%{}%", escape_like(q));
        let cap = limit.clamp(1, 50) as i64;
        self.with_conn(|conn| {
            let mut out = Vec::new();
            let mut stmt = conn.prepare(
                "SELECT corpus, source_id, title, canonical_uri
                 FROM legal_document
                 WHERE source_id = ?1
                    OR source_id LIKE ?2 ESCAPE '\\'
                    OR coalesce(title, '') LIKE ?2 ESCAPE '\\'
                 ORDER BY CASE WHEN source_id = ?1 THEN 0 WHEN source_id LIKE ?2 ESCAPE '\\' THEN 1 ELSE 2 END,
                          corpus ASC, source_id ASC
                 LIMIT ?3",
            )?;
            let mut rows = stmt.query(params![q, like, cap])?;
            while let Some(row) = rows.next()? {
                out.push(LookupMatch {
                    kind: "core".to_owned(),
                    corpus: row.get(0)?,
                    source_id: row.get(1)?,
                    title: row.get(2)?,
                    canonical_uri: row.get(3)?,
                    opposable_l80a: false,
                });
            }
            if (out.len() as i64) < cap {
                let rem = cap - out.len() as i64;
                let mut estmt = conn.prepare(
                    "SELECT corpus, source_id, title, canonical_uri, opposable_l80a
                     FROM supplementary_document
                     WHERE source_id = ?1
                        OR source_id LIKE ?2 ESCAPE '\\'
                        OR title LIKE ?2 ESCAPE '\\'
                     ORDER BY CASE WHEN source_id = ?1 THEN 0 ELSE 1 END, corpus ASC, source_id ASC
                     LIMIT ?3",
                )?;
                let mut erows = estmt.query(params![q, like, rem])?;
                while let Some(row) = erows.next()? {
                    let opp: i64 = row.get(4)?;
                    out.push(LookupMatch {
                        kind: "supplementary".to_owned(),
                        corpus: row.get(0)?,
                        source_id: row.get(1)?,
                        title: Some(row.get(2)?),
                        canonical_uri: row.get(3)?,
                        opposable_l80a: opp != 0,
                    });
                }
            }
            Ok(out)
        })
    }

    pub fn list_watchlists(&self) -> Result<Vec<WatchlistEntry>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT watch_id, kind, pattern, label, created_at
                 FROM watchlist_entry ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(WatchlistEntry {
                    watch_id: row.get(0)?,
                    kind: row.get(1)?,
                    pattern: row.get(2)?,
                    label: row.get(3)?,
                    created_at: row.get(4)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn add_watchlist(
        &self,
        kind: &str,
        pattern: &str,
        label: &str,
    ) -> Result<WatchlistEntry, StoreError> {
        let now = Utc::now().to_rfc3339();
        let watch_id = Uuid::new_v4().to_string();
        let kind_norm = match kind {
            "entity" | "bofip_series" | "keyword" => kind,
            other => {
                return Err(StoreError::InvalidRecord {
                    entity: "watchlist_entry",
                    id: other.to_owned(),
                    reason: "kind must be entity, bofip_series, or keyword".to_owned(),
                });
            }
        };
        let p = pattern.trim();
        let lbl = if label.trim().is_empty() {
            p
        } else {
            label.trim()
        };
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO watchlist_entry(watch_id, kind, pattern, label, created_at)
                 VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT(kind, pattern) DO UPDATE SET label = excluded.label",
                params![watch_id, kind_norm, p, lbl, now],
            )?;
            let row = tx.query_row(
                "SELECT watch_id, kind, pattern, label, created_at
                 FROM watchlist_entry WHERE kind = ?1 AND pattern = ?2",
                params![kind_norm, p],
                |r| {
                    Ok(WatchlistEntry {
                        watch_id: r.get(0)?,
                        kind: r.get(1)?,
                        pattern: r.get(2)?,
                        label: r.get(3)?,
                        created_at: r.get(4)?,
                    })
                },
            )?;
            Ok(row)
        })
    }

    pub fn delete_watchlist(&self, watch_id: &str) -> Result<bool, StoreError> {
        self.with_tx(|tx| {
            let n = tx.execute(
                "DELETE FROM watchlist_entry WHERE watch_id = ?1",
                params![watch_id],
            )?;
            Ok(n > 0)
        })
    }

    /// Compare documents seen since `since_run_id` (erroring explicitly if an
    /// unknown `since_run_id` is passed) against configured watchlists.
    pub fn watch_diff(&self, since_run_id: Option<&str>) -> Result<Vec<WatchDiffItem>, StoreError> {
        let watches = self.list_watchlists()?;
        if watches.is_empty() {
            return Ok(Vec::new());
        }
        self.with_conn(|conn| {
            let cutoff: Option<String> = match since_run_id {
                Some(rid) if !rid.trim().is_empty() => {
                    let trimmed = rid.trim();
                    let found: Option<String> = conn
                        .query_row(
                            "SELECT started_at FROM ingest_run WHERE run_id = ?1",
                            params![trimmed],
                            |r| r.get(0),
                        )
                        .optional()?;
                    match found {
                        Some(ts) => Some(ts),
                        None => {
                            return Err(StoreError::InvalidRecord {
                                entity: "ingest_run",
                                id: trimmed.to_owned(),
                                reason: "since_run_id not found".to_owned(),
                            });
                        }
                    }
                }
                _ => None,
            };
            let mut items = Vec::new();
            for w in &watches {
                let escaped = escape_like(&w.pattern);
                let like = format!("%{escaped}%");
                let prefix = format!("{escaped}%");
                let (sql, p1, p2) = match w.kind.as_str() {
                    "entity" => (
                        "SELECT corpus, source_id, title, first_seen_at
                         FROM legal_document
                         WHERE (?1 IS NULL OR first_seen_at >= ?1)
                           AND (source_id = ?2 OR corpus || ':' || source_id = ?2)
                         ORDER BY first_seen_at DESC LIMIT 50",
                        w.pattern.clone(),
                        w.pattern.clone(),
                    ),
                    "bofip_series" => (
                        "SELECT corpus, source_id, title, first_seen_at
                         FROM legal_document
                         WHERE (?1 IS NULL OR first_seen_at >= ?1)
                           AND corpus = 'bofip'
                           AND (source_id LIKE ?2 ESCAPE '\\' OR coalesce(title, '') LIKE ?3 ESCAPE '\\')
                         ORDER BY first_seen_at DESC LIMIT 50",
                        prefix,
                        like.clone(),
                    ),
                    _ => (
                        "SELECT corpus, source_id, title, first_seen_at
                         FROM legal_document
                         WHERE (?1 IS NULL OR first_seen_at >= ?1)
                           AND (source_id LIKE ?2 ESCAPE '\\' OR coalesce(title, '') LIKE ?3 ESCAPE '\\')
                         ORDER BY first_seen_at DESC LIMIT 50",
                        like.clone(),
                        like.clone(),
                    ),
                };
                let mut stmt = conn.prepare(sql)?;
                let mut rows = stmt.query(params![cutoff, p1, p2])?;
                while let Some(row) = rows.next()? {
                    items.push(WatchDiffItem {
                        watch_id: w.watch_id.clone(),
                        label: w.label.clone(),
                        pattern: w.pattern.clone(),
                        match_reason: format!("matched {} rule", w.kind),
                        corpus: row.get(0)?,
                        source_id: row.get(1)?,
                        title: row.get(2)?,
                        observed_at: row.get(3)?,
                    });
                }
                if w.kind == "keyword" {
                    let mut estmt = conn.prepare(
                        "SELECT corpus, source_id, title, ingested_at
                         FROM supplementary_document
                         WHERE (?1 IS NULL OR ingested_at >= ?1)
                           AND (source_id LIKE ?2 ESCAPE '\\' OR title LIKE ?2 ESCAPE '\\')
                         ORDER BY ingested_at DESC LIMIT 50",
                    )?;
                    let mut erows = estmt.query(params![cutoff, like])?;
                    while let Some(row) = erows.next()? {
                        items.push(WatchDiffItem {
                            watch_id: w.watch_id.clone(),
                            label: w.label.clone(),
                            pattern: w.pattern.clone(),
                            match_reason: "matched keyword rule (supplementary)".to_owned(),
                            corpus: row.get(0)?,
                            source_id: row.get(1)?,
                            title: Some(row.get(2)?),
                            observed_at: row.get(3)?,
                        });
                    }
                }
            }
            Ok(items)
        })
    }

    pub fn put_ext_documents(&self, records: &[ExtDocumentRecord]) -> Result<usize, StoreError> {
        let now = Utc::now().to_rfc3339();
        self.with_tx(|tx| {
            let mut count = 0usize;
            for rec in records {
                let meta_json = serde_json::to_string(&rec.metadata)?;
                tx.execute(
                    "INSERT INTO supplementary_document(
                        corpus, source_id, title, body_text, publication_date, valid_from,
                        valid_to, canonical_uri, opposable_l80a, license_id, content_digest,
                        metadata_json, ingested_at
                    ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
                    ON CONFLICT(corpus, source_id) DO UPDATE SET
                        title = excluded.title,
                        body_text = excluded.body_text,
                        publication_date = excluded.publication_date,
                        valid_from = excluded.valid_from,
                        valid_to = excluded.valid_to,
                        canonical_uri = excluded.canonical_uri,
                        opposable_l80a = excluded.opposable_l80a,
                        content_digest = excluded.content_digest,
                        metadata_json = excluded.metadata_json,
                        ingested_at = excluded.ingested_at",
                    params![
                        rec.corpus.as_str(),
                        rec.source_id,
                        rec.title,
                        rec.body_text,
                        rec.publication_date.map(|d| d.to_string()),
                        rec.valid_from.map(|d| d.to_string()),
                        rec.valid_to.map(|d| d.to_string()),
                        rec.canonical_uri,
                        i64::from(rec.opposable_l80a),
                        rec.license_id,
                        rec.content_digest,
                        meta_json,
                        now,
                    ],
                )?;
                tx.execute(
                    "DELETE FROM supplementary_fts WHERE corpus = ?1 AND source_id = ?2",
                    params![rec.corpus.as_str(), rec.source_id],
                )?;
                tx.execute(
                    "INSERT INTO supplementary_fts(corpus, source_id, title, body)
                     VALUES (?1,?2,?3,?4)",
                    params![rec.corpus.as_str(), rec.source_id, rec.title, rec.body_text],
                )?;
                count += 1;
            }
            Ok(count)
        })
    }

    pub fn search_ext_documents(
        &self,
        query: &str,
        corpus_filter: Option<ExtCorpus>,
        limit: usize,
    ) -> Result<Vec<ExtSearchHit>, StoreError> {
        let cap = limit.clamp(1, 50) as i64;
        let tokens: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| t.len() >= 2)
            .map(|t| format!("\"{t}\"*"))
            .collect();
        if tokens.is_empty() {
            return Ok(Vec::new());
        }
        let match_expr = tokens.join(" AND ");
        self.with_conn(|conn| {
            let corpus_s = corpus_filter.map(|c| c.as_str().to_owned());
            let mut stmt = conn.prepare(
                "SELECT d.corpus, d.source_id, d.title, d.body_text, d.publication_date,
                        d.valid_from, d.valid_to, d.canonical_uri, d.opposable_l80a,
                        d.license_id, d.content_digest, d.metadata_json
                 FROM supplementary_fts f
                 JOIN supplementary_document d
                   ON d.corpus = f.corpus AND d.source_id = f.source_id
                 WHERE supplementary_fts MATCH ?1
                   AND (?2 IS NULL OR d.corpus = ?2)
                 ORDER BY bm25(supplementary_fts) ASC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![match_expr, corpus_s, cap], |row| {
                let body: String = row.get(3)?;
                let snippet: String = body.chars().take(360).collect();
                let opp: i64 = row.get(8)?;
                let meta_s: String = row.get(11)?;
                Ok(ExtSearchHit {
                    corpus: row.get(0)?,
                    source_id: row.get(1)?,
                    title: row.get(2)?,
                    snippet,
                    publication_date: row.get(4)?,
                    valid_from: row.get(5)?,
                    valid_to: row.get(6)?,
                    canonical_uri: row.get(7)?,
                    opposable_l80a: opp != 0,
                    license_id: row.get(9)?,
                    content_digest: row.get(10)?,
                    metadata: serde_json::from_str(&meta_s).unwrap_or(serde_json::Value::Null),
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn get_ext_document(
        &self,
        corpus: ExtCorpus,
        source_id: &str,
    ) -> Result<Option<ExtSearchHit>, StoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT corpus, source_id, title, body_text, publication_date, valid_from,
                        valid_to, canonical_uri, opposable_l80a, license_id, content_digest,
                        metadata_json
                 FROM supplementary_document WHERE corpus = ?1 AND source_id = ?2",
                params![corpus.as_str(), source_id],
                |row| {
                    let opp: i64 = row.get(8)?;
                    let meta_s: String = row.get(11)?;
                    Ok(ExtSearchHit {
                        corpus: row.get(0)?,
                        source_id: row.get(1)?,
                        title: row.get(2)?,
                        snippet: row.get(3)?,
                        publication_date: row.get(4)?,
                        valid_from: row.get(5)?,
                        valid_to: row.get(6)?,
                        canonical_uri: row.get(7)?,
                        opposable_l80a: opp != 0,
                        license_id: row.get(9)?,
                        content_digest: row.get(10)?,
                        metadata: serde_json::from_str(&meta_s).unwrap_or(serde_json::Value::Null),
                    })
                },
            )
            .optional()
            .map_err(StoreError::from)
        })
    }

    pub fn list_ext_counts(&self) -> Result<Vec<(String, i64)>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT corpus, COUNT(*) FROM supplementary_document GROUP BY corpus ORDER BY corpus",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// STRICT PRIVACY BOUNDARY: private cabinet notes CRUD (never joined to public corpus).
    pub fn list_cabinet_notes(
        &self,
        entity_id: Option<&str>,
    ) -> Result<Vec<CabinetNote>, StoreError> {
        self.with_conn(|conn| {
            let (sql, bind): (&str, Vec<String>) = match entity_id {
                Some(e) if !e.trim().is_empty() => (
                    "SELECT note_id, entity_id, author, body, tags_json, created_at, updated_at
                     FROM cabinet_note WHERE entity_id = ?1 ORDER BY updated_at DESC LIMIT 200",
                    vec![e.trim().to_owned()],
                ),
                _ => (
                    "SELECT note_id, entity_id, author, body, tags_json, created_at, updated_at
                     FROM cabinet_note ORDER BY updated_at DESC LIMIT 200",
                    Vec::new(),
                ),
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bind), |r| {
                let tags_s: String = r.get(4)?;
                Ok(CabinetNote {
                    note_id: r.get(0)?,
                    entity_id: r.get(1)?,
                    author: r.get(2)?,
                    body: r.get(3)?,
                    tags: serde_json::from_str(&tags_s).unwrap_or_default(),
                    created_at: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn add_cabinet_note(
        &self,
        entity_id: &str,
        author: &str,
        body: &str,
        tags: &[String],
    ) -> Result<CabinetNote, StoreError> {
        let now = Utc::now().to_rfc3339();
        let note_id = Uuid::new_v4().to_string();
        let tags_json = serde_json::to_string(tags)?;
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO cabinet_note(note_id, entity_id, author, body, tags_json, created_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![note_id, entity_id.trim(), author.trim(), body.trim(), tags_json, now, now],
            )?;
            Ok(CabinetNote {
                note_id,
                entity_id: entity_id.trim().to_owned(),
                author: author.trim().to_owned(),
                body: body.trim().to_owned(),
                tags: tags.to_vec(),
                created_at: now.clone(),
                updated_at: now,
            })
        })
    }

    pub fn delete_cabinet_note(&self, note_id: &str) -> Result<bool, StoreError> {
        self.with_tx(|tx| {
            let n = tx.execute(
                "DELETE FROM cabinet_note WHERE note_id = ?1",
                params![note_id],
            )?;
            Ok(n > 0)
        })
    }
}

fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

impl SqliteStore {
    /// Lexical FTS5 search with `SearchFacets` pushed down into SQL before `LIMIT`
    /// so filtered queries never suffer rank-50 post-filter truncation.
    pub fn search_with_facets(
        &self,
        query: &str,
        limit: usize,
        facts_date: Option<NaiveDate>,
        facets: Option<&frenchadmin_retrieval::SearchFacets>,
    ) -> Result<Vec<crate::SearchHitRecord>, StoreError> {
        let Some(facets) = facets.filter(|f| !f.is_empty()) else {
            return self.search(query, limit, facts_date);
        };
        let core_corpora: Vec<String> = facets
            .corpora
            .iter()
            .filter(|c| matches!(c.to_ascii_lowercase().as_str(), "legi" | "bofip" | "jade"))
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if !facets.corpora.is_empty() && core_corpora.is_empty() {
            return Ok(Vec::new());
        }
        let Some(fts_q) = crate::fts_query(query) else {
            return Ok(Vec::new());
        };
        let limit = limit.clamp(1, 100);
        let date_filter = facts_date.map(|d| d.to_string());

        let mut clauses = vec![
            "chunk_fts MATCH ?".to_owned(),
            "(? IS NULL OR NOT (
               (v.validity_state = 'bounded'
                 AND v.valid_from IS NOT NULL AND v.valid_to IS NOT NULL
                 AND v.valid_to > v.valid_from
                 AND (? < v.valid_from OR ? >= v.valid_to))
               OR (v.validity_state = 'open_start'
                 AND v.valid_from IS NULL AND v.valid_to IS NOT NULL
                 AND ? >= v.valid_to)
               OR (v.validity_state = 'open_end'
                 AND v.valid_from IS NOT NULL AND v.valid_to IS NULL
                 AND ? < v.valid_from)
             ))"
            .to_owned(),
        ];
        let mut binds: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Text(fts_q),
            date_filter
                .clone()
                .map_or(rusqlite::types::Value::Null, rusqlite::types::Value::Text),
            date_filter
                .clone()
                .map_or(rusqlite::types::Value::Null, rusqlite::types::Value::Text),
            date_filter
                .clone()
                .map_or(rusqlite::types::Value::Null, rusqlite::types::Value::Text),
            date_filter
                .clone()
                .map_or(rusqlite::types::Value::Null, rusqlite::types::Value::Text),
            date_filter
                .clone()
                .map_or(rusqlite::types::Value::Null, rusqlite::types::Value::Text),
        ];

        if !core_corpora.is_empty() {
            let ph = core_corpora
                .iter()
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            clauses.push(format!("d.corpus IN ({ph})"));
            for c in core_corpora {
                binds.push(rusqlite::types::Value::Text(c));
            }
        }
        let push_like = |clauses: &mut Vec<String>,
                         binds: &mut Vec<rusqlite::types::Value>,
                         expr: &str,
                         val: &Option<String>| {
            if let Some(s) = val.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                clauses.push(format!("lower(coalesce({expr}, '')) LIKE ? ESCAPE '\\'"));
                binds.push(rusqlite::types::Value::Text(format!(
                    "%{}%",
                    escape_like(&s.to_lowercase())
                )));
            }
        };
        push_like(
            &mut clauses,
            &mut binds,
            "coalesce(json_extract(v.raw_metadata, '$.meta_juri.juridiction'), json_extract(v.raw_metadata, '$.jurisdiction'))",
            &facets.jurisdiction,
        );
        push_like(
            &mut clauses,
            &mut binds,
            "coalesce(json_extract(v.raw_metadata, '$.meta_juri_admin.formation'), json_extract(v.raw_metadata, '$.formation'))",
            &facets.formation,
        );
        push_like(
            &mut clauses,
            &mut binds,
            "coalesce(json_extract(v.raw_metadata, '$.meta_juri_admin.publi_recueil'), json_extract(v.raw_metadata, '$.meta_juri.publie'), json_extract(v.raw_metadata, '$.meta_juri_admin.publication_recueil'), json_extract(v.raw_metadata, '$.publication'))",
            &facets.publication_selection,
        );
        push_like(
            &mut clauses,
            &mut binds,
            "coalesce(json_extract(v.raw_metadata, '$.meta_juri.solution'), json_extract(v.raw_metadata, '$.solution'))",
            &facets.outcome,
        );

        let sql = format!(
            "SELECT c.chunk_pk, bm25(chunk_fts) AS rank
             FROM chunk_fts
             JOIN chunk c ON c.chunk_pk = chunk_fts.chunk_pk
             JOIN text_unit u ON u.unit_pk = c.unit_pk
             JOIN document_version v ON v.version_pk = u.version_pk
             JOIN legal_document d ON d.document_pk = u.document_pk
             WHERE {}
             ORDER BY rank
             LIMIT ?",
            clauses.join(" AND ")
        );
        binds.push(rusqlite::types::Value::Integer(limit as i64));

        let pairs = self.with_conn(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(binds), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(StoreError::from)
        })?;
        let mut hits = Vec::new();
        for (chunk_pk, rank) in pairs {
            if let Some(hit) = self.load_search_hit_by_chunk_id(&chunk_pk, facts_date, rank)? {
                hits.push(hit);
            }
        }
        Ok(hits)
    }

    /// Compute corpus freshness, missing validity dates, crossref resolution rates,
    /// supplementary corpus counts, and embedding space coverage.
    pub fn corpus_health_report(&self) -> Result<CorpusHealthReport, StoreError> {
        let today = Utc::now().date_naive();
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.corpus,
                        COUNT(DISTINCT d.document_pk),
                        MAX(v.publication_date),
                        SUM(CASE WHEN v.valid_from IS NULL THEN 1 ELSE 0 END),
                        COUNT(v.version_pk)
                 FROM legal_document d
                 LEFT JOIN document_version v ON v.document_pk = d.document_pk
                 GROUP BY d.corpus
                 ORDER BY d.corpus ASC",
            )?;
            let mut corpora: Vec<CorpusHealthRow> = stmt
                .query_map([], |row| {
                    let corpus: String = row.get(0)?;
                    let documents: i64 = row.get(1)?;
                    let latest_pub: Option<String> = row.get(2)?;
                    let missing_vf: i64 = row.get(3)?;
                    let total_ver: i64 = row.get(4)?;
                    let missing_pct = if total_ver > 0 {
                        ((missing_vf as f64 / total_ver as f64) * 1000.0).round() / 10.0
                    } else {
                        0.0
                    };
                    Ok(CorpusHealthRow {
                        corpus,
                        documents,
                        latest_publication_date: latest_pub,
                        latest_ingest_at: None,
                        days_since_latest_ingest: None,
                        missing_valid_from_pct: missing_pct,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;

            for row in &mut corpora {
                let latest_ing: Option<String> = conn
                    .query_row(
                        "SELECT MAX(COALESCE(finished_at, started_at)) FROM ingest_run WHERE corpus = ?1",
                        params![row.corpus],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                if let Some(ref ts) = latest_ing
                    && let Ok(dt) = chrono::DateTime::parse_from_rfc3339(ts)
                {
                    row.days_since_latest_ingest =
                        Some((today - dt.date_naive()).num_days().max(0));
                }
                row.latest_ingest_at = latest_ing;
            }

            let mut mstmt = conn.prepare(
                "SELECT resolution_status, COUNT(*) FROM reference_mention GROUP BY resolution_status",
            )?;
            let mut crossref = CrossrefHealthSummary::default();
            for pair in mstmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                let (st, n) = pair?;
                match st.as_str() {
                    "resolved" | "reviewed" => crossref.resolved += n,
                    "ambiguous" => crossref.ambiguous += n,
                    "external" => crossref.external += n,
                    _ => crossref.unresolved += n,
                }
            }

            let mut ext_counts = std::collections::BTreeMap::new();
            for c in ExtCorpus::ALL {
                ext_counts.insert(c.as_str().to_owned(), 0i64);
            }
            let mut estmt = conn.prepare(
                "SELECT corpus, COUNT(*) FROM supplementary_document GROUP BY corpus",
            )?;
            for pair in estmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                let (c, n) = pair?;
                ext_counts.insert(c, n);
            }

            let total_chunks: i64 =
                conn.query_row("SELECT COUNT(*) FROM chunk", [], |r| r.get(0))?;
            let active_space: Option<String> = conn
                .query_row(
                    "SELECT space_id FROM embedding_space WHERE state = 'active' LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            let embedded_chunks = match active_space.as_deref() {
                Some(sid) => conn.query_row(
                    "SELECT COUNT(*) FROM chunk_vector WHERE space_id = ?1",
                    params![sid],
                    |r| r.get(0),
                )?,
                None => 0,
            };
            let coverage_pct = if total_chunks > 0 {
                ((embedded_chunks as f64 / total_chunks as f64) * 1000.0).round() / 10.0
            } else {
                0.0
            };

            Ok(CorpusHealthReport {
                retrieval_mode: if active_space.is_some() && embedded_chunks > 0 {
                    "hybrid_rrf".to_owned()
                } else {
                    "fts_only".to_owned()
                },
                active_embedding_space: active_space,
                total_chunks,
                embedded_chunks,
                embedding_coverage_pct: coverage_pct,
                corpora,
                supplementary_counts: ext_counts,
                crossref,
            })
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CrossrefHealthSummary {
    pub resolved: i64,
    pub ambiguous: i64,
    pub external: i64,
    pub unresolved: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorpusHealthRow {
    pub corpus: String,
    pub documents: i64,
    pub latest_publication_date: Option<String>,
    pub latest_ingest_at: Option<String>,
    pub days_since_latest_ingest: Option<i64>,
    pub missing_valid_from_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorpusHealthReport {
    pub retrieval_mode: String,
    pub active_embedding_space: Option<String>,
    pub total_chunks: i64,
    pub embedded_chunks: i64,
    pub embedding_coverage_pct: f64,
    pub corpora: Vec<CorpusHealthRow>,
    pub supplementary_counts: std::collections::BTreeMap<String, i64>,
    pub crossref: CrossrefHealthSummary,
}
