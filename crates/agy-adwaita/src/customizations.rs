//! Discovery and safe enable/disable management for Antigravity MCP servers,
//! Skills (`SKILL.md` + `skills.json`), and Plugins (`plugin.json` / `agy plugin`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::i18n;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomizationScope {
    Workspace,
    Global,
    Builtin,
    Plugin(String),
}

impl CustomizationScope {
    pub fn label(&self) -> String {
        match self {
            Self::Workspace => i18n::t("common.cust.scope_workspace").to_string(),
            Self::Global => i18n::t("common.cust.scope_global").to_string(),
            Self::Builtin => i18n::t("common.cust.scope_builtin").to_string(),
            Self::Plugin(p) => i18n::tf("common.cust.scope_plugin", &[("name", p)]),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerItem {
    pub name: String,
    pub scope: CustomizationScope,
    pub source_path: PathBuf,
    pub transport: String,
    pub summary: String,
    pub enabled: bool,
    pub editable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillItem {
    pub name: String,
    pub description: String,
    pub scope: CustomizationScope,
    pub skill_md_path: PathBuf,
    pub enabled: bool,
    pub disable_slash_command: bool,
    pub disable_model_invocation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginItem {
    pub name: String,
    pub dir_name: String,
    pub description: String,
    pub scope: CustomizationScope,
    pub path: PathBuf,
    pub enabled: bool,
    pub skills_count: usize,
    pub mcp_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct CustomizationsInventory {
    pub mcp_servers: Vec<McpServerItem>,
    pub skills: Vec<SkillItem>,
    pub plugins: Vec<PluginItem>,
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map(PathBuf::from)
}

pub fn global_mcp_config_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".gemini").join("config").join("mcp_config.json"))
}

pub fn global_skills_json_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".gemini").join("config").join("skills.json"))
}

pub fn workspace_skills_json_path(workspace: &Path) -> PathBuf {
    workspace.join(".agents").join("skills.json")
}

/// Discovers MCP servers, Skills, and Plugins across workspace, global (`~/.gemini/config`, `~/.agents`),
/// and builtin (`~/.gemini/antigravity-cli/builtin`) customization roots.
pub fn discover_customizations(workspace_cwd: Option<&Path>) -> CustomizationsInventory {
    let mut inv = CustomizationsInventory::default();

    // 1. Collect exclusion lists from global + workspace `skills.json`
    let mut excluded_skills = BTreeSet::<String>::new();
    if let Some(global_sj) = global_skills_json_path() {
        collect_skills_json_excludes(&global_sj, &mut excluded_skills);
    }
    if let Some(ws) = workspace_cwd {
        for dot in [".agents", ".agent", "_agents", "_agent"] {
            collect_skills_json_excludes(&ws.join(dot).join("skills.json"), &mut excluded_skills);
        }
    }

    // 2. Discover MCP servers (Workspace -> Global)
    let mut seen_mcp = BTreeSet::<String>::new();
    if let Some(ws) = workspace_cwd {
        for dot in [".agents", ".agent"] {
            let p = ws.join(dot).join("mcp_config.json");
            if p.is_file() {
                for item in parse_mcp_config_file(&p, CustomizationScope::Workspace, true) {
                    if seen_mcp.insert(item.name.clone()) {
                        inv.mcp_servers.push(item);
                    }
                }
            }
        }
    }
    if let Some(global_mcp) = global_mcp_config_path() {
        if global_mcp.is_file() {
            for item in parse_mcp_config_file(&global_mcp, CustomizationScope::Global, true) {
                if seen_mcp.insert(item.name.clone()) {
                    inv.mcp_servers.push(item);
                }
            }
        }
    }

    // 3. Discover Plugins (Global + Builtin) and collect plugin-bundled MCP servers
    if let Some(home) = home_dir() {
        let plugin_roots = [
            (
                home.join(".gemini").join("config").join("plugins"),
                CustomizationScope::Global,
            ),
            (
                home.join(".gemini")
                    .join("antigravity-cli")
                    .join("builtin")
                    .join("plugins"),
                CustomizationScope::Builtin,
            ),
        ];

        for (root, scope) in plugin_roots {
            if let Ok(entries) = std::fs::read_dir(&root) {
                let mut dirs: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|de| de.path()))
                    .filter(|p| p.is_dir())
                    .collect();
                dirs.sort();

                for pdir in dirs {
                    let Some(plugin) = parse_plugin_dir(&pdir, scope.clone()) else {
                        continue;
                    };
                    let plugin_mcp_path = pdir.join("mcp_config.json");
                    if plugin_mcp_path.is_file() {
                        for mut item in parse_mcp_config_file(
                            &plugin_mcp_path,
                            CustomizationScope::Plugin(plugin.name.clone()),
                            false,
                        ) {
                            if !plugin.enabled {
                                item.enabled = false;
                            }
                            if seen_mcp.insert(format!("{}::{}", plugin.name, item.name)) {
                                inv.mcp_servers.push(item);
                            }
                        }
                    }
                    inv.plugins.push(plugin);
                }
            }
        }
    }

    // 4. Discover Skills (Workspace -> Global -> ~/.agents -> Builtin), deduplicated by name with precedence
    let mut skills_map = BTreeMap::<String, SkillItem>::new();
    let mut scan_skill_root = |dir: &Path, scope: CustomizationScope| {
        for mut sk in scan_skills_directory(dir, scope) {
            if is_skill_excluded(&sk.name, &excluded_skills) {
                sk.enabled = false;
            }
            skills_map.entry(sk.name.clone()).or_insert(sk);
        }
    };

    if let Some(ws) = workspace_cwd {
        for dot in [".agents", ".agent", "_agents", "_agent"] {
            scan_skill_root(&ws.join(dot).join("skills"), CustomizationScope::Workspace);
        }
        if let Some(ws_sj) = Some(workspace_skills_json_path(ws)).filter(|p| p.is_file()) {
            for extra_dir in resolve_skills_json_entry_dirs(&ws_sj, Some(ws)) {
                scan_skill_root(&extra_dir, CustomizationScope::Workspace);
            }
        }
    }

    if let Some(home) = home_dir() {
        scan_skill_root(
            &home.join(".gemini").join("config").join("skills"),
            CustomizationScope::Global,
        );
        scan_skill_root(
            &home.join(".agents").join("skills"),
            CustomizationScope::Global,
        );
        if let Some(global_sj) = global_skills_json_path().filter(|p| p.is_file()) {
            for extra_dir in resolve_skills_json_entry_dirs(&global_sj, None) {
                scan_skill_root(&extra_dir, CustomizationScope::Global);
            }
        }
        scan_skill_root(
            &home
                .join(".gemini")
                .join("antigravity-cli")
                .join("builtin")
                .join("skills"),
            CustomizationScope::Builtin,
        );
    }

    inv.skills = skills_map.into_values().collect();
    inv.skills.sort_by(|a, b| {
        scope_rank(&a.scope)
            .cmp(&scope_rank(&b.scope))
            .then_with(|| a.name.cmp(&b.name))
    });
    inv.mcp_servers.sort_by(|a, b| {
        scope_rank(&a.scope)
            .cmp(&scope_rank(&b.scope))
            .then_with(|| a.name.cmp(&b.name))
    });

    inv
}

fn scope_rank(s: &CustomizationScope) -> u8 {
    match s {
        CustomizationScope::Workspace => 0,
        CustomizationScope::Global => 1,
        CustomizationScope::Plugin(_) => 2,
        CustomizationScope::Builtin => 3,
    }
}

pub fn parse_mcp_config_file(
    path: &Path,
    scope: CustomizationScope,
    editable: bool,
) -> Vec<McpServerItem> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_mcp_config_str(&raw, path, scope, editable)
}

pub fn parse_mcp_config_str(
    raw: &str,
    source_path: &Path,
    scope: CustomizationScope,
    editable: bool,
) -> Vec<McpServerItem> {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(servers) = val.get("mcpServers").and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (name, cfg) in servers {
        let Some(obj) = cfg.as_object() else {
            continue;
        };
        let disabled = obj
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let (transport, summary) = if let Some(url) = obj
            .get("url")
            .or_else(|| obj.get("serverUrl"))
            .and_then(Value::as_str)
        {
            ("http".to_string(), url.to_string())
        } else {
            let cmd = obj
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("<command>");
            let args: Vec<&str> = obj
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let line = if args.is_empty() {
                cmd.to_string()
            } else {
                format!("{cmd} {}", args.join(" "))
            };
            ("stdio".to_string(), line)
        };

        out.push(McpServerItem {
            name: name.clone(),
            scope: scope.clone(),
            source_path: source_path.to_path_buf(),
            transport,
            summary,
            enabled: !disabled,
            editable,
        });
    }
    out
}

/// Atomically toggles `"disabled"` for `server_name` inside `mcp_config.json`, preserving all other keys.
pub fn set_mcp_server_enabled(
    source_path: &Path,
    server_name: &str,
    enabled: bool,
) -> std::io::Result<()> {
    let raw = std::fs::read_to_string(source_path).unwrap_or_else(|_| "{}".to_string());
    let updated = toggle_mcp_server_in_json(&raw, server_name, enabled)?;
    atomic_write_json(source_path, &updated)
}

pub fn toggle_mcp_server_in_json(
    raw: &str,
    server_name: &str,
    enabled: bool,
) -> std::io::Result<String> {
    let mut root = serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::Object(Map::new()));
    let servers = root
        .as_object_mut()
        .ok_or_else(|| std::io::Error::other(i18n::t("common.cust.err.mcp_root_not_object")))?
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| std::io::Error::other(i18n::t("common.cust.err.mcp_servers_not_object")))?;

    if let Some(entry) = servers.get_mut(server_name).and_then(Value::as_object_mut) {
        if enabled {
            entry.remove("disabled");
        } else {
            entry.insert("disabled".to_string(), Value::Bool(true));
        }
    }
    serde_json::to_string_pretty(&root).map_err(std::io::Error::other)
}

/// Adds or updates an MCP server entry (auto-detecting HTTP URL vs stdio command) in `mcp_config.json`.
pub fn add_mcp_server(
    source_path: &Path,
    name: &str,
    command_or_url: &str,
    args: &[String],
) -> std::io::Result<()> {
    let clean_name = name.trim();
    let target = command_or_url.trim();
    if clean_name.is_empty() || target.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            i18n::t("common.cust.err.mcp_name_command_required"),
        ));
    }

    let raw = std::fs::read_to_string(source_path).unwrap_or_else(|_| "{}".to_string());
    let mut root = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| Value::Object(Map::new()));
    let servers = root
        .as_object_mut()
        .ok_or_else(|| std::io::Error::other(i18n::t("common.cust.err.mcp_root_not_object")))?
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| std::io::Error::other(i18n::t("common.cust.err.mcp_servers_not_object")))?;

    let mut entry = Map::new();
    if target.starts_with("http://") || target.starts_with("https://") {
        entry.insert("url".to_string(), Value::String(target.to_string()));
    } else {
        entry.insert("command".to_string(), Value::String(target.to_string()));
        if !args.is_empty() {
            entry.insert(
                "args".to_string(),
                Value::Array(args.iter().map(|a| Value::String(a.clone())).collect()),
            );
        }
    }
    servers.insert(clean_name.to_string(), Value::Object(entry));

    let out = serde_json::to_string_pretty(&root).map_err(std::io::Error::other)?;
    atomic_write_json(source_path, &out)
}

pub fn remove_mcp_server(source_path: &Path, name: &str) -> std::io::Result<()> {
    let raw = std::fs::read_to_string(source_path).unwrap_or_else(|_| "{}".to_string());
    let mut root = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| Value::Object(Map::new()));
    if let Some(servers) = root
        .as_object_mut()
        .and_then(|o| o.get_mut("mcpServers"))
        .and_then(Value::as_object_mut)
    {
        servers.remove(name);
    }
    let out = serde_json::to_string_pretty(&root).map_err(std::io::Error::other)?;
    atomic_write_json(source_path, &out)
}

/// Atomically toggles a skill name in `skills.json`'s `exclude` array.
pub fn set_skill_enabled(
    skills_json_path: &Path,
    skill_name: &str,
    enabled: bool,
) -> std::io::Result<()> {
    let raw = std::fs::read_to_string(skills_json_path).unwrap_or_else(|_| "{}".to_string());
    let updated = toggle_skill_in_json(&raw, skill_name, enabled)?;
    atomic_write_json(skills_json_path, &updated)
}

pub fn toggle_skill_in_json(raw: &str, skill_name: &str, enabled: bool) -> std::io::Result<String> {
    let mut root = serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::Object(Map::new()));
    let obj = root
        .as_object_mut()
        .ok_or_else(|| std::io::Error::other(i18n::t("common.cust.err.skills_root_not_object")))?;

    let mut excludes: Vec<String> = obj
        .get("exclude")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    if enabled {
        excludes.retain(|e| e != skill_name);
        // Also remove from any `entries[].exclude` if present
        if let Some(entries) = obj.get_mut("entries").and_then(Value::as_array_mut) {
            for ent in entries {
                if let Some(arr) = ent.get_mut("exclude").and_then(Value::as_array_mut) {
                    arr.retain(|v| v.as_str() != Some(skill_name));
                }
            }
        }
    } else if !excludes.iter().any(|e| e == skill_name) {
        excludes.push(skill_name.to_string());
    }

    if excludes.is_empty() {
        obj.remove("exclude");
    } else {
        obj.insert(
            "exclude".to_string(),
            Value::Array(excludes.into_iter().map(Value::String).collect()),
        );
    }

    serde_json::to_string_pretty(&root).map_err(std::io::Error::other)
}

fn scan_skills_directory(dir: &Path, scope: CustomizationScope) -> Vec<SkillItem> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let skill_md = p.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let fallback_name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Ok(content) = std::fs::read_to_string(&skill_md) else {
            continue;
        };
        let fm = parse_skill_frontmatter(&content, &fallback_name);
        if fm.name.is_empty() {
            continue;
        }
        out.push(SkillItem {
            name: fm.name,
            description: fm.description,
            scope: scope.clone(),
            skill_md_path: skill_md,
            enabled: true,
            disable_slash_command: fm.disable_slash_command,
            disable_model_invocation: fm.disable_model_invocation,
        });
    }
    out
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SkillFrontmatter {
    pub name: String,
    pub description: String,
    pub disable_slash_command: bool,
    pub disable_model_invocation: bool,
}

/// Parses YAML frontmatter from `SKILL.md` (handling folded `>-` / `|` multiline descriptions).
pub fn parse_skill_frontmatter(content: &str, fallback_name: &str) -> SkillFrontmatter {
    let mut fm = SkillFrontmatter {
        name: fallback_name.to_string(),
        ..Default::default()
    };

    let mut lines = content.lines();
    let Some(first) = lines.next() else {
        return fm;
    };
    if first.trim() != "---" {
        return fm;
    }

    let mut in_multiline_desc = false;
    let mut desc_lines: Vec<String> = Vec::new();

    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }

        if in_multiline_desc {
            if line.starts_with(' ') || line.starts_with('\t') || trimmed.is_empty() {
                if !trimmed.is_empty() {
                    desc_lines.push(trimmed.to_string());
                }
                continue;
            } else {
                in_multiline_desc = false;
            }
        }

        if let Some((key, val_raw)) = trimmed.split_once(':') {
            let k = key.trim();
            let v = val_raw.trim().trim_matches('"').trim_matches('\'');
            match k {
                "name" if !v.is_empty() => fm.name = v.to_string(),
                "description" => {
                    if v == ">-" || v == ">" || v == "|" || v == "|-" || v.is_empty() {
                        in_multiline_desc = true;
                        desc_lines.clear();
                    } else {
                        fm.description = v.to_string();
                    }
                }
                "disable-slash-command" => {
                    fm.disable_slash_command = v.eq_ignore_ascii_case("true");
                }
                "disable-model-invocation" => {
                    fm.disable_model_invocation = v.eq_ignore_ascii_case("true");
                }
                _ => {}
            }
        }
    }

    if !desc_lines.is_empty() {
        fm.description = desc_lines.join(" ");
    }
    fm
}

fn collect_skills_json_excludes(path: &Path, out: &mut BTreeSet<String>) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    if let Some(arr) = val.get("exclude").and_then(Value::as_array) {
        for item in arr.iter().filter_map(Value::as_str) {
            let trimmed = item.trim();
            if !trimmed.is_empty() {
                out.insert(trimmed.to_string());
            }
        }
    }
    if let Some(entries) = val.get("entries").and_then(Value::as_array) {
        for ent in entries {
            if let Some(arr) = ent.get("exclude").and_then(Value::as_array) {
                for item in arr.iter().filter_map(Value::as_str) {
                    let trimmed = item.trim();
                    if !trimmed.is_empty() {
                        out.insert(trimmed.to_string());
                    }
                }
            }
        }
    }
}

fn resolve_skills_json_entry_dirs(skills_json: &Path, workspace: Option<&Path>) -> Vec<PathBuf> {
    let Ok(raw) = std::fs::read_to_string(skills_json) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(entries) = val.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let base_dir = skills_json.parent().and_then(Path::parent);
    let mut dirs = Vec::new();
    for ent in entries {
        let Some(p_str) = ent.get("path").and_then(Value::as_str) else {
            continue;
        };
        let resolved = if let Some(rest) = p_str.strip_prefix("~/") {
            home_dir().map(|h| h.join(rest))
        } else if p_str.starts_with('/') {
            Some(PathBuf::from(p_str))
        } else {
            base_dir
                .map(|b| b.join(p_str))
                .filter(|p| p.is_dir())
                .or_else(|| workspace.map(|w| w.join(p_str)))
        };
        if let Some(d) = resolved.filter(|p| p.is_dir()) {
            dirs.push(d);
        }
    }
    dirs
}

fn is_skill_excluded(skill_name: &str, excludes: &BTreeSet<String>) -> bool {
    excludes.iter().any(|pat| {
        pat == skill_name
            || pat
                .strip_suffix(".*")
                .is_some_and(|prefix| skill_name.starts_with(prefix))
            || pat
                .strip_suffix('*')
                .is_some_and(|prefix| skill_name.starts_with(prefix))
    })
}

fn parse_plugin_dir(dir: &Path, scope: CustomizationScope) -> Option<PluginItem> {
    let manifest_path = dir.join("plugin.json");
    let dir_name = dir.file_name()?.to_string_lossy().into_owned();
    let raw = std::fs::read_to_string(&manifest_path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;

    let name = val
        .get("displayName")
        .or_else(|| val.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&dir_name)
        .to_string();
    let description = val
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let disabled = val
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let skills_count = std::fs::read_dir(dir.join("skills"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().join("SKILL.md").is_file())
                .count()
        })
        .unwrap_or(0);
    let mcp_count = parse_mcp_config_file(&dir.join("mcp_config.json"), scope.clone(), false).len();

    Some(PluginItem {
        name,
        dir_name,
        description,
        scope,
        path: dir.to_path_buf(),
        enabled: !disabled,
        skills_count,
        mcp_count,
    })
}

fn atomic_write_json(path: &Path, content: &str) -> std::io::Result<()> {
    static NEXT_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let seq = NEXT_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp = path.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));
    std::fs::write(&tmp, format!("{content}\n"))?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        CustomizationScope, parse_mcp_config_str, parse_skill_frontmatter,
        toggle_mcp_server_in_json, toggle_skill_in_json,
    };

    #[test]
    fn parses_and_toggles_mcp_config_preserving_unknown_fields() {
        let raw = r#"{
            "mcpServers": {
                "fs": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-filesystem", "/work"],
                    "env": { "SECRET": "keep-me" }
                },
                "remote": {
                    "url": "https://example.com/mcp",
                    "disabled": true
                }
            }
        }"#;

        let items = parse_mcp_config_str(
            raw,
            Path::new("/tmp/mcp_config.json"),
            CustomizationScope::Global,
            true,
        );
        assert_eq!(items.len(), 2);
        let fs = items.iter().find(|i| i.name == "fs").unwrap();
        assert!(fs.enabled);
        assert_eq!(fs.transport, "stdio");
        assert!(fs.summary.contains("npx"));
        assert!(!fs.summary.contains("keep-me"));

        let remote = items.iter().find(|i| i.name == "remote").unwrap();
        assert!(!remote.enabled);
        assert_eq!(remote.transport, "http");

        // Disable `fs` and enable `remote`
        let step1 = toggle_mcp_server_in_json(raw, "fs", false).unwrap();
        let step2 = toggle_mcp_server_in_json(&step1, "remote", true).unwrap();
        assert!(step2.contains("keep-me"));

        let after = parse_mcp_config_str(
            &step2,
            Path::new("/tmp/mcp_config.json"),
            CustomizationScope::Global,
            true,
        );
        assert!(!after.iter().find(|i| i.name == "fs").unwrap().enabled);
        assert!(after.iter().find(|i| i.name == "remote").unwrap().enabled);
    }

    #[test]
    fn parses_skill_frontmatter_including_folded_description() {
        let md = r#"---
name: my-skill
description: >-
  Runs integration tests
  and summarizes results.
disable-slash-command: true
---

# Body
"#;
        let fm = parse_skill_frontmatter(md, "fallback");
        assert_eq!(fm.name, "my-skill");
        assert_eq!(
            fm.description,
            "Runs integration tests and summarizes results."
        );
        assert!(fm.disable_slash_command);
        assert!(!fm.disable_model_invocation);
    }

    #[test]
    fn toggles_skill_exclude_list_in_skills_json() {
        let raw = r#"{ "entries": [{ "path": "~/my-skills" }] }"#;
        let disabled = toggle_skill_in_json(raw, "tdd", false).unwrap();
        assert!(disabled.contains("\"tdd\""));
        assert!(disabled.contains("~/my-skills"));

        let reenabled = toggle_skill_in_json(&disabled, "tdd", true).unwrap();
        assert!(!reenabled.contains("\"tdd\""));
        assert!(reenabled.contains("~/my-skills"));
    }
}
