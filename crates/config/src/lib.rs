//! Schema-validated TOML configuration.
//!
//! Configuration is typed, rejects unknown keys and validates profile-specific
//! options before any runtime component receives it. Secrets are references,
//! never literal values in this file.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use frenchadmin_corpus_dila::ArchiveLimits;
use frenchadmin_domain::{CanonicalHasher, Sha256Digest};
use frenchadmin_parser::ParseLimits;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TOML parse error: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("config serialization error: {0}")]
    Serialize(String),
    #[error("{field}: {message}")]
    Invalid { field: String, message: String },
}

impl ConfigError {
    fn invalid(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Invalid {
            field: field.into(),
            message: message.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    Dev,
    Prod,
}

impl Profile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Prod => "prod",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    pub profile: Profile,
    pub sqlite_path: Option<PathBuf>,
    pub postgres_url: Option<String>,
    pub artifact_dir: PathBuf,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            profile: Profile::Dev,
            sqlite_path: None,
            postgres_url: None,
            artifact_dir: PathBuf::from("./state/artifacts"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IngestConfig {
    pub archive: ArchiveLimits,
    pub parse: ParseLimits,
    /// Reject sources that do not provide an expected SHA-256 (production
    /// requires this).
    pub require_checksum: bool,
    /// Explicit opt-out allowing a source without an expected checksum. It is
    /// rejected in production.
    pub accept_without_checksum: bool,
    pub allow_partial_generation: bool,
    pub worker_count: usize,
    pub batch_size: usize,
    pub retention_days: u32,
}

impl Default for IngestConfig {
    fn default() -> Self {
        Self {
            archive: ArchiveLimits::default(),
            parse: ParseLimits::default(),
            require_checksum: false,
            accept_without_checksum: false,
            allow_partial_generation: false,
            worker_count: 2,
            batch_size: 16,
            retention_days: 30,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    pub allowed_hosts: Vec<String>,
    pub allow_http: bool,
    pub timeout_seconds: u64,
    pub bytes_per_second: u64,
    pub max_download_bytes: u64,
    pub retries: u32,
    pub retry_backoff_ms: u64,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            allowed_hosts: vec!["echanges.dila.gouv.fr".to_owned()],
            allow_http: false,
            timeout_seconds: 60,
            bytes_per_second: 5 * 1024 * 1024,
            max_download_bytes: 2 * 1024 * 1024 * 1024,
            retries: 3,
            retry_backoff_ms: 500,
        }
    }
}

/// Per-source acquisition, extraction and retention policy.
///
/// A source can override the global defaults with `[sources.<name>]` in TOML
/// (for example `[sources.legi]`). Production requires every configured source
/// to pin its feed manifest digest.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourceConfig {
    pub allowed_hosts: Vec<String>,
    pub bytes_per_second: u64,
    pub timeout_seconds: u64,
    pub retries: u32,
    pub retry_backoff_ms: u64,
    pub max_archive_expansion_bytes: u64,
    pub max_archive_expansion_ratio: u64,
    pub worker_count: usize,
    pub batch_size: usize,
    pub retention_days: u32,
    pub require_checksum: bool,
    pub accept_without_checksum: bool,
    /// SHA-256 digest of the pinned feed manifest for this source.
    pub feed_manifest_sha256: Option<String>,
}

impl Default for SourceConfig {
    fn default() -> Self {
        Self {
            allowed_hosts: vec!["echanges.dila.gouv.fr".to_owned()],
            bytes_per_second: 5 * 1024 * 1024,
            timeout_seconds: 60,
            retries: 3,
            retry_backoff_ms: 500,
            max_archive_expansion_bytes: 1024 * 1024 * 1024,
            max_archive_expansion_ratio: 200,
            worker_count: 2,
            batch_size: 16,
            retention_days: 30,
            require_checksum: true,
            accept_without_checksum: false,
            feed_manifest_sha256: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrivacyConfig {
    pub bind: SocketAddr,
    pub allow_remote: bool,
    pub require_auth_for_remote: bool,
    pub hosted_generation_enabled: bool,
    pub retain_user_queries: bool,
    /// Environment variable holding the bearer token used when remote access
    /// is enabled. The token itself is never stored in configuration.
    pub auth_token_env: Option<String>,
    /// Explicit acknowledgement that TLS is terminated by a reverse proxy in
    /// front of the local service.
    pub tls_terminated_by_proxy: bool,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            allow_remote: false,
            require_auth_for_remote: true,
            hosted_generation_enabled: false,
            retain_user_queries: false,
            auth_token_env: None,
            tls_terminated_by_proxy: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetrievalConfig {
    pub default_max_hops: u32,
    pub require_facts_date_for_applicability: bool,
}

impl Default for RetrievalConfig {
    fn default() -> Self {
        Self {
            default_max_hops: 1,
            require_facts_date_for_applicability: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelsConfig {
    pub embedding: Option<ModelConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelConfig {
    pub provider: String,
    pub model: String,
    pub revision: String,
    #[serde(default = "default_device")]
    pub device: String,
    #[serde(default = "default_batch_size")]
    pub batch_size: usize,
}

fn default_device() -> String {
    "cpu".to_owned()
}

fn default_batch_size() -> usize {
    16
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppConfig {
    pub storage: StorageConfig,
    pub ingest: IngestConfig,
    pub network: NetworkConfig,
    pub sources: BTreeMap<String, SourceConfig>,
    pub privacy: PrivacyConfig,
    pub retrieval: RetrievalConfig,
    pub models: ModelsConfig,
}

impl AppConfig {
    pub fn from_toml(input: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(input)?;
        config.validate()?;
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let input = std::fs::read_to_string(path)?;
        Self::from_toml(&input)
    }

    pub fn to_toml(&self) -> Result<String, ConfigError> {
        toml::to_string_pretty(self)
            .map_err(|error| ConfigError::invalid("config", error.to_string()))
    }

    /// Effective policy for a source without a `[sources.<name>]` override,
    /// inherited from the global network/ingest defaults.
    pub fn default_source_config(&self) -> SourceConfig {
        SourceConfig {
            allowed_hosts: self.network.allowed_hosts.clone(),
            bytes_per_second: self.network.bytes_per_second,
            timeout_seconds: self.network.timeout_seconds,
            retries: self.network.retries,
            retry_backoff_ms: self.network.retry_backoff_ms,
            max_archive_expansion_bytes: self.ingest.archive.max_total_bytes,
            max_archive_expansion_ratio: self.ingest.archive.max_compression_ratio,
            worker_count: self.ingest.worker_count,
            batch_size: self.ingest.batch_size,
            retention_days: self.ingest.retention_days,
            require_checksum: self.ingest.require_checksum,
            accept_without_checksum: self.ingest.accept_without_checksum,
            feed_manifest_sha256: None,
        }
    }

    /// Resolve an explicit `[sources.<name>]` policy or the inherited default.
    pub fn effective_source_config(&self, name: Option<&str>) -> Result<SourceConfig, ConfigError> {
        match name {
            Some(name) => self.sources.get(name).cloned().ok_or_else(|| {
                ConfigError::invalid(
                    format!("sources.{name}"),
                    "requested source policy is not configured",
                )
            }),
            None => Ok(self.default_source_config()),
        }
    }

    pub fn digest(&self) -> Result<Sha256Digest, ConfigError> {
        let mut hasher = CanonicalHasher::new("frenchadmin.config/v1");
        let encoded =
            serde_json::to_vec(self).map_err(|error| ConfigError::Serialize(error.to_string()))?;
        hasher.field("config", &encoded);
        Ok(hasher.finish())
    }

    /// Return a copy safe for display/logging with secret-bearing fields
    /// replaced by a placeholder.
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        if copy.storage.postgres_url.is_some() {
            copy.storage.postgres_url = Some("[REDACTED]".to_owned());
        }
        copy
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        match self.storage.profile {
            Profile::Dev => {
                if self.storage.postgres_url.is_some() {
                    return Err(ConfigError::invalid(
                        "storage.postgres_url",
                        "PostgreSQL options are only valid with the prod profile",
                    ));
                }
            }
            Profile::Prod => {
                if self.storage.sqlite_path.is_some() {
                    return Err(ConfigError::invalid(
                        "storage.sqlite_path",
                        "SQLite paths are only valid with the dev profile",
                    ));
                }
                if self.storage.postgres_url.is_none() {
                    return Err(ConfigError::invalid(
                        "storage.postgres_url",
                        "the prod profile requires storage.postgres_url",
                    ));
                }
            }
        }
        if self.storage.artifact_dir.as_os_str().is_empty() {
            return Err(ConfigError::invalid(
                "storage.artifact_dir",
                "artifact directory must not be empty",
            ));
        }

        if let Some(error) = self.ingest.archive.validate().into_iter().next() {
            return Err(ConfigError::invalid("ingest.archive", error));
        }
        if let Some(error) = self.ingest.parse.validate().into_iter().next() {
            return Err(ConfigError::invalid("ingest.parse", error));
        }
        if self.ingest.worker_count == 0 {
            return Err(ConfigError::invalid(
                "ingest.worker_count",
                "worker count must be greater than zero",
            ));
        }
        if self.ingest.batch_size == 0 {
            return Err(ConfigError::invalid(
                "ingest.batch_size",
                "batch size must be greater than zero",
            ));
        }
        if self.ingest.retention_days == 0 {
            return Err(ConfigError::invalid(
                "ingest.retention_days",
                "retention must be at least one day",
            ));
        }

        if self.network.allowed_hosts.is_empty() {
            return Err(ConfigError::invalid(
                "network.allowed_hosts",
                "at least one allowlisted host is required",
            ));
        }
        for host in &self.network.allowed_hosts {
            validate_host("network.allowed_hosts", host)?;
        }
        if self.network.timeout_seconds == 0 {
            return Err(ConfigError::invalid(
                "network.timeout_seconds",
                "timeout must be greater than zero",
            ));
        }
        if self.network.bytes_per_second == 0 {
            return Err(ConfigError::invalid(
                "network.bytes_per_second",
                "rate limit must be greater than zero",
            ));
        }
        if self.network.max_download_bytes == 0 {
            return Err(ConfigError::invalid(
                "network.max_download_bytes",
                "download cap must be greater than zero",
            ));
        }
        if self.network.retry_backoff_ms == 0 {
            return Err(ConfigError::invalid(
                "network.retry_backoff_ms",
                "retry backoff must be greater than zero",
            ));
        }

        for (name, source) in &self.sources {
            let field = |suffix: &str| {
                if name.is_empty() {
                    format!("sources.{suffix}")
                } else {
                    format!("sources.{name}.{suffix}")
                }
            };
            if name.trim().is_empty() || name.trim() != name {
                return Err(ConfigError::invalid(
                    "sources",
                    "source names must be non-empty without surrounding whitespace",
                ));
            }
            if source.allowed_hosts.is_empty() {
                return Err(ConfigError::invalid(
                    field("allowed_hosts"),
                    "at least one allowlisted host is required",
                ));
            }
            for host in &source.allowed_hosts {
                validate_host(&field("allowed_hosts"), host)?;
            }
            if source.bytes_per_second == 0 {
                return Err(ConfigError::invalid(
                    field("bytes_per_second"),
                    "rate limit must be greater than zero",
                ));
            }
            if source.timeout_seconds == 0 {
                return Err(ConfigError::invalid(
                    field("timeout_seconds"),
                    "timeout must be greater than zero",
                ));
            }
            if source.retry_backoff_ms == 0 {
                return Err(ConfigError::invalid(
                    field("retry_backoff_ms"),
                    "retry backoff must be greater than zero",
                ));
            }
            if source.max_archive_expansion_bytes == 0 {
                return Err(ConfigError::invalid(
                    field("max_archive_expansion_bytes"),
                    "maximum archive expansion must be greater than zero",
                ));
            }
            if source.max_archive_expansion_ratio == 0 {
                return Err(ConfigError::invalid(
                    field("max_archive_expansion_ratio"),
                    "maximum archive expansion ratio must be greater than zero",
                ));
            }
            if source.worker_count == 0 {
                return Err(ConfigError::invalid(
                    field("worker_count"),
                    "worker count must be greater than zero",
                ));
            }
            if source.batch_size == 0 {
                return Err(ConfigError::invalid(
                    field("batch_size"),
                    "batch size must be greater than zero",
                ));
            }
            if source.retention_days == 0 {
                return Err(ConfigError::invalid(
                    field("retention_days"),
                    "retention must be at least one day",
                ));
            }
            if let Some(manifest) = &source.feed_manifest_sha256
                && let Err(error) = Sha256Digest::parse_hex(manifest)
            {
                return Err(ConfigError::invalid(
                    field("feed_manifest_sha256"),
                    format!("invalid SHA-256 digest: {error}"),
                ));
            }
        }

        if self.storage.profile == Profile::Prod {
            if !self.ingest.require_checksum {
                return Err(ConfigError::invalid(
                    "ingest.require_checksum",
                    "production requires source SHA-256 checksums",
                ));
            }
            if self.ingest.accept_without_checksum {
                return Err(ConfigError::invalid(
                    "ingest.accept_without_checksum",
                    "production does not allow accepting sources without checksums",
                ));
            }
            for (name, source) in &self.sources {
                if !source.require_checksum || source.accept_without_checksum {
                    return Err(ConfigError::invalid(
                        format!("sources.{name}.require_checksum"),
                        "production requires per-source SHA-256 checksums",
                    ));
                }
                if source.feed_manifest_sha256.is_none() {
                    return Err(ConfigError::invalid(
                        format!("sources.{name}.feed_manifest_sha256"),
                        "production requires pinned feed manifests",
                    ));
                }
            }
        }

        if !self.privacy.allow_remote && !self.privacy.bind.ip().is_loopback() {
            return Err(ConfigError::invalid(
                "privacy.bind",
                "non-loopback binds require privacy.allow_remote = true",
            ));
        }
        if self.privacy.allow_remote {
            if !self.privacy.require_auth_for_remote {
                return Err(ConfigError::invalid(
                    "privacy.require_auth_for_remote",
                    "remote binds require authentication",
                ));
            }
            if !self.privacy.tls_terminated_by_proxy {
                return Err(ConfigError::invalid(
                    "privacy.tls_terminated_by_proxy",
                    "remote binds require TLS or a TLS-terminating reverse proxy",
                ));
            }
            if self
                .privacy
                .auth_token_env
                .as_deref()
                .is_none_or(str::is_empty)
            {
                return Err(ConfigError::invalid(
                    "privacy.auth_token_env",
                    "remote binds require an environment variable holding the API bearer token",
                ));
            }
        }
        if let Some(name) = &self.privacy.auth_token_env
            && (name.is_empty()
                || name.trim() != name
                || !name
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_'))
        {
            return Err(ConfigError::invalid(
                "privacy.auth_token_env",
                "authentication token environment variable name is invalid",
            ));
        }

        if let Some(model) = &self.models.embedding {
            if model.provider.trim().is_empty() {
                return Err(ConfigError::invalid(
                    "models.embedding.provider",
                    "provider must not be empty",
                ));
            }
            if model.model.trim().is_empty() {
                return Err(ConfigError::invalid(
                    "models.embedding.model",
                    "model must not be empty",
                ));
            }
            validate_pinned_revision("models.embedding.revision", &model.revision)?;
            if model.device.trim().is_empty() {
                return Err(ConfigError::invalid(
                    "models.embedding.device",
                    "device must not be empty",
                ));
            }
            if model.batch_size == 0 {
                return Err(ConfigError::invalid(
                    "models.embedding.batch_size",
                    "batch size must be greater than zero",
                ));
            }
        }

        Ok(())
    }
}

fn validate_pinned_revision(field: &str, revision: &str) -> Result<(), ConfigError> {
    let invalid = || {
        ConfigError::invalid(
            field,
            "model revision must be a pinned commit, tag or digest",
        )
    };
    if revision.is_empty()
        || revision.trim() != revision
        || revision.chars().any(char::is_whitespace)
    {
        return Err(invalid());
    }
    let lower = revision.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "latest" | "head" | "main" | "master" | "develop" | "dev" | "trunk" | "stable" | "*"
    ) || lower.starts_with("refs/heads/")
        || lower.starts_with("origin/")
        || lower.starts_with("upstream/")
        || revision.contains('*')
    {
        return Err(invalid());
    }
    Ok(())
}

fn validate_host(field: &str, host: &str) -> Result<(), ConfigError> {
    let invalid = |message: &str| ConfigError::invalid(field, message);
    if host.trim() != host || host.is_empty() {
        return Err(invalid(
            "host entries must be non-empty without surrounding whitespace",
        ));
    }
    if host.contains('*')
        || host.contains("://")
        || host.contains('/')
        || host.contains('@')
        || host.chars().any(char::is_whitespace)
    {
        return Err(invalid(
            "allowed hosts must be bare hostnames, not wildcards, schemes or URLs",
        ));
    }

    let hostname = if let Some(rest) = host.strip_prefix('[') {
        let Some((inside, after)) = rest.split_once(']') else {
            return Err(invalid("unterminated bracketed IPv6 host entry"));
        };
        if inside.is_empty() {
            return Err(invalid("allowed hosts must name a concrete remote host"));
        }
        if !after.is_empty() {
            let Some(port) = after.strip_prefix(':') else {
                return Err(invalid("invalid bracketed host entry"));
            };
            validate_port(port, field)?;
        }
        inside
    } else {
        match host.matches(':').count() {
            0 => host,
            1 => {
                let (name, port) = host
                    .split_once(':')
                    .expect("single colon split must succeed");
                validate_port(port, field)?;
                name
            }
            _ => host,
        }
    };
    if hostname.is_empty() {
        return Err(invalid("allowed hosts must name a concrete remote host"));
    }
    if let Ok(ip) = hostname.parse::<IpAddr>() {
        if ip.is_unspecified() {
            return Err(invalid("allowed hosts must name a concrete remote host"));
        }
        return Ok(());
    }
    if hostname.contains(':') {
        return Err(invalid("invalid IPv6 host literal"));
    }
    if hostname.contains("..")
        || hostname.starts_with('.')
        || hostname.ends_with('.')
        || !hostname
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '.'))
    {
        return Err(invalid("allowed hosts must be bare hostnames"));
    }
    Ok(())
}

fn validate_port(port: &str, field: &str) -> Result<(), ConfigError> {
    if port.is_empty()
        || !port.chars().all(|character| character.is_ascii_digit())
        || port.parse::<u16>().map(|value| value == 0).unwrap_or(true)
    {
        return Err(ConfigError::invalid(
            field,
            "allowed host ports must be between 1 and 65535",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_digest_is_stable() {
        let config = AppConfig::default();
        config.validate().unwrap();
        assert_eq!(
            config.digest().unwrap(),
            AppConfig::default().digest().unwrap()
        );
        assert_eq!(config.storage.profile, Profile::Dev);
        assert!(config.privacy.bind.ip().is_loopback());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let error = AppConfig::from_toml("[storage]\nunknown = true\n").unwrap_err();
        assert!(matches!(error, ConfigError::Toml(_)), "{error}");
    }

    #[test]
    fn profile_only_options_are_rejected() {
        let dev = AppConfig::from_toml(
            "[storage]\nprofile = \"dev\"\npostgres_url = \"postgres://localhost/db\"\n",
        )
        .unwrap_err();
        assert!(dev.to_string().contains("storage.postgres_url"), "{dev}");

        let prod = AppConfig::from_toml(
            "[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://localhost/db\"\nsqlite_path = \"/tmp/a.db\"\n",
        )
        .unwrap_err();
        assert!(prod.to_string().contains("storage.sqlite_path"), "{prod}");

        let prod = AppConfig::from_toml("[storage]\nprofile = \"prod\"\n").unwrap_err();
        assert!(prod.to_string().contains("storage.postgres_url"), "{prod}");

        AppConfig::from_toml(
            "[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://localhost/db\"\n\n[ingest]\nrequire_checksum = true\n",
        )
        .unwrap();
    }

    #[test]
    fn production_requires_checksums_and_pinned_source_manifests() {
        let missing_checksum = AppConfig::from_toml(
            "[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://localhost/db\"\n",
        )
        .unwrap_err();
        assert!(
            missing_checksum
                .to_string()
                .contains("ingest.require_checksum"),
            "{missing_checksum}"
        );

        let accept = AppConfig::from_toml(
            "# storage\n[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://localhost/db\"\n\n[ingest]\nrequire_checksum = true\naccept_without_checksum = true\n",
        )
        .unwrap_err();
        assert!(
            accept
                .to_string()
                .contains("ingest.accept_without_checksum"),
            "{accept}"
        );

        let unpinned = AppConfig::from_toml(
            "[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://localhost/db\"\n\n[ingest]\nrequire_checksum = true\n\n[sources.legi]\nallowed_hosts = [\"echanges.dila.gouv.fr\"]\n",
        )
        .unwrap_err();
        assert!(
            unpinned.to_string().contains("feed_manifest_sha256"),
            "{unpinned}"
        );

        let digest = "a".repeat(64);
        AppConfig::from_toml(&format!(
            "[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://localhost/db\"\n\n[ingest]\nrequire_checksum = true\n\n[sources.legi]\nfeed_manifest_sha256 = \"{digest}\"\n"
        ))
        .unwrap();
    }

    #[test]
    fn effective_source_policy_inherits_defaults_and_override_wins() {
        let mut config = AppConfig::default();
        config.network.allowed_hosts = vec!["echanges.dila.gouv.fr".to_owned()];
        config.network.bytes_per_second = 1234;
        config.ingest.archive.max_total_bytes = 4096;
        config.ingest.archive.max_compression_ratio = 17;
        config.ingest.worker_count = 3;
        config.ingest.batch_size = 9;
        config.ingest.retention_days = 11;
        config.ingest.require_checksum = true;

        let inherited = config.effective_source_config(None).unwrap();
        assert_eq!(inherited.allowed_hosts, config.network.allowed_hosts);
        assert_eq!(inherited.bytes_per_second, 1234);
        assert_eq!(inherited.max_archive_expansion_bytes, 4096);
        assert_eq!(inherited.max_archive_expansion_ratio, 17);
        assert_eq!(inherited.worker_count, 3);
        assert_eq!(inherited.batch_size, 9);
        assert_eq!(inherited.retention_days, 11);
        assert!(inherited.require_checksum);

        let overridden = AppConfig::from_toml(
            "[sources.legi]\nallowed_hosts = [\"echanges.dila.gouv.fr\"]\nbytes_per_second = 99\nmax_archive_expansion_bytes = 1024\nmax_archive_expansion_ratio = 5\n",
        )
        .unwrap();
        let policy = overridden.effective_source_config(Some("legi")).unwrap();
        assert_eq!(policy.bytes_per_second, 99);
        assert_eq!(policy.max_archive_expansion_bytes, 1024);
        assert_eq!(policy.max_archive_expansion_ratio, 5);
        assert!(
            overridden
                .effective_source_config(Some("missing"))
                .unwrap_err()
                .to_string()
                .contains("sources.missing")
        );

        let mut changed = overridden.clone();
        changed.sources.get_mut("legi").unwrap().bytes_per_second = 100;
        assert_ne!(overridden.digest().unwrap(), changed.digest().unwrap());
        assert!(overridden.redacted().storage.postgres_url.is_none());
    }

    #[test]
    fn per_source_configuration_is_validated() {
        let config = AppConfig::from_toml(
            "[sources.legi]\nallowed_hosts = [\"echanges.dila.gouv.fr\"]\nbytes_per_second = 1024\ntimeout_seconds = 30\nretries = 5\nretry_backoff_ms = 250\nmax_archive_expansion_bytes = 4096\nmax_archive_expansion_ratio = 50\nworker_count = 4\nbatch_size = 8\nretention_days = 7\nrequire_checksum = true\naccept_without_checksum = false\n",
        )
        .unwrap();
        let legi = &config.sources["legi"];
        assert_eq!(legi.bytes_per_second, 1024);
        assert_eq!(legi.timeout_seconds, 30);
        assert_eq!(legi.retries, 5);
        assert_eq!(legi.retry_backoff_ms, 250);
        assert_eq!(legi.max_archive_expansion_bytes, 4096);
        assert_eq!(legi.max_archive_expansion_ratio, 50);
        assert_eq!(legi.worker_count, 4);
        assert_eq!(legi.batch_size, 8);
        assert_eq!(legi.retention_days, 7);

        let error = AppConfig::from_toml("[sources.legi]\nallowed_hosts = [\"0.0.0.0:443\"]\n")
            .unwrap_err();
        assert!(
            error.to_string().contains("sources.legi.allowed_hosts"),
            "{error}"
        );
    }

    #[test]
    fn privacy_and_network_safety_rules() {
        // Later-milestone policy flags are configurable without hard M1 blocks.
        AppConfig::from_toml(
            "[privacy]\nhosted_generation_enabled = true\nretain_user_queries = true\n",
        )
        .unwrap();
        AppConfig::from_toml(
            "[retrieval]\ndefault_max_hops = 4\nrequire_facts_date_for_applicability = false\n",
        )
        .unwrap();

        let remote = AppConfig::from_toml(
            "[privacy]\nbind = \"0.0.0.0:8080\"\nrequire_auth_for_remote = false\nallow_remote = true\n",
        )
        .unwrap_err();
        assert!(
            remote.to_string().contains("require_auth_for_remote"),
            "{remote}"
        );

        let remote_without_tls = AppConfig::from_toml(
            "[privacy]\nallow_remote = true\nauth_token_env = \"FRENCHADMIN_API_TOKEN\"\n",
        )
        .unwrap_err();
        assert!(
            remote_without_tls
                .to_string()
                .contains("tls_terminated_by_proxy"),
            "{remote_without_tls}"
        );

        let remote_without_token = AppConfig::from_toml(
            "[privacy]\nallow_remote = true\ntls_terminated_by_proxy = true\n",
        )
        .unwrap_err();
        assert!(
            remote_without_token.to_string().contains("auth_token_env"),
            "{remote_without_token}"
        );

        AppConfig::from_toml(
            "[privacy]\nallow_remote = true\ntls_terminated_by_proxy = true\nauth_token_env = \"FRENCHADMIN_API_TOKEN\"\n",
        )
        .unwrap();

        let loopback_violation =
            AppConfig::from_toml("[privacy]\nbind = \"0.0.0.0:8080\"\n").unwrap_err();
        assert!(
            loopback_violation.to_string().contains("privacy.bind"),
            "{loopback_violation}"
        );

        let wildcard = AppConfig::from_toml("[network]\nallowed_hosts = [\"*\"]\n").unwrap_err();
        assert!(
            wildcard.to_string().contains("network.allowed_hosts"),
            "{wildcard}"
        );

        let url = AppConfig::from_toml(
            "[network]\nallowed_hosts = [\"https://echanges.dila.gouv.fr\"]\n",
        )
        .unwrap_err();
        assert!(url.to_string().contains("network.allowed_hosts"), "{url}");

        for host in ["0.0.0.0:443", "[::]:443", "0.0.0.0", "::", "[::]"] {
            let error = AppConfig::from_toml(&format!("[network]\nallowed_hosts = [\"{host}\"]\n"))
                .unwrap_err();
            assert!(
                error.to_string().contains("network.allowed_hosts"),
                "host {host}: {error}"
            );
        }
        AppConfig::from_toml(
            "[network]\nallowed_hosts = [\"[2001:db8::1]:443\", \"echanges.dila.gouv.fr:443\"]\n",
        )
        .unwrap();
    }

    #[test]
    fn unpinned_model_revision_is_rejected() {
        for revision in [
            "latest",
            "HEAD",
            "head",
            " latest ",
            "main",
            "refs/heads/main",
        ] {
            let error = AppConfig::from_toml(&format!(
                "[models.embedding]\nprovider = \"fastembed\"\nmodel = \"BAAI/bge-m3\"\nrevision = \"{revision}\"\n",
            ))
            .unwrap_err();
            assert!(
                error.to_string().contains("models.embedding.revision"),
                "{revision}: {error}"
            );
        }
        AppConfig::from_toml(
            "[models.embedding]\nprovider = \"fastembed\"\nmodel = \"BAAI/bge-m3\"\nrevision = \"0123456789abcdef\"\n",
        )
        .unwrap();
    }

    #[test]
    fn archive_and_parse_limits_are_validated() {
        let error = AppConfig::from_toml(
            "[ingest.archive]\nmax_member_bytes = 100\nmax_total_bytes = 10\n",
        )
        .unwrap_err();
        assert!(error.to_string().contains("ingest.archive"), "{error}");

        let error = AppConfig::from_toml("[ingest.parse]\nmax_depth = 1\n").unwrap_err();
        assert!(error.to_string().contains("ingest.parse"), "{error}");

        let error = AppConfig::from_toml(
            "[ingest.parse]\nmax_text_node_bytes = 4294967296\nmax_total_text_bytes = 4294967296\n",
        )
        .unwrap_err();
        assert!(error.to_string().contains("ingest.parse"), "{error}");

        let error = AppConfig::from_toml("[ingest]\nworker_count = 0\n").unwrap_err();
        assert!(error.to_string().contains("ingest.worker_count"), "{error}");
    }

    #[test]
    fn round_trips_through_toml() {
        let config = AppConfig::from_toml(
            "[storage]\nprofile = \"dev\"\nsqlite_path = \"/tmp/test.db\"\n\n[ingest.archive]\nmax_entries = 100\n",
        )
        .unwrap();
        let rendered = config.to_toml().unwrap();
        let reparsed = AppConfig::from_toml(&rendered).unwrap();
        assert_eq!(config.digest().unwrap(), reparsed.digest().unwrap());
        assert_eq!(reparsed.ingest.archive.max_entries, 100);
    }

    #[test]
    fn redaction_hides_database_credentials() {
        let config = AppConfig::from_toml(
            "[storage]\nprofile = \"prod\"\npostgres_url = \"postgres://user:secret@localhost/db\"\n\n[ingest]\nrequire_checksum = true\n",
        )
        .unwrap();
        let redacted = config.redacted();
        assert_eq!(redacted.storage.postgres_url.as_deref(), Some("[REDACTED]"));
        assert!(!format!("{:?}", redacted.storage).contains("secret"));
    }
}
