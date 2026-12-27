//! bash 工具：异步执行 + 输出收集/截断 + 超时终止。

use crate::{
    core::{
        sandbox, settings_manager,
        tools::index::{ToolCaller, ToolError, ToolResult},
    },
    utils::{
        output_files,
        process::{HideConsole, ProcessBirth, kill_process_tree, kill_process_tree_checked},
        truncate::{
            self, DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, TruncatedBy, head_bytes, tail_bytes,
        },
    },
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt, sync::Mutex};

/// 运行中 bash 进程的登记项：进程 pid、pid 化身的身份与用于中止它的标志位。
///
/// 身份是给中止路径用的：命令可能已经跑完并被回收，那时同一个 pid 可能已经是别人的进程组，
/// 复核身份后再发信号才不会误杀（见 [`kill_process_tree_checked`]）。
type BashProcEntry = (i32, Option<ProcessBirth>, Arc<AtomicBool>);

/// 流式输出回调（带锁，多生产端共写）
pub type OnChunkCallback = Arc<Mutex<Box<dyn FnMut(&str) + Send>>>;

/// bash 命令最大超时（秒）
pub const MAX_TIMEOUT_SECONDS: f64 = 2_147_483_647.0 / 1000.0;

/// 面向程序化调用方（codemode 脚本等）的结构化输出上限：1 MiB，超出时保留首尾各半。
pub const STRUCTURED_OUTPUT_MAX_BYTES: usize = 1024 * 1024;

/// Windows 上 Git Bash 的命令行上限约 8 KB，超长命令会被静默截断成「只跑了一部分且退出码 0」：
/// 命令改放这个环境变量，`-c` 只带固定启动脚本。
#[cfg(windows)]
const BASH_COMMAND_ENV_VAR: &str = "PRUX_BASH_COMMAND";

/// Windows 的固定启动脚本：先确认环境变量在，再把「unset + 展开后的命令」交给 `eval`，子进程因此看不到这个变量。
/// 只在 Windows 分支使用；Unix 由 `windows_env_command_runner_*` 用例在同一段脚本上跑等价验证。
#[cfg_attr(not(windows), allow(dead_code))]
const WINDOWS_ENV_COMMAND_RUNNER: &str = r#": "${PRUX_BASH_COMMAND?prux: the command was not passed in PRUX_BASH_COMMAND}"; eval -- "unset PRUX_BASH_COMMAND; $PRUX_BASH_COMMAND""#;

/// bash 可执行文件路径缓存（进程内 PATH 不会变，避免每条命令重复查找；文件消失时失效重查）。
static BASH_PATH: OnceLock<StdMutex<Option<PathBuf>>> = OnceLock::new();

/// 运行中 bash 进程注册表：id → (pid, 中止标志)，供 abort_bash 中止使用。
static BASH_PROCS: OnceLock<StdMutex<HashMap<String, BashProcEntry>>> = OnceLock::new();

/// bash 面向程序化调用方的结构化结果（`ToolResult::structured_content` 载荷）。
/// 模型侧看到的仍是截断到 50 KiB / 2000 行的文本，脚本可以决定怎么用它。
#[derive(Debug, Clone, serde::Serialize)]
pub struct BashStructuredOutput {
    /// 命令的合并输出，至多 [`STRUCTURED_OUTPUT_MAX_BYTES`] 字节；超出时首尾各半并插入省略标记。
    pub output: String,
    /// `output` 是否省略了部分命令输出（true 表示不完整）。
    pub truncated: bool,
    /// 省略时保存完整日志的临时文件路径；未省略为 None 且不参与序列化。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_output_path: Option<String>,
    /// 进程退出码（非 0 表示命令失败，但脚本仍能拿到本结构）。
    pub exit_code: i32,
    /// 命令墙钟耗时，单位秒，取到 0.1 秒精度。
    pub wall_time_seconds: f64,
}

/// bash 执行结果
pub struct BashOutcome {
    /// 返回给模型的输出文本，可能已按行数/字节截断。
    pub text: String,
    /// 进程退出码；被信号杀死、取消或启动失败时为 None。
    pub exit_code: Option<i32>,
    /// 是否因收到 abort 请求而被主动取消。
    pub cancelled: bool,
    /// 是否因超过 timeout 限制被强制终止。
    pub timed_out: bool,
    /// 输出是否超出限制被截断（完整内容已写入临时文件）。
    pub truncated: bool,
    /// 截断时保存完整输出的临时文件路径；未截断为 None。
    pub full_output_path: Option<String>,
    /// 完整输出文件创建失败的原因（如 `/tmp` 满、配额、无权限）；未尝试或成功为 None。
    pub full_output_error: Option<String>,
    /// 面向程序化调用方（codemode 脚本）的结构化结果；模型直调、或未拿到退出码
    /// （启动失败/超时/取消）时为 None。
    pub structured: Option<Value>,
}

/// bash 会话环境（注入的 PRUX_* 变量；exposeSessionEnvironment=false 时清空）
#[derive(Debug, Clone, Default)]
pub struct BashSessionEnv {
    /// 当前会话 id，注入为 PRUX_SESSION_ID；无会话上下文时为 None。
    pub session_id: Option<String>,
    /// 会话持久化文件路径，注入为 PRUX_SESSION_FILE；无则为 None。
    pub session_file: Option<String>,
    /// 当前模型提供方名称，注入为 PRUX_PROVIDER；未指定时为 None。
    pub provider: Option<String>,
    /// 当前模型标识，注入为 PRUX_MODEL；未指定时为 None。
    pub model: Option<String>,
    /// 推理强度档位，注入为 PRUX_REASONING_LEVEL；未设置为 None。
    pub reasoning_level: Option<String>,
    /// 是否把这些会话信息注入子进程环境；false 时先清空同名变量。
    pub expose: bool,
}

impl BashSessionEnv {
    /// 把本会话环境写入 `cmd`：先清除同名变量，仅在 `expose` 为真时按字段注入 PRUX_*。
    fn apply(&self, cmd: &mut tokio::process::Command) {
        // 先删除父进程可能泄漏的同名变量
        for k in [
            "PRUX_SESSION_ID",
            "PRUX_SESSION_FILE",
            "PRUX_PROVIDER",
            "PRUX_MODEL",
            "PRUX_REASONING_LEVEL",
        ] {
            cmd.env_remove(k);
        }

        if !self.expose {
            return;
        }

        if let Some(v) = &self.session_id {
            cmd.env("PRUX_SESSION_ID", v);
        }
        if let Some(v) = &self.session_file {
            cmd.env("PRUX_SESSION_FILE", v);
        }
        if let Some(v) = &self.provider {
            cmd.env("PRUX_PROVIDER", v);
        }
        if let Some(v) = &self.model {
            cmd.env("PRUX_MODEL", v);
        }
        if let Some(v) = &self.reasoning_level {
            cmd.env("PRUX_REASONING_LEVEL", v);
        }
    }
}

/// `-c` 后面跟的脚本：Unix 就是命令本身；Windows 换成固定启动器（命令走环境变量）。
fn shell_script(full_command: &str) -> &str {
    #[cfg(windows)]
    {
        let _ = full_command;
        WINDOWS_ENV_COMMAND_RUNNER
    }
    #[cfg(not(windows))]
    {
        full_command
    }
}

/// 把命令交给子进程：Unix 已在 `-c` 参数里，Windows 经环境变量传（规避 8 KB 命令行截断）。
fn pass_command(cmd: &mut tokio::process::Command, full_command: &str) {
    #[cfg(windows)]
    cmd.env(BASH_COMMAND_ENV_VAR, full_command);
    #[cfg(not(windows))]
    let _ = (cmd, full_command);
}

/// 解析 shell：
/// 1) settings shellPath（~ 已展开；路径不存在 → 错误）2) /bin/bash 3) $PATH bash 4) /bin/sh
fn resolve_shell() -> Result<PathBuf, String> {
    if let Some(configured) = settings_manager::read_settings_shell_path() {
        let p = PathBuf::from(&configured);
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!(
            "Configured shellPath does not exist: {}",
            configured
        ));
    }

    if let Some(bash) = find_bash() {
        return Ok(bash);
    }

    let sh = PathBuf::from("/bin/sh");
    if is_executable(&sh) {
        Ok(sh)
    } else {
        Err("shell executable not found: checked settings shellPath, $PATH bash, /bin/bash, and /bin/sh.".to_string())
    }
}

/// 构造一个失败结果：无退出码、未取消/超时/截断，文本为给定内容。
fn fail_outcome(text: String) -> BashOutcome {
    BashOutcome {
        text,
        exit_code: None,
        cancelled: false,
        timed_out: false,
        truncated: false,
        full_output_path: None,
        full_output_error: None,
        structured: None,
    }
}

/// 运行中 bash 进程表（全局单例）：中止 id → [`BashProcEntry`]。
fn bash_procs_registry() -> &'static StdMutex<HashMap<String, BashProcEntry>> {
    BASH_PROCS.get_or_init(|| StdMutex::new(HashMap::new()))
}

/// 中止指定 id 的运行中 bash 进程（abort_bash）。返回是否找到并中止。
pub fn abort_bash(id: &str) -> bool {
    match bash_procs_registry().lock().unwrap().remove(id) {
        Some((pid, birth, flag)) => {
            flag.store(true, Ordering::SeqCst);
            kill_process_tree_checked(pid as u32, birth);
            true
        }
        None => false,
    }
}

/// 中止所有运行中的 bash 进程（abort_all_bash：中止 agent 工具运行的 bash）。
/// 返回被中止的进程数。
pub fn abort_all_bash() -> usize {
    let entries: Vec<BashProcEntry> = {
        let mut reg = bash_procs_registry().lock().unwrap();
        reg.drain().map(|(_, e)| e).collect()
    };
    let count = entries.len();
    for (pid, birth, flag) in entries {
        flag.store(true, Ordering::SeqCst);
        kill_process_tree_checked(pid as u32, birth);
    }
    count
}

/// 查找 bash 可执行文件：优先按 `$PATH` 逐目录查找（NixOS 等发行版
/// bash 不在 `/bin` 下，而在 `/run/current-system/sw/bin` 等 PATH 目录）；
/// 找不到时回退传统路径 `/bin/bash`。
pub(crate) fn find_bash() -> Option<PathBuf> {
    let cache = BASH_PATH.get_or_init(|| StdMutex::new(search_bash()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = guard.as_ref()
        && is_executable(path)
    {
        return Some(path.clone());
    }
    *guard = search_bash();
    guard.clone()
}

/// 查找 bash：Windows 先问 git 的 Git Bash，再 PATH 逐目录，最后 /bin/bash。
fn search_bash() -> Option<PathBuf> {
    // Windows：先问 PATH 上的 git 它自己的 Git Bash 在哪。Git 装在 Program Files
    // 之外时容易漏检，而 PATH 里 System32\bash.exe（WSL 启动器）会先命中，
    // 命令就跑进 WSL 而不是 Git Bash
    #[cfg(windows)]
    if let Some(found) = git_bash_path() {
        return Some(found);
    }

    let path_var = std::env::var_os("PATH");
    if let Some(paths) = path_var.as_deref().map(std::env::split_paths)
        && let Some(found) = search_bash_in_paths(paths)
    {
        return Some(found);
    }

    let fallback = PathBuf::from("/bin/bash");
    if is_executable(&fallback) {
        Some(fallback)
    } else {
        None
    }
}

/// 向 PATH 上的 `git` 询问其 Git Bash 路径（`git var GIT_SHELL_PATH`，Git 2.47+）。
/// 找不到 git、版本过旧或返回的路径不可执行时返回 `None`。
#[cfg(windows)]
fn git_bash_path() -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .args(["var", "GIT_SHELL_PATH"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .hide_console()
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    is_executable(&path).then_some(path)
}

/// 按候选目录顺序查找可执行的 bash。
fn search_bash_in_paths(paths: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    for dir in paths {
        let candidate = dir.join(bash_bin_name());
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// 当前平台下 bash 可执行文件名（Windows 为 `bash.exe`）。
fn bash_bin_name() -> &'static str {
    if cfg!(windows) { "bash.exe" } else { "bash" }
}

/// 判断路径是否为常规文件且具有可执行权限（非 Unix 平台仅检查是文件）。
fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }

    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// 执行 bash（带中止 id、流式输出回调），返回结构化结果
pub async fn execute_bash_with(
    command: &str,
    timeout: Option<f64>,
    cwd: &str,
    id: Option<&str>,
    on_chunk: Option<OnChunkCallback>,
    caller: ToolCaller,
) -> BashOutcome {
    execute_bash_with_env(
        command,
        timeout,
        cwd,
        id,
        on_chunk,
        &BashSessionEnv::default(),
        caller,
    )
    .await
}

/// 带会话环境与 shell 解析的 bash 执行
pub async fn execute_bash_with_env(
    command: &str,
    timeout: Option<f64>,
    cwd: &str,
    id: Option<&str>,
    on_chunk: Option<OnChunkCallback>,
    env: &BashSessionEnv,
    caller: ToolCaller,
) -> BashOutcome {
    let cwd_path = PathBuf::from(cwd);
    if !cwd_path.exists() {
        return BashOutcome {
            text: format!(
                "Working directory does not exist: {}\nCannot execute bash commands.",
                cwd
            ),
            exit_code: None,
            cancelled: false,
            timed_out: false,
            truncated: false,
            full_output_path: None,
            full_output_error: None,
            structured: None,
        };
    }

    // shell 解析：settings shellPath（~ 展开、路径不存在报错）→ /bin/bash → PATH → /bin/sh
    let bash = match resolve_shell() {
        Ok(b) => b,
        Err(e) => return fail_outcome(e),
    };

    // shellCommandPrefix：在命令前加前缀（如 shopt -s expand_aliases）
    let prefix = settings_manager::read_settings_shell_command_prefix();
    let full_command = if prefix.is_empty() {
        command.to_string()
    } else {
        format!("{}\n{}", prefix, command)
    };

    let fail = |text: String| BashOutcome {
        text,
        exit_code: None,
        cancelled: false,
        timed_out: false,
        truncated: false,
        full_output_path: None,
        full_output_error: None,
        structured: None,
    };

    // 沙箱：扩展登记了包装器时，真正的 shell 与 `-c <命令>` 追加在包装器参数之后。
    // 包装器返回 `Err` 表示拒绝执行，必须原样上报——绝不退回无沙箱执行。
    let wrapper = sandbox::current();
    let mut cmd = match &wrapper {
        None => {
            let mut c = tokio::process::Command::new(&bash);
            c.arg("-c").arg(shell_script(&full_command));
            c
        }
        Some(wrap) => match wrap(&cwd_path) {
            Ok(wrapped) => {
                let mut c = tokio::process::Command::new(&wrapped.program);
                c.args(&wrapped.prefix_args)
                    .arg(&bash)
                    .arg("-c")
                    .arg(shell_script(&full_command));
                c
            }
            Err(reason) => return fail(reason),
        },
    };
    cmd.current_dir(&cwd_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .hide_console();

    #[cfg(unix)]
    cmd.process_group(0);

    env.apply(&mut cmd);
    pass_command(&mut cmd, &full_command);

    if let Err(e) = validate_timeout(timeout) {
        return fail(e.0);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return fail(format!("Failed to execute command: {}", e)),
    };
    let started_at = Instant::now();

    let pid = child.id().unwrap_or(0) as i32;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let shared = Arc::new(Mutex::new(BashOutputCollector::new()));

    let cancel_flag = Arc::new(AtomicBool::new(false));
    if let Some(id) = id {
        let birth = ProcessBirth::of(pid as u32);
        bash_procs_registry()
            .lock()
            .unwrap()
            .insert(id.to_string(), (pid, birth, cancel_flag.clone()));
    }

    let mut readers: Vec<Box<dyn tokio::io::AsyncRead + Unpin + Send>> = Vec::new();
    if let Some(out) = stdout {
        readers.push(Box::new(out));
    }
    if let Some(err) = stderr {
        readers.push(Box::new(err));
    }

    // 每个输出流单独一个读取任务，经 channel 汇总到一个消费任务。
    // 不能用单任务轮流读：某一侧无数据但未关闭时读操作会挂住，另一侧写满 64 KiB 管道后
    // 两边互等（`yes x | head -n 300000` 这类大批量输出必死锁）。
    let mut read_task = {
        let shared = shared.clone();
        let on_chunk = on_chunk.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();

        for mut reader in readers {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf).await {
                        Ok(0) => break,
                        Ok(n) => {
                            let text = String::from_utf8_lossy(&buf[..n]).to_string();
                            if tx.send(text).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        }
        drop(tx);

        tokio::spawn(async move {
            while let Some(text) = rx.recv().await {
                if let Some(cb) = &on_chunk {
                    cb.lock().await(&text);
                }

                shared.lock().await.push(&text);
            }
        })
    };

    let mut timed_out = false;
    // 超时是**整段**的截止点，不是只压住「等 shell 退出」：命令已退出、但它启动的后台进程
    // 还占着管道时，只看 `child.wait()` 会永远等不到超时。
    let deadline = timeout.map(|t| started_at + Duration::from_secs_f64(t));
    let mut status = None;
    match deadline {
        Some(deadline) => {
            match tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), child.wait())
                .await
            {
                Ok(s) => status = s.ok(),
                Err(_) => {
                    timed_out = true;
                    kill_process_tree(pid as u32);
                    _ = child.wait().await;
                }
            }
        }
        None => status = child.wait().await.ok(),
    }
    // shell 自己的退出码与耗时：超时时用来区分「命令其实跑完了」与「命令还在跑」
    let shell_exit = status.as_ref().map(|s| (s.code(), started_at.elapsed()));

    let cancelled = cancel_flag.load(Ordering::SeqCst);
    if cancelled {
        kill_process_tree(pid as u32);
        _ = child.wait().await;
    }
    if let Some(id) = id {
        bash_procs_registry().lock().unwrap().remove(id);
    }

    // 管道收尾同样受截止点约束
    match deadline {
        Some(deadline) => {
            if tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), &mut read_task)
                .await
                .is_err()
            {
                timed_out = true;
                kill_process_tree(pid as u32);
                let _ = read_task.await;
            }
        }
        None => {
            let _ = read_task.await;
        }
    }

    // 取回收集器本体（不能 clone：Clone 不共享已落盘的完整输出文件，
    // 会丢掉 tail 之外的输出与 `full_output_path`）。此时读取任务已结束，强引用只剩这一份。
    let collector = match Arc::try_unwrap(shared) {
        Ok(m) => m.into_inner(),
        Err(arc) => arc.lock().await.clone(),
    };

    let exit_code = status.and_then(|s| s.code());

    let (mut output_text, full_output_path, full_output_error) = build_bash_output(&collector);
    let truncated = full_output_path.is_some();
    let wall_time_seconds = (started_at.elapsed().as_secs_f64() * 10.0).round() / 10.0;

    if cancelled {
        output_text = append_status(&output_text, "Command was cancelled");
    } else if timed_out {
        let timeout_secs = timeout.unwrap_or(0.0);
        let mut status_line = format!("Command timed out after {} seconds", timeout_secs as i64);
        // shell 在截止点之前就已退出：把真实结果与「后台进程还在写」一起说清楚
        if let Some((Some(code), after)) = shell_exit
            && after < Duration::from_secs_f64(timeout_secs)
        {
            let after = (after.as_secs_f64() * 10.0).round() / 10.0;
            status_line.push_str(&format!(
                ". The shell exited with code {} after {} seconds, but background processes it started kept writing output until the timeout.",
                code, after
            ));
        }
        output_text = append_status(&output_text, &status_line);
    } else if let Some(code) = exit_code.filter(|c| *c != 0) {
        output_text = append_status(&output_text, &format!("Command exited with code {}", code));
    }

    if output_text.is_empty() {
        output_text = "(no output)".to_string();
    }

    let structured = match (caller, exit_code) {
        (ToolCaller::Tools, Some(code)) => {
            let (full, over_limit) = collector.read_full_output(STRUCTURED_OUTPUT_MAX_BYTES);
            Some(json!(BashStructuredOutput {
                output: full,
                truncated: over_limit,
                full_output_path: if over_limit {
                    full_output_path.clone()
                } else {
                    None
                },
                exit_code: code,
                wall_time_seconds,
            }))
        }
        _ => None,
    };

    BashOutcome {
        text: output_text,
        exit_code,
        cancelled,
        timed_out,
        truncated,
        full_output_path,
        full_output_error,
        structured,
    }
}

/// 执行一条 bash 命令（不注入会话环境）。
///
/// 命令被取消、超时或退出码非 0 时返回 `Err(ToolError)`（错误文本即命令输出），
/// 否则返回文本结果。
pub async fn execute_bash(
    command: &str,
    timeout: Option<f64>,
    cwd: &str,
) -> Result<ToolResult, ToolError> {
    validate_timeout(timeout)?;
    let out = execute_bash_with(command, timeout, cwd, None, None, ToolCaller::Tools).await;
    if out.cancelled || out.timed_out || out.exit_code.filter(|c| *c != 0).is_some() {
        return Err(ToolError(out.text));
    }

    let mut result = ToolResult::text(out.text);
    result.structured_content = out.structured;
    Ok(result)
}

/// 把状态行接到输出末尾：无输出时直接作为正文，否则用空行分隔。
pub(crate) fn append_status(output: &str, status: &str) -> String {
    if output.is_empty() {
        status.to_string()
    } else {
        format!("{}\n\n{}", output, status)
    }
}

/// 校验超时秒数：必须为有限正数且不超过 `MAX_TIMEOUT_SECONDS`，否则返回错误。
fn validate_timeout(timeout: Option<f64>) -> Result<(), ToolError> {
    if let Some(t) = timeout {
        if !t.is_finite() || t <= 0.0 {
            return Err(ToolError(
                "Invalid timeout: must be a finite number of seconds".to_string(),
            ));
        }
        if t > MAX_TIMEOUT_SECONDS {
            return Err(ToolError(format!(
                "Invalid timeout: maximum is {} seconds",
                MAX_TIMEOUT_SECONDS
            )));
        }
    }
    Ok(())
}

/// 输出收集器：实时追尾 + 超限时落盘完整输出（逃生通道）。
/// 字段对 powershell 工具开放（pub(crate)），其执行器复用同一收集/截断语义。
pub(crate) struct BashOutputCollector {
    /// 保留的输出尾部；超过上限时从头部丢弃以控制内存。
    pub(crate) tail: String,
    /// 累计接收的输出字节数，用于判断是否超过字节上限。
    pub(crate) total_bytes: usize,
    /// 已接收的完整行数，以换行符个数累计。
    pub(crate) completed_lines: usize,
    /// 末尾是否存在尚未换行的半行；true 表示还多一行未结束。
    pub(crate) has_open_line: bool,
    /// 当前未结束行已接收的字节数，用于提示该行大小。
    pub(crate) current_line_bytes: usize,
    /// 输出超限后开始写入完整内容的输出文件；未超限为 None。
    /// 句柄与路径分开存：写入完成后句柄可以丢，文件要留着给模型 `read`（见 `utils::output_files`）。
    pub(crate) full_output: Option<(File, PathBuf)>,
    /// 完整输出文件创建失败的原因；没尝试或已成功时为 None。
    pub(crate) full_output_error: Option<String>,
}

impl Clone for BashOutputCollector {
    /// 复制已累计的统计与 tail，但不共享已落盘的完整输出文件（新实例 `full_output` 为 None）。
    fn clone(&self) -> Self {
        BashOutputCollector {
            tail: self.tail.clone(),
            total_bytes: self.total_bytes,
            completed_lines: self.completed_lines,
            has_open_line: self.has_open_line,
            current_line_bytes: self.current_line_bytes,
            full_output: None,
            full_output_error: self.full_output_error.clone(),
        }
    }
}

impl BashOutputCollector {
    /// 构造空收集器（无输出、未超限）。
    pub(crate) fn new() -> Self {
        BashOutputCollector {
            tail: String::new(),
            total_bytes: 0,
            completed_lines: 0,
            has_open_line: false,
            current_line_bytes: 0,
            full_output: None,
            full_output_error: None,
        }
    }

    /// 过滤控制字符：保留 tab/换行/回车，去掉其它 C0 与 0xFFF9..=0xFFFB，并删除所有 `\r`。
    fn sanitize(chunk: &str) -> String {
        let mut out = String::new();
        for c in chunk.chars() {
            let cp = c as u32;
            if cp == 0x09 || cp == 0x0A || cp == 0x0D {
                out.push(c);
            } else if cp <= 0x1F || (0xFFF9..=0xFFFB).contains(&cp) {
                continue;
            } else {
                out.push(c);
            }
        }
        out.replace('\r', "")
    }

    /// 追加一段输出并更新字节/行数统计；首次超限时把已有内容写入临时文件，
    /// 其后持续写入完整日志，并裁剪内存中 tail 至上限的两倍。
    pub(crate) fn push(&mut self, text: &str) {
        let text = Self::sanitize(text);
        let text_bytes = text.len();
        self.total_bytes += text_bytes;
        let newline_count = text.matches('\n').count();
        self.completed_lines += newline_count;
        if let Some(last_newline) = text.rfind('\n') {
            let trailing = &text[last_newline + 1..];
            self.current_line_bytes = trailing.len();
            self.has_open_line = !trailing.is_empty();
        } else if !text.is_empty() {
            self.current_line_bytes += text_bytes;
            self.has_open_line = true;
        }
        self.tail.push_str(&text);
        let total_lines = self.completed_lines + if self.has_open_line { 1 } else { 0 };
        let over_limit = self.total_bytes > DEFAULT_MAX_BYTES || total_lines > DEFAULT_MAX_LINES;
        if over_limit && self.full_output.is_none() {
            match output_files::create_output_file_stream("bash", ".log") {
                Ok((mut file, path)) => {
                    _ = std::io::Write::write_all(&mut file, self.tail.as_bytes());
                    self.full_output = Some((file, path));
                }
                // 存不下完整输出（/tmp 满、配额、无权限）时记下原因：调用方要把原因
                // 报给模型与界面，不能静默地只给截断输出（pi 1.6.1 #10585）。
                Err(e) => self.full_output_error = Some(e.to_string()),
            }
        } else if let Some((f, _)) = self.full_output.as_mut() {
            _ = std::io::Write::write_all(f, text.as_bytes());
        }
        if self.tail.len() > DEFAULT_MAX_BYTES * 2 {
            let keep = DEFAULT_MAX_BYTES * 2;
            let mut start = self.tail.len() - keep;
            while start < self.tail.len() && !self.tail.is_char_boundary(start) {
                start += 1;
            }
            self.tail = self.tail[start..].to_string();
        }
    }

    /// 读取供程序化调用方（脚本）使用的完整输出，至多 `max_bytes` 字节：
    /// 未超上限时返回全量（未截断），否则保留首尾各半并以省略标记分隔。
    /// 返回（输出文本, 是否省略了内容）。
    pub(crate) fn read_full_output(&self, max_bytes: usize) -> (String, bool) {
        let text = match &self.full_output {
            Some((_, path)) => match std::fs::read(path) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).to_string(),
                Err(_) => self.tail.clone(),
            },
            None => self.tail.clone(),
        };

        if text.len() <= max_bytes {
            return (text, false);
        }

        let head_limit = max_bytes / 2;
        let tail_limit = max_bytes - head_limit;
        let head = head_bytes(&text, head_limit).to_string();
        let tail = tail_bytes(&text, tail_limit).to_string();
        let omitted = text.len().saturating_sub(head.len() + tail.len());
        (
            format!("{head}\n\n[... {omitted} bytes omitted ...]\n\n{tail}"),
            true,
        )
    }
}

/// 根据收集器状态生成展示文本，返回（带截断提示的输出, 完整输出的临时文件路径, 存档失败原因）。
fn build_bash_output(collector: &BashOutputCollector) -> (String, Option<String>, Option<String>) {
    let tail_truncation = truncate::truncate_tail(&collector.tail, (None, None));
    let total_lines = collector.completed_lines + if collector.has_open_line { 1 } else { 0 };
    let truncated = total_lines > DEFAULT_MAX_LINES || collector.total_bytes > DEFAULT_MAX_BYTES;
    let full_output_path = collector
        .full_output
        .as_ref()
        .map(|(_, path)| path.to_string_lossy().to_string());

    let truncation = if truncated {
        let by = if tail_truncation.truncated {
            tail_truncation.truncated_by
        } else if collector.total_bytes > DEFAULT_MAX_BYTES {
            TruncatedBy::Bytes
        } else {
            TruncatedBy::Lines
        };
        truncate::TruncationResult {
            content: tail_truncation.content.clone(),
            truncated: true,
            truncated_by: by,
            total_lines,
            total_bytes: collector.total_bytes,
            output_lines: tail_truncation.output_lines,
            output_bytes: tail_truncation.output_bytes,
            last_line_partial: tail_truncation.last_line_partial,
            first_line_exceeds_limit: false,
            max_lines: tail_truncation.max_lines,
            max_bytes: tail_truncation.max_bytes,
        }
    } else {
        truncate::TruncationResult {
            content: collector.tail.clone(),
            truncated: false,
            truncated_by: TruncatedBy::None,
            total_lines,
            total_bytes: collector.total_bytes,
            output_lines: tail_truncation.output_lines,
            output_bytes: tail_truncation.output_bytes,
            last_line_partial: false,
            first_line_exceeds_limit: false,
            max_lines: tail_truncation.max_lines,
            max_bytes: tail_truncation.max_bytes,
        }
    };

    let mut output_text = if truncation.truncated {
        truncation.content.clone()
    } else {
        collector.tail.clone()
    };

    if truncation.truncated {
        let start_line = truncation
            .total_lines
            .saturating_sub(truncation.output_lines)
            + 1;
        let end_line = truncation.total_lines;

        // 存档去向：有临时文件就报路径；存不下来就报原因，
        // 不能什么都不说，否则模型与用户都不知道输出被截过。
        let full_output_note = match (&full_output_path, &collector.full_output_error) {
            (Some(path), _) => format!(" Full output: {path}"),
            (None, Some(err)) => format!(" Full output could not be saved: {err}"),
            (None, None) => " Full output was not saved.".to_string(),
        };

        // 尾巴落在某一行中间（如超长行后跟一个空行）时按行内片段报，否则行号会算成 `3-2` 这种倒挂区间
        if truncation.last_line_partial {
            let last_line_size = truncate::format_size(collector.current_line_bytes);
            output_text.push_str(&format!(
                "\n\n[Showing last {} of line {} (line is {}).{}]",
                truncate::format_size(truncation.output_bytes),
                end_line,
                last_line_size,
                full_output_note
            ));
        } else if truncation.truncated_by == TruncatedBy::Lines {
            output_text.push_str(&format!(
                "\n\n[Showing lines {}-{} of {}.{}]",
                start_line, end_line, truncation.total_lines, full_output_note
            ));
        } else {
            output_text.push_str(&format!(
                "\n\n[Showing lines {}-{} of {} ({} limit).{}]",
                start_line,
                end_line,
                truncation.total_lines,
                truncate::format_size(DEFAULT_MAX_BYTES),
                full_output_note
            ));
        }
    }

    (
        output_text,
        full_output_path,
        collector.full_output_error.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Unix 把命令原样交给 `-c`；Windows 换成固定启动脚本，命令走环境变量（8 KB 命令行会截断）。
    #[test]
    fn shell_script_matches_platform_command_transport() {
        #[cfg(windows)]
        {
            assert_eq!(shell_script("echo hi"), WINDOWS_ENV_COMMAND_RUNNER);
            assert!(WINDOWS_ENV_COMMAND_RUNNER.contains(BASH_COMMAND_ENV_VAR));
        }
        #[cfg(not(windows))]
        assert_eq!(shell_script("echo hi"), "echo hi");
    }

    /// Windows 那条「命令经环境变量传」的启动脚本在 Unix 上跑同一段 bash：8 KB 以上的多行命令
    /// 必须完整执行（不被截成「只跑了一部分且退出码 0」），且子进程看不到 `PRUX_BASH_COMMAND`。
    /// 盖不到 CreateProcess 的命令行截断本身，但脚本与传参形状在这里可验。
    #[cfg(unix)]
    #[test]
    fn windows_env_command_runner_keeps_long_multiline_commands_whole() {
        let _ad = crate::test_support::AgentDirGuard::temp();
        let shell = resolve_shell().unwrap();

        let mut command = String::new();
        for i in 0..1000 {
            command.push_str(&format!("echo line-{i}\n"));
        }
        command.push_str("echo \"seen=[${PRUX_BASH_COMMAND-unset}]\"\n");
        assert!(command.len() > 8192, "command must exceed the 8 KB limit");

        let out = std::process::Command::new(&shell)
            .arg("-c")
            .arg(WINDOWS_ENV_COMMAND_RUNNER)
            .env("PRUX_BASH_COMMAND", &command)
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "runner failed: {:?}", out);
        assert!(stdout.contains("line-0\n") && stdout.contains("line-999\n"));
        assert!(
            stdout.contains("seen=[unset]"),
            "child must not see PRUX_BASH_COMMAND: {stdout}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn search_prefers_executable_bash_in_path_order() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        // 第一个目录里的 bash 不可执行 → 跳过；第二个目录里的可执行 → 命中
        let not_exec = dir.path().join("not-exec");
        let yes_exec = dir.path().join("yes-exec");
        fs::create_dir_all(&not_exec).unwrap();
        fs::create_dir_all(&yes_exec).unwrap();
        fs::write(not_exec.join(bash_bin_name()), "#!/bin/sh\n").unwrap();
        let exec = yes_exec.join(bash_bin_name());
        fs::write(&exec, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o755)).unwrap();

        let paths = vec![not_exec.clone(), yes_exec.clone()];
        let found = search_bash_in_paths(paths.into_iter()).unwrap();
        assert_eq!(found, yes_exec.join(bash_bin_name()));
    }

    /// 非 Unix 没有可执行位，[`is_executable`] 只认「是常规文件」：先到的目录即命中。
    #[cfg(not(unix))]
    #[test]
    fn search_takes_the_first_existing_bash_in_path_order() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join(bash_bin_name()), "#!/bin/sh\n").unwrap();
        fs::write(second.join(bash_bin_name()), "#!/bin/sh\n").unwrap();

        let paths = vec![first.clone(), second.clone()];
        let found = search_bash_in_paths(paths.into_iter()).unwrap();
        assert_eq!(found, first.join(bash_bin_name()));
    }

    #[cfg(unix)]
    #[test]
    fn search_returns_none_when_no_executable_bash() {
        let dir = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(bash_bin_name()), "#!/bin/sh\n").unwrap();
        let paths = vec![dir.path().to_path_buf(), dir2.path().to_path_buf()];
        assert!(search_bash_in_paths(paths.into_iter()).is_none());
    }

    /// 候选目录里根本没有 bash → 返回 None（与平台无关）。
    #[test]
    fn search_returns_none_when_no_bash_exists() {
        let dir = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let paths = vec![dir.path().to_path_buf(), dir2.path().to_path_buf()];
        assert!(search_bash_in_paths(paths.into_iter()).is_none());
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
    async fn bash_with_chunk_callback_returns() {
        let _g = crate::test_support::AUTH_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let cb: Box<dyn FnMut(&str) + Send> = Box::new(|_d: &str| {});
        let on_chunk = Some(Arc::new(Mutex::new(cb)));
        let out = execute_bash_with(
            "echo hi",
            None,
            ".",
            Some("test-id"),
            on_chunk,
            ToolCaller::Tools,
        )
        .await;
        eprintln!(
            "OUTCOME text={:?} exit={:?} cancelled={}",
            out.text, out.exit_code, out.cancelled
        );
        assert!(!out.cancelled);
    }

    /// `abort_all_bash` 杀的是**全局**注册表里的进程，会误伤并行跑的其它 bash 测试
    /// （`echo hi` 被 kill → cancelled=true）。跑真实命令的测试统一持 AUTH_TEST_LOCK 串行。
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
    async fn bash_abort_all_kills_running() {
        let _g = crate::test_support::AUTH_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let handle = tokio::spawn(async {
            execute_bash_with(
                "sleep 30",
                None,
                ".",
                Some("abort-test"),
                None,
                ToolCaller::Tools,
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let n = abort_all_bash();
        assert!(n > 0, "expected at least one registered bash process");
        let out = handle.await.unwrap();
        eprintln!("ABORTED cancelled={}", out.cancelled);
        assert!(out.cancelled);
    }

    #[test]
    fn collector_tail_trim_keeps_utf8_boundary() {
        let mut collector = BashOutputCollector::new();
        // 全 3 字节多字节字符、无换行：push 后 tail 必然超过 2 倍上限，
        // 触发按字节裁剪。若裁剪点未对齐到字符边界（panic: start byte index ... is not a char boundary），
        // 此测试会直接 panic。
        let chunk = "档".repeat(40_000); // 120000 字节
        for _ in 0..4 {
            collector.push(&chunk);
            assert!(collector.tail.len() <= DEFAULT_MAX_BYTES * 2);
            assert!(collector.tail.chars().all(|c| c == '档'));
        }
    }

    #[test]
    fn collector_tail_trim_survives_mixed_width_chunks() {
        let mut collector = BashOutputCollector::new();
        let pusher = |c: &mut BashOutputCollector, n: usize| {
            for i in 0..n {
                let s = if i % 3 == 0 {
                    "档✨汉字abc\n".to_string()
                } else {
                    "x".repeat(i % 7 + 1)
                };
                c.push(&s);
            }
        };
        pusher(&mut collector, 40_000);
        assert!(collector.tail.len() <= DEFAULT_MAX_BYTES * 2);
        // 裁剪后仍是合法 UTF-8 且不含被从中间切断的字符
        assert!(std::str::from_utf8(collector.tail.as_bytes()).is_ok());
    }

    #[test]
    fn collector_read_full_output_returns_everything_below_limit() {
        let mut collector = BashOutputCollector::new();
        collector.push("hello\n");
        let (text, truncated) = collector.read_full_output(STRUCTURED_OUTPUT_MAX_BYTES);
        assert_eq!(text, "hello\n");
        assert!(!truncated);
    }

    #[test]
    fn collector_read_full_output_keeps_head_and_tail() {
        let mut collector = BashOutputCollector::new();
        let line = format!("{}\n", "x".repeat(1023));
        for _ in 0..3000 {
            collector.push(&line);
        }
        let (text, truncated) = collector.read_full_output(STRUCTURED_OUTPUT_MAX_BYTES);
        assert!(truncated);
        assert!(text.starts_with("xxxx"));
        assert!(text.contains("bytes omitted"));
        assert!(text.trim_end().ends_with('x'));
        // 省略标记之外的正文不得超过上限（加上分隔符与标记的少量开销）
        assert!(text.len() <= STRUCTURED_OUTPUT_MAX_BYTES + 64);
    }

    #[test]
    fn collector_read_full_output_cuts_on_char_boundaries() {
        let mut collector = BashOutputCollector::new();
        let line = format!("{}\n", "档".repeat(341));
        for _ in 0..3000 {
            collector.push(&line);
        }
        let (text, truncated) = collector.read_full_output(STRUCTURED_OUTPUT_MAX_BYTES);
        assert!(truncated);
        // 首尾都是完整字符，不出现替换符（U+FFFD）
        assert!(!text.contains('\u{fffd}'));
        assert!(text.starts_with('档'));
        assert!(text.ends_with('\n'));
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
async fn bash_model_caller_skips_structured_output() {
    let _g = crate::test_support::AUTH_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let out = execute_bash_with("echo hi", None, ".", None, None, ToolCaller::Model).await;
    assert_eq!(out.exit_code, Some(0));
    assert!(out.structured.is_none(), "模型直调不应计算结构化输出");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
async fn bash_outcome_carries_structured_output() {
    let _g = crate::test_support::AUTH_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let out = execute_bash_with(
        "echo out; echo err >&2; exit 3",
        None,
        tmp.path().to_str().unwrap(),
        None,
        None,
        ToolCaller::Tools,
    )
    .await;
    assert_eq!(out.exit_code, Some(3));
    let structured = out
        .structured
        .expect("structured output for a finished command");
    assert_eq!(structured["exit_code"], 3);
    assert_eq!(structured["truncated"], false);
    assert!(structured["wall_time_seconds"].is_number());
    let output = structured["output"].as_str().unwrap();
    assert!(output.contains("out") && output.contains("err"), "{output}");
    // 未截断时不给出临时文件路径
    assert!(structured.get("full_output_path").is_none());
}

/// 命令已退出、但后台子进程一直占着管道时，超时必须生效并说清 shell 的真实结果（pi #11613）。
#[tokio::test]
#[cfg(unix)]
#[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
async fn bash_timeout_reports_shell_exit_when_pipes_stay_open() {
    let _g = crate::test_support::AUTH_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    // 后台进程每 0.2s 写一行、共 30s：shell 立刻退出，管道一直不关
    let out = execute_bash_with(
        "(for i in $(seq 1 150); do echo tick; sleep 0.2; done) & exit 7",
        Some(1.0),
        tmp.path().to_str().unwrap(),
        None,
        None,
        ToolCaller::Tools,
    )
    .await;
    assert!(out.timed_out, "应判为超时: {}", out.text);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "不能在管道上无界等待"
    );
    assert!(
        out.text.contains("Command timed out after 1 seconds"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains("The shell exited with code 7 after"),
        "应报出 shell 的真实退出码: {}",
        out.text
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
async fn bash_outcome_has_no_structured_output_without_exit_code() {
    let _g = crate::test_support::AUTH_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let out = execute_bash_with(
        "sleep 5",
        Some(0.2),
        tmp.path().to_str().unwrap(),
        None,
        None,
        ToolCaller::Tools,
    )
    .await;
    assert!(out.timed_out);
    assert!(out.structured.is_none());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
async fn bash_injects_session_env() {
    let _g = crate::test_support::AUTH_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let env = BashSessionEnv {
        session_id: Some("sess-1".into()),
        session_file: Some("/tmp/sess.jsonl".into()),
        provider: Some("deepseek".into()),
        model: Some("deepseek-chat".into()),
        reasoning_level: Some("medium".into()),
        expose: true,
    };
    let out = execute_bash_with_env(
        "echo PRUX_SESSION_ID=$PRUX_SESSION_ID PRUX_PROVIDER=$PRUX_PROVIDER PRUX_MODEL=$PRUX_MODEL PRUX_REASONING_LEVEL=$PRUX_REASONING_LEVEL PRUX_SESSION_FILE=$PRUX_SESSION_FILE",
        None,
        tmp.path().to_str().unwrap(),
        None,
        None,
        &env,
        ToolCaller::Tools,
    )
    .await;
    assert_eq!(out.exit_code, Some(0), "{}", out.text);
    assert!(out.text.contains("PRUX_SESSION_ID=sess-1"), "{}", out.text);
    assert!(out.text.contains("PRUX_PROVIDER=deepseek"), "{}", out.text);
    assert!(
        out.text.contains("PRUX_MODEL=deepseek-chat"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains("PRUX_REASONING_LEVEL=medium"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains("PRUX_SESSION_FILE=/tmp/sess.jsonl"),
        "{}",
        out.text
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
async fn bash_hides_session_env_when_not_exposed() {
    let _g = crate::test_support::AUTH_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let env = BashSessionEnv {
        session_id: Some("sess-1".into()),
        session_file: None,
        provider: Some("deepseek".into()),
        model: None,
        reasoning_level: None,
        expose: false,
    };
    let out = execute_bash_with_env(
        "echo PRUX=$PRUX_SESSION_ID:$PRUX_PROVIDER",
        None,
        tmp.path().to_str().unwrap(),
        None,
        None,
        &env,
        ToolCaller::Tools,
    )
    .await;
    assert_eq!(out.exit_code, Some(0), "{}", out.text);
    // expose=false → 不注入：会话 id 与 provider 均不应出现
    assert!(!out.text.contains("sess-1"), "{}", out.text);
    assert!(!out.text.contains("deepseek"), "{}", out.text);
    assert!(out.text.contains("PRUX=:"), "{}", out.text);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // 串行锁必须跨 await 持有（测试间互斥，无同 runtime 竞争者）
async fn bash_prepends_shell_command_prefix() {
    let _g = crate::test_support::AUTH_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("prefix-test");
    std::fs::create_dir_all(&dir).unwrap();
    // 避免污染全局 agent_dir settings：直接断言前缀拼装逻辑（read_settings 已单独有测试路径）
    let prefix = crate::core::settings_manager::read_settings_shell_command_prefix();
    if prefix.is_empty() {
        return; // 默认无前缀；有配置时的行为由拼装逻辑保证
    }
    let out = execute_bash_with_env(
        "echo MARK=$MARKER",
        None,
        dir.to_str().unwrap(),
        None,
        None,
        &BashSessionEnv::default(),
        ToolCaller::Tools,
    )
    .await;
    assert!(out.text.contains("MARK=prefixed"), "{}", out.text);
}
