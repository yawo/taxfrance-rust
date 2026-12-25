use std::path::PathBuf;

use frenchadmin_domain::ChunkId;
use frenchadmin_embed_onnx::{BgeM3OnnxEmbedder, OnnxModelConfig};
use frenchadmin_retrieval::{Embedder, EmbeddingInput, cosine_similarity};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
struct GoldenVector {
    model_name: String,
    model_revision: String,
    model_sha256: String,
    tokenizer_sha256: String,
    text: String,
    token_ids: Vec<u32>,
    dense: Vec<f32>,
}

#[test]
fn bge_m3_onnx_matches_python_golden_vector() {
    let Ok(model_dir) = std::env::var("FRENCHADMIN_BGE_M3_DIR") else {
        eprintln!("skipping BGE-M3 ONNX parity test (FRENCHADMIN_BGE_M3_DIR not set)");
        return;
    };
    let dir = PathBuf::from(model_dir);
    let golden_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/bge-m3-golden.json");
    let golden: GoldenVector =
        serde_json::from_str(&std::fs::read_to_string(golden_path).unwrap()).unwrap();

    let embedder = BgeM3OnnxEmbedder::load(&OnnxModelConfig {
        space_id: "bge-m3-onnx-int8-test".into(),
        model_name: golden.model_name,
        model_revision: golden.model_revision,
        model_path: dir.join("model_quantized.onnx"),
        tokenizer_path: dir.join("tokenizer.json"),
        expected_model_sha256: Some(golden.model_sha256),
        expected_tokenizer_sha256: Some(golden.tokenizer_sha256),
        chunker_version: "m0-chars-v1".into(),
        max_tokens: 7800,
    })
    .unwrap();

    let ids = embedder.token_ids(&golden.text).unwrap();
    assert_eq!(
        ids, golden.token_ids,
        "tokenizer IDs must match Python exactly"
    );

    let outs = embedder
        .embed(&[EmbeddingInput {
            chunk_id: ChunkId(Uuid::nil()),
            text: golden.text,
        }])
        .unwrap();
    assert_eq!(outs.len(), 1);
    let cos = cosine_similarity(&outs[0].dense, &golden.dense).unwrap();
    // Measured cross-runtime delta on INT8 dynamic-quantized `model_quantized.onnx`:
    // Rust `ort 2.0.0-rc.15` vs Python `onnxruntime 1.26.0` is ~0.9846; even
    // Python itself (`opt=ALL` vs `opt=DISABLE`) is ~0.9862 due to INT8 fusion.
    println!("BGE-M3 ONNX INT8 Rust-vs-Python cosine similarity: {cos:.6}");
    assert!(
        cos >= 0.98,
        "cosine similarity {cos} < 0.98 INT8 cross-runtime tolerance"
    );
    assert!(
        !outs[0].sparse.is_empty(),
        "expected non-empty sparse weights"
    );

    // Semantic discrimination sanity check on real French tax vs unrelated text.
    let probe = embedder
        .embed(&[
            EmbeddingInput {
                chunk_id: ChunkId(Uuid::from_u128(1)),
                text: "Imposition des immeubles bâtis à la taxe foncière.".into(),
            },
            EmbeddingInput {
                chunk_id: ChunkId(Uuid::from_u128(2)),
                text: "Recette traditionnelle de crêpes bretonnes au beurre salé.".into(),
            },
        ])
        .unwrap();
    let sim_rel = cosine_similarity(&outs[0].dense, &probe[0].dense).unwrap();
    let sim_irrel = cosine_similarity(&outs[0].dense, &probe[1].dense).unwrap();
    println!("semantic sanity: related={sim_rel:.4}, unrelated={sim_irrel:.4}");
    assert!(
        sim_rel > sim_irrel + 0.25,
        "expected strong separation: related={sim_rel}, unrelated={sim_irrel}"
    );
}
