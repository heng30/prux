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
//!   自动启动等于让先起来的进程随机抢到它；
//! - **留意问卷**：轮询期间本扩展注册表单宿主，`ask_user_question` 的问卷同时发到聊天（等下一条
//!   回复）和终端覆盖层，**先答的那边算数**：终端答完就收起聊天里那条问卷、`/channels stop` 即
//!   卸掉宿主。回复一行一题（单选写编号或标签，多选用逗号分隔，其余文本按自由作答），`/cancel` 弃答。
//! - **认几条命令**：`/help`（列命令，`/channels start` 之后也会主动发一遍）、`/stat`（把终端
//!   底栏念回来）、`/new`、`/compact [指令]`；其余 `/xxx` 当普通用户消息进对话（见 [`CHAT_COMMANDS`]）。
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
            ExtensionUiRequest, ForkProjectInfo, FormAnswer, FormQuestion, FormRequest,
            FormResponse, SubcommandDef, ToolExecCtx, UiNotifyLevel, ask_host_text, request_ui,
            set_form_host,
        },
        provider::AgentMessage,
        tools::{ToolError, ToolResult},
    },
    extensions::{
        EXTENSION_FACTORIES, ExtensionFactory, PRIORITY_CHANNELS, command_arg, util::notify_plain,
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
use tokio::sync::{oneshot, watch};

/// 扩展名
const EXT: &str = "channels";
/// 斜杠命令名
const CMD: &str = "channels";
/// `/channels status` 子命令：打印状态（与无参数等价）。
const SUB_STATUS: &str = "status";
/// `/channels start` 子命令：在当前进程内启动轮询
const SUB_START: &str = "start";
/// `/channels stop` 子命令：停掉轮询
const SUB_STOP: &str = "stop";
/// Telegram Bot API 基址
const TELEGRAM_API_BASE: &str = "https://api.telegram.org";

/// 聊天里可用的命令（`/help` 与 `/channels start` 的问候共用这一份）。
const CHAT_COMMANDS: &[(&str, &str)] = &[
    ("/help", "list the commands this chat accepts"),
    ("/stat", "show what the terminal footer currently displays"),
    ("/new", "start a new session"),
    ("/compact [instructions]", "compact the context"),
    (
        "/cancel",
        "decline the questionnaire currently waiting for an answer",
    ),
];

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
    /// 已发到聊天的问卷；`None` = 没有问卷在等作答。
    answering: Option<Answering>,
}

/// 一份发到聊天里的问卷：等下一条来自同一 chat 的消息当答案。
struct Answering {
    /// 问卷发到了哪个 chat（只吃同一 chat 的回复，避免串台）。
    chat: i64,
    /// 答案回传口；发送端被丢弃（`/channels stop`、回合 abort）即视为取消。
    reply: oneshot::Sender<String>,
}

/// 本进程当前是否在长轮询 Telegram（底栏据此显示图标；扩展开关打开但没 `start` 时为 `false`）。
pub fn is_polling() -> bool {
    lock().running.is_some()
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
                    name: SUB_STATUS,
                    description: "Show the current status",
                },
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
    ///
    /// 只在本进程轮询中才动手：扩展启用（settings）不等于在轮询，没 start 时乱推
    /// 会把终端里的一轮发到 `allowedChatIds`，用户既没发起也收不到任何回音。
    fn on_agent_event(&self, event: &Value) {
        if lock().running.is_none() {
            return;
        }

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
        "" | SUB_STATUS => {}
        SUB_START => start(),
        SUB_STOP => stop(),
        other => {
            host.push_message(
                &format!(
                    "Unknown /channels subcommand: {other}. Use `status`, `start`, `stop` or no argument."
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
        notify_plain(
            "channels: no bot token configured (set telegram.botToken or TELEGRAM_BOT_TOKEN)",
            UiNotifyLevel::Warning,
        );
        return;
    };

    // 宿主管的命令线程都在 tokio 运行时上下文里（GUI 的视图线程由 `gui::run` 进入）。
    // 拿不到运行时（单测等）时给出明确提示，别静默不起轮询、把状态留在 `stopped`。
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        notify_plain(
            "channels: no async runtime available to start polling",
            UiNotifyLevel::Warning,
        );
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

    install_form_host();
    // 刚接手的 chat 得知道这个 bridge 认哪些命令。
    if let Some(chat) = chat_target() {
        let hello = format!("channels: polling started for this chat.\n{}", help_text());
        handle.spawn(async move {
            send_text(chat, &hello).await;
        });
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
    st.answering = None; // 丢掉答案槽：前面等作答的那个 future 收到 Err，问卷按取消处理。
    drop(st);

    set_form_host(None); // 交还问卷渲染权（不装宿主时 ask_user_question 退回 TUI 覆盖层）。
}

/// 注册表单宿主：轮询运行期间 `ask_user_question` 的问卷改走聊天。
fn install_form_host() {
    set_form_host(Some(Arc::new(|request: FormRequest| {
        Box::pin(ask(request))
    })));
}

/// 把问卷发到聊天并等一条回复当答案；发送失败、轮询被停、用户 `/cancel` 都返回 `None`。
async fn ask(request: FormRequest) -> Option<FormResponse> {
    let chat = chat_target()?;
    let (tx, rx) = oneshot::channel();
    lock().answering = Some(Answering { chat, reply: tx });
    let _guard = AnswerGuard;

    if !send_text(chat, &render(&request)).await {
        return None;
    }
    let text = rx.await.ok()?;
    if text.trim().eq_ignore_ascii_case("/cancel") {
        return None;
    }
    Some(parse(&request, &text))
}

/// 答案槽的守卫：future 被丢弃（回合 abort / 发送失败）时也要清掉，
/// 否则下一条消息会被当成答案吃掉、正常对话彻底卡住。
struct AnswerGuard;

impl Drop for AnswerGuard {
    /// 清空答案槽（已被 [`deliver_answer`] 取走时是空操作）。
    fn drop(&mut self) {
        lock().answering = None;
    }
}

/// 回复与问卷发到哪个 chat：最近给 bot 发过消息的那个，否则回退白名单首项。
fn chat_target() -> Option<i64> {
    let cfg = config::load();
    lock()
        .last_chat
        .or_else(|| cfg.telegram.allowed_chat_ids.first().copied())
}

/// 问卷 → 聊天正文：先说清回复格式（单选 / 多选），再逐题列编号选项。
fn render(request: &FormRequest) -> String {
    let multi = request.questions.iter().any(|question| question.multi);
    let mut out = String::from("The agent needs a few decisions from you.\n");
    out.push_str(if request.questions.len() > 1 {
        "Reply with one line per question, in order: the option number, its label, or your own text.\n"
    } else {
        "Reply with the option number, its label, or your own text.\n"
    });
    if multi {
        out.push_str(
            "The (multi select) questions accept several picks: separate numbers with commas, e.g. 1, 3.\n",
        );
    }
    out.push_str("/cancel to skip.\n");

    for (index, question) in request.questions.iter().enumerate() {
        out.push_str(&format!(
            "\n{}. {} [{}]\n",
            index + 1,
            question.question,
            if question.multi {
                "multi select"
            } else {
                "single select"
            }
        ));
        for (slot, option) in question.options.iter().enumerate() {
            out.push_str(&format!("  {}) {}", slot + 1, option.label));
            if !option.description.is_empty() {
                out.push_str(&format!(" — {}", option.description));
            }
            if let Some(preview) = option.preview.as_deref() {
                out.push_str(&format!("\n     {}", preview.replace('\n', "\n     ")));
            }
            out.push('\n');
        }
    }
    out
}

/// 聊天回复 → 结构化作答：多题时一行一题，多出来的行算整份问卷的备注。
fn parse(request: &FormRequest, text: &str) -> FormResponse {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let single = request.questions.len() == 1;

    let answers = request
        .questions
        .iter()
        .enumerate()
        .map(|(index, question)| {
            // 只有一题时整条回复都算答案，多行自由作答不会被切碎。
            let line = if single {
                text.trim()
            } else {
                lines.get(index).copied().unwrap_or_default()
            };
            parse_line(question, line)
        })
        .collect();

    FormResponse {
        answers,
        note: if single {
            String::new()
        } else {
            lines
                .get(request.questions.len())
                .copied()
                .unwrap_or_default()
                .to_string()
        },
    }
}

/// 一题的回复：按编号 / 标签认选项，认不出的词并进自由作答。
fn parse_line(question: &FormQuestion, line: &str) -> FormAnswer {
    let mut answer = FormAnswer::default();
    let mut free = Vec::new();

    for token in line
        .split([',', '，', '、', ';'])
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        match pick(question, token) {
            Some(label) if question.multi || answer.picked.is_empty() => answer.picked.push(label),
            _ => free.push(token),
        }
    }

    answer.custom = free.join(", ");
    answer
}

/// 按 1 起的编号或标签（忽略大小写）匹配一个选项，返回它的标签。
fn pick(question: &FormQuestion, token: &str) -> Option<String> {
    if let Ok(index) = token.parse::<usize>()
        && let Some(option) = index.checked_sub(1).and_then(|i| question.options.get(i))
    {
        return Some(option.label.clone());
    }
    question
        .options
        .iter()
        .find(|option| option.label.eq_ignore_ascii_case(token))
        .map(|option| option.label.clone())
}

/// 有问卷在等作答且回复来自提问的那个 chat 时，把它当答案吃掉；返回是否消费。
fn deliver_answer(chat: i64, text: &str) -> bool {
    let mut st = lock();
    if st.answering.as_ref().is_none_or(|a| a.chat != chat) {
        return false;
    }
    let Some(answering) = st.answering.take() else {
        return false;
    };
    _ = answering.reply.send(text.to_string());
    true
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
            notify_plain(
                format!("channels: cannot build HTTP client: {err}"),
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
                    notify_plain(
                        format!("channels: ignoring chat {chat} (add it to allowedChatIds)"),
                        UiNotifyLevel::Warning,
                    );
                }
                continue;
            }

            // 有问卷在等答案时，这条消息就是答案，不再注入成新一轮对话。
            if deliver_answer(chat, text) {
                continue;
            }

            // 斜杠命令在本机执行，不进对话。
            if let Some(reply) = run_command(text).await {
                send_text(chat, &reply).await;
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

/// 聊天里能用的命令。
enum ChatCommand {
    /// `/help`：列出本 chat 认的命令。
    Help,
    /// `/stat`：把终端底栏的内容念回来。
    Stat,
    /// `/new`：开新会话。
    New,
    /// `/compact [指令]`：手动压缩。
    Compact(Option<String>),
}

/// 解析聊天里的斜杠命令；`None` = 不是命令（按普通用户消息进对话）。
fn chat_command(text: &str) -> Option<ChatCommand> {
    let (name, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let arg = arg.trim();
    match name.to_ascii_lowercase().as_str() {
        "/help" => Some(ChatCommand::Help),
        "/stat" => Some(ChatCommand::Stat),
        "/new" => Some(ChatCommand::New),
        "/compact" => Some(ChatCommand::Compact(
            (!arg.is_empty()).then(|| arg.to_string()),
        )),
        _ => None,
    }
}

/// 执行聊天里的斜杠命令；返回回给用户的那句话（`None` = 不是命令）。
async fn run_command(text: &str) -> Option<String> {
    match chat_command(text)? {
        ChatCommand::Help => Some(help_text()),
        ChatCommand::Stat => Some(match footer_snapshot().await {
            Some(snapshot) => snapshot,
            None => "channels: no footer data (the footer is only rendered in the terminal UI)"
                .to_string(),
        }),
        ChatCommand::New => {
            request_ui(ExtensionUiRequest::NewSession);
            Some("New session started.".to_string())
        }
        ChatCommand::Compact(instructions) => {
            request_ui(ExtensionUiRequest::Compact { instructions });
            Some("Compacting the context...".to_string())
        }
    }
}

/// `/help` 与 `/channels start` 问候的正文：一行一条命令。
fn help_text() -> String {
    let mut out = String::from("channels commands:\n");
    for (name, description) in CHAT_COMMANDS {
        out.push_str(&format!("{name} — {description}\n"));
    }
    out.push_str("Anything else is sent to the agent as a user message.");
    out
}

/// 问宿主（TUI）当前底栏的内容；没有宿主认领或超时返回 `None`。
async fn footer_snapshot() -> Option<String> {
    ask_host_text(
        |id| ExtensionUiRequest::FooterSnapshot { id },
        Some(Duration::from_secs(3)),
    )
    .await
}

/// 同一条错误只提示一次，成功一次后才允许再提示（避免每 5 秒刷屏）。
fn report_once(reported: &mut Option<String>, message: String) {
    if reported.as_deref() == Some(message.as_str()) {
        return;
    }
    notify_plain(&message, UiNotifyLevel::Warning);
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
    let Some(chat) = chat_target() else {
        return;
    };
    handle.spawn(async move {
        send_text(chat, &text).await;
    });
}

/// 发一条文本到 chat（按配置截断）；返回是否发送成功，失败已 toast。
async fn send_text(chat: i64, text: &str) -> bool {
    let cfg = config::load();
    let Some(token) = config::resolve_credential(
        cfg.telegram.bot_token.as_deref(),
        cfg.telegram.bot_token_env.as_deref(),
        "TELEGRAM_BOT_TOKEN",
    ) else {
        return false;
    };
    let body = truncate_chars(
        text,
        cfg.telegram.max_reply_chars.max(1),
        Some("\n\n[truncated]"),
        true,
    );
    let Ok(client) = http::build_client_with_options(&http::ClientOptions {
        timeout: Duration::from_secs(cfg.telegram.request_timeout_secs.max(1)),
        user_agent: Some(concat!("prux/", env!("CARGO_PKG_VERSION"))),
        proxy: cfg.telegram.proxy.as_deref(),
        ..Default::default()
    }) else {
        return false;
    };

    let url = format!("{TELEGRAM_API_BASE}/bot{token}/sendMessage");
    match client
        .post(&url)
        .json(&json!({ "chat_id": chat, "text": body }))
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => true,
        Ok(response) => {
            let summary = http::error_summary(response).await;
            notify_plain(
                format!("channels: sendMessage failed: {summary}"),
                UiNotifyLevel::Warning,
            );
            false
        }
        Err(err) => {
            notify_plain(
                format!("channels: sendMessage failed: {err}"),
                UiNotifyLevel::Warning,
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::extensions::FormOption;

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

    /// 子命令面板里 Enter 会执行高亮项：`status` 必须排首位，
    /// 否则 `/channels ` 后随手一回车就把轮询拉起来了。
    #[test]
    fn status_comes_first_so_enter_on_the_panel_is_harmless() {
        let subs = Channels.commands().remove(0).subcommands;
        assert_eq!(subs[0].name, SUB_STATUS);
        assert!(subs.iter().any(|s| s.name == SUB_START));
    }

    /// 一轮结算后 pending_reply 必须被取走，不能重复发送。
    #[test]
    fn pending_reply_is_taken_once() {
        let _lock = test_lock();
        {
            let mut st = lock();
            st.running = Some(running_state());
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
            st.running = Some(running_state());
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
        lock().running = Some(running_state());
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

    /// 没轮询时不动聊天：扩展开着也不该把终端里的一轮推到 Telegram。
    #[test]
    fn nothing_is_tracked_without_polling() {
        let _lock = test_lock();
        *lock() = State::default();
        let assistant = AgentMessage {
            role: "assistant".to_string(),
            ..AgentMessage::user_text("from the model")
        };
        Channels.on_agent_event(&json!({
            "type": "message_end",
            "message": serde_json::to_value(&assistant).unwrap(),
        }));
        assert!(
            lock().pending_reply.is_none(),
            "没 /channels start 就不该记回复"
        );
    }

    /// 测试用的「轮询中」标记：只关心 `running` 这一位。
    fn running_state() -> Running {
        Running {
            shutdown: watch::channel(false).0,
        }
    }

    /// 聊天里的问卷开头要说清回复格式：单选写一个，多选逗号分隔。
    #[test]
    fn render_explains_the_reply_format() {
        let both = render(&form(&[
            ("Which?", false, &["a", "b"]),
            ("Also?", true, &["x", "y"]),
        ]));
        assert!(both.contains("one line per question"), "{both}");
        assert!(both.contains("separate numbers with commas"), "{both}");
        assert!(both.contains("1. Which? [single select]"), "{both}");
        assert!(both.contains("2. Also? [multi select]"), "{both}");
        assert!(both.contains("/cancel to skip"), "{both}");

        let single = render(&form(&[("Which?", false, &["a", "b"])]));
        assert!(single.contains("Reply with the option number"), "{single}");
        assert!(
            !single.contains("multi select"),
            "没多选就别提多选：{single}"
        );
    }

    /// 一题一问：编号、标签、自由作答都能落到作答里。
    #[test]
    fn parse_picks_by_index_label_or_free_text() {
        let request = form(&[("Which DB?", false, &["Postgres", "SQLite"])]);

        let by_index = parse(&request, "2");
        assert_eq!(by_index.answers[0].picked, vec!["SQLite"]);

        let by_label = parse(&request, "postgres");
        assert_eq!(by_label.answers[0].picked, vec!["Postgres"]);

        let free = parse(&request, "DuckDB please");
        assert!(free.answers[0].picked.is_empty());
        assert_eq!(free.answers[0].custom, "DuckDB please");
    }

    /// 多题一行一题；多选按逗号拆；多出来的行算整份问卷的备注。
    #[test]
    fn parse_splits_lines_and_multi_select() {
        let request = form(&[("Which?", true, &["a", "b"]), ("Why?", false, &["x", "y"])]);

        let response = parse(&request, "1, b\nx\nbecause\n");
        assert_eq!(response.answers[0].picked, vec!["a", "b"]);
        assert_eq!(response.answers[1].picked, vec!["x"]);
        assert_eq!(response.note, "because");
    }

    /// 聊天里的命令只认那几条，且不做前缀匹配。
    #[test]
    fn chat_commands_are_limited_to_the_listed_ones() {
        assert!(matches!(chat_command("/help"), Some(ChatCommand::Help)));
        assert!(matches!(chat_command("/stat"), Some(ChatCommand::Stat)));
        assert!(matches!(chat_command("/new"), Some(ChatCommand::New)));
        assert!(matches!(
            chat_command("/compact"),
            Some(ChatCommand::Compact(None))
        ));
        assert!(matches!(
            chat_command("/compact focus on api changes"),
            Some(ChatCommand::Compact(Some(text))) if text == "focus on api changes"
        ));
        assert!(chat_command("/quit").is_none());
        assert!(chat_command("/newer").is_none(), "不做前缀匹配");
    }

    /// `/help` 与 `/channels start` 的问候必须列全命令。
    #[test]
    fn help_text_lists_every_command() {
        let help = help_text();
        for (name, _) in CHAT_COMMANDS {
            assert!(help.contains(name), "{name} 没出现在 help 里：{help}");
        }
    }

    /// 只有提问的那个 chat 的回复才是答案，别人发的消息照旧注入对话。
    #[test]
    fn answers_only_come_from_the_asking_chat() {
        let _lock = test_lock();
        *lock() = State::default();
        let (tx, mut rx) = oneshot::channel();
        lock().answering = Some(Answering { chat: 7, reply: tx });

        assert!(!deliver_answer(8, "from someone else"));
        assert!(deliver_answer(7, "1"));
        assert_eq!(rx.try_recv().ok().as_deref(), Some("1"));
        assert!(!deliver_answer(7, "second message"));
        *lock() = State::default();
    }

    /// 构造一份问卷（每题只给标签，描述/预览留空）。
    fn form(questions: &[(&str, bool, &[&str])]) -> FormRequest {
        FormRequest {
            message: String::new(),
            questions: questions
                .iter()
                .map(|(question, multi, labels)| FormQuestion {
                    question: question.to_string(),
                    header: "H".to_string(),
                    multi: *multi,
                    options: labels
                        .iter()
                        .map(|label| FormOption {
                            label: label.to_string(),
                            description: String::new(),
                            preview: None,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// 状态是进程级单例，触碰它的测试必须串行。
    fn test_lock() -> MutexGuard<'static, ()> {
        /// 串行化触碰扩展状态的测试。
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
}
