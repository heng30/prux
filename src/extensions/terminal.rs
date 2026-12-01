//! `terminal` 扩展：持久 PTY 终端，让模型驱动需要多步交互的进程。
//!
//! 内置 `bash` 工具是「一次性执行 + 超时杀进程」，`processes` 扩展是「后台跑完读日志」，
//! 两者都喂不了 stdin。REPL（`python -i` / `node`）、调试器（`gdb` / `pdb`）、
//! 需要多次确认的安装脚本则必须来回写 stdin、分次读 stdout。
//!
//! 工具 `terminal` 用 `action` 分五个动作：
//! - `start`：开一个 PTY 子进程，返回 `term-N`；
//! - `send`：往该终端 stdin 写一段字节（要提交一行记得带换行）；
//! - `read`：等 `waitMs` 毫秒后**取走**自上次 read 以来的新增输出（取走即清空）；
//! - `close`：杀子进程并释放资源；
//! - `list`：列出本会话的活跃终端。
//!
//! 设计要点：
//! - **进程级 registry**：所有会话共享一个 [`TerminalRegistry`]，按 `term-N` 索引，
//!   但 `list` 只列当前会话的终端；会话切换与扩展被禁用时全部清理（否则工具面消失后
//!   用户再也停不了它们）。
//! - **每终端一个 OS 线程**读 PTY master：PTY 读是阻塞同步 IO，不能用 tokio task；
//!   输出推入 ring buffer，超过 [`MAX_BUFFER_BYTES`] 丢最旧的并累计 `droppedBytes`。
//! - **输出不继承终端**：PTY 的 master 端只有 reader 线程在读，子进程输出绝不会糊到 TUI 上。
//! - **空闲回收**：`list` / `start` 时顺带回收已死或超过 [`IDLE_TIMEOUT`] 无操作的终端。
//!
//! 默认**不启用**（`Dev` 模式可用）：长命子进程会占用资源，按需在 `/extension` 面板开启。

use crate::{
    core::{
        extensions::{
            Extension, ExtensionMode, ExtensionTool, ForkProjectInfo, ToolAnnotations, ToolExecCtx,
            ToolExposure,
        },
        provider::AgentMessage,
        tools::{ToolError, ToolResult},
    },
    extensions::{
        EXTENSION_FACTORIES, ExtensionFactory, PRIORITY_TERMINAL, util::opt_i64, util::opt_str,
        util::req_str,
    },
};
use futures_util::future::BoxFuture;
use portable_pty::{CommandBuilder, NativePtySystem, PtySize, PtySystem};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

/// 扩展名
const EXT: &str = "terminal";
/// 工具名
const TOOL_TERMINAL: &str = "terminal";

/// 单个终端输出 ring buffer 的上限（1 MiB）；超出丢弃最旧数据。
const MAX_BUFFER_BYTES: usize = 1024 * 1024;
/// `read` 的默认等待毫秒数（让 reader 线程有机会写入）。
const DEFAULT_READ_WAIT_MS: u64 = 100;
/// `read` 允许的最大等待毫秒数。
const MAX_READ_WAIT_MS: u64 = 10_000;
/// 空闲多久后回收终端（10 分钟）。
const IDLE_TIMEOUT: Duration = Duration::from_secs(600);
/// 回收时 join reader 线程的上限（Windows ConPTY 上可能永久阻塞）。
const READER_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
/// 终端 id 自增计数器，与进程内 pid 一起构成唯一 id。
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// 会话 id 槽：终端按会话归属，`list` 与清理都靠它。
fn session_slot() -> &'static Mutex<Option<String>> {
    /// 当前会话 id 的进程级单例。
    static S: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

/// 读会话 id；`None` = 还不知道，此时终端归到空会话桶。
fn session_id() -> Option<String> {
    session_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// 一个终端的输出缓冲：追加时裁掉最旧数据，`take` 取走全部并报告丢弃字节数。
#[derive(Default)]
struct TerminalBuffer {
    /// 尚未被取走的输出字节。
    bytes: Vec<u8>,
    /// 因超出上限被丢弃的字节数（自上次 `take` 起）。
    dropped: usize,
}

impl TerminalBuffer {
    /// 追加输出；超出上限时从头部丢弃并累计丢弃量。
    fn append(&mut self, data: &[u8]) {
        self.bytes.extend_from_slice(data);
        if self.bytes.len() > MAX_BUFFER_BYTES {
            let overflow = self.bytes.len() - MAX_BUFFER_BYTES;
            self.bytes.drain(..overflow);
            self.dropped += overflow;
        }
    }

    /// 取走全部输出（UTF-8 lossy）与丢弃字节数，缓冲清空。
    fn take(&mut self) -> (String, usize) {
        let bytes = std::mem::take(&mut self.bytes);
        let dropped = std::mem::take(&mut self.dropped);
        (String::from_utf8_lossy(&bytes).into_owned(), dropped)
    }
}

/// 一个终端实例的全部可变状态。
struct TerminalEntry {
    /// 所属会话 id；`None` = 会话尚未确定。
    session_id: Option<String>,
    /// 启动命令（展示用）。
    command: String,
    /// 最后一次读写时刻，用于空闲回收。
    last_activity: Mutex<Instant>,
    /// 输出缓冲。
    output: Mutex<TerminalBuffer>,
    /// PTY 写端；`close` 后为 `None`。
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    /// PTY master；必须活到子进程结束，否则 reader 读不到 EOF。
    master: Mutex<Option<Box<dyn portable_pty::MasterPty + Send>>>,
    /// 子进程句柄。
    child: Mutex<Option<Box<dyn portable_pty::Child + Send + Sync>>>,
    /// reader 线程句柄。
    reader: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// 退出码；仍在跑时为 `None`。
    exit_code: Mutex<Option<i32>>,
}

/// 进程级终端 registry。
struct TerminalRegistry {
    /// 按 `term-N` 索引的终端。
    terminals: Mutex<HashMap<String, Arc<TerminalEntry>>>,
}

impl TerminalRegistry {
    /// 取进程级单例。
    fn global() -> &'static TerminalRegistry {
        /// registry 的进程级单例。
        static REGISTRY: OnceLock<TerminalRegistry> = OnceLock::new();
        REGISTRY.get_or_init(|| TerminalRegistry {
            terminals: Mutex::new(HashMap::new()),
        })
    }

    /// 加锁取终端表。
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<TerminalEntry>>> {
        self.terminals.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 登记一个终端。
    fn insert(&self, id: String, entry: Arc<TerminalEntry>) {
        self.lock().insert(id, entry);
    }

    /// 按 id 取终端。
    fn get(&self, id: &str) -> Option<Arc<TerminalEntry>> {
        self.lock().get(id).cloned()
    }

    /// 移除并返回终端。
    fn remove(&self, id: &str) -> Option<Arc<TerminalEntry>> {
        self.lock().remove(id)
    }

    /// 列出某会话（`None` 视为空会话桶）的活跃终端 id。
    fn list_for(&self, session: Option<&str>) -> Vec<String> {
        let mut ids: Vec<String> = self
            .lock()
            .iter()
            .filter(|(_, entry)| entry.session_id.as_deref() == session)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// 回收已死或空闲超时的终端。
    fn gc(&self) {
        let now = Instant::now();
        let stale: Vec<String> = self
            .lock()
            .iter()
            .filter(|(_, entry)| {
                let idle = now.duration_since(
                    *entry
                        .last_activity
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()),
                ) > IDLE_TIMEOUT;
                let dead = entry
                    .exit_code
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some();
                idle || dead
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            if let Some(entry) = self.remove(&id) {
                kill_entry(&entry);
            }
        }
    }

    /// 杀掉某会话的全部终端（会话切换 / 扩展禁用时调用）。
    fn kill_session(&self, session: Option<&str>) {
        let ids = self.list_for(session);
        for id in ids {
            if let Some(entry) = self.remove(&id) {
                kill_entry(&entry);
            }
        }
    }
}

/// 杀子进程并释放 PTY 资源；reader 线程带超时 join，避免 Windows ConPTY 上永久阻塞。
fn kill_entry(entry: &TerminalEntry) {
    if let Some(mut child) = entry.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = child.kill();
        let code = child
            .wait()
            .map(|status| status.exit_code() as i32)
            .unwrap_or(-1);
        *entry.exit_code.lock().unwrap_or_else(|e| e.into_inner()) = Some(code);
    }
    entry
        .writer
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    entry
        .master
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();

    let handle = entry
        .reader
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(handle) = handle {
        join_reader(handle);
    }
}

/// 带超时 join reader 线程：超时就放弃（线程会在下一次读到 EOF 时自行退出）。
fn join_reader(handle: std::thread::JoinHandle<()>) {
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel(0);
    std::thread::spawn(move || {
        let _ = handle.join();
        let _ = done_tx.send(());
    });
    let _ = done_rx.recv_timeout(READER_JOIN_TIMEOUT);
}

/// 自声明工厂：linkme 分布式切片。
#[linkme::distributed_slice(EXTENSION_FACTORIES)]
static TERMINAL_FACTORY: ExtensionFactory = ExtensionFactory {
    priority: PRIORITY_TERMINAL,
    make: || -> Arc<dyn Extension> { Arc::new(Terminal) },
};

/// 持久 PTY 终端扩展。
pub struct Terminal;

impl Extension for Terminal {
    /// 返回固定扩展名 `terminal`。
    fn name(&self) -> &str {
        EXT
    }

    /// `/extension` 面板展示的一句话描述。
    fn description(&self) -> &str {
        "Persistent PTY sessions: drive REPLs, debuggers and multi-step prompts with start/send/read/close"
    }

    /// 声明移植来源，供 `/extension` 面板展示。
    fn fork_project(&self) -> Option<ForkProjectInfo> {
        Some(ForkProjectInfo {
            plugin_name: "astrcode".to_string(),
            plugin_version: "0.1.0".to_string(),
            url: "https://github.com/whatevertogo/astrcode".to_string(),
        })
    }

    /// 默认关闭：长命子进程会占用资源，按需开启。
    fn default_enabled(&self) -> bool {
        false
    }

    /// 仅在 Dev 及以上模式可用。
    fn modes(&self) -> Vec<ExtensionMode> {
        vec![ExtensionMode::Dev]
    }

    /// 提供一个 `terminal` 工具（五个动作按 `action` 分派）。
    fn tools(&self) -> Vec<ExtensionTool> {
        vec![terminal_tool()]
    }

    /// 会话建立：记住会话 id，新终端归到这个会话。
    fn on_session_start(
        &self,
        _cwd: &str,
        _messages: &[AgentMessage],
        session: Option<&crate::core::session_manager::Session>,
    ) {
        *session_slot().lock().unwrap_or_else(|e| e.into_inner()) =
            session.map(|s| s.session_id.clone());
    }

    /// 会话 id 已知时刻（`/new` 尚未落盘也有）。
    fn on_session_id(&self, session_id: &str) {
        *session_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(session_id.to_string());
    }

    /// 会话切换：上一个会话的终端全部关掉——它们的输出已不属于新上下文。
    fn on_session_switched(&self, session_path: Option<&str>, _messages: &[AgentMessage]) {
        let old = session_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        TerminalRegistry::global().kill_session(old.as_deref());
        *session_slot().lock().unwrap_or_else(|e| e.into_inner()) =
            crate::extensions::util::session_id_of(session_path);
    }

    /// 禁用时关掉所有终端——工具面消失后再也停不了它们。
    fn on_enabled_changed(&self, enabled: bool) {
        if enabled {
            return;
        }
        let registry = TerminalRegistry::global();
        let ids: Vec<String> = registry.lock().keys().cloned().collect();
        for id in ids {
            if let Some(entry) = registry.remove(&id) {
                kill_entry(&entry);
            }
        }
    }

    /// 按 `action` 分发到五个动作；未知动作返回错误。
    fn execute_tool_async(
        &self,
        name: String,
        args: Value,
        ctx: ToolExecCtx,
    ) -> BoxFuture<'static, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            if name != TOOL_TERMINAL {
                return Err(ToolError(format!("extension {EXT}: unknown tool: {name}")));
            }
            match args.get("action").and_then(Value::as_str).unwrap_or("") {
                "start" => action_start(&args, &ctx.cwd),
                "send" => action_send(&args),
                "read" => action_read(&args).await,
                "close" => action_close(&args),
                "list" => action_list(),
                other => Err(ToolError(format!(
                    "terminal: unknown action \"{other}\"; use start / send / read / close / list."
                ))),
            }
        })
    }
}

/// `terminal` 工具定义。
fn terminal_tool() -> ExtensionTool {
    ExtensionTool {
        label: Some("Terminal".to_string()),
        snippet: "terminal: long-lived PTY session for REPLs, debuggers and multi-step prompts".to_string(),
        prompt_guidelines: vec![
            "Use terminal (not bash) when the program needs several rounds of stdin: REPLs, debuggers, interactive installers.".to_string(),
            "Lifecycle is start -> send/read -> close. Always close when finished; idle sessions are reclaimed after 10 minutes.".to_string(),
            "read returns only the bytes produced since the previous read. Increase waitMs (max 10000) for slow output.".to_string(),
        ],
        annotations: ToolAnnotations::default(),
        output_schema: None,
        exposure: ToolExposure::Direct,
        default_active: true,
        namespace: None,
        grammar_sampling: None,
        ..ExtensionTool::simple(
            TOOL_TERMINAL,
            "Manage long-lived PTY sessions for interactive programs. start spawns a command and returns an id; \
             send writes to its stdin; read returns the output produced since the last read; close kills it; \
             list shows the active sessions of this conversation. Output is a UTF-8 lossy view of the raw PTY \
             bytes, so it may contain ANSI escape codes.",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["start", "send", "read", "close", "list"],
                        "description": "Operation to perform."
                    },
                    "id": {
                        "type": "string",
                        "description": "Terminal id returned by 'start'. Required for send/read/close."
                    },
                    "command": {
                        "type": "string",
                        "description": "Executable to launch (start only), e.g. 'python', 'node', 'gdb'."
                    },
                    "args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Arguments passed to the command (start only)."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Working directory for the new process (start only). Defaults to the session working directory."
                    },
                    "input": {
                        "type": "string",
                        "description": "Bytes to write to stdin (send only). Include a trailing newline to submit a line."
                    },
                    "waitMs": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 10000,
                        "description": "Milliseconds to wait before draining output (read only, default 100)."
                    }
                },
                "required": ["action"]
            }),
            "Drive a persistent PTY session (start/send/read/close/list)",
        )
    }
}

/// `start`：开一个 PTY 子进程并登记到 registry。
fn action_start(args: &Value, default_cwd: &str) -> Result<ToolResult, ToolError> {
    let command = req_str(args, "command")?;
    let extra_args: Vec<String> = args
        .get("args")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let cwd: PathBuf = opt_str(args, "cwd")
        .map(|raw| crate::utils::paths::resolve_path(raw, default_cwd))
        .unwrap_or_else(|| PathBuf::from(default_cwd));

    let registry = TerminalRegistry::global();
    registry.gc();

    let pair = NativePtySystem::default()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| ToolError(format!("terminal start failed: openpty: {e}")))?;

    let mut builder = CommandBuilder::new(&command);
    for arg in &extra_args {
        builder.arg(arg);
    }
    builder.cwd(cwd.clone());

    let child = pair
        .slave
        .spawn_command(builder)
        .map_err(|e| ToolError(format!("terminal start failed: spawn {command}: {e}")))?;
    // slave 端在父进程不再需要；不关会让 reader 永远读不到 EOF。
    drop(pair.slave);

    let writer = pair
        .master
        .take_writer()
        .map_err(|e| ToolError(format!("terminal start failed: take_writer: {e}")))?;
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| ToolError(format!("terminal start failed: clone_reader: {e}")))?;

    let id = format!(
        "term-{}",
        NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let entry = Arc::new(TerminalEntry {
        session_id: session_id(),
        command: format!("{command} {}", extra_args.join(" "))
            .trim()
            .to_string(),
        last_activity: Mutex::new(Instant::now()),
        output: Mutex::new(TerminalBuffer::default()),
        writer: Mutex::new(Some(writer)),
        master: Mutex::new(Some(pair.master)),
        child: Mutex::new(Some(child)),
        reader: Mutex::new(None),
        exit_code: Mutex::new(None),
    });

    // PTY 读是阻塞同步 IO：必须用 OS 线程，不能用 tokio task。
    let thread_entry = Arc::clone(&entry);
    let handle = std::thread::Builder::new()
        .name(format!("prux-terminal-{id}"))
        .spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => thread_entry
                        .output
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .append(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let mut code = thread_entry
                .exit_code
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if code.is_none() {
                *code = Some(-1);
            }
        })
        .map_err(|e| ToolError(format!("terminal start failed: spawn reader thread: {e}")))?;
    *entry.reader.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);

    registry.insert(id.clone(), entry);

    let mut result = ToolResult::text(format!("terminal started: {id} ({command})"));
    result.details = Some(json!({
        "id": id,
        "command": command,
        "args": extra_args,
        "cwd": cwd.to_string_lossy(),
    }));
    Ok(result)
}

/// `send`：往终端 stdin 写一段字节并 flush。
fn action_send(args: &Value) -> Result<ToolResult, ToolError> {
    let id = req_str(args, "id")?;
    let input = args
        .get("input")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("terminal send requires an 'input' argument".to_string()))?;

    let entry = TerminalRegistry::global()
        .get(&id)
        .ok_or_else(|| ToolError(format!("terminal '{id}' not found")))?;
    *entry
        .last_activity
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Instant::now();

    {
        let mut guard = entry.writer.lock().unwrap_or_else(|e| e.into_inner());
        let Some(writer) = guard.as_mut() else {
            return Err(ToolError(format!("terminal '{id}' is closed")));
        };
        writer
            .write_all(input.as_bytes())
            .map_err(|e| ToolError(format!("terminal '{id}' write stdin: {e}")))?;
        writer
            .flush()
            .map_err(|e| ToolError(format!("terminal '{id}' flush stdin: {e}")))?;
    }

    let mut result = ToolResult::text(format!("sent {} byte(s) to {id}", input.len()));
    result.details = Some(json!({ "id": id, "bytesSent": input.len() }));
    Ok(result)
}

/// `read`：等 `waitMs` 后取走自上次 read 以来的新增输出。
async fn action_read(args: &Value) -> Result<ToolResult, ToolError> {
    let id = req_str(args, "id")?;
    let wait_ms = opt_i64(args, "waitMs")
        .unwrap_or(DEFAULT_READ_WAIT_MS as i64)
        .clamp(0, MAX_READ_WAIT_MS as i64) as u64;

    let entry = TerminalRegistry::global()
        .get(&id)
        .ok_or_else(|| ToolError(format!("terminal '{id}' not found")))?;
    *entry
        .last_activity
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Instant::now();

    if wait_ms > 0 {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    }

    let (output, dropped) = entry
        .output
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let exit_code = *entry.exit_code.lock().unwrap_or_else(|e| e.into_inner());

    let mut details = json!({ "id": id, "alive": exit_code.is_none() });
    if dropped > 0 {
        details["droppedBytes"] = json!(dropped);
    }
    if let Some(code) = exit_code {
        details["exitCode"] = json!(code);
    }

    let mut result = ToolResult::text(if output.is_empty() {
        "(no new output)".to_string()
    } else {
        output
    });
    result.details = Some(details);
    Ok(result)
}

/// `close`：杀掉终端并释放资源。
fn action_close(args: &Value) -> Result<ToolResult, ToolError> {
    let id = req_str(args, "id")?;
    let entry = TerminalRegistry::global()
        .remove(&id)
        .ok_or_else(|| ToolError(format!("terminal '{id}' not found")))?;
    kill_entry(&entry);

    let exit_code = *entry.exit_code.lock().unwrap_or_else(|e| e.into_inner());
    let mut details = json!({ "id": id });
    if let Some(code) = exit_code {
        details["exitCode"] = json!(code);
    }
    let mut result = ToolResult::text(format!("terminal closed: {id}"));
    result.details = Some(details);
    Ok(result)
}

/// `list`：列出本会话的活跃终端（顺带回收空闲/已死的）。
fn action_list() -> Result<ToolResult, ToolError> {
    let registry = TerminalRegistry::global();
    registry.gc();
    let session = session_id();
    let ids = registry.list_for(session.as_deref());
    if ids.is_empty() {
        return Ok(ToolResult::text("no active terminals"));
    }

    let mut lines = Vec::with_capacity(ids.len());
    for id in &ids {
        if let Some(entry) = registry.get(id) {
            let alive = entry
                .exit_code
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none();
            let state = if alive { "running" } else { "exited" };
            lines.push(format!("{id} [{state}] {}", entry.command));
        }
    }

    let mut result = ToolResult::text(lines.join("\n"));
    result.details = Some(json!({ "count": ids.len(), "terminals": ids }));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ring buffer 超上限时丢最旧的，并报告丢弃字节数。
    #[test]
    fn buffer_drops_oldest_on_overflow() {
        let mut buf = TerminalBuffer::default();
        buf.append(&vec![b'a'; MAX_BUFFER_BYTES]);
        buf.append(b"newest");
        let (text, dropped) = buf.take();
        assert_eq!(dropped, 6);
        assert_eq!(text.len(), MAX_BUFFER_BYTES);
        assert!(text.ends_with("newest"));
    }

    /// take 取走后缓冲清空，再读不会重复拿到旧内容。
    #[test]
    fn take_clears_the_buffer() {
        let mut buf = TerminalBuffer::default();
        buf.append(b"hello");
        assert_eq!(buf.take().0, "hello");
        assert_eq!(buf.take(), (String::new(), 0));
    }

    /// 完整生命周期：起一个 cat，写一行读回来，再关掉。
    #[tokio::test]
    async fn start_send_read_close_round_trip() {
        let _lock = test_lock();
        let cwd = std::env::temp_dir();
        let started = action_start(
            &json!({ "action": "start", "command": "cat" }),
            cwd.to_str().unwrap(),
        )
        .unwrap();
        let id = started.details.as_ref().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        action_send(&json!({ "id": id, "input": "ping-pong\n" })).unwrap();
        let read = action_read(&json!({ "id": id, "waitMs": 400 }))
            .await
            .unwrap();
        assert!(read.text.contains("ping-pong"), "{}", read.text);

        action_close(&json!({ "id": id })).unwrap();
        // 关掉之后不能再读
        assert!(action_read(&json!({ "id": id })).await.is_err());
    }

    /// 未知终端 id 一律报错而不是静默返回空。
    #[test]
    fn unknown_id_is_an_error() {
        let _lock = test_lock();
        assert!(action_send(&json!({ "id": "term-nope", "input": "x" })).is_err());
        assert!(action_close(&json!({ "id": "term-nope" })).is_err());
    }

    /// 未知 action 报错并列出合法取值。
    #[test]
    fn unknown_action_lists_the_valid_ones() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let ctx = ToolExecCtx {
            execute_tool: crate::core::extensions::unavailable_tool_exec(),
            parent_tool_call_id: None,
            nested_calls: Default::default(),
            session_branch_entries: Default::default(),
            script_tools: Default::default(),
            cwd: ".".to_string(),
            make_sub_agent: Arc::new(|_| Err("unused".to_string())),
            parent_abort: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            agent_id: None,
            depth: 0,
            parent_model: None,
            script_call: false,
        };
        let err = runtime
            .block_on(Terminal.execute_tool_async(
                TOOL_TERMINAL.to_string(),
                json!({ "action": "bogus" }),
                ctx,
            ))
            .unwrap_err();
        assert!(
            err.0.contains("start / send / read / close / list"),
            "{}",
            err.0
        );
    }

    /// registry 是进程级单例，终端生命周期测试必须串行。
    fn test_lock() -> MutexGuard<'static, ()> {
        /// 串行化触碰 registry 的测试。
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
}
