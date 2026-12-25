//! Parity report construction and diff classification.
//!
//! The schema follows `04-specs/parity-evaluation.md`: ten report categories,
//! a normalized list of classified differences, input provenance metadata and
//! an explicit CI/promotion gate.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ParityError;
use crate::capture::{Capture, CapturePrivacy, fixture_digests};
use crate::manifest::{ExpectedChange, ExpectedChangeRegister, ManifestMember, ParityManifest};

pub const REPORT_SCHEMA_VERSION: u32 = 1;

pub const CATEGORY_IDS: [&str; 10] = [
    "artifact_and_source_ids",
    "canonical_document_fields",
    "version_and_hierarchy",
    "chunks",
    "mentions",
    "embeddings",
    "retrieval_ranking",
    "graph_paths",
    "answers",
    "runtime",
];

const CATEGORY_TITLES: [&str; 10] = [
    "Artifact and source ID sets",
    "Canonical document fields",
    "Version/date and hierarchy",
    "Chunks and text",
    "Mentions and references",
    "Embeddings",
    "Retrieval ranking",
    "Graph paths",
    "Answers and citations",
    "Runtime and resource usage",
];

const MISSING_CATEGORY_NOTES: [&str; 10] = [
    "",
    "",
    "",
    "",
    "capture schema v1 has no mention/reference annotations",
    "capture schema v1 stubs Python embeddings and Rust has no embedding generation; embeddings parity stays disabled",
    "capture schema v1 has no query/qrels retrieval run",
    "capture schema v1 has no graph-path evaluation set",
    "capture schema v1 has no answer or citation annotations; remote synthesis is excluded",
    "capture schema v1 has no per-stage timing/RSS capture",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffClass {
    Exact,
    ExpectedChange,
    Regression,
    Uncomparable,
    MissingInput,
}

impl DiffClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::ExpectedChange => "expected_change",
            Self::Regression => "regression",
            Self::Uncomparable => "uncomparable",
            Self::MissingInput => "missing_input",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpectedChangeRef {
    pub id: String,
    pub issue: String,
    pub link: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_by: Option<String>,
    pub signed: bool,
}

impl From<&ExpectedChange> for ExpectedChangeRef {
    fn from(change: &ExpectedChange) -> Self {
        Self {
            id: change.id.clone(),
            issue: change.issue.clone(),
            link: change.link.clone(),
            version: change.version.clone(),
            reviewed_by: change.reviewed_by.clone(),
            signed: change.is_signed(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Classification {
    pub class: DiffClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_change: Option<ExpectedChangeRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Classification {
    fn exact() -> Self {
        Self {
            class: DiffClass::Exact,
            expected_change: None,
            reason: None,
        }
    }

    fn expected(change: &ExpectedChange) -> Self {
        Self {
            class: DiffClass::ExpectedChange,
            expected_change: Some(ExpectedChangeRef::from(change)),
            reason: Some(change.summary.clone()),
        }
    }

    fn missing_input(reason: impl Into<String>) -> Self {
        Self {
            class: DiffClass::MissingInput,
            expected_change: None,
            reason: Some(reason.into()),
        }
    }

    fn regression(reason: impl Into<String>) -> Self {
        Self {
            class: DiffClass::Regression,
            expected_change: None,
            reason: Some(reason.into()),
        }
    }

    fn uncomparable(reason: impl Into<String>) -> Self {
        Self {
            class: DiffClass::Uncomparable,
            expected_change: None,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParityDiff {
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corpus: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    pub field: String,
    pub python: Value,
    pub rust: Value,
    pub class: DiffClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_change: Option<ExpectedChangeRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CategoryStatus {
    Compared,
    MissingInput,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CategoryReport {
    pub number: u8,
    pub id: String,
    pub title: String,
    pub status: CategoryStatus,
    pub documents_compared: usize,
    pub exact_checks: usize,
    #[serde(default)]
    pub diff_counts: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompatibilityIssue {
    pub code: String,
    pub message: String,
    pub field: String,
    pub python: Value,
    pub rust: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompatibilityReport {
    pub compatible: bool,
    #[serde(default)]
    pub issues: Vec<CompatibilityIssue>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptureSummary {
    pub capture_version: u32,
    pub pipeline: String,
    pub pipeline_version: String,
    pub embedding_model: Option<String>,
    pub embedding_space: String,
    pub tokenizer: String,
    pub tokenizer_revision: String,
    pub chunker_version: String,
    pub chunk_size: usize,
    pub chunk_overlap: usize,
    pub min_fill_ratio: f64,
    pub length_function: String,
    pub source_snapshot: String,
    pub selected_files_produced_by_smart_process_tax: bool,
    pub stubbed_dependencies: Vec<String>,
    pub fixture_digests: BTreeMap<String, String>,
    pub privacy: CapturePrivacy,
    pub document_count: usize,
}

impl From<&Capture> for CaptureSummary {
    fn from(capture: &Capture) -> Self {
        Self {
            capture_version: capture.capture_version,
            pipeline: capture.pipeline.clone(),
            pipeline_version: capture.pipeline_version.clone(),
            embedding_model: capture.embedding_model.clone(),
            embedding_space: capture.embedding_space.clone(),
            tokenizer: capture.tokenizer.clone(),
            tokenizer_revision: capture.tokenizer_revision.clone(),
            chunker_version: capture.chunker_version.clone(),
            chunk_size: capture.chunk_size,
            chunk_overlap: capture.chunk_overlap,
            min_fill_ratio: capture.min_fill_ratio,
            length_function: capture.length_function.clone(),
            source_snapshot: capture.source_snapshot.clone(),
            selected_files_produced_by_smart_process_tax: capture
                .selected_files_produced_by_smart_process_tax,
            stubbed_dependencies: capture.stubbed_dependencies.clone(),
            fixture_digests: capture.fixture_digests.clone(),
            privacy: capture.privacy.clone(),
            document_count: capture.documents.len(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReportInputs {
    pub python: CaptureSummary,
    pub rust: CaptureSummary,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestSummary {
    pub path: String,
    pub member_count: usize,
    pub source_snapshot: String,
    pub chunk_size: usize,
    pub chunk_overlap: usize,
    pub min_fill_ratio: String,
    pub length_function: String,
    pub expected_changes_register: Option<String>,
    pub expected_changes_register_version: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSummary {
    /// Every compared check, equal or different.
    pub checks_total: usize,
    /// Checks whose values matched exactly (`class = exact`).
    pub exact: usize,
    /// Number of reported difference entries (all non-exact classes).
    pub diff_entries: usize,
    pub expected_change: usize,
    pub regression: usize,
    pub uncomparable: usize,
    pub missing_input: usize,
    /// Must remain zero; any nonzero value fails CI.
    pub unclassified: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpectedChangeSummary {
    pub register_version: u32,
    pub registered: usize,
    #[serde(default)]
    pub matched: BTreeMap<String, usize>,
    #[serde(default)]
    pub unsigned_matched: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateStatus {
    /// Automated CI gate: no regression, no unclassified diff, compatible inputs.
    pub passed: bool,
    /// Promotion also requires reviewer signatures on every matched expected change.
    pub promotion_ready: bool,
    #[serde(default)]
    pub failures: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub unsigned_expected_changes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParityReport {
    pub report_version: u32,
    pub manifest: ManifestSummary,
    pub inputs: ReportInputs,
    pub compatibility: CompatibilityReport,
    pub categories: Vec<CategoryReport>,
    pub diffs: Vec<ParityDiff>,
    pub summary: DiffSummary,
    pub expected_changes: ExpectedChangeSummary,
    pub gate: GateStatus,
}

/// Classify one observed difference using the five normative classes.
pub fn classify_diff(
    category: &str,
    corpus: Option<&str>,
    source_path: Option<&str>,
    field: &str,
    python: &Value,
    rust: &Value,
    register: &ExpectedChangeRegister,
) -> Classification {
    if python == rust {
        return Classification::exact();
    }
    if let Some(change) = register.find_match(
        category,
        corpus.unwrap_or(""),
        source_path.unwrap_or(""),
        field,
        python,
        rust,
    ) {
        return Classification::expected(change);
    }
    if python.is_null() || rust.is_null() {
        let missing = if python.is_null() { "python" } else { "rust" };
        return Classification::missing_input(format!(
            "{missing} capture has no value for {category}/{field}"
        ));
    }
    Classification::regression(format!(
        "unclassified value difference at {category}/{field}"
    ))
}

struct CategoryAccumulator {
    number: u8,
    id: &'static str,
    title: &'static str,
    status: CategoryStatus,
    documents_compared: usize,
    exact_checks: usize,
    diff_counts: BTreeMap<String, usize>,
    notes: Vec<String>,
}

struct DiffKey<'a> {
    category: &'a str,
    corpus: Option<&'a str>,
    source_path: Option<&'a str>,
    field: &'a str,
}

impl<'a> DiffKey<'a> {
    fn new(
        category: &'a str,
        corpus: Option<&'a str>,
        source_path: Option<&'a str>,
        field: &'a str,
    ) -> Self {
        Self {
            category,
            corpus,
            source_path,
            field,
        }
    }
}

struct ReportBuilder<'a> {
    manifest: &'a ParityManifest,
    register: &'a ExpectedChangeRegister,
    categories: Vec<CategoryAccumulator>,
    diffs: Vec<ParityDiff>,
    summary: DiffSummary,
    matched_changes: BTreeMap<String, usize>,
    compatibility: Vec<CompatibilityIssue>,
    selected_files_note: bool,
}

impl<'a> ReportBuilder<'a> {
    fn new(manifest: &'a ParityManifest, register: &'a ExpectedChangeRegister) -> Self {
        let mut categories = Vec::with_capacity(CATEGORY_IDS.len());
        for (index, id) in CATEGORY_IDS.iter().enumerate() {
            let number = index as u8 + 1;
            let status = if number <= 4 {
                CategoryStatus::Compared
            } else {
                CategoryStatus::MissingInput
            };
            let mut notes = Vec::new();
            if !MISSING_CATEGORY_NOTES[index].is_empty() {
                notes.push(MISSING_CATEGORY_NOTES[index].to_owned());
            }
            categories.push(CategoryAccumulator {
                number,
                id,
                title: CATEGORY_TITLES[index],
                status,
                documents_compared: 0,
                exact_checks: 0,
                diff_counts: BTreeMap::new(),
                notes,
            });
        }
        Self {
            manifest,
            register,
            categories,
            diffs: Vec::new(),
            summary: DiffSummary {
                checks_total: 0,
                exact: 0,
                diff_entries: 0,
                expected_change: 0,
                regression: 0,
                uncomparable: 0,
                missing_input: 0,
                unclassified: 0,
            },
            matched_changes: BTreeMap::new(),
            compatibility: Vec::new(),
            selected_files_note: false,
        }
    }

    fn category_index(&mut self, id: &str) -> usize {
        self.categories
            .iter()
            .position(|category| category.id == id)
            .unwrap_or_else(|| panic!("unknown report category {id:?}"))
    }

    fn note(&mut self, category: &str, note: impl Into<String>) {
        let index = self.category_index(category);
        let note = note.into();
        if !self.categories[index].notes.contains(&note) {
            self.categories[index].notes.push(note);
        }
    }

    fn increment_class(&mut self, class: DiffClass) {
        match class {
            DiffClass::Exact => self.summary.exact += 1,
            DiffClass::ExpectedChange => self.summary.expected_change += 1,
            DiffClass::Regression => self.summary.regression += 1,
            DiffClass::Uncomparable => self.summary.uncomparable += 1,
            DiffClass::MissingInput => self.summary.missing_input += 1,
        }
        self.summary.checks_total += 1;
    }

    fn record_classification(
        &mut self,
        key: DiffKey<'_>,
        python: Value,
        rust: Value,
        classification: Classification,
    ) {
        let index = self.category_index(key.category);
        self.increment_class(classification.class);
        if classification.class == DiffClass::Exact {
            self.categories[index].exact_checks += 1;
            return;
        }
        self.categories[index]
            .diff_counts
            .entry(classification.class.as_str().to_owned())
            .and_modify(|count| *count += 1)
            .or_insert(1);
        if let Some(reference) = &classification.expected_change {
            self.matched_changes
                .entry(reference.id.clone())
                .and_modify(|count| *count += 1)
                .or_insert(1);
        }
        self.summary.diff_entries += 1;
        self.diffs.push(ParityDiff {
            category: key.category.to_owned(),
            corpus: key.corpus.map(str::to_owned),
            source_path: key.source_path.map(str::to_owned),
            field: key.field.to_owned(),
            python,
            rust,
            class: classification.class,
            expected_change: classification.expected_change,
            reason: classification.reason,
        });
    }

    fn compare(
        &mut self,
        category: &str,
        corpus: Option<&str>,
        source_path: Option<&str>,
        field: &str,
        python: Value,
        rust: Value,
    ) {
        let classification = classify_diff(
            category,
            corpus,
            source_path,
            field,
            &python,
            &rust,
            self.register,
        );
        self.record_classification(
            DiffKey::new(category, corpus, source_path, field),
            python,
            rust,
            classification,
        );
    }

    fn record_manual_diff(
        &mut self,
        key: DiffKey<'_>,
        python: Value,
        rust: Value,
        classification: Classification,
    ) {
        self.record_classification(key, python, rust, classification);
    }

    fn record_document_count(&mut self, count: usize) {
        for category in self.categories.iter_mut().take(4) {
            category.documents_compared += count;
        }
    }

    fn push_issue(
        &mut self,
        code: &str,
        field: &str,
        python: Value,
        rust: Value,
        message: impl Into<String>,
    ) {
        let message = message.into();
        self.compatibility.push(CompatibilityIssue {
            code: code.to_owned(),
            message: message.clone(),
            field: field.to_owned(),
            python: python.clone(),
            rust: rust.clone(),
        });
        self.record_manual_diff(
            DiffKey::new("artifact_and_source_ids", None, None, field),
            python,
            rust,
            Classification::uncomparable(message),
        );
    }

    fn check_inputs(
        &mut self,
        manifest_path: &Path,
        python: &Capture,
        rust: &Capture,
    ) -> Result<(), ParityError> {
        let parity = &self.manifest.parity;
        self.selected_files_note = python.selected_files_produced_by_smart_process_tax
            || rust.selected_files_produced_by_smart_process_tax;

        self.check_setting(
            "chunk_size",
            &json!(parity.chunk_size),
            &json!(python.chunk_size),
            &json!(rust.chunk_size),
        );
        self.check_setting(
            "chunk_overlap",
            &json!(parity.chunk_overlap),
            &json!(python.chunk_overlap),
            &json!(rust.chunk_overlap),
        );
        self.check_setting(
            "length_function",
            &json!(parity.length_function),
            &json!(python.length_function),
            &json!(rust.length_function),
        );
        let manifest_fill = json!(parity.min_fill_ratio);
        if (python.min_fill_ratio - parity.min_fill_ratio).abs() > 1e-12 {
            self.push_issue(
                "manifest_input_mismatch",
                "inputs.python.min_fill_ratio",
                json!(python.min_fill_ratio),
                manifest_fill.clone(),
                format!(
                    "python capture min_fill_ratio {} does not match manifest {}",
                    python.min_fill_ratio, parity.min_fill_ratio
                ),
            );
        }
        if (rust.min_fill_ratio - parity.min_fill_ratio).abs() > 1e-12 {
            self.push_issue(
                "manifest_input_mismatch",
                "inputs.rust.min_fill_ratio",
                manifest_fill.clone(),
                json!(rust.min_fill_ratio),
                format!(
                    "rust capture min_fill_ratio {} does not match manifest {}",
                    rust.min_fill_ratio, parity.min_fill_ratio
                ),
            );
        }
        if (python.min_fill_ratio - rust.min_fill_ratio).abs() > 1e-12 {
            self.push_issue(
                "capture_input_mismatch",
                "inputs.python_rust.min_fill_ratio",
                json!(python.min_fill_ratio),
                json!(rust.min_fill_ratio),
                format!(
                    "captures disagree on min_fill_ratio ({} vs {})",
                    python.min_fill_ratio, rust.min_fill_ratio
                ),
            );
        }
        self.check_string_setting(
            "source_snapshot",
            &parity.source_snapshot,
            &python.source_snapshot,
            &rust.source_snapshot,
        );

        let expected_digests = fixture_digests(manifest_path, self.manifest)?;
        self.check_fixture_digests("python", &expected_digests, &python.fixture_digests);
        self.check_fixture_digests("rust", &expected_digests, &rust.fixture_digests);
        Ok(())
    }

    fn check_setting(&mut self, field: &str, manifest: &Value, python: &Value, rust: &Value) {
        if python != manifest {
            self.push_issue(
                "manifest_input_mismatch",
                &format!("inputs.python.{field}"),
                python.clone(),
                manifest.clone(),
                format!("python capture {field} {python} does not match manifest {manifest}"),
            );
        }
        if rust != manifest {
            self.push_issue(
                "manifest_input_mismatch",
                &format!("inputs.rust.{field}"),
                manifest.clone(),
                rust.clone(),
                format!("rust capture {field} {rust} does not match manifest {manifest}"),
            );
        }
        if python != rust {
            self.push_issue(
                "capture_input_mismatch",
                &format!("inputs.python_rust.{field}"),
                python.clone(),
                rust.clone(),
                format!("captures disagree on {field} ({python} vs {rust})"),
            );
        }
    }

    fn check_string_setting(&mut self, field: &str, expected: &str, python: &str, rust: &str) {
        if python != expected {
            self.push_issue(
                "manifest_input_mismatch",
                &format!("inputs.python.{field}"),
                json!(python),
                json!(expected),
                format!("python capture {field} {python:?} does not match manifest {expected:?}"),
            );
        }
        if rust != expected {
            self.push_issue(
                "manifest_input_mismatch",
                &format!("inputs.rust.{field}"),
                json!(expected),
                json!(rust),
                format!("rust capture {field} {rust:?} does not match manifest {expected:?}"),
            );
        }
        if python != rust {
            self.push_issue(
                "capture_input_mismatch",
                &format!("inputs.python_rust.{field}"),
                json!(python),
                json!(rust),
                format!("captures disagree on {field} ({python:?} vs {rust:?})"),
            );
        }
    }

    fn check_fixture_digests(
        &mut self,
        side: &str,
        expected: &BTreeMap<String, String>,
        observed: &BTreeMap<String, String>,
    ) {
        let keys: BTreeSet<&String> = expected.keys().chain(observed.keys()).collect();
        for key in keys {
            let want = expected.get(key);
            let got = observed.get(key);
            if want != got {
                let (python_value, rust_value) = if side == "python" {
                    (json!(got), json!(want))
                } else {
                    (json!(want), json!(got))
                };
                self.push_issue(
                    "fixture_digest_mismatch",
                    &format!("inputs.{side}.fixture_digests.{key}"),
                    python_value,
                    rust_value,
                    format!(
                        "{side} capture fixture digest for {key:?} does not match the pinned fixture ({got:?} vs {want:?})"
                    ),
                );
            }
        }
    }

    fn compare_documents(&mut self, python: &Capture, rust: &Capture) {
        let mut python_by_path: HashMap<&str, Vec<&crate::capture::CapturedDocument>> =
            HashMap::new();
        for document in &python.documents {
            python_by_path
                .entry(document.source_path.as_str())
                .or_default()
                .push(document);
        }
        let mut rust_by_path: HashMap<&str, Vec<&crate::capture::CapturedDocument>> =
            HashMap::new();
        for document in &rust.documents {
            rust_by_path
                .entry(document.source_path.as_str())
                .or_default()
                .push(document);
        }

        let manifest_paths: HashSet<&str> = self
            .manifest
            .member
            .iter()
            .map(|member| member.source_path.as_str())
            .collect();

        let mut covered = HashSet::new();
        for member in &self.manifest.member {
            covered.insert(member.source_path.as_str());
            self.record_document_count(1);
            let py_list = python_by_path.get(member.source_path.as_str());
            let rs_list = rust_by_path.get(member.source_path.as_str());
            if let Some(list) = py_list
                && list.len() > 1
            {
                self.duplicate_document_diff("python", member, list.len());
            }
            if let Some(list) = rs_list
                && list.len() > 1
            {
                self.duplicate_document_diff("rust", member, list.len());
            }
            let py_doc = py_list.and_then(|list| list.first().copied());
            let rs_doc = rs_list.and_then(|list| list.first().copied());
            match (py_doc, rs_doc) {
                (Some(py_doc), Some(rs_doc)) => {
                    self.compare_document(member, py_doc, rs_doc);
                }
                (Some(py_doc), None) => {
                    let py = json!({"source_id": py_doc.source_id});
                    let rs = json!(null);
                    let classification = self
                        .register
                        .find_match(
                            "artifact_and_source_ids",
                            &member.corpus,
                            &member.source_path,
                            "documents.presence",
                            &py,
                            &rs,
                        )
                        .map(Classification::expected)
                        .unwrap_or_else(|| {
                            Classification::regression(format!(
                                "rust capture is missing document for manifest member {}",
                                member.source_path
                            ))
                        });
                    self.record_manual_diff(
                        DiffKey::new(
                            "artifact_and_source_ids",
                            Some(&member.corpus),
                            Some(&member.source_path),
                            "documents.presence",
                        ),
                        py,
                        rs,
                        classification,
                    );
                }
                (None, Some(rs_doc)) => {
                    let py = json!(null);
                    let rs = json!({"source_id": rs_doc.source_id});
                    let classification = self
                        .register
                        .find_match(
                            "artifact_and_source_ids",
                            &member.corpus,
                            &member.source_path,
                            "documents.presence",
                            &py,
                            &rs,
                        )
                        .map(Classification::expected)
                        .unwrap_or_else(|| {
                            Classification::regression(format!(
                                "python capture is missing document for manifest member {}",
                                member.source_path
                            ))
                        });
                    self.record_manual_diff(
                        DiffKey::new(
                            "artifact_and_source_ids",
                            Some(&member.corpus),
                            Some(&member.source_path),
                            "documents.presence",
                        ),
                        py,
                        rs,
                        classification,
                    );
                }
                (None, None) => {
                    self.record_manual_diff(
                        DiffKey::new(
                            "artifact_and_source_ids",
                            Some(&member.corpus),
                            Some(&member.source_path),
                            "documents.presence",
                        ),
                        json!(null),
                        json!(null),
                        Classification::missing_input(format!(
                            "neither capture produced a document for manifest member {}",
                            member.source_path
                        )),
                    );
                }
            }
        }

        let extra_paths: BTreeSet<&str> = python_by_path
            .keys()
            .chain(rust_by_path.keys())
            .copied()
            .filter(|path| !manifest_paths.contains(path))
            .collect();
        for path in extra_paths {
            let py_extra = python_by_path.contains_key(path);
            let rs_extra = rust_by_path.contains_key(path);
            let corpus = python_by_path
                .get(path)
                .and_then(|list| list.first())
                .map(|doc| doc.corpus.clone())
                .or_else(|| {
                    rust_by_path
                        .get(path)
                        .and_then(|list| list.first())
                        .map(|doc| doc.corpus.clone())
                });
            let field = format!("documents.{path}.extra");
            if py_extra && rs_extra {
                // Already covered if the manifest omitted it; report as extra
                // on both sides with no expected-change escape by default.
                let classification = classify_diff(
                    "artifact_and_source_ids",
                    corpus.as_deref(),
                    Some(path),
                    &field,
                    &json!(true),
                    &json!(true),
                    self.register,
                );
                if classification.class == DiffClass::Exact {
                    self.record_manual_diff(
                        DiffKey::new(
                            "artifact_and_source_ids",
                            corpus.as_deref(),
                            Some(path),
                            &field,
                        ),
                        json!(true),
                        json!(true),
                        Classification::uncomparable(format!(
                            "both captures contain document {path:?}, which is absent from the manifest"
                        )),
                    );
                } else {
                    self.record_classification(
                        DiffKey::new(
                            "artifact_and_source_ids",
                            corpus.as_deref(),
                            Some(path),
                            &field,
                        ),
                        json!(true),
                        json!(true),
                        classification,
                    );
                }
            } else {
                self.compare(
                    "artifact_and_source_ids",
                    corpus.as_deref(),
                    Some(path),
                    &field,
                    json!(py_extra),
                    json!(rs_extra),
                );
            }
        }
    }

    fn duplicate_document_diff(&mut self, side: &str, member: &ManifestMember, count: usize) {
        let (python, rust) = if side == "python" {
            (json!(count), json!(1))
        } else {
            (json!(1), json!(count))
        };
        self.record_manual_diff(
            DiffKey::new(
                "artifact_and_source_ids",
                Some(&member.corpus),
                Some(&member.source_path),
                &format!("documents.duplicates.{side}"),
            ),
            python,
            rust,
            Classification::uncomparable(format!(
                "{side} capture contains {count} documents for {}; using the first",
                member.source_path
            )),
        );
    }

    fn compare_document(
        &mut self,
        member: &ManifestMember,
        python: &crate::capture::CapturedDocument,
        rust: &crate::capture::CapturedDocument,
    ) {
        let corpus = member.corpus.as_str();
        let source_path = member.source_path.as_str();

        // 1. Artifact and source identities.
        self.compare(
            "artifact_and_source_ids",
            Some(corpus),
            Some(source_path),
            "corpus",
            json!(python.corpus),
            json!(rust.corpus),
        );
        self.compare(
            "artifact_and_source_ids",
            Some(corpus),
            Some(source_path),
            "source_id",
            json!(python.source_id),
            json!(rust.source_id),
        );
        self.compare(
            "artifact_and_source_ids",
            Some(corpus),
            Some(source_path),
            "artifact.sha256",
            json!(python.artifact.as_ref().and_then(|a| a.sha256.clone())),
            json!(rust.artifact.as_ref().and_then(|a| a.sha256.clone())),
        );
        self.compare(
            "artifact_and_source_ids",
            Some(corpus),
            Some(source_path),
            "artifact.byte_length",
            json!(python.artifact.as_ref().and_then(|a| a.byte_length)),
            json!(rust.artifact.as_ref().and_then(|a| a.byte_length)),
        );
        self.compare(
            "artifact_and_source_ids",
            Some(corpus),
            Some(source_path),
            "artifact.artifact_id",
            json!(python.artifact.as_ref().and_then(|a| a.artifact_id.clone())),
            json!(rust.artifact.as_ref().and_then(|a| a.artifact_id.clone())),
        );
        self.compare(
            "artifact_and_source_ids",
            Some(corpus),
            Some(source_path),
            "artifact.retention",
            json!(python.artifact.as_ref().map(|a| a.retention.clone())),
            json!(rust.artifact.as_ref().map(|a| a.retention.clone())),
        );

        // 2. Canonical document fields, field-by-field.
        let mut field_keys: BTreeSet<&str> = BTreeSet::new();
        field_keys.extend(python.fields.keys().map(String::as_str));
        field_keys.extend(rust.fields.keys().map(String::as_str));
        for key in field_keys {
            let py = python.fields.get(key).cloned().unwrap_or(Value::Null);
            let rs = rust.fields.get(key).cloned().unwrap_or(Value::Null);
            self.compare(
                "canonical_document_fields",
                Some(corpus),
                Some(source_path),
                &format!("fields.{key}"),
                py,
                rs,
            );
        }

        // 3. Version/date metadata and text-unit hierarchy.
        self.compare_version(corpus, source_path, python, rust);
        self.compare_hierarchy(corpus, source_path, python, rust);

        // 4. Chunk identities, text, boundaries and token counts.
        self.compare_chunks(corpus, source_path, python, rust);
    }

    fn compare_version(
        &mut self,
        corpus: &str,
        source_path: &str,
        python: &crate::capture::CapturedDocument,
        rust: &crate::capture::CapturedDocument,
    ) {
        let mut keys: BTreeSet<&str> = BTreeSet::new();
        keys.extend(python.version.keys().map(String::as_str));
        keys.extend(rust.version.keys().map(String::as_str));
        for key in keys {
            let py = python.version.get(key).cloned().unwrap_or(Value::Null);
            let rs = rust.version.get(key).cloned().unwrap_or(Value::Null);
            self.compare(
                "version_and_hierarchy",
                Some(corpus),
                Some(source_path),
                &format!("version.{key}"),
                py,
                rs,
            );
        }
        let python_only: Vec<&str> = python
            .version
            .keys()
            .filter(|key| !rust.version.contains_key(*key))
            .map(String::as_str)
            .collect();
        let rust_only: Vec<&str> = rust
            .version
            .keys()
            .filter(|key| !python.version.contains_key(*key))
            .map(String::as_str)
            .collect();
        if !rust_only.is_empty() {
            self.note(
                "version_and_hierarchy",
                format!(
                    "Rust-only version metadata is reported as missing_input when non-null (Python baseline has no {}): {}",
                    rust_only.join(", "),
                    rust_only.join(", ")
                ),
            );
        }
        if !python_only.is_empty() {
            self.note(
                "version_and_hierarchy",
                format!(
                    "Python-only version keys (not provided by Rust): {}",
                    python_only.join(", ")
                ),
            );
        }
    }

    fn compare_hierarchy(
        &mut self,
        corpus: &str,
        source_path: &str,
        python: &crate::capture::CapturedDocument,
        rust: &crate::capture::CapturedDocument,
    ) {
        self.compare(
            "version_and_hierarchy",
            Some(corpus),
            Some(source_path),
            "hierarchy.unit_count",
            json!(python.units.len()),
            json!(rust.units.len()),
        );
        let py_kinds: Vec<Value> = python
            .units
            .iter()
            .map(|unit| json!(unit.unit_kind))
            .collect();
        let rs_kinds: Vec<Value> = rust
            .units
            .iter()
            .map(|unit| json!(unit.unit_kind))
            .collect();
        self.compare(
            "version_and_hierarchy",
            Some(corpus),
            Some(source_path),
            "hierarchy.unit_kinds",
            Value::Array(py_kinds),
            Value::Array(rs_kinds),
        );
        let py_text = python
            .units
            .iter()
            .map(|unit| unit.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let rs_text = rust
            .units
            .iter()
            .map(|unit| unit.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        self.compare(
            "version_and_hierarchy",
            Some(corpus),
            Some(source_path),
            "hierarchy.text",
            json!(py_text),
            json!(rs_text),
        );
    }

    fn compare_chunks(
        &mut self,
        corpus: &str,
        source_path: &str,
        python: &crate::capture::CapturedDocument,
        rust: &crate::capture::CapturedDocument,
    ) {
        self.compare(
            "chunks",
            Some(corpus),
            Some(source_path),
            "chunks.count",
            json!(python.chunks.len()),
            json!(rust.chunks.len()),
        );
        let max_len = python.chunks.len().max(rust.chunks.len());
        for index in 0..max_len {
            let ordinal = index + 1;
            match (python.chunks.get(index), rust.chunks.get(index)) {
                (Some(py_chunk), Some(rs_chunk)) => {
                    self.compare_chunk(corpus, source_path, ordinal, py_chunk, rs_chunk);
                }
                (Some(_), None) => {
                    self.compare(
                        "chunks",
                        Some(corpus),
                        Some(source_path),
                        &format!("chunks.{ordinal}.presence"),
                        json!(true),
                        json!(false),
                    );
                }
                (None, Some(_)) => {
                    self.compare(
                        "chunks",
                        Some(corpus),
                        Some(source_path),
                        &format!("chunks.{ordinal}.presence"),
                        json!(false),
                        json!(true),
                    );
                }
                (None, None) => {}
            }
        }
    }

    fn compare_chunk(
        &mut self,
        corpus: &str,
        source_path: &str,
        ordinal: usize,
        python: &crate::capture::CapturedChunk,
        rust: &crate::capture::CapturedChunk,
    ) {
        let prefix = format!("chunks.{ordinal}");
        let fields: [(&str, Value, Value); 11] = [
            ("ordinal", json!(python.ordinal), json!(rust.ordinal)),
            ("chunk_id", json!(python.chunk_id), json!(rust.chunk_id)),
            ("text", json!(python.text), json!(rust.text)),
            (
                "text_sha256",
                json!(python.text_sha256),
                json!(rust.text_sha256),
            ),
            (
                "content_digest",
                json!(python.content_digest),
                json!(rust.content_digest),
            ),
            (
                "char_length",
                json!(python.char_length),
                json!(rust.char_length),
            ),
            (
                "token_count",
                json!(python.token_count),
                json!(rust.token_count),
            ),
            (
                "byte_start",
                json!(python.byte_start),
                json!(rust.byte_start),
            ),
            ("byte_end", json!(python.byte_end), json!(rust.byte_end)),
            (
                "context_prefix",
                json!(python.context_prefix),
                json!(rust.context_prefix),
            ),
            (
                "embedding_text",
                json!(python.embedding_text),
                json!(rust.embedding_text),
            ),
        ];
        for (name, py, rs) in fields {
            self.compare(
                "chunks",
                Some(corpus),
                Some(source_path),
                &format!("{prefix}.{name}"),
                py,
                rs,
            );
        }
    }

    fn finish_missing_categories(&mut self) {
        for id in CATEGORY_IDS.iter().skip(4) {
            let reason = format!(
                "category {id} requires missing input not present in capture schema v1; the feature stays disabled"
            );
            self.record_manual_diff(
                DiffKey::new(id, None, None, &format!("categories.{id}")),
                json!(null),
                json!(null),
                Classification::missing_input(reason),
            );
        }
        self.note(
            "chunks",
            "Python legacy xxh64 seed-2025 values and {doc_id}_{ordinal} chunk IDs are retained only as legacy capture metadata; Rust uses versioned content-addressed SHA-256 identities.",
        );
        self.note(
            "chunks",
            "Chunk token_count uses the manifest length_function (`len` = Unicode scalar count) until the pinned BGE-M3 tokenizer parity suite is run.",
        );
    }

    fn finish(self, manifest_path: &Path, python: &Capture, rust: &Capture) -> ParityReport {
        let compatibility = CompatibilityReport {
            compatible: self.compatibility.is_empty(),
            issues: self.compatibility,
        };

        let mut failures = Vec::new();
        if !compatibility.compatible {
            failures.push(format!(
                "captures are not comparable: {} compatibility issue(s)",
                compatibility.issues.len()
            ));
        }
        if self.summary.unclassified > 0 {
            failures.push(format!(
                "{} unclassified diff(s) remain",
                self.summary.unclassified
            ));
        }
        for diff in &self.diffs {
            if diff.class == DiffClass::Regression {
                let location = format!(
                    "{}/{}/{}/{}",
                    diff.category,
                    diff.corpus.as_deref().unwrap_or("-"),
                    diff.source_path.as_deref().unwrap_or("-"),
                    diff.field
                );
                failures.push(format!("regression: {location}"));
            }
        }

        let mut warnings = Vec::new();
        for category in &self.categories {
            if category.status == CategoryStatus::MissingInput {
                warnings.push(format!(
                    "category {} ({}) is missing_input; the corresponding feature remains disabled",
                    category.number, category.id
                ));
            }
        }
        if self.selected_files_note {
            warnings.push(
                "selected files were produced by smart_process_tax.sh selection; capture records this provenance flag"
                    .to_owned(),
            );
        }
        let mut unsigned_matched = Vec::new();
        for change in &self.register.changes {
            if self.matched_changes.contains_key(&change.id) && !change.is_signed() {
                unsigned_matched.push(change.id.clone());
            }
        }

        let passed = failures.is_empty() && compatibility.compatible;
        let promotion_ready = passed && unsigned_matched.is_empty();
        let categories: Vec<CategoryReport> = self
            .categories
            .into_iter()
            .map(|category| CategoryReport {
                number: category.number,
                id: category.id.to_owned(),
                title: category.title.to_owned(),
                status: category.status,
                documents_compared: category.documents_compared,
                exact_checks: category.exact_checks,
                diff_counts: category.diff_counts,
                notes: category.notes,
            })
            .collect();

        let summary = self.summary;
        let expected_changes = ExpectedChangeSummary {
            register_version: self.register.version,
            registered: self.register.changes.len(),
            matched: self.matched_changes,
            unsigned_matched: unsigned_matched.clone(),
        };

        ParityReport {
            report_version: REPORT_SCHEMA_VERSION,
            manifest: ManifestSummary {
                path: manifest_path.display().to_string(),
                member_count: self.manifest.member.len(),
                source_snapshot: self.manifest.parity.source_snapshot.clone(),
                chunk_size: self.manifest.parity.chunk_size,
                chunk_overlap: self.manifest.parity.chunk_overlap,
                min_fill_ratio: format!("{:.4}", self.manifest.parity.min_fill_ratio),
                length_function: self.manifest.parity.length_function.clone(),
                expected_changes_register: self.manifest.expected_changes.clone(),
                expected_changes_register_version: self.register.version,
            },
            inputs: ReportInputs {
                python: CaptureSummary::from(python),
                rust: CaptureSummary::from(rust),
            },
            compatibility,
            categories,
            diffs: self.diffs,
            summary,
            expected_changes,
            gate: GateStatus {
                passed,
                promotion_ready,
                failures,
                warnings,
                unsigned_expected_changes: unsigned_matched,
            },
        }
    }
}

/// Build the full parity report from two captures and the expected-change
/// register configured in the manifest.
pub fn build_report(
    manifest_path: &Path,
    manifest: &ParityManifest,
    python: &Capture,
    rust: &Capture,
    register: &ExpectedChangeRegister,
) -> Result<ParityReport, ParityError> {
    if manifest.parity.chunk_size == 0 {
        return Err(ParityError::InvalidManifest(
            "chunk_size must be greater than zero".to_owned(),
        ));
    }
    if manifest.parity.chunk_overlap >= manifest.parity.chunk_size {
        return Err(ParityError::InvalidManifest(format!(
            "chunk_overlap {} must be smaller than chunk_size {}",
            manifest.parity.chunk_overlap, manifest.parity.chunk_size
        )));
    }
    register.validate()?;
    python.validate("python")?;
    rust.validate("rust")?;

    let mut builder = ReportBuilder::new(manifest, register);
    builder.check_inputs(manifest_path, python, rust)?;
    builder.compare_documents(python, rust);
    builder.finish_missing_categories();
    Ok(builder.finish(manifest_path, python, rust))
}

/// Human-readable single-screen summary for CLI output.
pub fn render_summary(report: &ParityReport) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "parity report: schema v{} · {} checks · exact={} · expected_change={} · regression={} · uncomparable={} · missing_input={} · unclassified={}",
        report.report_version,
        report.summary.checks_total,
        report.summary.exact,
        report.summary.expected_change,
        report.summary.regression,
        report.summary.uncomparable,
        report.summary.missing_input,
        report.summary.unclassified
    ));
    lines.push(format!(
        "inputs: python={} · rust={} · snapshot={} · chunk={} chars / overlap {} / min_fill {} / length={}",
        report.inputs.python.pipeline_version,
        report.inputs.rust.pipeline_version,
        report.manifest.source_snapshot,
        report.manifest.chunk_size,
        report.manifest.chunk_overlap,
        report.manifest.min_fill_ratio,
        report.manifest.length_function
    ));
    lines.push(format!(
        "compatibility: compatible={} · issues={}",
        report.compatibility.compatible,
        report.compatibility.issues.len()
    ));
    for category in &report.categories {
        let diffs: Vec<String> = category
            .diff_counts
            .iter()
            .map(|(class, count)| format!("{class}={count}"))
            .collect();
        let diffs = if diffs.is_empty() {
            "none".to_owned()
        } else {
            diffs.join(", ")
        };
        lines.push(format!(
            "  {}. {} [{}] docs={} exact={} diffs: {}",
            category.number,
            category.id,
            match category.status {
                CategoryStatus::Compared => "compared",
                CategoryStatus::MissingInput => "missing_input",
            },
            category.documents_compared,
            category.exact_checks,
            diffs
        ));
    }
    lines.push(format!(
        "expected_changes: registered={} matched={:?}",
        report.expected_changes.registered, report.expected_changes.matched
    ));
    lines.push(format!(
        "gate: passed={} promotion_ready={}",
        report.gate.passed, report.gate.promotion_ready
    ));
    for failure in &report.gate.failures {
        lines.push(format!("  failure: {failure}"));
    }
    for change in &report.gate.unsigned_expected_changes {
        lines.push(format!("  unsigned expected change: {change}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change() -> ExpectedChange {
        ExpectedChange {
            id: "identity-scheme-v1".to_owned(),
            issue: "M2-IDENTITY".to_owned(),
            link: "coding-sessions/M2.md".to_owned(),
            version: "m2-identity-v1".to_owned(),
            summary: "SHA-256 content IDs replace legacy xxh64 IDs".to_owned(),
            reviewed_by: Some("pending: reviewer".to_owned()),
            category: Some("chunks".to_owned()),
            corpus: None,
            source_path: None,
            field: None,
            fields: vec!["chunks.*.chunk_id".to_owned()],
            python_contains: None,
            rust_contains: None,
        }
    }

    #[test]
    fn classifier_covers_all_categories() {
        let mut register = ExpectedChangeRegister::default();
        register.changes.push(change());
        assert_eq!(
            classify_diff(
                "chunks",
                Some("legi"),
                Some("a.xml"),
                "chunks.1.text",
                &json!("same"),
                &json!("same"),
                &register,
            )
            .class,
            DiffClass::Exact
        );
        let expected = classify_diff(
            "chunks",
            Some("legi"),
            Some("a.xml"),
            "chunks.1.chunk_id",
            &json!("LEGIARTI1_1"),
            &json!("uuid"),
            &register,
        );
        assert_eq!(expected.class, DiffClass::ExpectedChange);
        assert_eq!(expected.expected_change.unwrap().id, "identity-scheme-v1");
        assert_eq!(
            classify_diff(
                "fields",
                Some("legi"),
                Some("a.xml"),
                "fields.title",
                &json!("a"),
                &json!("b"),
                &register,
            )
            .class,
            DiffClass::Regression
        );
        assert_eq!(
            classify_diff(
                "fields",
                Some("legi"),
                Some("a.xml"),
                "fields.title",
                &Value::Null,
                &json!("b"),
                &register,
            )
            .class,
            DiffClass::MissingInput
        );
    }

    #[test]
    fn report_requires_issue_link_version_and_signature_for_promotion() {
        let dir = tempfile::tempdir().unwrap();
        let manifest_path = dir.path().join("manifest.toml");
        std::fs::write(
            &manifest_path,
            r#"
expected_changes = "expected.toml"
[parity]
chunk_size = 7500
chunk_overlap = 500
length_function = "len"
min_fill_ratio = 0.70
source_snapshot = "snap"
"#,
        )
        .unwrap();
        let manifest = ParityManifest::load(&manifest_path).unwrap();
        let mut register = ExpectedChangeRegister::default();
        register.changes.push(change());
        let mut python = empty_capture("python");
        let mut rust = empty_capture("rust");
        python.selected_files_produced_by_smart_process_tax = false;
        rust.selected_files_produced_by_smart_process_tax = false;

        let report = build_report(&manifest_path, &manifest, &python, &rust, &register).unwrap();
        assert!(report.gate.passed);
        // No expected-change matched, so unsigned entry does not block yet.
        assert!(report.gate.promotion_ready);

        // Introduce a matching diff.
        register.changes[0].reviewed_by = None;
        python.documents.push(crate::capture::CapturedDocument {
            corpus: "legi".to_owned(),
            source_path: "LEGIARTI1.xml".to_owned(),
            source_id: "LEGIARTI1".to_owned(),
            fields: BTreeMap::new(),
            version: BTreeMap::new(),
            units: Vec::new(),
            chunks: vec![dummy_chunk("legacy_1")],
            warnings: Vec::new(),
            artifact: None,
        });
        let manifest_with_member = {
            let mut manifest = manifest.clone();
            manifest.member.push(ManifestMember {
                corpus: "legi".to_owned(),
                file: "fixture.xml".to_owned(),
                html: None,
                source_path: "LEGIARTI1.xml".to_owned(),
            });
            manifest
        };
        // Missing fixture file is a compatibility issue; construct a real
        // fixture file to keep the inputs comparable.
        std::fs::write(dir.path().join("fixture.xml"), b"<xml/>").unwrap();
        let report = build_report(
            &manifest_path,
            &manifest_with_member,
            &python,
            &rust,
            &register,
        )
        .unwrap();
        assert!(!report.gate.passed);
        assert!(report.gate.failures.iter().any(|f| f.contains("presence")));

        // Verify an unsigned expected change allows CI to pass but blocks
        // promotion_ready.
        let mut rust_with_doc = rust;
        rust_with_doc
            .documents
            .push(crate::capture::CapturedDocument {
                corpus: "legi".to_owned(),
                source_path: "LEGIARTI1.xml".to_owned(),
                source_id: "LEGIARTI1".to_owned(),
                fields: BTreeMap::new(),
                version: BTreeMap::new(),
                units: Vec::new(),
                chunks: vec![dummy_chunk("sha256_uuid_1")],
                warnings: Vec::new(),
                artifact: None,
            });
        let digest =
            crate::capture::fixture_digests(&manifest_path, &manifest_with_member).unwrap();
        let mut py_with_digest = python;
        py_with_digest.fixture_digests = digest.clone();
        rust_with_doc.fixture_digests = digest;
        let report = build_report(
            &manifest_path,
            &manifest_with_member,
            &py_with_digest,
            &rust_with_doc,
            &register,
        )
        .unwrap();
        assert!(report.gate.passed, "{:?}", report.gate.failures);
        assert!(!report.gate.promotion_ready);
        assert_eq!(
            report.gate.unsigned_expected_changes,
            vec!["identity-scheme-v1"]
        );
    }

    fn empty_capture(pipeline: &str) -> Capture {
        Capture {
            capture_version: crate::capture::CAPTURE_SCHEMA_VERSION,
            pipeline: pipeline.to_owned(),
            pipeline_version: format!("{pipeline}@test"),
            embedding_model: None,
            embedding_space: "none".to_owned(),
            tokenizer: "len".to_owned(),
            tokenizer_revision: "test".to_owned(),
            chunker_version: "test".to_owned(),
            chunk_size: 7500,
            chunk_overlap: 500,
            min_fill_ratio: 0.70,
            length_function: "len".to_owned(),
            source_snapshot: "snap".to_owned(),
            selected_files_produced_by_smart_process_tax: false,
            stubbed_dependencies: Vec::new(),
            fixture_digests: BTreeMap::new(),
            privacy: CapturePrivacy::default(),
            documents: Vec::new(),
        }
    }

    fn dummy_chunk(id: &str) -> crate::capture::CapturedChunk {
        crate::capture::CapturedChunk {
            ordinal: 1,
            unit_kind: Some("legacy_text".to_owned()),
            unit_ordinal: Some(1),
            chunk_id: id.to_owned(),
            text: "x".to_owned(),
            embedding_text: None,
            context_prefix: None,
            legacy_xxh64_seed_2025: None,
            content_digest: None,
            text_sha256: None,
            byte_start: Some(0),
            byte_end: Some(1),
            char_length: 1,
            token_count: Some(1),
        }
    }
}
