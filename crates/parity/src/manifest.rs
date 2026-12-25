//! Parity manifest and versioned expected-change register.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ParityError;

fn default_length_function() -> String {
    "len".to_owned()
}

fn default_min_fill_ratio() -> f64 {
    0.70
}

fn default_source_snapshot() -> String {
    "unversioned".to_owned()
}

fn default_register_version() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParityManifest {
    /// Optional path to the expected-change register, relative to this file.
    #[serde(default)]
    pub expected_changes: Option<String>,
    pub parity: ParitySettings,
    #[serde(default)]
    pub member: Vec<ManifestMember>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParitySettings {
    pub chunk_size: usize,
    pub chunk_overlap: usize,
    #[serde(default = "default_length_function")]
    pub length_function: String,
    #[serde(default = "default_min_fill_ratio")]
    pub min_fill_ratio: f64,
    #[serde(default = "default_source_snapshot")]
    pub source_snapshot: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestMember {
    pub corpus: String,
    pub file: String,
    #[serde(default)]
    pub html: Option<String>,
    pub source_path: String,
}

impl ParityManifest {
    pub fn load(path: &Path) -> Result<Self, ParityError> {
        let text = fs::read_to_string(path).map_err(|source| ParityError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        toml::from_str(&text).map_err(|source| ParityError::ManifestToml {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Load the expected-change register referenced by this manifest, or an
    /// empty register when none is configured.
    pub fn load_expected_changes(
        &self,
        manifest_path: &Path,
    ) -> Result<ExpectedChangeRegister, ParityError> {
        match &self.expected_changes {
            Some(relative) => {
                let path = Self::resolve_from(manifest_path, relative);
                ExpectedChangeRegister::load(&path)
            }
            None => Ok(ExpectedChangeRegister::default()),
        }
    }

    pub fn manifest_dir(path: &Path) -> PathBuf {
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn resolve_from(manifest_path: &Path, relative: &str) -> PathBuf {
        let path = Path::new(relative);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            Self::manifest_dir(manifest_path).join(path)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedChangeRegister {
    #[serde(default = "default_register_version")]
    pub version: u32,
    #[serde(default, rename = "change")]
    pub changes: Vec<ExpectedChange>,
}

impl Default for ExpectedChangeRegister {
    fn default() -> Self {
        Self {
            version: default_register_version(),
            changes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedChange {
    pub id: String,
    /// Issue identifier tracking this intentional behavior change.
    pub issue: String,
    /// Durable issue/document link for reviewers.
    pub link: String,
    /// Version of the parser/chunker/identity rule that introduced the change.
    pub version: String,
    pub summary: String,
    /// Human reviewer sign-off. Unsigned entries are reported as
    /// `promotion_ready = false` until a reviewer records their signature.
    #[serde(default)]
    pub reviewed_by: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub corpus: Option<String>,
    #[serde(default)]
    pub source_path: Option<String>,
    /// Wildcard (`*`) match against the report field path.
    #[serde(default)]
    pub field: Option<String>,
    /// Additional wildcard field patterns; any match classifies the diff as
    /// this expected change.
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub python_contains: Option<String>,
    #[serde(default)]
    pub rust_contains: Option<String>,
}

impl ExpectedChange {
    pub fn is_signed(&self) -> bool {
        self.reviewed_by
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty() && !value.starts_with("pending"))
    }

    pub fn field_patterns(&self) -> impl Iterator<Item = &str> {
        self.field
            .iter()
            .map(String::as_str)
            .chain(self.fields.iter().map(String::as_str))
    }

    pub fn matches(
        &self,
        category: &str,
        corpus: &str,
        source_path: &str,
        field: &str,
        python: &serde_json::Value,
        rust: &serde_json::Value,
    ) -> bool {
        if let Some(expected) = &self.category
            && expected != category
        {
            return false;
        }
        if let Some(expected) = &self.corpus
            && expected != corpus
        {
            return false;
        }
        if let Some(expected) = &self.source_path
            && !wildcard_match(expected, source_path)
        {
            return false;
        }
        if !self
            .field_patterns()
            .any(|pattern| wildcard_match(pattern, field))
        {
            return false;
        }
        if let Some(needle) = &self.python_contains
            && !json_contains(python, needle)
        {
            return false;
        }
        if let Some(needle) = &self.rust_contains
            && !json_contains(rust, needle)
        {
            return false;
        }
        true
    }
}

impl ExpectedChangeRegister {
    pub fn load(path: &Path) -> Result<Self, ParityError> {
        let text = fs::read_to_string(path).map_err(|source| ParityError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let register: Self = toml::from_str(&text).map_err(|source| ParityError::RegisterToml {
            path: path.to_path_buf(),
            source,
        })?;
        register.validate()?;
        Ok(register)
    }

    pub fn validate(&self) -> Result<(), ParityError> {
        if self.version != 1 {
            return Err(ParityError::InvalidRegister(format!(
                "unsupported expected-change register version {}",
                self.version
            )));
        }
        let mut seen = BTreeSet::new();
        for change in &self.changes {
            if change.id.trim().is_empty() {
                return Err(ParityError::InvalidRegister(
                    "expected change has an empty id".to_owned(),
                ));
            }
            if !seen.insert(change.id.as_str()) {
                return Err(ParityError::InvalidRegister(format!(
                    "duplicate expected-change id {:?}",
                    change.id
                )));
            }
            if change.issue.trim().is_empty() || change.link.trim().is_empty() {
                return Err(ParityError::InvalidRegister(format!(
                    "expected change {:?} requires a non-empty issue and link",
                    change.id
                )));
            }
            if change.version.trim().is_empty() {
                return Err(ParityError::InvalidRegister(format!(
                    "expected change {:?} requires a non-empty version",
                    change.id
                )));
            }
            if change.summary.trim().is_empty() {
                return Err(ParityError::InvalidRegister(format!(
                    "expected change {:?} requires a non-empty summary",
                    change.id
                )));
            }
            if !change
                .field_patterns()
                .any(|pattern| !pattern.trim().is_empty())
            {
                return Err(ParityError::InvalidRegister(format!(
                    "expected change {:?} requires at least one field pattern",
                    change.id
                )));
            }
        }
        Ok(())
    }

    pub fn find_match<'a>(
        &'a self,
        category: &str,
        corpus: &str,
        source_path: &str,
        field: &str,
        python: &serde_json::Value,
        rust: &serde_json::Value,
    ) -> Option<&'a ExpectedChange> {
        self.changes
            .iter()
            .find(|change| change.matches(category, corpus, source_path, field, python, rust))
    }
}

/// Simple glob matcher supporting `*` (any sequence) and `?` (one character).
pub fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let value: Vec<char> = value.chars().collect();
    let (mut p, mut v) = (0usize, 0usize);
    let (mut star, mut retry) = (None, 0usize);
    while v < value.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == value[v]) {
            p += 1;
            v += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            p += 1;
            retry = v;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            retry += 1;
            v = retry;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

fn json_contains(value: &serde_json::Value, needle: &str) -> bool {
    match value {
        serde_json::Value::String(text) => text.contains(needle),
        serde_json::Value::Array(items) => items.iter().any(|item| json_contains(item, needle)),
        serde_json::Value::Object(map) => map.values().any(|item| json_contains(item, needle)),
        serde_json::Value::Number(number) => number.to_string().contains(needle),
        serde_json::Value::Bool(boolean) => boolean.to_string().contains(needle),
        serde_json::Value::Null => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_matching_handles_field_paths() {
        assert!(wildcard_match("chunks.*.identity", "chunks.3.identity"));
        assert!(!wildcard_match("chunks.*.identity", "chunks[3].identity"));
        assert!(wildcard_match("fields.*", "fields.relations"));
        assert!(!wildcard_match("fields.relations", "fields.title"));
        assert!(wildcard_match("a?c", "abc"));
    }

    #[test]
    fn register_requires_issue_link_and_version() {
        let mut register = ExpectedChangeRegister::default();
        register.changes.push(ExpectedChange {
            id: "change".to_owned(),
            issue: "M2-TEST".to_owned(),
            link: "coding-sessions/M2.md".to_owned(),
            version: "m2-test-v1".to_owned(),
            summary: "example".to_owned(),
            reviewed_by: Some("pending: reviewer".to_owned()),
            category: None,
            corpus: None,
            source_path: None,
            field: Some("fields.example".to_owned()),
            fields: Vec::new(),
            python_contains: None,
            rust_contains: None,
        });
        assert!(register.validate().is_ok());
        assert!(!register.changes[0].is_signed());

        register.changes[0].issue.clear();
        assert!(register.validate().is_err());
    }

    #[test]
    fn register_requires_a_field_pattern() {
        let register = ExpectedChangeRegister {
            version: 1,
            changes: vec![ExpectedChange {
                id: "change".to_owned(),
                issue: "M2-TEST".to_owned(),
                link: "coding-sessions/M2.md".to_owned(),
                version: "m2-test-v1".to_owned(),
                summary: "example".to_owned(),
                reviewed_by: None,
                category: None,
                corpus: None,
                source_path: None,
                field: None,
                fields: Vec::new(),
                python_contains: None,
                rust_contains: None,
            }],
        };
        assert!(register.validate().is_err());

        let mut register = register;
        register.changes[0].fields = vec!["chunks.*.text".to_owned()];
        assert!(register.validate().is_ok());
        assert!(register.changes[0].matches(
            "chunks",
            "legi",
            "LEGIARTI000020194702.xml",
            "chunks.1.text",
            &serde_json::json!("old"),
            &serde_json::json!("new"),
        ));
    }
}
