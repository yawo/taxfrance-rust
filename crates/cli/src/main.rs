use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, NaiveDate, Utc};
use clap::{ArgGroup, Parser, Subcommand};
use frenchadmin_config::{AppConfig, Profile};
use frenchadmin_corpus_dila::ArtifactStore;
use frenchadmin_domain::{Corpus, Sha256Digest};
use frenchadmin_parser::ChunkSpec;
use frenchadmin_pipeline::{
    ArchiveIngestReport, IngestReport, IngestRequest, IngestService, IngestSettings,
};
use frenchadmin_server::store::AppStore;
use frenchadmin_store_postgres::PostgresStore;
use frenchadmin_store_sqlite::{BackupReport, SqliteStore, restore_database};
use serde_json::json;

const DEFAULT_DB: &str = "./state/frenchadmin.sqlite3";

#[derive(Debug, Parser)]
#[command(
    name = "frenchadmin",
    version,
    about = "Local French legal corpus runtime (Rust M1 canonical corpus and safety)"
)]
struct Cli {
    /// Optional TOML configuration file.
    #[arg(long, global = true, env = "FRENCHADMIN_CONFIG")]
    config: Option<PathBuf>,

    /// SQLite database path (overrides configuration).
    #[arg(long, global = true, env = "FRENCHADMIN_DB")]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create or migrate the SQLite schema.
    Init,
    /// Ingest one source member or a TAR.GZ archive into the canonical store.
    Ingest(IngestArgs),
    /// Show database and corpus counts.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Search the local lexical index.
    Search(SearchArgs),
    /// Serve the local HTTP API and source inspector.
    Serve(ServeArgs),
    /// Check schema, integrity, FTS and privacy posture.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Validate or display configuration.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Database maintenance commands.
    Db {
        #[command(subcommand)]
        command: DbCommand,
    },
    /// Parser/chunker parity evaluation commands.
    Eval {
        #[command(subcommand)]
        command: EvalCommand,
    },
    /// Run the local stdio MCP server (JSON-RPC 2.0).
    Mcp,
    /// Extract cross-reference mentions from a French legal text string or file.
    Crossref {
        /// Text to scan for legal references.
        #[arg(long)]
        text: String,
    },
    /// Inspect multi-hop relation graph neighborhoods.
    Graph {
        /// Comma-separated seed entity IDs.
        #[arg(long)]
        seeds: String,
        /// Maximum traversal depth (1..=4).
        #[arg(long, default_value_t = 1)]
        depth: u32,
        /// Optional facts date filter (YYYY-MM-DD).
        #[arg(long)]
        facts_date: Option<String>,
    },
    /// Extract and index official DILA/BOFiP links and prose cross-references into the store.
    CrossrefIndex {
        /// Only scan documents ingested since the last recorded `crossref-index` run (PostgreSQL).
        #[arg(long)]
        incremental: bool,
    },
    /// Deterministic seed-manifest subset builder, verifier and diff commands.
    Subset {
        #[command(subcommand)]
        command: SubsetCommand,
    },
    /// Local embedding model verification commands.
    Models {
        #[command(subcommand)]
        command: ModelsCommand,
    },
    /// Compute dense + sparse embeddings for unembedded chunks using a local ONNX model.
    Embed(EmbedArgs),
    /// Automated veille fiscale watchlists and delta checks.
    Watch {
        #[command(subcommand)]
        command: WatchCommand,
    },
    /// Versioned CGI-cited French tax calculators and échéancier fiscal.
    Calc {
        #[command(subcommand)]
        command: CalcCommand,
    },
    /// Ingest supplementary Open Licence 2.0 corpora (rep_min, convention_fiscale, judilibre_cass).
    IngestExt {
        #[arg(long)]
        corpus: String,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Incremental pipeline: ingest -> crossref-index -> optional embed -> watch diff.
    Sync(SyncArgs),
    /// Audit all legal citations in a local draft file against the corpus (never persisted).
    Audit {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        facts_date: Option<String>,
        #[arg(long, default_value = "md")]
        format: String,
    },
    /// Download official Open Licence 2.0 delta archives with SHA-256 verification.
    Fetch {
        /// Source: `dila-deltas`, `bofip`, or `judilibre` (requires PISTE_API_KEY).
        source: String,
        /// Explicit official HTTPS URL on an allowlisted domain.
        #[arg(long)]
        url: String,
        /// Destination directory (default: `state/downloads`).
        #[arg(long, default_value = "state/downloads")]
        out: PathBuf,
        /// Local filename to save under `--out`.
        #[arg(long)]
        filename: String,
        /// Optional expected SHA-256 hex checksum.
        #[arg(long)]
        sha256: Option<String>,
        /// Maximum allowed bytes (default: 512 MiB).
        #[arg(long, default_value_t = frenchadmin_pipeline::fetch::DEFAULT_MAX_DOWNLOAD_BYTES)]
        max_bytes: u64,
    },
}

#[derive(Debug, Subcommand)]
enum WatchCommand {
    /// List configured watchlist rules.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Add a watchlist rule (`entity`, `bofip_series`, or `keyword`).
    Add {
        #[arg(long)]
        kind: String,
        #[arg(long)]
        pattern: String,
        #[arg(long, default_value = "")]
        label: String,
    },
    /// Remove a watchlist rule by ID.
    Remove { watch_id: String },
    /// Report documents matching configured watchlists (optionally since a run ID).
    Diff {
        #[arg(long)]
        since_run_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Generate a veille fiscale digest (Atom 1.0 XML, Markdown, or HTML) with inline diff previews.
    Digest {
        #[arg(long)]
        since_run_id: Option<String>,
        #[arg(long, default_value = "md")]
        format: String,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Include private affected dossier titles (local CLI only; never use for shared Atom feeds).
        #[arg(long)]
        include_dossiers: bool,
    },
}

#[derive(Debug, Subcommand)]
enum CalcCommand {
    /// Progressive income tax (barème IR 2026 / revenus 2025).
    Ir {
        #[arg(long)]
        income: f64,
        #[arg(long, default_value_t = 1.0)]
        parts: f64,
        #[arg(long, default_value_t = 2026)]
        year: u32,
    },
    /// Corporate tax PME reduced rate (15% up to 42 500 €, 25% above).
    Is {
        #[arg(long)]
        profit: f64,
        #[arg(long)]
        turnover: f64,
        #[arg(long, default_value_t = true)]
        owned_75pct: bool,
        #[arg(long, default_value_t = true)]
        capital_paid: bool,
        #[arg(long, default_value_t = 2026)]
        year: u32,
    },
    /// VAT small-business exemption check (franchise en base TVA).
    Tva {
        #[arg(long, default_value = "services_bic")]
        activity: String,
        #[arg(long)]
        ca_n1: f64,
        #[arg(long)]
        ca_n: f64,
        #[arg(long, default_value_t = 2026)]
        year: u32,
    },
    /// Micro-BIC / Micro-BNC eligibility & abatement.
    Micro {
        #[arg(long, default_value = "liberale_bnc")]
        activity: String,
        #[arg(long)]
        turnover: f64,
        #[arg(long, default_value_t = 2026)]
        year: u32,
    },
    /// Compare PFU (flat tax) vs progressive scale with 40% dividend abatement.
    Pfu {
        #[arg(long)]
        dividend: f64,
        #[arg(long, default_value_t = 0.30)]
        marginal_ir: f64,
        #[arg(long, default_value_t = 2026)]
        year: u32,
    },
    /// Recurring business tax calendar (échéancier fiscal).
    Calendar {
        #[arg(long)]
        regime: Option<String>,
        #[arg(long, default_value = "json")]
        format: String,
        #[arg(long, default_value_t = 2026)]
        year: i32,
    },
    /// Complete IR 2026 (décote, plafonnement QF, CEHR).
    IrComplete {
        #[arg(long)]
        income: f64,
        #[arg(long, default_value_t = 1.0)]
        parts: f64,
        #[arg(long)]
        couple: bool,
        #[arg(long)]
        rfr: Option<f64>,
        #[arg(long, default_value_t = 2026)]
        year: u32,
    },
    /// TVA régime réel simplifié (CA12) installments: 55% July / 40% December (CGI art. 287).
    TvaAcomptes {
        #[arg(long)]
        tva_n1: f64,
    },
    /// Side-by-side Micro vs EURL (IS) vs SASU (IS) with explicit editable social rates.
    Structure {
        #[arg(long)]
        turnover: f64,
        #[arg(long, default_value_t = 0.0)]
        expenses: f64,
        #[arg(long, default_value = "liberale_bnc")]
        activity: String,
        #[arg(long, default_value_t = 0.246)]
        taux_micro_social: f64,
        #[arg(long, default_value_t = 0.45)]
        taux_tns: f64,
        #[arg(long, default_value_t = 0.42)]
        taux_patronales: f64,
        #[arg(long, default_value_t = 0.22)]
        taux_salariales: f64,
        #[arg(long, default_value_t = 0.5)]
        remuneration_share: f64,
        #[arg(long, default_value_t = 0.30)]
        marginal_ir: f64,
    },
    /// LPF droit de reprise / prescription deadline.
    Reprise {
        #[arg(long)]
        tax_type: String,
        #[arg(long)]
        tax_year: i32,
        #[arg(long)]
        occulte: bool,
        #[arg(long)]
        omission: bool,
    },
    /// LPF réclamation contentieuse deadline (R.* 196-1 / R.* 196-2).
    Reclamation {
        #[arg(long)]
        event_date: String,
        #[arg(long)]
        sursis: bool,
        #[arg(long)]
        local_tax: bool,
    },
    /// LPF proposition de rectification response deadline (art. L. 57).
    Rectification {
        #[arg(long)]
        received_date: String,
        #[arg(long, default_value = "contradictoire")]
        procedure: String,
        #[arg(long)]
        prorogation: bool,
    },
    /// CGI interest for late payment (art. 1727) & majorations (art. 1728/1729).
    Penalties {
        #[arg(long)]
        principal: f64,
        #[arg(long)]
        months: u32,
        #[arg(long)]
        spontaneous: bool,
        #[arg(long, default_value = "none")]
        majoration: String,
    },
}

#[derive(Debug, clap::Args)]
struct SyncArgs {
    #[arg(long, default_value = "legi", value_parser = parse_corpus)]
    corpus: Corpus,
    #[arg(long)]
    archive: PathBuf,
    #[arg(long)]
    sha256: Option<String>,
    #[arg(long)]
    allow_partial: bool,
    /// Keep only official French tax sources (LEGI: 7 tax codes CGI/Annexes I-IV/LPF/CIBS; JADE: `<SCT ...>19-`).
    #[arg(long)]
    tax_only: bool,
    #[arg(long)]
    model_dir: Option<PathBuf>,
    #[arg(long, default_value = "bge-m3-onnx-int8-ort2")]
    space_id: String,
    #[arg(long)]
    run_watch: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct EmbedArgs {
    /// Embedding provider: `onnx` (local default) or `vertex` (opt-in Google Cloud Vertex AI).
    #[arg(long, env = "FRENCHADMIN_EMBED_PROVIDER", default_value = "onnx")]
    embed_provider: String,
    /// GCP project ID for `--embed-provider vertex`.
    #[arg(long, env = "FRENCHADMIN_VERTEX_PROJECT")]
    vertex_project: Option<String>,
    /// GCP region for `--embed-provider vertex`.
    #[arg(
        long,
        env = "FRENCHADMIN_VERTEX_LOCATION",
        default_value = frenchadmin_server::vertex_embed::DEFAULT_VERTEX_LOCATION
    )]
    vertex_location: String,
    /// Vertex AI embedding model name for `--embed-provider vertex`.
    #[arg(
        long,
        env = "FRENCHADMIN_VERTEX_MODEL",
        default_value = frenchadmin_server::vertex_embed::DEFAULT_VERTEX_MODEL
    )]
    vertex_model: String,
    /// Directory containing `model_quantized.onnx` and `tokenizer.json`.
    #[arg(long)]
    model_dir: Option<PathBuf>,
    /// Explicit path to ONNX model file (overrides --model-dir).
    #[arg(long)]
    model: Option<PathBuf>,
    /// Explicit path to tokenizer.json file (overrides --model-dir).
    #[arg(long)]
    tokenizer: Option<PathBuf>,
    /// Embedding space identifier (defaults per provider).
    #[arg(long)]
    space_id: Option<String>,
    /// Model name recorded in embedding_space metadata.
    #[arg(long, default_value = "gpahal/bge-m3-onnx-int8")]
    model_name: String,
    /// Model revision recorded in embedding_space metadata.
    #[arg(long, default_value = "2b34e84df040034d4b9eabb62383a87c18955822")]
    model_revision: String,
    /// Optional pinned SHA-256 of the ONNX model file.
    #[arg(long)]
    expected_model_sha256: Option<String>,
    /// Optional pinned SHA-256 of tokenizer.json.
    #[arg(long)]
    expected_tokenizer_sha256: Option<String>,
    /// Number of chunks to embed per batch transaction.
    #[arg(long, default_value_t = 16)]
    batch_size: usize,
    /// Number of concurrent embedding requests per wave (for hosted providers like Vertex AI).
    #[arg(long, env = "FRENCHADMIN_EMBED_CONCURRENCY", default_value_t = 1)]
    concurrency: usize,
    /// Optional cap on chunks embedded in this run.
    #[arg(long)]
    max_chunks: Option<usize>,
    /// Mark the embedding space as `active` once all non-excluded chunks are embedded.
    #[arg(long)]
    activate: bool,
    /// Optional corpora to exclude from embedding (keep FTS-only, e.g. `--exclude-corpus jade`).
    #[arg(
        long,
        env = "FRENCHADMIN_EMBED_EXCLUDE_CORPORA",
        value_delimiter = ',',
        value_parser = parse_corpus
    )]
    exclude_corpus: Vec<Corpus>,
    /// Optional retrieval smoke-eval JSON file to gate `--activate` (e.g. `eval/retrieval-queries.json`).
    #[arg(long)]
    eval_queries: Option<PathBuf>,
    /// Minimum Recall@10 required by `--eval-queries` before marking space `active`.
    #[arg(long, default_value_t = 0.80)]
    min_recall: f64,
    /// Print JSON summary.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Subcommand)]
enum SubsetCommand {
    /// Build a deterministic subset JSON artifact from a manifest against the local DB.
    Build {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Verify a built subset artifact strictly.
    Verify {
        #[arg(long)]
        path: PathBuf,
    },
    /// Diff two built subset artifacts.
    Diff {
        #[arg(long)]
        left: PathBuf,
        #[arg(long)]
        right: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum ModelsCommand {
    /// Verify SHA-256 digests of local model and tokenizer files (no network calls).
    Verify {
        #[arg(long)]
        model: PathBuf,
        #[arg(long)]
        tokenizer: PathBuf,
        #[arg(long)]
        expected_model_sha256: Option<String>,
        #[arg(long)]
        expected_tokenizer_sha256: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum EvalCommand {
    /// Parse a pinned manifest with the Rust adapters and write a capture.
    Capture {
        /// Parity manifest TOML.
        #[arg(long)]
        manifest: PathBuf,
        /// Capture JSON destination.
        #[arg(long)]
        out: PathBuf,
    },
    /// Compare Python and Rust captures and write a classified parity report.
    Parity {
        /// Parity manifest TOML.
        #[arg(long)]
        manifest: PathBuf,
        /// Python differential capture JSON.
        #[arg(long)]
        python_run: PathBuf,
        /// Rust capture JSON (from `eval capture`).
        #[arg(long)]
        rust_run: PathBuf,
        /// Report JSON destination.
        #[arg(long)]
        out: PathBuf,
    },
    /// Evaluate a held-out labelled decider JSONL dataset against provisional v1 floors.
    Decider {
        /// JSONL file with `{"probability": 0.99, "correct": true}` per line.
        #[arg(long)]
        samples: PathBuf,
        /// Acceptance threshold in [0, 1].
        #[arg(long, default_value_t = 0.95)]
        threshold: f64,
        /// Report JSON destination.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    /// Parse and validate a TOML configuration file.
    Validate {
        /// Configuration file; defaults to the global --config path or defaults.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Print the effective configuration as TOML or JSON.
    Show {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, clap::Args)]
#[command(group(
    ArgGroup::new("source")
        .required(true)
        .multiple(false)
        .args(["file", "archive"])
))]
struct IngestArgs {
    /// Corpus adapter to use.
    #[arg(long, default_value = "legi", value_parser = parse_corpus)]
    corpus: Corpus,
    /// Source member to ingest.
    #[arg(long, value_name = "FILE")]
    file: Option<PathBuf>,
    /// Gzip-compressed TAR archive to extract and ingest.
    #[arg(long, value_name = "ARCHIVE")]
    archive: Option<PathBuf>,
    /// Source URL to record as provenance.
    #[arg(long)]
    source_url: Option<String>,
    /// License identifier to record with the source artifact.
    #[arg(long, default_value = "NOASSERTION")]
    license: String,
    /// Stable source key; defaults to the file name.
    #[arg(long)]
    source_key: Option<String>,
    /// Named source policy under `[sources.<name>]`; when omitted, a policy
    /// matching the source key or corpus is used if present.
    #[arg(long, value_name = "NAME")]
    source_name: Option<String>,
    /// Expected SHA-256 of the source file (hex, optionally prefixed sha256:).
    #[arg(long)]
    sha256: Option<String>,
    /// Expected published MD5 of the source file (hex, optionally prefixed md5:).
    #[arg(long)]
    md5: Option<String>,
    /// Source publication timestamp in RFC 3339 format.
    #[arg(long)]
    published_at: Option<String>,
    /// Accept an archive that contains quarantined member failures.
    #[arg(long)]
    allow_partial: bool,
    /// Keep only official French tax sources (LEGI: 7 tax codes CGI/Annexes I-IV/LPF/CIBS; JADE: `<SCT ...>19-`).
    #[arg(long)]
    tax_only: bool,
    /// Reclaim a running node after a forced stop.
    #[arg(long)]
    resume: bool,
    /// Print the full machine-readable report.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct SearchArgs {
    /// Search terms.
    query: String,
    /// Maximum number of hits.
    #[arg(long, default_value_t = 10)]
    limit: usize,
    /// Facts date for strict applicability filtering (YYYY-MM-DD).
    #[arg(long)]
    facts_date: Option<String>,
    /// Print machine-readable hits.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct ServeArgs {
    /// Bind address; defaults to configuration or 127.0.0.1:8080.
    #[arg(long)]
    addr: Option<SocketAddr>,
    /// Permit a non-loopback bind. Disabled by default for privacy.
    #[arg(long)]
    allow_remote: bool,
    /// Embedding provider: `onnx` (local default) or `vertex` (opt-in Google Cloud Vertex AI).
    #[arg(long, env = "FRENCHADMIN_EMBED_PROVIDER", default_value = "onnx")]
    embed_provider: String,
    /// GCP project ID for `--embed-provider vertex`.
    #[arg(long, env = "FRENCHADMIN_VERTEX_PROJECT")]
    vertex_project: Option<String>,
    /// GCP region for `--embed-provider vertex`.
    #[arg(
        long,
        env = "FRENCHADMIN_VERTEX_LOCATION",
        default_value = frenchadmin_server::vertex_embed::DEFAULT_VERTEX_LOCATION
    )]
    vertex_location: String,
    /// Vertex AI embedding model name for `--embed-provider vertex`.
    #[arg(
        long,
        env = "FRENCHADMIN_VERTEX_MODEL",
        default_value = frenchadmin_server::vertex_embed::DEFAULT_VERTEX_MODEL
    )]
    vertex_model: String,
    /// Optional directory containing `model_quantized.onnx` and `tokenizer.json` to enable hybrid RRF search.
    #[arg(long)]
    model_dir: Option<PathBuf>,
    /// Optional explicit path to ONNX model file.
    #[arg(long)]
    model: Option<PathBuf>,
    /// Optional explicit path to tokenizer.json file.
    #[arg(long)]
    tokenizer: Option<PathBuf>,
    /// Embedding space ID matching the active space in the database (defaults per provider).
    #[arg(long)]
    space_id: Option<String>,
}

#[derive(Debug, Subcommand)]
enum DbCommand {
    /// Create or migrate the schema.
    Migrate,
    /// Check schema and integrity.
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Write a verified online SQLite backup.
    Backup {
        /// Destination database file.
        #[arg(long, value_name = "FILE")]
        to: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Restore a verified backup into a new database file.
    Restore {
        /// Backup file to restore.
        #[arg(long, value_name = "FILE")]
        from: PathBuf,
        /// Destination database file.
        #[arg(long, value_name = "FILE")]
        to: PathBuf,
        /// Required expected SHA-256 of the backup file.
        #[arg(long)]
        sha256: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .compact()
        .init();

    if let Err(error) = run().await {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();

    if let Command::Config { command } = &cli.command {
        let path = match command {
            ConfigCommand::Validate { file } | ConfigCommand::Show { file, .. } => {
                file.clone().or_else(|| cli.config.clone())
            }
        };
        let config = match &path {
            Some(path) => AppConfig::load(path)
                .with_context(|| format!("validating configuration {}", path.display()))?,
            None => {
                let config = AppConfig::default();
                config
                    .validate()
                    .context("validating default configuration")?;
                config
            }
        };
        match command {
            ConfigCommand::Validate { .. } => {
                let source = path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "defaults".to_owned());
                println!(
                    "configuration valid: {source} · digest {}",
                    config.digest()?.to_hex()
                );
            }
            ConfigCommand::Show { json: true, .. } => {
                println!("{}", serde_json::to_string_pretty(&config.redacted())?);
            }
            ConfigCommand::Show { json: false, .. } => {
                print!("{}", config.redacted().to_toml()?);
            }
        }
        return Ok(());
    }

    if let Command::Eval { command } = &cli.command {
        match command {
            EvalCommand::Capture { manifest, out } => {
                let capture =
                    frenchadmin_parity::run_capture(manifest, out).with_context(|| {
                        format!("capturing Rust parity data for {}", manifest.display())
                    })?;
                println!(
                    "parity capture: {} document(s) · snapshot {} · chunker {} -> {}",
                    capture.documents.len(),
                    capture.source_snapshot,
                    capture.chunker_version,
                    out.display()
                );
            }
            EvalCommand::Parity {
                manifest,
                python_run,
                rust_run,
                out,
            } => {
                let report = frenchadmin_parity::run_parity(manifest, python_run, rust_run, out)
                    .with_context(|| {
                        format!("comparing parity captures for {}", manifest.display())
                    })?;
                println!("{}", frenchadmin_parity::render_summary(&report));
                if !report.gate.passed {
                    bail!(
                        "parity gate failed with {} failure(s); see {}",
                        report.gate.failures.len(),
                        out.display()
                    );
                }
                if !report.gate.promotion_ready {
                    eprintln!(
                        "promotion is not ready: see {} for unsigned expected changes or uncomparable inputs",
                        out.display()
                    );
                }
            }
            EvalCommand::Decider {
                samples,
                threshold,
                out,
            } => {
                let raw = std::fs::read_to_string(samples)
                    .with_context(|| format!("reading decider labels {}", samples.display()))?;
                let mut parsed: Vec<frenchadmin_decider::TaskEvalSample> = Vec::new();
                for (lineno, line) in raw.lines().enumerate() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let sample: frenchadmin_decider::TaskEvalSample = serde_json::from_str(trimmed)
                        .with_context(|| {
                            format!(
                                "invalid JSONL at line {} of {}",
                                lineno + 1,
                                samples.display()
                            )
                        })?;
                    parsed.push(sample);
                }
                let result = frenchadmin_decider::metrics::evaluate_target_relation_gate(
                    &parsed, *threshold,
                );
                if let Some(parent) = out.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)?;
                }
                let body = serde_json::to_string_pretty(&result)?;
                std::fs::write(out, &body)?;
                println!("{body}");
                if !result.approved {
                    bail!(
                        "decider promotion gate rejected: {}",
                        result.reasons.join("; ")
                    );
                }
            }
        }
        return Ok(());
    }

    if let Command::Models {
        command:
            ModelsCommand::Verify {
                model,
                tokenizer,
                expected_model_sha256,
                expected_tokenizer_sha256,
            },
    } = &cli.command
    {
        let model_sha = frenchadmin_embed_onnx::sha256_file(model)
            .map_err(|e| anyhow::anyhow!("model hash failed: {e}"))?;
        let tok_sha = frenchadmin_embed_onnx::sha256_file(tokenizer)
            .map_err(|e| anyhow::anyhow!("tokenizer hash failed: {e}"))?;
        if let Some(exp) = expected_model_sha256
            && !model_sha.eq_ignore_ascii_case(exp)
        {
            bail!("model SHA-256 mismatch: expected {exp}, got {model_sha}");
        }
        if let Some(exp) = expected_tokenizer_sha256
            && !tok_sha.eq_ignore_ascii_case(exp)
        {
            bail!("tokenizer SHA-256 mismatch: expected {exp}, got {tok_sha}");
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "model_sha256": model_sha,
                "tokenizer_sha256": tok_sha,
                "network_calls": 0
            }))?
        );
        return Ok(());
    }

    if let Command::Subset {
        command: SubsetCommand::Verify { path },
    } = &cli.command
    {
        let artifact: frenchadmin_subset::SubsetBuildArtifact =
            serde_json::from_str(&std::fs::read_to_string(path)?)?;
        let report = frenchadmin_subset::verify_subset(&artifact);
        println!("{}", serde_json::to_string_pretty(&report)?);
        if !report.valid {
            bail!(
                "subset verification failed with {} error(s)",
                report.errors.len()
            );
        }
        return Ok(());
    }

    if let Command::Subset {
        command: SubsetCommand::Diff { left, right },
    } = &cli.command
    {
        let l: frenchadmin_subset::SubsetBuildArtifact =
            serde_json::from_str(&std::fs::read_to_string(left)?)?;
        let r: frenchadmin_subset::SubsetBuildArtifact =
            serde_json::from_str(&std::fs::read_to_string(right)?)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&frenchadmin_subset::diff_subsets(&l, &r))?
        );
        return Ok(());
    }

    let (config, config_path) = load_config(&cli)?;
    let is_prod = config.storage.profile == Profile::Prod;
    let db = cli
        .db
        .clone()
        .or_else(|| config.storage.sqlite_path.clone())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DB));

    match cli.command {
        Command::Config { .. }
        | Command::Eval { .. }
        | Command::Models { .. }
        | Command::Subset {
            command: SubsetCommand::Verify { .. } | SubsetCommand::Diff { .. },
        } => {
            unreachable!("handled above")
        }
        Command::Init => {
            let artifact_store = ArtifactStore::new(&config.storage.artifact_dir);
            artifact_store.ensure_layout().with_context(|| {
                format!(
                    "creating artifact directory {}",
                    config.storage.artifact_dir.display()
                )
            })?;
            if is_prod {
                let pg = connect_pg(&config).await?;
                let ver = pg.migrate().await.context("migrating PostgreSQL schema")?;
                println!(
                    "initialized PostgreSQL schema v{ver} · artifacts {}",
                    config.storage.artifact_dir.display()
                );
            } else {
                let store = init_store(&db)?;
                println!(
                    "initialized SQLite schema v{} at {} · artifacts {}",
                    store.schema_version()?.unwrap_or(0),
                    store.path().display(),
                    config.storage.artifact_dir.display()
                );
            }
        }
        Command::Db { command } => {
            if is_prod {
                match command {
                    DbCommand::Migrate => {
                        let pg = connect_pg(&config).await?;
                        let ver = pg.migrate().await.context("migrating PostgreSQL schema")?;
                        println!("PostgreSQL schema v{ver} ready");
                    }
                    DbCommand::Check { json } => {
                        let store = open_app_store(&config, &db).await?;
                        print_doctor_app(&store, &config, config_path.as_deref(), json).await?;
                    }
                    DbCommand::Backup { .. } | DbCommand::Restore { .. } => {
                        bail!(
                            "for profile `prod`, use `pg_dump` / `pg_restore` (see scripts/pg_backup_drill.sh)"
                        );
                    }
                }
            } else {
                match command {
                    DbCommand::Migrate => {
                        let store = init_store(&db)?;
                        println!(
                            "schema v{} ready at {}",
                            store.schema_version()?.unwrap_or(0),
                            store.path().display()
                        );
                    }
                    DbCommand::Check { json } => {
                        let store = open_store(&db)?;
                        print_doctor(&store, &config, config_path.as_deref(), json)?;
                    }
                    DbCommand::Backup { to, json } => {
                        let store = open_store(&db)?;
                        let report = store
                            .backup_to(&to)
                            .with_context(|| format!("backing up database to {}", to.display()))?;
                        print_backup(&report, json)?;
                    }
                    DbCommand::Restore {
                        from,
                        to,
                        sha256,
                        json,
                    } => {
                        let sha256 = sha256.as_deref().ok_or_else(|| {
                            anyhow::anyhow!(
                                "restore requires --sha256 with the expected backup checksum"
                            )
                        })?;
                        let expected = parse_sha256(sha256)?;
                        let report = restore_database(&from, &to, expected)
                            .with_context(|| format!("restoring backup from {}", from.display()))?;
                        print_backup(&report, json)?;
                    }
                }
            }
        }
        Command::Ingest(args) => {
            let expected_sha256 = args.sha256.as_deref().map(parse_sha256).transpose()?;
            let source_published_at = args
                .published_at
                .as_deref()
                .map(|value| -> Result<DateTime<Utc>> {
                    Ok(DateTime::parse_from_rfc3339(value)
                        .with_context(|| format!("invalid --published-at {value:?}"))?
                        .with_timezone(&Utc))
                })
                .transpose()?;
            let path = args
                .file
                .clone()
                .or_else(|| args.archive.clone())
                .expect("clap requires one source");
            let policy_name = select_source_policy(
                &config,
                args.source_name.as_deref(),
                args.source_key.as_deref(),
                args.corpus.as_str(),
            )?;
            let policy = config.effective_source_config(policy_name)?;
            let mut archive_limits = config.ingest.archive.clone();
            archive_limits.max_total_bytes = policy.max_archive_expansion_bytes;
            archive_limits.max_compression_ratio = policy.max_archive_expansion_ratio;
            archive_limits.max_member_bytes = archive_limits
                .max_member_bytes
                .min(archive_limits.max_total_bytes);
            if let Some(message) = archive_limits.validate().into_iter().next() {
                bail!("invalid effective archive limits for source policy: {message}");
            }
            let request = IngestRequest {
                corpus: args.corpus,
                path: path.clone(),
                source_url: args.source_url,
                license_id: args.license,
                source_key: args.source_key,
                expected_sha256,
                expected_md5: args.md5,
                source_published_at,
                artifact_dir: config.storage.artifact_dir.clone(),
                resume: args.resume,
                chunk_spec: ChunkSpec::default(),
                settings: IngestSettings {
                    archive_limits,
                    parse_limits: config.ingest.parse.clone(),
                    allow_partial_generation: args.allow_partial
                        || config.ingest.allow_partial_generation,
                    require_checksum: policy.require_checksum && !policy.accept_without_checksum,
                    tax_only: args.tax_only,
                },
            };

            if is_prod {
                let pg = connect_pg(&config).await?;
                pg.ensure_migrated().await?;
                let summary =
                    ingest_to_postgres(&pg, &request, args.archive.is_some(), args.tax_only)
                        .await
                        .with_context(|| format!("ingesting {} to PostgreSQL", path.display()))?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&summary)?);
                } else {
                    println!(
                        "ingested (prod/postgres) {} · docs {} · versions {} · units {} · chunks {} · quarantined {} · skipped_non_tax {}",
                        summary["source_key"].as_str().unwrap_or(""),
                        summary["documents"],
                        summary["versions"],
                        summary["units"],
                        summary["chunks"],
                        summary["quarantined"],
                        summary["skipped_non_tax"]
                    );
                }
            } else {
                let store = open_store(&db)?;
                let service = IngestService::new(store);
                if args.archive.is_some() {
                    let report = service
                        .ingest_archive(&request)
                        .with_context(|| format!("ingesting archive {}", path.display()))?;
                    print_archive_report(&report, args.json)?;
                    if !report.accepted {
                        bail!(
                            "archive ingest was not accepted: {} member failure(s)",
                            report.failures.len()
                        );
                    }
                } else {
                    let report = service
                        .ingest_file(&request)
                        .with_context(|| format!("ingesting {}", path.display()))?;
                    print_ingest_report(&report, args.json)?;
                }
            }
        }
        Command::Status { json } => {
            let store = open_app_store(&config, &db).await?;
            let status = store.database_status().await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!("database: {} ({})", status.path, store.backend_name());
                println!(
                    "schema v{} · integrity {} · fingerprint {}",
                    status.schema_version,
                    status.integrity,
                    &status.fingerprint[..status.fingerprint.len().min(16)]
                );
                println!(
                    "documents {} · versions {} · units {} · chunks {} · artifacts {} · edges {} · fts {}",
                    status.documents,
                    status.versions,
                    status.units,
                    status.chunks,
                    status.artifacts,
                    status.artifact_edges,
                    status.fts_rows
                );
                for corpus in &status.corpora {
                    println!(
                        "  {:<5} docs {:>6} · versions {:>6} · units {:>6} · chunks {:>6} · artifacts {:>4}",
                        corpus.corpus.to_string(),
                        corpus.documents,
                        corpus.versions,
                        corpus.units,
                        corpus.chunks,
                        corpus.artifacts
                    );
                }
                if let Some(run) = &status.corpora.iter().find_map(|c| c.latest_ingest.clone()) {
                    println!(
                        "latest ingest: {} ({}) fingerprint {}",
                        run.run_id,
                        run.state,
                        run.fingerprint.as_deref().unwrap_or("—")
                    );
                }
            }
        }
        Command::Search(args) => {
            let store = open_app_store(&config, &db).await?;
            let facts_date = match args.facts_date.as_deref() {
                Some(value) => Some(
                    NaiveDate::parse_from_str(value, "%Y-%m-%d")
                        .with_context(|| format!("invalid --facts-date {value:?}"))?,
                ),
                None => None,
            };
            let hits = store
                .search(args.query.clone(), args.limit, facts_date)
                .await?;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "query": args.query,
                        "facts_date": args.facts_date,
                        "hits": hits,
                    }))?
                );
            } else if hits.is_empty() {
                println!("no hits for {:?}", args.query);
            } else {
                for (index, hit) in hits.iter().enumerate() {
                    let title = hit
                        .document
                        .title
                        .clone()
                        .unwrap_or_else(|| hit.document.source_id.clone());
                    println!(
                        "{}. {} · {} · {} [{}, {})",
                        index + 1,
                        title,
                        hit.document.source_id,
                        hit.document.corpus,
                        hit.chunk.byte_start,
                        hit.chunk.byte_end
                    );
                    println!(
                        "   valid {} → {} · status {} · score {:.4}",
                        hit.version
                            .valid_from
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                        hit.version
                            .valid_to
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                        hit.version.status,
                        hit.score
                    );
                    println!("   {}", hit.chunk.text.replace('\n', " "));
                }
            }
        }
        Command::Serve(args) => {
            let addr = args.addr.unwrap_or(config.privacy.bind);
            let mut serve_config = config.clone();
            serve_config.privacy.bind = addr;
            if args.allow_remote {
                serve_config.privacy.allow_remote = true;
            }
            if !addr.ip().is_loopback() && !serve_config.privacy.allow_remote {
                bail!("refusing to bind non-loopback address {addr} without --allow-remote");
            }
            serve_config
                .validate()
                .context("validating serve privacy configuration")?;
            let auth_token = if serve_config.privacy.allow_remote {
                let env_name = serve_config
                    .privacy
                    .auth_token_env
                    .as_deref()
                    .ok_or_else(|| {
                        anyhow::anyhow!("remote binding requires privacy.auth_token_env")
                    })?;
                let token = std::env::var(env_name).with_context(|| {
                    format!("reading API bearer token from environment variable {env_name}")
                })?;
                if token.trim().is_empty() {
                    bail!("API bearer token environment variable {env_name} is empty");
                }
                Some(token)
            } else {
                None
            };
            let store = open_app_store(&config, &db).await?;
            let embedder: Option<std::sync::Arc<dyn frenchadmin_retrieval::Embedder>> = match args
                .embed_provider
                .to_ascii_lowercase()
                .as_str()
            {
                "vertex" => {
                    let project = args
                            .vertex_project
                            .clone()
                            .or_else(|| std::env::var("GOOGLE_CLOUD_PROJECT").ok())
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "--vertex-project (or FRENCHADMIN_VERTEX_PROJECT) is required for --embed-provider vertex"
                                )
                            })?;
                    let space_id = args.space_id.clone().unwrap_or_else(|| {
                        frenchadmin_server::vertex_embed::DEFAULT_VERTEX_SPACE_ID.to_owned()
                    });
                    let vcfg = frenchadmin_server::vertex_embed::VertexEmbedConfig::new(
                        project,
                        &args.vertex_location,
                        &args.vertex_model,
                        space_id,
                        frenchadmin_parser::M0_CHUNKER_VERSION,
                    )
                    .map_err(|e| anyhow::anyhow!("invalid Vertex embed config: {e}"))?;
                    Some(std::sync::Arc::new(
                        frenchadmin_server::vertex_embed::VertexEmbedder::new(vcfg),
                    ))
                }
                "onnx" => {
                    let space_id = args
                        .space_id
                        .clone()
                        .unwrap_or_else(|| "bge-m3-onnx-int8-ort2".to_owned());
                    load_optional_embedder(
                        args.model_dir.as_deref(),
                        args.model.as_deref(),
                        args.tokenizer.as_deref(),
                        &space_id,
                        "gpahal/bge-m3-onnx-int8",
                        "2b34e84df040034d4b9eabb62383a87c18955822",
                        None,
                        None,
                    )?
                }
                other => bail!("unknown --embed-provider {other:?}; expected `onnx` or `vertex`"),
            };
            frenchadmin_server::serve_app_store(store, addr, auth_token, embedder).await?;
        }
        Command::Embed(args) => {
            let store = open_app_store(&config, &db).await?;
            let (space_id, embedder): (
                String,
                std::sync::Arc<dyn frenchadmin_retrieval::Embedder>,
            ) = match args.embed_provider.to_ascii_lowercase().as_str() {
                "vertex" => {
                    let project = args
                            .vertex_project
                            .clone()
                            .or_else(|| std::env::var("GOOGLE_CLOUD_PROJECT").ok())
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "--vertex-project (or FRENCHADMIN_VERTEX_PROJECT) is required for --embed-provider vertex"
                                )
                            })?;
                    let space_id = args.space_id.clone().unwrap_or_else(|| {
                        frenchadmin_server::vertex_embed::DEFAULT_VERTEX_SPACE_ID.to_owned()
                    });
                    let vcfg = frenchadmin_server::vertex_embed::VertexEmbedConfig::new(
                        project,
                        &args.vertex_location,
                        &args.vertex_model,
                        space_id.clone(),
                        frenchadmin_parser::M0_CHUNKER_VERSION,
                    )
                    .map_err(|e| anyhow::anyhow!("invalid Vertex embed config: {e}"))?;
                    (
                        space_id,
                        std::sync::Arc::new(frenchadmin_server::vertex_embed::VertexEmbedder::new(
                            vcfg,
                        )),
                    )
                }
                "onnx" => {
                    let space_id = args
                        .space_id
                        .clone()
                        .unwrap_or_else(|| "bge-m3-onnx-int8-ort2".to_owned());
                    let (model_path, tokenizer_path) = resolve_model_paths(
                        args.model_dir.as_deref(),
                        args.model.as_deref(),
                        args.tokenizer.as_deref(),
                    )?;
                    let cfg = frenchadmin_embed_onnx::OnnxModelConfig {
                        space_id: space_id.clone(),
                        model_name: args.model_name,
                        model_revision: args.model_revision,
                        model_path,
                        tokenizer_path,
                        expected_model_sha256: args.expected_model_sha256,
                        expected_tokenizer_sha256: args.expected_tokenizer_sha256,
                        chunker_version: frenchadmin_parser::M0_CHUNKER_VERSION.to_owned(),
                        max_tokens: frenchadmin_embed_onnx::BGE_M3_MAX_TOKENS,
                    };
                    let embedder = frenchadmin_embed_onnx::BgeM3OnnxEmbedder::load(&cfg)
                        .map_err(|e| anyhow::anyhow!("loading ONNX embedder: {e}"))?;
                    (space_id, std::sync::Arc::new(embedder))
                }
                other => {
                    bail!("unknown --embed-provider {other:?}; expected `onnx` or `vertex`")
                }
            };
            if !args.min_recall.is_finite() || !(0.0..=1.0).contains(&args.min_recall) {
                anyhow::bail!(
                    "--min-recall must be finite and in [0.0, 1.0], got {}",
                    args.min_recall
                );
            }
            let mut space = embedder.space().clone();
            space.state = frenchadmin_retrieval::EmbeddingSpaceState::Building;
            store.put_embedding_space(&space).await?;

            let batch_size = args.batch_size.clamp(1, 256);
            let concurrency = if args.embed_provider.eq_ignore_ascii_case("vertex") {
                args.concurrency.clamp(1, 16)
            } else {
                1
            };
            let wave_size = batch_size.saturating_mul(concurrency);
            let mut embedded_total = 0usize;
            let mut sparse_terms_total = 0usize;
            let started = std::time::Instant::now();
            loop {
                let remaining = args
                    .max_chunks
                    .map(|cap| cap.saturating_sub(embedded_total));
                if remaining == Some(0) {
                    break;
                }
                let fetch = remaining.map_or(wave_size, |r| r.min(wave_size));
                let chunks = store
                    .list_unembedded_chunks_filtered(&space_id, fetch, &args.exclude_corpus)
                    .await?;
                if chunks.is_empty() {
                    break;
                }
                let inputs: Vec<frenchadmin_retrieval::EmbeddingInput> = chunks
                    .iter()
                    .filter_map(|c| {
                        let id = uuid::Uuid::parse_str(&c.chunk_id).ok()?;
                        let text = match c.title.as_deref() {
                            Some(t) if !t.trim().is_empty() => format!("{t}\n{}", c.text),
                            _ => c.text.clone(),
                        };
                        Some(frenchadmin_retrieval::EmbeddingInput {
                            chunk_id: frenchadmin_domain::ChunkId(id),
                            text,
                        })
                    })
                    .collect();
                let outputs = if concurrency <= 1 || inputs.len() <= batch_size {
                    let emb = std::sync::Arc::clone(&embedder);
                    tokio::task::spawn_blocking(move || emb.embed(&inputs))
                        .await
                        .map_err(|e| anyhow::anyhow!("embedding task panicked: {e}"))?
                        .map_err(|e| anyhow::anyhow!("embedding batch failed: {e}"))?
                } else {
                    let emb = std::sync::Arc::clone(&embedder);
                    tokio::task::spawn_blocking(move || {
                        std::thread::scope(|scope| {
                            let handles: Vec<_> = inputs
                                .chunks(batch_size)
                                .map(|sub| {
                                    let e = std::sync::Arc::clone(&emb);
                                    scope.spawn(move || e.embed(sub))
                                })
                                .collect();
                            let mut merged = Vec::with_capacity(inputs.len());
                            for h in handles {
                                let part = h.join().map_err(|_| {
                                    frenchadmin_retrieval::VectorError::RuntimeUnavailable(
                                        "embedding worker panicked".to_owned(),
                                    )
                                })??;
                                merged.extend(part);
                            }
                            Ok::<_, frenchadmin_retrieval::VectorError>(merged)
                        })
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("embedding wave panicked: {e}"))?
                    .map_err(|e| anyhow::anyhow!("embedding wave failed: {e}"))?
                };
                let bundle: Vec<frenchadmin_store_sqlite::extensions::EmbeddingBundleItem> =
                    outputs
                        .into_iter()
                        .map(|o| {
                            sparse_terms_total += o.sparse.len();
                            (o.chunk_id.to_string(), o.dense, o.sparse)
                        })
                        .collect();
                let batch_len = bundle.len();
                store.put_embedding_batch(&space_id, bundle).await?;
                embedded_total += batch_len;
                let elapsed_s = started.elapsed().as_secs_f64().max(0.001);
                let chunks_per_sec = (embedded_total as f64 / elapsed_s * 10.0).round() / 10.0;
                tracing::info!(
                    embedded_total,
                    batch_len,
                    concurrency,
                    chunks_per_sec,
                    "embedded chunk wave"
                );
            }

            let unembedded_left = store
                .list_unembedded_chunks_filtered(&space_id, 1, &args.exclude_corpus)
                .await?
                .len();
            let mut eval_gate_recall: Option<f64> = None;
            let eval_gate_passed = if args.activate && unembedded_left == 0 {
                if let Some(eval_path) = args.eval_queries.as_deref() {
                    let raw = std::fs::read_to_string(eval_path)
                        .with_context(|| format!("reading eval queries {}", eval_path.display()))?;
                    let spec: serde_json::Value = serde_json::from_str(&raw)?;
                    let queries = spec
                        .get("queries")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let mut hits = 0usize;
                    let mut total = 0usize;
                    for q in &queries {
                        let qtext = q.get("query").and_then(|v| v.as_str()).unwrap_or("").trim();
                        if qtext.is_empty() {
                            continue;
                        }
                        total += 1;
                        let expected_corpora: Vec<&str> = q
                            .get("expected_corpora")
                            .and_then(|v| v.as_array())
                            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                            .unwrap_or_default();
                        let key_terms: Vec<String> = q
                            .get("key_terms")
                            .and_then(|v| v.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|v| v.as_str().map(|s| s.to_lowercase()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let qvec = embedder
                            .embed_query(qtext)
                            .map_err(|e| anyhow::anyhow!("eval embed_query failed: {e}"))?;
                        let vec_hits = store
                            .search_vectors_for_date(space_id.clone(), qvec.dense, 10, None)
                            .await?;
                        let mut matched = false;
                        for vh in vec_hits {
                            if let Some(rec) = store
                                .load_search_hit_by_chunk_id(vh.chunk_id, None, vh.cosine as f64)
                                .await?
                            {
                                let corpus_ok = expected_corpora.is_empty()
                                    || expected_corpora.contains(&rec.document.corpus.as_str());
                                let blob = format!(
                                    "{} {}",
                                    rec.document.title.as_deref().unwrap_or(""),
                                    rec.chunk.text
                                )
                                .to_lowercase();
                                if corpus_ok && key_terms.iter().any(|k| blob.contains(k)) {
                                    matched = true;
                                    break;
                                }
                            }
                        }
                        if matched {
                            hits += 1;
                        }
                    }
                    if total == 0 {
                        anyhow::bail!(
                            "eval queries file {} contains no non-empty queries",
                            eval_path.display()
                        );
                    }
                    let recall = hits as f64 / total as f64;
                    eval_gate_recall = Some(recall);
                    recall >= args.min_recall
                } else {
                    true
                }
            } else {
                false
            };
            let final_state = if args.activate && unembedded_left == 0 && eval_gate_passed {
                frenchadmin_retrieval::EmbeddingSpaceState::Active
            } else if unembedded_left == 0 {
                frenchadmin_retrieval::EmbeddingSpaceState::Validated
            } else {
                frenchadmin_retrieval::EmbeddingSpaceState::Building
            };
            store
                .set_embedding_space_state(&space_id, final_state)
                .await?;
            let total_vectors = store.chunk_vector_count(&space_id).await?;
            let total_sparse = store.chunk_sparse_term_count(&space_id).await?;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let report = json!({
                "backend": store.backend_name(),
                "space_id": space_id,
                "state": final_state.as_str(),
                "embedded_this_run": embedded_total,
                "sparse_terms_this_run": sparse_terms_total,
                "total_vectors": total_vectors,
                "total_sparse_terms": total_sparse,
                "unembedded_remaining": unembedded_left > 0,
                "eval_gate_recall": eval_gate_recall,
                "eval_gate_passed": eval_gate_recall.map(|r| r >= args.min_recall),
                "elapsed_ms": elapsed_ms,
                "model_sha256": space.model_sha256,
                "tokenizer_sha256": space.tokenizer_sha256,
                "runtime": space.runtime,
                "runtime_version": space.runtime_version,
            });
            if args.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "embed complete ({}): space {} ({}) · +{} chunks · {} total vectors · {} sparse terms · {}ms",
                    store.backend_name(),
                    space_id,
                    final_state.as_str(),
                    embedded_total,
                    total_vectors,
                    total_sparse,
                    elapsed_ms
                );
            }
            if let Some(recall) = eval_gate_recall
                && recall < args.min_recall
            {
                anyhow::bail!(
                    "embedding activation blocked: eval Recall@10 {:.3} < required --min-recall {:.3}",
                    recall,
                    args.min_recall
                );
            }
        }
        Command::Watch { command } => {
            let store = open_app_store(&config, &db).await?;
            match command {
                WatchCommand::List { json } => {
                    let items = store.list_watchlists().await?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&items)?);
                    } else if items.is_empty() {
                        println!("no watchlists configured");
                    } else {
                        for w in items {
                            println!("{} [{}] {} ({})", w.watch_id, w.kind, w.pattern, w.label);
                        }
                    }
                }
                WatchCommand::Add {
                    kind,
                    pattern,
                    label,
                } => {
                    let entry = store.add_watchlist(kind, pattern, label).await?;
                    println!("{}", serde_json::to_string_pretty(&entry)?);
                }
                WatchCommand::Remove { watch_id } => {
                    let deleted = store.delete_watchlist(watch_id).await?;
                    println!("{}", json!({ "deleted": deleted }));
                }
                WatchCommand::Diff { since_run_id, json } => {
                    let matches = store.watch_diff(since_run_id).await?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&matches)?);
                    } else {
                        println!("{} watchlist match(es)", matches.len());
                        for m in matches {
                            println!(
                                "  [{}] {}:{} — {}",
                                m.label,
                                m.corpus,
                                m.source_id,
                                m.title.as_deref().unwrap_or("")
                            );
                        }
                    }
                }
                WatchCommand::Digest {
                    since_run_id,
                    format,
                    out,
                    include_dossiers,
                } => {
                    let matches = store.watch_diff(since_run_id).await?;
                    let mut entries = Vec::with_capacity(matches.len());
                    for m in matches {
                        let mut word_changes_preview = Vec::new();
                        if let Ok(c) = m.corpus.parse::<Corpus>()
                            && let Ok(Some(view)) = store.get_document(c, m.source_id.clone()).await
                            && view.versions.len() >= 2
                        {
                            let bv = &view.versions[view.versions.len() - 2];
                            let av = &view.versions[view.versions.len() - 1];
                            let body_for = |vid| {
                                view.units
                                    .iter()
                                    .filter(|u| u.unit.version_id == Some(vid))
                                    .map(|u| u.unit.display_text.as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            };
                            let d = frenchadmin_domain::diff_text(
                                &body_for(bv.version_id),
                                &body_for(av.version_id),
                            );
                            word_changes_preview = d.word_changes.into_iter().take(3).collect();
                        }
                        let affected_dossiers = if include_dossiers {
                            store
                                .dossiers_referencing_document(
                                    m.corpus.clone(),
                                    m.source_id.clone(),
                                )
                                .await
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        entries.push(frenchadmin_retrieval::WatchDigestEntry {
                            watch_id: m.watch_id,
                            label: m.label,
                            pattern: m.pattern,
                            match_reason: m.match_reason,
                            corpus: m.corpus,
                            source_id: m.source_id,
                            title: m.title,
                            observed_at: m.observed_at,
                            word_changes_preview,
                            affected_dossiers,
                        });
                    }
                    let now = chrono::Utc::now().to_rfc3339();
                    let rendered = match format.to_ascii_lowercase().as_str() {
                        "atom" | "xml" => frenchadmin_retrieval::render_watch_atom(
                            "FrenchAdmin — Veille Fiscale",
                            &now,
                            &entries,
                        ),
                        "html" => frenchadmin_retrieval::render_watch_html(
                            "FrenchAdmin — Veille Fiscale",
                            &entries,
                        ),
                        _ => frenchadmin_retrieval::render_watch_markdown(
                            "FrenchAdmin — Veille Fiscale",
                            &entries,
                        ),
                    };
                    if let Some(path) = out {
                        std::fs::write(&path, &rendered)?;
                        println!(
                            "wrote digest ({} entries) to {}",
                            entries.len(),
                            path.display()
                        );
                    } else {
                        print!("{rendered}");
                    }
                }
            }
        }
        Command::Audit {
            file,
            facts_date,
            format,
        } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("read audit file {}", file.display()))?;
            if text.len() > frenchadmin_retrieval::MAX_AUDIT_INPUT_BYTES {
                anyhow::bail!(
                    "audit input exceeds {} bytes",
                    frenchadmin_retrieval::MAX_AUDIT_INPUT_BYTES
                );
            }
            let parsed_date = match facts_date.as_deref() {
                Some(s) if !s.trim().is_empty() => Some(
                    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .with_context(|| format!("invalid --facts-date {s:?}"))?,
                ),
                _ => None,
            };
            let app_store = open_app_store(&config, &db).await?;
            let report = frenchadmin_server::routes_practitioner::run_citation_audit(
                &app_store,
                &text,
                parsed_date,
            )
            .await?;
            if matches!(format.to_ascii_lowercase().as_str(), "json") {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", frenchadmin_retrieval::render_audit_markdown(&report));
            }
        }
        Command::Fetch {
            source,
            url,
            out,
            filename,
            sha256,
            max_bytes,
        } => {
            let src = match source.to_ascii_lowercase().as_str() {
                "dila-deltas" | "dila" => frenchadmin_pipeline::fetch::FetchSource::DilaDeltas,
                "bofip" => frenchadmin_pipeline::fetch::FetchSource::Bofip,
                "judilibre" => frenchadmin_pipeline::fetch::FetchSource::Judilibre,
                other => anyhow::bail!(
                    "unknown fetch source {other:?}; expected dila-deltas, bofip, or judilibre"
                ),
            };
            let manifest = frenchadmin_pipeline::fetch::fetch_official_artifact(
                src,
                &url,
                &out,
                &filename,
                sha256.as_deref(),
                max_bytes,
            )?;
            println!("{}", serde_json::to_string_pretty(&manifest)?);
        }
        Command::Calc { command } => {
            use frenchadmin_domain::calculators::*;
            let parse_activity = |s: &str| -> anyhow::Result<ActivityKind> {
                match s.to_ascii_lowercase().as_str() {
                    "vente" | "vente_marchandises" => Ok(ActivityKind::VenteMarchandises),
                    "services_bic" | "bic" => Ok(ActivityKind::ServicesBic),
                    "liberale_bnc" | "bnc" => Ok(ActivityKind::LiberaleBnc),
                    other => anyhow::bail!(
                        "unknown activity {other:?}; expected vente_marchandises, services_bic, or liberale_bnc"
                    ),
                }
            };
            let out = match command {
                CalcCommand::Ir {
                    income,
                    parts,
                    year,
                } => serde_json::to_value(
                    calculate_ir(&IrRequest {
                        net_taxable_income_eur: income,
                        parts,
                        tax_year: year,
                    })
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Is {
                    profit,
                    turnover,
                    owned_75pct,
                    capital_paid,
                    year,
                } => serde_json::to_value(
                    calculate_is(&IsRequest {
                        fiscal_profit_eur: profit,
                        turnover_ht_eur: turnover,
                        owned_75pct_by_individuals: owned_75pct,
                        capital_fully_paid: capital_paid,
                        tax_year: year,
                    })
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Tva {
                    activity,
                    ca_n1,
                    ca_n,
                    year,
                } => serde_json::to_value(
                    check_tva_franchise(&TvaFranchiseRequest {
                        activity: parse_activity(&activity)?,
                        turnover_n_minus_1_eur: ca_n1,
                        turnover_n_eur: ca_n,
                        tax_year: year,
                    })
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Micro {
                    activity,
                    turnover,
                    year,
                } => serde_json::to_value(
                    calculate_micro(&MicroRequest {
                        activity: parse_activity(&activity)?,
                        annual_turnover_eur: turnover,
                        tax_year: year,
                    })
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Pfu {
                    dividend,
                    marginal_ir,
                    year,
                } => serde_json::to_value(
                    compare_pfu_vs_bareme(&PfuVsBaremeRequest {
                        gross_dividend_eur: dividend,
                        marginal_ir_rate: marginal_ir,
                        tax_year: year,
                    })
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Calendar {
                    regime,
                    format,
                    year,
                } => {
                    let deadlines = tax_calendar(regime.as_deref());
                    if matches!(format.to_ascii_lowercase().as_str(), "ics") {
                        let events: Vec<frenchadmin_domain::ics::CalendarEvent> = deadlines
                            .into_iter()
                            .enumerate()
                            .filter_map(|(i, dl)| {
                                let rule_low = dl.deadline_rule.to_lowercase();
                                let (m, d) = if rule_low.contains("janvier") {
                                    (1, 15)
                                } else if rule_low.contains("mai") {
                                    (5, 15)
                                } else if rule_low.contains("juillet") {
                                    (7, 15)
                                } else if rule_low.contains("décembre")
                                    || rule_low.contains("decembre")
                                {
                                    (12, 15)
                                } else {
                                    ((i as u32 % 12) + 1, 15)
                                };
                                chrono::NaiveDate::from_ymd_opt(year, m, d).map(|date| {
                                    frenchadmin_domain::ics::CalendarEvent {
                                        summary: format!("{} ({})", dl.obligation, dl.form),
                                        date,
                                        description: format!(
                                            "{} — {} ({})",
                                            dl.regime, dl.cgi_ref, dl.deadline_rule
                                        ),
                                        category: dl.regime.to_owned(),
                                    }
                                })
                            })
                            .collect();
                        print!(
                            "{}",
                            frenchadmin_domain::ics::render_ics_calendar(
                                &format!("Échéancier Fiscal {year}"),
                                &events
                            )
                        );
                        return Ok(());
                    }
                    serde_json::to_value(deadlines)?
                }
                CalcCommand::IrComplete {
                    income,
                    parts,
                    couple,
                    rfr,
                    year,
                } => serde_json::to_value(
                    calculate_ir_complete(&IrCompleteRequest {
                        net_taxable_income_eur: income,
                        parts,
                        couple,
                        rfr_eur: rfr,
                        tax_year: year,
                    })
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::TvaAcomptes { tva_n1 } => serde_json::to_value(
                    calculate_tva_acomptes(&TvaAcomptesRequest {
                        tva_due_n_minus_1_eur: tva_n1,
                    })
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Structure {
                    turnover,
                    expenses,
                    activity,
                    taux_micro_social,
                    taux_tns,
                    taux_patronales,
                    taux_salariales,
                    remuneration_share,
                    marginal_ir,
                } => serde_json::to_value(
                    compare_structures(&StructureCompareRequest {
                        turnover_ht_eur: turnover,
                        deductible_expenses_eur: expenses,
                        activity: parse_activity(&activity)?,
                        tax_year: 2026,
                        taux_micro_social,
                        taux_cotisations_tns: taux_tns,
                        taux_charges_patronales_sasu: taux_patronales,
                        taux_charges_salariales_sasu: taux_salariales,
                        sasu_remuneration_share: remuneration_share,
                        marginal_ir_rate: marginal_ir,
                    })
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Reprise {
                    tax_type,
                    tax_year,
                    occulte,
                    omission,
                } => serde_json::to_value(
                    frenchadmin_domain::procedure::calculate_reprise(
                        &frenchadmin_domain::procedure::RepriseRequest {
                            tax_type,
                            tax_year,
                            activite_occulte: occulte,
                            omission_declaration: omission,
                        },
                    )
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Reclamation {
                    event_date,
                    sursis,
                    local_tax,
                } => serde_json::to_value(
                    frenchadmin_domain::procedure::calculate_reclamation_deadline(
                        &frenchadmin_domain::procedure::ReclamationRequest {
                            event_date,
                            request_sursis: sursis,
                            local_tax,
                        },
                    )
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Rectification {
                    received_date,
                    procedure,
                    prorogation,
                } => serde_json::to_value(
                    frenchadmin_domain::procedure::calculate_rectification_deadline(
                        &frenchadmin_domain::procedure::RectificationRequest {
                            received_date,
                            procedure,
                            request_prorogation: prorogation,
                        },
                    )
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
                CalcCommand::Penalties {
                    principal,
                    months,
                    spontaneous,
                    majoration,
                } => serde_json::to_value(
                    frenchadmin_domain::procedure::calculate_penalties(
                        &frenchadmin_domain::procedure::PenaltiesRequest {
                            principal_eur: principal,
                            months_late: months,
                            spontaneous_regularization: spontaneous,
                            majoration_kind: majoration,
                        },
                    )
                    .map_err(|e| anyhow::anyhow!(e))?,
                )?,
            };
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Command::IngestExt {
            corpus,
            input,
            json,
        } => {
            let ext_corpus: frenchadmin_parser::ExtCorpus =
                corpus.parse().map_err(|e: String| anyhow::anyhow!(e))?;
            let bytes = std::fs::read(&input)
                .with_context(|| format!("reading supplementary input {}", input.display()))?;
            let records = frenchadmin_parser::parse_ext_json(ext_corpus, &bytes)
                .map_err(|e| anyhow::anyhow!("parsing {}: {e}", ext_corpus.as_str()))?;
            let store = open_app_store(&config, &db).await?;
            let count = store.put_ext_documents(records).await?;
            let report = json!({
                "backend": store.backend_name(),
                "corpus": ext_corpus.as_str(),
                "ingested": count,
                "license_id": ext_corpus.license_id(),
            });
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "ingest-ext complete ({}): {} {} record(s) indexed",
                    store.backend_name(),
                    count,
                    ext_corpus.as_str()
                );
            }
        }
        Command::Sync(args) => {
            let store = open_app_store(&config, &db).await?;
            let started = std::time::Instant::now();
            // Step 1: Ingest delta archive.
            let expected_sha256 = args.sha256.as_deref().map(parse_sha256).transpose()?;
            let request = IngestRequest {
                corpus: args.corpus,
                path: args.archive.clone(),
                source_url: None,
                license_id: "etalab-2.0".to_owned(),
                source_key: None,
                expected_sha256,
                expected_md5: None,
                source_published_at: None,
                artifact_dir: config.storage.artifact_dir.clone(),
                resume: false,
                chunk_spec: ChunkSpec::default(),
                settings: IngestSettings {
                    archive_limits: config.ingest.archive.clone(),
                    parse_limits: config.ingest.parse.clone(),
                    allow_partial_generation: args.allow_partial
                        || config.ingest.allow_partial_generation,
                    require_checksum: config.ingest.require_checksum,
                    tax_only: args.tax_only,
                },
            };
            let ingest_summary = match &store {
                AppStore::Sqlite(sqlite) => {
                    let svc = IngestService::new(sqlite.clone());
                    let r = svc.ingest_archive(&request)?;
                    json!({
                        "documents": r.documents,
                        "chunks": r.chunks,
                        "quarantined": r.failures.len(),
                        "run_id": r.run_id,
                        "tax_only": args.tax_only,
                    })
                }
                AppStore::Postgres(pg) => {
                    ingest_to_postgres(pg, &request, true, args.tax_only).await?
                }
            };
            // Step 2: Re-index cross-references.
            let xreport = store
                .index_cross_references(frenchadmin_crossref::ResolutionPolicy::default())
                .await?;
            // Step 3: Optional incremental embeddings if --model-dir supplied.
            let mut embedded_chunks = 0usize;
            if let Some(model_dir) = args.model_dir.as_deref() {
                let (model_path, tokenizer_path) =
                    resolve_model_paths(Some(model_dir), None, None)?;
                let cfg = frenchadmin_embed_onnx::OnnxModelConfig {
                    space_id: args.space_id.clone(),
                    model_name: "gpahal/bge-m3-onnx-int8".to_owned(),
                    model_revision: "local".to_owned(),
                    model_path,
                    tokenizer_path,
                    expected_model_sha256: None,
                    expected_tokenizer_sha256: None,
                    chunker_version: frenchadmin_parser::M0_CHUNKER_VERSION.to_owned(),
                    max_tokens: frenchadmin_embed_onnx::BGE_M3_MAX_TOKENS,
                };
                let embedder = frenchadmin_embed_onnx::BgeM3OnnxEmbedder::load(&cfg)
                    .map_err(|e| anyhow::anyhow!("loading ONNX embedder: {e}"))?;
                let space = frenchadmin_retrieval::Embedder::space(&embedder).clone();
                store.put_embedding_space(&space).await?;
                loop {
                    let chunks = store.list_unembedded_chunks(&args.space_id, 32).await?;
                    if chunks.is_empty() {
                        break;
                    }
                    let inputs: Vec<frenchadmin_retrieval::EmbeddingInput> = chunks
                        .iter()
                        .filter_map(|c| {
                            let id = uuid::Uuid::parse_str(&c.chunk_id).ok()?;
                            Some(frenchadmin_retrieval::EmbeddingInput {
                                chunk_id: frenchadmin_domain::ChunkId(id),
                                text: c.text.clone(),
                            })
                        })
                        .collect();
                    let outputs = frenchadmin_retrieval::Embedder::embed(&embedder, &inputs)
                        .map_err(|e| anyhow::anyhow!("embedding batch failed: {e}"))?;
                    let bundle: Vec<frenchadmin_store_sqlite::extensions::EmbeddingBundleItem> =
                        outputs
                            .into_iter()
                            .map(|o| (o.chunk_id.to_string(), o.dense, o.sparse))
                            .collect();
                    embedded_chunks += bundle.len();
                    store.put_embedding_batch(&args.space_id, bundle).await?;
                }
                store
                    .set_embedding_space_state(
                        &args.space_id,
                        frenchadmin_retrieval::EmbeddingSpaceState::Active,
                    )
                    .await?;
            }
            // Step 4: Optional watchlist diff scoped to this ingest run_id.
            let run_id_opt = ingest_summary["run_id"]
                .as_str()
                .map(str::to_owned)
                .filter(|s| !s.is_empty());
            let watch_items = if args.run_watch {
                store.watch_diff(run_id_opt).await?
            } else {
                Vec::new()
            };
            let watch_matches = watch_items.len();
            let report = json!({
                "backend": store.backend_name(),
                "corpus": args.corpus.as_str(),
                "ingest": ingest_summary,
                "crossref": {
                    "mentions_extracted": xreport.mentions_extracted,
                    "mentions_resolved": xreport.mentions_resolved,
                    "edges_written": xreport.metadata_edges_written + xreport.mention_edges_written,
                },
                "embedded_chunks": embedded_chunks,
                "watch_matches": watch_matches,
                "watch_items": watch_items,
                "elapsed_ms": started.elapsed().as_millis() as u64,
            });
            if args.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "sync complete ({}): {} · xrefs {} resolved · +{} embeddings · {} watch match(es) · {}ms",
                    store.backend_name(),
                    args.corpus.as_str(),
                    xreport.mentions_resolved,
                    embedded_chunks,
                    watch_matches,
                    started.elapsed().as_millis()
                );
            }
        }
        Command::Doctor { json } => {
            let store = open_app_store(&config, &db).await?;
            print_doctor_app(&store, &config, config_path.as_deref(), json).await?;
            if !json && let Ok(health) = store.corpus_health_report().await {
                println!(
                    "corpus health: mode={} space={} embedded={}/{} ({:.1}%) crossref_resolved={} ambiguous={} ext={:?}",
                    health.retrieval_mode,
                    health.active_embedding_space.as_deref().unwrap_or("none"),
                    health.embedded_chunks,
                    health.total_chunks,
                    health.embedding_coverage_pct,
                    health.crossref.resolved,
                    health.crossref.ambiguous,
                    health.supplementary_counts
                );
            }
        }
        Command::Mcp => {
            let store = open_app_store(&config, &db).await?;
            frenchadmin_server::mcp::run_mcp_stdio_app_store(&store)
                .await
                .context("running MCP stdio server")?;
        }
        Command::Crossref { text } => {
            let mentions = frenchadmin_crossref::extract_mentions(&text, None, None, &[], false);
            println!("{}", serde_json::to_string_pretty(&mentions)?);
        }
        Command::Graph {
            seeds,
            depth,
            facts_date,
        } => {
            let store = open_app_store(&config, &db).await?;
            let seed_ids: Vec<String> = seeds
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let date = facts_date
                .as_deref()
                .map(|v| {
                    NaiveDate::parse_from_str(v, "%Y-%m-%d")
                        .with_context(|| format!("invalid --facts-date {v:?}"))
                })
                .transpose()?;
            let result = store
                .graph_neighborhood(seed_ids, depth, 100, None, None, date)
                .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::CrossrefIndex { incremental } => {
            let store = open_app_store(&config, &db).await?;
            let policy = frenchadmin_crossref::ResolutionPolicy::default();
            let report = store
                .index_cross_references_incremental(policy, incremental)
                .await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Command::Subset {
            command: SubsetCommand::Build { manifest, out },
        } => {
            let store = open_app_store(&config, &db).await?;
            let parsed = frenchadmin_subset::SubsetManifest::load(&manifest)?;
            let available = store.list_document_source_ids().await?;
            let edges: Vec<frenchadmin_subset::SubsetEdgeInput> = store
                .list_all_relation_edges()
                .await?
                .into_iter()
                .map(|e| frenchadmin_subset::SubsetEdgeInput {
                    edge_id: e.edge_id,
                    source_id: e.source_id,
                    target_id: e.target_id,
                    relation_kind: e.relation_kind,
                    evidence_kind: e.evidence_kind,
                })
                .collect();
            let artifact = frenchadmin_subset::build_subset(&parsed, &available, &edges)?;
            if let Some(parent) = out.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&out, serde_json::to_vec_pretty(&artifact)?)?;
            println!(
                "subset built: {} · {} members · {} edges · {} cuts · fingerprint {}",
                artifact.name,
                artifact.members.len(),
                artifact.edges.len(),
                artifact.closure_cuts.len(),
                &artifact.output_fingerprint[..16]
            );
        }
    }

    Ok(())
}

fn load_config(cli: &Cli) -> Result<(AppConfig, Option<PathBuf>)> {
    match &cli.config {
        Some(path) => {
            let config = AppConfig::load(path)
                .with_context(|| format!("loading configuration {}", path.display()))?;
            Ok((config, Some(path.clone())))
        }
        None => {
            let config = AppConfig::default();
            config
                .validate()
                .context("validating default configuration")?;
            Ok((config, None))
        }
    }
}

fn select_source_policy<'a>(
    config: &'a AppConfig,
    explicit: Option<&'a str>,
    source_key: Option<&'a str>,
    corpus: &'a str,
) -> Result<Option<&'a str>> {
    if let Some(name) = explicit {
        if config.sources.contains_key(name) {
            return Ok(Some(name));
        }
        bail!("source policy `{name}` is not configured under [sources]");
    }
    for candidate in [source_key, Some(corpus)].into_iter().flatten() {
        if let Some((name, _)) = config.sources.get_key_value(candidate) {
            return Ok(Some(name.as_str()));
        }
    }
    if config.sources.len() == 1
        && let Some((name, _)) = config.sources.iter().next()
    {
        return Ok(Some(name.as_str()));
    }
    Ok(None)
}

fn parse_sha256(value: &str) -> Result<Sha256Digest> {
    let trimmed = value.strip_prefix("sha256:").unwrap_or(value);
    Sha256Digest::parse_hex(trimmed).with_context(|| format!("invalid SHA-256 digest {value:?}"))
}

fn init_store(path: &Path) -> Result<SqliteStore> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating database directory {}", parent.display()))?;
    }
    let store = SqliteStore::open(path)
        .with_context(|| format!("opening SQLite database {}", path.display()))?;
    store.migrate().context("migrating SQLite schema")?;
    Ok(store)
}

fn open_store(path: &Path) -> Result<SqliteStore> {
    let store = SqliteStore::open(path)
        .with_context(|| format!("opening SQLite database {}", path.display()))?;
    store
        .ensure_migrated()
        .with_context(|| format!("database {} is not initialized", path.display()))?;
    Ok(store)
}

fn print_ingest_report(report: &IngestReport, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(report)?);
    } else if report.skipped {
        println!(
            "skipped {}: already ingested (fingerprint {})",
            report.source_key, report.fingerprint
        );
    } else {
        println!("ingested {}", report.source_key);
        println!("  artifact:    {}", report.artifact_id);
        println!("  fingerprint: {}", report.fingerprint);
        println!(
            "  records:     {} document(s), {} version(s), {} unit(s), {} chunk(s)",
            report.documents, report.versions, report.units, report.chunks
        );
        for id in &report.document_ids {
            println!("  document:    {id}");
        }
        for warning in &report.warnings {
            println!("  warning:     {} — {}", warning.code, warning.message);
        }
    }
    Ok(())
}

fn print_archive_report(report: &ArchiveIngestReport, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(report)?);
        return Ok(());
    }
    if report.skipped {
        println!(
            "skipped archive {}: already ingested (fingerprint {})",
            report.source_key, report.fingerprint
        );
    } else {
        println!("ingested archive {}", report.source_key);
        println!("  artifact:    {}", report.archive_artifact_id);
        println!("  manifest:    {}", report.manifest_digest);
        println!("  fingerprint: {}", report.fingerprint);
        println!(
            "  records:     {} document(s), {} version(s), {} unit(s), {} chunk(s)",
            report.documents, report.versions, report.units, report.chunks
        );
    }
    println!(
        "  members:     {} parsed · {} failed · {} ignored · state {}",
        report.members.len(),
        report.failures.len(),
        report.ignored_members,
        report.state
    );
    for member in &report.members {
        println!(
            "    {} · {} document(s) · {} chunk(s){}",
            member.source_key,
            member.documents,
            member.chunks,
            if member.skipped { " (skipped)" } else { "" }
        );
    }
    for failure in &report.failures {
        println!(
            "    FAILED {} · {} — {}",
            failure.path, failure.error_code, failure.message
        );
    }
    Ok(())
}

fn print_backup(report: &BackupReport, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(report)?);
    } else {
        println!("database backup: {}", report.path);
        println!("  sha256:      {}", report.sha256);
        println!(
            "  bytes:       {} · schema v{} · integrity {}",
            report.byte_length, report.schema_version, report.integrity
        );
    }
    Ok(())
}

fn print_doctor(
    store: &SqliteStore,
    config: &AppConfig,
    config_path: Option<&Path>,
    json: bool,
) -> Result<()> {
    let mut status = store.database_status()?;
    status.corpora = store.corpus_status()?;
    let quarantine = store.quarantine_count()?;
    let fts_ok = status.fts_rows == status.chunks;
    let embedding = config
        .models
        .embedding
        .as_ref()
        .map(|model| format!("{}/{}@{}", model.provider, model.model, model.revision))
        .unwrap_or_else(|| "not configured in M1".to_owned());
    let config_digest = config.digest()?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "database": status,
                "quarantine": quarantine,
                "fts5": fts_ok,
                "privacy": {
                    "hosted_generation": if config.privacy.hosted_generation_enabled { "enabled" } else { "disabled" },
                    "default_bind": config.privacy.bind.to_string(),
                    "remote_bind_requires_flag": true
                },
                "config": {
                    "digest": config_digest.to_hex(),
                    "path": config_path.map(|path| path.display().to_string()),
                    "profile": config.storage.profile.as_str(),
                    "artifact_dir": config.storage.artifact_dir.display().to_string(),
                    "require_checksum": config.ingest.require_checksum,
                    "allow_partial_generation": config.ingest.allow_partial_generation
                },
                "model": {
                    "embedding": embedding,
                    "remote_calls": false
                }
            }))?
        );
        return Ok(());
    }

    println!("database: {}", status.path);
    println!("schema:   v{}", status.schema_version);
    println!("integrity: {}", status.integrity);
    println!("fingerprint: {}", status.fingerprint);
    println!(
        "rows: documents {} · versions {} · units {} · chunks {} · artifacts {} · edges {} · fts {}",
        status.documents,
        status.versions,
        status.units,
        status.chunks,
        status.artifacts,
        status.artifact_edges,
        status.fts_rows
    );
    println!("quarantine: {quarantine}");
    println!(
        "config: {} · profile {} · digest {}",
        config_path
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "defaults".to_owned()),
        config.storage.profile.as_str(),
        config_digest.short()
    );
    println!("privacy: hosted generation disabled; bind defaults to loopback");
    println!("models: {embedding}; no remote calls");
    Ok(())
}

fn parse_corpus(value: &str) -> Result<Corpus, String> {
    value.parse()
}

fn resolve_model_paths(
    model_dir: Option<&Path>,
    model: Option<&Path>,
    tokenizer: Option<&Path>,
) -> Result<(PathBuf, PathBuf)> {
    let model_path = model
        .map(Path::to_path_buf)
        .or_else(|| model_dir.map(|d| d.join("model_quantized.onnx")))
        .or_else(|| model_dir.map(|d| d.join("model.onnx")))
        .ok_or_else(|| anyhow::anyhow!("specify --model-dir or --model and --tokenizer"))?;
    let tokenizer_path = tokenizer
        .map(Path::to_path_buf)
        .or_else(|| model_dir.map(|d| d.join("tokenizer.json")))
        .ok_or_else(|| anyhow::anyhow!("specify --model-dir or --tokenizer"))?;
    if !model_path.exists() {
        bail!("model file not found: {}", model_path.display());
    }
    if !tokenizer_path.exists() {
        bail!("tokenizer file not found: {}", tokenizer_path.display());
    }
    Ok((model_path, tokenizer_path))
}

#[allow(clippy::too_many_arguments)]
fn load_optional_embedder(
    model_dir: Option<&Path>,
    model: Option<&Path>,
    tokenizer: Option<&Path>,
    space_id: &str,
    model_name: &str,
    model_revision: &str,
    expected_model_sha256: Option<String>,
    expected_tokenizer_sha256: Option<String>,
) -> Result<Option<std::sync::Arc<dyn frenchadmin_retrieval::Embedder>>> {
    if model_dir.is_none() && model.is_none() && tokenizer.is_none() {
        return Ok(None);
    }
    let (model_path, tokenizer_path) = resolve_model_paths(model_dir, model, tokenizer)?;
    let cfg = frenchadmin_embed_onnx::OnnxModelConfig {
        space_id: space_id.to_owned(),
        model_name: model_name.to_owned(),
        model_revision: model_revision.to_owned(),
        model_path,
        tokenizer_path,
        expected_model_sha256,
        expected_tokenizer_sha256,
        chunker_version: frenchadmin_parser::M0_CHUNKER_VERSION.to_owned(),
        max_tokens: frenchadmin_embed_onnx::BGE_M3_MAX_TOKENS,
    };
    let embedder = frenchadmin_embed_onnx::BgeM3OnnxEmbedder::load(&cfg)
        .map_err(|e| anyhow::anyhow!("loading ONNX embedder: {e}"))?;
    Ok(Some(std::sync::Arc::new(embedder)))
}

async fn connect_pg(config: &AppConfig) -> Result<PostgresStore> {
    let url = config
        .storage
        .postgres_url
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("profile `prod` requires storage.postgres_url"))?;
    PostgresStore::connect(url, 8)
        .await
        .context("connecting to PostgreSQL")
}

async fn open_app_store(config: &AppConfig, db: &Path) -> Result<AppStore> {
    if config.storage.profile == Profile::Prod {
        let pg = connect_pg(config).await?;
        pg.ensure_migrated()
            .await
            .context("PostgreSQL database is not initialized")?;
        Ok(AppStore::Postgres(pg))
    } else {
        Ok(AppStore::Sqlite(open_store(db)?))
    }
}

async fn print_doctor_app(
    store: &AppStore,
    config: &AppConfig,
    config_path: Option<&Path>,
    json: bool,
) -> Result<()> {
    if let Some(sqlite) = store.as_sqlite() {
        return print_doctor(sqlite, config, config_path, json);
    }
    let status = store.database_status().await?;
    let snap = store.metrics_snapshot().await?;
    let config_digest = config.digest()?;
    let embedding = config
        .models
        .embedding
        .as_ref()
        .map(|model| format!("{}/{}@{}", model.provider, model.model, model.revision))
        .unwrap_or_else(|| "not configured".to_owned());
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "database": status,
                "quarantine": snap.quarantine_members,
                "fts_backend": "postgresql_french_tsvector",
                "privacy": {
                    "hosted_generation": if config.privacy.hosted_generation_enabled { "enabled" } else { "disabled" },
                    "default_bind": config.privacy.bind.to_string(),
                    "remote_bind_requires_flag": true
                },
                "config": {
                    "digest": config_digest.to_hex(),
                    "path": config_path.map(|p| p.display().to_string()),
                    "profile": config.storage.profile.as_str(),
                    "artifact_dir": config.storage.artifact_dir.display().to_string(),
                    "require_checksum": config.ingest.require_checksum,
                    "allow_partial_generation": config.ingest.allow_partial_generation
                },
                "model": {
                    "embedding": embedding,
                    "remote_calls": false
                }
            }))?
        );
    } else {
        println!("database: postgresql (prod profile)");
        println!("schema:   v{}", status.schema_version);
        println!("integrity: {}", status.integrity);
        println!("fingerprint: {}", status.fingerprint);
        println!(
            "rows: documents {} · versions {} · units {} · chunks {} · artifacts {} · edges {} · mentions {} · reviews {}",
            snap.documents,
            snap.versions,
            snap.units,
            snap.chunks,
            snap.artifacts,
            snap.relation_edges,
            snap.mentions,
            snap.review_items
        );
        println!("quarantine: {}", snap.quarantine_members);
        println!(
            "config: {} · profile {} · digest {}",
            config_path
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "defaults".to_owned()),
            config.storage.profile.as_str(),
            config_digest.short()
        );
        println!("privacy: hosted generation disabled; bind defaults to loopback");
        println!("models: {embedding}; no remote calls");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn make_source_artifact(
    corpus: Corpus,
    source_key: &str,
    source_url: &str,
    source_digest: Option<String>,
    sha256: Sha256Digest,
    byte_length: u64,
    retrieved_at: DateTime<Utc>,
    source_published_at: Option<DateTime<Utc>>,
    license_id: &str,
    local_path: &Path,
) -> frenchadmin_domain::SourceArtifact {
    let artifact_id = frenchadmin_domain::ArtifactId::from_digest(sha256);
    frenchadmin_domain::SourceArtifact {
        artifact_id,
        corpus,
        source_key: source_key.to_owned(),
        source_url: source_url.to_owned(),
        source_digest,
        sha256,
        byte_length,
        retrieved_at,
        source_published_at,
        license_id: license_id.to_owned(),
        local_path: local_path.display().to_string(),
    }
}

async fn ingest_to_postgres(
    pg: &PostgresStore,
    request: &IngestRequest,
    is_archive: bool,
    tax_only: bool,
) -> Result<serde_json::Value> {
    let artifact_store = ArtifactStore::new(&request.artifact_dir);
    artifact_store.ensure_layout()?;
    let run_id = uuid::Uuid::new_v4().to_string();
    let retrieved_at = Utc::now();
    let source_key = request.source_key.clone().unwrap_or_else(|| {
        request
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "source".to_owned())
    });
    let source_url = request
        .source_url
        .clone()
        .unwrap_or_else(|| format!("file://{}", request.path.display()));
    let max_bytes = request.settings.archive_limits.max_total_bytes;
    let raw_bytes = frenchadmin_corpus_dila::read_file_limited(&request.path, max_bytes)?;
    if let Some(expected) = request.expected_sha256 {
        frenchadmin_corpus_dila::verify_sha256_bytes(&raw_bytes, expected)?;
    } else if request.settings.require_checksum {
        bail!("source policy requires --sha256 checksum verification");
    }
    let stored = artifact_store.put_bytes(&raw_bytes)?;
    let source_artifact = make_source_artifact(
        request.corpus,
        &source_key,
        &source_url,
        request.expected_md5.clone(),
        stored.digest,
        stored.byte_length,
        retrieved_at,
        request.source_published_at,
        &request.license_id,
        &stored.path,
    );
    pg.put_source(&source_artifact).await?;

    let mut docs_n = 0i64;
    let mut vers_n = 0i64;
    let mut units_n = 0i64;
    let mut chunks_n = 0i64;
    let mut quarantined = 0i64;
    let mut skipped_non_tax = 0i64;

    if !is_archive {
        if tax_only
            && request.corpus == Corpus::Jade
            && !frenchadmin_parser::is_tax_jade_xml(&raw_bytes)
        {
            skipped_non_tax += 1;
        } else {
            let parsed = frenchadmin_parser::parse_member(
                request.corpus,
                &raw_bytes,
                &source_key,
                &source_artifact,
                retrieved_at,
                &request.chunk_spec,
                &request.settings.parse_limits,
            )?;
            for doc in &parsed.documents {
                if tax_only
                    && request.corpus == Corpus::Legi
                    && !frenchadmin_parser::is_tax_legi_parent(
                        doc.document.parent_source_id.as_deref(),
                    )
                {
                    skipped_non_tax += 1;
                    continue;
                }
                pg.put_parsed_document(doc).await?;
                docs_n += 1;
                vers_n += 1;
                units_n += doc.units.len() as i64;
                chunks_n += doc.chunks.len() as i64;
            }
        }
    } else {
        let format =
            frenchadmin_corpus_dila::archive_format_from_path(&request.path).ok_or_else(|| {
                anyhow::anyhow!("unsupported archive format: {}", request.path.display())
            })?;
        let extracted = frenchadmin_corpus_dila::extract_archive_with_format(
            &request.path,
            format,
            &request.settings.archive_limits,
            &artifact_store,
        )?;
        let mut bofip_pairs: std::collections::BTreeMap<
            String,
            (
                Option<frenchadmin_corpus_dila::ExtractedMember>,
                Option<frenchadmin_corpus_dila::ExtractedMember>,
            ),
        > = std::collections::BTreeMap::new();
        for member in extracted.members {
            if member.is_archive {
                continue;
            }
            if request.corpus == Corpus::Bofip {
                let p = Path::new(&member.logical_path);
                let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let dir = p
                    .parent()
                    .map(|d| d.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let entry = bofip_pairs.entry(dir).or_insert((None, None));
                if fname == "document.xml" {
                    entry.0 = Some(member);
                    continue;
                } else if fname == "data.html" {
                    entry.1 = Some(member);
                    continue;
                }
            }
            if !member.path.to_ascii_lowercase().ends_with(".xml") {
                continue;
            }
            if tax_only
                && request.corpus == Corpus::Legi
                && !frenchadmin_parser::is_tax_legi_archive_path(&member.logical_path)
            {
                skipped_non_tax += 1;
                continue;
            }
            let bytes = match std::fs::read(&member.local_path) {
                Ok(b) => b,
                Err(e) => {
                    quarantined += 1;
                    pg.put_quarantine_member(
                        &uuid::Uuid::new_v4().to_string(),
                        &source_artifact.artifact_id.0,
                        &member.logical_path,
                        Some(&member.digest.to_hex()),
                        "IO_ERROR",
                        &e.to_string(),
                    )
                    .await?;
                    continue;
                }
            };
            if tax_only
                && request.corpus == Corpus::Jade
                && !frenchadmin_parser::is_tax_jade_xml(&bytes)
            {
                skipped_non_tax += 1;
                continue;
            }
            let member_artifact = make_source_artifact(
                request.corpus,
                &member.logical_path,
                &format!("{}#{}", source_url, member.logical_path),
                None,
                member.digest,
                member.byte_length,
                retrieved_at,
                request.source_published_at,
                &request.license_id,
                &member.local_path,
            );
            match frenchadmin_parser::parse_member(
                request.corpus,
                &bytes,
                &member.logical_path,
                &member_artifact,
                retrieved_at,
                &request.chunk_spec,
                &request.settings.parse_limits,
            ) {
                Ok(parsed) => {
                    let kept: Vec<_> = parsed
                        .documents
                        .iter()
                        .filter(|doc| {
                            if tax_only
                                && request.corpus == Corpus::Legi
                                && !frenchadmin_parser::is_tax_legi_parent(
                                    doc.document.parent_source_id.as_deref(),
                                )
                            {
                                skipped_non_tax += 1;
                                false
                            } else {
                                true
                            }
                        })
                        .collect();
                    if !kept.is_empty() {
                        pg.put_source(&member_artifact).await?;
                        for doc in kept {
                            pg.put_parsed_document(doc).await?;
                            docs_n += 1;
                            vers_n += 1;
                            units_n += doc.units.len() as i64;
                            chunks_n += doc.chunks.len() as i64;
                        }
                    }
                }
                Err(err) => {
                    quarantined += 1;
                    pg.put_quarantine_member(
                        &uuid::Uuid::new_v4().to_string(),
                        &source_artifact.artifact_id.0,
                        &member.logical_path,
                        Some(&member.digest.to_hex()),
                        "PARSE_ERROR",
                        &err.to_string(),
                    )
                    .await?;
                }
            }
        }
        for (dir, (xml_opt, html_opt)) in bofip_pairs {
            let (Some(xml_m), Some(html_m)) = (xml_opt, html_opt) else {
                quarantined += 1;
                pg.put_quarantine_member(
                    &uuid::Uuid::new_v4().to_string(),
                    &source_artifact.artifact_id.0,
                    &dir,
                    None,
                    "ORPHAN_BOFIP_MEMBER",
                    "BOFiP directory is missing document.xml or data.html",
                )
                .await?;
                continue;
            };
            let (xml_b, html_b) = match (
                std::fs::read(&xml_m.local_path),
                std::fs::read(&html_m.local_path),
            ) {
                (Ok(x), Ok(h)) => (x, h),
                (Err(e), _) | (_, Err(e)) => {
                    quarantined += 1;
                    pg.put_quarantine_member(
                        &uuid::Uuid::new_v4().to_string(),
                        &source_artifact.artifact_id.0,
                        &dir,
                        Some(&xml_m.digest.to_hex()),
                        "IO_ERROR",
                        &e.to_string(),
                    )
                    .await?;
                    continue;
                }
            };
            let xml_artifact = make_source_artifact(
                Corpus::Bofip,
                &xml_m.logical_path,
                &format!("{}#{}", source_url, xml_m.logical_path),
                None,
                xml_m.digest,
                xml_m.byte_length,
                retrieved_at,
                request.source_published_at,
                &request.license_id,
                &xml_m.local_path,
            );
            pg.put_source(&xml_artifact).await?;
            match frenchadmin_parser::parse_bofip_member(
                &xml_b,
                &html_b,
                &xml_m.logical_path,
                &xml_artifact,
                retrieved_at,
                &request.chunk_spec,
                &request.settings.parse_limits,
            ) {
                Ok(parsed) => {
                    for doc in &parsed.documents {
                        pg.put_parsed_document(doc).await?;
                        docs_n += 1;
                        vers_n += 1;
                        units_n += doc.units.len() as i64;
                        chunks_n += doc.chunks.len() as i64;
                    }
                }
                Err(err) => {
                    quarantined += 1;
                    pg.put_quarantine_member(
                        &uuid::Uuid::new_v4().to_string(),
                        &source_artifact.artifact_id.0,
                        &dir,
                        Some(&xml_m.digest.to_hex()),
                        "PARSE_ERROR",
                        &err.to_string(),
                    )
                    .await?;
                }
            }
        }
    }

    if quarantined > 0 && !request.settings.allow_partial_generation {
        pg.put_ingest_run(
            &run_id,
            request.corpus,
            "failed",
            Some(&source_artifact.sha256.to_hex()),
            docs_n,
            vers_n,
            units_n,
            chunks_n,
        )
        .await?;
        bail!(
            "archive ingest had {quarantined} quarantined member(s); pass --allow-partial to accept"
        );
    }

    pg.put_ingest_run(
        &run_id,
        request.corpus,
        if quarantined > 0 {
            "partial"
        } else {
            "succeeded"
        },
        Some(&source_artifact.sha256.to_hex()),
        docs_n,
        vers_n,
        units_n,
        chunks_n,
    )
    .await?;

    Ok(json!({
        "run_id": run_id,
        "backend": "postgres",
        "source_key": source_key,
        "artifact_id": source_artifact.artifact_id.0,
        "documents": docs_n,
        "versions": vers_n,
        "units": units_n,
        "chunks": chunks_n,
        "quarantined": quarantined,
        "skipped_non_tax": skipped_non_tax,
        "tax_only": tax_only,
    }))
}
