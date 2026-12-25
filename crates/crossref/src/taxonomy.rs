//! Relation taxonomy mapping for official DILA/BOFiP metadata and
//! conservative context-based classification of inferred mentions.

use serde::{Deserialize, Serialize};

use crate::model::RelationKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    /// Official metadata edge emitted by DILA or BOFiP (`LIEN`, `dc:relation`).
    SourceMetadata,
    /// Inferred mention extracted from prose.
    ExtractedMention,
    /// Human-reviewed projection from append-only `review_event`.
    HumanReviewed,
}

impl EvidenceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SourceMetadata => "source_metadata",
            Self::ExtractedMention => "extracted_mention",
            Self::HumanReviewed => "human_reviewed",
        }
    }
}

/// Map a DILA LEGI `LIEN/@typelien` attribute to the canonical relation taxonomy.
/// Unknown link types preserve `REFERS_TO` rather than fabricating semantics.
pub fn dila_link_to_kind(link_type: &str) -> RelationKind {
    match link_type.trim().to_ascii_uppercase().as_str() {
        "MODIFIE" | "MODIFICATION" | "CREE" | "CREATION" => RelationKind::Modifies,
        "ABROGE" | "ABROGATION" | "PERIME" => RelationKind::Repeals,
        "CODIFIE" | "CODIFICATION" => RelationKind::Codifies,
        "CONCORDE" | "CONCORDANCE" => RelationKind::ConcordsWith,
        "ANNULE" | "ANNULATION" => RelationKind::Annuls,
        "CITATION" | "CITE" | "TXT_ASSOCIE" => RelationKind::Cites,
        _ => RelationKind::RefersTo,
    }
}

/// Map a BOFiP Dublin Core relation type (`references`, `isReferencedBy`,
/// `requires`, `isRequiredBy`) to the canonical relation taxonomy.
pub fn bofip_relation_to_kind(relation_type: &str) -> RelationKind {
    match relation_type.trim() {
        "requires" | "isRequiredBy" => RelationKind::Requires,
        "references" | "isReferencedBy" => RelationKind::RefersTo,
        _ => RelationKind::RefersTo,
    }
}

/// Conservatively classify an inferred mention's relation kind from its corpus
/// and immediate context window. Per `04-specs/cross-reference.md`:
/// a bare citation proves `CITES`, never `INTERPRETS` or `ANNULS`.
pub fn classify_relation_from_context(
    source_corpus: &str,
    context: &str,
    in_vu_section: bool,
) -> RelationKind {
    let lower = context.to_ascii_lowercase();
    if source_corpus == "jade" {
        if lower.contains("annule ") || lower.contains("annulation de") {
            return RelationKind::Annuls;
        }
        if lower.contains("confirme ") {
            return RelationKind::Confirms;
        }
        if lower.contains("infirme ") || lower.contains("renverse ") {
            return RelationKind::Reverses;
        }
        if in_vu_section {
            return RelationKind::Applies;
        }
        return RelationKind::Cites;
    }
    if source_corpus == "bofip" {
        if lower.contains("commente ") || lower.contains("commentaire de") {
            return RelationKind::Comments;
        }
        return RelationKind::Cites;
    }
    if lower.contains("modifie ") || lower.contains("modifié ") {
        return RelationKind::Modifies;
    }
    if lower.contains("abroge ") || lower.contains("abrogé ") {
        return RelationKind::Repeals;
    }
    if lower.contains("codifie ") || lower.contains("codifié ") {
        return RelationKind::Codifies;
    }
    RelationKind::Cites
}
