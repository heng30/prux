//! 启动装配：进程初始化 → 参数解析 → 子命令 → 会话/模型/工具/技能准备 → `Agent`。
//!
//! TUI 与 GUI 两个二进制共用这一段；`bootstrap()` 只负责「把一切准备好」，
//! 运行模式（`modes::tui` / `modes::gui`）由调用方自己分派。

use crate::{
    cli::{
        args::{Args, Command, ParsedArgs, VALID_THINKING_LEVELS},
        auth_command::run_auth_command,
        file_processor::{build_initial_messages, process_file_arguments},
        initial_message::compose_initial_parts,
        list_models::run_list_models,
        project_trust::resolve_trusted,
        session_picker::{find_session_by_id, pick_session, resolve_session_arg},
    },
    core::{
        self,
        agent_session::{Agent, ToolSelection},
        context::{
            discover_append_system_prompt, discover_system_prompt, load_project_context_files,
        },
        crash_log::install_panic_hook,
        diagnostics,
        doc_sync::ensure_docs,
        export_html::export_session_extra,
        model_resolver::{find_model, provider_explicitly_configured, resolve_provider_model},
        model_scope::{self, AvailableModel, ScopedModel},
        prompt_templates::{PromptTemplate, load_prompt_templates},
        provider::AgentMessage,
        session_manager::{
            ContinueRecentResult, OpenSessionResult, Session, SessionRepairPlan,
            default_session_dir,
        },
        settings_manager::{
            DEFAULT_TOOL_NAMES, Settings, agent_dir, read_settings, read_settings_default_tools,
        },
        skills::load_skills,
        tools_manager,
    },
    extensions::{self, skills::bundled_skill_names},
    modes::{
        is_gui_binary,
        tui::{
            self,
            app::{ReloadCtx, RepairAction, SessionRepairRequest, ZombieOperationsRequest},
        },
    },
    utils::paths::{cwd, ensure_home_env, expand_tilde_path, resolve_path, theme_name_from_arg},
};
use std::{
    io::IsTerminal,
    path::{Path, PathBuf},
};

/// 启动装配的结果：运行模式（TUI / GUI）拿到之后即可开跑。
pub struct Startup {
    /// 已按 CLI/settings/会话恢复装配完成的 Agent（模型、工具、技能、系统提示词就绪）。
    pub agent: Agent,
    /// 首条消息（CLI 文本 + `@file` 附件 + stdin 合成）。
    pub initial_messages: Vec<AgentMessage>,
    /// 已发现的提示词模板（`/` 补全用）。
    pub prompt_templates: Vec<PromptTemplate>,
    /// 主题覆盖（`--theme` / settings.theme，已规范化）；None 表示用默认主题。
    pub theme_override: Option<String>,
    /// `--no-themes`：禁用主题文件发现。
    pub no_themes: bool,
    /// `/reload` 重读资源所需的路径与开关。
    pub reload_ctx: ReloadCtx,
    /// `--verbose`：显示完整诊断输出。
    pub verbose: bool,
    /// OSC 7577 的恢复令牌：启动最早期从 `OSC7577_TOKEN` 取走（子进程不再继承）；None = 终端不支持该协议。
    pub program_resume_token: Option<String>,
    /// 启动时键入的限制/资源类参数（`--tools`、`--no-extensions` 等），恢复会话时原样带回。
    pub resume_restrictions: Vec<String>,

    /// `--tui`：GUI 二进制改跑交互 TUI（仅 `gui` feature 且非 Windows 时存在该参数）。
    #[cfg(all(feature = "gui", not(windows)))]
    pub tui: bool,
}

/// 进程初始化 + 启动装配。内部遇到致命错误会打印诊断并直接退出进程。
pub async fn bootstrap() -> Startup {
    // Windows 上把 `HOME` 统一成 `dirs::home_dir()`：PowerShell 不导出它、git bash 导出的是
    // POSIX 形式，不统一就会「换个 shell 换一份配置」。必须在 spawn 线程之前（见 [`ensure_home_env`]）。
    ensure_home_env();

    // `--agent-dir <dir>`：在 clap 之前应用（扩展注册、`bin` 入 PATH、崩溃钩子都先读它）。
    if let Err(message) = Args::apply_agent_dir_arg() {
        eprintln!("Error: {message}");
        std::process::exit(1);
    }

    // OSC 7577：终端给的恢复令牌必须在我们启第一个子进程之前取走，否则子进程会继承它。
    let program_resume_token = tui::program_resume::take_token();
    // 会话恢复时要带回的启动限制参数（同一次扫描：`--` 之后的是消息）。
    let resume_restrictions = Args::resume_restrictions();

    // 进程标记（子进程继承）
    unsafe {
        std::env::set_var("AI_AGENT", "prux");
        std::env::set_var("PRUX_CODING_AGENT", "true");
    }

    // 显式忽略 SIGPIPE：与 Rust 运行时默认一致，这里重申以免被其它库改动。
    //
    // 不能改成 `SigDfl`（默认动作 = 终止进程）：会向子进程 stdin 写数据
    // （MCP / subagent / wl-copy 等），管道对端一旦先退出，写入进程就被 SIGPIPE
    // 直接杀死——不产生 core、不写崩溃日志、会话也不留 interrupted 记录，
    // 表现为「跑到一半无端退出」。写入失败应作为 `io::Error`（EPIPE）在调用侧处理。
    #[cfg(unix)]
    unsafe {
        _ = nix::sys::signal::signal(
            nix::sys::signal::Signal::SIGPIPE,
            nix::sys::signal::SigHandler::SigIgn,
        );
    }

    extensions::register_all(); // 注册扩展（提前：动态 CLI flag 注入需要已启用扩展声明）

    // 保证 `agent_dir/bin` 在 PATH 末尾，让子进程（bash 工具 / MCP / 扩展起的外部命令）
    // 也能按命令名找到安装的 fd、rg；启动时先做一次，之后下载工具无需再改 PATH。
    tools_manager::ensure_bin_in_path();

    // 未捕获 panic → 写入 agent_dir()/crashes.json（下次启动提示 /bug，/bug 自动附带）
    install_panic_hook();

    let ParsedArgs {
        args: parsed,
        extension_flags,
        extension_flag_values,
        extension_subcommand,
    } = match Args::parse_with_extension_flags() {
        Ok(a) => a,
        Err(e) => {
            // 非 -h/-v 错误时 e.print() 已输出到 stderr，退出码 1
            let code = if e.use_stderr() { 1 } else { 0 };
            _ = e.print();
            std::process::exit(code);
        }
    };

    // `--no-extensions`：本进程所有扩展（含内置）一律禁用。必须在解析后调用
    // （注册早于解析，因为动态 CLI flag 注入需要已注册扩展的声明），
    // 且要早于下面的扩展 flag 分发（被禁用的扩展不应再收到 flag）。
    if parsed.no_extensions {
        core::extensions::set_all_extensions_disabled(true);
    }

    // `--no-mcp`：关闭内置 MCP 支持（不连接服务器、不注入 `mcp` 工具）。
    // 与 `--no-extensions` 同理，注册早于解析，所以这里直接禁用已注册的 mcp 扩展；
    // 只改本次运行的内存状态，不写回 settings 的 `disabledExtensions`。
    if parsed.no_mcp {
        core::extensions::set_extension_enabled(extensions::mcp::EXT, false);
    }

    // `--tools` 的条目校验：纯名字/通配与 `+name`/`-name` 不可混用，后者只接受精确名。
    if let Some(err) = core::settings_manager::get_tool_list_error(&parsed.tools) {
        eprintln!("Invalid tools option: {err}");
        std::process::exit(1);
    }

    // 把解析出的扩展 flag 值分发给声明它的扩展（--plan → plan-mode 开启）。
    // 未启用扩展的 flag 不注入解析，此处分发天然只覆盖已启用扩展。
    for (name, value) in &extension_flags {
        for ext in core::extensions::registered() {
            ext.apply_cli_flag(name, *value);
        }
    }

    for (name, value) in &extension_flag_values {
        for ext in core::extensions::registered() {
            ext.apply_cli_flag_value(name, value);
        }
    }

    // 初始化全局键位绑定（读取 agent_dir/keybindings.json）。
    // 重复解析命令也先加载一次，打印/交互模式共用同一键位表。
    let kb = core::keybindings::init_global(&agent_dir());
    if !kb.conflicts().is_empty() {
        eprintln!("keybindings.json conflicts:");
        for c in kb.conflicts() {
            eprintln!(
                "  {} is bound to multiple actions: {}",
                c.key,
                c.keybindings.join(", ")
            );
        }
    }

    // auth 子命令：打印凭据 / 检查 provider 认证就绪状态
    if let Some(Command::Auth { args }) = &parsed.command {
        std::process::exit(run_auth_command(args));
    }

    // --export <session> [out]：导出 HTML
    if let Some(session_path) = parsed.export_in() {
        let settings = read_settings();
        let theme = parsed
            .use_theme
            .clone()
            .or(settings.theme)
            .or_else(|| parsed.theme.first().cloned());
        let theme = theme.as_deref().map(theme_name_from_arg);
        match Session::open(session_path) {
            Ok(sess) => match export_session_extra(
                &sess,
                parsed.export_out(),
                theme.as_deref(),
                sess.export_extras_snapshot().cloned(),
            ) {
                Ok(p) => {
                    println!("Exported session to {}", p);
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("Error: {}", e);
                    std::process::exit(1);
                }
            },
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        }
    }

    // 解析`settings.json`文件
    let settings = read_settings();

    // scope 名单（--models CLI 优先，否则 settings.enabledModels）+ 初始模型选择
    let scope_models = resolve_startup_scope(&parsed, &settings);
    let (provider, model_id, thinking_from_model, model_unconfigured) =
        select_startup_model(&parsed, &settings, &scope_models);

    let mut thinking = parsed
        .thinking
        .clone()
        .or(thinking_from_model)
        .or(settings.default_thinking_level.clone());

    // --thinking 非法值仅产生 warning 诊断并继续运行（非硬错误退出）
    if let Some(t) = &thinking
        && !VALID_THINKING_LEVELS.contains(&t.as_str())
    {
        eprintln!(
            "Warning: Invalid thinking level \"{}\". Valid values are: {}. Ignoring.",
            t,
            VALID_THINKING_LEVELS.join(", ")
        );
        thinking = None;
    }

    if let Some(search) = &parsed.list_models {
        // 无显式 provider 时 resolve 出的 deepseek 是兜底，不算可用模型，不列出目录
        if !provider_explicitly_configured(
            parsed.provider.as_deref(),
            parsed.model.as_deref(),
            &settings,
        ) {
            eprintln!(
                "No provider configured; specify --provider <name> (or PRUX_PROVIDER / settings default_provider) to list models, e.g. `prux --provider deepseek --list-models`"
            );
            std::process::exit(0);
        }
        run_list_models(&provider, search);
        std::process::exit(0);
    }

    // 模型兜底链：配置的模型，不存在或 API 不支持时不退出，警告后回退默认模型（deepseek/deepseek-flash）
    let mut provider = provider;
    let mut model_id = model_id;
    let model_entry = match find_model(&provider, &model_id) {
        Ok(m) => m,
        Err(e) => {
            diagnostics::report(
                format!("model-fallback|{provider}/{model_id}"),
                format!("model {provider}/{model_id} unavailable ({e}); using default model"),
            );
            let (fp, fm) = fallback_model();
            provider = fp;
            model_id = fm;
            match find_model(&provider, &model_id) {
                Ok(m) => m,
                Err(e2) => {
                    eprintln!("Error: {}", e2);
                    std::process::exit(1);
                }
            }
        }
    };

    let cwd = cwd().to_string_lossy().to_string();
    let cwd_path = PathBuf::from(&cwd);
    let agent_dir = agent_dir();

    // 必须早于任何项目资源读取——项目 `<PROJECT_SCOPE_NAME>/settings.json` 的 `defaultTools` 只在受信任时生效，
    // 且 `-a/--approve`、`--no-approve` 要能被它看见（resolve_trusted 同时把结论登记为本次运行的会话信任，
    // 供 worker 线程上的子代理资源读取）。
    let trusted = resolve_trusted(&cwd_path, &agent_dir, parsed.approve_option());

    // 工具选择（默认 = settings defaultTools ?? 标准默认 read/bash/edit/write；
    // --no-tools 全关（含扩展）；--no-builtin-tools 仅关内置保留扩展；
    // --tools 为全工具 allowlist（条目支持 `*` 通配；未点名的 MCP 工具仍注册但不对模型声明），
    // 全部为 `+name`/`-name` 时改为在默认选择上增减；--exclude-tools 过滤结果）。
    // `settings_default_tools` 记下启动基线（已套用 `--tools` 修饰符），
    // 供 `/reload` 重读 settings 时只增不减地并入新工具；
    // 命令行显式指定过 allowlist / --no-tools / --no-builtin-tools 时为 None（`/reload` 不重读）。
    let mut default_tool_modifiers: Vec<String> = Vec::new();
    let (selection, settings_default_tools) = if parsed.no_tools {
        (ToolSelection::NoTools, None)
    } else if parsed.no_builtin_tools {
        (ToolSelection::NoBuiltinTools, None)
    } else if !parsed.tools.is_empty() {
        if parsed
            .tools
            .iter()
            .all(|t| core::settings_manager::is_tool_modifier(t))
        {
            // 纯 `+name`/`-name`：等价于 settings 的 defaultTools 语法，在默认选择上增减。
            // 基线与 `settings_default_tools` 都记「已套修饰符的结果」，使 `/reload` 能按同一组修饰符重算。
            default_tool_modifiers = parsed.tools.clone();
            let base = read_settings_default_tools()
                .unwrap_or_else(|| DEFAULT_TOOL_NAMES.iter().map(|s| s.to_string()).collect());
            let names =
                core::settings_manager::apply_tool_modifiers(&base, &default_tool_modifiers);
            (ToolSelection::Default(names.clone()), Some(names))
        } else {
            (ToolSelection::Allowlist(parsed.tools.clone()), None)
        }
    } else {
        let names = read_settings_default_tools()
            .unwrap_or_else(|| DEFAULT_TOOL_NAMES.iter().map(|s| s.to_string()).collect());
        (ToolSelection::Default(names.clone()), Some(names))
    };

    // 离线是进程级判定：`/download` 扩展（手动安装 fd/rg）要读到同一份，
    // 而 `--offline` 不写 env，故存进 runtime。
    let offline = core::runtime::init_offline(parsed.offline);

    // 启动时同步内嵌文档到 agent_dir/docs，保证系统提示词指向的官方文档目录最新（首个 agent turn 前就绪）。
    ensure_docs();

    // 三级回退：--session-dir > PRUX_CODING_AGENT_SESSION_DIR env > 默认派生
    let default_dir = std::env::var("PRUX_CODING_AGENT_SESSION_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(expand_tilde_path)
        .unwrap_or_else(|| default_session_dir(&cwd, &agent_dir));

    // 会话选择
    let mut session = select_session(&parsed, &cwd, &default_dir)
        .map(|s| resolve_missing_session_cwd(s, &cwd, &default_dir));

    // --name：设置会话显示名
    if let Some(name) = &parsed.name {
        let name = name.trim();
        if name.is_empty() {
            eprintln!("Error: --name requires a non-empty value");
            std::process::exit(1);
        }
        if let Some(s) = &mut session {
            s.append_session_info(name);
        }
    }

    let context_files = if parsed.no_context_files {
        Vec::new()
    } else {
        let mut files = load_project_context_files(&cwd, &agent_dir);
        if !trusted {
            // 只保留全局上下文文件（agentDir 下），项目级文件需要信任后才加载
            files.retain(|(p, _)| Path::new(p).starts_with(&agent_dir));
        }
        files
    };

    // 技能：--no-skills 关闭默认发现与 settings 过滤；显式 --skill 仍生效
    for raw in &parsed.skill {
        if !resolve_path(raw, &cwd).exists() {
            eprintln!("Warning: skill path does not exist: {}", raw);
        }
    }
    let home_dir = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/"));
    let skills = load_skills(
        &cwd,
        &agent_dir,
        &home_dir,
        &parsed.skill,
        &bundled_skill_names(),
        !parsed.no_skills,
        trusted,
        &settings.skills,
    );

    // Prompt templates / themes
    for raw in &parsed.prompt_template {
        if !resolve_path(raw, &cwd).exists() {
            eprintln!("Warning: prompt template path does not exist: {}", raw);
        }
    }
    let prompt_templates = load_prompt_templates(
        &cwd,
        &agent_dir,
        &parsed.prompt_template,
        !parsed.no_prompt_templates,
    );
    let theme_override = parsed
        .use_theme
        .clone()
        .or_else(|| settings.theme.clone())
        .or_else(|| parsed.theme.first().cloned());

    // --api-key 校验：必须通过 --model/--provider+--model/--models 指定模型，
    // 否则报 error diagnostics 且不设置 runtime key（避免 key 被静默忽略）
    let api_key_override = if parsed.api_key.is_some()
        && parsed.model.is_none()
        && parsed.provider.is_none()
        && parsed.models.is_empty()
    {
        eprintln!(
            "Error: --api-key requires a model to be specified via --model, --provider+--model, or --models."
        );
        None
    } else {
        parsed.api_key.clone()
    };

    // 追加系统提示：CLI --append-system-prompt 显式优先；
    // 否则自动发现 `PROJECT_SCOPE_NAME/APPEND_SYSTEM.md`（需项目信任）或全局 agentDir/APPEND_SYSTEM.md
    let append_system_prompt = if parsed.append_system_prompt.is_empty() {
        discover_append_system_prompt(&cwd, &agent_dir, trusted)
    } else {
        Some(parsed.append_system_prompt.join("\n\n"))
    };

    // SYSTEM.md 替换系统提示：命中时优先于 --system-prompt
    let system_override = discover_system_prompt(&cwd, &agent_dir, trusted)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| parsed.system_prompt.clone().unwrap_or_default());
    let system_prompt_cli = if system_override.is_empty() {
        None
    } else {
        Some(system_override)
    };

    let mut agent = {
        // CLI 只跑交互式 TUI：提前标记 UI 已接入，使启动阶段的自动写盘
        // （thinking 级别 / 默认模型回写）在 settings.json 损坏时也能弹覆写确认窗。
        core::settings_manager::set_interactive_settings_ui(true);

        let build = |entry: core::model_resolver::ModelEntry| {
            Agent::new(
                entry,
                cwd.clone(),
                selection.clone(),
                parsed.exclude_tools.clone(),
                thinking.clone(),
                system_prompt_cli.clone(),
                append_system_prompt.clone(),
                context_files.clone(),
                session.clone(),
                api_key_override.clone(),
                offline,
                skills.clone(),
            )
        };

        match build(model_entry) {
            Ok(a) => a,
            Err(e) => {
                // restoreModelFromSession：模型 API 不支持等错误时，警告并回退默认模型重试，而不是退出
                diagnostics::report(
                    format!("model-restore-fallback|{provider}/{model_id}"),
                    format!("{e}; using default model"),
                );
                let (fp, fm) = fallback_model();
                let entry = match find_model(&fp, &fm) {
                    Ok(m) => m,
                    Err(e2) => {
                        eprintln!("Error: {}", e2);
                        std::process::exit(1);
                    }
                };
                match build(entry) {
                    Ok(a) => a,
                    Err(e2) => {
                        eprintln!("Error: {}", e2);
                        std::process::exit(1);
                    }
                }
            }
        }
    };

    agent.model_cycle = scope_models;
    agent.model_is_fallback = model_unconfigured;
    agent.set_settings_default_tools(settings_default_tools);
    agent.set_default_tool_modifiers(default_tool_modifiers);
    agent.restore_session_tools();

    // @文件 → text/image；stdin + fileText + 第一条 CLI 消息合成 initialMessage
    let (file_text, file_images) =
        match process_file_arguments(&parsed.file_args(), &cwd, agent.model.image_resize) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        };

    let mut cli_messages = parsed.messages();
    let initial_text = compose_initial_parts(None, &file_text, &mut cli_messages);
    let initial_messages = build_initial_messages(&initial_text, &file_images, &cli_messages);

    // 扩展会话钩子：恢复持久化状态（如 plan-mode 的 cwd 校验 + resume 重扫 [DONE:n]；
    // goal 读取会话内自定义条目并执行重载保护），并按可能变化的状态重建工具列表
    // （filter_tools / filter_extension_tools 立即生效）。
    for ext in core::extensions::registered() {
        ext.on_session_start(&agent.cwd, &agent.messages, agent.session.as_ref());
    }

    // footer 扩展的会话历史：启动即恢复的会话（`-c` / `--resume`）也要按历史重建计数，
    // 否则底栏计数从 0 开始、与同一帧从消息算出的用量对不上。
    let session_path = agent
        .session
        .as_ref()
        .and_then(|s| s.get_session_file())
        .map(|p| p.to_string_lossy().to_string());
    core::extensions::dispatch_footer_session(session_path.as_deref(), &agent.messages);

    agent.rebuild_tools();

    // 会话执行上下文：让扩展在本会话首个回合之前（如首条消息即 `@mention`）
    // 也能拿到 make_sub_agent（否则要等首次工具执行才会经工具 ctx 暴露）。
    core::extensions::dispatch_exec_ctx(&agent.exec_ctx());

    let reload_ctx = ReloadCtx {
        skill_paths: parsed.skill.clone(),
        prompt_paths: parsed.prompt_template.clone(),
        include_default_skills: !parsed.no_skills,
        include_default_prompt_templates: !parsed.no_prompt_templates,
        no_context_files: parsed.no_context_files,
        trusted,
        trust_override: parsed.approve_option(),
        cli_system_prompt: parsed.system_prompt.clone(),
        cli_append_system_prompt: if parsed.append_system_prompt.is_empty() {
            None
        } else {
            Some(parsed.append_system_prompt.join("\n\n"))
        },
    };

    // 扩展注入的 CLI 子命令（`prux acp`）：Agent 已装配好，交给扩展自己的入口跑完再退出。
    // 分发点选在这里是因为扩展要的是「模型/工具/会话都已就绪」的 Agent，而不是裸进程。
    if let Some((name, rest)) = extension_subcommand {
        match core::extensions::dispatch_subcommand(agent, &name, rest).await {
            Some(code) => std::process::exit(code),
            None => {
                eprintln!(
                    "Error: subcommand `{name}` is unavailable — the extension declaring it is disabled or filtered out by the current extension mode"
                );
                std::process::exit(1);
            }
        }
    }

    Startup {
        agent,
        initial_messages,
        prompt_templates,
        theme_override,
        no_themes: parsed.no_themes,
        reload_ctx,
        verbose: parsed.verbose,
        program_resume_token,
        resume_restrictions,
        #[cfg(all(feature = "gui", not(windows)))]
        tui: parsed.tui,
    }
}
/// 默认回退模型：首个支持 provider 的默认模型（deepseek/deepseek-v4-pro）
fn fallback_model() -> (String, String) {
    core::model_resolver::default_model_for(core::model_resolver::SUPPORTED_PROVIDERS[0])
        .unwrap_or_else(|| ("deepseek".to_string(), "deepseek-v4-pro".to_string()))
}

/// 中间行损坏的会话：没有终端也没有 GUI 时直接失败退出；
/// 否则把修复请求 stage 到全局队列，界面起来后首帧弹修复面板，
/// 并返回 None 让主流程正常启动（面板确认后经 worker ResumeSession 重开）。
fn stage_session_repair_for_tui(path: PathBuf, plan: SessionRepairPlan) -> Option<Session> {
    stage_session_repair_for_tui_req(SessionRepairRequest {
        path,
        plan,
        action: RepairAction::Resume,
    })
}

/// 打开成功的会话存在 ≥2 个崩溃残留的未完成 operation（僵尸）：**不加载**，
/// stage 恢复方式选择面板（Continue / Rewrite / Cancel），用户确认后才经
/// worker ResumeZombie 决定是否装配；无僵尸或非交互时直接返回会话。
fn maybe_open_with_zombie_panel(s: Session) -> Option<Session> {
    let count = s.open_operations_count();
    // 没有终端的 TUI 只能按「只读容忍」直接打开（桌面 GUI 没有终端也能弹面板）
    if count < 2 || (!is_gui_binary() && (!stdin_is_tty() || !stdout_is_tty())) {
        return Some(s);
    }

    if let Some(path) = s.get_session_file() {
        tui::handlers::stage_zombie_operations_global(ZombieOperationsRequest {
            path: path.to_path_buf(),
            count,
        });
    }
    None
}

/// 按请求（含修复后动作）中间行损坏的会话：非交互（stdin/stdout 非 TTY）直接失败退出；
/// 交互时把修复请求 stage 到全局队列，TUI 事件循环首帧弹确认面板，
/// 并返回 None 让主流程正常启动（面板确认后经 worker 按动作重开/fork）。
fn stage_session_repair_for_tui_req(req: SessionRepairRequest) -> Option<Session> {
    // GUI 没有终端也能弹修复面板；没有终端的 TUI 只能报错退出
    if !is_gui_binary() && (!stdin_is_tty() || !stdout_is_tty()) {
        eprintln!("Error: failed to open session: {}", req.plan.error);
        std::process::exit(1);
    }

    eprintln!(
        "Warning: session corrupted ({}); will ask to repair it in the UI.",
        req.plan.error
    );

    tui::handlers::stage_session_repair_global(req);
    None
}

/// 解析启动 scope 名单：--models CLI 优先，否则 settings.enabledModels.
/// 无匹配的 pattern 打印 warning 诊断。
/// 返回有序 ScopedModel（provider/id + 可选 thinking）。
fn resolve_startup_scope(parsed: &Args, settings: &Settings) -> Vec<ScopedModel> {
    let scope_patterns: Vec<String> = if !parsed.models.is_empty() {
        parsed.models.clone()
    } else {
        settings.enabled_models.clone()
    };

    if scope_patterns.is_empty() {
        return Vec::new();
    }

    let available: Vec<AvailableModel> = core::auth::list_configured_providers()
        .iter()
        .flat_map(|p| {
            core::model_resolver::listed_models(p)
                .into_iter()
                .map(|model| AvailableModel {
                    provider: p.clone(),
                    id: model.id,
                    name: model.name,
                    rank: model.rank,
                })
        })
        .collect();

    let resolved = model_scope::resolve_model_scope(&scope_patterns, &available);
    for d in &resolved.diagnostics {
        // 统一进诊断通道：交互模式进聊天区，其它模式写 stderr（同一 pattern 只报一次）
        match d {
            model_scope::ScopeDiagnostic::NoMatch { pattern } => {
                diagnostics::report(
                    format!("scope-no-match|{pattern}"),
                    format!("No models match pattern \"{pattern}\""),
                );
            }
            model_scope::ScopeDiagnostic::InvalidThinkingLevel { pattern } => {
                diagnostics::report(
                    format!("scope-thinking-level|{pattern}"),
                    format!(
                        "Invalid thinking level in pattern \"{pattern}\". Using default instead."
                    ),
                );
            }
            model_scope::ScopeDiagnostic::Ambiguous { pattern, providers } => {
                diagnostics::report(
                    format!("scope-ambiguous|{pattern}"),
                    format!(
                        "Model \"{pattern}\" is offered by multiple providers ({}); adding one per provider. Use \"<provider>/{pattern}\" to pick one.",
                        providers.join(", ")
                    ),
                );
            }
        }
    }
    resolved.scoped
}

/// 初始模型选择：--model > PRUX_MODEL > settings > scope[0]
/// 返回 (provider, model_id, thinking, model_unconfigured)。
fn select_startup_model(
    parsed: &Args,
    settings: &Settings,
    scope_models: &[ScopedModel],
) -> (String, String, Option<String>, bool) {
    let model_unconfigured = parsed.model.is_none()
        && std::env::var("PRUX_MODEL").is_err()
        && settings.default_model.is_none();

    // 显式恢复会话时不用 scope[0] 兜底
    let resuming_session = parsed.resume
        || parsed.continue_session
        || parsed.session.is_some()
        || parsed.session_id.is_some()
        || parsed.fork.is_some();

    if model_unconfigured && !scope_models.is_empty() && !resuming_session {
        let first = &scope_models[0];
        return (
            first.provider.clone(),
            first.id.clone(),
            first.thinking.clone(),
            model_unconfigured,
        );
    }
    match resolve_provider_model(
        parsed.provider.as_deref(),
        parsed.model.as_deref(),
        settings,
    ) {
        Ok(v) => (v.0, v.1, v.2, model_unconfigured),
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    }
}

/// 会话记录的 cwd 是否已消失：空 cwd（旧会话没有该字段）与仍然存在的目录都返回 `None`。
fn missing_session_cwd(session: &Session) -> Option<&str> {
    let stored = session.cwd.trim();
    if stored.is_empty() || Path::new(stored).exists() {
        return None;
    }
    Some(stored)
}

/// 启动即恢复的会话如果记录的 cwd 已经不存在，就给三选：
/// `Continue` 本次用当前 cwd 恢复（下次仍会问）、`Fork` 复制成当前 cwd 下的新会话（原会话保留）、
/// `Cancel` 退出。非交互（stdin 不是终端）时按 pi 的口径直接报错退出。
///
/// 只在 cwd **不存在**时介入：cwd 存在但与当前目录不同是正常用法（`--resume` 别人的项目）。
///
/// `fork_dir` 是本次的新会话目录（`--session-dir` / env / 当前 cwd 的默认目录）：fork 出来的会话落在这里，
/// 不能落到被打开文件所在的旧项目目录。
fn resolve_missing_session_cwd(mut session: Session, cwd: &str, fork_dir: &Path) -> Session {
    let Some(stored) = missing_session_cwd(&session).map(str::to_string) else {
        return session;
    };
    let stored = stored.as_str();

    let session_file = session
        .session_file
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    if !stdin_is_tty() {
        eprintln!("Error: Stored session working directory does not exist: {stored}");
        if !session_file.is_empty() {
            eprintln!("Session file: {session_file}");
        }
        eprintln!("Current working directory: {cwd}");
        std::process::exit(1);
    }

    eprintln!("Session cwd does not exist: {stored}");
    eprintln!("  [c] Continue in {cwd} (asks again next time)");
    eprintln!("  [f] Fork into {cwd} (new session ID, original kept)");
    eprintln!("  [C] Cancel");
    eprint!("> ");
    let mut line = String::new();
    _ = std::io::stdin().read_line(&mut line);

    match line.trim().to_ascii_lowercase().as_str() {
        // 本次直接用当前目录：只改内存里的 cwd，不写回会话文件，下次启动仍会问
        "c" | "continue" => {
            session.cwd = cwd.to_string();
            session
        }
        "f" | "fork" => {
            if session_file.is_empty() {
                eprintln!("Error: cannot fork session: unknown session file");
                std::process::exit(1);
            }
            match Session::fork_from(&session_file, cwd, Some(fork_dir.to_path_buf())) {
                Ok(forked) => forked,
                Err(e) => {
                    eprintln!("Error: cannot fork session {session_file}: {e}");
                    std::process::exit(1);
                }
            }
        }
        _ => std::process::exit(0),
    }
}

/// 会话选择：--no-session / --fork / --session / --session-id / --resume / --session-dir / -c
fn select_session(parsed: &Args, cwd: &str, default_dir: &Path) -> Option<Session> {
    if parsed.fork.is_some()
        && (parsed.no_session
            || parsed.session.is_some()
            || parsed.resume
            || parsed.continue_session)
    {
        eprintln!(
            "Error: --fork cannot be used with --no-session, --session, --resume, or --continue."
        );
        std::process::exit(1);
    }

    if parsed.session_id.is_some()
        && (parsed.session.is_some() || parsed.resume || parsed.continue_session)
    {
        eprintln!("Error: --session-id cannot be used with --session, --resume, or --continue.");
        std::process::exit(1);
    }

    if parsed.no_session {
        return Session::create(cwd, None, false).ok();
    }

    if let Some(fork_path) = &parsed.fork {
        let fork_dir = parsed
            .session_dir
            .clone()
            .map(expand_tilde_path)
            .or_else(|| Some(default_dir.to_path_buf()));
        let resolved = resolve_session_arg(fork_path, default_dir, fork_dir.as_deref());

        // 源会话完整性检查：中间行损坏可修复 → 弹面板，确认后重新 fork
        if resolved.is_file() {
            return match Session::open_checked(&resolved.to_string_lossy()) {
                OpenSessionResult::Ok(_) => {
                    match Session::fork_from(&resolved.to_string_lossy(), cwd, fork_dir) {
                        Ok(s) => Some(s),
                        Err(e) => {
                            eprintln!("Error: cannot fork session {}: {}", fork_path, e);
                            std::process::exit(1);
                        }
                    }
                }
                OpenSessionResult::Invalid(e) => {
                    eprintln!("Error: cannot fork session {}: {}", fork_path, e);
                    std::process::exit(1);
                }
                OpenSessionResult::Repairable { path, plan } => {
                    stage_session_repair_for_tui_req(SessionRepairRequest {
                        path,
                        plan,
                        action: RepairAction::Fork { dir: fork_dir },
                    })
                }
            };
        }

        return match Session::fork_from(&resolved.to_string_lossy(), cwd, fork_dir) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("Error: cannot fork session {}: {}", fork_path, e);
                std::process::exit(1);
            }
        };
    }

    if let Some(path) = &parsed.session {
        let resolved = resolve_session_arg(path, default_dir, None);
        if resolved.is_file() {
            return match Session::open_checked(&resolved.to_string_lossy()) {
                OpenSessionResult::Ok(s) => maybe_open_with_zombie_panel(*s),
                OpenSessionResult::Invalid(e) => {
                    eprintln!("Error: failed to open session: {}", e);
                    std::process::exit(1);
                }
                OpenSessionResult::Repairable { path, plan } => {
                    stage_session_repair_for_tui(path, plan)
                }
            };
        }

        // 当前项目目录找不到时，全局搜索其他项目，
        // 命中则提示并 fork 进当前目录（避免打开别的项目的会话破坏 cwd 语义）。
        if let Some(found) = find_session_globally(path, default_dir) {
            if !confirm_fork_into_current(&found, cwd) {
                return Session::create(cwd, None, false).ok();
            }

            let dir = parsed
                .session_dir
                .clone()
                .map(expand_tilde_path)
                .unwrap_or_else(|| default_dir.to_path_buf());

            return match Session::fork_from(&found.to_string_lossy(), cwd, Some(dir)) {
                Ok(s) => Some(s),
                Err(e) => {
                    eprintln!("Error: failed to fork session {}: {}", found.display(), e);
                    std::process::exit(1);
                }
            };
        }

        eprintln!("Error: failed to open session: {}", path);
        std::process::exit(1);
    }

    if let Some(id) = &parsed.session_id {
        let dir = parsed
            .session_dir
            .clone()
            .map(expand_tilde_path)
            .unwrap_or_else(|| default_dir.to_path_buf());
        let found = find_session_by_id(&dir, id).or_else(|| find_session_by_id(default_dir, id));

        return match found {
            Some(path) => match Session::open_checked(&path.to_string_lossy()) {
                OpenSessionResult::Ok(s) => maybe_open_with_zombie_panel(*s),
                OpenSessionResult::Invalid(e) => {
                    eprintln!("Error: failed to open session: {}", e);
                    std::process::exit(1);
                }
                OpenSessionResult::Repairable { path, plan } => {
                    stage_session_repair_for_tui(path, plan)
                }
            },
            None => match Session::create_with_id(cwd, Some(dir), true, id) {
                Ok(s) => Some(s),
                Err(e) => {
                    eprintln!("Error: failed to create session: {}", e);
                    std::process::exit(1);
                }
            },
        };
    }

    if parsed.resume {
        let dir = parsed
            .session_dir
            .clone()
            .map(expand_tilde_path)
            .unwrap_or_else(|| default_dir.to_path_buf());
        return pick_session(&dir).and_then(|p| {
            match Session::open_checked(p.to_string_lossy().as_ref()) {
                OpenSessionResult::Ok(s) => maybe_open_with_zombie_panel(*s),
                OpenSessionResult::Invalid(_) => None,
                OpenSessionResult::Repairable { path, plan } => {
                    stage_session_repair_for_tui(path, plan)
                }
            }
        });
    }

    if let Some(dir) = &parsed.session_dir {
        let dir = expand_tilde_path(dir.clone());
        if parsed.continue_session {
            return match Session::continue_recent_checked(cwd, Some(dir), true) {
                ContinueRecentResult::Ok(s) | ContinueRecentResult::Created(s) => {
                    maybe_open_with_zombie_panel(s)
                }
                ContinueRecentResult::Failed => None,
                ContinueRecentResult::Repairable { path, plan } => {
                    stage_session_repair_for_tui(path, plan)
                }
            };
        }
        return Session::create_deferred(cwd, Some(dir)).ok();
    }

    if parsed.continue_session {
        return match Session::continue_recent_checked(cwd, None, true) {
            ContinueRecentResult::Ok(s) | ContinueRecentResult::Created(s) => {
                maybe_open_with_zombie_panel(s)
            }
            ContinueRecentResult::Failed => None,
            ContinueRecentResult::Repairable { path, plan } => {
                stage_session_repair_for_tui(path, plan)
            }
        };
    }

    // 不预建工程桶目录：首次写入才建，否则空会话会在 `sessions/` 下留一堆空目录
    Session::create_deferred(cwd, Some(default_dir.to_path_buf())).ok()
}

/// stdin 是否连接到终端（决定能否交互式提问）。
fn stdin_is_tty() -> bool {
    std::io::stdin().is_terminal()
}

/// stdout 是否连接到终端（决定是否启用 TUI 渲染）。
fn stdout_is_tty() -> bool {
    std::io::stdout().is_terminal()
}

/// 全局搜索会话：agent_dir/sessions 下所有项目目录按 id 匹配
fn find_session_globally(id: &str, current_dir: &Path) -> Option<PathBuf> {
    let root = agent_dir().join("sessions");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return None;
    };

    for e in entries.flatten() {
        let dir = e.path();
        if dir == current_dir {
            continue;
        }

        if let Some(found) = find_session_by_id(&dir, id) {
            return Some(found);
        }
    }

    None
}

/// 跨项目会话命中时询问是否 fork 进当前目录
fn confirm_fork_into_current(_found: &Path, _cwd: &str) -> bool {
    // 非交互（stdin 非 TTY）时默认拒绝；交互时读一行 y/n
    if !std::io::stdin().is_terminal() {
        return false;
    }

    eprint!("Found session in another project. Fork this session into current directory? [y/N] ");
    let mut line = String::new();
    _ = std::io::stdin().read_line(&mut line);
    line.trim().eq_ignore_ascii_case("y")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只有「记录着 cwd 且该目录已不存在」才需要追问；空 cwd 与存在的目录都放过。
    #[test]
    fn missing_session_cwd_only_fires_for_gone_directories() {
        let _ad = crate::test_support::AgentDirGuard::temp();
        let tmp = std::env::temp_dir();
        let mut session = Session::create_deferred(&tmp.to_string_lossy(), Some(tmp.clone()))
            .expect("建内存会话");

        session.cwd = tmp.to_string_lossy().into_owned();
        assert_eq!(missing_session_cwd(&session), None);

        session.cwd = String::new();
        assert_eq!(missing_session_cwd(&session), None);

        session.cwd = tmp
            .join("prux-gone-dir-for-test")
            .to_string_lossy()
            .into_owned();
        assert_eq!(missing_session_cwd(&session), Some(session.cwd.as_str()));
    }
}
