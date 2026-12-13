use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use crate::i18n;
use crate::state::{
    GitCommitEntry, GitFileChange, GitHunkAction, GitRepoInfo, GitStashAction, GitStashEntry,
    GitSyncAction, GitWorktreeEntry, normalize_dir_path,
};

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
            .args(["-c", "core.quotepath=false"])
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .args(args)
            .output(),
    )
    .await
    .ok()?
    .ok()
}

async fn run_git_res(
    cwd: &Path,
    args: &[&str],
    timeout_secs: u64,
    timeout_label: &str,
) -> Result<std::process::Output, String> {
    tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        tokio::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["-c", "core.quotepath=false"])
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .args(args)
            .output(),
    )
    .await
    .map_err(|_| i18n::tf("common.git.err.timeout", &[("op", timeout_label)]))?
    .map_err(|e| i18n::tf("common.git.err.spawn", &[("err", &e.to_string())]))
}

fn extract_git_error(out: &std::process::Output, fallback: &str) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    match (stderr.is_empty(), stdout.is_empty()) {
        (false, true) => stderr,
        (true, false) => stdout,
        (false, false) => format!("{stderr}\n{stdout}"),
        (true, true) => fallback.to_string(),
    }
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

    let branches_fut = run_git(
        &repo_root,
        &["branch", "--format=%(refname:short)"],
        2,
    );
    let changes_fut = run_git(&repo_root, &["status", "--porcelain=v1", "-u"], 3);
    let ignored_fut = run_git(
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
    );
    let worktrees_fut = run_git(&repo_root, &["worktree", "list", "--porcelain"], 2);
    let ahead_behind_fut = async {
        if !is_unborn && !is_detached {
            run_git(
                &repo_root,
                &["rev-list", "--left-right", "--count", "@{u}...HEAD"],
                2,
            )
            .await
        } else {
            None
        }
    };

    let (branches_out, changes_out, ignored_out, worktrees_out, ahead_behind_out) = tokio::join!(
        branches_fut,
        changes_fut,
        ignored_fut,
        worktrees_fut,
        ahead_behind_fut,
    );

    let mut branches = branches_out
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

    let changes = changes_out
        .filter(|o| o.status.success())
        .map(|o| parse_git_porcelain_status(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();

    let ignored_paths = ignored_out
        .filter(|o| o.status.success())
        .map(|o| parse_git_nul_paths(&o.stdout))
        .unwrap_or_default();

    let worktrees = worktrees_out
        .filter(|o| o.status.success())
        .map(|o| parse_git_worktrees(&String::from_utf8_lossy(&o.stdout), &repo_root))
        .unwrap_or_default();

    let (ahead, behind) = ahead_behind_out
        .filter(|o| o.status.success())
        .and_then(|o| {
            let txt = String::from_utf8_lossy(&o.stdout);
            let mut parts = txt.split_whitespace();
            let behind = parts.next()?.parse::<usize>().ok()?;
            let ahead = parts.next()?.parse::<usize>().ok()?;
            Some((ahead, behind))
        })
        .unwrap_or((0, 0));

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

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if !(trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2) {
        return trimmed.to_string();
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let bytes = inner.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                }
                b'"' => {
                    out.push(b'"');
                    i += 2;
                }
                b'0'..=b'7' => {
                    let mut val = 0u8;
                    let mut digits = 0;
                    while digits < 3
                        && i + 1 + digits < bytes.len()
                        && matches!(bytes[i + 1 + digits], b'0'..=b'7')
                    {
                        val = val.wrapping_mul(8).wrapping_add(bytes[i + 1 + digits] - b'0');
                        digits += 1;
                    }
                    out.push(val);
                    i += 1 + digits;
                }
                other => {
                    out.push(other);
                    i += 2;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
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
        // Handle renames (`old -> new`) and optional C-quoted paths
        let path_part = raw_path
            .rsplit(" -> ")
            .next()
            .map(unquote_git_path)
            .unwrap_or_else(|| unquote_git_path(raw_path));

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

pub fn parse_git_log(raw: &str) -> Vec<GitCommitEntry> {
    let mut commits = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split('\x1f').collect();
        if parts.len() < 5 {
            continue;
        }
        let hash = parts[0].trim().to_string();
        if hash.is_empty() {
            continue;
        }
        let short_hash = parts[1].trim().to_string();
        let subject = parts[2].trim().to_string();
        let author = parts[3].trim().to_string();
        let relative_time = parts[4].trim().to_string();
        let refs = parts.get(5).map(|s| s.trim().to_string()).unwrap_or_default();
        commits.push(GitCommitEntry {
            hash,
            short_hash,
            subject,
            author,
            relative_time,
            refs,
        });
    }
    commits
}

pub fn parse_git_stashes(raw: &str) -> Vec<GitStashEntry> {
    let mut stashes = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.trim().is_empty() {
            continue;
        }
        let Some((idx, subject)) = trimmed.split_once('\x1f') else {
            continue;
        };
        let index = idx.trim().to_string();
        if index.is_empty() {
            continue;
        }
        let subject = subject.trim();
        let (branch, message) = if let Some(rest) = subject.strip_prefix("WIP on ") {
            if let Some((br, msg)) = rest.split_once(": ") {
                (br.trim().to_string(), format!("WIP: {}", msg.trim()))
            } else {
                (String::new(), subject.to_string())
            }
        } else if let Some(rest) = subject.strip_prefix("On ") {
            if let Some((br, msg)) = rest.split_once(": ") {
                (br.trim().to_string(), msg.trim().to_string())
            } else {
                (String::new(), subject.to_string())
            }
        } else {
            (String::new(), subject.to_string())
        };
        stashes.push(GitStashEntry {
            index,
            branch,
            message,
        });
    }
    stashes
}

pub fn extract_first_http_url(raw: &str) -> Option<String> {
    for token in raw.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| {
            matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | ',' | ';')
        });
        let cleaned = cleaned.trim_end_matches('.');
        if (cleaned.starts_with("https://") || cleaned.starts_with("http://"))
            && cleaned.len() > "https://".len()
        {
            return Some(cleaned.to_string());
        }
    }
    None
}

pub(super) async fn checkout_git_branch_async(cwd: &Path, branch: &str) -> Result<(), String> {
    let out = run_git_res(cwd, &["checkout", branch], 5, "git checkout").await?;
    if out.status.success() {
        Ok(())
    } else {
        Err(extract_git_error(
            &out,
            &i18n::tf(
                "common.git.err.cmd_failed",
                &[("cmd", &format!("git checkout {branch}"))],
            ),
        ))
    }
}

pub(super) async fn create_git_branch_async(cwd: &Path, branch: &str) -> Result<(), String> {
    let clean = branch.trim();
    if clean.is_empty() {
        return Err(i18n::t("common.git.err.empty_branch").to_string());
    }
    let out = run_git_res(cwd, &["checkout", "-b", clean], 5, "git checkout -b").await?;
    if out.status.success() {
        Ok(())
    } else {
        Err(extract_git_error(
            &out,
            &i18n::tf("common.git.err.create_branch", &[("branch", clean)]),
        ))
    }
}

pub(super) async fn create_git_worktree_async(cwd: &Path, branch: &str) -> Result<PathBuf, String> {
    let clean = branch.trim();
    if clean.is_empty() {
        return Err(i18n::t("common.git.err.empty_worktree_branch").to_string());
    }
    let Some(info) = resolve_git_info(cwd).await else {
        return Err(i18n::t("common.git.err.not_a_repo").to_string());
    };
    if info.is_unborn {
        return Err(i18n::t("common.git.err.worktree_needs_commit").to_string());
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
        .map_err(|_| i18n::tf("common.git.err.timeout", &[("op", "git worktree add")]))?
        .map_err(|e| i18n::tf("common.git.err.spawn", &[("err", &e.to_string())]))?;

    if out.status.success() {
        Ok(normalize_dir_path(&target_dir))
    } else {
        Err(extract_git_error(
            &out,
            &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git worktree add")]),
        ))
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
    // Try diff against HEAD first so both staged and unstaged edits are included cleanly.
    if let Some(out) = run_git(
        cwd,
        &[
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
            rel_path,
        ],
        4,
    )
    .await
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout).into_owned();
        if !txt.trim().is_empty() {
            return Ok(Some(txt));
        }
    }

    let cached = run_git(
        cwd,
        &[
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            "--",
            rel_path,
        ],
        4,
    )
    .await
    .filter(|o| o.status.success())
    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    .filter(|s| !s.trim().is_empty());

    let unstaged = run_git(
        cwd,
        &[
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--",
            rel_path,
        ],
        4,
    )
    .await
    .filter(|o| o.status.success())
    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    .filter(|s| !s.trim().is_empty());

    match (cached, unstaged) {
        (Some(mut c), Some(u)) => {
            if !c.ends_with('\n') {
                c.push('\n');
            }
            c.push_str(&u);
            Ok(Some(c))
        }
        (Some(c), None) => Ok(Some(c)),
        (None, Some(u)) => Ok(Some(u)),
        (None, None) => Ok(None),
    }
}

pub(super) async fn apply_git_hunk_async(
    cwd: &Path,
    rel_path: &str,
    patch: &str,
    action: GitHunkAction,
) -> Result<String, String> {
    if patch.trim().is_empty() {
        return Err(i18n::t("common.git.err.empty_hunk_patch").to_string());
    }

    let mut payload = patch.to_string();
    if !payload.ends_with('\n') {
        payload.push('\n');
    }

    let args: &[&str] = match action {
        GitHunkAction::Stage => &["apply", "--cached", "--unidiff-zero", "-"],
        GitHunkAction::Unstage => &["apply", "--cached", "-R", "--unidiff-zero", "-"],
        GitHunkAction::Revert => &["apply", "-R", "--unidiff-zero", "-"],
    };

    let mut child = tokio::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| i18n::tf("common.git.err.spawn_apply", &[("err", &e.to_string())]))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(payload.as_bytes())
            .await
            .map_err(|e| i18n::tf("common.git.err.write_apply", &[("err", &e.to_string())]))?;
        let _ = stdin.shutdown().await;
    }

    let out = tokio::time::timeout(Duration::from_secs(6), child.wait_with_output())
        .await
        .map_err(|_| i18n::tf("common.git.err.timeout", &[("op", "git apply")]))?
        .map_err(|e| i18n::tf("common.git.err.wait_apply", &[("err", &e.to_string())]))?;

    if out.status.success() {
        let key = match action {
            GitHunkAction::Stage => "common.git.hunk_staged",
            GitHunkAction::Unstage => "common.git.hunk_unstaged",
            GitHunkAction::Revert => "common.git.hunk_reverted",
        };
        Ok(i18n::tf(key, &[("path", rel_path)]))
    } else {
        Err(extract_git_error(
            &out,
            &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git apply")]),
        ))
    }
}

pub(super) async fn commit_git_async(
    cwd: &Path,
    message: &str,
    amend: bool,
) -> Result<String, String> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(i18n::t("common.git.err.empty_commit_msg").to_string());
    }

    let mut args = vec!["commit"];
    if amend {
        args.push("--amend");
    }
    args.push("-m");
    args.push(trimmed);

    let out = run_git_res(cwd, &args, 10, "git commit").await?;
    if out.status.success() {
        Ok(if amend {
            i18n::t("common.git.commit_amended").to_string()
        } else {
            i18n::t("common.git.commit_created").to_string()
        })
    } else {
        Err(extract_git_error(
            &out,
            &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git commit")]),
        ))
    }
}

pub(super) async fn git_sync_async(cwd: &Path, action: GitSyncAction) -> Result<String, String> {
    match action {
        GitSyncAction::Fetch => {
            let out = run_git_res(cwd, &["fetch", "--prune"], 30, "git fetch").await?;
            if out.status.success() {
                Ok(i18n::t("common.git.fetch_ok").to_string())
            } else {
                Err(extract_git_error(
                    &out,
                    &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git fetch")]),
                ))
            }
        }
        GitSyncAction::Pull => {
            let out = run_git_res(cwd, &["pull", "--ff-only"], 30, "git pull").await?;
            if out.status.success() {
                Ok(i18n::t("common.git.pull_ok").to_string())
            } else {
                let detail = extract_git_error(
                    &out,
                    &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git pull --ff-only")]),
                );
                let lower = detail.to_ascii_lowercase();
                if lower.contains("not possible to fast-forward")
                    || lower.contains("diverging")
                    || lower.contains("divergent")
                {
                    Err(i18n::tf(
                        "common.git.err.pull_diverged",
                        &[("detail", &detail)],
                    ))
                } else {
                    Err(detail)
                }
            }
        }
        GitSyncAction::Push => {
            let has_upstream = run_git(
                cwd,
                &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
                3,
            )
            .await
            .is_some_and(|o| o.status.success());

            let out = if has_upstream {
                run_git_res(cwd, &["push"], 30, "git push").await?
            } else {
                let branch = run_git(cwd, &["symbolic-ref", "--short", "HEAD"], 3)
                    .await
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .filter(|s| !s.is_empty());
                let remotes = run_git(cwd, &["remote"], 3)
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
                let target_remote = if remotes.iter().any(|r| r == "origin") {
                    Some("origin".to_string())
                } else {
                    remotes.into_iter().next()
                };

                if let (Some(remote), Some(branch)) = (target_remote, branch) {
                    run_git_res(
                        cwd,
                        &["push", "--set-upstream", &remote, &branch],
                        30,
                        "git push",
                    )
                    .await?
                } else {
                    run_git_res(cwd, &["push"], 30, "git push").await?
                }
            };

            if out.status.success() {
                Ok(i18n::t("common.git.push_ok").to_string())
            } else {
                Err(extract_git_error(
                    &out,
                    &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git push")]),
                ))
            }
        }
    }
}

pub(super) async fn git_stash_async(cwd: &Path, action: GitStashAction) -> Result<String, String> {
    match action {
        GitStashAction::Push { message } => {
            let clean_msg = message
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let mut args = vec!["stash", "push", "-u"];
            if let Some(ref m) = clean_msg {
                args.push("-m");
                args.push(m.as_str());
            }
            let out = run_git_res(cwd, &args, 10, "git stash push").await?;
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if stdout.contains("No local changes to save") {
                    Ok(i18n::t("common.git.stash_nothing").to_string())
                } else {
                    Ok(i18n::t("common.git.stash_pushed").to_string())
                }
            } else {
                Err(extract_git_error(
                    &out,
                    &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git stash push")]),
                ))
            }
        }
        GitStashAction::Pop => {
            let out = run_git_res(cwd, &["stash", "pop"], 10, "git stash pop").await?;
            if out.status.success() {
                Ok(i18n::t("common.git.stash_popped").to_string())
            } else {
                Err(extract_git_error(
                    &out,
                    &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git stash pop")]),
                ))
            }
        }
        GitStashAction::Apply(idx) => {
            let clean = idx.trim();
            if clean.is_empty() {
                return Err(i18n::t("common.git.err.empty_stash_index").to_string());
            }
            let out = run_git_res(cwd, &["stash", "apply", clean], 10, "git stash apply").await?;
            if out.status.success() {
                Ok(i18n::tf("common.git.stash_applied", &[("index", clean)]))
            } else {
                Err(extract_git_error(
                    &out,
                    &i18n::tf(
                        "common.git.err.cmd_failed",
                        &[("cmd", &format!("git stash apply {clean}"))],
                    ),
                ))
            }
        }
        GitStashAction::Drop(idx) => {
            let clean = idx.trim();
            if clean.is_empty() {
                return Err(i18n::t("common.git.err.empty_stash_index").to_string());
            }
            let out = run_git_res(cwd, &["stash", "drop", clean], 10, "git stash drop").await?;
            if out.status.success() {
                Ok(i18n::tf("common.git.stash_dropped", &[("index", clean)]))
            } else {
                Err(extract_git_error(
                    &out,
                    &i18n::tf(
                        "common.git.err.cmd_failed",
                        &[("cmd", &format!("git stash drop {clean}"))],
                    ),
                ))
            }
        }
    }
}

pub(super) async fn load_git_log_async(
    cwd: &Path,
    limit: usize,
) -> Result<Vec<GitCommitEntry>, String> {
    let lim = limit.clamp(1, 500).to_string();
    let out = run_git_res(
        cwd,
        &[
            "log",
            "-n",
            &lim,
            "--format=%H%x1f%h%x1f%s%x1f%an%x1f%ar%x1f%D",
        ],
        6,
        "git log",
    )
    .await?;

    if out.status.success() {
        Ok(parse_git_log(&String::from_utf8_lossy(&out.stdout)))
    } else {
        let detail = extract_git_error(
            &out,
            &i18n::tf("common.git.err.cmd_failed", &[("cmd", "git log")]),
        );
        let lower = detail.to_ascii_lowercase();
        if lower.contains("does not have any commits yet") || lower.contains("bad default revision")
        {
            Ok(Vec::new())
        } else {
            Err(detail)
        }
    }
}

pub(super) async fn load_git_commit_diff_async(cwd: &Path, hash: &str) -> Result<String, String> {
    let clean = hash.trim();
    if clean.is_empty() {
        return Err(i18n::t("common.git.err.empty_commit_hash").to_string());
    }
    let out = run_git_res(
        cwd,
        &[
            "show",
            "--format=medium",
            "--stat",
            "--patch",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            clean,
        ],
        8,
        "git show",
    )
    .await?;

    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(extract_git_error(
            &out,
            &i18n::tf("common.git.err.load_commit", &[("hash", clean)]),
        ))
    }
}

pub(super) async fn load_branch_diff_async(
    cwd: &Path,
    base_branch: &str,
) -> Result<(String, Option<String>), String> {
    let base = base_branch.trim();
    if base.is_empty() {
        return Err(i18n::t("common.git.err.empty_base_branch").to_string());
    }

    let current_branch = run_git(cwd, &["symbolic-ref", "--short", "HEAD"], 2)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| None);

    let current = match current_branch {
        Some(b) => b,
        None => run_git(cwd, &["rev-parse", "--short", "HEAD"], 2)
            .await
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "HEAD".to_string()),
    };

    let triple_dot = format!("{base}...HEAD");
    let out = match run_git_res(
        cwd,
        &[
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &triple_dot,
        ],
        10,
        "git diff",
    )
    .await
    {
        Ok(o) if o.status.success() => o,
        _ => {
            let double_dot = format!("{base}..HEAD");
            let fallback = run_git_res(
                cwd,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    &double_dot,
                ],
                10,
                "git diff",
            )
            .await?;
            if !fallback.status.success() {
                return Err(extract_git_error(
                    &fallback,
                    &i18n::tf("common.git.err.branch_diff", &[("base", base)]),
                ));
            }
            fallback
        }
    };

    let txt = String::from_utf8_lossy(&out.stdout).into_owned();
    if txt.trim().is_empty() {
        Ok((current, None))
    } else {
        Ok((current, Some(txt)))
    }
}

pub(super) async fn load_git_stashes_async(cwd: &Path) -> Vec<GitStashEntry> {
    run_git(cwd, &["stash", "list", "--format=%gd%x1f%gs"], 4)
        .await
        .filter(|o| o.status.success())
        .map(|o| parse_git_stashes(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

pub(super) async fn create_pull_request_async(
    cwd: &Path,
    base_branch: &str,
) -> (Option<String>, String, bool) {
    let base = base_branch.trim();
    if base.is_empty() {
        return (None, i18n::t("common.git.err.pr_empty_base").to_string(), true);
    }

    let prefer_glab = run_git(cwd, &["remote", "get-url", "origin"], 2)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase())
        .is_some_and(|url| url.contains("gitlab"));

    let candidates: [(&str, Vec<&str>); 2] = if prefer_glab {
        [
            ("glab", vec!["mr", "create", "--fill", "--target-branch", base]),
            ("gh", vec!["pr", "create", "--fill", "--base", base]),
        ]
    } else {
        [
            ("gh", vec!["pr", "create", "--fill", "--base", base]),
            ("glab", vec!["mr", "create", "--fill", "--target-branch", base]),
        ]
    };

    let mut installed_any = false;
    let mut last_error: Option<String> = None;

    for (bin, args) in candidates {
        let res = tokio::time::timeout(
            Duration::from_secs(30),
            tokio::process::Command::new(bin)
                .current_dir(cwd)
                .env("GH_PROMPT_DISABLED", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(Stdio::null())
                .args(&args)
                .output(),
        )
        .await;

        match res {
            Ok(Ok(out)) => {
                installed_any = true;
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let combined = match (stdout.is_empty(), stderr.is_empty()) {
                    (false, true) => stdout,
                    (true, false) => stderr,
                    (false, false) => format!("{stdout}\n{stderr}"),
                    (true, true) => String::new(),
                };
                if out.status.success() {
                    let url = extract_first_http_url(&combined);
                    let msg = match &url {
                        Some(u) => i18n::tf("common.git.pr_created_url", &[("url", u)]),
                        None if !combined.is_empty() => combined,
                        None => i18n::t("common.git.pr_created").to_string(),
                    };
                    return (url, msg, false);
                }

                let lower = combined.to_ascii_lowercase();
                let friendly = if lower.contains("auth login")
                    || lower.contains("not logged")
                    || lower.contains("authentication")
                {
                    i18n::tf(
                        "common.git.err.cli_not_authed",
                        &[("bin", bin), ("detail", &combined)],
                    )
                } else if combined.is_empty() {
                    match out.status.code() {
                        Some(code) => i18n::tf(
                            "common.git.err.cli_failed_code",
                            &[("bin", bin), ("code", &code.to_string())],
                        ),
                        None => i18n::tf("common.git.err.cmd_failed", &[("cmd", bin)]),
                    }
                } else {
                    combined
                };
                last_error = Some(friendly);
                break;
            }
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                continue;
            }
            Ok(Err(err)) => {
                installed_any = true;
                last_error = Some(i18n::tf(
                    "common.git.err.cli_spawn",
                    &[("bin", bin), ("err", &err.to_string())],
                ));
                break;
            }
            Err(_) => {
                installed_any = true;
                last_error = Some(i18n::tf("common.git.err.timeout", &[("op", bin)]));
                break;
            }
        }
    }

    if !installed_any {
        return (
            None,
            i18n::t("common.git.err.pr_cli_missing").to_string(),
            true,
        );
    }

    (
        None,
        last_error.unwrap_or_else(|| i18n::t("common.git.err.pr_failed").to_string()),
        true,
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::state::{GitHunkAction, GitStashAction};

    use super::{
        apply_git_hunk_async, commit_git_async, extract_first_http_url, load_branch_diff_async,
        load_git_commit_diff_async, load_git_diff_async, load_git_log_async,
        load_git_stashes_async, parse_git_log, parse_git_porcelain_status, parse_git_stashes,
        parse_git_worktrees, resolve_git_info,
    };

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

    #[test]
    fn parses_git_log_entries_and_refs() {
        let raw = concat!(
            "0123456789abcdef\x1f0123456\x1ffeat: git review 2.0\x1fAlice\x1f2 hours ago\x1fHEAD -> main, origin/main\n",
            "fedcba9876543210\x1ffedcba9\x1fchore: cleanup\x1fBob\x1f3 days ago\x1f\n",
        );
        let commits = parse_git_log(raw);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].hash, "0123456789abcdef");
        assert_eq!(commits[0].short_hash, "0123456");
        assert_eq!(commits[0].subject, "feat: git review 2.0");
        assert_eq!(commits[0].author, "Alice");
        assert_eq!(commits[0].relative_time, "2 hours ago");
        assert_eq!(commits[0].refs, "HEAD -> main, origin/main");
        assert_eq!(commits[1].refs, "");
    }

    #[test]
    fn parses_git_stash_list_entries() {
        let raw = concat!(
            "stash@{0}\x1fWIP on main: abc1234 initial\n",
            "stash@{1}\x1fOn feat/diff: save local tweaks\n",
            "stash@{2}\x1fcustom stash entry\n",
        );
        let stashes = parse_git_stashes(raw);
        assert_eq!(stashes.len(), 3);
        assert_eq!(stashes[0].index, "stash@{0}");
        assert_eq!(stashes[0].branch, "main");
        assert_eq!(stashes[0].message, "WIP: abc1234 initial");
        assert_eq!(stashes[1].index, "stash@{1}");
        assert_eq!(stashes[1].branch, "feat/diff");
        assert_eq!(stashes[1].message, "save local tweaks");
        assert_eq!(stashes[2].index, "stash@{2}");
        assert_eq!(stashes[2].branch, "");
        assert_eq!(stashes[2].message, "custom stash entry");
    }

    #[test]
    fn extracts_pr_url_from_cli_output() {
        let out = "Creating pull request for feat into main\nhttps://github.com/org/repo/pull/42.\n";
        assert_eq!(
            extract_first_http_url(out).as_deref(),
            Some("https://github.com/org/repo/pull/42")
        );
        assert_eq!(extract_first_http_url("no link here"), None);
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

        let empty_log = load_git_log_async(&dir, 20).await.unwrap();
        assert!(empty_log.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn integration_commit_hunk_apply_log_and_branch_diff_in_temp_repo() {
        let dir = std::env::temp_dir().join(format!(
            "agy-adwaita-git-review-int-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let run = |args: &[&str]| {
            let st = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .env("LC_ALL", "C")
                .args(args)
                .status()
                .unwrap();
            assert!(st.success(), "git {:?} failed", args);
        };

        run(&["init", "-b", "main"]);
        run(&["config", "user.name", "Test User"]);
        run(&["config", "user.email", "test@example.com"]);

        let initial_lines: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        std::fs::write(dir.join("notes.txt"), &initial_lines).unwrap();
        run(&["add", "notes.txt"]);

        // Empty commit message rejected
        assert!(commit_git_async(&dir, "   ", false).await.is_err());

        // Real initial commit
        commit_git_async(&dir, "init notes", false).await.unwrap();

        // Create feature branch and edit two separated hunks
        run(&["checkout", "-b", "feat/review"]);
        let edited_lines: String = (1..=20)
            .map(|i| match i {
                2 => "line 2 edited\n".to_string(),
                18 => "line 18 edited\n".to_string(),
                _ => format!("line {i}\n"),
            })
            .collect();
        std::fs::write(dir.join("notes.txt"), &edited_lines).unwrap();

        let diff_txt = load_git_diff_async(&dir, "notes.txt", false)
            .await
            .unwrap()
            .expect("diff should exist");

        // Extract just the first hunk patch manually for backend integration check
        let mut first_hunk_patch = String::new();
        let mut hunk_count = 0;
        for line in diff_txt.lines() {
            if line.starts_with("@@") {
                hunk_count += 1;
                if hunk_count > 1 {
                    break;
                }
            }
            first_hunk_patch.push_str(line);
            first_hunk_patch.push('\n');
        }
        assert_eq!(hunk_count, 2, "should produce 2 separate hunks");

        // Stage only hunk 1 via ApplyGitHunk
        apply_git_hunk_async(&dir, "notes.txt", &first_hunk_patch, GitHunkAction::Stage)
            .await
            .unwrap();

        let info = resolve_git_info(&dir).await.unwrap();
        let ch = info.changes.iter().find(|c| c.path == "notes.txt").unwrap();
        assert!(ch.staged);
        assert_eq!(ch.status, "M");

        let cached_out = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["diff", "--cached", "--", "notes.txt"])
            .output()
            .unwrap();
        let cached_txt = String::from_utf8_lossy(&cached_out.stdout);
        assert!(cached_txt.contains("line 2 edited"));
        assert!(!cached_txt.contains("line 18 edited"));

        let wt_out = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["diff", "--", "notes.txt"])
            .output()
            .unwrap();
        let wt_txt = String::from_utf8_lossy(&wt_out.stdout);
        assert!(!wt_txt.contains("line 2 edited"));
        assert!(wt_txt.contains("line 18 edited"));

        // Unstage hunk 1 and re-stage it to verify Unstage path
        apply_git_hunk_async(&dir, "notes.txt", &first_hunk_patch, GitHunkAction::Unstage)
            .await
            .unwrap();
        let info_unstaged = resolve_git_info(&dir).await.unwrap();
        assert!(!info_unstaged.changes[0].staged);
        apply_git_hunk_async(&dir, "notes.txt", &first_hunk_patch, GitHunkAction::Stage)
            .await
            .unwrap();

        // Commit staged hunk 1 and amend its message
        commit_git_async(&dir, "stage hunk 1", false).await.unwrap();
        commit_git_async(&dir, "stage hunk 1 amended", true)
            .await
            .unwrap();

        // Revert remaining hunk 2 in working tree
        let rem_diff = load_git_diff_async(&dir, "notes.txt", false)
            .await
            .unwrap()
            .expect("hunk 2 should still be unstaged");
        apply_git_hunk_async(&dir, "notes.txt", &rem_diff, GitHunkAction::Revert)
            .await
            .unwrap();
        assert!(
            load_git_diff_async(&dir, "notes.txt", false)
                .await
                .unwrap()
                .is_none()
        );

        // Verify git log + commit diff + branch diff
        let commits = load_git_log_async(&dir, 10).await.unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].subject, "stage hunk 1 amended");

        let commit_diff = load_git_commit_diff_async(&dir, &commits[0].hash)
            .await
            .unwrap();
        assert!(commit_diff.contains("stage hunk 1 amended"));
        assert!(commit_diff.contains("+line 2 edited"));

        let (curr_br, branch_diff) = load_branch_diff_async(&dir, "main").await.unwrap();
        assert_eq!(curr_br, "feat/review");
        assert!(branch_diff.unwrap().contains("+line 2 edited"));

        // Verify stash Push -> List -> Apply -> Drop
        std::fs::write(dir.join("notes.txt"), "dirty for stash\n").unwrap();
        super::git_stash_async(
            &dir,
            GitStashAction::Push {
                message: Some("save wip".into()),
            },
        )
        .await
        .unwrap();
        let stashes = load_git_stashes_async(&dir).await;
        assert_eq!(stashes.len(), 1);
        assert_eq!(stashes[0].index, "stash@{0}");
        assert!(stashes[0].message.contains("save wip"));

        super::git_stash_async(&dir, GitStashAction::Apply("stash@{0}".into()))
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("notes.txt")).unwrap(),
            "dirty for stash\n"
        );
        super::git_stash_async(&dir, GitStashAction::Drop("stash@{0}".into()))
            .await
            .unwrap();
        assert!(load_git_stashes_async(&dir).await.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_nul_separated_ignored_paths() {
        let raw = b"target/\0node_modules/\0logs/app 1.log\0";
        let paths = super::parse_git_nul_paths(raw);
        assert_eq!(paths, vec!["target", "node_modules", "logs/app 1.log"]);
    }

    #[test]
    fn parses_cyrillic_and_c_quoted_porcelain_paths() {
        let raw = concat!(
            " M папка/заметка.md\n",
            "?? \"\\320\\277\\321\\200\\320\\270\\320\\262\\320\\265\\321\\202.txt\"\n",
            "R  \"\\321\\201\\321\\202\\320\\260\\321\\200.rs\" -> \"\\320\\275\\320\\276\\320\\262.rs\"\n",
        );
        let changes = parse_git_porcelain_status(raw);
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].path, "папка/заметка.md");
        assert_eq!(changes[0].status, "M");
        assert_eq!(changes[1].path, "привет.txt");
        assert!(changes[1].untracked);
        assert_eq!(changes[2].path, "нов.rs");
        assert_eq!(changes[2].status, "R");
    }

    #[tokio::test]
    async fn resolves_cyrillic_paths_in_git_status() {
        let dir = std::env::temp_dir().join(format!(
            "agy-adwaita-git-cyrillic-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("папка")).unwrap();

        let status = std::process::Command::new("git")
            .arg("init")
            .arg("-b")
            .arg("main")
            .arg(&dir)
            .status()
            .unwrap();
        assert!(status.success());

        std::fs::write(dir.join("папка/заметка мир.txt"), "привет\n").unwrap();

        let info = resolve_git_info(&dir).await.expect("must detect repo");
        assert!(
            info.changes.iter().any(|c| c.path == "папка/заметка мир.txt"),
            "expected unescaped Cyrillic path in {:?}",
            info.changes
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
