//! Workspace-jailed ACP v1 `terminal/{create,output,wait_for_exit,kill,release}` manager.
use super::{
    error_code,
    schema::{
        CreateTerminalRequest, CreateTerminalResponse, JsonRpcError, TerminalExitStatus,
        TerminalIdRequest, TerminalOutputResponse,
    },
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::{Mutex, watch},
};

const DEFAULT_OUTPUT_BYTE_LIMIT: usize = 256 * 1024;
const MAX_OUTPUT_BYTE_LIMIT: usize = 2 * 1024 * 1024;
const MAX_ACTIVE_TERMINALS: usize = 16;

struct TerminalBuffer {
    bytes: Vec<u8>,
    truncated: bool,
    limit: usize,
}

impl TerminalBuffer {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            truncated: false,
            limit,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        if self.limit == 0 {
            if !chunk.is_empty() {
                self.truncated = true;
            }
            return;
        }
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > self.limit {
            let excess = self.bytes.len() - self.limit;
            self.bytes.drain(..excess);
            self.truncated = true;
            // Advance past any broken leading UTF-8 continuation bytes per ACP v1 spec.
            while !self.bytes.is_empty() && (self.bytes[0] & 0b1100_0000) == 0b1000_0000 {
                self.bytes.remove(0);
            }
        }
    }

    fn snapshot(&self) -> (String, bool) {
        (
            String::from_utf8_lossy(&self.bytes).into_owned(),
            self.truncated,
        )
    }
}

struct ManagedTerminal {
    session_id: String,
    child: Arc<Mutex<Option<Child>>>,
    buffer: Arc<Mutex<TerminalBuffer>>,
    exit_rx: watch::Receiver<Option<TerminalExitStatus>>,
    waiter: tokio::task::JoinHandle<()>,
}

impl ManagedTerminal {
    async fn kill(&self) {
        let mut guard = self.child.lock().await;
        if let Some(child) = guard.as_mut() {
            let _ = child.start_kill();
        }
    }
}

pub struct TerminalManager {
    enabled: bool,
    workspace: PathBuf,
    next_id: AtomicU64,
    terminals: HashMap<String, ManagedTerminal>,
}

impl TerminalManager {
    pub fn new(workspace: PathBuf, enabled: bool) -> Self {
        let workspace = std::fs::canonicalize(&workspace).unwrap_or(workspace);
        Self {
            enabled,
            workspace,
            next_id: AtomicU64::new(1),
            terminals: HashMap::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub async fn create(
        &mut self,
        req: CreateTerminalRequest,
    ) -> Result<CreateTerminalResponse, JsonRpcError> {
        if !self.enabled {
            return Err(rpc_err(error_code::METHOD_NOT_FOUND, "terminal capability is disabled"));
        }
        if self.terminals.len() >= MAX_ACTIVE_TERMINALS {
            return Err(rpc_err(error_code::INTERNAL_ERROR, "too many active terminals"));
        }
        if req.command.trim().is_empty() {
            return Err(rpc_err(error_code::INVALID_PARAMS, "empty terminal command"));
        }
        let cwd = self.resolve_cwd(req.cwd.as_deref())?;
        let limit = req
            .output_byte_limit
            .map(|n| (n as usize).min(MAX_OUTPUT_BYTE_LIMIT))
            .unwrap_or(DEFAULT_OUTPUT_BYTE_LIMIT);

        let mut cmd = Command::new(&req.command);
        cmd.args(&req.args)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env_clear();
        for key in ["PATH", "HOME", "USER", "TMPDIR", "LANG", "LC_ALL"] {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }
        for var in &req.env {
            cmd.env(&var.name, &var.value);
        }

        let mut child = cmd
            .spawn()
            .map_err(|_| rpc_err(error_code::INTERNAL_ERROR, "failed to spawn terminal process"))?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let buffer = Arc::new(Mutex::new(TerminalBuffer::new(limit)));
        if let Some(mut out) = stdout {
            let buf = buffer.clone();
            tokio::spawn(async move {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = out.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    buf.lock().await.push(&chunk[..n]);
                }
            });
        }
        if let Some(mut err) = stderr {
            let buf = buffer.clone();
            tokio::spawn(async move {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = err.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    buf.lock().await.push(&chunk[..n]);
                }
            });
        }

        let child_arc = Arc::new(Mutex::new(Some(child)));
        let (exit_tx, exit_rx) = watch::channel(None);
        let child_wait = child_arc.clone();
        let waiter = tokio::spawn(async move {
            loop {
                let status = {
                    let mut guard = child_wait.lock().await;
                    match guard.as_mut() {
                        Some(child) => match child.try_wait() {
                            Ok(Some(status)) => {
                                *guard = None;
                                Some(exit_status(status))
                            }
                            Ok(None) => None,
                            Err(_) => {
                                *guard = None;
                                Some(TerminalExitStatus {
                                    exit_code: Some(1),
                                    signal: None,
                                })
                            }
                        },
                        None => return,
                    }
                };
                if let Some(status) = status {
                    let _ = exit_tx.send(Some(status));
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        });

        let id = format!("term-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        self.terminals.insert(
            id.clone(),
            ManagedTerminal {
                session_id: req.session_id,
                child: child_arc,
                buffer,
                exit_rx,
                waiter,
            },
        );
        Ok(CreateTerminalResponse { terminal_id: id })
    }

    pub async fn output(
        &self,
        req: TerminalIdRequest,
    ) -> Result<TerminalOutputResponse, JsonRpcError> {
        let term = self.get(&req)?;
        let (output, truncated) = term.buffer.lock().await.snapshot();
        let exit_status = term.exit_rx.borrow().clone();
        Ok(TerminalOutputResponse {
            output,
            truncated,
            exit_status,
        })
    }

    pub async fn wait_for_exit(
        &self,
        req: TerminalIdRequest,
    ) -> Result<TerminalExitStatus, JsonRpcError> {
        let mut rx = self.get(&req)?.exit_rx.clone();
        loop {
            if let Some(status) = rx.borrow().clone() {
                return Ok(status);
            }
            if rx.changed().await.is_err() {
                return Ok(TerminalExitStatus {
                    exit_code: None,
                    signal: Some("UNKNOWN".to_owned()),
                });
            }
        }
    }

    pub async fn kill(&self, req: TerminalIdRequest) -> Result<(), JsonRpcError> {
        self.get(&req)?.kill().await;
        Ok(())
    }

    pub async fn release(&mut self, req: TerminalIdRequest) -> Result<(), JsonRpcError> {
        self.get(&req)?;
        if let Some(term) = self.terminals.remove(&req.terminal_id) {
            term.kill().await;
            term.waiter.abort();
        }
        Ok(())
    }

    pub fn kill_all_sync(&mut self) {
        for (_, term) in self.terminals.drain() {
            term.waiter.abort();
            if let Ok(mut guard) = term.child.try_lock() {
                if let Some(child) = guard.as_mut() {
                    let _ = child.start_kill();
                }
            }
        }
    }

    fn get(&self, req: &TerminalIdRequest) -> Result<&ManagedTerminal, JsonRpcError> {
        if !self.enabled {
            return Err(rpc_err(error_code::METHOD_NOT_FOUND, "terminal capability is disabled"));
        }
        self.terminals
            .get(&req.terminal_id)
            .filter(|t| t.session_id == req.session_id)
            .ok_or_else(|| rpc_err(error_code::RESOURCE_NOT_FOUND, "terminal not found"))
    }

    fn resolve_cwd(&self, cwd: Option<&str>) -> Result<PathBuf, JsonRpcError> {
        let Some(cwd) = cwd.filter(|s| !s.is_empty()) else {
            return Ok(self.workspace.clone());
        };
        let path = Path::new(cwd);
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.workspace.join(path)
        };
        let canon = std::fs::canonicalize(&candidate)
            .map_err(|_| rpc_err(error_code::INVALID_PARAMS, "invalid terminal cwd"))?;
        if !canon.starts_with(&self.workspace) {
            return Err(rpc_err(error_code::INVALID_PARAMS, "terminal cwd escapes workspace"));
        }
        Ok(canon)
    }
}

impl Drop for TerminalManager {
    fn drop(&mut self) {
        self.kill_all_sync();
    }
}

fn exit_status(status: std::process::ExitStatus) -> TerminalExitStatus {
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        status.signal().map(|sig| format!("SIG{sig}"))
    };
    #[cfg(not(unix))]
    let signal = None;
    TerminalExitStatus {
        exit_code: status.code().and_then(|c| u32::try_from(c).ok()),
        signal,
    }
}

fn rpc_err(code: i64, message: &str) -> JsonRpcError {
    JsonRpcError {
        code,
        message: message.to_owned(),
        data: None,
    }
}
