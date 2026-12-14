use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use agy_acp::{AgentCommand, ProxyConfig};
use serde::Deserialize;
use tokio::process::Command;

use crate::i18n;

pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/mrcook1e-ai/antigravity-adwaita/releases/latest";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePackageKind {
    FedoraRpm,
    DebianDeb,
    ArchPkg,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub kind: UpdatePackageKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseUpdateInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub package_asset: Option<UpdateAsset>,
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxDistro {
    Fedora {
        version_id: Option<String>,
        arch: String,
    },
    Ubuntu {
        version_id: Option<String>,
        arch: String,
    },
    Debian {
        version_id: Option<String>,
        arch: String,
    },
    Arch {
        arch: String,
    },
    Other {
        arch: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
struct GithubReleaseResponse {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubReleaseAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GithubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<String>,
}

fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
        _ => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts
        .next()
        .and_then(|p| p.parse::<u64>().ok())
        .unwrap_or(0);
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(pa), Some(pb)) => {
                let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                    (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                    (Err(_), Err(_)) => pa.cmp(pb),
                };
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Returns `true` when `candidate` is strictly newer than `current` according to SemVer.
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let (Some(cand), Some(cur)) = (parse_semver(candidate), parse_semver(current)) else {
        return false;
    };
    match (cand.major, cand.minor, cand.patch).cmp(&(cur.major, cur.minor, cur.patch)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (&cand.pre, &cur.pre) {
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (None, None) => false,
            (Some(a), Some(b)) => compare_prerelease(a, b) == std::cmp::Ordering::Greater,
        },
    }
}

pub fn parse_os_release(content: &str, arch: &str) -> LinuxDistro {
    let mut id = String::new();
    let mut version_id: Option<String> = None;
    let mut id_like = String::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let unquoted = val
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        match key.trim() {
            "ID" => id = unquoted.to_ascii_lowercase(),
            "VERSION_ID" if !unquoted.is_empty() => version_id = Some(unquoted),
            "ID_LIKE" => id_like = unquoted.to_ascii_lowercase(),
            _ => {}
        }
    }

    let arch_owned = arch.to_string();
    let likes = |needle: &str| id_like.split_whitespace().any(|tok| tok == needle);

    if id == "fedora" || likes("fedora") {
        LinuxDistro::Fedora {
            version_id,
            arch: arch_owned,
        }
    } else if id == "ubuntu" || likes("ubuntu") {
        LinuxDistro::Ubuntu {
            version_id,
            arch: arch_owned,
        }
    } else if id == "debian" || likes("debian") {
        LinuxDistro::Debian {
            version_id,
            arch: arch_owned,
        }
    } else if id == "arch"
        || id == "cachyos"
        || id == "endeavouros"
        || id == "manjaro"
        || likes("arch")
    {
        LinuxDistro::Arch { arch: arch_owned }
    } else {
        LinuxDistro::Other { arch: arch_owned }
    }
}

pub fn detect_linux_distro() -> LinuxDistro {
    let content = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    parse_os_release(&content, std::env::consts::ARCH)
}

fn asset_matches_arch(name: &str, arch: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    match arch {
        "x86_64" => {
            lower.contains("x86_64")
                || lower.contains("amd64")
                || (!lower.contains("aarch64") && !lower.contains("arm64"))
        }
        "aarch64" => lower.contains("aarch64") || lower.contains("arm64"),
        other => lower.contains(other),
    }
}

fn extract_fc_version(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let idx = lower.find(".fc")?;
    let rest = &lower[idx + 3..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok()
}

fn select_release_asset(
    assets: &[GithubReleaseAsset],
    distro: &LinuxDistro,
) -> Option<UpdateAsset> {
    match distro {
        LinuxDistro::Fedora { version_id, arch } => {
            let rpms: Vec<&GithubReleaseAsset> = assets
                .iter()
                .filter(|a| a.name.ends_with(".rpm") && asset_matches_arch(&a.name, arch))
                .collect();
            if rpms.is_empty() {
                return None;
            }
            let target_fc = version_id.as_deref().and_then(|v| v.parse::<u32>().ok());
            let picked = target_fc
                .and_then(|fc| {
                    rpms.iter()
                        .copied()
                        .find(|a| extract_fc_version(&a.name) == Some(fc))
                })
                .or_else(|| {
                    target_fc.and_then(|fc| {
                        rpms.iter()
                            .copied()
                            .filter_map(|a| extract_fc_version(&a.name).filter(|&v| v <= fc).map(|v| (v, a)))
                            .max_by_key(|(v, _)| *v)
                            .map(|(_, a)| a)
                    })
                })
                .or_else(|| {
                    rpms.iter()
                        .copied()
                        .max_by_key(|a| extract_fc_version(&a.name).unwrap_or(0))
                })?;
            Some(UpdateAsset {
                name: picked.name.clone(),
                download_url: picked.browser_download_url.clone(),
                size: picked.size,
                kind: UpdatePackageKind::FedoraRpm,
            })
        }
        LinuxDistro::Ubuntu { version_id, arch } => {
            let debs: Vec<&GithubReleaseAsset> = assets
                .iter()
                .filter(|a| a.name.ends_with(".deb") && asset_matches_arch(&a.name, arch))
                .collect();
            if debs.is_empty() {
                return None;
            }
            let exact_tag = version_id.as_deref().map(|v| format!("ubuntu{v}"));
            let picked = exact_tag
                .as_deref()
                .and_then(|tag| {
                    debs.iter()
                        .copied()
                        .find(|a| a.name.to_ascii_lowercase().contains(tag))
                })
                .or_else(|| {
                    debs.iter()
                        .copied()
                        .find(|a| a.name.to_ascii_lowercase().contains("ubuntu"))
                })
                .or_else(|| debs.first().copied())?;
            Some(UpdateAsset {
                name: picked.name.clone(),
                download_url: picked.browser_download_url.clone(),
                size: picked.size,
                kind: UpdatePackageKind::DebianDeb,
            })
        }
        LinuxDistro::Debian { version_id, arch } => {
            let debs: Vec<&GithubReleaseAsset> = assets
                .iter()
                .filter(|a| a.name.ends_with(".deb") && asset_matches_arch(&a.name, arch))
                .collect();
            if debs.is_empty() {
                return None;
            }
            let exact_tag = version_id.as_deref().map(|v| format!("debian{v}"));
            let picked = exact_tag
                .as_deref()
                .and_then(|tag| {
                    debs.iter()
                        .copied()
                        .find(|a| a.name.to_ascii_lowercase().contains(tag))
                })
                .or_else(|| {
                    debs.iter()
                        .copied()
                        .find(|a| a.name.to_ascii_lowercase().contains("debian"))
                })
                .or_else(|| debs.first().copied())?;
            Some(UpdateAsset {
                name: picked.name.clone(),
                download_url: picked.browser_download_url.clone(),
                size: picked.size,
                kind: UpdatePackageKind::DebianDeb,
            })
        }
        LinuxDistro::Arch { arch } => {
            let picked = assets.iter().find(|a| {
                a.name.ends_with(".pkg.tar.zst") && asset_matches_arch(&a.name, arch)
            })?;
            Some(UpdateAsset {
                name: picked.name.clone(),
                download_url: picked.browser_download_url.clone(),
                size: picked.size,
                kind: UpdatePackageKind::ArchPkg,
            })
        }
        LinuxDistro::Other { .. } => None,
    }
}

pub fn parse_sha256sums(content: &str, file_name: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim().trim_start_matches('*');
        if rest == file_name
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains('\0')
}

fn is_allowed_download_url(url: &str) -> bool {
    url.starts_with("https://github.com/mrcook1e-ai/antigravity-adwaita/")
        || url.starts_with("https://objects.githubusercontent.com/")
        || url.starts_with("https://release-assets.githubusercontent.com/")
}

fn build_proxied_command(
    program: &str,
    args: &[&str],
    proxy: &ProxyConfig,
) -> Result<Command, String> {
    let mut spec = AgentCommand::new(program).args(args.iter().copied());
    let _ = spec.apply_proxy(proxy).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in &spec.env_remove {
        cmd.env_remove(key);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    Ok(cmd)
}

async fn http_get_text(url: &str, proxy: &ProxyConfig, timeout_secs: u64) -> Result<(u16, String), String> {
    let ua = format!("agy-adwaita/{CURRENT_APP_VERSION}");
    let max_time = timeout_secs.to_string();
    let mut cmd = build_proxied_command(
        "curl",
        &[
            "-sSL",
            "--max-time",
            &max_time,
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: {ua}"),
            "-w",
            "\n%{http_code}",
            url,
        ],
        proxy,
    )?;

    let out = tokio::time::timeout(Duration::from_secs(timeout_secs + 3), cmd.output())
        .await
        .map_err(|_| i18n::t("common.updater.err.timeout").to_string())?
        .map_err(|e| {
            i18n::tf(
                "common.updater.err.curl_failed",
                &[("err", &e.to_string())],
            )
        })?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            i18n::t("common.updater.err.network").to_string()
        } else {
            stderr
        });
    }

    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    let (body, code_str) = raw.rsplit_once('\n').unwrap_or(("", raw.trim()));
    let status = code_str.trim().parse::<u16>().unwrap_or(0);
    Ok((status, body.to_string()))
}

async fn http_download_file(
    url: &str,
    dest: &Path,
    proxy: &ProxyConfig,
    timeout_secs: u64,
) -> Result<(), String> {
    if !is_allowed_download_url(url) {
        return Err(i18n::t("common.updater.err.untrusted_url").to_string());
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }

    let ua = format!("agy-adwaita/{CURRENT_APP_VERSION}");
    let max_time = timeout_secs.to_string();
    let dest_str = dest.to_string_lossy().into_owned();
    let mut cmd = build_proxied_command(
        "curl",
        &[
            "-fsSL",
            "--max-time",
            &max_time,
            "-H",
            &format!("User-Agent: {ua}"),
            "-o",
            &dest_str,
            url,
        ],
        proxy,
    )?;

    let out = tokio::time::timeout(Duration::from_secs(timeout_secs + 5), cmd.output())
        .await
        .map_err(|_| i18n::t("common.updater.err.timeout").to_string())?
        .map_err(|e| {
            i18n::tf(
                "common.updater.err.curl_failed",
                &[("err", &e.to_string())],
            )
        })?;

    if !out.status.success() {
        let _ = tokio::fs::remove_file(dest).await;
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            i18n::t("common.updater.err.download_failed").to_string()
        } else {
            stderr
        });
    }
    Ok(())
}

/// Checks GitHub Releases for a newer version than [`CURRENT_APP_VERSION`].
pub async fn check_for_updates_async(
    proxy: &ProxyConfig,
) -> Result<Option<ReleaseUpdateInfo>, String> {
    let (status, body) = http_get_text(GITHUB_LATEST_RELEASE_URL, proxy, 12).await?;
    if status == 404 {
        // Repository has no published releases yet.
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(i18n::tf(
            "common.updater.err.http_status",
            &[("code", &status.to_string())],
        ));
    }

    let release: GithubReleaseResponse = serde_json::from_str(&body)
        .map_err(|e| i18n::tf("common.updater.err.parse_failed", &[("err", &e.to_string())]))?;
    if release.draft || release.prerelease {
        return Ok(None);
    }

    let normalized = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if !is_newer_version(&normalized, CURRENT_APP_VERSION) {
        return Ok(None);
    }

    let distro = detect_linux_distro();
    let package_asset = select_release_asset(&release.assets, &distro);
    let checksums_url = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS")
        .map(|a| a.browser_download_url.clone());

    let html_url = if release.html_url.trim().is_empty() {
        format!(
            "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/tag/{}",
            release.tag_name
        )
    } else {
        release.html_url
    };

    Ok(Some(ReleaseUpdateInfo {
        version: normalized,
        tag_name: release.tag_name,
        html_url,
        release_notes: release.body.unwrap_or_default().trim().to_string(),
        published_at: release.published_at,
        package_asset,
        checksums_url,
    }))
}

fn update_cache_dir(tag_name: &str) -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir);
    let safe_tag: String = tag_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    base.join("agy-adwaita").join("updates").join(safe_tag)
}

async fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    let out = Command::new("sha256sum")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(i18n::t("common.updater.err.checksum_failed").to_string());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let actual = stdout
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if actual != expected_hex.to_ascii_lowercase() {
        return Err(i18n::t("common.updater.err.checksum_mismatch").to_string());
    }
    Ok(())
}

/// Downloads the distro-matched release package, verifies its SHA-256 against `SHA256SUMS`,
/// and installs it through `pkexec` using the host package manager.
pub async fn download_and_install_update_async(
    info: &ReleaseUpdateInfo,
    proxy: &ProxyConfig,
) -> Result<(), String> {
    let asset = info
        .package_asset
        .as_ref()
        .ok_or_else(|| i18n::t("common.updater.err.no_matching_package").to_string())?;
    if !is_safe_asset_name(&asset.name) {
        return Err(i18n::t("common.updater.err.untrusted_url").to_string());
    }

    let dir = update_cache_dir(&info.tag_name);
    let pkg_path = dir.join(&asset.name);

    http_download_file(&asset.download_url, &pkg_path, proxy, 180).await?;

    if let Some(sums_url) = &info.checksums_url {
        let sums_path = dir.join("SHA256SUMS");
        http_download_file(sums_url, &sums_path, proxy, 30).await?;
        let sums_raw = tokio::fs::read_to_string(&sums_path)
            .await
            .map_err(|e| e.to_string())?;
        let expected = parse_sha256sums(&sums_raw, &asset.name)
            .ok_or_else(|| i18n::t("common.updater.err.checksum_missing").to_string())?;
        if let Err(err) = verify_file_sha256(&pkg_path, &expected).await {
            let _ = tokio::fs::remove_file(&pkg_path).await;
            return Err(err);
        }
    }

    let pkg_str = pkg_path.to_string_lossy().into_owned();
    let install_args: Vec<&str> = match asset.kind {
        UpdatePackageKind::FedoraRpm => {
            if Path::new("/usr/bin/dnf").is_file() {
                vec!["dnf", "upgrade", "-y", &pkg_str]
            } else {
                vec!["rpm", "-Uvh", &pkg_str]
            }
        }
        UpdatePackageKind::DebianDeb => vec!["apt-get", "install", "-y", &pkg_str],
        UpdatePackageKind::ArchPkg => vec!["pacman", "-U", "--noconfirm", &pkg_str],
    };

    let out = Command::new("pkexec")
        .args(&install_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| {
            i18n::tf(
                "common.updater.err.install_failed",
                &[("err", &e.to_string())],
            )
        })?;

    if !out.status.success() {
        let code = out.status.code().unwrap_or(-1);
        if code == 126 || code == 127 {
            return Err(i18n::t("common.updater.err.auth_cancelled").to_string());
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit code {code}")
        };
        return Err(i18n::tf(
            "common.updater.err.install_failed",
            &[("err", &detail)],
        ));
    }

    Ok(())
}

/// Formats a byte count compactly for display (`14.2 MB`, `840 KB`).
pub fn format_package_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GithubReleaseAsset, LinuxDistro, UpdatePackageKind, is_allowed_download_url,
        is_newer_version, parse_os_release, parse_sha256sums, select_release_asset,
    };

    fn sample_assets() -> Vec<GithubReleaseAsset> {
        vec![
            GithubReleaseAsset {
                name: "agy-adwaita-0.4.0-1.fc43.x86_64.rpm".into(),
                browser_download_url:
                    "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/download/v0.4.0/agy-adwaita-0.4.0-1.fc43.x86_64.rpm".into(),
                size: 5_100_000,
            },
            GithubReleaseAsset {
                name: "agy-adwaita-0.4.0-1.fc44.x86_64.rpm".into(),
                browser_download_url:
                    "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/download/v0.4.0/agy-adwaita-0.4.0-1.fc44.x86_64.rpm".into(),
                size: 5_200_000,
            },
            GithubReleaseAsset {
                name: "agy-adwaita-0.4.0-1.fc45.x86_64.rpm".into(),
                browser_download_url:
                    "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/download/v0.4.0/agy-adwaita-0.4.0-1.fc45.x86_64.rpm".into(),
                size: 5_300_000,
            },
            GithubReleaseAsset {
                name: "agy-adwaita_0.4.0-1_amd64_ubuntu26.04.deb".into(),
                browser_download_url:
                    "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/download/v0.4.0/agy-adwaita_0.4.0-1_amd64_ubuntu26.04.deb".into(),
                size: 4_800_000,
            },
            GithubReleaseAsset {
                name: "agy-adwaita_0.4.0-1_amd64_debian13.deb".into(),
                browser_download_url:
                    "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/download/v0.4.0/agy-adwaita_0.4.0-1_amd64_debian13.deb".into(),
                size: 4_700_000,
            },
            GithubReleaseAsset {
                name: "agy-adwaita-0.4.0-1-x86_64.pkg.tar.zst".into(),
                browser_download_url:
                    "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/download/v0.4.0/agy-adwaita-0.4.0-1-x86_64.pkg.tar.zst".into(),
                size: 4_500_000,
            },
            GithubReleaseAsset {
                name: "SHA256SUMS".into(),
                browser_download_url:
                    "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/download/v0.4.0/SHA256SUMS".into(),
                size: 512,
            },
        ]
    }

    #[test]
    fn compares_semver_versions_accurately() {
        assert!(is_newer_version("0.3.1", "0.3.0"));
        assert!(is_newer_version("v0.4.0", "0.3.9"));
        assert!(is_newer_version("1.0.0", "0.99.99"));
        assert!(is_newer_version("0.4.0", "0.4.0-rc.1"));
        assert!(is_newer_version("0.4.0-rc.2", "0.4.0-rc.1"));
        assert!(!is_newer_version("0.3.0", "0.3.0"));
        assert!(!is_newer_version("0.2.9", "0.3.0"));
        assert!(!is_newer_version("0.4.0-rc.1", "0.4.0"));
    }

    #[test]
    fn detects_fedora_ubuntu_debian_and_arch_os_release() {
        assert_eq!(
            parse_os_release("NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=45\n", "x86_64"),
            LinuxDistro::Fedora {
                version_id: Some("45".into()),
                arch: "x86_64".into(),
            }
        );
        assert_eq!(
            parse_os_release("ID=ubuntu\nVERSION_ID=\"26.04\"\nID_LIKE=debian\n", "x86_64"),
            LinuxDistro::Ubuntu {
                version_id: Some("26.04".into()),
                arch: "x86_64".into(),
            }
        );
        assert_eq!(
            parse_os_release("ID=debian\nVERSION_ID=\"13\"\n", "x86_64"),
            LinuxDistro::Debian {
                version_id: Some("13".into()),
                arch: "x86_64".into(),
            }
        );
        assert_eq!(
            parse_os_release("ID=cachyos\nID_LIKE=arch\n", "x86_64"),
            LinuxDistro::Arch {
                arch: "x86_64".into(),
            }
        );
    }

    #[test]
    fn selects_exact_matching_distro_package() {
        let assets = sample_assets();

        let fc45 = select_release_asset(
            &assets,
            &LinuxDistro::Fedora {
                version_id: Some("45".into()),
                arch: "x86_64".into(),
            },
        )
        .unwrap();
        assert_eq!(fc45.name, "agy-adwaita-0.4.0-1.fc45.x86_64.rpm");
        assert_eq!(fc45.kind, UpdatePackageKind::FedoraRpm);

        // Fedora 46 falls back to nearest lower fc45 package.
        let fc46 = select_release_asset(
            &assets,
            &LinuxDistro::Fedora {
                version_id: Some("46".into()),
                arch: "x86_64".into(),
            },
        )
        .unwrap();
        assert_eq!(fc46.name, "agy-adwaita-0.4.0-1.fc45.x86_64.rpm");

        let deb13 = select_release_asset(
            &assets,
            &LinuxDistro::Debian {
                version_id: Some("13".into()),
                arch: "x86_64".into(),
            },
        )
        .unwrap();
        assert_eq!(deb13.name, "agy-adwaita_0.4.0-1_amd64_debian13.deb");
        assert_eq!(deb13.kind, UpdatePackageKind::DebianDeb);

        let arch = select_release_asset(
            &assets,
            &LinuxDistro::Arch {
                arch: "x86_64".into(),
            },
        )
        .unwrap();
        assert_eq!(arch.name, "agy-adwaita-0.4.0-1-x86_64.pkg.tar.zst");
        assert_eq!(arch.kind, UpdatePackageKind::ArchPkg);
    }

    #[test]
    fn parses_sha256sums_and_validates_download_urls() {
        let sums = "\
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  agy-adwaita-0.4.0-1.fc45.x86_64.rpm\n\
fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210 *agy-adwaita-0.4.0-1-x86_64.pkg.tar.zst\n";
        assert_eq!(
            parse_sha256sums(sums, "agy-adwaita-0.4.0-1.fc45.x86_64.rpm").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            parse_sha256sums(sums, "agy-adwaita-0.4.0-1-x86_64.pkg.tar.zst").as_deref(),
            Some("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210")
        );
        assert_eq!(parse_sha256sums(sums, "missing.rpm"), None);

        assert!(is_allowed_download_url(
            "https://github.com/mrcook1e-ai/antigravity-adwaita/releases/download/v0.4.0/foo.rpm"
        ));
        assert!(!is_allowed_download_url("https://evil.example/foo.rpm"));
    }
}
