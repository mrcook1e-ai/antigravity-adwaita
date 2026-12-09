//! Native proxy resolution and environment injection compatible with `agy-proxied`.
//!
//! Supports reading the enabled proxy pool from `~/.antigravity_tools/gui_config.json`
//! (without external `bash`/`jq` wrappers), environment overrides (`AGY_PROXY_URL`,
//! `PROXY_URL`, `AGY_CONFIG`, `AGY_PROXY_NO_PROXY`), explicit manual URLs, direct mode,
//! and credential redaction for safe logging/UI display.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AcpError, Result};

/// Default `NO_PROXY` list matching `agy-proxied`.
pub const DEFAULT_NO_PROXY: &str = "127.0.0.1,localhost,::1";

/// Proxy environment variables injected into the spawned ACP agent process.
pub const PROXY_ENV_KEYS: [&str; 6] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

/// How proxy environment variables should be configured for the spawned agent process.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProxyMode {
    /// Inherit the parent process environment without changes.
    #[default]
    System,
    /// Explicitly unset proxy environment variables in the child process.
    Direct,
    /// Resolve proxy exactly like `agy-proxied`:
    /// `AGY_PROXY_URL` -> `PROXY_URL` -> first enabled entry in `~/.antigravity_tools/gui_config.json`.
    /// Fails fast if no enabled proxy is available (never silently falls back to direct).
    AgyPool {
        /// Optional override for `~/.antigravity_tools/gui_config.json`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        config_path: Option<PathBuf>,
        /// Optional proxy name/label selector inside `.proxy.proxy_pool.proxies`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preferred_name: Option<String>,
    },
    /// Use an explicit proxy URL (`http://...`, `https://...`, `socks5://...`, `socks5h://...`).
    Manual { url: String },
}

impl fmt::Debug for ProxyMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System => write!(f, "ProxyMode::System"),
            Self::Direct => write!(f, "ProxyMode::Direct"),
            Self::AgyPool {
                config_path,
                preferred_name,
            } => f
                .debug_struct("ProxyMode::AgyPool")
                .field("config_path", config_path)
                .field("preferred_name", preferred_name)
                .finish(),
            Self::Manual { url } => f
                .debug_struct("ProxyMode::Manual")
                .field("url", &redact_proxy_url(url))
                .finish(),
        }
    }
}

/// Complete proxy configuration for launching an ACP agent subprocess.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyConfig {
    #[serde(flatten)]
    pub mode: ProxyMode,
    /// Override for `NO_PROXY` / `no_proxy`. When `None`, checks `AGY_PROXY_NO_PROXY`
    /// and falls back to [`DEFAULT_NO_PROXY`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_proxy: Option<String>,
    /// When `true` (default, matching `agy-proxied`), exports `AGY_CLI_DISABLE_AUTO_UPDATE=true`.
    #[serde(default = "default_true")]
    pub disable_auto_update: bool,
}

fn default_true() -> bool {
    true
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            mode: ProxyMode::System,
            no_proxy: None,
            disable_auto_update: true,
        }
    }
}

impl ProxyConfig {
    /// Preset matching `agy-proxied` behavior out of the box.
    pub fn agy_pool() -> Self {
        Self {
            mode: ProxyMode::AgyPool {
                config_path: None,
                preferred_name: None,
            },
            no_proxy: None,
            disable_auto_update: true,
        }
    }

    /// Preset for a manual proxy URL.
    pub fn manual(url: impl Into<String>) -> Self {
        Self {
            mode: ProxyMode::Manual { url: url.into() },
            no_proxy: None,
            disable_auto_update: true,
        }
    }

    /// Preset that explicitly strips inherited proxy env vars from the child process.
    pub fn direct() -> Self {
        Self {
            mode: ProxyMode::Direct,
            no_proxy: None,
            disable_auto_update: false,
        }
    }

    /// Resolves the effective proxy configuration using the current process environment.
    pub fn resolve(&self) -> Result<Option<ResolvedProxy>> {
        self.resolve_with_env(|key| std::env::var(key).ok())
    }

    /// Resolves the effective proxy configuration using a custom environment lookup (for testing).
    pub fn resolve_with_env<F>(&self, env_lookup: F) -> Result<Option<ResolvedProxy>>
    where
        F: Fn(&str) -> Option<String>,
    {
        let no_proxy = self
            .no_proxy
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| non_empty(env_lookup("AGY_PROXY_NO_PROXY")))
            .unwrap_or_else(|| DEFAULT_NO_PROXY.to_string());

        match &self.mode {
            ProxyMode::System | ProxyMode::Direct => Ok(None),
            ProxyMode::Manual { url } => {
                let trimmed = url.trim();
                if trimmed.is_empty() {
                    return Err(AcpError::Proxy("Manual proxy URL is empty".into()));
                }
                validate_proxy_url(trimmed)?;
                Ok(Some(ResolvedProxy {
                    url: trimmed.to_string(),
                    no_proxy,
                    source: ProxySource::Manual,
                }))
            }
            ProxyMode::AgyPool {
                config_path,
                preferred_name,
            } => {
                if let Some(url) = non_empty(env_lookup("AGY_PROXY_URL")) {
                    validate_proxy_url(&url)?;
                    return Ok(Some(ResolvedProxy {
                        url,
                        no_proxy,
                        source: ProxySource::EnvVar("AGY_PROXY_URL"),
                    }));
                }
                if let Some(url) = non_empty(env_lookup("PROXY_URL")) {
                    validate_proxy_url(&url)?;
                    return Ok(Some(ResolvedProxy {
                        url,
                        no_proxy,
                        source: ProxySource::EnvVar("PROXY_URL"),
                    }));
                }

                let path = config_path
                    .clone()
                    .or_else(|| non_empty(env_lookup("AGY_CONFIG")).map(PathBuf::from))
                    .or_else(|| {
                        non_empty(env_lookup("HOME"))
                            .map(|h| PathBuf::from(h).join(".antigravity_tools/gui_config.json"))
                    })
                    .ok_or_else(|| {
                        AcpError::Proxy(
                            "Cannot determine path to gui_config.json (HOME is not set)".into(),
                        )
                    })?;

                let entries = load_agy_proxy_pool(&path)?;
                let chosen = select_enabled_pool_entry(&entries, preferred_name.as_deref())
                    .ok_or_else(|| {
                        AcpError::Proxy(format!(
                            "No enabled proxy found in {}; configure a proxy or set AGY_PROXY_URL",
                            path.display()
                        ))
                    })?;

                validate_proxy_url(&chosen.url)?;
                Ok(Some(ResolvedProxy {
                    url: chosen.url.clone(),
                    no_proxy,
                    source: ProxySource::AgyPool {
                        path,
                        name: chosen.name.clone(),
                    },
                }))
            }
        }
    }
}

/// Origin of a resolved proxy URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxySource {
    EnvVar(&'static str),
    AgyPool { path: PathBuf, name: Option<String> },
    Manual,
}

/// Concrete resolved proxy settings ready to be injected into a child process.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedProxy {
    pub url: String,
    pub no_proxy: String,
    pub source: ProxySource,
}

impl ResolvedProxy {
    /// Returns a credential-safe display string (masks `user:pass@` if present).
    pub fn redacted_url(&self) -> String {
        redact_proxy_url(&self.url)
    }

    /// Returns all environment variable key/value pairs to set on the child process.
    pub fn env_pairs(&self, disable_auto_update: bool) -> Vec<(String, String)> {
        let mut pairs = Vec::with_capacity(9);
        for key in PROXY_ENV_KEYS {
            pairs.push((key.to_string(), self.url.clone()));
        }
        pairs.push(("NO_PROXY".to_string(), self.no_proxy.clone()));
        pairs.push(("no_proxy".to_string(), self.no_proxy.clone()));
        if disable_auto_update {
            pairs.push(("AGY_CLI_DISABLE_AUTO_UPDATE".to_string(), "true".to_string()));
        }
        pairs
    }
}

impl fmt::Debug for ResolvedProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedProxy")
            .field("url", &self.redacted_url())
            .field("no_proxy", &self.no_proxy)
            .field("source", &self.source)
            .finish()
    }
}

/// Entry parsed from `~/.antigravity_tools/gui_config.json` -> `.proxy.proxy_pool.proxies[]`.
#[derive(Clone, PartialEq, Eq)]
pub struct PoolProxyEntry {
    pub name: Option<String>,
    pub url: String,
    pub enabled: bool,
}

impl PoolProxyEntry {
    pub fn redacted_url(&self) -> String {
        redact_proxy_url(&self.url)
    }
}

impl fmt::Debug for PoolProxyEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoolProxyEntry")
            .field("name", &self.name)
            .field("url", &self.redacted_url())
            .field("enabled", &self.enabled)
            .finish()
    }
}

/// Reads `.proxy.proxy_pool.proxies` from an Antigravity Tools `gui_config.json` file.
pub fn load_agy_proxy_pool(path: &Path) -> Result<Vec<PoolProxyEntry>> {
    let raw = std::fs::read_to_string(path).map_err(|err| {
        AcpError::Proxy(format!("Cannot read proxy config {}: {err}", path.display()))
    })?;
    parse_agy_proxy_pool_json(&raw)
}

/// Parses `.proxy.proxy_pool.proxies` from a JSON string (pure helper for unit tests).
pub fn parse_agy_proxy_pool_json(json_str: &str) -> Result<Vec<PoolProxyEntry>> {
    let root: Value = serde_json::from_str(json_str)
        .map_err(|err| AcpError::Proxy(format!("Invalid gui_config.json: {err}")))?;

    let Some(arr) = root
        .pointer("/proxy/proxy_pool/proxies")
        .and_then(Value::as_array)
    else {
        return Ok(Vec::new());
    };

    let mut entries = Vec::with_capacity(arr.len());
    for item in arr {
        let enabled = item
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let url = item
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let name = item
            .get("name")
            .or_else(|| item.get("label"))
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        entries.push(PoolProxyEntry { name, url, enabled });
    }
    Ok(entries)
}

fn select_enabled_pool_entry<'a>(
    entries: &'a [PoolProxyEntry],
    preferred_name: Option<&str>,
) -> Option<&'a PoolProxyEntry> {
    let enabled_non_empty = |e: &&PoolProxyEntry| e.enabled && !e.url.is_empty();

    if let Some(target) = preferred_name.filter(|s| !s.trim().is_empty()) {
        if let Some(matched) = entries
            .iter()
            .filter(enabled_non_empty)
            .find(|e| e.name.as_deref() == Some(target))
        {
            return Some(matched);
        }
    }

    entries.iter().find(enabled_non_empty)
}

fn validate_proxy_url(url: &str) -> Result<()> {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(AcpError::Proxy(format!(
            "Proxy URL must include scheme (e.g. http:// or socks5://): {}",
            redact_proxy_url(url)
        )));
    };
    let scheme_lower = scheme.to_ascii_lowercase();
    let supported = matches!(
        scheme_lower.as_str(),
        "http" | "https" | "socks5" | "socks5h" | "socks4" | "socks4a"
    );
    if !supported || rest.trim().is_empty() {
        return Err(AcpError::Proxy(format!(
            "Unsupported or incomplete proxy URL: {}",
            redact_proxy_url(url)
        )));
    }
    Ok(())
}

/// Masks `userinfo@` inside a proxy URL (`socks5://user:pass@1.2.3.4:1080` -> `socks5://***@1.2.3.4:1080`).
pub fn redact_proxy_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    if let Some((_, host_port)) = authority.rsplit_once('@') {
        format!("{scheme}://***@{host_port}{tail}")
    } else {
        url.to_string()
    }
}

fn non_empty(opt: Option<String>) -> Option<String> {
    opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
