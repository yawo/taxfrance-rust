# ML / Decider Promotion Gate & Dataset Schema

The FrenchAdmin Rust runtime enforces **safe deterministic defaults** (`RuleOnlyDecider`,
`evidence_pack_no_generator`). No Jev-compatible model or local prose generator
may be promoted until a **human-adjudicated, held-out French legal labelled
dataset** passes the provisional v1 floors enforced by
`frenchadmin_decider::evaluate_target_relation_gate`.

## Provisional v1 Floors

| Metric | Required Floor | Rationale |
|---|---|---|
| Precision at threshold | `>= 0.99` | Legal cross-reference auto-accept must rarely invent wrong citations |
| One-sided 95% Wilson LCB | `>= 0.97` | Guards against small-sample variance (requires >= ~120 accepted with 0 errors, or >= ~300 with 1 error) |
| Expected Calibration Error (ECE, 10 bins) | `<= 0.05` | Probabilities must be calibrated before thresholding |

## Labelled Evaluation File Format (JSONL)

Create a held-out file (e.g., `eval/decider-labels.jsonl`), one JSON object per line:

```json
{"probability": 0.994, "correct": true}
{"probability": 0.981, "correct": true}
{"probability": 0.720, "correct": false}
```

Do **not** populate this file with synthetic or unreviewed model outputs. Every
row must come from a real French tax law mention adjudicated by a qualified
reviewer (with `input_digest`, `mention_id`, and `reviewer_id` tracked in your
private annotation log / `review_event` table).

## Running the Gate

```bash
frenchadmin eval decider \
  --samples eval/decider-labels.jsonl \
  --threshold 0.95 \
  --out state/decider-gate-report.json
```

Exit code is `0` when `approved = true`, and non-zero if any floor fails.

## BGE-M3 FP32/FP16 vs INT8 Decision

- Local `gpahal/bge-m3-onnx-int8` is already verified against Python
  `onnxruntime 1.26.0`: **100% exact token-ID match**, cosine `0.9846`
  (Python `opt=ALL` vs `opt=DISABLE` alone is `0.9862`).
- Only download FP32 or FP16 BGE-M3 ONNX weights if your retrieval evaluation
  requires `< 1e-4` cross-runtime cosine parity with Python PyTorch/ORT.
