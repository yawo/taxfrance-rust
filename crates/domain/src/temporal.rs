//! Explicit temporal semantics.
//!
//! The system keeps several clocks separate: legal validity, publication,
//! decision date, retrieval time and the user's facts period. This module
//! implements half-open legal-validity intervals `[valid_from, valid_to)` and
//! never chooses an implicit tie-break.

use std::fmt;
use std::str::FromStr;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::LegalVersion;

/// Whether an interval is proven bounded, open at one edge, or unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidityState {
    Bounded,
    OpenStart,
    OpenEnd,
    Unbounded,
    Unknown,
}

impl ValidityState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bounded => "bounded",
            Self::OpenStart => "open_start",
            Self::OpenEnd => "open_end",
            Self::Unbounded => "unbounded",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for ValidityState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ValidityState {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "bounded" => Ok(Self::Bounded),
            "open_start" => Ok(Self::OpenStart),
            "open_end" => Ok(Self::OpenEnd),
            "unbounded" => Ok(Self::Unbounded),
            "unknown" => Ok(Self::Unknown),
            other => Err(format!("unknown validity state {other:?}")),
        }
    }
}

/// A half-open calendar interval `[start, end_exclusive)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateRange {
    pub start: NaiveDate,
    pub end_exclusive: NaiveDate,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DateRangeError {
    #[error("date range end must be strictly after start")]
    Empty,
}

impl DateRange {
    pub fn new(start: NaiveDate, end_exclusive: NaiveDate) -> Result<Self, DateRangeError> {
        if end_exclusive <= start {
            return Err(DateRangeError::Empty);
        }
        Ok(Self {
            start,
            end_exclusive,
        })
    }

    pub fn contains(self, date: NaiveDate) -> bool {
        self.start <= date && date < self.end_exclusive
    }
}

/// Result of testing whether a version can apply on a date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applicability {
    Yes,
    No,
    Unknown,
}

/// Temporal selection result. `UnknownValidity` is not a gap.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TemporalSelection {
    One(LegalVersion),
    None,
    Ambiguous(Vec<LegalVersion>),
    UnknownValidity(Vec<LegalVersion>),
}

impl TemporalSelection {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::One(_) => "one",
            Self::None => "none",
            Self::Ambiguous(_) => "ambiguous",
            Self::UnknownValidity(_) => "unknown_validity",
        }
    }

    pub fn versions(&self) -> Vec<&LegalVersion> {
        match self {
            Self::One(version) => vec![version],
            Self::None => Vec::new(),
            Self::Ambiguous(versions) | Self::UnknownValidity(versions) => {
                versions.iter().collect()
            }
        }
    }
}

/// One segment of a period selection. Gaps are represented explicitly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemporalSegment {
    pub period: DateRange,
    pub selection: TemporalSelection,
}

/// Test a single version against a date using its declared validity state.
pub fn applicability(version: &LegalVersion, date: NaiveDate) -> Applicability {
    match version.validity_state {
        ValidityState::Bounded => match (version.valid_from, version.valid_to) {
            (Some(start), Some(end)) if end > start => {
                if start <= date && date < end {
                    Applicability::Yes
                } else {
                    Applicability::No
                }
            }
            _ => Applicability::Unknown,
        },
        ValidityState::OpenStart => match version.valid_to {
            Some(end) if version.valid_from.is_none() => {
                if date < end {
                    Applicability::Yes
                } else {
                    Applicability::No
                }
            }
            _ => Applicability::Unknown,
        },
        ValidityState::OpenEnd => match version.valid_from {
            Some(start) if version.valid_to.is_none() => {
                if start <= date {
                    Applicability::Yes
                } else {
                    Applicability::No
                }
            }
            _ => Applicability::Unknown,
        },
        ValidityState::Unbounded => {
            if version.valid_from.is_none() && version.valid_to.is_none() {
                Applicability::Yes
            } else {
                Applicability::Unknown
            }
        }
        ValidityState::Unknown => Applicability::Unknown,
    }
}

fn sort_versions(versions: &mut [LegalVersion]) {
    versions.sort_by_key(|version| (version.valid_from, version.valid_to, version.version_id.0));
}

/// Select the version that applies on `date`.
///
/// - exactly one definite match and no unknown candidate: `One`
/// - no definite match and no unknown candidate: `None`
/// - more than one definite match: `Ambiguous`
/// - any unknown candidate that could apply: `UnknownValidity`
pub fn select_as_of(versions: &[LegalVersion], date: NaiveDate) -> TemporalSelection {
    let mut definite = Vec::new();
    let mut unknown = Vec::new();

    for version in versions {
        match applicability(version, date) {
            Applicability::Yes => definite.push(version.clone()),
            Applicability::No => {}
            Applicability::Unknown => unknown.push(version.clone()),
        }
    }

    if !unknown.is_empty() {
        let mut candidates = definite;
        candidates.extend(unknown);
        sort_versions(&mut candidates);
        return TemporalSelection::UnknownValidity(candidates);
    }

    match definite.len() {
        0 => TemporalSelection::None,
        1 => TemporalSelection::One(definite.remove(0)),
        _ => {
            sort_versions(&mut definite);
            TemporalSelection::Ambiguous(definite)
        }
    }
}

/// Split a period at every version boundary and select a version for each part.
pub fn select_period(versions: &[LegalVersion], period: DateRange) -> Vec<TemporalSegment> {
    use std::collections::BTreeSet;

    let mut boundaries = BTreeSet::new();
    boundaries.insert(period.start);
    boundaries.insert(period.end_exclusive);

    for version in versions {
        for boundary in [version.valid_from, version.valid_to].into_iter().flatten() {
            if period.start < boundary && boundary < period.end_exclusive {
                boundaries.insert(boundary);
            }
        }
    }

    let boundaries: Vec<_> = boundaries.into_iter().collect();
    let mut segments = Vec::new();

    for pair in boundaries.windows(2) {
        let Some(segment_period) = DateRange::new(pair[0], pair[1]).ok() else {
            continue;
        };
        let selection = select_as_of(versions, segment_period.start);
        segments.push(TemporalSegment {
            period: segment_period,
            selection,
        });
    }

    segments
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{DocumentId, VersionId};
    use uuid::Uuid;

    fn date(value: &str) -> NaiveDate {
        NaiveDate::parse_from_str(value, "%Y-%m-%d").unwrap()
    }

    fn version(
        id: u128,
        state: ValidityState,
        from: Option<&str>,
        to: Option<&str>,
    ) -> LegalVersion {
        LegalVersion {
            version_id: VersionId(Uuid::from_u128(id)),
            document_id: DocumentId(Uuid::from_u128(1)),
            version_key: id.to_string(),
            valid_from: from.map(date),
            valid_to: to.map(date),
            validity_state: state,
            publication_date: None,
            status: "VIGUEUR".into(),
            source_artifact_id: crate::ids::ArtifactId("sha256:test".into()),
            content_digest: crate::digest::Sha256Digest::of_bytes(&id.to_le_bytes()),
            raw_metadata: serde_json::json!({}),
        }
    }

    #[test]
    fn bounded_is_half_open() {
        let v = version(
            1,
            ValidityState::Bounded,
            Some("2020-01-01"),
            Some("2021-01-01"),
        );
        assert_eq!(applicability(&v, date("2020-01-01")), Applicability::Yes);
        assert_eq!(applicability(&v, date("2020-12-31")), Applicability::Yes);
        assert_eq!(applicability(&v, date("2021-01-01")), Applicability::No);
        assert_eq!(applicability(&v, date("2019-12-31")), Applicability::No);
    }

    #[test]
    fn open_end_applies_forever_after_start() {
        let v = version(1, ValidityState::OpenEnd, Some("2020-01-01"), None);
        assert_eq!(applicability(&v, date("2020-01-01")), Applicability::Yes);
        assert_eq!(applicability(&v, date("2999-01-01")), Applicability::Yes);
        assert_eq!(applicability(&v, date("2019-12-31")), Applicability::No);
    }

    #[test]
    fn unknown_validity_is_not_a_gap() {
        let versions = vec![version(1, ValidityState::Unknown, None, None)];
        assert!(matches!(
            select_as_of(&versions, date("2024-01-01")),
            TemporalSelection::UnknownValidity(_)
        ));
    }

    #[test]
    fn unknown_candidate_overrides_a_definite_match() {
        let versions = vec![
            version(
                1,
                ValidityState::Bounded,
                Some("2020-01-01"),
                Some("2022-01-01"),
            ),
            version(2, ValidityState::Unknown, None, None),
        ];
        let selection = select_as_of(&versions, date("2021-06-01"));
        match selection {
            TemporalSelection::UnknownValidity(candidates) => assert_eq!(candidates.len(), 2),
            other => panic!("expected UnknownValidity, got {other:?}"),
        }
    }

    #[test]
    fn overlap_is_ambiguous() {
        let versions = vec![
            version(
                1,
                ValidityState::Bounded,
                Some("2020-01-01"),
                Some("2022-01-01"),
            ),
            version(
                2,
                ValidityState::Bounded,
                Some("2021-01-01"),
                Some("2023-01-01"),
            ),
        ];
        assert!(matches!(
            select_as_of(&versions, date("2021-06-01")),
            TemporalSelection::Ambiguous(_)
        ));
    }

    #[test]
    fn one_match_is_selected() {
        let versions = vec![
            version(
                1,
                ValidityState::Bounded,
                Some("2020-01-01"),
                Some("2021-01-01"),
            ),
            version(
                2,
                ValidityState::Bounded,
                Some("2021-01-01"),
                Some("2022-01-01"),
            ),
        ];
        let selected = select_as_of(&versions, date("2021-06-01"));
        assert_eq!(selected.kind(), "one");
    }

    #[test]
    fn period_splits_at_boundaries_and_reports_gaps() {
        let versions = vec![
            version(
                1,
                ValidityState::Bounded,
                Some("2020-01-01"),
                Some("2021-01-01"),
            ),
            version(
                2,
                ValidityState::Bounded,
                Some("2022-01-01"),
                Some("2023-01-01"),
            ),
        ];
        let period = DateRange::new(date("2020-06-01"), date("2022-06-01")).unwrap();
        let segments = select_period(&versions, period);
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].selection.kind(), "one");
        assert_eq!(segments[1].selection.kind(), "none");
        assert_eq!(segments[2].selection.kind(), "one");
        assert_eq!(segments[2].period.start, date("2022-01-01"));
    }
}
