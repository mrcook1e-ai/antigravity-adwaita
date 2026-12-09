//! Account quota / limit retrieval via `agy usage --json` using native [`ProxyConfig`].

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AcpError, Result};
use crate::process::AgentCommand;
use crate::proxy::ProxyConfig;

/// Single quota window bucket (e.g. `gemini-5h`, `gemini-weekly`, `3p-5h`, `3p-weekly`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaBucket {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub window: String,
    #[serde(default)]
    pub remaining_fraction: f64,
    #[serde(default)]
    pub reset_time: Option<String>,
}

impl QuotaBucket {
    pub fn remaining_percent(&self) -> f64 {
        (self.remaining_fraction * 100.0).clamp(0.0, 100.0)
    }

    pub fn used_percent(&self) -> f64 {
        (100.0 - self.remaining_percent()).clamp(0.0, 100.0)
    }

    pub fn is_five_hour(&self) -> bool {
        self.window.eq_ignore_ascii_case("5h")
            || self.id.contains("5h")
            || self.name.to_ascii_lowercase().contains("five hour")
    }

    pub fn is_weekly(&self) -> bool {
        self.window.eq_ignore_ascii_case("weekly")
            || self.id.contains("weekly")
            || self.name.to_ascii_lowercase().contains("weekly")
    }
}

/// Model family quota group (e.g. `Gemini Models`, `Claude and GPT models`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaGroup {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub buckets: Vec<QuotaBucket>,
}

impl QuotaGroup {
    pub fn five_hour(&self) -> Option<&QuotaBucket> {
        self.buckets.iter().find(|b| b.is_five_hour())
    }

    pub fn weekly(&self) -> Option<&QuotaBucket> {
        self.buckets.iter().find(|b| b.is_weekly())
    }

    /// Compact single-letter or short tag for tray display (`G` for Gemini, `C` for Claude/GPT).
    pub fn short_tag(&self) -> String {
        let lower = self.name.to_ascii_lowercase();
        if lower.contains("gemini") {
            "G".to_string()
        } else if lower.contains("claude") || lower.contains("gpt") {
            "C".to_string()
        } else {
            self.name
                .chars()
                .next()
                .map(|c| c.to_ascii_uppercase().to_string())
                .unwrap_or_else(|| "?".to_string())
        }
    }
}

/// Account, subscription tier, and AI credits metadata aggregated from ACP `_meta.antigravity`
/// and `agy usage --json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits_label: Option<String>,
}

impl AccountInfo {
    /// Merges any non-empty fields from `other` into `self`.
    pub fn merge_from(&mut self, other: &AccountInfo) {
        if other.email.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            self.email = other.email.clone();
        }
        if other
            .display_name
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            self.display_name = other.display_name.clone();
        }
        if other
            .tier_name
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            self.tier_name = other.tier_name.clone();
        }
        if other
            .tier_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            self.tier_id = other.tier_id.clone();
        }
        if other
            .auth_method
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            self.auth_method = other.auth_method.clone();
        }
        if other
            .credits_label
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            self.credits_label = other.credits_label.clone();
        }
    }

    /// Extracts tier, account email/name, and credits metadata from ACP `_meta` or `agy usage` data.
    pub fn from_json_meta(meta: &Value) -> Self {
        let mut info = Self::default();
        let agy = meta.get("antigravity").unwrap_or(meta);

        info.tier_name = first_non_empty_str(
            agy,
            &[
                "/tier/name",
                "/tier/displayName",
                "/tier/display_name",
                "/tierName",
                "/tier_name",
                "/plan/name",
                "/planName",
                "/plan_name",
                "/subscription/name",
                "/tier",
                "/plan",
            ],
        );
        info.tier_id = first_non_empty_str(agy, &["/tier/id", "/tierId", "/tier_id", "/plan/id"]);
        info.email = first_non_empty_str(
            agy,
            &[
                "/account/email",
                "/user/email",
                "/email",
                "/accountEmail",
                "/account_email",
            ],
        );
        info.display_name = first_non_empty_str(
            agy,
            &[
                "/account/name",
                "/account/displayName",
                "/account/display_name",
                "/user/name",
                "/user/displayName",
                "/displayName",
                "/display_name",
                "/accountName",
            ],
        );
        info.auth_method = first_non_empty_str(
            agy,
            &["/auth/method", "/authMethod", "/auth_method", "/authType"],
        );
        info.credits_label = extract_credits_label(agy);
        info
    }

    pub fn primary_label(&self) -> String {
        if let Some(name) = &self.display_name {
            if let Some(email) = &self.email {
                if !name.eq_ignore_ascii_case(email) {
                    return format!("{name} ({email})");
                }
            }
            return name.clone();
        }
        if let Some(email) = &self.email {
            return email.clone();
        }
        if let Some(tier) = &self.tier_name {
            return format!("Аккаунт · {tier}");
        }
        "Google Antigravity".to_string()
    }
}

fn first_non_empty_str(root: &Value, pointers: &[&str]) -> Option<String> {
    for ptr in pointers {
        if let Some(s) = root.pointer(ptr).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_credits_label(root: &Value) -> Option<String> {
    if let Some(s) = first_non_empty_str(
        root,
        &[
            "/credits/label",
            "/credits/formatted",
            "/aiCredits/label",
            "/ai_credits/label",
        ],
    ) {
        return Some(s);
    }
    for ptr in [
        "/credits/remaining",
        "/credits/balance",
        "/credits/available",
        "/aiCredits/remaining",
        "/aiCredits/balance",
        "/ai_credits/remaining",
        "/ai_credits/balance",
        "/availableCredits",
        "/available_credits",
        "/credits",
    ] {
        if let Some(v) = root.pointer(ptr) {
            if let Some(n) = v.as_u64() {
                return Some(format!("{n} AI credits"));
            }
            if let Some(f) = v.as_f64() {
                return Some(format!("{f:.0} AI credits"));
            }
        }
    }
    None
}

/// Snapshot of account quota limits returned by `agy usage --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaSnapshot {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub groups: Vec<QuotaGroup>,
    #[serde(default)]
    pub account: AccountInfo,
    #[serde(default)]
    pub fetched_at_unix: u64,
}

impl QuotaSnapshot {
    /// Parses raw stdout from `agy usage --json`. Tolerates leading non-JSON log lines.
    pub fn parse_agy_usage_json(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        let json_slice = trimmed
            .find('{')
            .map(|idx| &trimmed[idx..])
            .unwrap_or(trimmed);

        let root: Value = serde_json::from_str(json_slice)?;
        let data = root
            .pointer("/command/data")
            .ok_or_else(|| AcpError::Protocol("Missing `/command/data` in `agy usage --json` output".into()))?;

        let description = data
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let groups_val = data
            .get("groups")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let groups: Vec<QuotaGroup> = serde_json::from_value(groups_val)?;

        let mut account = AccountInfo::from_json_meta(data);
        let root_account = AccountInfo::from_json_meta(&root);
        account.merge_from(&root_account);

        let fetched_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        Ok(Self {
            description,
            groups,
            account,
            fetched_at_unix,
        })
    }

    /// Compact top-bar tray text, e.g. `"G 91% · C 88%"` (5h remaining per group).
    pub fn tray_short_label(&self) -> String {
        let parts: Vec<String> = self
            .groups
            .iter()
            .filter_map(|g| {
                let bucket = g.five_hour().or_else(|| g.buckets.first())?;
                Some(format!("{} {:.0}%", g.short_tag(), bucket.remaining_percent()))
            })
            .collect();

        if parts.is_empty() {
            "Agy".to_string()
        } else {
            parts.join(" · ")
        }
    }

    /// Primary remaining fractions `(group0_5h, group1_5h)` for drawing the dual-ring tray icon.
    pub fn primary_pair_fractions(&self) -> (f64, Option<f64>) {
        let first = self
            .groups
            .first()
            .and_then(|g| g.five_hour().or_else(|| g.buckets.first()))
            .map(|b| b.remaining_fraction.clamp(0.0, 1.0))
            .unwrap_or(1.0);
        let second = self
            .groups
            .get(1)
            .and_then(|g| g.five_hour().or_else(|| g.buckets.first()))
            .map(|b| b.remaining_fraction.clamp(0.0, 1.0));
        (first, second)
    }

    /// Lowest remaining fraction across 5-hour buckets (drives warning/critical tray color).
    pub fn min_five_hour_fraction(&self) -> f64 {
        self.groups
            .iter()
            .filter_map(|g| g.five_hour().or_else(|| g.buckets.first()))
            .map(|b| b.remaining_fraction.clamp(0.0, 1.0))
            .fold(1.0_f64, f64::min)
    }

    /// Deterministic offline sample for `--mock` mode.
    pub fn mock_sample() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            description: "Mock quota data for offline UI development.".to_string(),
            account: AccountInfo {
                email: Some("dev@example.com".into()),
                display_name: Some("Offline Mock Account".into()),
                tier_name: Some("Google AI Pro (Mock)".into()),
                tier_id: Some("mock-pro".into()),
                auth_method: Some("oauth-personal".into()),
                credits_label: Some("2 500 AI credits".into()),
            },
            fetched_at_unix: now,
            groups: vec![
                QuotaGroup {
                    name: "Gemini Models".to_string(),
                    description: "Gemini 4 Neon, Gemini 4 Carbon, Gemini 4 Hydrogen".to_string(),
                    buckets: vec![
                        QuotaBucket {
                            id: "gemini-5h".into(),
                            name: "Five Hour Limit Remaining".into(),
                            description: "Refreshes in 2 hours, 56 minutes.".into(),
                            window: "5h".into(),
                            remaining_fraction: 0.91,
                            reset_time: None,
                        },
                        QuotaBucket {
                            id: "gemini-weekly".into(),
                            name: "Weekly Limit Remaining".into(),
                            description: "Refreshes in 6 days, 21 hours.".into(),
                            window: "weekly".into(),
                            remaining_fraction: 0.97,
                            reset_time: None,
                        },
                    ],
                },
                QuotaGroup {
                    name: "Claude and GPT models".to_string(),
                    description: "Claude Opus 5.5, Claude Sonnet 5.5".to_string(),
                    buckets: vec![
                        QuotaBucket {
                            id: "3p-5h".into(),
                            name: "Five Hour Limit Remaining".into(),
                            description: "Refreshes in 1 hour, 9 minutes.".into(),
                            window: "5h".into(),
                            remaining_fraction: 0.88,
                            reset_time: None,
                        },
                        QuotaBucket {
                            id: "3p-weekly".into(),
                            name: "Weekly Limit Remaining".into(),
                            description: "Refreshes in 6 days, 20 hours.".into(),
                            window: "weekly".into(),
                            remaining_fraction: 0.94,
                            reset_time: None,
                        },
                    ],
                },
            ],
        }
    }
}

/// Runs `agy usage --json` asynchronously with the configured native [`ProxyConfig`].
pub async fn fetch_agy_quota(binary: &Path, proxy: &ProxyConfig) -> Result<QuotaSnapshot> {
    let mut spec = AgentCommand::new(binary).args(["usage", "--json"]);
    let _ = spec.apply_proxy(proxy)?;

    let mut cmd = tokio::process::Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }

    let output = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| AcpError::Timeout {
            method: "agy usage --json".into(),
            timeout_ms: 20_000,
        })??;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() {
        return Err(AcpError::ProcessExited {
            code: output.status.code(),
            stderr: if stderr.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                stderr.trim().to_string()
            },
        });
    }

    QuotaSnapshot::parse_agy_usage_json(&stdout)
}
