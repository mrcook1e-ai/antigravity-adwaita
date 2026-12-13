use std::path::Path;
use std::time::Duration;

use crate::i18n;

pub(super) async fn run_local_shell_async(cwd: &Path, command: &str) -> (String, bool) {
    let res = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .current_dir(cwd)
            .output(),
    )
    .await;

    match res {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let mut combined = String::new();
            if !stdout.trim().is_empty() {
                combined.push_str(stdout.trim_end());
            }
            if !stderr.trim().is_empty() {
                if !combined.is_empty() {
                    combined.push('\n');
                }
                combined.push_str(stderr.trim_end());
            }
            if combined.is_empty() {
                combined = if out.status.success() {
                    i18n::t("common.shell.no_output").to_string()
                } else if let Some(code) = out.status.code() {
                    i18n::tf("common.shell.exit_code", &[("code", &code.to_string())])
                } else {
                    i18n::t("common.shell.terminated").to_string()
                };
            }
            (combined, !out.status.success())
        }
        Ok(Err(err)) => (
            i18n::tf("common.shell.spawn_failed", &[("err", &err.to_string())]),
            true,
        ),
        Err(_) => (i18n::t("common.shell.timeout").to_string(), true),
    }
}
