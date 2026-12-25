//! Practitioner & entrepreneur PostgreSQL store extensions mirroring
//! `frenchadmin-store-sqlite::practitioner` for `profile = "prod"`.

use chrono::{DateTime, NaiveDate, Utc};
use frenchadmin_parser::{ExtCorpus, ExtDocumentRecord};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{PgStoreError, PostgresStore};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgBacklinkRow {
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
pub struct PgLookupMatch {
    pub kind: String,
    pub corpus: String,
    pub source_id: String,
    pub title: Option<String>,
    pub canonical_uri: Option<String>,
    pub opposable_l80a: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgWatchlistEntry {
    pub watch_id: String,
    pub kind: String,
    pub pattern: String,
    pub label: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgWatchDiffItem {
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
pub struct PgCabinetNote {
    pub note_id: String,
    pub entity_id: String,
    pub author: String,
    pub body: String,
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgExtSearchHit {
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

impl PostgresStore {
    pub async fn incoming_citations(
        &self,
        target_entity_id: &str,
        facts_date: Option<NaiveDate>,
        limit: usize,
    ) -> Result<Vec<PgBacklinkRow>, PgStoreError> {
        let cap = limit.clamp(1, 200) as i64;
        let rows = self
            .client
            .query(
                "SELECT e.edge_id, e.source_entity_id, e.relation_kind, e.evidence_kind,
                        e.valid_from, e.valid_to, d.corpus, d.source_id, d.title
                 FROM relation_edge e
                 LEFT JOIN legal_document d
                   ON (e.source_entity_id = d.corpus || ':' || d.source_id
                       OR e.source_entity_id = d.source_id)
                 WHERE e.target_entity_id = $1
                   AND ($2::date IS NULL OR (
                       e.valid_from IS NOT NULL AND e.valid_from <= $2::date AND
                       (e.valid_to IS NULL OR $2::date < e.valid_to)
                   ))
                 ORDER BY e.relation_kind ASC, e.source_entity_id ASC
                 LIMIT $3",
                &[&target_entity_id, &facts_date, &cap],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| PgBacklinkRow {
                edge_id: r.get(0),
                source_entity_id: r.get(1),
                relation_kind: r.get(2),
                evidence_kind: r.get(3),
                valid_from: r.get::<_, Option<NaiveDate>>(4).map(|d| d.to_string()),
                valid_to: r.get::<_, Option<NaiveDate>>(5).map(|d| d.to_string()),
                source_corpus: r.get(6),
                source_id: r.get(7),
                source_title: r.get(8),
            })
            .collect())
    }

    pub async fn lookup_documents(
        &self,
        raw_query: &str,
        limit: usize,
    ) -> Result<Vec<PgLookupMatch>, PgStoreError> {
        let q = raw_query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let like = format!("%{}%", escape_like(q));
        let cap = limit.clamp(1, 50) as i64;
        let rows = self
            .client
            .query(
                "SELECT corpus, source_id, title, canonical_uri
                 FROM legal_document
                 WHERE source_id = $1
                    OR source_id ILIKE $2 ESCAPE '\\'
                    OR coalesce(title,'') ILIKE $2 ESCAPE '\\'
                 ORDER BY CASE WHEN source_id = $1 THEN 0 WHEN source_id ILIKE $2 ESCAPE '\\' THEN 1 ELSE 2 END,
                          corpus ASC, source_id ASC
                 LIMIT $3",
                &[&q, &like, &cap],
            )
            .await?;
        let mut out: Vec<PgLookupMatch> = rows
            .into_iter()
            .map(|r| PgLookupMatch {
                kind: "core".to_owned(),
                corpus: r.get(0),
                source_id: r.get(1),
                title: r.get(2),
                canonical_uri: r.get(3),
                opposable_l80a: false,
            })
            .collect();
        if (out.len() as i64) < cap {
            let rem = cap - out.len() as i64;
            let erows = self
                .client
                .query(
                    "SELECT corpus, source_id, title, canonical_uri, opposable_l80a
                     FROM supplementary_document
                     WHERE source_id = $1
                        OR source_id ILIKE $2 ESCAPE '\\'
                        OR title ILIKE $2 ESCAPE '\\'
                     ORDER BY CASE WHEN source_id = $1 THEN 0 ELSE 1 END, corpus ASC, source_id ASC
                     LIMIT $3",
                    &[&q, &like, &rem],
                )
                .await?;
            for r in erows {
                out.push(PgLookupMatch {
                    kind: "supplementary".to_owned(),
                    corpus: r.get(0),
                    source_id: r.get(1),
                    title: Some(r.get(2)),
                    canonical_uri: r.get(3),
                    opposable_l80a: r.get(4),
                });
            }
        }
        Ok(out)
    }

    pub async fn list_watchlists(&self) -> Result<Vec<PgWatchlistEntry>, PgStoreError> {
        let rows = self
            .client
            .query(
                "SELECT watch_id, kind, pattern, label, created_at
                 FROM watchlist_entry ORDER BY created_at DESC",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| PgWatchlistEntry {
                watch_id: r.get(0),
                kind: r.get(1),
                pattern: r.get(2),
                label: r.get(3),
                created_at: r.get::<_, DateTime<Utc>>(4).to_rfc3339(),
            })
            .collect())
    }

    pub async fn add_watchlist(
        &self,
        kind: &str,
        pattern: &str,
        label: &str,
    ) -> Result<PgWatchlistEntry, PgStoreError> {
        let kind_norm = match kind {
            "entity" | "bofip_series" | "keyword" => kind,
            other => {
                return Err(PgStoreError::InvalidRecord(format!(
                    "invalid watchlist kind {other:?}; expected entity, bofip_series, or keyword"
                )));
            }
        };
        let now = Utc::now();
        let watch_id = Uuid::new_v4().to_string();
        let p = pattern.trim();
        let lbl = if label.trim().is_empty() {
            p
        } else {
            label.trim()
        };
        self.client
            .execute(
                "INSERT INTO watchlist_entry(watch_id, kind, pattern, label, created_at)
                 VALUES ($1,$2,$3,$4,$5)
                 ON CONFLICT (kind, pattern) DO UPDATE SET label = EXCLUDED.label",
                &[&watch_id, &kind_norm, &p, &lbl, &now],
            )
            .await?;
        let r = self
            .client
            .query_one(
                "SELECT watch_id, kind, pattern, label, created_at
                 FROM watchlist_entry WHERE kind = $1 AND pattern = $2",
                &[&kind_norm, &p],
            )
            .await?;
        Ok(PgWatchlistEntry {
            watch_id: r.get(0),
            kind: r.get(1),
            pattern: r.get(2),
            label: r.get(3),
            created_at: r.get::<_, DateTime<Utc>>(4).to_rfc3339(),
        })
    }

    pub async fn delete_watchlist(&self, watch_id: &str) -> Result<bool, PgStoreError> {
        let n = self
            .client
            .execute(
                "DELETE FROM watchlist_entry WHERE watch_id = $1",
                &[&watch_id],
            )
            .await?;
        Ok(n > 0)
    }

    pub async fn watch_diff(
        &self,
        since_run_id: Option<&str>,
    ) -> Result<Vec<PgWatchDiffItem>, PgStoreError> {
        let watches = self.list_watchlists().await?;
        if watches.is_empty() {
            return Ok(Vec::new());
        }
        let cutoff: Option<DateTime<Utc>> = match since_run_id {
            Some(rid) if !rid.trim().is_empty() => {
                let trimmed = rid.trim();
                let found = self
                    .client
                    .query_opt(
                        "SELECT started_at FROM ingest_run WHERE run_id = $1",
                        &[&trimmed],
                    )
                    .await?
                    .map(|r| r.get(0));
                match found {
                    Some(ts) => Some(ts),
                    None => {
                        return Err(PgStoreError::InvalidRecord(format!(
                            "since_run_id {trimmed:?} not found"
                        )));
                    }
                }
            }
            _ => None,
        };
        let mut out = Vec::new();
        for w in watches {
            let escaped = escape_like(&w.pattern);
            let like = format!("%{escaped}%");
            let prefix = format!("{escaped}%");
            let rows = match w.kind.as_str() {
                "entity" => {
                    self.client
                        .query(
                            "SELECT corpus, source_id, title, first_seen_at
                             FROM legal_document
                             WHERE ($1::timestamptz IS NULL OR first_seen_at >= $1::timestamptz)
                               AND (source_id = $2 OR corpus || ':' || source_id = $2)
                             ORDER BY first_seen_at DESC LIMIT 50",
                            &[&cutoff, &w.pattern],
                        )
                        .await?
                }
                "bofip_series" => {
                    self.client
                        .query(
                            "SELECT corpus, source_id, title, first_seen_at
                             FROM legal_document
                             WHERE ($1::timestamptz IS NULL OR first_seen_at >= $1::timestamptz)
                               AND corpus = 'bofip'
                               AND (source_id ILIKE $2 ESCAPE '\\' OR coalesce(title,'') ILIKE $3 ESCAPE '\\')
                             ORDER BY first_seen_at DESC LIMIT 50",
                            &[&cutoff, &prefix, &like],
                        )
                        .await?
                }
                _ => {
                    self.client
                        .query(
                            "SELECT corpus, source_id, title, first_seen_at
                             FROM legal_document
                             WHERE ($1::timestamptz IS NULL OR first_seen_at >= $1::timestamptz)
                               AND (source_id ILIKE $2 ESCAPE '\\' OR coalesce(title,'') ILIKE $2 ESCAPE '\\')
                             ORDER BY first_seen_at DESC LIMIT 50",
                            &[&cutoff, &like],
                        )
                        .await?
                }
            };
            for r in rows {
                out.push(PgWatchDiffItem {
                    watch_id: w.watch_id.clone(),
                    label: w.label.clone(),
                    pattern: w.pattern.clone(),
                    match_reason: format!("matched {} rule", w.kind),
                    corpus: r.get(0),
                    source_id: r.get(1),
                    title: r.get(2),
                    observed_at: r.get::<_, DateTime<Utc>>(3).to_rfc3339(),
                });
            }
            if w.kind == "keyword" {
                let erows = self
                    .client
                    .query(
                        "SELECT corpus, source_id, title, ingested_at
                         FROM supplementary_document
                         WHERE ($1::timestamptz IS NULL OR ingested_at >= $1::timestamptz)
                           AND (source_id ILIKE $2 ESCAPE '\\' OR title ILIKE $2 ESCAPE '\\')
                         ORDER BY ingested_at DESC LIMIT 50",
                        &[&cutoff, &like],
                    )
                    .await?;
                for r in erows {
                    out.push(PgWatchDiffItem {
                        watch_id: w.watch_id.clone(),
                        label: w.label.clone(),
                        pattern: w.pattern.clone(),
                        match_reason: "matched keyword rule (supplementary)".to_owned(),
                        corpus: r.get(0),
                        source_id: r.get(1),
                        title: Some(r.get(2)),
                        observed_at: r.get::<_, DateTime<Utc>>(3).to_rfc3339(),
                    });
                }
            }
        }
        Ok(out)
    }

    pub async fn put_ext_documents(
        &self,
        records: &[ExtDocumentRecord],
    ) -> Result<usize, PgStoreError> {
        let now = Utc::now();
        for rec in records {
            self.client
                .execute(
                    "INSERT INTO supplementary_document(
                        corpus, source_id, title, body_text, publication_date, valid_from,
                        valid_to, canonical_uri, opposable_l80a, license_id, content_digest,
                        metadata_json, ingested_at
                    ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
                    ON CONFLICT (corpus, source_id) DO UPDATE SET
                        title = EXCLUDED.title,
                        body_text = EXCLUDED.body_text,
                        publication_date = EXCLUDED.publication_date,
                        valid_from = EXCLUDED.valid_from,
                        valid_to = EXCLUDED.valid_to,
                        canonical_uri = EXCLUDED.canonical_uri,
                        opposable_l80a = EXCLUDED.opposable_l80a,
                        content_digest = EXCLUDED.content_digest,
                        metadata_json = EXCLUDED.metadata_json,
                        ingested_at = EXCLUDED.ingested_at",
                    &[
                        &rec.corpus.as_str(),
                        &rec.source_id,
                        &rec.title,
                        &rec.body_text,
                        &rec.publication_date,
                        &rec.valid_from,
                        &rec.valid_to,
                        &rec.canonical_uri,
                        &rec.opposable_l80a,
                        &rec.license_id,
                        &rec.content_digest,
                        &rec.metadata,
                        &now,
                    ],
                )
                .await?;
        }
        Ok(records.len())
    }

    pub async fn search_ext_documents(
        &self,
        query: &str,
        corpus_filter: Option<ExtCorpus>,
        limit: usize,
    ) -> Result<Vec<PgExtSearchHit>, PgStoreError> {
        let cap = limit.clamp(1, 50) as i64;
        let corpus_s = corpus_filter.map(|c| c.as_str().to_owned());
        let rows = self
            .client
            .query(
                "SELECT corpus, source_id, title, body_text, publication_date, valid_from,
                        valid_to, canonical_uri, opposable_l80a, license_id, content_digest,
                        metadata_json
                 FROM supplementary_document
                 WHERE search_vector @@ websearch_to_tsquery('french', $1)
                   AND ($2::text IS NULL OR corpus = $2::text)
                 ORDER BY ts_rank_cd(search_vector, websearch_to_tsquery('french', $1)) DESC
                 LIMIT $3",
                &[&query, &corpus_s, &cap],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let body: String = r.get(3);
                PgExtSearchHit {
                    corpus: r.get(0),
                    source_id: r.get(1),
                    title: r.get(2),
                    snippet: body.chars().take(360).collect(),
                    publication_date: r.get::<_, Option<NaiveDate>>(4).map(|d| d.to_string()),
                    valid_from: r.get::<_, Option<NaiveDate>>(5).map(|d| d.to_string()),
                    valid_to: r.get::<_, Option<NaiveDate>>(6).map(|d| d.to_string()),
                    canonical_uri: r.get(7),
                    opposable_l80a: r.get(8),
                    license_id: r.get(9),
                    content_digest: r.get(10),
                    metadata: r.get(11),
                }
            })
            .collect())
    }

    pub async fn get_ext_document(
        &self,
        corpus: ExtCorpus,
        source_id: &str,
    ) -> Result<Option<PgExtSearchHit>, PgStoreError> {
        let row = self
            .client
            .query_opt(
                "SELECT corpus, source_id, title, body_text, publication_date, valid_from,
                        valid_to, canonical_uri, opposable_l80a, license_id, content_digest,
                        metadata_json
                 FROM supplementary_document WHERE corpus = $1 AND source_id = $2",
                &[&corpus.as_str(), &source_id],
            )
            .await?;
        Ok(row.map(|r| PgExtSearchHit {
            corpus: r.get(0),
            source_id: r.get(1),
            title: r.get(2),
            snippet: r.get(3),
            publication_date: r.get::<_, Option<NaiveDate>>(4).map(|d| d.to_string()),
            valid_from: r.get::<_, Option<NaiveDate>>(5).map(|d| d.to_string()),
            valid_to: r.get::<_, Option<NaiveDate>>(6).map(|d| d.to_string()),
            canonical_uri: r.get(7),
            opposable_l80a: r.get(8),
            license_id: r.get(9),
            content_digest: r.get(10),
            metadata: r.get(11),
        }))
    }

    pub async fn list_ext_counts(&self) -> Result<Vec<(String, i64)>, PgStoreError> {
        let rows = self
            .client
            .query(
                "SELECT corpus, COUNT(*) FROM supplementary_document GROUP BY corpus ORDER BY corpus",
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(|r| (r.get(0), r.get(1))).collect())
    }

    pub async fn list_cabinet_notes(
        &self,
        entity_id: Option<&str>,
    ) -> Result<Vec<PgCabinetNote>, PgStoreError> {
        let rows =
            match entity_id {
                Some(e) if !e.trim().is_empty() => self
                    .client
                    .query(
                        "SELECT note_id, entity_id, author, body, tags_json, created_at, updated_at
                         FROM cabinet_note WHERE entity_id = $1 ORDER BY updated_at DESC LIMIT 200",
                        &[&e.trim()],
                    )
                    .await?,
                _ => self
                    .client
                    .query(
                        "SELECT note_id, entity_id, author, body, tags_json, created_at, updated_at
                         FROM cabinet_note ORDER BY updated_at DESC LIMIT 200",
                        &[],
                    )
                    .await?,
            };
        Ok(rows
            .into_iter()
            .map(|r| {
                let tags_v: serde_json::Value = r.get(4);
                let tags = serde_json::from_value(tags_v).unwrap_or_default();
                PgCabinetNote {
                    note_id: r.get(0),
                    entity_id: r.get(1),
                    author: r.get(2),
                    body: r.get(3),
                    tags,
                    created_at: r.get::<_, DateTime<Utc>>(5).to_rfc3339(),
                    updated_at: r.get::<_, DateTime<Utc>>(6).to_rfc3339(),
                }
            })
            .collect())
    }

    pub async fn add_cabinet_note(
        &self,
        entity_id: &str,
        author: &str,
        body: &str,
        tags: &[String],
    ) -> Result<PgCabinetNote, PgStoreError> {
        let now = Utc::now();
        let note_id = Uuid::new_v4().to_string();
        let tags_v = serde_json::to_value(tags)?;
        self.client
            .execute(
                "INSERT INTO cabinet_note(note_id, entity_id, author, body, tags_json, created_at, updated_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7)",
                &[
                    &note_id,
                    &entity_id.trim(),
                    &author.trim(),
                    &body.trim(),
                    &tags_v,
                    &now,
                    &now,
                ],
            )
            .await?;
        Ok(PgCabinetNote {
            note_id,
            entity_id: entity_id.trim().to_owned(),
            author: author.trim().to_owned(),
            body: body.trim().to_owned(),
            tags: tags.to_vec(),
            created_at: now.to_rfc3339(),
            updated_at: now.to_rfc3339(),
        })
    }

    pub async fn delete_cabinet_note(&self, note_id: &str) -> Result<bool, PgStoreError> {
        let n = self
            .client
            .execute("DELETE FROM cabinet_note WHERE note_id = $1", &[&note_id])
            .await?;
        Ok(n > 0)
    }
}

fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

impl PostgresStore {
    /// Lexical French FTS search with `SearchFacets` pushed down into SQL before `LIMIT`
    /// so filtered queries never suffer rank-50 post-filter truncation.
    pub async fn search_full_with_facets(
        &self,
        query: &str,
        limit: usize,
        facts_date: Option<NaiveDate>,
        facets: Option<&frenchadmin_retrieval::SearchFacets>,
    ) -> Result<Vec<crate::extensions::PgSearchHitFull>, PgStoreError> {
        let Some(facets) = facets.filter(|f| !f.is_empty()) else {
            return self.search_full(query, limit, facts_date).await;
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
        let cap = limit.clamp(1, 100) as i64;
        let like_opt = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("%{}%", escape_like(s)))
        };
        let jur = like_opt(&facets.jurisdiction);
        let form = like_opt(&facets.formation);
        let pub_sel = like_opt(&facets.publication_selection);
        let out = like_opt(&facets.outcome);
        let corpora_opt: Option<Vec<String>> = (!core_corpora.is_empty()).then_some(core_corpora);

        let rows = self
            .client
            .query(
                "SELECT c.chunk_pk,
                        ts_rank_cd(s.search_vector, plainto_tsquery('french', $1), 1)::double precision AS rank
                 FROM chunk_search_text s
                 JOIN chunk c ON c.chunk_pk = s.chunk_pk
                 JOIN text_unit u ON u.unit_pk = c.unit_pk
                 JOIN document_version v ON v.version_pk = u.version_pk
                 JOIN legal_document d ON d.document_pk = u.document_pk
                 WHERE s.search_vector @@ plainto_tsquery('french', $1)
                   AND ($2::date IS NULL OR NOT (
                     (v.validity_state = 'bounded'
                       AND v.valid_from IS NOT NULL AND v.valid_to IS NOT NULL
                       AND v.valid_to > v.valid_from
                       AND ($2::date < v.valid_from OR $2::date >= v.valid_to))
                     OR (v.validity_state = 'open_start'
                       AND v.valid_from IS NULL AND v.valid_to IS NOT NULL
                       AND $2::date >= v.valid_to)
                     OR (v.validity_state = 'open_end'
                       AND v.valid_from IS NOT NULL AND v.valid_to IS NULL
                       AND $2::date < v.valid_from)
                   ))
                   AND ($3::text[] IS NULL OR d.corpus = ANY($3::text[]))
                   AND ($4::text IS NULL OR coalesce(v.raw_metadata #>> '{meta_juri,juridiction}', v.raw_metadata ->> 'jurisdiction', '') ILIKE $4 ESCAPE '\\')
                   AND ($5::text IS NULL OR coalesce(v.raw_metadata #>> '{meta_juri_admin,formation}', v.raw_metadata ->> 'formation', '') ILIKE $5 ESCAPE '\\')
                   AND ($6::text IS NULL OR coalesce(v.raw_metadata #>> '{meta_juri_admin,publi_recueil}', v.raw_metadata #>> '{meta_juri,publie}', v.raw_metadata #>> '{meta_juri_admin,publication_recueil}', v.raw_metadata ->> 'publication', '') ILIKE $6 ESCAPE '\\')
                   AND ($7::text IS NULL OR coalesce(v.raw_metadata #>> '{meta_juri,solution}', v.raw_metadata ->> 'solution', '') ILIKE $7 ESCAPE '\\')
                 ORDER BY rank DESC, c.chunk_pk ASC
                 LIMIT $8",
                &[&query, &facts_date, &corpora_opt, &jur, &form, &pub_sel, &out, &cap],
            )
            .await?;

        let mut hits = Vec::new();
        for row in rows {
            let chunk_pk: Uuid = row.get("chunk_pk");
            let rank: f64 = row.get("rank");
            if let Some(hit) = self
                .load_search_hit_by_chunk_id(&chunk_pk.to_string(), facts_date, rank)
                .await?
            {
                hits.push(hit);
            }
        }
        Ok(hits)
    }

    pub async fn corpus_health_report(&self) -> Result<PgCorpusHealthReport, PgStoreError> {
        let today = Utc::now().date_naive();
        let rows = self
            .client
            .query(
                "SELECT d.corpus,
                        COUNT(DISTINCT d.document_pk),
                        MAX(v.publication_date),
                        SUM(CASE WHEN v.valid_from IS NULL THEN 1 ELSE 0 END),
                        COUNT(v.version_pk)
                 FROM legal_document d
                 LEFT JOIN document_version v ON v.document_pk = d.document_pk
                 GROUP BY d.corpus
                 ORDER BY d.corpus ASC",
                &[],
            )
            .await?;
        let mut corpora = Vec::new();
        for r in rows {
            let corpus: String = r.get(0);
            let documents: i64 = r.get(1);
            let latest_pub = r.get::<_, Option<NaiveDate>>(2).map(|d| d.to_string());
            let missing_vf: i64 = r.get(3);
            let total_ver: i64 = r.get(4);
            let missing_pct = if total_ver > 0 {
                ((missing_vf as f64 / total_ver as f64) * 1000.0).round() / 10.0
            } else {
                0.0
            };
            let ing: Option<DateTime<Utc>> = self
                .client
                .query_opt(
                    "SELECT MAX(COALESCE(finished_at, started_at)) FROM ingest_run WHERE corpus = $1",
                    &[&corpus],
                )
                .await?
                .and_then(|x| x.get(0));
            let days = ing.map(|dt| (today - dt.date_naive()).num_days().max(0));
            corpora.push(PgCorpusHealthRow {
                corpus,
                documents,
                latest_publication_date: latest_pub,
                latest_ingest_at: ing.map(|dt| dt.to_rfc3339()),
                days_since_latest_ingest: days,
                missing_valid_from_pct: missing_pct,
            });
        }

        let mut crossref = PgCrossrefHealthSummary::default();
        for r in self
            .client
            .query(
                "SELECT resolution_status, COUNT(*) FROM reference_mention GROUP BY resolution_status",
                &[],
            )
            .await?
        {
            let st: String = r.get(0);
            let n: i64 = r.get(1);
            match st.as_str() {
                "resolved" | "reviewed" => crossref.resolved += n,
                "ambiguous" => crossref.ambiguous += n,
                "external" => crossref.external += n,
                _ => crossref.unresolved += n,
            }
        }

        let mut supplementary_counts = std::collections::BTreeMap::new();
        for c in ExtCorpus::ALL {
            supplementary_counts.insert(c.as_str().to_owned(), 0i64);
        }
        for r in self
            .client
            .query(
                "SELECT corpus, COUNT(*) FROM supplementary_document GROUP BY corpus",
                &[],
            )
            .await?
        {
            supplementary_counts.insert(r.get(0), r.get(1));
        }

        let total_chunks: i64 = self
            .client
            .query_one("SELECT COUNT(*) FROM chunk", &[])
            .await?
            .get(0);
        let active_space: Option<String> = self
            .client
            .query_opt(
                "SELECT space_id FROM embedding_space WHERE state = 'active' LIMIT 1",
                &[],
            )
            .await?
            .map(|r| r.get(0));
        let embedded_chunks: i64 = match active_space.as_deref() {
            Some(sid) => self
                .client
                .query_one(
                    "SELECT COUNT(*) FROM chunk_vector_bge_m3 WHERE space_id = $1",
                    &[&sid],
                )
                .await?
                .get(0),
            None => 0,
        };
        let coverage_pct = if total_chunks > 0 {
            ((embedded_chunks as f64 / total_chunks as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        Ok(PgCorpusHealthReport {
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
            supplementary_counts,
            crossref,
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PgCrossrefHealthSummary {
    pub resolved: i64,
    pub ambiguous: i64,
    pub external: i64,
    pub unresolved: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PgCorpusHealthRow {
    pub corpus: String,
    pub documents: i64,
    pub latest_publication_date: Option<String>,
    pub latest_ingest_at: Option<String>,
    pub days_since_latest_ingest: Option<i64>,
    pub missing_valid_from_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PgCorpusHealthReport {
    pub retrieval_mode: String,
    pub active_embedding_space: Option<String>,
    pub total_chunks: i64,
    pub embedded_chunks: i64,
    pub embedding_coverage_pct: f64,
    pub corpora: Vec<PgCorpusHealthRow>,
    pub supplementary_counts: std::collections::BTreeMap<String, i64>,
    pub crossref: PgCrossrefHealthSummary,
}
