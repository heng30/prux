//! 内置扩展（Rust 编译期静态注册版）。
//!
//! 每个模块实现 [`crate::core::extensions`] 中的 trait（工具扩展或 footer 扩展），
//! 并在模块内用 `#[linkme::distributed_slice]` 自声明工厂条目；应用启动时由
//! [`register_all`] 遍历分布式切片、按 priority 降序统一注册。
//!
//! 新增内置扩展 = 声明 `pub mod x` + 在插件模块内加一个工厂静态，
//! 无需再改 main.rs 的注册函数。

pub(crate) mod util;

pub mod acp;
pub mod ask_user_question;
pub mod auto_title;
pub mod backup;
pub mod banner;
pub mod browser;
pub mod cache_usage;
pub mod cache_watch;
pub mod channels;
pub mod codemode;
pub mod computer;
pub mod debug;
pub mod doc_helper;
pub mod doctor;
pub mod downloader;
pub mod extra_themes;
pub mod footer;
pub mod goal;
pub mod hang_detect;
pub mod hardware;
pub mod hooks;
pub mod image_route;
pub mod injection_guard;
pub mod jet;
pub mod leak_guard;
pub mod loop_detect;
pub mod lsp;
pub mod markit;
pub mod mcp;
pub mod memory;
pub mod notify;
pub mod open;
pub mod papers;
pub mod permissions;
pub mod plan_mode;
pub mod ponytail;
pub mod pr;
pub mod processes;
pub mod proxy;
pub mod recap_btw;
pub mod review;
pub mod rewind;
pub mod rollback;
pub mod rpc;
pub mod rtk;
pub mod sandbox;
pub mod session_search;
pub mod shake;
pub mod shrink;
pub mod skills;
pub mod ssh_remote;
pub mod subagent;
pub mod tasks;
pub mod terminal;
pub mod tool_search;
pub mod trace;
pub mod update_check;
pub mod usage;
pub mod vet;
pub mod web_access;
pub mod worktree;

#[cfg(feature = "gui")]
pub mod pet;

pub use plan_mode::PlanMode;

use crate::core::extensions::{self, BannerExtension, Extension, FooterExtension};
use std::sync::Arc;

/// 内置扩展优先级（值大者先注册）。
///
/// footer 三布局互斥且“最后注册的启用者生效”，故默认底栏是 priority 最小的那个；
/// 当前注册序 rich → minimal → normal，默认 `footer(normal)`。
/// 若想改默认底栏，把目标 footer 的 priority 调成三者最小即可。
pub const PRIORITY_EXTRA_THEMES: u32 = 100;
/// goal 持久化自主目标扩展的注册优先级。
pub const PRIORITY_GOAL: u32 = 90;
/// injection-guard 提示注入检测扩展的注册优先级。
pub const PRIORITY_INJECTION_GUARD: u32 = 89;
/// plan-mode 只读探索模式扩展的注册优先级。
pub const PRIORITY_PLAN_MODE: u32 = 86;
/// rtk bash 命令改写扩展的注册优先级。
///
/// 高于 [`PRIORITY_PERMISSIONS`]：先改写、再判定，权限看到的是真正要执行的命令。
pub const PRIORITY_RTK: u32 = 85;
/// permissions 工具权限门控扩展的注册优先级。
pub const PRIORITY_PERMISSIONS: u32 = 84;
/// leak-guard 凭据外发检测扩展的注册优先级。
pub const PRIORITY_LEAK_GUARD: u32 = 83;
/// shrink 工具结果压缩扩展的注册优先级。
///
/// 落在 `AfterToolCall` 链的中间：低于 [`PRIORITY_INJECTION_GUARD`]（注入检测要扫未压缩的原文）、
/// 高于 [`PRIORITY_HOOKS`]（`PostToolUse` 追加的上下文不该被当成工具输出重排）。
/// 与 [`PRIORITY_SANDBOX`] 同值不影响语义：sandbox 只挂 `BeforeToolCall`，不在同一条链上。
pub const PRIORITY_SHRINK: u32 = 82;
/// sandbox OS 级命令沙箱扩展的注册优先级（与 permissions 同属安全层，紧随其后）。
pub const PRIORITY_SANDBOX: u32 = 81;
/// tasks 结构化任务跟踪扩展的注册优先级。
pub const PRIORITY_TASKS: u32 = 80;
/// hooks 外部命令生命周期钩子扩展的注册优先级。
///
/// 低于 [`PRIORITY_PERMISSIONS`] 与 [`PRIORITY_SANDBOX`]：权限与沙箱先拒绝，钩子无权放行。
pub const PRIORITY_HOOKS: u32 = 79;
/// subagent 子代理扩展的注册优先级。
pub const PRIORITY_SUBAGENT: u32 = 78;
/// computer 桌面操作（截图/输入/窗口/无障碍）扩展的注册优先级。
pub const PRIORITY_COMPUTER: u32 = 77;
/// vet 收工前项目检查闭环扩展的注册优先级。
pub const PRIORITY_VET: u32 = 76;
/// loop-detect 循环行为检测扩展的注册优先级。
pub const PRIORITY_LOOP_DETECT: u32 = 75;
/// notify 空闲通知扩展的注册优先级。
pub const PRIORITY_NOTIFY: u32 = 74;
/// hang-detect 会话假死检测与恢复扩展的注册优先级。
pub const PRIORITY_HANG_DETECT: u32 = 73;
/// proxy 本地 OpenAI 兼容网关扩展的注册优先级。
pub const PRIORITY_PROXY: u32 = 72;
/// rewind 回退上一次用户输入扩展的注册优先级。
pub const PRIORITY_REWIND: u32 = 71;
/// web-access 联网搜索与抓取扩展的注册优先级。
pub const PRIORITY_WEB_ACCESS: u32 = 70;
/// mcp MCP 客户端扩展的注册优先级。
pub const PRIORITY_MCP: u32 = 69;
/// browser 真实浏览器自动化（CDP）扩展的注册优先级。
pub const PRIORITY_BROWSER: u32 = 68;
/// lsp 语言服务器查询（定义 / 引用 / 符号 / 诊断）扩展的注册优先级。
pub const PRIORITY_LSP: u32 = 67;
/// cache-usage prompt cache 命中率统计扩展的注册优先级。
pub const PRIORITY_CACHE_USAGE: u32 = 66;
/// skills 扩展技能管理（`/skills` 面板）扩展的注册优先级。
pub const PRIORITY_SKILLS: u32 = 65;
/// doctor provider 可达性诊断扩展的注册优先级。
pub const PRIORITY_DOCTOR: u32 = 64;
/// btw 只读旁问扩展的注册优先级。
pub const PRIORITY_BTW: u32 = 63;
/// recap 一行会话小结扩展的注册优先级。
pub const PRIORITY_RECAP: u32 = 62;
/// open 外部程序打开扩展的注册优先级。
pub const PRIORITY_OPEN: u32 = 61;
/// downloader 外部依赖下载扩展的注册优先级。
pub const PRIORITY_DOWNLOADER: u32 = 60;
/// markit 文档读取（PDF / Office / EPUB → Markdown）扩展的注册优先级。
pub const PRIORITY_MARKIT: u32 = 59;
/// cache-watch prompt cache 冷/未命中提示扩展的注册优先级。
pub const PRIORITY_CACHE_WATCH: u32 = 58;
/// session-search 跨会话检索扩展的注册优先级。
pub const PRIORITY_SESSION_SEARCH: u32 = 57;
/// memory 跨会话记忆扩展的注册优先级。
pub const PRIORITY_MEMORY: u32 = 56;
/// update-check 启动时版本检查扩展的注册优先级。
pub const PRIORITY_UPDATE_CHECK: u32 = 55;
/// usage provider 配额面板扩展的注册优先级。
pub const PRIORITY_USAGE: u32 = 54;
/// ponytail 懒资深开发者模式扩展的注册优先级。
pub const PRIORITY_PONYTAIL: u32 = 53;
/// ask-user-question 结构化问卷扩展的注册优先级。
pub const PRIORITY_ASK_USER_QUESTION: u32 = 52;
/// ssh-remote 远程工具族与隧道扩展的注册优先级。
pub const PRIORITY_SSH_REMOTE: u32 = 51;
/// doc-helper 按需文档查询扩展的注册优先级。
pub const PRIORITY_DOC_HELPER: u32 = 50;
/// processes 后台进程监督扩展的注册优先级。
pub const PRIORITY_PROCESSES: u32 = 49;
/// hardware 芯片手册本地检索扩展的注册优先级。
pub const PRIORITY_HARDWARE: u32 = 48;
/// papers 文献检索与全文获取扩展的注册优先级。
pub const PRIORITY_PAPERS: u32 = 47;
/// debug 调试工具集扩展注册优先级。
pub const PRIORITY_DEBUG: u32 = 46;
/// review 入站评审（拉取 PR / issue 评审，可回帖）扩展的注册优先级。
pub const PRIORITY_REVIEW: u32 = 45;
/// worktree 工作副本扩展的注册优先级。
pub const PRIORITY_WORKTREE: u32 = 44;
/// pr 交付闭环（提交 / 推 / PR / 跟 CI）扩展的注册优先级。
pub const PRIORITY_PR: u32 = 43;
/// auto-title 会话首轮自动命名扩展的注册优先级。
pub const PRIORITY_AUTO_TITLE: u32 = 42;
/// acp 编辑器协议服务端（`prux acp` 子命令）扩展的注册优先级。
pub const PRIORITY_ACP: u32 = 41;
/// backup 用户资产打包 / 恢复扩展的注册优先级。
pub const PRIORITY_TOOL_SEARCH: u32 = 40;
/// codemode 工具编排扩展的注册优先级。
pub const PRIORITY_CODEMODE: u32 = 39;
/// jet 规划/实现双模型路由扩展的注册优先级。
pub const PRIORITY_JET: u32 = 38;
/// image-route 按请求里有无图片切换模型扩展的注册优先级。
pub const PRIORITY_IMAGE_ROUTE: u32 = 37;
/// banner（静态 art）启动横幅扩展的注册优先级。
pub const PRIORITY_BACKUP: u32 = 36;
/// rollback 回合文件检查点扩展的注册优先级。
pub const PRIORITY_ROLLBACK: u32 = 35;
/// shake 手动丢弃重内容扩展的注册优先级。
pub const PRIORITY_SHAKE: u32 = 34;
/// rpc JSONL 服务端（`prux rpc` 子命令）扩展的注册优先级。
pub const PRIORITY_RPC: u32 = 33;
/// terminal 持久 PTY 终端扩展的注册优先级。
pub const PRIORITY_TERMINAL: u32 = 32;
/// channels Telegram 桥扩展的注册优先级。
pub const PRIORITY_CHANNELS: u32 = 31;
/// trace 可验证会话审计链扩展的注册优先级。
pub const PRIORITY_TRACE: u32 = 30;
/// tool_search 延迟工具检索扩展的注册优先级。
pub const PRIORITY_BANNER: u32 = 20;
/// bouncyballs-banner 启动横幅扩展的注册优先级：比静态版小一档，后注册故默认生效。
pub const PRIORITY_BANNER_BOUNCY: u32 = 16;
/// footer(rich) 底栏布局的注册优先级，三者中值大者先注册。
pub const PRIORITY_FOOTER_RICH: u32 = 15;
/// footer(minimal) 底栏布局的注册优先级，只显示模型统计行。
pub const PRIORITY_FOOTER_MINIMAL: u32 = 13;
/// footer(normal) 底栏布局的注册优先级，值最小故为默认底栏。
pub const PRIORITY_FOOTER_NORMAL: u32 = 10;

#[cfg(feature = "gui")]
/// pet 桌面宠物扩展的注册优先级（仅桌面 GUI 编译）。
pub const PRIORITY_PET: u32 = 21;

/// 主题样式键与缺省色
pub(crate) const DIM: (&str, &str) = ("dim", "#666666");
/// 成功/正常状态样式键，缺省绿色（下载完成、git 分支、费用等）。
pub(crate) const SUCCESS: (&str, &str) = ("success", "#b5bd68");
/// 强调/进行中状态样式键，缺省青色（横幅、目录名、token 速率等）。
pub(crate) const ACCENT: (&str, &str) = ("accent", "#8abeb7");
/// 次要信息样式键，缺省灰色（提示、计数、系统标记等）。
pub(crate) const MUTED: (&str, &str) = ("muted", "#999999");
/// 失败/错误状态样式键，缺省红色（下载失败、错误统计等）。
pub(crate) const ERROR: (&str, &str) = ("error", "#cc6666");
/// 警告状态样式键，缺省黄色（如高上下文占用提示）。
pub(crate) const WARNING: (&str, &str) = ("warning", "#ffff00");

/// 普通扩展工厂集合：插件模块用 `#[linkme::distributed_slice]` 自声明，
/// 启动时经 [`register_all`] 按 priority 降序注册。
#[linkme::distributed_slice]
pub static EXTENSION_FACTORIES: [ExtensionFactory];

/// 底栏扩展工厂集合：语义同 [`EXTENSION_FACTORIES`]。
#[linkme::distributed_slice]
pub static FOOTER_FACTORIES: [FooterFactory];

/// 横幅扩展工厂集合：语义同 [`EXTENSION_FACTORIES`]。
#[linkme::distributed_slice]
pub static BANNER_FACTORIES: [BannerFactory];

/// 普通扩展工厂条目（分布式切片元素）。
///
/// `priority` 值越大越先注册。注册顺序影响两类语义：
/// - footer 互斥：注册时新启用者会禁用已启用 footer，**最后注册的启用者生效**，
///   因此想作为默认底栏的 footer 应给最低 priority（最后注册）；
/// - 面板条目/同名命令的先到先得展示顺序。
#[derive(Clone, Copy)]
pub struct ExtensionFactory {
    /// 注册优先级，值越大越先注册。
    pub priority: u32,
    /// 惰性构造扩展实例的工厂函数。
    pub make: fn() -> Arc<dyn Extension>,
}

/// 底栏扩展工厂条目：语义同 [`ExtensionFactory`]。
#[derive(Clone, Copy)]
pub struct FooterFactory {
    /// 注册优先级，值越大越先注册。
    pub priority: u32,
    /// 惰性构造底栏扩展实例的工厂函数。
    pub make: fn() -> Arc<dyn FooterExtension>,
}

/// 横幅扩展工厂条目：语义同 [`ExtensionFactory`]。
#[derive(Clone, Copy)]
pub struct BannerFactory {
    /// 注册优先级，值越大越先注册。
    pub priority: u32,
    /// 惰性构造横幅扩展实例的工厂函数。
    pub make: fn() -> Arc<dyn BannerExtension>,
}

/// 启动时注册全部内置扩展：遍历分布式切片，按 priority 降序（值大者先）注册。
///
/// main 入口在 CLI flag 解析前调用（动态 flag 注入依赖已启用扩展声明）。
pub fn register_all() {
    let mut exts: Vec<ExtensionFactory> = EXTENSION_FACTORIES.iter().copied().collect();
    exts.sort_by_key(|f| std::cmp::Reverse(f.priority));
    for f in exts {
        extensions::register_extension_arc((f.make)());
    }

    let mut footers: Vec<FooterFactory> = FOOTER_FACTORIES.iter().copied().collect();
    footers.sort_by_key(|f| std::cmp::Reverse(f.priority));
    for f in footers {
        extensions::register_footer_extension_arc((f.make)());
    }

    let mut banners: Vec<BannerFactory> = BANNER_FACTORIES.iter().copied().collect();
    banners.sort_by_key(|f| std::cmp::Reverse(f.priority));
    for f in banners {
        extensions::register_banner_extension_arc((f.make)());
    }
}

/// 取命令之后的参数（原文首段为命令名，参数保留原大小写；无参数返回空串）
pub fn command_arg(cmd: &str) -> &str {
    match cmd.trim().split_once(char::is_whitespace) {
        Some((_, arg)) => arg.trim(),
        None => "",
    }
}
