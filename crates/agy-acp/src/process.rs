use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, oneshot, watch};
use tracing::{debug, warn};

use crate::error::Result;
use crate::proxy::{PROXY_ENV_KEYS, ProxyConfig, ProxyMode, ResolvedProxy};

const DEFAULT_STDERR_RING_CAPACITY: usize = 500;

/// Generic launch specification for any ACP-compatible stdio agent (`agy acp`, `opencode acp`, etc.).
#[derive(Debug, Clone)]
pub struct AgentCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
}

impl AgentCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            env_remove: Vec::new(),
        }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, val: impl Into<String>) -> Self {
        self.env.push((key.into(), val.into()));
        self
    }

    pub fn env_remove(mut self, key: impl Into<String>) -> Self {
        self.env_remove.push(key.into());
        self
    }

    /// Resolves and injects native proxy environment variables (like `agy-proxied`).
    pub fn apply_proxy(&mut self, config: &ProxyConfig) -> Result<Option<ResolvedProxy>> {
        self.apply_proxy_with_env(config, |k| std::env::var(k).ok())
    }

    /// Same as [`apply_proxy`](Self::apply_proxy), with injectable env lookup for unit tests.
    pub fn apply_proxy_with_env<F>(
        &mut self,
        config: &ProxyConfig,
        env_lookup: F,
    ) -> Result<Option<ResolvedProxy>>
    where
        F: Fn(&str) -> Option<String>,
    {
        match config.mode {
            ProxyMode::System => Ok(None),
            ProxyMode::Direct => {
                for key in PROXY_ENV_KEYS {
                    self.env_remove.push(key.to_string());
                }
                Ok(None)
            }
            ProxyMode::AgyPool { .. } | ProxyMode::Manual { .. } => {
                let resolved = config.resolve_with_env(env_lookup)?;
                if let Some(proxy) = &resolved {
                    debug!(
                        proxy = %proxy.redacted_url(),
                        no_proxy = %proxy.no_proxy,
                        source = ?proxy.source,
                        "Applying native proxy environment to ACP process"
                    );
                    self.env
                        .extend(proxy.env_pairs(config.disable_auto_update));
                }
                Ok(resolved)
            }
        }
    }
}

/// Typed launch builder specifically for `agy acp --stdio`.
#[derive(Debug, Clone)]
pub struct AgyLaunchOptions {
    pub binary: PathBuf,
    pub sandbox: bool,
    pub dangerously_skip_permissions: bool,
    pub process_per_session: bool,
    pub disable_telemetry: bool,
    pub include_default_customizations: bool,
    pub agent: Option<String>,
    pub add_dirs: Vec<PathBuf>,
    pub log_file: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub proxy: ProxyConfig,
    pub extra_args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Default for AgyLaunchOptions {
    fn default() -> Self {
        Self {
            binary: PathBuf::from("agy"),
            sandbox: true,
            dangerously_skip_permissions: false,
            process_per_session: false,
            disable_telemetry: false,
            include_default_customizations: true,
            agent: None,
            add_dirs: Vec::new(),
            log_file: None,
            cwd: None,
            proxy: ProxyConfig::default(),
            extra_args: Vec::new(),
            env: Vec::new(),
        }
    }
}

impl AgyLaunchOptions {
    /// Creates launch options preconfigured with native `agy-proxied`-compatible proxy resolution.
    pub fn with_agy_proxy() -> Self {
        Self {
            proxy: ProxyConfig::agy_pool(),
            ..Default::default()
        }
    }

    /// Builds the base [`AgentCommand`] without resolving fallible proxy sources.
    pub fn to_command(&self) -> AgentCommand {
        let mut args = vec!["acp".to_string(), "--stdio".to_string()];
        if self.process_per_session {
            args.push("--process-per-session".to_string());
        }
        if self.sandbox {
            args.push("--sandbox".to_string());
        }
        if self.dangerously_skip_permissions {
            args.push("--dangerously-skip-permissions".to_string());
        }
        if self.disable_telemetry {
            args.push("--disable-telemetry".to_string());
        }
        if !self.include_default_customizations {
            args.push("--include-default-customizations=false".to_string());
        }
        if let Some(agent) = self.agent.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--agent".to_string());
            args.push(agent.to_string());
        }
        for dir in &self.add_dirs {
            args.push("--add-dir".to_string());
            args.push(dir.to_string_lossy().into_owned());
        }
        if let Some(log) = &self.log_file {
            args.push("--log-file".to_string());
            args.push(log.to_string_lossy().into_owned());
        }
        args.extend(self.extra_args.iter().cloned());

        AgentCommand {
            program: self.binary.clone(),
            args,
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            env_remove: Vec::new(),
        }
    }

    /// Builds the [`AgentCommand`] and natively applies [`self.proxy`](Self::proxy).
    /// Returns both the ready-to-spawn command and the resolved proxy metadata (if active).
    pub fn build_command(&self) -> Result<(AgentCommand, Option<ResolvedProxy>)> {
        let mut cmd = self.to_command();
        let resolved = cmd.apply_proxy(&self.proxy)?;
        Ok((cmd, resolved))
    }
}

/// Thread-safe bounded ring buffer holding recent `stderr` lines from the agent process.
#[derive(Debug, Clone)]
pub struct StderrRingBuffer {
    inner: Arc<StdMutex<VecDeque<String>>>,
    capacity: usize,
}

impl StderrRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Arc::new(StdMutex::new(VecDeque::with_capacity(capacity))),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&self, line: String) {
        if let Ok(mut guard) = self.inner.lock() {
            if guard.len() >= self.capacity {
                guard.pop_front();
            }
            guard.push_back(line);
        }
    }

    pub fn lines(&self) -> Vec<String> {
        self.inner
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn joined(&self) -> String {
        self.lines().join("\n")
    }
}

/// Process exit summary reported by [`ProcessSupervisor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitStatusInfo {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

/// Handle returned when spawning an ACP subprocess; yields stdio streams plus a supervisor handle.
pub struct SpawnedAgentProcess {
    pub stdout: BufReader<ChildStdout>,
    pub stdin: ChildStdin,
    pub supervisor: ProcessSupervisor,
}

/// Supervises a spawned ACP agent child process: drains `stderr`, monitors exits,
/// and enforces graceful shutdown (`stdin EOF -> SIGTERM -> SIGKILL`).
#[derive(Clone, Debug)]
pub struct ProcessSupervisor {
    pid: Option<u32>,
    stderr: StderrRingBuffer,
    exit_rx: watch::Receiver<Option<ExitStatusInfo>>,
    shutdown_tx: Arc<Mutex<Option<oneshot::Sender<Duration>>>>,
}

impl ProcessSupervisor {
    /// Spawns the configured command with piped stdio and Linux `PR_SET_PDEATHSIG`.
    pub fn spawn(spec: &AgentCommand) -> Result<SpawnedAgentProcess> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        for key in &spec.env_remove {
            cmd.env_remove(key);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        #[cfg(target_os = "linux")]
        {
            let parent_pid = unsafe { libc::getpid() };
            // SAFETY: only async-signal-safe syscalls (`prctl`, `getppid`, `raise`) are called
            // between `fork` and `exec`.
            unsafe {
                cmd.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent_pid {
                        libc::raise(libc::SIGTERM);
                    }
                    Ok(())
                });
            }
        }

        let mut child = cmd.spawn()?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("child stdin was not piped"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("child stdout was not piped"))?;
        let stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| std::io::Error::other("child stderr was not piped"))?;

        let stderr = StderrRingBuffer::new(DEFAULT_STDERR_RING_CAPACITY);
        let stderr_clone = stderr.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr_pipe);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) => break,
                    Ok(_) => {
                        let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
                        debug!(target: "agy_acp::stderr", "{trimmed}");
                        stderr_clone.push(trimmed);
                    }
                    Err(err) => {
                        debug!(error = %err, "ACP stderr reader stopped");
                        break;
                    }
                }
            }
        });

        let (exit_tx, exit_rx) = watch::channel::<Option<ExitStatusInfo>>(None);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<Duration>();

        tokio::spawn(monitor_child_process(child, pid, shutdown_rx, exit_tx));

        let supervisor = Self {
            pid,
            stderr,
            exit_rx,
            shutdown_tx: Arc::new(Mutex::new(Some(shutdown_tx))),
        };

        Ok(SpawnedAgentProcess {
            stdout: BufReader::with_capacity(64 * 1024, stdout),
            stdin,
            supervisor,
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn stderr(&self) -> &StderrRingBuffer {
        &self.stderr
    }

    pub fn exit_status(&self) -> Option<ExitStatusInfo> {
        self.exit_rx.borrow().clone()
    }

    pub fn subscribe_exit(&self) -> watch::Receiver<Option<ExitStatusInfo>> {
        self.exit_rx.clone()
    }

    /// Requests graceful termination of the child process and waits until it exits.
    ///
    /// Call [`JsonRpcTransport::shutdown`](crate::rpc::JsonRpcTransport::shutdown) first so
    /// the child sees EOF on stdin before the grace period elapses.
    pub async fn shutdown(&self, grace_period: Duration) -> Option<ExitStatusInfo> {
        if let Some(tx) = self.shutdown_tx.lock().await.take() {
            let _ = tx.send(grace_period);
        }
        let mut rx = self.exit_rx.clone();
        if let Some(status) = rx.borrow().clone() {
            return Some(status);
        }
        let _ = rx.changed().await;
        rx.borrow().clone()
    }
}

async fn monitor_child_process(
    mut child: Child,
    pid: Option<u32>,
    mut shutdown_rx: oneshot::Receiver<Duration>,
    exit_tx: watch::Sender<Option<ExitStatusInfo>>,
) {
    let status = tokio::select! {
        res = child.wait() => res.ok(),
        grace = &mut shutdown_rx => {
            let grace = grace.unwrap_or(Duration::from_secs(2));
            graceful_stop(&mut child, pid, grace).await
        }
    };

    let info = status.map(|st| {
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&st);
        #[cfg(not(unix))]
        let signal = None;
        ExitStatusInfo {
            code: st.code(),
            signal,
        }
    });

    debug!(pid = ?pid, status = ?info, "ACP child process exited");
    let _ = exit_tx.send(info);
}

async fn graceful_stop(
    child: &mut Child,
    pid: Option<u32>,
    grace_period: Duration,
) -> Option<std::process::ExitStatus> {
    // Phase 1: wait for clean exit after stdin EOF
    if let Ok(res) = tokio::time::timeout(grace_period, child.wait()).await {
        return res.ok();
    }

    // Phase 2: send SIGTERM on Unix and wait up to 1s
    #[cfg(unix)]
    if let Some(raw_pid) = pid {
        debug!(pid = raw_pid, "Sending SIGTERM to ACP child process");
        // SAFETY: sending SIGTERM to the known direct child PID before wait() completes.
        unsafe {
            libc::kill(raw_pid as libc::pid_t, libc::SIGTERM);
        }
        if let Ok(res) = tokio::time::timeout(Duration::from_secs(1), child.wait()).await {
            return res.ok();
        }
    }

    // Phase 3: force SIGKILL
    warn!(pid = ?pid, "ACP child process did not exit cleanly; sending SIGKILL");
    let _ = child.kill().await;
    child.wait().await.ok()
}
