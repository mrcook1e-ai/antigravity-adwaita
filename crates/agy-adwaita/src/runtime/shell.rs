use std::path::Path;
use std::time::Duration;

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
                    "(выполнено без вывода)".to_string()
                } else {
                    format!("Команда завершилась с кодом {:?}", out.status.code())
                };
            }
            (combined, !out.status.success())
        }
        Ok(Err(err)) => (format!("Не удалось запустить команду: {err}"), true),
        Err(_) => ("Таймаут выполнения команды (30 сек)".to_string(), true),
    }
}
