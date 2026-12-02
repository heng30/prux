//! `channels` 扩展：把 Telegram 变成 prux 的第二个入口。
//!
//! **问题**：prux 只能从它自己的 TUI / GUI / RPC 驱动。人在手机上时想给同一个 agent
//! 派活，得先开电脑。
//!
//! **本扩展**：用 Telegram Bot 的长轮询收消息，把每条消息作为**用户消息**注入当前会话
//! （空闲时起一轮、忙碌时并进 steer 注入箱，与手打输入走同一条路），再把模型这轮的
//! 回复发回发起对话的那个 chat。模型、工具、会话历史与在终端里用完全一致。
//!
//! 边界：
//! - **单会话**：注入的是**当前会话**。prux 的会话切换是 TUI 语义，本扩展不另建会话；
//! - **白名单**：只应答 `allowedChatIds` 里的 chat（`allowAllChats` 显式放开）。
//!   未授权的 chat 一律不回——回了就等于对外确认「这个 bot 是活的」；
//! - **只回最后一次**：一轮可能产生多条 assistant 消息（工具调用之间），
//!   只在整轮 settle 时把**最后一条**的文本发回去，不逐条刷屏。
//!   收件人是最近给 bot 发过消息的 chat，还没人发过就取 `allowedChatIds` 首项
//!   （否则电脑端发起的一轮从一开始就无处可发）；
//! - **默认不启用，且不自动连网**：需要用户自己建 bot、填 token，再在要接管的那个进程里
//!   `/channels start`。同一个 bot token 只能被一个进程长轮询（第二个进程会撞 409），
//!   自动启动等于让先起来的进程随机抢到它。
//!
//! 配置在 `agent_dir()/extensions/channels.json`：
//!
//! ```json
//! {
//!   "telegram": {
//!     "botToken": "$TELEGRAM_BOT_TOKEN",
//!     "allowedChatIds": [123456789],
//!     "allowAllChats": false,
//!     "maxReplyChars": 3500,
//!     "pollTimeoutSecs": 25,
//!     "requestTimeoutSecs": 30,
//!     "proxy": "socks5h://127.0.0.1:1084"
//!   }
//! }
//! ```
//!
//! `botToken` 支持 `$ENV_VAR` 间接引用（见 [`resolve_credential`]）；`proxy` 设置后覆盖环境变量代理。

mod config;

use crate::{
    core::{
        extensions::{
            CommandHost, Extension, ExtensionCommand, ExtensionHook, ExtensionMode, ExtensionTool,
            ExtensionUiRequest, ForkProjectInfo, SubcommandDef, ToolExecCtx, UiNotifyLevel,
            request_ui,
        },
        provider::AgentMessage,
        tools::{ToolError, ToolResult},
    },
    extensions::{
        EXTENSION_FACTORIES, ExtensionFactory, PRIORITY_CHANNELS, command_arg, util::notify_toast,
    },
    modes::tui::handlers::register_host_command,
    utils::{http, truncate::truncate_chars},
};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::Duration,
};
use tokio::sync::watch;

/// 扩展名
const EXT: &str = "channels";
/// 斜杠命令名
const CMD: &str = "channels";
/// `/channels start` 子命令：在当前进程内启动轮询
const SUB_START: &str = "start";
/// `/channels stop` 子命令：停掉轮询
const SUB_STOP: &str = "stop";
/// Telegram Bot API 基址
const TELEGRAM_API_BASE: &str = "https://api.telegram.org";

/// 自声明工厂：linkme 分布式切片。
#[linkme::distributed_slice(EXTENSION_FACTORIES)]
static CHANNELS_FACTORY: ExtensionFactory = ExtensionFactory {
    priority: PRIORITY_CHANNELS,
    make: || -> Arc<dyn Extension> { Arc::new(Channels) },
};

/// 一次运行中的轮询：置位 `shutdown` 即退出。
struct Running {
    /// 关停信号；`true` = 退出轮询。
    shutdown: watch::Sender<bool>,
}

/// 扩展状态（进程内单例）。
#[derive(Default)]
struct State {
    /// 当前轮询；`None` = 没在跑。
    running: Option<Running>,
    /// 最近一次收到消息的 chat；回复时用它决定发回哪里。
    last_chat: Option<i64>,
    /// 本轮最后一条 assistant 的正文，settle 时发回去。
    pending_reply: Option<String>,
}

/// 取状态锁。
fn lock() -> MutexGuard<'static, State> {
    /// 进程级状态。
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Telegram 通道扩展。
pub struct Channels;

impl Extension for Channels {
    /// 返回固定扩展名 `channels`。
    fn name(&self) -> &str {
        EXT
    }

    /// `/extension` 面板展示的一句话描述。
    fn description(&self) -> &str {
        "Telegram bridge: answer messages from a bot chat in the current session, and send the reply back"
    }

    /// 声明移植来源，供 `/extension` 面板展示。
    fn fork_project(&self) -> Option<ForkProjectInfo> {
        Some(ForkProjectInfo {
            plugin_name: "astrcode".to_string(),
            plugin_version: "0.1.0".to_string(),
            url: "https://github.com/whatevertogo/astrcode".to_string(),
        })
    }

    /// 默认关闭：需要用户自己建 bot 并填 token。
    fn default_enabled(&self) -> bool {
        false
    }

    /// 仅在 Dev / Creator 模式下可用。
    fn modes(&self) -> Vec<ExtensionMode> {
        vec![ExtensionMode::Dev, ExtensionMode::Creator]
    }

    /// 本扩展不向模型暴露工具：它是一个入口，不是一组能力。
    fn tools(&self) -> Vec<ExtensionTool> {
        Vec::new()
    }

    /// 声明 `/channels` 命令（打印状态，`start` / `stop` 控制轮询）。
    fn commands(&self) -> Vec<ExtensionCommand> {
        vec![ExtensionCommand {
            name: CMD.to_string(),
            description: "/channels shows the Telegram bridge status".to_string(),
            // handler 只读扩展状态与配置、不锁 agent，忙碌时可安全执行。
            busy_safe: true,
            subcommands: vec![
                SubcommandDef {
                    name: SUB_START,
                    description: "Start polling in this process",
                },
                SubcommandDef {
                    name: SUB_STOP,
                    description: "Stop polling",
                },
            ],
        }]
    }

    /// 接线 `/channels` 执行入口（命令的「存在性」由已启用扩展的 [`Self::commands`] 声明）。
    fn on_registered(&self) {
        register_host_command(EXT, CMD, command_channels);
    }

    /// 需要 agent 事件流：`message_end` 抓回复、`agent_settled` 发回去。
    fn hooks(&self) -> Vec<ExtensionHook> {
        vec![ExtensionHook::AgentEvent]
    }

    /// 启用只准备配置文件，禁用即停轮询。
    ///
    /// 启用**不**自动开始轮询：同一个 bot 只能被一个进程长轮询，自动启动会让
    /// 先起来的那个进程抢到它，而这往往不是你要的那个。启动靠 `/channels start`。
    fn on_enabled_changed(&self, enabled: bool) {
        if enabled {
            config::ensure_file();
        } else {
            stop();
        }
    }

    /// 按事件类型分发：记本轮最后一条 assistant 的正文，整轮结算时发回 Telegram。
    fn on_agent_event(&self, event: &Value) {
        match event.get("type").and_then(Value::as_str) {
            Some("message_end") => {
                let Some(raw) = event.get("message") else {
                    return;
                };
                let Ok(msg) = serde_json::from_value::<AgentMessage>(raw.clone()) else {
                    return;
                };
                if msg.role != "assistant" {
                    return;
                }
                let text = msg.text();
                if text.trim().is_empty() {
                    return;
                }
                lock().pending_reply = Some(text);
            }
            Some("agent_settled") => {
                // 被中断的一轮不回复：半截回答发出去比不回更糟。
                if event.get("aborted").and_then(Value::as_bool) == Some(true) {
                    lock().pending_reply = None;
                    return;
                }
                let text = {
                    let mut st = lock();
                    st.pending_reply.take()
                };
                match text {
                    Some(text) if !text.trim().is_empty() => spawn_reply(text),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// 工具面无内容，恒报未知工具。
    fn execute_tool_async(
        &self,
        name: String,
        _args: Value,
        _ctx: ToolExecCtx,
    ) -> BoxFuture<'static, Result<ToolResult, ToolError>> {
        Box::pin(async move { Err(ToolError(format!("extension {EXT}: unknown tool: {name}"))) })
    }
}

/// `/channels [start|stop]`：控制轮询并把当前状态写进聊天区（不锁 agent）。
fn command_channels(host: &mut dyn CommandHost, raw: &str) -> bool {
    match command_arg(raw) {
        "" => {}
        SUB_START => start(),
        SUB_STOP => stop(),
        other => {
            host.push_message(
                &format!(
                    "Unknown /channels subcommand: {other}. Use `start`, `stop` or no argument."
                ),
                UiNotifyLevel::Warning,
            );
            return false;
        }
    }

    let cfg = config::load();
    let running = lock().running.is_some();
    let state = if running { "running" } else { "stopped" };
    let token = match config::resolve_credential(
        cfg.telegram.bot_token.as_deref(),
        cfg.telegram.bot_token_env.as_deref(),
        "TELEGRAM_BOT_TOKEN",
    ) {
        Some(_) => "configured",
        None => "missing",
    };
    let who = if cfg.telegram.allow_all_chats {
        "any chat (allowAllChats)".to_string()
    } else if cfg.telegram.allowed_chat_ids.is_empty() {
        "nobody (allowedChatIds is empty)".to_string()
    } else {
        format!("{} chat(s)", cfg.telegram.allowed_chat_ids.len())
    };
    host.push_message(
        &format!("channels: {state} · token {token} · replies to {who}"),
        UiNotifyLevel::Info,
    );
    false
}

/// 按配置启动轮询；已在跑或配置不全时什么都不做。
fn start() {
    let cfg = config::load();
    let Some(token) = config::resolve_credential(
        cfg.telegram.bot_token.as_deref(),
        cfg.telegram.bot_token_env.as_deref(),
        "TELEGRAM_BOT_TOKEN",
    ) else {
        notify_toast(
            "channels: no bot token configured (set telegram.botToken or TELEGRAM_BOT_TOKEN)",
            UiNotifyLevel::Warning,
        );
        return;
    };

    // 没有 tokio 运行时（单测 / 非交互启动早期）就别起后台任务。
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };

    let (tx, rx) = watch::channel(false);
    {
        let mut st = lock();
        if st.running.is_some() {
            return;
        }
        st.running = Some(Running { shutdown: tx });
    }

    handle.spawn(poll_loop(token, cfg, rx));
}

/// 停掉轮询。
fn stop() {
    let running = lock().running.take();
    if let Some(running) = running {
        _ = running.shutdown.send(true);
    }
    let mut st = lock();
    st.last_chat = None;
    st.pending_reply = None;
}

/// 长轮询主循环：拉更新 → 注入消息；收到关停信号即退出。
async fn poll_loop(
    token: String,
    initial: config::ChannelsConfig,
    mut shutdown: watch::Receiver<bool>,
) {
    // 白名单每轮重读，改完即时生效（见循环内 `config::load`）。
    let client = match http::build_client_with_options(&http::ClientOptions {
        timeout: Duration::from_secs(initial.telegram.request_timeout_secs.max(1)),
        user_agent: Some(concat!("prux/", env!("CARGO_PKG_VERSION"))),
        proxy: initial.telegram.proxy.as_deref(),
        ..Default::default()
    }) {
        Ok(client) => client,
        Err(err) => {
            notify_toast(
                &format!("channels: cannot build HTTP client: {err}"),
                UiNotifyLevel::Error,
            );
            return;
        }
    };

    let mut offset: i64 = 0;
    let mut reported: Option<String> = None;
    // 已提示过「不在白名单」的 chat，只提示一次；加进白名单后自然不再走这条分支。
    let mut denied: Vec<i64> = Vec::new();

    loop {
        if *shutdown.borrow() {
            return;
        }

        // 白名单每轮重读：手工改 channels.json 不该要求重启进程。
        let cfg = config::load();

        let url = format!(
            "{TELEGRAM_API_BASE}/bot{token}/getUpdates?timeout={}&offset={offset}",
            cfg.telegram.poll_timeout_secs.max(1)
        );

        let request = client.get(&url).send();
        let result = tokio::select! {
            _ = shutdown.changed() => return,
            result = request => result,
        };

        let updates = match result {
            Ok(response) if response.status().is_success() => {
                reported = None;
                match response.json::<Value>().await {
                    Ok(body) => body
                        .get("result")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                    Err(err) => {
                        report_once(&mut reported, format!("channels: invalid response: {err}"));
                        continue;
                    }
                }
            }
            Ok(response) => {
                let summary = http::error_summary(response).await;
                report_once(&mut reported, format!("channels: {summary}"));
                // 出错后别打转：等一会儿再试。
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
            Err(err) => {
                report_once(&mut reported, format!("channels: request failed: {err}"));
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };

        for update in updates {
            let Some(update_id) = update.get("update_id").and_then(Value::as_i64) else {
                continue;
            };
            offset = update_id + 1;

            let Some(message) = update.get("message") else {
                continue;
            };
            let Some(chat) = message
                .get("chat")
                .and_then(|c| c.get("id"))
                .and_then(Value::as_i64)
            else {
                continue;
            };
            let Some(text) = message.get("text").and_then(Value::as_str) else {
                continue;
            };
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            if !cfg.telegram.permits(chat) {
                // 未授权的 chat 一律不回：回了就等于对外确认这个 bot 是活的。
                // 但要在本机提示一次，否则「消息没反应」无从查起。
                if !denied.contains(&chat) {
                    denied.push(chat);
                    notify_toast(
                        &format!("channels: ignoring chat {chat} (add it to allowedChatIds)"),
                        UiNotifyLevel::Warning,
                    );
                }
                continue;
            }

            {
                let mut st = lock();
                st.last_chat = Some(chat);
                st.pending_reply = None;
            }
            request_ui(ExtensionUiRequest::Continuation {
                message: Box::new(AgentMessage::user_text(text)),
            });
        }
    }
}

/// 同一条错误只提示一次，成功一次后才允许再提示（避免每 5 秒刷屏）。
fn report_once(reported: &mut Option<String>, message: String) {
    if reported.as_deref() == Some(message.as_str()) {
        return;
    }
    notify_toast(&message, UiNotifyLevel::Warning);
    *reported = Some(message);
}

/// 把回复发回 Telegram；没有运行时不发。
///
/// 目标 chat：优先取最近给 bot 发过消息的那个，否则回退白名单首项——
/// 否则电脑端发起的一轮从一开始就无处可发（bot 没人写过话时永远不推）。
fn spawn_reply(text: String) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let cfg = config::load();
    let Some(chat) = lock()
        .last_chat
        .or_else(|| cfg.telegram.allowed_chat_ids.first().copied())
    else {
        return;
    };
    let Some(token) = config::resolve_credential(
        cfg.telegram.bot_token.as_deref(),
        cfg.telegram.bot_token_env.as_deref(),
        "TELEGRAM_BOT_TOKEN",
    ) else {
        return;
    };
    let body = truncate_chars(
        &text,
        cfg.telegram.max_reply_chars.max(1),
        Some("\n\n[truncated]"),
        true,
    );

    handle.spawn(async move {
        let Ok(client) = http::build_client_with_options(&http::ClientOptions {
            timeout: Duration::from_secs(cfg.telegram.request_timeout_secs.max(1)),
            user_agent: Some(concat!("prux/", env!("CARGO_PKG_VERSION"))),
            proxy: cfg.telegram.proxy.as_deref(),
            ..Default::default()
        }) else {
            return;
        };
        let url = format!("{TELEGRAM_API_BASE}/bot{token}/sendMessage");
        let sent = client
            .post(&url)
            .json(&json!({ "chat_id": chat, "text": body }))
            .send()
            .await;
        if let Ok(response) = sent
            && !response.status().is_success()
        {
            let summary = http::error_summary(response).await;
            notify_toast(
                &format!("channels: sendMessage failed: {summary}"),
                UiNotifyLevel::Warning,
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 白名单判定：空名单 + 未放开 = 谁都不答；放开 = 谁都可以。
    #[test]
    fn permits_honours_the_allow_list() {
        let mut tg = config::TelegramChannelConfig::default();
        assert!(!tg.permits(42), "空名单默认谁都不答");

        tg.allowed_chat_ids = vec![42];
        assert!(tg.permits(42));
        assert!(!tg.permits(43), "名单外的 chat 不能答");

        tg.allow_all_chats = true;
        assert!(tg.permits(43), "allowAllChats 放开一切");
    }

    /// 一轮结算后 pending_reply 必须被取走，不能重复发送。
    #[test]
    fn pending_reply_is_taken_once() {
        let _lock = test_lock();
        {
            let mut st = lock();
            st.pending_reply = Some("hello".to_string());
            st.last_chat = Some(7);
        }
        let ext = Channels;
        ext.on_agent_event(&json!({ "type": "agent_settled" }));
        assert!(lock().pending_reply.is_none(), "回复应被取走");
    }

    /// 被中断的一轮不回复。
    #[test]
    fn aborted_turn_drops_the_reply() {
        let _lock = test_lock();
        {
            let mut st = lock();
            st.pending_reply = Some("half an answer".to_string());
            st.last_chat = Some(7);
        }
        let ext = Channels;
        ext.on_agent_event(&json!({ "type": "agent_settled", "aborted": true }));
        assert!(lock().pending_reply.is_none());
    }

    /// 只有 assistant 的 message_end 才记回复，user 消息不覆盖。
    #[test]
    fn only_assistant_messages_are_tracked() {
        let _lock = test_lock();
        *lock() = State::default();
        let ext = Channels;

        let assistant = AgentMessage {
            role: "assistant".to_string(),
            ..AgentMessage::user_text("from the model")
        };
        ext.on_agent_event(&json!({
            "type": "message_end",
            "message": serde_json::to_value(&assistant).unwrap(),
        }));
        assert_eq!(lock().pending_reply.as_deref(), Some("from the model"));

        let user = AgentMessage::user_text("from the human");
        ext.on_agent_event(&json!({
            "type": "message_end",
            "message": serde_json::to_value(&user).unwrap(),
        }));
        assert_eq!(
            lock().pending_reply.as_deref(),
            Some("from the model"),
            "user 消息不该覆盖待发回复"
        );
        *lock() = State::default();
    }

    /// 状态是进程级单例，触碰它的测试必须串行。
    fn test_lock() -> MutexGuard<'static, ()> {
        /// 串行化触碰扩展状态的测试。
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
}
