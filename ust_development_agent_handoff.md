# Agent handoff: FrenchAdmin Rust implementation

## Purpose and provenance

This handoff summarizes the attached `session-0a0986ba-586f-4700-98ee-8ec0d54efa02.md`, a very large development transcript titled **Rust version development**, covering December 22–25, 2026. The original transcript is ~793,000 lines and ends **mid-investigation**, not with a final completion report. Treat the live repository as authoritative for actual implementation and test status.

## User's intent and working style

- Original request: **“start the dev of the Rust version. @README.md”**.
- Subsequent requests were brief: “review”, “fix them”, “continue”, “attack next”, “go next M2”. The user expects the coding agent to proactively implement the next milestone, review its own work, fix findings, test, and report concise progress rather than repeatedly ask what to do.
- Work in `/home/yawo/code/frenchadmin`, with the Rust workspace at `/home/yawo/code/frenchadmin/rust`.
- Consult repository `README.md`, specs, milestone notes and existing code before changing anything. Do not assume the session transcript's last snapshot still matches disk.

## Project overview

FrenchAdmin has an existing Python pipeline for French legal/tax data. The Rust version is being developed with explicit provenance, deterministic identities, secure ingestion, SQLite persistence/search, and measurable comparison against the Python implementation. Three corpora are in scope:

1. **LEGI**: French legislation articles.
2. **JADE**: administrative court decisions.
3. **BOFiP**: French tax guidance documents, with XML metadata plus HTML body.

The Rust workspace has crates for domain, parser, corpus ingestion, configuration, SQLite store, pipeline, CLI and, by the late session, parity evaluation. Confirm exact workspace members from `rust/Cargo.toml`.

## Established milestone progress

### M1: ingestion and integrity foundation

Earlier work established core Rust ingestion, archive handling, storage, pipeline identity/fingerprints, backup validation, and LEGI parsing. A later M1 close-out explicitly reported:

- `artifact_edge.created_at` was added to database fingerprint and artifact manifest digest calculations.
- Backup validation was hardened to reject invalid RFC3339 edge timestamps, unknown relations, self-edges and graph cycles (iterative DFS).
- Regression tests were added; other lower-priority audit findings were recorded as debt in `coding-sessions/M2.md`.
- The session called this the **M1 close-out**. Verify tests and repository status rather than taking it on faith.

### M2: additional corpus adapters

**JADE:**
- Authentic Conseil d'État XML fixtures were obtained from a DILA JADE daily delta; provenance recorded under `fixtures/jade/README.md`.
- `crates/parser/src/jade.rs` was implemented and tested.
- Crucial semantics: `ANA` abstract and `BLOC_TEXTUEL/CONTENU` body are separate units; a body must not be lost or replaced by the abstract. Missing body has an explicit warning. `DATE_DEC` is a publication date, **not** an invented validity interval.
- Corpus-aware pipeline transform version `parse-jade/m2.0`; end-to-end ingest and FTS search were reported working.

**BOFiP:**
- Authentic `document.xml` + `data.html` fixtures (`3891-PGP`, `117-PGP`) were taken from an official flux archive, with provenance/hash recorded under `fixtures/bofip/README.md`.
- `crates/parser/src/bofip.rs` implemented XML namespace handling, identifiers, taxonomy/subjects, relations, HTML extraction, and metadata.
- Relation values use strict `Nature:Identifier` parsing; malformed relations warn rather than crash or silently disappear. Preserve relation type and direction.
- HTML extraction skips `head`, `script`, and `style`; preserves inline text spacing and treats link targets as validated metadata.
- `dc:date` is a publication date, not a validity interval; body HTML hash contributes to version identity.
- Pipeline `parse-bofip/m2.0` pairs sibling metadata/body files for both direct-file and archive ingestion. Missing HTML is quarantined.
- Archive handling was fixed to accept repeated directory entries idempotently while still rejecting file/directory collisions.
- The transcript reported **41 parser tests** at the time of BOFiP completion and an end-to-end real-feed ingest. These counts are historical, not a claim about the current tree.

## Current / latest work: Python ↔ Rust parity evaluation

After BOFiP, work moved to a **parity harness** that compares the existing Python processing behavior with Rust output on a pinned golden fixture set.

Files and components visibly present in the late transcript:

- `rust/parity/python_capture.py`: drives actual Python processing paths and emits a normalized capture, rather than inventing Python output.
- `rust/parity/manifest.toml`: pinned golden corpus cases, reportedly two each for LEGI, JADE and BOFiP.
- `rust/crates/parity/src/manifest.rs`: manifest model/validation.
- `rust/crates/parity/src/compare.rs`: parity comparison and difference classification logic.
- CLI commands planned or discussed:
  - `frenchadmin eval capture --manifest ... --out ...`
  - `frenchadmin eval parity --manifest ... --python-run ... --rust-run ... --out report.json`
  - `--require-clean` to make unacceptable differences fail the command.
- Specification: `rust/04-specs/parity-evaluation.md` (verify path).

Comparison dimensions discussed in the transcript include source/document IDs, chunk IDs, nature/kind, parent/category, ministry, status, title, dates, text/body, relations and metadata. **Do not demand literal equality where Rust intentionally fixes Python defects or uses a new versioned identity scheme.** The comparison must classify differences (e.g. intended change, regression, unclassified) with explicit justifications.

Known deliberate differences:

- Rust chunk identifiers use a SHA-256-derived scheme instead of Python's historical IDs; this should be an explicitly registered expected change, not an unexplained regression.
- JADE Rust preserves decision body separately from `ANA`, whereas Python's behavior may omit body.
- BOFiP Rust preserves relation nature/direction that Python may lose or mangle.
- Titles and source ID extraction can differ due to selection/fallback semantics; verify on golden cases, do not auto-waive.

**Important: transcript ends in the middle of parity implementation/review.** The final messages inspect `crates/parity/src/compare.rs`, `crates/parser/src/legi.rs`, and Python `download_and_processing/files_processing.py`, especially LEGI parsing edge cases. There is no reliable final 'all tests pass' or completed parity sign-off at the end of the provided record. The last visible material is a long LEGI parser test listing, not an agent conclusion.

## Recommended immediate actions for successor agent

1. Inspect repository state and changes:
   ```bash
   cd /home/yawo/code/frenchadmin
   git status --short
   git log -5 --oneline
   cd rust
   cat Cargo.toml
   ```
2. Read `README.md`, milestone notes (`coding-sessions/M2.md`), `04-specs/parity-evaluation.md`, `parity/manifest.toml`, `parity/python_capture.py`, and `crates/parity/src/{manifest,compare}.rs`; inspect CLI wiring.
3. Run formatting, lint and tests for the workspace (`cargo fmt --check`, `cargo test --workspace`, `cargo clippy --workspace --all-targets`, adapting flags to repository policy). Record actual failures.
4. Execute Python golden capture and Rust capture/parity commands **using CLI help and repo instructions to confirm exact syntax**. Check that the golden fixtures are real, reproducible, and source-hash-pinned.
5. Inspect any unclassified/regression diffs and fix actual parser/capture bugs. In particular scrutinize LEGI XML title/metadata extraction, date/validity semantics, entity handling, text boundaries, and limit tests; JADE abstract/body separation; BOFiP relation and HTML handling.
6. Check parity comparison for false positives, false negatives, deterministic ordering, missing/extra document handling, duplicate IDs, and incomplete registrations. Avoid blanket expected-change waivers.
7. Add targeted regression tests, rerun end-to-end evaluation, update milestone documentation and report **what is done, what remains, and verified command outcomes**.

## Guardrails and pitfalls

- Preserve the explicit distinction between **publication date** and **validity interval**; unknown validity is preferable to guessed dates.
- Never silently discard a missing JADE body, malformed BOFiP relation, or orphaned BOFiP HTML/XML partner.
- Protect provenance, determinism, stable source identity, archive safety, and backup integrity.
- Use authentic fixtures where the specs call for them; document source and hashes.
- Do not confuse transcript shell output with current repository state. Several transcript commands ran in the wrong working directory and failed until explicit `workdir` was set.
- Do not assume the parity harness is finished. Verify by reading code and running it.

## Suggested first message from next agent

“I’m resuming the FrenchAdmin Rust work at the M2 Python/Rust parity-evaluation stage. I’ll inspect the current tree, run the workspace checks and golden parity captures, then address the first verified gaps. I’ll preserve the documented intentional differences and report actual test results.”
