use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::state::{GitFileChange, GitRepoInfo, GitWorktreeEntry, normalize_dir_path};

pub(super) async fn run_git(
    cwd: &Path,
    args: &[&str],
    timeout_secs: u64,
) -> Option<std::process::Output> {
    tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        tokio::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .env("LC_ALL", "C")
            .args(args)
            .output(),
    )
    .await
    .ok()?
    .ok()
}

pub async fn resolve_git_info(cwd: &Path) -> Option<GitRepoInfo> {
    let top_out = run_git(cwd, &["rev-parse", "--show-toplevel"], 2).await?;
    if !top_out.status.success() {
        return None;
    }
    let repo_root_raw = String::from_utf8_lossy(&top_out.stdout).trim().to_string();
    if repo_root_raw.is_empty() {
        return None;
    }
    let repo_root = normalize_dir_path(Path::new(&repo_root_raw));

    // Resolve branch name robustly, supporting BOTH committed repos and brand-new unborn repos
    // (`git init` with zero commits where `rev-parse --abbrev-ref HEAD` fails).
    let mut is_unborn = false;
    let mut is_detached = false;
    let current_branch = if let Some(sym) =
        run_git(&repo_root, &["symbolic-ref", "--short", "HEAD"], 2)
            .await
            .filter(|o| o.status.success())
    {
        let name = String::from_utf8_lossy(&sym.stdout).trim().to_string();
        let has_head = run_git(&repo_root, &["rev-parse", "--verify", "HEAD"], 2)
            .await
            .is_some_and(|o| o.status.success());
        is_unborn = !has_head;
        if name.is_empty() {
            "HEAD".to_string()
        } else {
            name
        }
    } else if let Some(sha) = run_git(&repo_root, &["rev-parse", "--short", "HEAD"], 2)
        .await
        .filter(|o| o.status.success())
    {
        is_detached = true;
        String::from_utf8_lossy(&sha.stdout).trim().to_string()
    } else {
        return None;
    };

    let mut branches = run_git(
        &repo_root,
        &["branch", "--format=%(refname:short)"],
        2,
    )
    .await
    .filter(|o| o.status.success())
    .map(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();

    if !current_branch.is_empty() && !branches.iter().any(|b| b == &current_branch) {
        branches.insert(0, current_branch.clone());
    }

    let changes = run_git(&repo_root, &["status", "--porcelain=v1", "-u"], 3)
        .await
        .filter(|o| o.status.success())
        .map(|o| parse_git_porcelain_status(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();

    let ignored_paths = run_git(
        &repo_root,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
        3,
    )
    .await
    .filter(|o| o.status.success())
    .map(|o| parse_git_nul_paths(&o.stdout))
    .unwrap_or_default();

    let worktrees = run_git(&repo_root, &["worktree", "list", "--porcelain"], 2)
        .await
        .filter(|o| o.status.success())
        .map(|o| parse_git_worktrees(&String::from_utf8_lossy(&o.stdout), &repo_root))
        .unwrap_or_default();

    let (ahead, behind) = if !is_unborn && !is_detached {
        run_git(
            &repo_root,
            &["rev-list", "--left-right", "--count", "@{u}...HEAD"],
            2,
        )
        .await
        .filter(|o| o.status.success())
        .and_then(|o| {
            let txt = String::from_utf8_lossy(&o.stdout);
            let mut parts = txt.split_whitespace();
            let behind = parts.next()?.parse::<usize>().ok()?;
            let ahead = parts.next()?.parse::<usize>().ok()?;
            Some((ahead, behind))
        })
        .unwrap_or((0, 0))
    } else {
        (0, 0)
    };

    Some(GitRepoInfo {
        repo_root,
        current_branch,
        is_unborn,
        is_detached,
        branches,
        worktrees,
        changes,
        ignored_paths,
        ahead,
        behind,
    })
}

pub fn parse_git_nul_paths(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|chunk| !chunk.is_empty())
        .map(|chunk| {
            String::from_utf8_lossy(chunk)
                .trim_end_matches('/')
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .take(5000)
        .collect()
}

pub fn parse_git_porcelain_status(raw: &str) -> Vec<GitFileChange> {
    let mut out = Vec::new();
    for line in raw.lines().take(250) {
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let raw_path = line[3..].trim();
        if raw_path.is_empty() {
            continue;
        }
        // Handle renames (`old -> new`) and C-quoted paths
        let path_part = raw_path
            .rsplit(" -> ")
            .next()
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_string();

        let untracked = x == '?' && y == '?';
        let staged = !untracked && x != ' ';
        let status = if untracked {
            "??".to_string()
        } else {
            let mut s = String::new();
            if x != ' ' {
                s.push(x);
            }
            if y != ' ' && y != x {
                s.push(y);
            }
            if s.is_empty() { "M".to_string() } else { s }
        };

        out.push(GitFileChange {
            path: path_part,
            status,
            staged,
            untracked,
        });
    }
    out
}

pub fn parse_git_worktrees(raw: &str, current_root: &Path) -> Vec<GitWorktreeEntry> {
    let mut entries = Vec::new();
    let mut cur_path: Option<PathBuf> = None;
    let mut cur_branch: Option<String> = None;

    let flush = |entries: &mut Vec<GitWorktreeEntry>,
                 p: &mut Option<PathBuf>,
                 b: &mut Option<String>| {
        if let Some(path) = p.take() {
            let norm = normalize_dir_path(&path);
            let is_current = norm == current_root;
            entries.push(GitWorktreeEntry {
                path: norm,
                branch: b.take(),
                is_current,
            });
        } else {
            b.take();
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut entries, &mut cur_path, &mut cur_branch);
        } else if let Some(rest) = trimmed.strip_prefix("worktree ") {
            flush(&mut entries, &mut cur_path, &mut cur_branch);
            cur_path = Some(PathBuf::from(rest.trim()));
        } else if let Some(rest) = trimmed.strip_prefix("branch ") {
            let short = rest
                .trim()
                .strip_prefix("refs/heads/")
                .unwrap_or(rest.trim());
            cur_branch = Some(short.to_string());
        } else if trimmed == "detached" && cur_branch.is_none() {
            cur_branch = Some("detached".to_string());
        }
    }
    flush(&mut entries, &mut cur_path, &mut cur_branch);
    entries
}

pub(super) async fn checkout_git_branch_async(cwd: &Path, branch: &str) -> Result<(), String> {
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["checkout", branch])
            .output(),
    )
    .await
    .map_err(|_| "Таймаут git checkout".to_string())?
    .map_err(|e| format!("Не удалось запустить git: {e}"))?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git checkout {branch} завершился с ошибкой")
        } else {
            stderr
        })
    }
}

pub(super) async fn create_git_branch_async(cwd: &Path, branch: &str) -> Result<(), String> {
    let clean = branch.trim();
    if clean.is_empty() {
        return Err("Имя ветки не может быть пустым".into());
    }
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["checkout", "-b", clean])
            .output(),
    )
    .await
    .map_err(|_| "Таймаут git checkout -b".to_string())?
    .map_err(|e| format!("Не удалось запустить git: {e}"))?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("Не удалось создать ветку {clean}")
        } else {
            stderr
        })
    }
}

pub(super) async fn create_git_worktree_async(cwd: &Path, branch: &str) -> Result<PathBuf, String> {
    let clean = branch.trim();
    if clean.is_empty() {
        return Err("Имя ветки для worktree не может быть пустым".into());
    }
    let Some(info) = resolve_git_info(cwd).await else {
        return Err("Папка не является Git-репозиторием".into());
    };
    if info.is_unborn {
        return Err("Для создания Git worktree нужен хотя бы один коммит".into());
    }
    let safe_suffix: String = clean
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let base_name = info
        .repo_root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let parent = info
        .repo_root
        .parent()
        .unwrap_or_else(|| Path::new("/tmp"));
    let target_dir = parent.join(format!("{base_name}-{safe_suffix}"));

    let branch_exists = info.branches.iter().any(|b| b == clean);
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C").arg(&info.repo_root).args(["worktree", "add"]);
    if !branch_exists {
        cmd.arg("-b").arg(clean).arg(&target_dir);
    } else {
        cmd.arg(&target_dir).arg(clean);
    }

    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .map_err(|_| "Таймаут git worktree add".to_string())?
        .map_err(|e| format!("Не удалось запустить git: {e}"))?;

    if out.status.success() {
        Ok(normalize_dir_path(&target_dir))
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "git worktree add завершился с ошибкой".into()
        } else {
            stderr
        })
    }
}

pub(super) async fn load_git_diff_async(
    cwd: &Path,
    rel_path: &str,
    untracked: bool,
) -> Result<Option<String>, String> {
    if untracked {
        return Ok(None);
    }
    // Try diff against HEAD first; fall back to `--cached` / plain diff for unborn repos.
    if let Some(out) = run_git(cwd, &["diff", "HEAD", "--", rel_path], 4).await
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout).into_owned();
        if !txt.trim().is_empty() {
            return Ok(Some(txt));
        }
    }
    if let Some(out) = run_git(cwd, &["diff", "--cached", "--", rel_path], 4).await
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout).into_owned();
        if !txt.trim().is_empty() {
            return Ok(Some(txt));
        }
    }
    if let Some(out) = run_git(cwd, &["diff", "--", rel_path], 4).await
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout).into_owned();
        if !txt.trim().is_empty() {
            return Ok(Some(txt));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{parse_git_porcelain_status, parse_git_worktrees, resolve_git_info};

    #[test]
    fn parses_git_porcelain_changes() {
        let raw = " M crates/agy-adwaita/src/main.rs\nA  README.md\nR  old.rs -> new.rs\n?? docs/new.md\n";
        let changes = parse_git_porcelain_status(raw);
        assert_eq!(changes.len(), 4);
        assert_eq!(changes[0].path, "crates/agy-adwaita/src/main.rs");
        assert_eq!(changes[0].status, "M");
        assert!(!changes[0].staged);
        assert!(!changes[0].untracked);

        assert_eq!(changes[1].path, "README.md");
        assert!(changes[1].staged);

        assert_eq!(changes[2].path, "new.rs");
        assert_eq!(changes[2].status, "R");

        assert_eq!(changes[3].path, "docs/new.md");
        assert!(changes[3].untracked);
        assert_eq!(changes[3].status, "??");
    }

    #[test]
    fn parses_git_worktree_list() {
        let raw = "worktree /tmp/repo\nHEAD abcdef\nbranch refs/heads/main\n\nworktree /tmp/repo-feat\nHEAD 123456\nbranch refs/heads/feat\n";
        let list = parse_git_worktrees(raw, &PathBuf::from("/tmp/repo"));
        assert_eq!(list.len(), 2);
        assert!(list[0].is_current);
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert!(!list[1].is_current);
        assert_eq!(list[1].branch.as_deref(), Some("feat"));
    }

    #[tokio::test]
    async fn resolves_unborn_git_repository_with_zero_commits() {
        let dir = std::env::temp_dir().join(format!(
            "agy-adwaita-git-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let status = std::process::Command::new("git")
            .arg("init")
            .arg("-b")
            .arg("main")
            .arg(&dir)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::write(dir.join(".gitignore"), "target/\n*.log\n").unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/build.bin"), "x").unwrap();
        std::fs::write(dir.join("debug.log"), "log\n").unwrap();
        std::fs::write(dir.join("hello.txt"), "hello\n").unwrap();

        let info = resolve_git_info(&dir).await.expect("must detect unborn git repo");
        assert_eq!(info.current_branch, "main");
        assert!(info.is_unborn);
        assert!(info.changes.iter().any(|c| c.path == "hello.txt"));
        assert!(info.ignored_paths.iter().any(|p| p == "target"));
        assert!(info.ignored_paths.iter().any(|p| p == "debug.log"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_nul_separated_ignored_paths() {
        let raw = b"target/\0node_modules/\0logs/app 1.log\0";
        let paths = super::parse_git_nul_paths(raw);
        assert_eq!(paths, vec!["target", "node_modules", "logs/app 1.log"]);
    }
}
