# Phase 3 — reproducible subset strategy

## Decision

[DECISION] Build subsets from a versioned seed manifest against a pinned source snapshot. Start with tax-topic seeds and deterministic closure, then add a controlled distractor pool. Subset membership is the closure result plus explicit reasons, not a hand-maintained directory. This keeps references, BOFiP commentary, decisions, and relevant historical versions connected.

## Current Python baseline and gap

`[INFERRED: `download_and_processing/smart_process_tax.sh`, `files_processing.py`, `main.py`]` Current Python has no subset manifest, closure command, distractor generator or committed golden suite. Its only “subset” is the preprocessing script’s static filter: LEGI `LEGI*.xml` matching the seven hard-coded `LEGITEXT` IDs for CGI/Annexes I–IV/LPF/CIBS, JADE `CETA*.xml` matching `SCT [^>]*?>19-`, and the entire BOFiP work directory moved to `data/selected/bofip`. It deletes source archives and processes selected folders in place, so the selection is neither versioned in a manifest nor reconstructible from recorded decisions alone. Target parity runs may use frozen copies of those selected files as an input snapshot, but must record their source artifact digests and treat the missing manifest, closure and historical-version selection as gaps to fill, not as behavior to preserve.

## Three tiers

| Tier | Target | Contents | Runtime target |
|---|---|---|---|
| `tiny` | CI and parser changes | 3–10 seed articles, all versions for those IDs, one BOFiP reference chain each, a few JADE decisions, malformed/edge fixtures and distractors | Seconds for parse/resolve; no model required or tiny cached vectors |
| `medium` | Local development and retrieval evaluation | One coherent IR/TVA/IS slice, closure depth 2, linked BOFiP and decisions, historical versions and 3–5x distractor chunks | Minutes on CPU for parsing; model embedding may be cached or separately budgeted |
| `full` | Production | Approved scope stock and deltas, all source-provided versions, relations and index generation | Measured independently; full model pass may be hours/days |

Targets are budgets to validate, not timing guarantees without sample data/hardware.

## Manifest

```toml
schema = "frenchadmin.subset/v1"
name = "ir-real-estate-core"
as_of = 2026-12-21

[source_snapshot]
legi = "sha256:..."
bofip = "sha256:..."
jade = "sha256:..."

[[seed_entities]]
corpus = "legi"
source_id = "LEGIARTI..."
reason = "golden-topic-seed"

[closure]
max_depth = 2
relation_types = ["CITES", "MODIFIES", "REPEALS", "COMMENTS", "APPLIES", "INTERPRETS"]
include_all_versions = true
include_range_members = true
include_relative_resolution_anchor = true

[linked_content]
bofip = "all-published-versions-for-reached-articles"
jade = "decisions-with-explicit-reached-article-citation"

[distractors]
count_per_positive = 4
strategies = ["same-number-other-code", "adjacent-tax-domain", "lexical-near-miss", "no-match"]

[goldens]
references = "tests/fixtures/references-v1.jsonl"
retrieval = "tests/fixtures/retrieval-v1.jsonl"
```

Every output carries the manifest digest, source snapshot digest, transform versions and deterministic ordering rule. Missing source IDs fail unless the manifest explicitly marks them optional with a reason.

## Closure algorithm

1. Resolve each seed by typed source ID. If only a display number is given, fail and ask for an ID rather than choosing an ambiguous article.
2. Expand explicit legal edges breadth-first up to `max_depth`, in `(depth, relation kind, source ID, target ID)` order.
3. Add all versions of reached LEGI documents needed for effective-date tests, including predecessor/successor when source links expose renumbering or codification.
4. Add BOFiP versions whose explicit reference edges reach selected LEGI IDs. Keep document publication dates and source relation direction.
5. Add JADE decisions with explicit resolved references to selected legal IDs; include source selected metadata and decision body. Include a small sampled set of same-domain decisions that do not cite seeds for retrieval distractors.
6. Add complete controlled ranges and the discourse anchor for relative references. If the range is over cap, preserve mention and endpoints and mark `range_truncated`.
7. Add distractors using the selected strategies, with deterministic hash ranking from the snapshot digest. Do not randomly sample at runtime.
8. Emit an adjacency manifest and validate every selected edge endpoint exists or is typed external.

## Edge cases and golden fixtures

- Current and historical article versions with a known effective-date boundary.
- A half-open tax period that crosses an amendment boundary and must return ordered legal-version segments rather than one endpoint-selected version.
- Repealed and renumbered provision, plus a codification/concordance edge.
- Ambiguous same-number article in two codes and a hard negative.
- Range `150 U à 150 UC`, single-letter suffixes and range cap behavior.
- Relative `le même article`, `au premier alinéa`, and `ci-dessus` with valid and invalid anchors.
- BOFiP paragraph citing an old and current article version; doctrine publication date distinct from applicable law date.
- JADE decision with `ANA` and full body to catch body-loss regression.
- Malformed XML member, missing date, duplicated artifact, reordered feed entries and interrupted write/resume.
- External EU/treaty reference that remains unresolved locally.

Each golden record includes source URL/ID, artifact digest, license attribution where needed, expected normalized fields, reference spans/targets, temporal result, and expected answer citations. Keep text snippets minimal and do not commit full dumps. `[VERIFIED, 2026-12-21; official dataset and DILA metadata]` LEGI, JADE and BOFiP metadata name Open Licence 2.0. Preserve attribution and original source URLs with every fixture; see [DILA LEGI](https://echanges.dila.gouv.fr/OPENDATA/LEGI/DILA_LEGI_Presentation_20170824.pdf), [JADE](https://www.data.gouv.fr/datasets/jade), and [BOFiP dataset](https://www.data.gouv.fr/datasets/bulletin-officiel-des-finances-publiques-impots).

## CLI contract

```text
rust subset build --manifest subsets/ir-real-estate-core.toml --out state/subsets/ir-core
rust subset verify --path state/subsets/ir-core --strict
rust subset diff --left subsets/ir-core-v1.json --right subsets/ir-core-v2.json
rust subset explain --entity LEGIARTI... --manifest subsets/ir-real-estate-core.toml
```

`build` is idempotent and writes to a staging directory. `verify --strict` checks source snapshot pins, deterministic digest, typed identity uniqueness, referential integrity, temporal conflicts, closure completeness, expected distractor counts, and golden fixture references. It prints a machine-readable JSON report plus a concise human summary. A subset can be rebuilt from source artifact hashes without network access if the artifact cache is present.

## Integrity invariants

- Every selected mention’s source unit exists; every resolved internal target exists in the subset or is explicitly recorded as `closure_cut`.
- Edges preserve direction, kind, evidence mention and source provenance.
- Historical versions are not silently replaced by current records.
- All chunks derive from one canonical text fingerprint and one chunker revision.
- Changing the source snapshot, seeds, closure rules, transform version or distractor algorithm changes the output fingerprint.
- Tiny tier should avoid heavyweight embedding downloads; model-dependent tests use pinned cached artifacts and are a separate optional job.
