//! Strictly isolated private client dossier workspaces (schema v6, SQLite).
//!
//! PRIVACY BOUNDARY: dossiers and dossier items are local-only and must NEVER be joined
//! into public corpus search, FTS, ingest, crossref-index, or remote calls.

use chrono::{NaiveDate, Utc};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{SqliteStore, StoreError};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DossierRecord {
    pub dossier_id: String,
    pub title: String,
    pub client_ref: String,
    pub facts_date: Option<String>,
    pub summary: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DossierItemRecord {
    pub item_id: String,
    pub dossier_id: String,
    pub item_kind: String,
    pub corpus: Option<String>,
    pub source_id: Option<String>,
    pub pinned_version_id: Option<String>,
    pub pinned_content_digest: Option<String>,
    pub payload_json: serde_json::Value,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DossierDetail {
    pub dossier: DossierRecord,
    pub items: Vec<DossierItemRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DossierDriftItem {
    pub item_id: String,
    pub corpus: String,
    pub source_id: String,
    pub pinned_version_id: Option<String>,
    pub latest_version_id: Option<String>,
    pub pinned_content_digest: Option<String>,
    pub latest_content_digest: Option<String>,
    pub latest_status: Option<String>,
    pub drift_kind: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewDossier {
    pub title: String,
    pub client_ref: String,
    pub facts_date: Option<NaiveDate>,
    pub summary: String,
    pub created_by: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateDossier {
    pub title: Option<String>,
    pub client_ref: Option<String>,
    pub facts_date: Option<Option<NaiveDate>>,
    pub summary: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewDossierItem {
    pub item_kind: String,
    pub corpus: Option<String>,
    pub source_id: Option<String>,
    pub pinned_version_id: Option<String>,
    pub pinned_content_digest: Option<String>,
    pub payload_json: serde_json::Value,
}

impl SqliteStore {
    pub fn list_dossiers(&self) -> Result<Vec<DossierRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dossier_id, title, client_ref, facts_date, summary, created_by, created_at, updated_at
                 FROM dossier ORDER BY updated_at DESC, title ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(DossierRecord {
                    dossier_id: row.get(0)?,
                    title: row.get(1)?,
                    client_ref: row.get(2)?,
                    facts_date: row.get(3)?,
                    summary: row.get(4)?,
                    created_by: row.get(5)?,
                    created_at: row.get(6)?,
                    updated_at: row.get(7)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn get_dossier(&self, dossier_id: &str) -> Result<Option<DossierDetail>, StoreError> {
        self.with_conn(|conn| {
            let dossier = conn
                .query_row(
                    "SELECT dossier_id, title, client_ref, facts_date, summary, created_by, created_at, updated_at
                     FROM dossier WHERE dossier_id = ?1",
                    params![dossier_id],
                    |row| {
                        Ok(DossierRecord {
                            dossier_id: row.get(0)?,
                            title: row.get(1)?,
                            client_ref: row.get(2)?,
                            facts_date: row.get(3)?,
                            summary: row.get(4)?,
                            created_by: row.get(5)?,
                            created_at: row.get(6)?,
                            updated_at: row.get(7)?,
                        })
                    },
                )
                .optional()?;
            let Some(dossier) = dossier else {
                return Ok(None);
            };
            let mut stmt = conn.prepare(
                "SELECT item_id, dossier_id, item_kind, corpus, source_id, pinned_version_id,
                        pinned_content_digest, payload_json, created_at
                 FROM dossier_item WHERE dossier_id = ?1 ORDER BY created_at ASC",
            )?;
            let items = stmt
                .query_map(params![dossier_id], |row| {
                    let payload_s: String = row.get(7)?;
                    Ok(DossierItemRecord {
                        item_id: row.get(0)?,
                        dossier_id: row.get(1)?,
                        item_kind: row.get(2)?,
                        corpus: row.get(3)?,
                        source_id: row.get(4)?,
                        pinned_version_id: row.get(5)?,
                        pinned_content_digest: row.get(6)?,
                        payload_json: serde_json::from_str(&payload_s)
                            .unwrap_or_else(|_| serde_json::json!({})),
                        created_at: row.get(8)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(DossierDetail { dossier, items }))
        })
    }

    pub fn create_dossier(&self, input: &NewDossier) -> Result<DossierRecord, StoreError> {
        let now = Utc::now().to_rfc3339();
        let id = Uuid::new_v4().to_string();
        let fd = input.facts_date.map(|d| d.to_string());
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO dossier (dossier_id, title, client_ref, facts_date, summary, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![id, input.title, input.client_ref, fd, input.summary, input.created_by, now, now],
            )?;
            Ok(DossierRecord {
                dossier_id: id,
                title: input.title.clone(),
                client_ref: input.client_ref.clone(),
                facts_date: fd,
                summary: input.summary.clone(),
                created_by: input.created_by.clone(),
                created_at: now.clone(),
                updated_at: now,
            })
        })
    }

    pub fn update_dossier(
        &self,
        dossier_id: &str,
        patch: &UpdateDossier,
    ) -> Result<Option<DossierRecord>, StoreError> {
        let now = Utc::now().to_rfc3339();
        self.with_conn(|conn| {
            let existing = conn
                .query_row(
                    "SELECT title, client_ref, facts_date, summary, created_by, created_at
                     FROM dossier WHERE dossier_id = ?1",
                    params![dossier_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, Option<String>>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, String>(5)?,
                        ))
                    },
                )
                .optional()?;
            let Some((old_title, old_ref, old_fd, old_summary, created_by, created_at)) = existing
            else {
                return Ok(None);
            };
            let title = patch.title.clone().unwrap_or(old_title);
            let client_ref = patch.client_ref.clone().unwrap_or(old_ref);
            let facts_date = match patch.facts_date {
                Some(opt) => opt.map(|d| d.to_string()),
                None => old_fd,
            };
            let summary = patch.summary.clone().unwrap_or(old_summary);
            conn.execute(
                "UPDATE dossier SET title=?1, client_ref=?2, facts_date=?3, summary=?4, updated_at=?5
                 WHERE dossier_id=?6",
                params![title, client_ref, facts_date, summary, now, dossier_id],
            )?;
            Ok(Some(DossierRecord {
                dossier_id: dossier_id.to_owned(),
                title,
                client_ref,
                facts_date,
                summary,
                created_by,
                created_at,
                updated_at: now,
            }))
        })
    }

    pub fn delete_dossier(&self, dossier_id: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM dossier_item WHERE dossier_id = ?1",
                params![dossier_id],
            )?;
            let changed = conn.execute(
                "DELETE FROM dossier WHERE dossier_id = ?1",
                params![dossier_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn add_dossier_item(
        &self,
        dossier_id: &str,
        item: &NewDossierItem,
    ) -> Result<DossierItemRecord, StoreError> {
        let now = Utc::now().to_rfc3339();
        let item_id = Uuid::new_v4().to_string();
        let payload_s = serde_json::to_string(&item.payload_json)?;
        self.with_conn(|conn| {
            let exists: Option<String> = conn
                .query_row(
                    "SELECT dossier_id FROM dossier WHERE dossier_id = ?1",
                    params![dossier_id],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StoreError::NotFound);
            }
            conn.execute(
                "INSERT INTO dossier_item (item_id, dossier_id, item_kind, corpus, source_id,
                    pinned_version_id, pinned_content_digest, payload_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    item_id,
                    dossier_id,
                    item.item_kind,
                    item.corpus,
                    item.source_id,
                    item.pinned_version_id,
                    item.pinned_content_digest,
                    payload_s,
                    now
                ],
            )?;
            conn.execute(
                "UPDATE dossier SET updated_at = ?1 WHERE dossier_id = ?2",
                params![now, dossier_id],
            )?;
            Ok(DossierItemRecord {
                item_id,
                dossier_id: dossier_id.to_owned(),
                item_kind: item.item_kind.clone(),
                corpus: item.corpus.clone(),
                source_id: item.source_id.clone(),
                pinned_version_id: item.pinned_version_id.clone(),
                pinned_content_digest: item.pinned_content_digest.clone(),
                payload_json: item.payload_json.clone(),
                created_at: now,
            })
        })
    }

    pub fn delete_dossier_item(&self, dossier_id: &str, item_id: &str) -> Result<bool, StoreError> {
        let now = Utc::now().to_rfc3339();
        self.with_conn(|conn| {
            let changed = conn.execute(
                "DELETE FROM dossier_item WHERE dossier_id = ?1 AND item_id = ?2",
                params![dossier_id, item_id],
            )?;
            if changed > 0 {
                conn.execute(
                    "UPDATE dossier SET updated_at = ?1 WHERE dossier_id = ?2",
                    params![now, dossier_id],
                )?;
            }
            Ok(changed > 0)
        })
    }

    /// Compare pinned `document`/`ext_document` items against the latest ingested version/digest.
    pub fn dossier_drift(&self, dossier_id: &str) -> Result<Vec<DossierDriftItem>, StoreError> {
        let Some(detail) = self.get_dossier(dossier_id)? else {
            return Err(StoreError::NotFound);
        };
        let mut drifts = Vec::new();
        self.with_conn(|conn| {
            for item in &detail.items {
                let (Some(corpus), Some(source_id)) =
                    (item.corpus.as_deref(), item.source_id.as_deref())
                else {
                    continue;
                };
                if item.item_kind == "document" {
                    let latest = conn
                        .query_row(
                            "SELECT v.version_pk, v.content_digest, v.status
                             FROM document_version v
                             JOIN legal_document d ON d.document_pk = v.document_pk
                             WHERE d.corpus = ?1 AND d.source_id = ?2
                             ORDER BY (v.valid_from IS NULL) ASC, v.valid_from DESC, v.rowid DESC
                             LIMIT 1",
                            params![corpus, source_id],
                            |row| {
                                Ok((
                                    row.get::<_, String>(0)?,
                                    row.get::<_, String>(1)?,
                                    row.get::<_, String>(2)?,
                                ))
                            },
                        )
                        .optional()?;
                    match latest {
                        None => drifts.push(DossierDriftItem {
                            item_id: item.item_id.clone(),
                            corpus: corpus.to_owned(),
                            source_id: source_id.to_owned(),
                            pinned_version_id: item.pinned_version_id.clone(),
                            latest_version_id: None,
                            pinned_content_digest: item.pinned_content_digest.clone(),
                            latest_content_digest: None,
                            latest_status: None,
                            drift_kind: "missing_in_corpus".to_owned(),
                        }),
                        Some((vid, digest, status)) => {
                            let up = status.to_ascii_uppercase();
                            let digest_changed = item
                                .pinned_content_digest
                                .as_deref()
                                .map(|p| p != digest)
                                .unwrap_or(false);
                            let ver_changed = item
                                .pinned_version_id
                                .as_deref()
                                .map(|p| p != vid)
                                .unwrap_or(false);
                            if up.contains("ABROGE") || up.contains("PERIME") {
                                drifts.push(DossierDriftItem {
                                    item_id: item.item_id.clone(),
                                    corpus: corpus.to_owned(),
                                    source_id: source_id.to_owned(),
                                    pinned_version_id: item.pinned_version_id.clone(),
                                    latest_version_id: Some(vid),
                                    pinned_content_digest: item.pinned_content_digest.clone(),
                                    latest_content_digest: Some(digest),
                                    latest_status: Some(status),
                                    drift_kind: "abrogated".to_owned(),
                                });
                            } else if digest_changed || ver_changed {
                                drifts.push(DossierDriftItem {
                                    item_id: item.item_id.clone(),
                                    corpus: corpus.to_owned(),
                                    source_id: source_id.to_owned(),
                                    pinned_version_id: item.pinned_version_id.clone(),
                                    latest_version_id: Some(vid),
                                    pinned_content_digest: item.pinned_content_digest.clone(),
                                    latest_content_digest: Some(digest),
                                    latest_status: Some(status),
                                    drift_kind: "modified".to_owned(),
                                });
                            }
                        }
                    }
                } else if item.item_kind == "ext_document" {
                    let latest: Option<String> = conn
                        .query_row(
                            "SELECT content_digest FROM supplementary_document WHERE corpus = ?1 AND source_id = ?2",
                            params![corpus, source_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    match latest {
                        None => drifts.push(DossierDriftItem {
                            item_id: item.item_id.clone(),
                            corpus: corpus.to_owned(),
                            source_id: source_id.to_owned(),
                            pinned_version_id: None,
                            latest_version_id: None,
                            pinned_content_digest: item.pinned_content_digest.clone(),
                            latest_content_digest: None,
                            latest_status: None,
                            drift_kind: "missing_in_corpus".to_owned(),
                        }),
                        Some(digest)
                            if item
                                .pinned_content_digest
                                .as_deref()
                                .map(|p| p != digest)
                                .unwrap_or(false) =>
                        {
                            drifts.push(DossierDriftItem {
                                item_id: item.item_id.clone(),
                                corpus: corpus.to_owned(),
                                source_id: source_id.to_owned(),
                                pinned_version_id: None,
                                latest_version_id: None,
                                pinned_content_digest: item.pinned_content_digest.clone(),
                                latest_content_digest: Some(digest),
                                latest_status: None,
                                drift_kind: "modified".to_owned(),
                            });
                        }
                        _ => {}
                    }
                }
            }
            Ok(drifts)
        })
    }

    /// Return `(dossier_id, title)` for private dossiers referencing `(corpus, source_id)`.
    /// Used only in local privileged watch digests / CLI (never exposed in unauthenticated feeds).
    pub fn dossiers_referencing_document(
        &self,
        corpus: &str,
        source_id: &str,
    ) -> Result<Vec<(String, String)>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT d.dossier_id, d.title
                 FROM dossier d
                 JOIN dossier_item i ON i.dossier_id = d.dossier_id
                 WHERE i.corpus = ?1 AND i.source_id = ?2
                 ORDER BY d.title ASC",
            )?;
            let rows = stmt.query_map(params![corpus, source_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
}
