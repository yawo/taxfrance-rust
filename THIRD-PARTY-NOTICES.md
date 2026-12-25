# Third-Party Notices & Open-Data Attribution

This file records licensing and attribution requirements for the FrenchAdmin
Rust runtime (`rust/`), its pinned legal fixtures, and local ML model assets.

## Project License

- `frenchadmin` Rust workspace: **Apache-2.0** (see `Cargo.toml`).

## Public Legal Data Sources (Open Licence 2.0 / Etalab)

All French legal source corpora ingested by FrenchAdmin must retain provenance
(`source_url`, `source_digest`, `sha256`, `retrieved_at`, `license_id`) in
`source_artifact` and `source_provenance`.

| Corpus | Publisher | Source Feed | License | Fixtures / Notes |
|---|---|---|---|---|
| **LEGI** (Code général des impôts, annexes I–IV, LPF, CIBS, etc.) | Direction de l'information légale et administrative (DILA) | `https://echanges.dila.gouv.fr/OPENDATA/LEGI/` | [Open Licence 2.0 (Etalab)](https://www.etalab.gouv.fr/licence-ouverte-open-licence/) | `fixtures/legi/LEGIARTI000020194702.xml`, `fixtures/legi/LEGIARTI000006304057.xml` (see `fixtures/legi/ATTRIBUTION.md`) |
| **JADE** (Jurisprudence administrative — CE/CAA/TA) | DILA / Conseil d'État | `https://echanges.dila.gouv.fr/OPENDATA/JADE/` | [Open Licence 2.0 (Etalab)](https://www.etalab.gouv.fr/licence-ouverte-open-licence/) | `fixtures/jade/CETATEXT000054993130.xml`, `fixtures/jade/CETATEXT000054987858.xml` (see `fixtures/jade/README.md`) |
| **BOFiP-Impôts** (Doctrine fiscale administrative) | Direction générale des finances publiques (DGFiP) | `https://bofip.impots.gouv.fr/opendata` | Open Licence 2.0 (Etalab) — per document `dc:rights`: *"Accès libre - réutilisation soumise à licence"* | `fixtures/bofip/3891-PGP/`, `fixtures/bofip/117-PGP/` (see `fixtures/bofip/README.md`) |
| **Réponses ministérielles** (`rep_min`) | Assemblée nationale / Sénat | Operator-supplied JSON exports (`https://data.assemblee-nationale.fr/` / `https://data.senat.fr/`; no live fetcher bundled) | [Open Licence 2.0 (Etalab)](https://www.etalab.gouv.fr/licence-ouverte-open-licence/) | Schema in `fixtures/ext/README.md`; `opposable_l80a` set only from explicit `jo_publication_date`/`date_jo` |
| **Conventions fiscales bilatérales** (`convention_fiscale`) | DGFiP / DILA | Operator-supplied JSON exports (`https://www.impots.gouv.fr/les-conventions-internationales`; no live fetcher bundled) | [Open Licence 2.0 (Etalab)](https://www.etalab.gouv.fr/licence-ouverte-open-licence/) | Schema in `fixtures/ext/README.md` |
| **Cour de cassation — Judilibre** (`judilibre_cass`) | Cour de cassation | Operator-supplied JSON exports from Judilibre (`https://api.piste.gouv.fr/cassation/judilibre/v1.0/`; requires `PISTE_API_KEY` externally — no live fetcher bundled) | [Open Licence 2.0 (Etalab)](https://www.etalab.gouv.fr/licence-ouverte-open-licence/) | Local JSON import via `frenchadmin ingest-ext` |

**Attribution obligations under Etalab Open Licence 2.0:**
1. Mention the authorship/source of the information (DILA / DGFiP) and link to
   the original official source URL where practical.
2. Indicate the date of last update/retrieval (`retrieved_at` / `source_published_at`).
3. Do not imply official endorsement by DILA, DGFiP, or the French State.
4. Preserve raw source bytes verbatim in `ArtifactStore`; never present
   normalized/extracted text or model outputs as authentic consolidated law.

## Local ML Model Assets (Runtime-External, Not Bundled)

| Model | Upstream | Format | Verified Local SHA-256 | License |
|---|---|---|---|---|
| `gpahal/bge-m3-onnx-int8` (derived from `BAAI/bge-m3`) | Hugging Face Hub (cached locally; **never** auto-downloaded at runtime) | ONNX INT8 + `tokenizer.json` | `model_quantized.onnx`: `16de7ea1146ca427e14938ec3e9abfdcaff0e6ac76434cd693ac35d761250bcb`; `tokenizer.json`: `249df0778f236f6ece390de0de746838ef25b9d6954b68c2ee71249e0a9d8fd4` | MIT (verify upstream model card before redistribution) |

## Key Rust Runtime Crates

| Crate | Purpose | License |
|---|---|---|
| `axum`, `tokio`, `tower`, `tracing`, `tracing-subscriber` | HTTP server & async runtime | MIT |
| `tokio-postgres` | PostgreSQL prod adapter (no SQLite conflict) | MIT OR Apache-2.0 |
| `rusqlite` (bundled SQLite + FTS5) | SQLite dev adapter | MIT |
| `ort` (`2.0.0-rc.15`) | ONNX Runtime bindings | MIT OR Apache-2.0 |
| `tokenizers` (`0.23.2`) | Hugging Face tokenizer | Apache-2.0 |
| `quick-xml`, `scraper`, `ego-tree` | XML & HTML parsing | MIT / ISC |
| `sha2`, `md-5`, `hex`, `uuid`, `chrono`, `serde`, `toml`, `clap`, `anyhow`, `thiserror` | Hashing, IDs, dates, config, CLI | MIT OR Apache-2.0 |

Run `cargo metadata --format-version 1` or `cargo-license` before external
distribution to audit transitive dependencies.
