//! Strictly isolated private client dossier workspaces (schema v6, PostgreSQL).

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{PgStoreError, PostgresStore};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgDossierRecord {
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
pub struct PgDossierItemRecord {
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
pub struct PgDossierDetail {
    pub dossier: PgDossierRecord,
    pub items: Vec<PgDossierItemRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgDossierDriftItem {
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

impl PostgresStore {
    pub async fn list_dossiers(&self) -> Result<Vec<PgDossierRecord>, PgStoreError> {
        let rows = self
            .client
            .query(
                "SELECT dossier_id, title, client_ref, facts_date, summary, created_by, created_at, updated_at
                 FROM dossier ORDER BY updated_at DESC, title ASC",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| PgDossierRecord {
                dossier_id: r.get(0),
                title: r.get(1),
                client_ref: r.get(2),
                facts_date: r.get::<_, Option<NaiveDate>>(3).map(|d| d.to_string()),
                summary: r.get(4),
                created_by: r.get(5),
                created_at: r.get::<_, DateTime<Utc>>(6).to_rfc3339(),
                updated_at: r.get::<_, DateTime<Utc>>(7).to_rfc3339(),
            })
            .collect())
    }

    pub async fn get_dossier(
        &self,
        dossier_id: &str,
    ) -> Result<Option<PgDossierDetail>, PgStoreError> {
        let row = self
            .client
            .query_opt(
                "SELECT dossier_id, title, client_ref, facts_date, summary, created_by, created_at, updated_at
                 FROM dossier WHERE dossier_id = $1",
                &[&dossier_id],
            )
            .await?;
        let Some(r) = row else {
            return Ok(None);
        };
        let dossier = PgDossierRecord {
            dossier_id: r.get(0),
            title: r.get(1),
            client_ref: r.get(2),
            facts_date: r.get::<_, Option<NaiveDate>>(3).map(|d| d.to_string()),
            summary: r.get(4),
            created_by: r.get(5),
            created_at: r.get::<_, DateTime<Utc>>(6).to_rfc3339(),
            updated_at: r.get::<_, DateTime<Utc>>(7).to_rfc3339(),
        };
        let item_rows = self
            .client
            .query(
                "SELECT item_id, dossier_id, item_kind, corpus, source_id, pinned_version_id,
                        pinned_content_digest, payload_json, created_at
                 FROM dossier_item WHERE dossier_id = $1 ORDER BY created_at ASC",
                &[&dossier_id],
            )
            .await?;
        let items = item_rows
            .into_iter()
            .map(|r| PgDossierItemRecord {
                item_id: r.get(0),
                dossier_id: r.get(1),
                item_kind: r.get(2),
                corpus: r.get(3),
                source_id: r.get(4),
                pinned_version_id: r.get(5),
                pinned_content_digest: r.get(6),
                payload_json: r.get(7),
                created_at: r.get::<_, DateTime<Utc>>(8).to_rfc3339(),
            })
            .collect();
        Ok(Some(PgDossierDetail { dossier, items }))
    }

    pub async fn create_dossier(
        &self,
        title: &str,
        client_ref: &str,
        facts_date: Option<NaiveDate>,
        summary: &str,
        created_by: &str,
    ) -> Result<PgDossierRecord, PgStoreError> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now();
        self.client
            .execute(
                "INSERT INTO dossier (dossier_id, title, client_ref, facts_date, summary, created_by, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                &[&id, &title, &client_ref, &facts_date, &summary, &created_by, &now, &now],
            )
            .await?;
        Ok(PgDossierRecord {
            dossier_id: id,
            title: title.to_owned(),
            client_ref: client_ref.to_owned(),
            facts_date: facts_date.map(|d| d.to_string()),
            summary: summary.to_owned(),
            created_by: created_by.to_owned(),
            created_at: now.to_rfc3339(),
            updated_at: now.to_rfc3339(),
        })
    }

    pub async fn update_dossier(
        &self,
        dossier_id: &str,
        title: Option<&str>,
        client_ref: Option<&str>,
        facts_date: Option<Option<NaiveDate>>,
        summary: Option<&str>,
    ) -> Result<Option<PgDossierRecord>, PgStoreError> {
        let Some(old) = self
            .client
            .query_opt(
                "SELECT title, client_ref, facts_date, summary, created_by, created_at
                 FROM dossier WHERE dossier_id = $1",
                &[&dossier_id],
            )
            .await?
        else {
            return Ok(None);
        };
        let new_title: String = title
            .map(str::to_owned)
            .unwrap_or_else(|| old.get::<_, String>(0));
        let new_ref: String = client_ref
            .map(str::to_owned)
            .unwrap_or_else(|| old.get::<_, String>(1));
        let new_fd: Option<NaiveDate> = match facts_date {
            Some(opt) => opt,
            None => old.get(2),
        };
        let new_summary: String = summary
            .map(str::to_owned)
            .unwrap_or_else(|| old.get::<_, String>(3));
        let created_by: String = old.get(4);
        let created_at: DateTime<Utc> = old.get(5);
        let now = Utc::now();
        self.client
            .execute(
                "UPDATE dossier SET title=$1, client_ref=$2, facts_date=$3, summary=$4, updated_at=$5
                 WHERE dossier_id=$6",
                &[
                    &new_title,
                    &new_ref,
                    &new_fd,
                    &new_summary,
                    &now,
                    &dossier_id,
                ],
            )
            .await?;
        Ok(Some(PgDossierRecord {
            dossier_id: dossier_id.to_owned(),
            title: new_title,
            client_ref: new_ref,
            facts_date: new_fd.map(|d| d.to_string()),
            summary: new_summary,
            created_by,
            created_at: created_at.to_rfc3339(),
            updated_at: now.to_rfc3339(),
        }))
    }

    pub async fn delete_dossier(&self, dossier_id: &str) -> Result<bool, PgStoreError> {
        let n = self
            .client
            .execute("DELETE FROM dossier WHERE dossier_id = $1", &[&dossier_id])
            .await?;
        Ok(n > 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn add_dossier_item(
        &self,
        dossier_id: &str,
        item_kind: &str,
        corpus: Option<&str>,
        source_id: Option<&str>,
        pinned_version_id: Option<&str>,
        pinned_content_digest: Option<&str>,
        payload_json: &serde_json::Value,
    ) -> Result<PgDossierItemRecord, PgStoreError> {
        let exists = self
            .client
            .query_opt(
                "SELECT dossier_id FROM dossier WHERE dossier_id = $1",
                &[&dossier_id],
            )
            .await?;
        if exists.is_none() {
            return Err(PgStoreError::NotFound);
        }
        let item_id = Uuid::new_v4().to_string();
        let now = Utc::now();
        self.client
            .execute(
                "INSERT INTO dossier_item (item_id, dossier_id, item_kind, corpus, source_id,
                    pinned_version_id, pinned_content_digest, payload_json, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
                &[
                    &item_id,
                    &dossier_id,
                    &item_kind,
                    &corpus,
                    &source_id,
                    &pinned_version_id,
                    &pinned_content_digest,
                    payload_json,
                    &now,
                ],
            )
            .await?;
        self.client
            .execute(
                "UPDATE dossier SET updated_at = $1 WHERE dossier_id = $2",
                &[&now, &dossier_id],
            )
            .await?;
        Ok(PgDossierItemRecord {
            item_id,
            dossier_id: dossier_id.to_owned(),
            item_kind: item_kind.to_owned(),
            corpus: corpus.map(str::to_owned),
            source_id: source_id.map(str::to_owned),
            pinned_version_id: pinned_version_id.map(str::to_owned),
            pinned_content_digest: pinned_content_digest.map(str::to_owned),
            payload_json: payload_json.clone(),
            created_at: now.to_rfc3339(),
        })
    }

    pub async fn delete_dossier_item(
        &self,
        dossier_id: &str,
        item_id: &str,
    ) -> Result<bool, PgStoreError> {
        let n = self
            .client
            .execute(
                "DELETE FROM dossier_item WHERE dossier_id = $1 AND item_id = $2",
                &[&dossier_id, &item_id],
            )
            .await?;
        if n > 0 {
            let now = Utc::now();
            self.client
                .execute(
                    "UPDATE dossier SET updated_at = $1 WHERE dossier_id = $2",
                    &[&now, &dossier_id],
                )
                .await?;
        }
        Ok(n > 0)
    }

    pub async fn dossier_drift(
        &self,
        dossier_id: &str,
    ) -> Result<Vec<PgDossierDriftItem>, PgStoreError> {
        let Some(detail) = self.get_dossier(dossier_id).await? else {
            return Err(PgStoreError::NotFound);
        };
        let mut drifts = Vec::new();
        for item in &detail.items {
            let (Some(corpus), Some(source_id)) =
                (item.corpus.as_deref(), item.source_id.as_deref())
            else {
                continue;
            };
            if item.item_kind == "document" {
                let row = self
                    .client
                    .query_opt(
                        "SELECT v.version_pk::text, v.content_digest, v.status
                         FROM document_version v
                         JOIN legal_document d ON d.document_pk = v.document_pk
                         WHERE d.corpus = $1 AND d.source_id = $2
                         ORDER BY v.valid_from DESC NULLS LAST, v.version_pk DESC
                         LIMIT 1",
                        &[&corpus, &source_id],
                    )
                    .await?;
                match row {
                    None => drifts.push(PgDossierDriftItem {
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
                    Some(r) => {
                        let vid: String = r.get(0);
                        let digest: String = r.get(1);
                        let status: String = r.get(2);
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
                            drifts.push(PgDossierDriftItem {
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
                            drifts.push(PgDossierDriftItem {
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
                let row = self
                    .client
                    .query_opt(
                        "SELECT content_digest FROM supplementary_document WHERE corpus = $1 AND source_id = $2",
                        &[&corpus, &source_id],
                    )
                    .await?;
                match row {
                    None => drifts.push(PgDossierDriftItem {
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
                    Some(r) => {
                        let digest: String = r.get(0);
                        if item
                            .pinned_content_digest
                            .as_deref()
                            .map(|p| p != digest)
                            .unwrap_or(false)
                        {
                            drifts.push(PgDossierDriftItem {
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
                    }
                }
            }
        }
        Ok(drifts)
    }

    pub async fn dossiers_referencing_document(
        &self,
        corpus: &str,
        source_id: &str,
    ) -> Result<Vec<(String, String)>, PgStoreError> {
        let rows = self
            .client
            .query(
                "SELECT DISTINCT d.dossier_id, d.title
                 FROM dossier d
                 JOIN dossier_item i ON i.dossier_id = d.dossier_id
                 WHERE i.corpus = $1 AND i.source_id = $2
                 ORDER BY d.title ASC",
                &[&corpus, &source_id],
            )
            .await?;
        Ok(rows.into_iter().map(|r| (r.get(0), r.get(1))).collect())
    }
}
