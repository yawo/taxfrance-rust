//! Cross-reference extraction & relation indexing over stored SQLite documents,
//! plus subset export helpers.

use std::collections::{BTreeMap, BTreeSet};

use chrono::Utc;
use frenchadmin_crossref::{
    CatalogEntry, CodeFamily, EvidenceKind, ReferenceCatalog, RelationEdge, RelationKind,
    ResolutionPolicy, ResolutionStatus, ReviewItem, ReviewItemKind, ReviewItemState,
    bofip_relation_to_kind, dila_link_to_kind, extract_mentions, resolve_mentions,
};
use frenchadmin_domain::{CanonicalHasher, DocumentId, Sha256Digest, UnitId, VersionId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{SqliteStore, StoreError};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossrefIndexReport {
    pub documents_scanned: usize,
    pub catalog_entries: usize,
    pub mentions_extracted: usize,
    pub mentions_resolved: usize,
    pub mentions_ambiguous: usize,
    pub mentions_unresolved: usize,
    pub mentions_external: usize,
    pub route_counts: BTreeMap<String, usize>,
    pub metadata_edges_written: usize,
    pub mention_edges_written: usize,
    pub review_items_enqueued: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedEdge {
    pub edge_id: String,
    pub source_id: String,
    pub target_id: String,
    pub relation_kind: String,
    pub evidence_kind: String,
}

impl SqliteStore {
    /// Return every canonical `source_id` stored in `legal_document`.
    pub fn list_document_source_ids(&self) -> Result<BTreeSet<String>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt =
                conn.prepare("SELECT source_id FROM legal_document ORDER BY source_id")?;
            let mut rows = stmt.query([])?;
            let mut out = BTreeSet::new();
            while let Some(row) = rows.next()? {
                out.insert(row.get::<_, String>(0)?);
            }
            Ok(out)
        })
    }

    /// Export all `relation_edge` rows deterministically for subset closure.
    pub fn list_all_relation_edges(&self) -> Result<Vec<ExportedEdge>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT edge_id, source_entity_id, target_entity_id, relation_kind, evidence_kind
                 FROM relation_edge
                 ORDER BY relation_kind, source_entity_id, target_entity_id, edge_id",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push(ExportedEdge {
                    edge_id: row.get(0)?,
                    source_id: row.get(1)?,
                    target_id: row.get(2)?,
                    relation_kind: row.get(3)?,
                    evidence_kind: row.get(4)?,
                });
            }
            Ok(out)
        })
    }

    /// Build a `ReferenceCatalog` from stored LEGI documents, extract official
    /// DILA/BOFiP metadata edges plus prose cross-reference mentions across all
    /// stored text units, resolve via cascade A–E, and persist mentions, edges,
    /// and ambiguous review-queue items idempotently.
    pub fn index_cross_references(
        &self,
        policy: &ResolutionPolicy,
    ) -> Result<CrossrefIndexReport, StoreError> {
        let mut report = CrossrefIndexReport::default();

        // 1. Load LEGI catalog entries.
        let catalog_entries = self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.document_pk, d.source_id, d.parent_source_id, v.version_pk,
                        v.valid_from, v.valid_to, v.raw_metadata
                 FROM legal_document d
                 JOIN document_version v ON v.document_pk = d.document_pk
                 WHERE d.corpus = 'legi'",
            )?;
            let mut rows = stmt.query([])?;
            let mut entries = Vec::new();
            while let Some(row) = rows.next()? {
                let doc_pk: String = row.get(0)?;
                let source_id: String = row.get(1)?;
                let parent_id: Option<String> = row.get(2)?;
                let ver_pk: String = row.get(3)?;
                let valid_from = crate::parse_date_opt(row.get(4)?, "valid_from")?;
                let valid_to = crate::parse_date_opt(row.get(5)?, "valid_to")?;
                let raw: serde_json::Value = crate::parse_json(row.get(6)?)?;
                let num = raw
                    .pointer("/meta_article/num")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if num.trim().is_empty() {
                    continue;
                }
                let parent = parent_id.unwrap_or_default();
                let family = code_family_from_parent(&parent);
                let doc_uuid = Uuid::parse_str(&doc_pk).map_err(|_| {
                    StoreError::InvalidMetadata(format!("invalid document_pk {doc_pk:?}"))
                })?;
                let ver_uuid = Uuid::parse_str(&ver_pk).map_err(|_| {
                    StoreError::InvalidMetadata(format!("invalid version_pk {ver_pk:?}"))
                })?;
                entries.push(CatalogEntry::new(
                    DocumentId(doc_uuid),
                    Some(VersionId(ver_uuid)),
                    source_id,
                    parent,
                    family,
                    num,
                    valid_from,
                    valid_to,
                ));
            }
            Ok(entries)
        })?;
        report.catalog_entries = catalog_entries.len();
        let catalog = ReferenceCatalog::new(catalog_entries);

        // 2. Load documents + version metadata + artifact digests for official edges.
        let versions = self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.corpus, d.source_id, d.parent_source_id, v.version_pk,
                        v.publication_date, v.valid_from, v.valid_to, v.raw_metadata, a.sha256
                 FROM legal_document d
                 JOIN document_version v ON v.document_pk = d.document_pk
                 JOIN source_artifact a ON a.artifact_id = v.source_artifact_id
                 ORDER BY d.corpus, d.source_id",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    crate::parse_date_opt(row.get(4)?, "publication_date")?,
                    crate::parse_date_opt(row.get(5)?, "valid_from")?,
                    crate::parse_date_opt(row.get(6)?, "valid_to")?,
                    crate::parse_json(row.get(7)?)?,
                    row.get::<_, String>(8)?,
                ));
            }
            Ok(out)
        })?;
        report.documents_scanned = versions.len();

        // Write official DILA `LIEN` and BOFiP `dc:relation` metadata edges in one transaction.
        let mut metadata_edges: Vec<RelationEdge> = Vec::new();
        for (corpus_s, source_id, _parent, _ver_pk, _pub_d, vf, vt, raw, art_sha_hex) in &versions {
            let Ok(art_digest) = Sha256Digest::parse_hex(art_sha_hex) else {
                continue;
            };
            if corpus_s == "legi"
                && let Some(links) = raw.get("links").and_then(serde_json::Value::as_array)
            {
                for link in links {
                    let Some(target) = link.get("doc_id").and_then(serde_json::Value::as_str)
                    else {
                        continue;
                    };
                    if target.trim().is_empty() {
                        continue;
                    }
                    let ltype = link
                        .get("link_type")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("CITATION");
                    let direction = link
                        .get("link_direction")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("source");
                    let (src, dst) = if direction == "cible" {
                        (target, source_id.as_str())
                    } else {
                        (source_id.as_str(), target)
                    };
                    let rkind = dila_link_to_kind(ltype);
                    let edge_id = deterministic_edge_id(src, dst, rkind, None, &art_digest);
                    metadata_edges.push(RelationEdge {
                        edge_id,
                        source_entity_id: src.to_owned(),
                        target_entity_id: dst.to_owned(),
                        relation_kind: rkind,
                        mention_id: None,
                        evidence_kind: EvidenceKind::SourceMetadata.as_str().to_owned(),
                        source_artifact_digest: art_digest,
                        resolver_version: "m3-metadata-v1".to_owned(),
                        reviewed_by: None,
                        reviewed_at: None,
                        valid_from: *vf,
                        valid_to: *vt,
                    });
                }
            } else if corpus_s == "bofip"
                && let Some(rels) = raw.get("relations").and_then(serde_json::Value::as_array)
            {
                for rel in rels {
                    let Some(target) = rel.get("id").and_then(serde_json::Value::as_str) else {
                        continue;
                    };
                    if target.trim().is_empty() {
                        continue;
                    }
                    let rtype = rel
                        .get("relation_type")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("references");
                    let (src, dst) = if rtype == "isReferencedBy" || rtype == "isRequiredBy" {
                        (target, source_id.as_str())
                    } else {
                        (source_id.as_str(), target)
                    };
                    let rkind = bofip_relation_to_kind(rtype);
                    let edge_id = deterministic_edge_id(src, dst, rkind, None, &art_digest);
                    metadata_edges.push(RelationEdge {
                        edge_id,
                        source_entity_id: src.to_owned(),
                        target_entity_id: dst.to_owned(),
                        relation_kind: rkind,
                        mention_id: None,
                        evidence_kind: EvidenceKind::SourceMetadata.as_str().to_owned(),
                        source_artifact_digest: art_digest,
                        resolver_version: "m3-metadata-v1".to_owned(),
                        reviewed_by: None,
                        reviewed_at: None,
                        valid_from: None,
                        valid_to: None,
                    });
                }
            }
        }
        report.metadata_edges_written = metadata_edges.len();
        self.put_relation_edges_batch(&metadata_edges)?;

        // 3. Extract & resolve prose mentions from every `text_unit`.
        let units = self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT u.unit_pk, d.corpus, d.source_id, d.parent_source_id,
                        u.display_text, v.publication_date, v.valid_from, v.valid_to, a.sha256
                 FROM text_unit u
                 JOIN legal_document d ON d.document_pk = u.document_pk
                 LEFT JOIN document_version v ON v.version_pk = u.version_pk
                 LEFT JOIN source_artifact a ON a.artifact_id = v.source_artifact_id
                 ORDER BY u.unit_pk",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    crate::parse_date_opt(row.get(5)?, "publication_date")?,
                    crate::parse_date_opt(row.get(6)?, "valid_from")?,
                    crate::parse_date_opt(row.get(7)?, "valid_to")?,
                    row.get::<_, Option<String>>(8)?,
                ));
            }
            Ok(out)
        })?;

        let mut mention_rows = Vec::new();
        let mut mention_edges: Vec<RelationEdge> = Vec::new();
        let mut review_items: Vec<ReviewItem> = Vec::new();
        let now_rfc3339 = Utc::now().to_rfc3339();
        for (unit_pk, corpus_s, source_id, parent_opt, display_text, pub_d, vf, vt, art_sha_opt) in
            units
        {
            let Ok(unit_uuid) = Uuid::parse_str(&unit_pk) else {
                continue;
            };
            let source_date = vf.or(pub_d);
            let parent_ids: Vec<String> = if corpus_s == "legi" {
                parent_opt.into_iter().filter(|p| !p.is_empty()).collect()
            } else {
                Vec::new()
            };
            let mentions = extract_mentions(
                &display_text,
                Some(UnitId(unit_uuid)),
                source_date,
                &parent_ids,
                false,
            );
            if mentions.is_empty() {
                continue;
            }
            let art_digest = art_sha_opt
                .as_deref()
                .and_then(|h| Sha256Digest::parse_hex(h).ok())
                .unwrap_or_else(|| Sha256Digest::of_bytes(source_id.as_bytes()));

            let resolutions = resolve_mentions(&mentions, &catalog, policy, None);
            for (mention, res) in mentions.into_iter().zip(resolutions.into_iter()) {
                report.mentions_extracted += 1;
                *report
                    .route_counts
                    .entry(res.route.as_str().to_owned())
                    .or_insert(0) += 1;
                match res.status {
                    ResolutionStatus::Resolved => report.mentions_resolved += 1,
                    ResolutionStatus::Ambiguous => report.mentions_ambiguous += 1,
                    ResolutionStatus::Unresolved => report.mentions_unresolved += 1,
                    ResolutionStatus::External => report.mentions_external += 1,
                    ResolutionStatus::Reviewed => {}
                }
                if res.accepted_as_edge {
                    let targets: Vec<&str> = if !res.expanded_targets.is_empty() {
                        res.expanded_targets.iter().map(String::as_str).collect()
                    } else {
                        res.target_source_id.iter().map(String::as_str).collect()
                    };
                    let rkind = frenchadmin_crossref::classify_relation_from_context(
                        &corpus_s,
                        &mention.context_window,
                        mention.in_vu_section,
                    );
                    for target in targets {
                        if target == source_id {
                            continue;
                        }
                        let edge_id = deterministic_edge_id(
                            &source_id,
                            target,
                            rkind,
                            Some(&mention.mention_id.to_string()),
                            &art_digest,
                        );
                        mention_edges.push(RelationEdge {
                            edge_id,
                            source_entity_id: source_id.clone(),
                            target_entity_id: target.to_owned(),
                            relation_kind: rkind,
                            mention_id: Some(mention.mention_id),
                            evidence_kind: EvidenceKind::ExtractedMention.as_str().to_owned(),
                            source_artifact_digest: art_digest,
                            resolver_version: mention.resolver_version.clone(),
                            reviewed_by: None,
                            reviewed_at: None,
                            valid_from: vf,
                            valid_to: vt,
                        });
                        report.mention_edges_written += 1;
                    }
                } else if res.status == ResolutionStatus::Ambiguous {
                    let item_id = format!("rev-{}", mention.mention_id);
                    let input_digest =
                        Sha256Digest::of_bytes(mention.context_window.as_bytes()).to_hex();
                    review_items.push(ReviewItem {
                        item_id,
                        item_kind: ReviewItemKind::TargetResolution,
                        mention_id: mention.mention_id,
                        state: ReviewItemState::Pending,
                        priority: 1.0,
                        input_digest,
                        created_at: now_rfc3339.clone(),
                        claimed_by: None,
                        claimed_at: None,
                    });
                    report.review_items_enqueued += 1;
                }
                mention_rows.push((mention, res));
            }
        }
        self.put_mentions_edges_reviews_batch(&mention_rows, &mention_edges, &review_items)?;

        Ok(report)
    }

    fn put_relation_edges_batch(&self, edges: &[RelationEdge]) -> Result<(), StoreError> {
        if edges.is_empty() {
            return Ok(());
        }
        self.with_tx(|tx| {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO relation_edge(
                    edge_id, source_entity_id, target_entity_id, relation_kind,
                    mention_id, evidence_kind, source_artifact_digest, resolver_version,
                    reviewed_by, reviewed_at, valid_from, valid_to
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            )?;
            for edge in edges {
                stmt.execute(rusqlite::params![
                    edge.edge_id,
                    edge.source_entity_id,
                    edge.target_entity_id,
                    edge.relation_kind.as_str(),
                    edge.mention_id.map(|m| m.to_string()),
                    edge.evidence_kind,
                    edge.source_artifact_digest.to_hex(),
                    edge.resolver_version,
                    edge.reviewed_by,
                    edge.reviewed_at,
                    edge.valid_from.map(|d| d.to_string()),
                    edge.valid_to.map(|d| d.to_string()),
                ])?;
            }
            Ok(())
        })
    }

    fn put_mentions_edges_reviews_batch(
        &self,
        mentions: &[(
            frenchadmin_crossref::Mention,
            frenchadmin_crossref::Resolution,
        )],
        edges: &[RelationEdge],
        reviews: &[ReviewItem],
    ) -> Result<(), StoreError> {
        if mentions.is_empty() && edges.is_empty() && reviews.is_empty() {
            return Ok(());
        }
        self.with_tx(|tx| {
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO reference_mention(
                        mention_id, source_unit_id, start_byte, end_byte, raw_surface,
                        normalized_surface, expression_json, parse_status, resolver_version,
                        resolution_status, target_document_id, target_version_id,
                        score, score_kind, decision_record_id, source_date
                    ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
                    ON CONFLICT(mention_id) DO UPDATE SET
                        resolution_status = excluded.resolution_status,
                        target_document_id = excluded.target_document_id,
                        target_version_id = excluded.target_version_id,
                        score = excluded.score,
                        score_kind = excluded.score_kind,
                        decision_record_id = excluded.decision_record_id",
                )?;
                for (mention, res) in mentions {
                    let Some(unit_id) = mention.source_unit_id else {
                        continue;
                    };
                    let expr_json = serde_json::to_string(&mention.expression)?;
                    let parse_status = match mention.parse_status {
                        frenchadmin_crossref::ParseStatus::Ok => "ok",
                        frenchadmin_crossref::ParseStatus::Partial => "partial",
                        frenchadmin_crossref::ParseStatus::Unparseable => "unparseable",
                    };
                    stmt.execute(rusqlite::params![
                        mention.mention_id.to_string(),
                        unit_id.to_string(),
                        mention.span.start as i64,
                        mention.span.end as i64,
                        mention.raw_surface,
                        mention.normalized_surface,
                        expr_json,
                        parse_status,
                        mention.resolver_version,
                        res.status.as_str(),
                        res.target_document_id.map(|id| id.to_string()),
                        res.target_version_id.map(|id| id.to_string()),
                        f64::from(res.confidence.value()),
                        res.confidence.kind().as_str(),
                        Option::<String>::None,
                        mention.source_date.map(|d| d.to_string()),
                    ])?;
                }
            }
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT OR IGNORE INTO relation_edge(
                        edge_id, source_entity_id, target_entity_id, relation_kind,
                        mention_id, evidence_kind, source_artifact_digest, resolver_version,
                        reviewed_by, reviewed_at, valid_from, valid_to
                    ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                )?;
                for edge in edges {
                    stmt.execute(rusqlite::params![
                        edge.edge_id,
                        edge.source_entity_id,
                        edge.target_entity_id,
                        edge.relation_kind.as_str(),
                        edge.mention_id.map(|m| m.to_string()),
                        edge.evidence_kind,
                        edge.source_artifact_digest.to_hex(),
                        edge.resolver_version,
                        edge.reviewed_by,
                        edge.reviewed_at,
                        edge.valid_from.map(|d| d.to_string()),
                        edge.valid_to.map(|d| d.to_string()),
                    ])?;
                }
            }
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT OR IGNORE INTO review_item(
                        item_id, item_kind, mention_id, state, priority,
                        input_digest, created_at, claimed_by, claimed_at
                    ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                )?;
                for item in reviews {
                    stmt.execute(rusqlite::params![
                        item.item_id,
                        item.item_kind.as_str(),
                        item.mention_id.to_string(),
                        item.state.as_str(),
                        item.priority,
                        item.input_digest,
                        item.created_at,
                        item.claimed_by,
                        item.claimed_at,
                    ])?;
                }
            }
            Ok(())
        })
    }
}

fn code_family_from_parent(parent_text_id: &str) -> CodeFamily {
    match parent_text_id {
        "LEGITEXT000006069577" => CodeFamily::Cgi,
        "LEGITEXT000006069574" => CodeFamily::CgiAnnexe1,
        "LEGITEXT000006069568" => CodeFamily::CgiAnnexe2,
        "LEGITEXT000006069576" => CodeFamily::CgiAnnexe3,
        "LEGITEXT000006069569" => CodeFamily::CgiAnnexe4,
        "LEGITEXT000006069583" => CodeFamily::Lpf,
        "LEGITEXT000044595989" => CodeFamily::Cibs,
        _ => CodeFamily::OtherCode,
    }
}

fn deterministic_edge_id(
    source: &str,
    target: &str,
    kind: RelationKind,
    mention_id: Option<&str>,
    artifact_digest: &Sha256Digest,
) -> String {
    let mut h = CanonicalHasher::new("frenchadmin.relation_edge/v1");
    h.field_str("src", source)
        .field_str("dst", target)
        .field_str("kind", kind.as_str())
        .field_opt_str("mention", mention_id)
        .field_str("artifact", &artifact_digest.to_hex());
    Uuid::from_slice(&h.finish().as_bytes()[..16])
        .expect("16 bytes")
        .to_string()
}
