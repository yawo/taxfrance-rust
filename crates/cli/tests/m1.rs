use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use tar::{Builder, EntryType, Header};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_frenchadmin")
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/legi")
        .join(name)
}

fn write_config(dir: &tempfile::TempDir) -> PathBuf {
    let path = dir.path().join("config.toml");
    let artifacts = dir.path().join("artifacts");
    let body = format!(
        "[storage]\nprofile = \"dev\"\nartifact_dir = \"{}\"\n",
        artifacts.display()
    );
    std::fs::write(&path, body).unwrap();
    path
}

fn run_raw(args: &[&str]) -> Output {
    Command::new(binary())
        .args(args)
        .output()
        .expect("run frenchadmin")
}

fn run(config: &Path, db: &Path, args: &[&str]) -> Output {
    Command::new(binary())
        .arg("--config")
        .arg(config)
        .arg("--db")
        .arg(db)
        .args(args)
        .output()
        .expect("run frenchadmin")
}

fn assert_ok(output: &Output, label: &str) {
    assert!(
        output.status.success(),
        "{label} failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_ok(config: &Path, db: &Path, args: &[&str]) -> Output {
    let output = run(config, db, args);
    assert_ok(&output, &format!("{args:?}"));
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

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = Builder::new(Vec::new());
    for (path, bytes) in entries {
        let mut header = Header::new_gnu();
        header.set_path(path).unwrap();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(EntryType::Regular);
        header.set_cksum();
        builder.append(&header, *bytes).unwrap();
    }
    let tar = builder.into_inner().unwrap();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&tar).unwrap();
    encoder.finish().unwrap()
}

fn tar_gz_with_raw_path(raw_name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut builder = Builder::new(Vec::new());
    let mut header = Header::new_gnu();
    header.set_path("safe.xml").unwrap();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    header.set_entry_type(EntryType::Regular);
    let raw = header.as_mut_bytes();
    raw[..100].fill(0);
    raw[..raw_name.len()].copy_from_slice(raw_name.as_bytes());
    header.set_cksum();
    builder.append(&header, bytes).unwrap();
    let tar = builder.into_inner().unwrap();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&tar).unwrap();
    encoder.finish().unwrap()
}

fn init(config: &Path, db: &Path) {
    run_ok(config, db, &["init"]);
}

#[test]
fn config_validate_and_show_enforce_safety_rules() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_config(&dir);
    let config_arg = config.to_str().unwrap();

    let validate = run_raw(&["config", "validate", "--file", config_arg]);
    assert_ok(&validate, "config validate");
    let text = String::from_utf8_lossy(&validate.stdout);
    assert!(text.contains("configuration valid"), "{text}");
    assert!(text.contains("digest"), "{text}");

    let show = run_raw(&["config", "show", "--file", config_arg, "--json"]);
    assert_ok(&show, "config show");
    let shown = json(&show);
    assert_eq!(shown["storage"]["profile"], "dev");
    assert_eq!(shown["privacy"]["hosted_generation_enabled"], false);
    assert_eq!(shown["privacy"]["bind"], "127.0.0.1:8080");
    assert_eq!(
        shown["network"]["allowed_hosts"][0],
        "echanges.dila.gouv.fr"
    );
    assert_eq!(shown["ingest"]["archive"]["max_nesting"], 0);

    let bad_profile = dir.path().join("bad-profile.toml");
    std::fs::write(
        &bad_profile,
        "[storage]\nprofile = \"dev\"\npostgres_url = \"postgres://localhost/db\"\n",
    )
    .unwrap();
    let output = run_raw(&[
        "config",
        "validate",
        "--file",
        bad_profile.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("storage.postgres_url"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let wildcard = dir.path().join("wildcard.toml");
    std::fs::write(
        &wildcard,
        "[network]\nallowed_hosts = [\"*.example.test\"]\n",
    )
    .unwrap();
    let output = run_raw(&["config", "validate", "--file", wildcard.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("network.allowed_hosts"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Later-milestone policy flags remain configurable rather than hard-blocked.
    let hosted = dir.path().join("hosted.toml");
    std::fs::write(&hosted, "[privacy]\nhosted_generation_enabled = true\n").unwrap();
    let output = run_raw(&["config", "validate", "--file", hosted.to_str().unwrap()]);
    assert_ok(&output, "hosted policy config validation");

    let unpinned_prod = dir.path().join("prod-unpinned.toml");
    std::fs::write(
        &unpinned_prod,
        "[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://user:secret@localhost/db\"\n",
    )
    .unwrap();
    let output = run_raw(&[
        "config",
        "validate",
        "--file",
        unpinned_prod.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("ingest.require_checksum"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let prod_ok = dir.path().join("prod-ok.toml");
    std::fs::write(
        &prod_ok,
        "[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://user:secret@localhost/db\"\n\n[ingest]\nrequire_checksum = true\n",
    )
    .unwrap();
    let shown = run_raw(&[
        "config",
        "show",
        "--file",
        prod_ok.to_str().unwrap(),
        "--json",
    ]);
    assert_ok(&shown, "prod config show");
    let shown_text = String::from_utf8_lossy(&shown.stdout);
    assert!(!shown_text.contains("secret"), "{shown_text}");
    assert!(
        shown_text.contains("[REDACTED]"),
        "expected redaction in {shown_text}"
    );

    let wildcard_host = dir.path().join("wildcard-host.toml");
    std::fs::write(
        &wildcard_host,
        "[network]\nallowed_hosts = [\"0.0.0.0:443\"]\n",
    )
    .unwrap();
    let output = run_raw(&[
        "config",
        "validate",
        "--file",
        wildcard_host.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("network.allowed_hosts"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let head_revision = dir.path().join("head-revision.toml");
    std::fs::write(
        &head_revision,
        "[models.embedding]\nprovider = \"fastembed\"\nmodel = \"BAAI/bge-m3\"\nrevision = \"HEAD\"\n",
    )
    .unwrap();
    let output = run_raw(&[
        "config",
        "validate",
        "--file",
        head_revision.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("models.embedding.revision"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let bad_limits = dir.path().join("limits.toml");
    std::fs::write(
        &bad_limits,
        "[ingest.archive]\nmax_member_bytes = 100\nmax_total_bytes = 10\n",
    )
    .unwrap();
    let output = run_raw(&["config", "validate", "--file", bad_limits.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("ingest.archive"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn ingest_verifies_expected_sha256() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_config(&dir);
    let db = dir.path().join("sha.sqlite3");
    init(&config, &db);

    let file = fixture("LEGIARTI000020194702.xml");
    let bytes = std::fs::read(&file).unwrap();
    let digest = sha256_hex(&bytes);
    let file_arg = file.to_str().unwrap();
    let expected = format!("sha256:{digest}");

    let mismatch = run(
        &config,
        &db,
        &[
            "ingest",
            "--file",
            file_arg,
            "--sha256",
            &sha256_hex(b"wrong bytes"),
        ],
    );
    assert!(!mismatch.status.success());
    assert!(
        String::from_utf8_lossy(&mismatch.stderr).contains("checksum mismatch"),
        "stderr: {}",
        String::from_utf8_lossy(&mismatch.stderr)
    );
    let status = json(&run_ok(&config, &db, &["status", "--json"]));
    assert_eq!(status["artifacts"], 0);
    assert_eq!(status["documents"], 0);
    let doctor = json(&run_ok(&config, &db, &["doctor", "--json"]));
    assert_eq!(doctor["quarantine"], 1);

    let ok = json(&run_ok(
        &config,
        &db,
        &[
            "ingest", "--file", file_arg, "--sha256", &expected, "--json",
        ],
    ));
    assert_eq!(ok["skipped"], false);
    assert_eq!(ok["documents"], 1);
    assert_eq!(ok["artifact_sha256"], digest);
}

#[test]
fn ingest_archive_builds_dag_and_skips_reruns() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_config(&dir);
    let db = dir.path().join("archive.sqlite3");
    init(&config, &db);

    let first = std::fs::read(fixture("LEGIARTI000020194702.xml")).unwrap();
    let second = std::fs::read(fixture("LEGIARTI000006304057.xml")).unwrap();
    let archive_bytes = tar_gz(&[
        ("LEGIARTI000020194702.xml", &first),
        ("LEGIARTI000006304057.xml", &second),
    ]);
    let archive_path = dir.path().join("legi.tar.gz");
    std::fs::write(&archive_path, &archive_bytes).unwrap();
    let archive_arg = archive_path.to_str().unwrap();
    let archive_sha = sha256_hex(&archive_bytes);

    let first_run = json(&run_ok(
        &config,
        &db,
        &[
            "ingest",
            "--archive",
            archive_arg,
            "--sha256",
            &archive_sha,
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    ));
    assert_eq!(first_run["state"], "succeeded");
    assert_eq!(first_run["accepted"], true);
    assert_eq!(first_run["skipped"], false);
    assert_eq!(first_run["documents"], 2);
    assert_eq!(first_run["members"].as_array().unwrap().len(), 2);
    assert_eq!(first_run["failures"].as_array().unwrap().len(), 0);
    assert_eq!(first_run["archive_sha256"], archive_sha);

    let status = json(&run_ok(&config, &db, &["status", "--json"]));
    assert_eq!(status["schema_version"], 5);
    assert_eq!(status["documents"], 2);
    assert_eq!(status["versions"], 2);
    assert_eq!(status["artifacts"], 3);
    assert_eq!(status["artifact_edges"], 2);
    assert_eq!(status["fts_rows"], status["chunks"]);

    let second_run = json(&run_ok(
        &config,
        &db,
        &[
            "ingest",
            "--archive",
            archive_arg,
            "--sha256",
            &archive_sha,
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    ));
    assert_eq!(second_run["skipped"], true);
    assert_eq!(second_run["fingerprint"], first_run["fingerprint"]);
    assert_eq!(second_run["documents"], 2);
    assert_eq!(second_run["manifest_digest"], first_run["manifest_digest"]);

    let status = json(&run_ok(&config, &db, &["status", "--json"]));
    assert_eq!(status["documents"], 2);
    assert_eq!(status["artifacts"], 3);
    assert_eq!(status["artifact_edges"], 2);

    let search = json(&run_ok(
        &config,
        &db,
        &["search", "associations d'avocats", "--json"],
    ));
    let hits = search["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    assert_eq!(hits[0]["document"]["source_id"], "LEGIARTI000006304057");
}

#[test]
fn archive_traversal_is_rejected_without_touching_the_filesystem() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_config(&dir);
    let db = dir.path().join("traversal.sqlite3");
    init(&config, &db);

    let archive_bytes = tar_gz_with_raw_path("../evil.xml", b"<evil/>");
    let archive_path = dir.path().join("evil.tar.gz");
    std::fs::write(&archive_path, &archive_bytes).unwrap();

    let output = run(
        &config,
        &db,
        &["ingest", "--archive", archive_path.to_str().unwrap()],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("parent directory traversal"),
        "stderr: {stderr}"
    );
    assert!(!dir.path().join("evil.xml").exists());
    assert!(!dir.path().join("artifacts").join("evil.xml").exists());

    let status = json(&run_ok(&config, &db, &["status", "--json"]));
    assert_eq!(status["documents"], 0);
    assert_eq!(status["artifacts"], 1);
    assert_eq!(status["artifact_edges"], 0);
}

#[test]
fn archive_member_failures_are_quarantined_and_partial_is_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_config(&dir);
    let db = dir.path().join("quarantine.sqlite3");
    init(&config, &db);

    let good = std::fs::read(fixture("LEGIARTI000020194702.xml")).unwrap();
    let archive_bytes = tar_gz(&[("good.xml", &good), ("bad.xml", b"<ARTICLE>not valid xml")]);
    let archive_path = dir.path().join("mixed.tar.gz");
    std::fs::write(&archive_path, &archive_bytes).unwrap();
    let archive_arg = archive_path.to_str().unwrap();

    let rejected = run(
        &config,
        &db,
        &[
            "ingest",
            "--archive",
            archive_arg,
            "--license",
            "Open Licence 2.0",
            "--json",
        ],
    );
    assert!(!rejected.status.success());
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("was not accepted"),
        "stderr: {}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    let rejected_report = json(&rejected);
    assert_eq!(rejected_report["accepted"], false);
    assert_eq!(rejected_report["state"], "failed");
    assert_eq!(rejected_report["members"].as_array().unwrap().len(), 1);
    assert_eq!(rejected_report["failures"].as_array().unwrap().len(), 1);
    assert_eq!(rejected_report["failures"][0]["path"], "bad.xml");

    let status = json(&run_ok(&config, &db, &["status", "--json"]));
    assert_eq!(status["documents"], 0);
    assert_eq!(status["versions"], 0);
    assert_eq!(status["artifacts"], 1);
    assert_eq!(status["artifact_edges"], 0);
    let doctor = json(&run_ok(&config, &db, &["doctor", "--json"]));
    assert_eq!(doctor["quarantine"], 1);
    assert_eq!(doctor["fts5"], true);

    let partial = json(&run_ok(
        &config,
        &db,
        &[
            "ingest",
            "--archive",
            archive_arg,
            "--license",
            "Open Licence 2.0",
            "--allow-partial",
            "--json",
        ],
    ));
    assert_eq!(partial["accepted"], true);
    assert_eq!(partial["state"], "partial");
    assert_eq!(partial["failures"].as_array().unwrap().len(), 1);
    assert_eq!(partial["members"][0]["skipped"], false);
    assert_eq!(partial["documents"], 1);

    let status = json(&run_ok(&config, &db, &["status", "--json"]));
    assert_eq!(status["documents"], 1);
    assert_eq!(status["versions"], 1);
    assert_eq!(status["artifacts"], 3);
    assert_eq!(status["artifact_edges"], 2);
    assert_eq!(status["corpora"][0]["latest_ingest"]["state"], "partial");
    let doctor = json(&run_ok(&config, &db, &["doctor", "--json"]));
    assert_eq!(doctor["quarantine"], 1);
}

#[test]
fn backup_restore_smoke_preserves_data_and_verifies_checksum() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_config(&dir);
    let db = dir.path().join("backup-source.sqlite3");
    init(&config, &db);

    let file = fixture("LEGIARTI000020194702.xml");
    run_ok(
        &config,
        &db,
        &[
            "ingest",
            "--file",
            file.to_str().unwrap(),
            "--license",
            "Open Licence 2.0",
        ],
    );
    let before = json(&run_ok(&config, &db, &["status", "--json"]));

    let backup_path = dir.path().join("backup.sqlite3");
    let backup = json(&run_ok(
        &config,
        &db,
        &[
            "db",
            "backup",
            "--to",
            backup_path.to_str().unwrap(),
            "--json",
        ],
    ));
    assert_eq!(backup["integrity"], "ok");
    assert_eq!(backup["schema_version"], 5);
    assert_eq!(backup["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(
        backup["byte_length"].as_u64().unwrap(),
        std::fs::metadata(&backup_path).unwrap().len()
    );
    let sha = backup["sha256"].as_str().unwrap();

    let restored_path = dir.path().join("restored.sqlite3");
    let restored = json(&run_ok(
        &config,
        &db,
        &[
            "db",
            "restore",
            "--from",
            backup_path.to_str().unwrap(),
            "--to",
            restored_path.to_str().unwrap(),
            "--sha256",
            sha,
            "--json",
        ],
    ));
    assert_eq!(restored["sha256"], backup["sha256"]);
    assert_eq!(restored["byte_length"], backup["byte_length"]);
    assert_eq!(restored["integrity"], "ok");

    let after = json(&run_ok(&config, &restored_path, &["status", "--json"]));
    assert_eq!(after["schema_version"], 5);
    assert_eq!(after["documents"], before["documents"]);
    assert_eq!(after["versions"], before["versions"]);
    assert_eq!(after["units"], before["units"]);
    assert_eq!(after["chunks"], before["chunks"]);
    assert_eq!(after["artifacts"], before["artifacts"]);
    assert_eq!(after["fts_rows"], before["fts_rows"]);
    assert_eq!(after["fingerprint"], before["fingerprint"]);

    let wrong_restore = dir.path().join("wrong-restore.sqlite3");
    let wrong = run(
        &config,
        &db,
        &[
            "db",
            "restore",
            "--from",
            backup_path.to_str().unwrap(),
            "--to",
            wrong_restore.to_str().unwrap(),
            "--sha256",
            &sha256_hex(b"wrong backup"),
        ],
    );
    assert!(!wrong.status.success());
    assert!(
        String::from_utf8_lossy(&wrong.stderr).contains("checksum mismatch"),
        "stderr: {}",
        String::from_utf8_lossy(&wrong.stderr)
    );
    assert!(!wrong_restore.exists());
}

#[test]
fn restore_requires_an_expected_checksum() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_config(&dir);
    let db = dir.path().join("restore-check.sqlite3");
    init(&config, &db);
    let backup_path = dir.path().join("backup-check.sqlite3");
    run_ok(
        &config,
        &db,
        &["db", "backup", "--to", backup_path.to_str().unwrap()],
    );
    let destination = dir.path().join("restored-without-checksum.sqlite3");
    let output = run(
        &config,
        &db,
        &[
            "db",
            "restore",
            "--from",
            backup_path.to_str().unwrap(),
            "--to",
            destination.to_str().unwrap(),
        ],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("requires --sha256"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!destination.exists());
}

#[test]
fn serve_allow_remote_enforces_auth_and_tls_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let config = write_config(&dir);
    let db = dir.path().join("serve-remote.sqlite3");
    init(&config, &db);
    let output = run(
        &config,
        &db,
        &["serve", "--addr", "0.0.0.0:0", "--allow-remote"],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("tls_terminated_by_proxy") || stderr.contains("auth_token_env"),
        "stderr: {stderr}"
    );
}
