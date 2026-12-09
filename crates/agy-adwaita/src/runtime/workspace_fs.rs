use std::path::Path;

use super::git::run_git;

pub(super) async fn scan_workspace_files_async(cwd: &Path) -> Vec<String> {
    if let Some(out) = run_git(
        cwd,
        &["ls-files", "--cached", "--others", "--exclude-standard"],
        3,
    )
    .await
    .filter(|o| o.status.success())
    {
        let files: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(2500)
            .map(str::to_string)
            .collect();
        if !files.is_empty() {
            return files;
        }
    }

    // Fallback recursive directory scan for non-Git folders
    let root = cwd.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut results = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if results.len() >= 1500 {
                break;
            }
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if matches!(
                    name_str.as_ref(),
                    ".git" | "target" | "node_modules" | ".venv" | "__pycache__" | ".next" | "dist"
                ) {
                    continue;
                }
                if p.is_dir() {
                    stack.push(p);
                } else if p.is_file()
                    && let Ok(rel) = p.strip_prefix(&root)
                {
                    results.push(rel.to_string_lossy().into_owned());
                }
            }
        }
        results.sort();
        results
    })
    .await
    .unwrap_or_default()
}
