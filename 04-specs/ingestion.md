# Ingestion, content-addressed DAG and resume

## Purpose and interface

Discover, fetch, verify, extract and publish source artifacts without losing updates or duplicating downstream state after retries.

```rust
pub struct IngestPlan { pub corpus: Corpus, pub source_snapshot: Digest, pub stages: StageSet }
pub struct ArtifactNode { pub source_key: String, pub sha256: Digest, pub bytes: u64, pub media_type: String }
pub struct JobHandle { pub run_id: Uuid }

pub trait IngestService {
    async fn plan(&self, request: IngestRequest) -> Result<IngestPlan, IngestError>;
    async fn start(&self, plan: IngestPlan) -> Result<JobHandle, IngestError>;
    async fn resume(&self, run_id: Uuid) -> Result<JobHandle, IngestError>;
    async fn cancel(&self, run_id: Uuid) -> Result<(), IngestError>;
    async fn status(&self, run_id: Uuid) -> Result<JobStatus, IngestError>;
}
```

## Current Python baseline (immutable parity evidence)

`[INFERRED: `download_and_processing/download_files.py`, `smart_process_tax.sh`, `files_processing.py`, `utils/checkpoint_manager.py`, `utils/perf_telemetry.py`]` Current ingestion is file-system/script oriented, not a content-addressed DAG:

- `download_files.py` lists remote feeds, downloads into `data/unprocessed/{legi,jade,bofip}`, uses a history/cursor JSON and string filename checks, and has the BOFiP incremental filename-vs-dictionary and semicolon-CSV fragilities noted in [the audit](../00-audit.md). There is no raw artifact registry, checksum verification of the listing itself or immutable source snapshot table.
- `process_data()` runs `smart_process_tax.sh` once per Python process (`_SMART_PROCESS_HAS_RUN`). The script expands `.tar.gz` (LEGI/JADE) or `.tgz` (BOFiP) under `data/experimental`, deletes each archive with `rm -f`, selects LEGI `LEGI*.xml` matching the seven fixed `LEGITEXT` IDs and JADE `CETA*.xml` matching `SCT [^>]*?>19-` with `rg` + `cp --update=none`, and moves the complete BOFiP work directory into `data/selected/bofip/`. Reference-copy and cleanup steps are commented out; repeated runs depend on already-selected files or a fresh download.
- `files_processing.py` processes `data/selected/<source>` directly. DILA files are sorted and checkpointed by integer index in JSON; each XML file is removed in `finally` even when parsing raises. BOFiP archive processing checkpoints document index, removes a successful archive, and selected-folder processing leaves files in place. Current counters/stage timings are written as JSON under `data/perf_reports`; 34 historical April 2026 captures exist (one empty, mixed embedding models/errors), not a pinned benchmark.

Target behavior below intentionally reverses destructive archive/file deletion: source bytes and raw members are retained, conservative (not destructive) rename, and every stage is content-addressed and resumable. Comparison tests may run Python on copies of fixtures and must record the current filter/checkpoint behavior as a parity diff, never copy its deletion semantics.

## Storage (both profiles)

The DDL below is the target schema; current Python has no `source_artifact`, `pipeline_node` or `source_generation` equivalent (see [corpus-storage](corpus-storage.md) for current tables).

PostgreSQL and SQLite use the same logical records; adapt UUID/time/JSON types as listed in `04-specs/README.md`.

```sql
CREATE TABLE source_artifact (
  artifact_id TEXT PRIMARY KEY,
  corpus TEXT NOT NULL,
  source_key TEXT NOT NULL,
  source_url TEXT NOT NULL,
  source_digest TEXT,
  sha256 TEXT NOT NULL,
  byte_length BIGINT NOT NULL,
  retrieved_at TEXT NOT NULL,
  source_published_at TEXT,
  license_id TEXT NOT NULL,
  local_path TEXT NOT NULL,
  UNIQUE(corpus, source_key, sha256)
);
CREATE TABLE pipeline_node (
  node_key TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  stage TEXT NOT NULL,
  input_digest TEXT NOT NULL,
  transform_version TEXT NOT NULL,
  config_digest TEXT NOT NULL,
  dependency_fingerprint TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('planned','running','succeeded','failed','skipped')),
  output_digest TEXT,
  attempt INTEGER NOT NULL DEFAULT 0,
  lease_until TEXT,
  error_code TEXT,
  started_at TEXT,
  finished_at TEXT
);
CREATE INDEX pipeline_node_run_state ON pipeline_node(run_id, state);
CREATE TABLE source_generation (
  generation_id TEXT PRIMARY KEY,
  corpus TEXT NOT NULL,
  manifest_digest TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('building','validated','active','retired','failed')),
  created_at TEXT NOT NULL,
  activated_at TEXT
);
```

SQLite uses `BEGIN IMMEDIATE` for promotion; PostgreSQL uses a transaction and advisory lock on `(corpus, generation)`. Large artifacts are files/content-addressed blobs, not giant SQL rows; metadata and digests are transactional.

## Algorithm

1. Fetch feed/listing and persist its exact raw bytes and digest.
2. Normalize each artifact reference and compute a stable source key; don't use list position as identity.
3. Stream download to a temporary file with size cap and timeout. Verify MD5 when source publishes it, then compute SHA-256 and atomically publish to content-addressed storage.
4. Expand archives with entry count, total decompressed bytes, nesting, path traversal and compression-ratio limits. Store member digest and normalized safe path.
5. Create one DAG node per transform and immutable input. Process ready nodes with bounded worker pools.
6. Store parse/validation failures in quarantine, including member digest and structured path, never silently skip.
7. Build new corpus generation and indexes in staging; validate counts, links, version overlap and fixture checks; then atomically switch active generation.
8. Reconcile stock vs deltas by typed IDs and source version; missing from listing is not deletion unless a complete stock/explicit tombstone proves it.

Implement archive readers in-process using `zip` for ZIP, `flate2` for gzip and `tar` for TAR. Do not spawn a shell with archive-controlled member names. These synchronous parsers run on a bounded blocking worker pool and stream entries into digest-verified member files. Enable only compression methods demonstrated by pinned official feed fixtures; reject unsupported methods with a clear quarantine code instead of silently shelling out to another tool.

## Configuration and failure behavior

Config includes per-source allowlisted hosts, bytes/s, timeout, retry/backoff, maximum archive expansion, worker counts, batch size, retention, checksum policy, and whether to accept a source without checksum. Production refuses unpinned feed manifests for “reproduce” commands. Retention defaults keep raw artifacts, parsed members and selected-member inventory content-addressed; removing an archive before all dependent nodes are complete is forbidden.

| Failure | Handling |
|---|---|
| Network timeout/429/5xx | bounded retry with jitter; retain feed cursor and partial download metadata |
| Digest mismatch | quarantine artifact, fail generation; never parse it |
| Disk full | stop scheduling; preserve completed nodes, clean only orphan temp files |
| Malformed member | quarantine member, continue only if policy says partial generation allowed; summary reports it |
| Process crash | reclaim expired node leases; rerun content-addressed node, verify identical output |
| Changed transform/version | create new node keys and generation; no in-place overwrite |
| Interrupted promotion | transaction leaves old active generation; recovery can retry promotion |

## Performance and observability

Budget by measured artifact sizes, not fixed counts. Enforce max resident queue bytes; use streaming archives and bounded channel capacity. Track discovery/download/extract/parse stage throughput, bytes and expansion ratio, retries, checksum failures, time-to-resume, dedup hits, generation build duration, quarantine count and active-generation switch.

## Test plan

- Unit: stable keys, digest construction, retry classification, atomic promotion.
- Property/fuzz: path traversal names, ZIP/TAR headers, nested compression, huge metadata, corrupt checksums.
- Golden: listing and manifest snapshots for each corpus, including empty flux, quoted CSV, BOFiP incremental no-flux/stock transitions, reordered feeds, and current `smart_process_tax.sh` selection fixtures (fixed LEGI IDs, JADE `SCT` marker, whole BOFiP directory).
- Conformance: same DAG state behavior against SQLite and PostgreSQL.
- Fault injection: kill after download, extract, parse, DB commit and before promotion; resume and assert one active generation. Assert archives/raw members survive aborted and successful nodes, and a previously failed member is quarantined rather than deleted.
- Differential: Python vs Rust artifact/member inventory on pinned subset; report extra/missing artifacts, source IDs, normalized fields and chunk outputs. Explicitly classify current destructive archive deletion, once-per-process preprocessing and integer-index checkpoint behavior as retired behavior, not regressions.
