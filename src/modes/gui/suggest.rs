//! 输入框补全提示：`/` 命令、`@` 文件路径。
//!
//! 只做「识别触发词 + 给候选」，插入/执行由视图层负责（见 [`super::app`]）。
//! 匹配规则与 TUI 一致：`/` 按字符顺序模糊匹配（[`crate::utils::fuzzy`]），
//! `@` 走同一套后台遍历与路径打分（[`crate::utils::path_suggest`]），都不是简单前缀。

use crate::{
    core::prompt_history::HistoryEntry,
    utils::{
        display::flatten_line,
        fuzzy::fuzzy_filter,
        path_suggest::{self, is_at_token_start, is_autocomplete_separator},
    },
};

/// `/history` 面板里的控制词：(词, 描述, 是否影响所有项目)。
///
/// 加 `@` 前缀是为了与自由文本搜索词**分层**：否则 `clear` 这类很可能会出现在
/// prompt 里的词（“clear the cache”）会从「搜索词」变成「删除动作」。
pub const HISTORY_ACTIONS: [(&str, &str, bool); 2] = [
    ("@clear", "Remove prompt history for this project", false),
    (
        "@clear-all",
        "Remove ALL prompt history files (every project)",
        true,
    ),
];

/// 候选面板最多显示几条。
pub const MAX_ITEMS: usize = 40;

/// 有独立 GUI 面板入口的扩展命令：`/` 面板与 Ctrl-M 命令面板里都列（同一个动作两个入口）。
///
/// 它们已经作为内置命令写在 [`COMMANDS`] 里，所以扩展注册表里的同名命令在拼候选时被排除
/// （见 [`crate::modes::slash::candidates`] 的 `exclude`），不然 `/skills` 会出现两条。
pub const PANEL_COMMANDS: &[&str] = &["skills", "extension", "settings"];

/// 内置命令声明的子命令：`(命令名, 子命令, 说明)`，按声明顺序。
///
/// GUI 侧只有 `/session` 有二级候选（与终端 UI 的分发一一对应）；
/// 扩展命令声明的子命令从扩展注册表里取（见 `app::suggest::subcommand_defs`）。
const BUILTIN_SUBCOMMANDS: &[(&str, &str, &str)] = &[
    ("session", "statistics", "Show current session info"),
    (
        "session",
        "rm-current",
        "Delete the current session (confirm)",
    ),
    (
        "session",
        "rm-project",
        "Delete every session of this project (confirm)",
    ),
    (
        "session",
        "rm-all",
        "Delete every session of every project (confirm)",
    ),
];

/// GUI 支持的斜杠命令：名字（不含 `/`）+ 说明。
/// 与 TUI 的命令集对齐（`dock` 没有桌面等价物，除了它全部列出）；
/// `usage` / `debug` 这类扩展命令由扩展注册，启用后才出现在候选里。
pub const COMMANDS: &[(&str, &str)] = &[
    ("new", "New session"),
    ("resume", "Switch session"),
    ("model", "Select model"),
    ("thinking", "Set thinking level"),
    ("compact", "Compact context"),
    ("copy", "Copy last reply"),
    (
        "session",
        "Session info / delete sessions (statistics|rm-current|rm-project|rm-all)",
    ),
    ("name", "Rename current session"),
    ("clone", "Clone current branch"),
    ("fork", "Fork current session"),
    ("label", "Set/clear session label (<entryId> [label])"),
    ("tree", "Session tree"),
    ("import", "Import session file"),
    ("export", "Export session (HTML)"),
    ("share", "Share session (gist)"),
    ("history", "Search prompt history"),
    ("giff", "Review uncommitted changes"),
    ("cwd", "Change the working directory (<path>)"),
    ("trust", "Trust the current project"),
    ("reload", "Reload skills, extensions and context"),
    ("theme", "Show/switch theme (<dark|light>)"),
    ("settings", "Open settings"),
    ("extension", "Enable/disable extensions"),
    ("skills", "Enable/disable skills"),
    ("scoped-models", "Models for Ctrl-P cycling"),
    ("login", "Store an API key for a provider"),
    ("logout", "Remove stored API key for a provider"),
    ("changelog", "Show changelog entries"),
    ("hotkeys", "Show keybindings"),
    ("bug", "Report a bug (collects diagnostics, exports a zip)"),
    ("dock", "Toggle the dock panel"),
    ("panel", "Toggle the right panel"),
    ("sidebar", "Toggle session list"),
    ("quit", "Quit"),
];

/// 触发词类型。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trigger {
    /// `/` 开头的 GUI 命令
    Command,
    /// `@` 开头的文件路径
    File,
    /// `/<命令> ` 之后的子命令（扩展命令声明的二级候选）
    Subcommand,
    /// `/history [关键词]` 的 prompt 历史候选
    History,
}

impl Trigger {
    /// 采纳候选后是否立即提交：命令与子命令补全即执行，`@` 文件与历史只补全。
    pub fn submits_after_apply(self) -> bool {
        matches!(self, Trigger::Command | Trigger::Subcommand)
    }
}

/// 一条候选。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// 展示的主文本（命令名、文件名、子命令名）
    pub label: String,
    /// 右侧灰色说明
    pub detail: String,
    /// 写回输入框的文本（不含触发符与尾随空格）：命令是 `/名字`，文件是带目录前缀的路径
    pub insert: String,
}

/// 当前补全状态。
#[derive(Clone, Debug)]
pub struct Suggest {
    /// 触发词类型
    pub trigger: Trigger,
    /// 替换区间起点（全文字节）：命令/文件是触发符位置，子命令是**整行命令的 `/`**
    /// （补全时整段重写，重复采纳也不会把命令名和子命令粘在一起）
    pub start: usize,
    /// 子命令面板所属的命令名（不含 `/`）；其它触发词为空串
    pub command: String,
    /// 触发符之后已输入的串（过滤用）
    pub query: String,
    /// 候选列表
    pub items: Vec<Item>,
    /// 当前选中项下标
    pub selected: usize,
    /// 该面板来自移除 `@` 后的文件 token（虚拟触发，替换按 token 起点算）
    pub virtual_trigger: bool,
}

/// 光标前最后一个 token 的起点。
fn token_start(text: &str) -> usize {
    text.rfind(['\n', ' ']).map_or(0, |index| index + 1)
}

/// 识别光标前的触发词，返回类型、起点（全文字节）与已输入前缀。
///
/// `/` 只在行首生效（与命令行习惯一致），`@` 可以在行内任意位置，但必须落在 token 起始
/// （`user@example.com` 不算）且其后到光标为止没有分隔符（空白或 CJK 标点）。
/// `!` / `!!` 是 shell 命令，没有候选，不触发面板。
pub fn detect(text_before_cursor: &str) -> Option<(Trigger, usize, String)> {
    let start = token_start(text_before_cursor);
    let token = &text_before_cursor[start..];

    // 只看本行 `/` 之前的部分：行首缩进忽略（同终端 UI），行中出现的 `/` 不算
    let line_prefix = match text_before_cursor[..start].rfind('\n') {
        Some(index) => &text_before_cursor[index + 1..start],
        None => &text_before_cursor[..start],
    };

    if line_prefix.trim().is_empty()
        && let Some(rest) = token.strip_prefix('/')
    {
        return Some((Trigger::Command, start, rest.to_string()));
    }

    let at = text_before_cursor.rfind('@')?;
    if !is_at_token_start(text_before_cursor, at) {
        return None;
    }

    let rest = &text_before_cursor[at + 1..];
    if rest.contains(is_autocomplete_separator) {
        return None;
    }

    Some((Trigger::File, at, rest.to_string()))
}

/// 命令候选：`candidates`（内置 + 扩展命令 + 技能 + 提示词模板，由
/// [`crate::modes::slash::candidates`] 拼装）一起做字符顺序匹配并按匹配质量排序。
///
/// 名字不含前导 `/`。技能名以 `skill:` 开头时按裸名参与匹配
/// （`/idea` 不得因 `skill:` 里的字符误命中），显式查 `skill:` 前缀时仍按全名匹配。
pub fn commands_with(candidates: &[(String, String)], query: &str) -> Vec<Item> {
    let all: Vec<(&str, &str)> = candidates
        .iter()
        .map(|(name, detail)| (name.as_str(), detail.as_str()))
        .collect();
    let explicit_skill = query.trim().to_lowercase().starts_with("skill:");
    fuzzy_filter(&all, query, move |(name, _): &(&str, &str)| {
        if explicit_skill {
            name
        } else {
            name.strip_prefix("skill:").unwrap_or(name)
        }
    })
    .into_iter()
    .take(MAX_ITEMS)
    .map(|(name, detail)| Item {
        label: format!("/{name}"),
        detail: (*detail).to_string(),
        insert: format!("/{name}"),
    })
    .collect()
}

/// 识别 `/history [关键词]`：返回（整行起点、关键词）。
///
/// 只认行首的 `/history` 及其后紧跟的空白（`/historyfoo` 不算没写完的命令），
/// 关键词可含空格——历史面板是「整行替换」，所以起点恒为本行行首。
pub fn detect_history(text_before_cursor: &str) -> Option<(usize, String)> {
    let start = text_before_cursor.rfind('\n').map_or(0, |index| index + 1);
    let rest = text_before_cursor[start..].strip_prefix("/history")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }

    Some((start, rest.trim_start().to_string()))
}

/// 历史条目对应的控制词（`@clear` / `@clear-all`）；普通历史文本返回 `None`。
pub fn history_action(text: &str) -> Option<(&'static str, &'static str, bool)> {
    HISTORY_ACTIONS
        .iter()
        .find(|(name, _, _)| *name == text)
        .copied()
}

/// 控制词候选：查询以 `@` 开头且是某个控制词的**前缀**时才命中。
///
/// 无匹配返回 `None`（而不是空列表）：那样 `/history @foo` 会退化成搜历史正文里的
/// `@foo`，而不是把用户卡在一个空面板上。
pub fn history_action_items(query: &str) -> Option<Vec<Item>> {
    let query = query.trim().to_lowercase();
    if !query.starts_with('@') {
        return None;
    }

    let items: Vec<Item> = HISTORY_ACTIONS
        .iter()
        .filter(|(name, _, _)| name.starts_with(&query))
        .map(|(name, detail, _)| Item {
            label: (*name).to_string(),
            detail: (*detail).to_string(),
            insert: (*name).to_string(),
        })
        .collect();
    (!items.is_empty()).then_some(items)
}

/// 历史候选：**空白分词 + 子串 AND**（大小写不敏感），最近优先；空查询 = 全部。
///
/// 主文本压平成单行（多行 prompt 不撑破行高），`insert` 保留原文（多行条目补全后仍是多行）。
pub fn history_items(history: &[HistoryEntry], query: &str) -> Vec<Item> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();

    history
        .iter()
        .rev()
        .filter(|entry| {
            let lower = entry.text.to_lowercase();
            tokens.iter().all(|token| lower.contains(token.as_str()))
        })
        .take(MAX_ITEMS)
        .map(|entry| Item {
            label: flatten_line(&entry.text),
            detail: String::new(),
            insert: entry.text.clone(),
        })
        .collect()
}

/// 识别 `/命令 <子命令查询>`，返回（整行命令起点、命令名、查询词）。
///
/// 规则同 TUI：命令名后必须有空白；查询只取第一个词，出现第二个空白
/// （`/goal pause ` 已在写自由参数）就返回 `None`。
/// 起点取行首 `/` 而不是命令名后的空白：采纳候选时整段 `/命令 查询词` 一起重写，
/// 因此命令名与子命令永远不会被拼接成 `/agentssettings`。
pub fn detect_subcommand(text_before_cursor: &str) -> Option<(usize, String, String)> {
    let line_start = text_before_cursor.rfind('\n').map_or(0, |index| index + 1);
    let rest = text_before_cursor[line_start..].strip_prefix('/')?;
    let (name, after) = rest.split_once(char::is_whitespace)?;
    if name.is_empty() {
        return None;
    }

    let query = after.trim_start();
    if query.contains(char::is_whitespace) {
        return None;
    }

    Some((line_start, name.to_string(), query.to_string()))
}

/// 内置命令声明的子命令 `(名字, 说明)`；命令未声明子命令时返回空。
pub fn builtin_subcommands(command: &str) -> Vec<(String, String)> {
    BUILTIN_SUBCOMMANDS
        .iter()
        .filter(|(name, _, _)| *name == command)
        .map(|(_, sub, detail)| ((*sub).to_string(), (*detail).to_string()))
        .collect()
}

/// 子命令候选：`defs` 是命令声明的 `(名字, 说明)`，按声明顺序做模糊匹配。
///
/// 候选只写子命令名（插入位置在命令名之后），说明进右侧灰字。
pub fn subcommands(defs: &[(String, String)], query: &str) -> Vec<Item> {
    fuzzy_filter(
        defs,
        &query.to_lowercase(),
        |(name, _): &(String, String)| name.as_str(),
    )
    .into_iter()
    .take(MAX_ITEMS)
    .map(|(name, detail)| Item {
        label: name.clone(),
        detail: detail.clone(),
        insert: name.clone(),
    })
    .collect()
}

/// 后台文件扫描结果 → 候选：主文本取文件名（同 TUI），说明行是路径，补全写回完整路径。
pub fn file_items(hits: Vec<path_suggest::Candidate>) -> Vec<Item> {
    hits.into_iter()
        .map(|candidate| Item {
            label: candidate.name,
            detail: candidate.display,
            insert: candidate.insert,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 行首的 `/` 才算触发（行首缩进忽略）；行中的 `/` 与 shell 的 `!` `!!` 都不触发。
    #[test]
    fn detects_line_start_triggers() {
        assert_eq!(detect("/mo"), Some((Trigger::Command, 0, "mo".to_string())));
        // 行首缩进：同终端 UI，忽略前导空白但锚点指回原位
        assert_eq!(
            detect("   /mo"),
            Some((Trigger::Command, 3, "mo".to_string()))
        );
        assert_eq!(detect("看下 /usr 里的东西"), None);
        assert_eq!(detect("!ls"), None);
        assert_eq!(detect("!!ls"), None);
        assert_eq!(detect("echo !x"), None);
    }

    /// `@` 行内也触发，起点按 token 算。
    #[test]
    fn detects_at_anywhere_in_line() {
        assert_eq!(
            detect("改一下 @src/ma"),
            // 「改一下 」是 3×3 字节 + 空格 = 10
            Some((Trigger::File, 10, "src/ma".to_string()))
        );
        assert_eq!(
            detect("第一行\n@lib"),
            // 「第一行」9 字节 + 换行
            Some((Trigger::File, 10, "lib".to_string()))
        );
    }

    /// 子命令只在行首 `/命令 ` 后第一个词内生效：锚点固定在命令名后的第一个空白（多敲的空格会被归一化）。
    #[test]
    fn detects_subcommand_after_command_name() {
        // 起点是整行命令的 `/`：采纳候选时整段 `/命令 查询词` 一起重写
        assert_eq!(
            detect_subcommand("/goal p"),
            Some((0, "goal".to_string(), "p".to_string()))
        );
        // 空查询（刚敲完空格）也弹面板；多敲的空格不影响起点
        assert_eq!(
            detect_subcommand("/goal "),
            Some((0, "goal".into(), String::new()))
        );
        assert_eq!(
            detect_subcommand("/goal  p"),
            Some((0, "goal".to_string(), "p".to_string()))
        );
        // 第二行上的命令：起点跟着行走（「第一行\n」是 3×3 字节 + 换行）
        assert_eq!(
            detect_subcommand("第一行\n/agents se"),
            Some((10, "agents".to_string(), "se".to_string()))
        );
        // 第二个词已开始（在写自由参数）/ 行中 / 不是斜杠命令：不提示
        assert_eq!(detect_subcommand("/goal pause "), None);
        assert_eq!(detect_subcommand("看下 /goal p"), None);
        assert_eq!(detect_subcommand("@goal p"), None);
    }

    /// 子命令补全只重写起点之后的命令前缀：重复采纳不会把命令名和子命令粘在一起。
    #[test]
    fn subcommand_apply_is_idempotent() {
        for text in ["/agents ", "/agents se", "/agentssettings "] {
            let mut editor = crate::modes::gui::text_edit::Editor::new();
            editor.insert(text);
            let (start, command, _) = detect_subcommand(&editor.text_before_cursor()).unwrap_or((
                0,
                "agents".to_string(),
                String::new(),
            ));
            editor.replace_byte_range(start..editor.cursor_byte(), "/agents settings ");
            assert_eq!(editor.text(), "/agents settings ", "起点: {start}");
            let _ = command;
        }
    }

    /// 子命令候选按声明顺序模糊匹配，主文本只有子命令名（插入位置在命令名之后）。
    #[test]
    fn subcommand_candidates_keep_declared_order() {
        let defs = vec![
            ("pause".to_string(), "Pause the goal".to_string()),
            ("resume".to_string(), "Resume it".to_string()),
        ];
        let all = subcommands(&defs, "");
        assert_eq!(all[0].label, "pause");
        assert_eq!(all[0].detail, "Pause the goal");
        assert_eq!(all.len(), 2);
        assert_eq!(subcommands(&defs, "res")[0].label, "resume");
        assert!(subcommands(&defs, "zzz").is_empty());
    }

    /// 内置 `/session` 声明了二级候选（GUI 不读终端 UI 的命令表，得自己挂一份）。
    #[test]
    fn builtin_session_subcommands() {
        let subs = builtin_subcommands("session");
        let names: Vec<&str> = subs.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            vec!["statistics", "rm-current", "rm-project", "rm-all"]
        );
        assert!(builtin_subcommands("model").is_empty());
    }

    /// 命令与子命令采纳后立即提交，`@` 文件只补全。
    #[test]
    fn only_command_like_triggers_submit() {
        assert!(Trigger::Command.submits_after_apply());
        assert!(Trigger::Subcommand.submits_after_apply());
        assert!(!Trigger::File.submits_after_apply());
    }

    /// `/` 面板的候选表（不含技能与模板）：内置命令 + 已启用扩展命令。
    fn panel_candidates() -> Vec<(String, String)> {
        crate::modes::slash::candidates(COMMANDS, PANEL_COMMANDS, &[], &[])
    }

    /// 命令候选：字符顺序命中即可，按匹配质量排序，带 `/` 前缀展示。
    #[test]
    fn commands_match_in_order_by_quality() {
        let candidates = panel_candidates();
        let all = commands_with(&candidates, "");
        assert_eq!(all.len(), candidates.len().min(MAX_ITEMS));
        assert_eq!(all[0].label, "/new");
        // 模糊命中：`mdl` 的项目符号顺序命中 `/model`
        assert_eq!(commands_with(&candidates, "mdl")[0].label, "/model");
        // 同分/近分时词边界命中的排前面
        let re: Vec<String> = commands_with(&candidates, "re")
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert_eq!(re[0], "/resume");
        assert!(re.contains(&"/tree".to_string()));
        // 乱序不算命中
        assert!(commands_with(&candidates, "zzz").is_empty());
        assert!(commands_with(&candidates, "dle").is_empty());
        // 配置类命令也在 `/` 面板里（TUI 对齐）；Ctrl-M 面板只额外保留三个独立面板入口
        assert_eq!(commands_with(&candidates, "settings")[0].label, "/settings");
        assert!(COMMANDS.iter().any(|(name, _)| *name == "trust"));
        assert!(COMMANDS.iter().any(|(name, _)| *name == "cwd"));
    }

    /// 技能候选按裸名参与模糊匹配，不因 `skill:` 前缀误命中。
    #[test]
    fn skills_match_by_bare_name() {
        let skills = vec![
            (
                "deep-research".to_string(),
                "Multi-agent deep research".to_string(),
            ),
            ("research-idea".to_string(), "Refine idea".to_string()),
        ];
        let candidates = crate::modes::slash::candidates(COMMANDS, PANEL_COMMANDS, &skills, &[]);
        let labels: Vec<String> = commands_with(&candidates, "idea")
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert!(labels.contains(&"/skill:research-idea".to_string()));
        assert!(!labels.contains(&"/skill:deep-research".to_string()));
        // 显式写 skill: 时按完整名称匹配
        let explicit: Vec<String> = commands_with(&candidates, "skill:deep")
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert_eq!(explicit, vec!["/skill:deep-research"]);
    }

    /// 提示词模板也进 `/` 面板候选（与命令同名的不列，分发永远轮不到它）。
    #[test]
    fn prompt_templates_appear_as_command_candidates() {
        let templates = vec![
            ("review".to_string(), "Review code".to_string()),
            ("model".to_string(), "Shadowed by the command".to_string()),
        ];
        let candidates = crate::modes::slash::candidates(COMMANDS, PANEL_COMMANDS, &[], &templates);
        let labels: Vec<String> = commands_with(&candidates, "review")
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert_eq!(labels, vec!["/review"]);
        let labels: Vec<String> = commands_with(&candidates, "model")
            .into_iter()
            .map(|item| item.label)
            .collect();
        // 只留命令那条（同名模板被剔除），不会出现两个 `/model`
        assert_eq!(labels.iter().filter(|label| *label == "/model").count(), 1);
    }

    /// 触发词识别：`/` 只在行首，`@` 行内任意位置。
    #[test]
    fn detect_requires_line_start_for_commands() {
        assert!(detect("abc /new").is_none());
        // 参数段不触发命令面板（`/session 2` 的 token 是 `2`）
        assert!(detect("/session 2").is_none());
        assert_eq!(detect("/ne").map(|d| d.0), Some(Trigger::Command));
        assert!(detect("第一行\n!/ls").is_none());
        assert_eq!(detect("第一行\n/x").map(|d| d.0), Some(Trigger::Command));
    }

    /// `@` 只在 token 起始触发：邮箱、模式后、已经敲了分隔符的都不算。
    #[test]
    fn detect_at_requires_token_start() {
        // 邮箱里的 `@` 不是补全触发符
        assert!(detect("user@example.com").is_none());
        // 包装符后仍算 token 起始（与 TUI 一致）
        assert_eq!(
            detect("见 (@sr").map(|d| (d.0, d.2)),
            Some((Trigger::File, "sr".into()))
        );
        // CJK 标点也是分隔符：查询只剩标点之后的部分
        assert_eq!(
            detect("看看，@src").map(|d| (d.0, d.2)),
            Some((Trigger::File, "src".into()))
        );
        // 已经敲了分隔符：面板不弹（路径里不允许带空白）
        assert!(detect("@my dir").is_none());
    }

    /// 文件候选：主文本是文件名、说明是路径。
    #[test]
    fn file_items_use_name_and_path() {
        let hits = vec![path_suggest::Candidate {
            name: "b.png".into(),
            display: "a/b.png".into(),
            insert: "a/b.png".into(),
        }];

        let all = file_items(hits);
        assert_eq!(all[0].label, "b.png");
        assert_eq!(all[0].detail, "a/b.png");
        assert_eq!(all[0].insert, "a/b.png");
    }

    /// `/history` 只在行首、且命令名后是空白或结尾时接管；`/historyfoo` 还得走命令候选。
    #[test]
    fn history_triggers_on_exact_command_only() {
        assert_eq!(detect_history("/history"), Some((0, String::new())));
        assert_eq!(detect_history("/history "), Some((0, String::new())));
        assert_eq!(
            detect_history("/history fix bug"),
            Some((0, "fix bug".to_string()))
        );
        assert_eq!(detect_history("/historyfoo"), None);
        // 第二行行首：起点跟着行走（「第一行\n」= 3×3 字节 + 换行）
        assert_eq!(
            detect_history("第一行\n/history bug"),
            Some((10, "bug".to_string()))
        );
        assert_eq!(detect_history("看下 /history"), None);
    }

    /// 历史候选：最近优先、空白分词 AND、大小写不敏感、搜整段 prompt（不只首行）。
    #[test]
    fn history_items_filter_tokens_and_keep_latest_first() {
        let history = vec![
            HistoryEntry {
                text: "fix the bug".into(),
                ts: 0,
            },
            HistoryEntry {
                text: "add tests\nwith BUG cases".into(),
                ts: 0,
            },
        ];

        let labels = |query: &str| -> Vec<String> {
            history_items(&history, query)
                .into_iter()
                .map(|item| item.label)
                .collect()
        };

        assert_eq!(labels(""), vec!["add tests with BUG cases", "fix the bug"]);
        assert_eq!(labels("bug fix"), vec!["fix the bug"], "词序无关");
        assert_eq!(labels("tests bug"), vec!["add tests with BUG cases"]);
        assert!(labels("zzz").is_empty(), "零匹配");
        // 多行条目：label 压平成单行，insert 保留换行
        assert_eq!(
            history_items(&history, "tests")[0].insert,
            "add tests\nwith BUG cases"
        );
    }

    /// 控制词只在 `@` 前缀下出现；`clear` 这类词仍是普通搜索词。
    #[test]
    fn history_control_words_only_for_at_prefix() {
        let names = |query: &str| -> Vec<String> {
            history_action_items(query)
                .unwrap_or_default()
                .into_iter()
                .map(|item| item.label)
                .collect()
        };

        assert_eq!(names("@cl"), vec!["@clear", "@clear-all"]);
        assert_eq!(names("@clear-all"), vec!["@clear-all"]);
        assert!(history_action_items("@foo").is_none(), "退回搜正文");
        assert!(history_action_items("clear").is_none());
        assert!(history_action_items("").is_none());

        // 采纳/执行时靠 insert 反查控制词
        assert_eq!(
            history_action("@clear-all").map(|(_, _, all)| all),
            Some(true)
        );
        assert_eq!(history_action("@clear").map(|(_, _, all)| all), Some(false));
        assert!(history_action("fix the bug").is_none());
    }
}
