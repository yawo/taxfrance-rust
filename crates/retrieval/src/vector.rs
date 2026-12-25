//! Dense and sparse vector primitives, embedding-space metadata, and the
//! `Embedder` port (`04-specs/embedding-index.md`).

use frenchadmin_domain::ChunkId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VectorError {
    #[error("embedding dimension mismatch: expected {expected}, got {actual}")]
    DimensionMismatch { expected: usize, actual: usize },
    #[error("embedding vector contains non-finite value (NaN or Inf) at index {0}")]
    NonFinite(usize),
    #[error("embedding vector is empty")]
    EmptyVector,
    #[error("embedding runtime unavailable: {0}")]
    RuntimeUnavailable(String),
    #[error("model checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingSpaceState {
    Building,
    Validated,
    Active,
    Retired,
}

impl EmbeddingSpaceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Building => "building",
            Self::Validated => "validated",
            Self::Active => "active",
            Self::Retired => "retired",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingSpace {
    pub space_id: String,
    pub model_name: String,
    pub model_revision: String,
    pub model_sha256: String,
    pub tokenizer_sha256: String,
    pub runtime: String,
    pub runtime_version: String,
    pub dimensions: usize,
    pub normalized: bool,
    pub metric: String,
    pub chunker_version: String,
    pub input_template_version: String,
    pub state: EmbeddingSpaceState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingInput {
    pub chunk_id: ChunkId,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingOutput {
    pub chunk_id: ChunkId,
    pub dense: Vec<f32>,
    pub sparse: Vec<(u32, f32)>,
}

/// Application port for embedding runtimes (e.g. local BGE-M3 ONNX or opt-in Vertex AI).
pub trait Embedder: Send + Sync {
    fn space(&self) -> &EmbeddingSpace;
    fn embed(&self, inputs: &[EmbeddingInput]) -> Result<Vec<EmbeddingOutput>, VectorError>;

    /// Embed a search query. Backends that distinguish document vs query prompts
    /// (such as Vertex AI `RETRIEVAL_QUERY`) may override this method.
    fn embed_query(&self, query: &str) -> Result<EmbeddingOutput, VectorError> {
        let mut outs = self.embed(&[EmbeddingInput {
            chunk_id: ChunkId(uuid::Uuid::nil()),
            text: query.to_owned(),
        }])?;
        outs.pop().ok_or(VectorError::EmptyVector)
    }
}

/// Validate vector dimension and reject any NaN/Inf component.
pub fn validate_dense_vector(vec: &[f32], expected_dim: usize) -> Result<(), VectorError> {
    if vec.is_empty() {
        return Err(VectorError::EmptyVector);
    }
    if vec.len() != expected_dim {
        return Err(VectorError::DimensionMismatch {
            expected: expected_dim,
            actual: vec.len(),
        });
    }
    for (i, v) in vec.iter().enumerate() {
        if !v.is_finite() {
            return Err(VectorError::NonFinite(i));
        }
    }
    Ok(())
}

/// L2-normalize a dense vector in place, returning the original norm.
pub fn l2_normalize(vec: &mut [f32]) -> f32 {
    let norm = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 && norm.is_finite() {
        for v in vec.iter_mut() {
            *v /= norm;
        }
    }
    norm
}

/// Exact cosine similarity between two equal-length dense vectors.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Result<f32, VectorError> {
    if a.is_empty() || b.is_empty() {
        return Err(VectorError::EmptyVector);
    }
    if a.len() != b.len() {
        return Err(VectorError::DimensionMismatch {
            expected: a.len(),
            actual: b.len(),
        });
    }
    let mut dot = 0.0_f64;
    let mut na = 0.0_f64;
    let mut nb = 0.0_f64;
    for (i, (&x, &y)) in a.iter().zip(b.iter()).enumerate() {
        if !x.is_finite() || !y.is_finite() {
            return Err(VectorError::NonFinite(i));
        }
        dot += (x as f64) * (y as f64);
        na += (x as f64) * (x as f64);
        nb += (y as f64) * (y as f64);
    }
    let denom = (na * nb).sqrt();
    if denom == 0.0 {
        return Ok(0.0);
    }
    Ok((dot / denom).clamp(-1.0, 1.0) as f32)
}

/// Exact sparse dot product over `(term_id, weight)` pairs.
pub fn sparse_dot_product(query: &[(u32, f32)], doc: &[(u32, f32)]) -> f32 {
    use std::collections::HashMap;
    if query.is_empty() || doc.is_empty() {
        return 0.0;
    }
    let qmap: HashMap<u32, f32> = query.iter().copied().collect();
    doc.iter()
        .filter_map(|&(tid, w)| qmap.get(&tid).map(|&qw| qw * w))
        .sum()
}

/// Encode `f32` slice as deterministic little-endian bytes for SQLite BLOB storage.
pub fn encode_f32_le(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for &v in vec {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Decode deterministic little-endian bytes back to `Vec<f32>`.
pub fn decode_f32_le(bytes: &[u8]) -> Result<Vec<f32>, VectorError> {
    if !bytes.len().is_multiple_of(4) {
        return Err(VectorError::RuntimeUnavailable(format!(
            "corrupted f32 blob length {}",
            bytes.len()
        )));
    }
    let mut out = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if !v.is_finite() {
            return Err(VectorError::NonFinite(out.len()));
        }
        out.push(v);
    }
    Ok(out)
}
