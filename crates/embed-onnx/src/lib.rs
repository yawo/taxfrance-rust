//! Local BGE-M3 ONNX Runtime embedder (dense 1024-dim + sparse token weights).
//!
//! No network access or automatic model download occurs here: callers pass
//! local paths to `model_quantized.onnx` and `tokenizer.json`, optionally with
//! pinned SHA-256 digests verified before the session starts.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;

use frenchadmin_retrieval::{
    Embedder, EmbeddingInput, EmbeddingOutput, EmbeddingSpace, EmbeddingSpaceState, VectorError,
    l2_normalize, validate_dense_vector,
};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;
use sha2::{Digest, Sha256};
use tokenizers::Tokenizer;

pub const BGE_M3_DIMS: usize = 1024;
pub const BGE_M3_MAX_TOKENS: usize = 7800;

#[derive(Clone, Debug)]
pub struct OnnxModelConfig {
    pub space_id: String,
    pub model_name: String,
    pub model_revision: String,
    pub model_path: std::path::PathBuf,
    pub tokenizer_path: std::path::PathBuf,
    pub expected_model_sha256: Option<String>,
    pub expected_tokenizer_sha256: Option<String>,
    pub chunker_version: String,
    pub max_tokens: usize,
}

pub struct BgeM3OnnxEmbedder {
    space: EmbeddingSpace,
    _env: Environment,
    tokenizer: Tokenizer,
    session: Mutex<Session>,
    max_tokens: usize,
}

impl BgeM3OnnxEmbedder {
    pub fn load(config: &OnnxModelConfig) -> Result<Self, VectorError> {
        let model_sha = sha256_file(&config.model_path)?;
        if let Some(expected) = &config.expected_model_sha256
            && !model_sha.eq_ignore_ascii_case(expected)
        {
            return Err(VectorError::ChecksumMismatch {
                expected: expected.clone(),
                actual: model_sha,
            });
        }
        let tokenizer_sha = sha256_file(&config.tokenizer_path)?;
        if let Some(expected) = &config.expected_tokenizer_sha256
            && !tokenizer_sha.eq_ignore_ascii_case(expected)
        {
            return Err(VectorError::ChecksumMismatch {
                expected: expected.clone(),
                actual: tokenizer_sha,
            });
        }

        let tokenizer = Tokenizer::from_file(&config.tokenizer_path)
            .map_err(|e| VectorError::RuntimeUnavailable(format!("tokenizer load failed: {e}")))?;
        let env = ort::init()
            .with_name("frenchadmin-bge-m3")
            .build()
            .map_err(|e| VectorError::RuntimeUnavailable(format!("ort env failed: {e}")))?;
        let session = Session::builder(&env)
            .map_err(|e| VectorError::RuntimeUnavailable(format!("ort builder failed: {e}")))?
            .commit_from_file(&config.model_path)
            .map_err(|e| VectorError::RuntimeUnavailable(format!("onnx load failed: {e}")))?;

        let space = EmbeddingSpace {
            space_id: config.space_id.clone(),
            model_name: config.model_name.clone(),
            model_revision: config.model_revision.clone(),
            model_sha256: model_sha,
            tokenizer_sha256: tokenizer_sha,
            runtime: "ort".to_owned(),
            runtime_version: "2.0.0-rc.15".to_owned(),
            dimensions: BGE_M3_DIMS,
            normalized: true,
            metric: "cosine".to_owned(),
            chunker_version: config.chunker_version.clone(),
            input_template_version: "bge-m3-raw-v1".to_owned(),
            state: EmbeddingSpaceState::Validated,
        };

        Ok(Self {
            space,
            _env: env,
            tokenizer,
            session: Mutex::new(session),
            max_tokens: config.max_tokens.clamp(1, BGE_M3_MAX_TOKENS),
        })
    }

    fn encode_single(&self, text: &str) -> Result<(Vec<u32>, Vec<u8>), VectorError> {
        let enc = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| VectorError::RuntimeUnavailable(format!("tokenize failed: {e}")))?;
        let ids: Vec<u32> = enc
            .get_ids()
            .iter()
            .take(self.max_tokens)
            .copied()
            .collect();
        let mask: Vec<u8> = enc
            .get_attention_mask()
            .iter()
            .take(ids.len())
            .map(|&m| m as u8)
            .collect();
        Ok((ids, mask))
    }

    pub fn token_ids(&self, text: &str) -> Result<Vec<u32>, VectorError> {
        Ok(self.encode_single(text)?.0)
    }

    fn embed_one(&self, input: &EmbeddingInput) -> Result<EmbeddingOutput, VectorError> {
        let (ids, mask) = self.encode_single(&input.text)?;
        let ids_i64: Vec<i64> = ids.iter().map(|&id| i64::from(id)).collect();
        let mask_i64: Vec<i64> = mask.iter().map(|&m| i64::from(m)).collect();
        let seq_len = ids_i64.len();
        if seq_len == 0 {
            return Err(VectorError::EmptyVector);
        }

        let ids_tensor = TensorRef::from_array_view(([1usize, seq_len], ids_i64.as_slice()))
            .map_err(|e| VectorError::RuntimeUnavailable(format!("input_ids tensor: {e}")))?;
        let mask_tensor = TensorRef::from_array_view(([1usize, seq_len], mask_i64.as_slice()))
            .map_err(|e| VectorError::RuntimeUnavailable(format!("attention_mask tensor: {e}")))?;

        let mut session = self
            .session
            .lock()
            .map_err(|_| VectorError::RuntimeUnavailable("session lock poisoned".to_owned()))?;
        let outputs = session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
            ])
            .map_err(|e| VectorError::RuntimeUnavailable(format!("onnx inference failed: {e}")))?;

        let (_, dense_data) = outputs["dense_vecs"]
            .try_extract_tensor::<f32>()
            .map_err(|e| VectorError::RuntimeUnavailable(format!("dense_vecs extract: {e}")))?;
        let mut dense = dense_data[..BGE_M3_DIMS.min(dense_data.len())].to_vec();
        validate_dense_vector(&dense, BGE_M3_DIMS)?;
        l2_normalize(&mut dense);

        let mut sparse_map: HashMap<u32, f32> = HashMap::new();
        if let Some(sparse_val) = outputs.get("sparse_vecs")
            && let Ok((_, sparse_data)) = sparse_val.try_extract_tensor::<f32>()
        {
            for (&tok_id, &weight) in ids_i64.iter().zip(sparse_data.iter()) {
                // Skip special tokens <s>=0, <pad>=1, </s>=2.
                if tok_id > 2 && weight > 0.0_f32 && weight.is_finite() {
                    let key = tok_id as u32;
                    sparse_map
                        .entry(key)
                        .and_modify(|prev| {
                            if weight > *prev {
                                *prev = weight;
                            }
                        })
                        .or_insert(weight);
                }
            }
        }
        let mut sparse: Vec<(u32, f32)> = sparse_map.into_iter().collect();
        sparse.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        sparse.truncate(256);

        Ok(EmbeddingOutput {
            chunk_id: input.chunk_id,
            dense,
            sparse,
        })
    }
}

impl Embedder for BgeM3OnnxEmbedder {
    fn space(&self) -> &EmbeddingSpace {
        &self.space
    }

    fn embed(&self, inputs: &[EmbeddingInput]) -> Result<Vec<EmbeddingOutput>, VectorError> {
        inputs.iter().map(|inp| self.embed_one(inp)).collect()
    }
}

pub fn sha256_file(path: &Path) -> Result<String, VectorError> {
    let mut file = File::open(path).map_err(|e| {
        VectorError::RuntimeUnavailable(format!("cannot open {}: {e}", path.display()))
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| {
            VectorError::RuntimeUnavailable(format!("read error {}: {e}", path.display()))
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}
