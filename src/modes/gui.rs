//! GUI 运行模式（gpui）：与 TUI 平行的桌面界面。
//!
//! 依赖方向同 `tui`：只向下依赖 `core` / `cli`，不反向依赖。
//! 与 agent 的一切接触都走 [`bridge`]：命令经 `AgentCommand` 下发，
//! 状态经 agent 的 JSON 事件流上行，因此 `core` 与 TUI 侧都不需要为 GUI 改动。

mod app;
mod bridge;
mod code;
mod components;
mod composer;
mod giff;
mod markdown;
mod oauth;
mod overlay;
mod pet;
mod sidebar;
mod suggest;
mod text_edit;
mod theme;
mod transcript;

use crate::{
    APP_NAME, cli::startup::Startup, core, core::settings_manager, embedded_bytes, extensions::mcp,
    modes::tui::agent_actor, utils::async_task,
};
use app::GuiApp;
use gpui::{
    App, AppContext, Bounds, TaskExt as _, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowOptions, px, size,
};
use std::{borrow::Cow, sync::Arc, time::Duration};
use theme::Theme;
use tokio::{runtime::Handle, sync::Mutex, sync::mpsc::unbounded_channel};

/// 默认窗口尺寸（逻辑像素）。
const DEFAULT_WINDOW_SIZE: (f32, f32) = (1180.0, 780.0);

/// 窗口最小尺寸（逻辑像素）：再小侧栏与输入框会挤在一起。
const MIN_WINDOW_SIZE: (f32, f32) = (760.0, 560.0);

/// 内嵌字体：Noto Sans CJK SC Regular（默认界面字体，随二进制发布，不依赖系统装字体）。
///
/// name 表里的族名改成了私有的 `Prux Sans SC`：系统装 Noto Sans CJK VF 时它的默认实例是
/// Thin(100)，同族名会被排版器选中，整个界面笔画发灰。
const UI_FONT_BYTES: &[u8] = embedded_bytes!("fonts/NotoSansCJKSC-Regular.otf");

/// 内嵌等宽字体：Source Code Pro，与终端里渲染 TUI 的西文字体同族。
///
/// 代码块 / mermaid 图 / 公式的网格按它的半角 advance（0.6em）排版，缺了它就会
/// 退回系统 monospace，宽度与中文 fallback 对不上。
const MONO_FONT_BYTES: &[u8] = embedded_bytes!("fonts/SourceCodePro-Regular.otf");

/// GUI 入口。**必须由主线程调用**（gpui 独占主线程事件循环）。
///
/// `rt` 是调用方持有的 tokio runtime：agent worker 跑在它上面，
/// 调用方必须在 `run` 返回前保持 runtime 存活。
pub fn run(startup: Startup, rt: &Handle) {
    theme::set_ui_scale(settings_manager::read_settings_ui_scale());

    // 视图线程不在任何 tokio 运行时里：登记它，扩展的一次性异步任务（`/btw`、`/recap` 等）才能跑起来
    async_task::install(rt.clone());
    // 再进入运行时上下文：扩展命令里直接的 `Handle::try_current()`（`/channels start`、
    // `/update check`、`/memory maintain` …）也拿得到句柄，不必每个扩展各自找运行时。
    // 守卫活到 `run` 结束：视图线程全程只跑同步回调，不驱动这个运行时。
    let _runtime_ctx = rt.enter();

    // GUI 自己记住的明暗优先；没存过才用 --theme / settings.theme，最后回落暗色
    let gui_theme = settings_manager::read_settings_theme_gui();
    let theme = Theme::new(Theme::is_dark_theme(
        gui_theme.as_deref().or(startup.theme_override.as_deref()),
    ));
    let (event_tx, event_rx) = unbounded_channel();
    let (cmd_tx, cmd_rx) = agent_actor::channels();

    // 运行中 steer 注入箱与 agent 共享：忙碌时提交的消息由 run_loop 在回合内注入
    let steer_inbox = startup.agent.runtime_steer_inbox.clone();

    // 没有任何可用凭据（且没给 --api-key）时启动就打开登录面板，空着主界面没法发第一轮
    let needs_login = startup.agent.api_key_override.is_none()
        && core::auth::list_configured_providers().is_empty();

    // `-a/--approve` / `--no-approve`：显式给了信任决定就不再弹启动信任面板
    let trust_override = startup.reload_ctx.trust_override;

    rt.spawn(bridge::worker::run(
        Arc::new(Mutex::new(startup.agent)),
        cmd_rx,
        event_tx,
        startup.reload_ctx,
        startup.prompt_templates,
    ));

    let initial_messages = startup.initial_messages;

    // 扩展的 UI 请求（`ask_prompt` / `ShowOverlay`…）只在 ui_ready 为真时才发出
    core::extensions::set_ui_ready(true);

    gpui_platform::application().run(move |cx: &mut App| {
        _ = cx.text_system().add_fonts(vec![
            Cow::Borrowed(UI_FONT_BYTES),
            Cow::Borrowed(MONO_FONT_BYTES),
        ]);

        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_SIZE.0), px(DEFAULT_WINDOW_SIZE.1)),
            cx,
        );

        // 建窗一律用系统装饰：Wayland 会忽略建窗参数里的 window_decorations，
        // 自绘边框在窗口打开后按 `gui.frame` 立刻切过去。macOS / Windows 反过来——
        // 系统标题栏只能在建窗时隐掉，所以在这里读配置（Windows 上 `gui.frame` 恒为真：
        // 那边的 gpui 后端只会建没有系统标题栏的窗口）
        let frame_gui = settings_manager::read_settings_frame_gui();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(APP_NAME.into()),
                appears_transparent: frame_gui && !cfg!(target_os = "linux"),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(MIN_WINDOW_SIZE.0), px(MIN_WINDOW_SIZE.1))),
            window_background: WindowBackgroundAppearance::Opaque,
            window_decorations: Some(gpui::WindowDecorations::Server),
            app_id: Some(APP_NAME.to_owned()),
            ..Default::default()
        };

        let view = cx.new(|cx| {
            GuiApp::new(
                theme,
                cmd_tx,
                event_rx,
                initial_messages,
                steer_inbox,
                trust_override,
                needs_login,
                cx,
            )
        });

        cx.open_window(options, move |window, cx| {
            // Wayland 后端不会用 `TitlebarOptions::title` 设标题，得显式设一次
            window.set_window_title(APP_NAME);

            // 启动就按配置切：`gui.frame` 为真时换成客户端装饰（只有 Linux 有这个运行时接口）
            if cfg!(target_os = "linux") && settings_manager::read_settings_frame_gui() {
                window.request_decorations(gpui::WindowDecorations::Client);
            }

            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            view
        })
        .detach_and_log_err(cx);
    });

    core::extensions::set_ui_ready(false);

    // 退出前断开 MCP 服务器（与 TUI 同一条理由：rmcp 的 Drop 只把 kill 丢给 tokio::spawn，
    // runtime 一关 task 就不一定跑得起来）；限时 3s，卡住的服务器不该拖住退出。
    _ = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(3), mcp::shutdown_all()).await
    });

    // 退出前等在途 OAuth 刷新落盘（与 TUI / ACP 同一条理由）；先禁止新刷新再等
    core::auth::begin_oauth_shutdown();
    rt.block_on(core::auth::flush_oauth_refreshes(Duration::from_secs(5)));
}
