#![cfg(debug_assertions)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_frenchadmin")
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/legi")
        .join(name)
}

fn config_for(db: &Path) -> PathBuf {
    let config = db.with_extension("toml");
    if !config.exists() {
        let artifacts = db.parent().unwrap().join("artifacts");
        let body = format!(
            "[storage]\nprofile = \"dev\"\nartifact_dir = \"{}\"\n",
            artifacts.display()
        );
        std::fs::write(&config, body).unwrap();
    }
    config
}

fn run(db: &Path, args: &[&str]) -> Output {
    Command::new(binary())
        .arg("--config")
        .arg(config_for(db))
        .arg("--db")
        .arg(db)
        .args(args)
        .output()
        .expect("run frenchadmin")
}

fn run_ok(db: &Path, args: &[&str]) -> Output {
    let output = run(db, args);
    assert!(
        output.status.success(),
        "command failed: {:?}\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn init(db: &Path) {
    run_ok(db, &["init"]);
}

#[test]
fn repeated_ingest_has_stable_ids_and_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.sqlite3");
    init(&db);

    let file = fixture("LEGIARTI000020194702.xml");
    let file_arg = file.to_str().unwrap();
    let first = json(&run_ok(
        &db,
        &[
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    ));
    assert_eq!(first["skipped"], false);
    assert_eq!(first["documents"], 1);
    assert_eq!(first["versions"], 1);
    assert!(first["chunks"].as_u64().unwrap() >= 1);
    assert!(!first["document_ids"].as_array().unwrap().is_empty());
    assert!(!first["version_ids"].as_array().unwrap().is_empty());
    assert_eq!(first["artifact_id"].as_str().unwrap().len(), 7 + 64);

    let second = json(&run_ok(
        &db,
        &[
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    ));
    assert_eq!(second["skipped"], true);
    assert_eq!(second["fingerprint"], first["fingerprint"]);
    assert_eq!(second["document_ids"], first["document_ids"]);
    assert_eq!(second["version_ids"], first["version_ids"]);
    assert_eq!(second["documents"], first["documents"]);
    assert_eq!(second["versions"], first["versions"]);
    assert_eq!(second["units"], first["units"]);
    assert_eq!(second["chunks"], first["chunks"]);

    let status = json(&run_ok(&db, &["status", "--json"]));
    assert_eq!(status["documents"], 1);
    assert_eq!(status["versions"], 1);
    assert_eq!(status["artifacts"], 1);
    assert_eq!(status["fts_rows"], status["chunks"]);

    let doctor = json(&run_ok(&db, &["doctor", "--json"]));
    assert_eq!(doctor["fts5"], true);
    assert_eq!(doctor["privacy"]["remote_bind_requires_flag"], true);
    assert_eq!(doctor["model"]["remote_calls"], false);
}

#[test]
fn forced_stop_after_parse_resumes_without_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("resume-parse.sqlite3");
    init(&db);
    let file = fixture("LEGIARTI000020194702.xml");
    let file_arg = file.to_str().unwrap();

    let crashed = Command::new(binary())
        .arg("--config")
        .arg(config_for(&db))
        .arg("--db")
        .arg(&db)
        .args([
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
        ])
        .env("FRENCHADMIN_TEST_CRASH_AFTER", "parse")
        .output()
        .unwrap();
    assert!(!crashed.status.success());

    let after_crash = json(&run_ok(&db, &["status", "--json"]));
    assert_eq!(after_crash["documents"], 0);
    assert_eq!(after_crash["versions"], 0);
    assert_eq!(after_crash["chunks"], 0);
    assert_eq!(after_crash["artifacts"], 1);

    let in_progress = run(
        &db,
        &[
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
        ],
    );
    assert!(!in_progress.status.success());
    assert!(
        String::from_utf8_lossy(&in_progress.stderr).contains("already running"),
        "stderr: {}",
        String::from_utf8_lossy(&in_progress.stderr)
    );

    let resumed = json(&run_ok(
        &db,
        &[
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
            "--resume",
            "--json",
        ],
    ));
    assert_eq!(resumed["skipped"], false);
    assert_eq!(resumed["documents"], 1);
    assert_eq!(resumed["versions"], 1);

    let status = json(&run_ok(&db, &["status", "--json"]));
    assert_eq!(status["documents"], 1);
    assert_eq!(status["versions"], 1);
    assert_eq!(status["units"], resumed["units"]);
    assert_eq!(status["chunks"], resumed["chunks"]);
    assert_eq!(status["artifacts"], 1);
    assert_eq!(status["fts_rows"], resolved_u64(&resumed["chunks"]));

    let skipped = json(&run_ok(
        &db,
        &[
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    ));
    assert_eq!(skipped["skipped"], true);
    assert_eq!(skipped["fingerprint"], resumed["fingerprint"]);
    assert_eq!(skipped["document_ids"], resumed["document_ids"]);
}

#[test]
fn forced_stop_before_success_resumes_without_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("resume-before-success.sqlite3");
    init(&db);
    let file = fixture("LEGIARTI000020194702.xml");
    let file_arg = file.to_str().unwrap();

    let crashed = Command::new(binary())
        .arg("--config")
        .arg(config_for(&db))
        .arg("--db")
        .arg(&db)
        .args([
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
        ])
        .env("FRENCHADMIN_TEST_CRASH_AFTER", "before_success")
        .output()
        .unwrap();
    assert!(!crashed.status.success());

    // Staged parse results are not visible until the generation is promoted.
    let after_crash = json(&run_ok(&db, &["status", "--json"]));
    assert_eq!(after_crash["documents"], 0);
    assert_eq!(after_crash["versions"], 0);
    assert_eq!(after_crash["units"], 0);
    assert_eq!(after_crash["chunks"], 0);
    assert_eq!(after_crash["fts_rows"], 0);
    assert_eq!(after_crash["artifacts"], 1);

    let resumed = json(&run_ok(
        &db,
        &[
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
            "--resume",
            "--json",
        ],
    ));
    assert_eq!(resumed["skipped"], false);
    assert_eq!(resumed["documents"], 1);
    assert_eq!(resumed["versions"], 1);
    assert_eq!(resumed["units"], 1);

    let after_resume = json(&run_ok(&db, &["status", "--json"]));
    assert_eq!(after_resume["documents"], 1);
    assert_eq!(after_resume["versions"], 1);
    assert_eq!(after_resume["units"], 1);
    assert_eq!(after_resume["chunks"], resumed["chunks"]);
    assert_eq!(after_resume["fts_rows"], after_resume["chunks"]);
    assert_eq!(after_resume["artifacts"], 1);

    let skipped = json(&run_ok(
        &db,
        &[
            "ingest",
            "--file",
            file_arg,
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    ));
    assert_eq!(skipped["skipped"], true);
    assert_eq!(skipped["fingerprint"], resumed["fingerprint"]);
}

#[test]
fn ingests_multiple_real_legi_fixtures() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("multi.sqlite3");
    init(&db);

    let first_file = fixture("LEGIARTI000020194702.xml");
    let second_file = fixture("LEGIARTI000006304057.xml");
    let first = json(&run_ok(
        &db,
        &[
            "ingest",
            "--file",
            first_file.to_str().unwrap(),
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    ));
    let second = json(&run_ok(
        &db,
        &[
            "ingest",
            "--file",
            second_file.to_str().unwrap(),
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    ));
    assert_ne!(first["document_ids"][0], second["document_ids"][0]);

    let status = json(&run_ok(&db, &["status", "--json"]));
    assert_eq!(status["documents"], 2);
    assert_eq!(status["versions"], 2);
    assert_eq!(status["artifacts"], 2);
    assert_eq!(status["corpora"][0]["documents"], 2);

    let search = json(&run_ok(
        &db,
        &["search", "associations d'avocats", "--json"],
    ));
    let hits = search["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    assert_eq!(hits[0]["document"]["source_id"], "LEGIARTI000006304057");
}

#[test]
fn serve_refuses_non_loopback_without_explicit_flag() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("serve.sqlite3");
    init(&db);

    let output = run(&db, &["serve", "--addr", "0.0.0.0:0"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("refusing to bind non-loopback"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn resolved_u64(value: &Value) -> u64 {
    value.as_u64().unwrap()
}
