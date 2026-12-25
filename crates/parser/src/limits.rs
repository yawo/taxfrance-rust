//! Parser resource limits for untrusted source members.

use serde::{Deserialize, Serialize};

const DEFAULT_MAX_MEMBER_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_MAX_DEPTH: usize = 256;
const DEFAULT_MAX_TEXT_NODE_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_MAX_TOTAL_TEXT_BYTES: usize = 128 * 1024 * 1024;
const DEFAULT_MAX_ATTRIBUTE_BYTES: usize = 64 * 1024;
const DEFAULT_MAX_DOCUMENTS: usize = 10_000;
const DEFAULT_MAX_WALL_TIME_MS: u64 = 30_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParseLimits {
    pub max_member_bytes: u64,
    pub max_depth: usize,
    pub max_text_node_bytes: usize,
    pub max_total_text_bytes: usize,
    pub max_attribute_bytes: usize,
    pub max_documents: usize,
    pub max_wall_time_ms: u64,
}

impl Default for ParseLimits {
    fn default() -> Self {
        Self {
            max_member_bytes: DEFAULT_MAX_MEMBER_BYTES,
            max_depth: DEFAULT_MAX_DEPTH,
            max_text_node_bytes: DEFAULT_MAX_TEXT_NODE_BYTES,
            max_total_text_bytes: DEFAULT_MAX_TOTAL_TEXT_BYTES,
            max_attribute_bytes: DEFAULT_MAX_ATTRIBUTE_BYTES,
            max_documents: DEFAULT_MAX_DOCUMENTS,
            max_wall_time_ms: DEFAULT_MAX_WALL_TIME_MS,
        }
    }
}

impl ParseLimits {
    /// Return human-readable validation failures, keyed by config field.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.max_member_bytes == 0 {
            errors.push("max_member_bytes must be greater than zero".to_owned());
        }
        if self.max_depth < 2 || self.max_depth > 4096 {
            errors.push("max_depth must be between 2 and 4096".to_owned());
        }
        if self.max_text_node_bytes == 0 {
            errors.push("max_text_node_bytes must be greater than zero".to_owned());
        }
        if self.max_total_text_bytes == 0 {
            errors.push("max_total_text_bytes must be greater than zero".to_owned());
        }
        if self.max_text_node_bytes > self.max_total_text_bytes {
            errors.push("max_text_node_bytes must not exceed max_total_text_bytes".to_owned());
        }
        if self.max_text_node_bytes > u32::MAX as usize {
            errors.push("max_text_node_bytes must not exceed u32::MAX".to_owned());
        }
        if self.max_total_text_bytes > u32::MAX as usize {
            errors.push("max_total_text_bytes must not exceed u32::MAX".to_owned());
        }
        if self.max_attribute_bytes == 0 {
            errors.push("max_attribute_bytes must be greater than zero".to_owned());
        }
        if self.max_documents == 0 {
            errors.push("max_documents must be greater than zero".to_owned());
        }
        if self.max_wall_time_ms == 0 {
            errors.push("max_wall_time_ms must be greater than zero".to_owned());
        }
        errors
    }
}
