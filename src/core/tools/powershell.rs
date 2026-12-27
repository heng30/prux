//! powershell 工具（仅 Windows 启用）。

use crate::{
    core::tools::{
        OnChunkCallback,
        bash::{
            BashOutcome, BashOutputCollector, BashStructuredOutput, STRUCTURED_OUTPUT_MAX_BYTES,
            append_status,
        },
        index::{ToolCaller, ToolError, ToolResult},
    },
    utils::{
        paths,
        process::{HideConsole, kill_process_tree},
        truncate::{self, DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES},
    },
};
use serde_json::json;
use std::{
    path::PathBuf,
    process::Stdio,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt, process::Command};

/// powershell 解析顺序：`PATH` 上的 `pwsh` → `%ProgramFiles%\PowerShell\7\pwsh.exe`
/// → `PATH` 上的 `powershell` → `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`。
///
/// 后两级是为了“装了但没加 PATH”的机器：安装目录可能在任意盘、也可能不在 PATH 上。
pub fn find_powershell() -> Option<PathBuf> {
    static CACHE: OnceLock<std::sync::Mutex<Option<PathBuf>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(search_powershell()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = guard.as_ref()
        && path.is_file()
    {
        return Some(path.clone());
    }
    *guard = search_powershell();
    guard.clone()
}

/// 在 PATH / ProgramFiles / SystemRoot 中搜索 PowerShell 可执行文件。
fn search_powershell() -> Option<PathBuf> {
    let exe = |name: &str| {
        if cfg!(windows) {
            format!("{}.exe", name)
        } else {
            name.to_string()
        }
    };

    if let Some(found) = paths::find_in_path("pwsh") {
        return Some(found);
    }

    if let Some(found) = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .map(|dir| dir.join("PowerShell").join("7").join(exe("pwsh")))
        .filter(|candidate| candidate.is_file())
    {
        return Some(found);
    }

    if let Some(found) = paths::find_in_path("powershell") {
        return Some(found);
    }

    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|dir| {
            dir.join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join(exe("powershell"))
        })
        .filter(|candidate| candidate.is_file())
}

/// 执行 powershell 命令（Windows 语义：-NoProfile -NonInteractive -Command）
pub async fn execute_powershell(
    command: &str,
    timeout: Option<f64>,
    cwd: &str,
    on_chunk: Option<OnChunkCallback>,
    caller: ToolCaller,
) -> BashOutcome {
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

    let ps = match find_powershell() {
        Some(p) => p,
        None => {
            return fail(
                "powershell executable not found: searched $PATH for pwsh and powershell."
                    .to_string(),
            );
        }
    };

    let cwd_path = PathBuf::from(cwd);
    if !cwd_path.exists() {
        return fail(format!(
            "Working directory does not exist: {}\nCannot execute powershell commands.",
            cwd
        ));
    }

    let mut cmd = Command::new(ps);
    if std::env::var_os("POWERSHELL_TELEMETRY_OPTOUT").is_none() {
        cmd.env("POWERSHELL_TELEMETRY_OPTOUT", "1");
    }
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(command)
        .current_dir(&cwd_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .hide_console();

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return fail(format!("Failed to execute command: {}", e)),
    };
    let started_at = Instant::now();
    let pid = child.id().unwrap_or(0);
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut collector = BashOutputCollector::new();

    let mut collect = Box::pin(async {
        let mut bufs: Vec<Box<dyn tokio::io::AsyncRead + Unpin + Send>> = Vec::new();
        if let Some(o) = stdout.take() {
            bufs.push(Box::new(o));
        }
        if let Some(e) = stderr.take() {
            bufs.push(Box::new(e));
        }

        // 每个输出流单独一个读取任务（与 bash 同理：轮流读会在 stdout 写满管道、
        // stderr 无数据但未关闭时互等死锁），经 channel 汇总回本任务顺序收集。
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        for mut b in bufs {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                loop {
                    match b.read(&mut buf).await {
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

        while let Some(text) = rx.recv().await {
            if let Some(cb) = &on_chunk {
                cb.lock().await(&text);
            }

            collector.push(&text);
        }
    });

    let mut timed_out = false;
    // 超时是整段截止点：shell 已退出但后台进程仍占着输出管道时，也要在截止点收尾。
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
                    kill_process_tree(pid);
                    _ = child.wait().await;
                }
            }
        }
        None => status = child.wait().await.ok(),
    }
    let shell_exit = status.as_ref().map(|s| (s.code(), started_at.elapsed()));

    // 管道收尾同样受截止点约束
    match deadline {
        Some(deadline) => {
            if tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), collect.as_mut())
                .await
                .is_err()
            {
                timed_out = true;
                kill_process_tree(pid);
                collect.as_mut().await;
            }
        }
        None => {
            collect.as_mut().await;
        }
    }
    drop(collect);
    let exit_code = status.and_then(|s| s.code());

    // 输出收集：末段 + 截断（复用 bash 收集器的构建逻辑）
    let full = collector
        .full_output
        .as_ref()
        .map(|(_, path)| path.to_string_lossy().to_string());
    let total_lines = collector.completed_lines + if collector.has_open_line { 1 } else { 0 };
    let truncated = total_lines > DEFAULT_MAX_LINES || collector.total_bytes > DEFAULT_MAX_BYTES;
    let mut output_text = if truncated {
        let tail = truncate::truncate_tail(
            &collector.tail,
            (Some(DEFAULT_MAX_LINES), Some(DEFAULT_MAX_BYTES)),
        );
        let mut t = tail.content;
        t.push_str(&format!(
            "\n\n[Output truncated: showing last {} lines / {}KB]",
            DEFAULT_MAX_LINES,
            DEFAULT_MAX_BYTES / 1024
        ));
        t
    } else {
        collector.tail.clone()
    };

    let cancelled = false;
    if timed_out {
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

    let wall_time_seconds = (started_at.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let structured = match (caller, exit_code) {
        (ToolCaller::Tools, Some(code)) => {
            let (full, over_limit) = collector.read_full_output(STRUCTURED_OUTPUT_MAX_BYTES);
            Some(json!(BashStructuredOutput {
                output: full.clone(),
                truncated: over_limit,
                full_output_path: if over_limit { Some(full) } else { None },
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
        full_output_path: full,
        full_output_error: collector.full_output_error.clone(),
        structured,
    }
}

/// execute_powershell 的 ToolResult 包装（非零退出/超时 → 错误结果）
pub async fn execute_powershell_result(
    command: &str,
    timeout: Option<f64>,
    cwd: &str,
    on_chunk: Option<OnChunkCallback>,
) -> Result<ToolResult, ToolError> {
    let out = execute_powershell(command, timeout, cwd, on_chunk, ToolCaller::Tools).await;
    if out.cancelled || out.timed_out {
        return Err(ToolError(out.text));
    }
    let mut result = if out.exit_code.is_some_and(|c| c != 0) {
        ToolResult::error(out.text)
    } else {
        ToolResult::text(out.text)
    };
    result.structured_content = out.structured;
    Ok(result)
}
