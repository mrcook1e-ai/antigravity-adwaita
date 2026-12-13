use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use crate::fuzzy::rank_matches;
use crate::i18n;
use crate::state::{GitFileChange, GitRepoInfo, folder_display_name, normalize_dir_path};

const MAX_ENTRIES_PER_DIR: usize = 2000;

/// Git decoration badge displayed on files and aggregated onto parent directories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileGitBadge {
    Untracked,
    Added,
    Modified,
    Deleted,
    Conflict,
}

impl FileGitBadge {
    pub fn from_git_change(ch: &GitFileChange) -> Self {
        let s = ch.status.as_str();
        if s.contains('U') || s == "AA" || s == "DD" {
            Self::Conflict
        } else if ch.untracked {
            Self::Untracked
        } else if s.contains('D') {
            Self::Deleted
        } else if s.contains('A') {
            Self::Added
        } else {
            Self::Modified
        }
    }

    pub fn priority(self) -> u8 {
        match self {
            Self::Untracked => 1,
            Self::Added => 2,
            Self::Modified => 3,
            Self::Deleted => 4,
            Self::Conflict => 5,
        }
    }

    pub fn merge(self, other: Self) -> Self {
        if other.priority() > self.priority() {
            other
        } else {
            self
        }
    }

    pub fn letter(self) -> &'static str {
        match self {
            Self::Untracked => "U",
            Self::Added => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Conflict => "!",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::Untracked | Self::Added => "diff-stat-add",
            Self::Modified => "git-status-mod",
            Self::Deleted => "diff-stat-del",
            Self::Conflict => "tool-status-fail",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Self::Untracked => i18n::t("preview.tree.git_untracked"),
            Self::Added => i18n::t("preview.tree.git_added"),
            Self::Modified => i18n::t("preview.tree.git_modified"),
            Self::Deleted => i18n::t("preview.tree.git_deleted"),
            Self::Conflict => i18n::t("preview.tree.git_conflict"),
        }
    }
}

/// Fast lookup index for Git status badges (files + parent folders) and `.gitignore` paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatusIndex {
    pub repo_root: Option<PathBuf>,
    file_badges: HashMap<PathBuf, FileGitBadge>,
    dir_badges: HashMap<PathBuf, FileGitBadge>,
    ignored_paths: HashSet<PathBuf>,
}

impl GitStatusIndex {
    pub fn from_git_info(info: Option<&GitRepoInfo>) -> Self {
        let Some(repo) = info else {
            return Self::default();
        };

        let root = normalize_dir_path(&repo.repo_root);
        let mut file_badges: HashMap<PathBuf, FileGitBadge> =
            HashMap::with_capacity(repo.changes.len());
        let mut dir_badges: HashMap<PathBuf, FileGitBadge> = HashMap::new();

        for ch in &repo.changes {
            let full = root.join(&ch.path);
            let badge = FileGitBadge::from_git_change(ch);
            file_badges
                .entry(full.clone())
                .and_modify(|cur| *cur = cur.merge(badge))
                .or_insert(badge);

            let mut ancestor = full.parent();
            while let Some(dir) = ancestor {
                if !dir.starts_with(&root) {
                    break;
                }
                dir_badges
                    .entry(dir.to_path_buf())
                    .and_modify(|cur| *cur = cur.merge(badge))
                    .or_insert(badge);
                if dir == root {
                    break;
                }
                ancestor = dir.parent();
            }
        }

        let mut ignored_paths = HashSet::with_capacity(repo.ignored_paths.len());
        for rel in &repo.ignored_paths {
            let trimmed = rel.trim_end_matches('/');
            if !trimmed.is_empty() {
                ignored_paths.insert(root.join(trimmed));
            }
        }

        Self {
            repo_root: Some(root),
            file_badges,
            dir_badges,
            ignored_paths,
        }
    }

    pub fn badge_for(&self, path: &Path, is_dir: bool) -> Option<FileGitBadge> {
        if is_dir {
            self.dir_badges.get(path).copied()
        } else {
            self.file_badges.get(path).copied()
        }
    }

    pub fn is_ignored(&self, path: &Path) -> bool {
        if self.ignored_paths.is_empty() {
            return false;
        }
        let Some(root) = &self.repo_root else {
            return false;
        };
        if !path.starts_with(root) {
            return false;
        }
        let mut cur: Option<&Path> = Some(path);
        while let Some(p) = cur {
            if self.ignored_paths.contains(p) {
                return true;
            }
            if p == root {
                break;
            }
            cur = p.parent();
        }
        false
    }

    pub fn ignored_set_matches(&self, other: &Self) -> bool {
        self.repo_root == other.repo_root && self.ignored_paths == other.ignored_paths
    }
}

/// Workspace root folder displayed at the top level of the File Explorer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRoot {
    pub path: PathBuf,
    pub label: String,
    pub is_additional: bool,
}

/// Pure filesystem metadata for a single directory child entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntryMeta {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_ignored: bool,
    pub git_badge: Option<FileGitBadge>,
}

/// Fuzzy-matched file item for the quick filter view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilteredFileMatch {
    pub path: PathBuf,
    pub name: String,
    pub subtitle: String,
    pub git_badge: Option<FileGitBadge>,
}

/// Resolves primary workspace `cwd` plus any valid deduplicated `additional_dirs`.
pub fn resolve_workspace_roots(cwd: &Path, additional_dirs: &[String]) -> Vec<WorkspaceRoot> {
    let primary = normalize_dir_path(cwd);
    let mut roots = vec![WorkspaceRoot {
        label: folder_display_name(&primary),
        path: primary.clone(),
        is_additional: false,
    }];
    let mut seen = HashSet::new();
    seen.insert(primary.clone());

    for raw in additional_dirs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let expanded = expand_user_dir(trimmed, &primary);
        let norm = normalize_dir_path(&expanded);
        if norm.is_dir() && seen.insert(norm.clone()) {
            roots.push(WorkspaceRoot {
                label: folder_display_name(&norm),
                path: norm,
                is_additional: true,
            });
        }
    }
    roots
}

fn expand_user_dir(raw: &str, base_cwd: &Path) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    if raw == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home);
    }
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        p
    } else {
        base_cwd.join(p)
    }
}

/// Lazily reads immediate children of `dir`, respecting `.gitignore` and `show_hidden`,
/// sorted directories-first and case-insensitively by name.
pub fn read_directory_entries(
    dir: &Path,
    git_index: &GitStatusIndex,
    show_hidden: bool,
) -> Vec<FileEntryMeta> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for item in rd.flatten() {
        if entries.len() >= MAX_ENTRIES_PER_DIR {
            break;
        }
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }

        let is_dir = match item.file_type() {
            Ok(ft) if ft.is_dir() => true,
            Ok(ft) if ft.is_symlink() => path.is_dir(),
            Ok(_) => false,
            Err(_) => path.is_dir(),
        };

        let is_hidden = name.starts_with('.');
        let is_git_meta = is_dir && name == ".git";
        let is_ignored = is_git_meta || git_index.is_ignored(&path);

        if !show_hidden && (is_hidden || is_ignored) {
            continue;
        }

        let git_badge = git_index.badge_for(&path, is_dir);
        entries.push(FileEntryMeta {
            path,
            name,
            is_dir,
            is_hidden,
            is_ignored,
            git_badge,
        });
    }

    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => a
            .name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name)),
    });
    entries
}

/// Filters workspace files using fuzzy matching for the quick filter bar.
pub fn filter_workspace_files(
    query: &str,
    cwd: &Path,
    workspace_files: &[String],
    additional_roots: &[WorkspaceRoot],
    git_index: &GitStatusIndex,
    show_hidden: bool,
    limit: usize,
) -> Vec<FilteredFileMatch> {
    let q = query.trim();
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }

    let mut candidates: Vec<(String, PathBuf, Option<String>)> = Vec::new();
    if !workspace_files.is_empty() {
        for rel in workspace_files {
            if !show_hidden && is_relative_path_hidden(rel) {
                continue;
            }
            let full = cwd.join(rel);
            candidates.push((rel.clone(), full, None));
        }
    } else {
        collect_shallow_files(cwd, cwd, git_index, show_hidden, 0, 1200, &mut |rel, full| {
            candidates.push((rel, full, None));
        });
    }

    for root in additional_roots.iter().filter(|r| r.is_additional) {
        let prefix = root.label.clone();
        collect_shallow_files(
            &root.path,
            &root.path,
            git_index,
            show_hidden,
            0,
            400,
            &mut |rel, full| {
                candidates.push((format!("{prefix}/{rel}"), full, Some(prefix.clone())));
            },
        );
    }

    rank_matches(q, &candidates, |(key, _, _)| key.as_str(), limit)
        .into_iter()
        .map(|(key, path, extra_prefix)| {
            let name = folder_display_name(path);
            let parent_rel = Path::new(key)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let subtitle = match (parent_rel, extra_prefix) {
                (Some(parent), _) => parent,
                (None, Some(prefix)) => prefix.clone(),
                (None, None) => String::new(),
            };
            let git_badge = git_index.badge_for(path, false);
            FilteredFileMatch {
                path: path.clone(),
                name,
                subtitle,
                git_badge,
            }
        })
        .collect()
}

fn is_relative_path_hidden(rel: &str) -> bool {
    Path::new(rel)
        .components()
        .any(|c| matches!(c, Component::Normal(os) if os.to_string_lossy().starts_with('.')))
}

fn collect_shallow_files<F>(
    root: &Path,
    dir: &Path,
    git_index: &GitStatusIndex,
    show_hidden: bool,
    depth: usize,
    budget: usize,
    out: &mut F,
) where
    F: FnMut(String, PathBuf),
{
    let mut count = 0usize;
    let mut stack = vec![(dir.to_path_buf(), depth)];
    while let Some((cur, d)) = stack.pop() {
        if count >= budget || d > 5 {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&cur) else {
            continue;
        };
        for item in rd.flatten() {
            if count >= budget {
                break;
            }
            let p = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            if name.is_empty() || name == ".git" {
                continue;
            }
            let is_dir = item.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
            let is_hidden = name.starts_with('.');
            let is_ignored = git_index.is_ignored(&p)
                || matches!(name.as_str(), "target" | "node_modules" | ".venv" | "__pycache__");
            if !show_hidden && (is_hidden || is_ignored) {
                continue;
            }
            if is_dir {
                stack.push((p, d + 1));
            } else if let Ok(rel) = p.strip_prefix(root) {
                out(rel.to_string_lossy().into_owned(), p);
                count += 1;
            }
        }
    }
}

/// Validates a new file/folder name (allows nested relative subpaths like `src/utils/mod.rs`).
pub fn validate_and_resolve_new_entry(parent_dir: &Path, raw_name: &str) -> Result<PathBuf, String> {
    let raw = raw_name.trim();
    if raw.is_empty() {
        return Err(i18n::t("preview.tree.err_enter_name").into());
    }
    if raw.starts_with('/') {
        return Err(i18n::t("preview.tree.err_no_leading_slash").into());
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(i18n::t("preview.tree.err_enter_name").into());
    }
    if trimmed.contains('\0') || trimmed.contains('\\') {
        return Err(i18n::t("preview.tree.err_invalid_chars").into());
    }
    let rel = Path::new(trimmed);
    if rel.is_absolute() {
        return Err(i18n::t("preview.tree.err_no_leading_slash").into());
    }
    let mut has_component = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s == "." || s == ".." {
                    return Err(i18n::t("preview.tree.err_invalid_segment").into());
                }
                has_component = true;
            }
            _ => return Err(i18n::t("preview.tree.err_dot_segments").into()),
        }
    }
    if !has_component {
        return Err(i18n::t("preview.tree.err_valid_name").into());
    }

    let target = parent_dir.join(rel);
    if target.exists() {
        return Err(i18n::tf("preview.tree.err_already_exists", &[("name", trimmed)]));
    }
    Ok(target)
}

/// Validates a single-segment rename within the same parent directory.
pub fn validate_and_resolve_rename(old_path: &Path, raw_new_name: &str) -> Result<PathBuf, String> {
    let trimmed = raw_new_name.trim();
    if trimmed.is_empty() {
        return Err(i18n::t("preview.tree.err_empty_name").into());
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err(i18n::t("preview.tree.err_no_separators").into());
    }
    if trimmed == "." || trimmed == ".." {
        return Err(i18n::t("preview.tree.err_invalid_name").into());
    }
    let Some(parent) = old_path.parent() else {
        return Err(i18n::t("preview.tree.err_rename_root").into());
    };
    let target = parent.join(trimmed);
    if target == old_path {
        return Err(i18n::t("preview.tree.err_unchanged").into());
    }
    if target.exists() {
        return Err(i18n::tf("preview.tree.err_already_exists", &[("name", trimmed)]));
    }
    Ok(target)
}

/// Formats a clean relative display path against the primary workspace or additional roots.
pub fn relative_display_path(path: &Path, cwd: &Path, additional_roots: &[WorkspaceRoot]) -> String {
    if let Ok(rel) = path.strip_prefix(cwd) {
        let s = rel.to_string_lossy();
        if !s.is_empty() {
            return s.into_owned();
        }
        return folder_display_name(cwd);
    }
    for root in additional_roots.iter().filter(|r| r.is_additional) {
        if let Ok(rel) = path.strip_prefix(&root.path) {
            let s = rel.to_string_lossy();
            if s.is_empty() {
                return root.label.clone();
            }
            return format!("{}/{}", root.label, s);
        }
    }
    path.display().to_string()
}

/// Chooses a verified Adwaita symbolic icon for a file or directory entry.
pub fn icon_name_for_path(
    path: &Path,
    is_dir: bool,
    is_expanded: bool,
    is_additional_root: bool,
) -> &'static str {
    if is_dir {
        if is_additional_root {
            return "agy-folder-symlink-symbolic";
        }
        return if is_expanded {
            "agy-folder-open-symbolic"
        } else {
            "agy-folder-symbolic"
        };
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "ico" => "agy-photo-symbolic",
        "mp3" | "wav" | "ogg" | "flac" | "m4a" | "opus" => "agy-music-symbolic",
        "mp4" | "mkv" | "webm" | "mov" | "avi" => "agy-video-symbolic",
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" | "rpm" | "deb" => {
            "agy-package-symbolic"
        }
        "ttf" | "otf" | "woff" | "woff2" => "agy-typography-symbolic",
        "pdf" => "agy-file-pdf-symbolic",
        "csv" | "tsv" => "agy-table-symbolic",
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "c" | "h" | "cpp"
        | "cc" | "hpp" | "java" | "kt" | "swift" | "rb" | "php" | "sh" | "bash" | "zsh"
        | "fish" | "lua" | "zig" | "toml" | "yaml" | "yml" | "json" | "jsonc" | "xml" | "html"
        | "htm" | "css" | "scss" | "sql" | "nix" | "dockerfile" => "agy-file-code-symbolic",
        "md" | "markdown" | "txt" | "rst" | "adoc" | "doc" | "docx" => {
            "agy-file-description-symbolic"
        }
        _ => "agy-file-text-symbolic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("agy-file-tree-{tag}-{}-{nanos}", std::process::id()))
    }

    fn make_change(path: &str, status: &str, untracked: bool) -> GitFileChange {
        GitFileChange {
            path: path.to_string(),
            status: status.to_string(),
            staged: false,
            untracked,
        }
    }

    fn make_repo(root: &Path, changes: Vec<GitFileChange>, ignored: Vec<&str>) -> GitRepoInfo {
        GitRepoInfo {
            repo_root: root.to_path_buf(),
            current_branch: "main".into(),
            is_unborn: false,
            is_detached: false,
            branches: vec!["main".into()],
            worktrees: Vec::new(),
            changes,
            ignored_paths: ignored.into_iter().map(str::to_string).collect(),
            ahead: 0,
            behind: 0,
        }
    }

    #[test]
    fn propagates_git_badges_to_parent_directories_by_priority() {
        let root = PathBuf::from("/tmp/demo-repo");
        let repo = make_repo(
            &root,
            vec![
                make_change("src/ui/new.rs", "??", true),
                make_change("src/ui/panel.rs", "M", false),
                make_change("src/old.rs", "D", false),
                make_change("README.md", "A", false),
            ],
            vec!["target/", "logs/debug.log"],
        );
        let idx = GitStatusIndex::from_git_info(Some(&repo));

        assert_eq!(
            idx.badge_for(&root.join("src/ui/new.rs"), false),
            Some(FileGitBadge::Untracked)
        );
        assert_eq!(
            idx.badge_for(&root.join("src/ui/panel.rs"), false),
            Some(FileGitBadge::Modified)
        );
        // `src/ui` merges Untracked + Modified -> Modified
        assert_eq!(
            idx.badge_for(&root.join("src/ui"), true),
            Some(FileGitBadge::Modified)
        );
        // `src` merges Modified + Deleted -> Deleted (higher priority)
        assert_eq!(
            idx.badge_for(&root.join("src"), true),
            Some(FileGitBadge::Deleted)
        );
        assert_eq!(
            idx.badge_for(&root.join("README.md"), false),
            Some(FileGitBadge::Added)
        );
        assert_eq!(idx.badge_for(&root.join("Cargo.toml"), false), None);

        // Ignored paths match both exact dir/file and nested descendants
        assert!(idx.is_ignored(&root.join("target")));
        assert!(idx.is_ignored(&root.join("target/debug/app")));
        assert!(idx.is_ignored(&root.join("logs/debug.log")));
        assert!(!idx.is_ignored(&root.join("src/ui/panel.rs")));
    }

    #[test]
    fn reads_directory_respecting_gitignore_hidden_and_dir_first_sorting() {
        let dir = unique_temp_dir("read");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden_dir")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("README.md"), "hi").unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]").unwrap();
        std::fs::write(dir.join(".env"), "SECRET=1").unwrap();
        std::fs::write(dir.join("build.log"), "log").unwrap();

        let repo = make_repo(
            &dir,
            vec![make_change("README.md", "M", false)],
            vec!["target/", "build.log"],
        );
        let idx = GitStatusIndex::from_git_info(Some(&repo));

        // Default: hidden dotfiles, `.git`, and `.gitignore` entries excluded
        let visible = read_directory_entries(&dir, &idx, false);
        let names: Vec<&str> = visible.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["assets", "src", "Cargo.toml", "README.md"]);
        assert!(visible[0].is_dir && visible[1].is_dir);
        assert!(!visible[2].is_dir && !visible[3].is_dir);
        assert_eq!(visible[3].git_badge, Some(FileGitBadge::Modified));

        // Show hidden: includes dotfiles + gitignored (marked ignored/hidden)
        let all = read_directory_entries(&dir, &idx, true);
        let all_names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
        assert!(all_names.contains(&".env"));
        assert!(all_names.contains(&".hidden_dir"));
        assert!(all_names.contains(&"target"));
        assert!(all_names.contains(&"build.log"));
        assert!(all.iter().find(|e| e.name == "target").unwrap().is_ignored);
        assert!(all.iter().find(|e| e.name == ".env").unwrap().is_hidden);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validates_new_entry_and_rename_paths_safely() {
        let dir = unique_temp_dir("validate");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("existing.rs"), "").unwrap();

        assert!(validate_and_resolve_new_entry(&dir, "").is_err());
        assert!(validate_and_resolve_new_entry(&dir, "../escape.rs").is_err());
        assert!(validate_and_resolve_new_entry(&dir, "/abs/path.rs").is_err());
        assert!(validate_and_resolve_new_entry(&dir, "existing.rs").is_err());
        assert_eq!(
            validate_and_resolve_new_entry(&dir, "sub/new_mod.rs").unwrap(),
            dir.join("sub/new_mod.rs")
        );

        let existing = dir.join("existing.rs");
        assert!(validate_and_resolve_rename(&existing, "").is_err());
        assert!(validate_and_resolve_rename(&existing, "sub/name.rs").is_err());
        assert!(validate_and_resolve_rename(&existing, "..").is_err());
        assert!(validate_and_resolve_rename(&existing, "existing.rs").is_err());
        assert_eq!(
            validate_and_resolve_rename(&existing, "renamed.rs").unwrap(),
            dir.join("renamed.rs")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_workspace_roots_and_filters_files() {
        let main_dir = unique_temp_dir("main");
        let extra_dir = unique_temp_dir("extra");
        std::fs::create_dir_all(&main_dir).unwrap();
        std::fs::create_dir_all(&extra_dir).unwrap();
        std::fs::write(extra_dir.join("shared_types.rs"), "pub struct S;").unwrap();

        let roots = resolve_workspace_roots(
            &main_dir,
            &[
                extra_dir.to_string_lossy().into_owned(),
                main_dir.to_string_lossy().into_owned(), // duplicate of cwd -> skipped
                "/nonexistent-agy-dir-xyz".into(),       // missing -> skipped
            ],
        );
        assert_eq!(roots.len(), 2);
        assert!(!roots[0].is_additional);
        assert!(roots[1].is_additional);

        let idx = GitStatusIndex::default();
        let files = vec![
            "crates/agy-adwaita/src/ui/preview_pane/mod.rs".to_string(),
            "Cargo.toml".to_string(),
            ".env.local".to_string(),
        ];

        // Hidden file excluded when show_hidden=false
        let hidden_res = filter_workspace_files("env", &main_dir, &files, &roots, &idx, false, 20);
        assert!(hidden_res.is_empty());

        // Fuzzy matches both primary workspace files and additional directory files
        let hits = filter_workspace_files("prevmod", &main_dir, &files, &roots, &idx, false, 20);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "mod.rs");
        assert_eq!(hits[0].subtitle, "crates/agy-adwaita/src/ui/preview_pane");

        let extra_hits =
            filter_workspace_files("shared_types", &main_dir, &files, &roots, &idx, false, 20);
        assert_eq!(extra_hits.len(), 1);
        assert_eq!(extra_hits[0].name, "shared_types.rs");

        let _ = std::fs::remove_dir_all(&main_dir);
        let _ = std::fs::remove_dir_all(&extra_dir);
    }
}
