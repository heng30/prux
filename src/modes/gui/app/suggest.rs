//! 输入补全面板：`/` 与 `@` 触发的候选重建、移动与采纳。
//!
//! 拆自 [`super::app`]：候选数据来自 [`super::suggest`]，这里只管交互状态。

use super::*;
use crate::{
    core,
    modes::slash,
    utils::path_suggest::{self, is_autocomplete_separator},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering as AtomicOrdering},
};

/// 命令声明的子命令候选：`(名字, 说明)` 按声明顺序；命令不存在或没声明则为空。
///
/// 内置优先（分发也是内置优先）：`/session` 的子命令挂在 GUI 的静态表里，
/// 避免被同名扩展命令的声明“借用”。
fn subcommand_defs(command: &str) -> Vec<(String, String)> {
    let builtin = suggest_engine::builtin_subcommands(command);
    if !builtin.is_empty() {
        return builtin;
    }

    core::extensions::registered_commands()
        .into_iter()
        .find(|candidate| candidate.name.eq_ignore_ascii_case(command))
        .map(|candidate| {
            candidate
                .subcommands
                .into_iter()
                .map(|sub| (sub.name.to_string(), sub.description.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

impl GuiApp {
    /// 按输入框当前内容重算补全面板：触发词变了或没有触发词就开关面板。
    pub(super) fn refresh_suggest(&mut self, cx: &mut Context<Self>) {
        // 面板开着时键入的是面板输入框，主输入框不会变，别覆盖面板状态
        if self.suggest.is_some() {
            return;
        }

        // 右侧 Files 面板的搜索框在吃键时，键入的不是输入卡片的内容，不该弹补全
        if self.panel_search_active() {
            return;
        }

        // 历史浏览（↑/↓ 载入 `/model` 这类历史）不该弹面板，否则抢走 ↑/↓ 焦点
        if self.editor.browsing_history() {
            self.suggest = None;
            self.cancel_file_scan();
            return;
        }

        let before = self.editor.text_before_cursor();
        // 已应用 `@` 文件补全且光标仍在 token 内：把移除的 `@` 放回视图再查候选，
        // 让目录/文件可以继续补全；实际文本不写回 `@`。
        let detected = if let Some((view, start)) = self.file_completion_view(&before) {
            Some((
                Trigger::File,
                start,
                String::new(),
                view[start + 1..].to_string(),
            ))
        } else {
            // `/history …` 优先：它也是行首 `/`，不先拦就会被当成命令候选（一敲空格就空面板）
            match suggest_engine::detect_history(&before) {
                Some((start, query)) => Some((Trigger::History, start, String::new(), query)),
                None => match suggest_engine::detect(&before) {
                    Some((trigger, start, query)) => Some((trigger, start, String::new(), query)),
                    // `/命令 ` 后的第一个词：扩展命令声明了子命令才弹二级候选
                    None => suggest_engine::detect_subcommand(&before).and_then(
                        |(start, command, query)| {
                            (!subcommand_defs(&command).is_empty()).then_some((
                                Trigger::Subcommand,
                                start,
                                command,
                                query,
                            ))
                        },
                    ),
                },
            }
        };

        let Some((trigger, start, command, query)) = detected else {
            self.suggest = None;
            self.suggest_dismissed = None;
            self.cancel_file_scan();
            return;
        };

        // 同一次触发被 Esc / 退格手动关掉后不再自动弹回；触发位置变了才重新生效
        if !suggest_allowed(self.suggest_dismissed, start) {
            self.suggest = None;
            return;
        }

        self.suggest_dismissed = None;

        // 面板输入框显示已输入的前缀，之后继续敲的字符都进它
        self.suggest_input = Editor::new();
        if !query.is_empty() {
            self.suggest_input.insert(&query);
        }

        self.rebuild_suggest(trigger, start, command, query, cx);
    }

    /// 面板开着时按面板输入框重算候选。
    pub(super) fn refresh_suggest_from_input(&mut self, cx: &mut Context<Self>) {
        let Some((trigger, start, command)) = self
            .suggest
            .as_ref()
            .map(|s| (s.trigger, s.start, s.command.clone()))
        else {
            return;
        };

        let query = self.suggest_input.text();
        self.rebuild_suggest(trigger, start, command, query, cx);
    }

    /// 输入变化后重算（IME 写入走这条）：面板开着按面板输入，否则按主输入框。
    pub(super) fn refresh_suggest_any(&mut self, cx: &mut Context<Self>) {
        if self.suggest.is_some() {
            self.refresh_suggest_from_input(cx);
        } else {
            self.refresh_suggest(cx);
        }
    }

    /// 当前文本是否来自移除 `@` 后的文件 token：返回 `(补回 @ 的视图, token 起点字节)`。
    fn file_completion_view(&self, text_before: &str) -> Option<(String, usize)> {
        completion_view(self.removed_file_trigger.as_ref(), text_before)
    }

    /// 这次补全面板是否建立在已移除 `@` 的目录 token 上。
    fn is_virtual_file_trigger(&self, trigger: Trigger, start: usize) -> bool {
        trigger == Trigger::File
            && self
                .file_completion_view(&self.editor.text_before_cursor())
                .is_some_and(|(_, virtual_start)| virtual_start == start)
    }

    /// 重算候选并写回面板状态（`start`/`trigger` 由触发时定下，之后不变）。
    pub(super) fn rebuild_suggest(
        &mut self,
        trigger: Trigger,
        start: usize,
        command: String,
        query: String,
        cx: &mut Context<Self>,
    ) {
        // 新一轮候选重建：作废还在跑的旧 `@` 扫描（File 分支会再派发新的）
        self.cancel_file_scan();

        let items = match trigger {
            Trigger::Command => {
                // 候选拼装（内置 → 扩展 → 技能 → 模板、重名谁优先）与 TUI 共用同一份实现；
                // 技能按裸名参与匹配（`/idea` 不会因 `skill:` 前缀误命中）
                // 技能与模板都取 worker 推来的那一份（与提交时的展开同源）
                let skills: Vec<(String, String)> = self
                    .skills
                    .iter()
                    .map(|skill| (skill.name.clone(), skill.description.clone()))
                    .collect();
                let templates: Vec<(String, String)> = self
                    .prompt_templates
                    .iter()
                    .map(|template| (template.name.clone(), template.description.clone()))
                    .collect();
                let candidates = slash::candidates(
                    suggest_engine::COMMANDS,
                    suggest_engine::PANEL_COMMANDS,
                    &skills,
                    &templates,
                );

                suggest_engine::commands_with(&candidates, &query)
            }
            Trigger::File => {
                // 与 TUI 同一套后台遍历（`utils::path_suggest`）：新结果回来前先留着上一批候选，
                // 否则每敲一个字都会闪一下「No matches」。面板还没开时留着空列表＝不开面板，
                // 有候选了才在 `apply_file_scan` 里开。
                self.scan_files(start, query.clone(), cx);
                self.suggest
                    .as_ref()
                    .filter(|old| old.trigger == Trigger::File)
                    .map(|old| old.items.clone())
                    .unwrap_or_default()
            }
            Trigger::Subcommand => suggest_engine::subcommands(&subcommand_defs(&command), &query),
            // 控制词优先；不是控制词就搜项目 prompt 历史。每次按键重读一遍历史文件
            // （几百条 JSONL，毫秒级），实时过滤比加缓存/失效逻辑简单
            Trigger::History => match suggest_engine::history_action_items(&query) {
                Some(items) => items,
                None => suggest_engine::history_items(
                    &core::prompt_history::load(
                        &self.cwd(),
                        settings_manager::read_settings_history_max_entries(),
                    ),
                    &query,
                ),
            },
        };

        // 没有候选就收起面板（同终端 UI）：`/` 命令、子命令与 `@` 文件的空结果都不该留一个空框。
        // `@` 文件候选要等后台扫描回来才知道有没有（见 `apply_file_scan`），扫描回来是空的就不开面板；
        // 历史面板零匹配时留在原地当搜索框用。
        if items.is_empty() && trigger != Trigger::History {
            self.close_empty_suggest();
            return;
        }

        // 同一触发词 + 同一前缀：保留选中项，避免每敲一个字符跳回第一行
        let keep = self
            .suggest
            .as_ref()
            .filter(|old| {
                old.trigger == trigger && old.query == query && old.items.len() == items.len()
            })
            .map(|old| old.selected)
            .unwrap_or(0);

        let selected = keep.min(items.len().saturating_sub(1));
        let virtual_trigger = self.is_virtual_file_trigger(trigger, start);
        self.suggest = Some(Suggest {
            trigger,
            start,
            command,
            query,
            items,
            selected,
            virtual_trigger,
        });
    }

    /// `@` 文件候选：派发后台扫描（先作废上一次，用户继续输入时旧 walk 尽快退出），
    /// 结果回来时若面板还在同一触发词、同一前缀下就填进去。
    pub(super) fn scan_files(&mut self, start: usize, query: String, cx: &mut Context<Self>) {
        self.cancel_file_scan();

        let cancel = Arc::new(AtomicBool::new(false));
        self.file_scan_cancel = Some(Arc::clone(&cancel));

        let cwd = self.cwd();
        let scanned = query.clone();
        cx.spawn(async move |this, cx| {
            let hits = cx
                .background_executor()
                .spawn(async move {
                    path_suggest::candidates(&scanned, &cwd, suggest_engine::MAX_ITEMS, &cancel)
                })
                .await;
            _ = this.update(cx, |this, cx| {
                this.apply_file_scan(start, query, hits, cx);
            });
        })
        .detach();
    }

    /// 扫描结果到位：面板已不是同一前缀（用户又输了几个字）就丢弃这一批。
    ///
    /// 面板还没开（这次 `@` 一个候选都还没有）时不提前开一个空面板：等这批结果真有条目才开。
    fn apply_file_scan(
        &mut self,
        start: usize,
        query: String,
        hits: Vec<path_suggest::Candidate>,
        cx: &mut Context<Self>,
    ) {
        match self.suggest.as_ref() {
            Some(suggest) => {
                if suggest.trigger != Trigger::File || suggest.query != query {
                    return;
                }
            }
            None => {
                let before = self.editor.text_before_cursor();
                let detected = match self.file_completion_view(&before) {
                    Some((view, virtual_start)) => Some((
                        Trigger::File,
                        virtual_start,
                        view[virtual_start + 1..].to_string(),
                    )),
                    None => suggest_engine::detect(&before),
                };
                if !pending_scan_matches(detected, self.suggest_dismissed, start, &query) {
                    return;
                }
            }
        }

        let items = suggest_engine::file_items(hits);
        let len = items.len();
        // 扫描回来是空：面板开着（还留着上一批候选）就收起，别留一个「No matches」的空框
        if len == 0 {
            if self.suggest.is_some() {
                self.close_empty_suggest();
                cx.notify();
            }
            return;
        }

        match self.suggest.as_mut() {
            Some(suggest) => {
                suggest.items = items;
                suggest.selected = suggest.selected.min(len - 1);
            }
            None => {
                // 面板新建：后续输入由面板输入框接管，前缀要先同步进去，
                // 否则收起时回填会用空前缀盖掉已经敲好的 `@前缀`。
                self.suggest_input = Editor::new();
                if !query.is_empty() {
                    self.suggest_input.insert(&query);
                }
                let virtual_trigger = self.is_virtual_file_trigger(Trigger::File, start);
                self.suggest = Some(Suggest {
                    trigger: Trigger::File,
                    start,
                    command: String::new(),
                    query,
                    items,
                    selected: 0,
                    virtual_trigger,
                });
            }
        }
        cx.notify();
    }

    /// 把面板输入框的查询词回填到主输入框（保持触发符 + 前缀的原文）。
    ///
    /// 面板开着时继续敲的字符只进面板输入框；面板关闭前不回填，刚敲的字就随面板一起消失。
    pub(super) fn restore_suggest_input(&mut self) {
        let Some(suggest) = self.suggest.clone() else {
            return;
        };

        let input = self.suggest_input.text();
        let text = match suggest.trigger {
            Trigger::Command => format!("/{input}"),
            Trigger::Subcommand => format!("/{} {input}", suggest.command),
            Trigger::File if suggest.virtual_trigger => input,
            Trigger::File => format!("@{input}"),
            Trigger::History => format!("/history {input}").trim_end().to_string(),
        };

        let end = self.editor.cursor_byte();
        let start = suggest.start.min(end);
        self.editor.replace_byte_range(start..end, &text);
    }

    /// 空结果收起面板（同终端 UI）：`/`、`@` 没候选就不留一个「No matches」的空框。
    /// 历史面板例外：零匹配时留在原地当搜索框用。
    pub(super) fn close_empty_suggest(&mut self) {
        if self
            .suggest
            .as_ref()
            .is_none_or(|s| s.trigger == Trigger::History)
        {
            return;
        }

        self.restore_suggest_input();
        self.suggest = None;
    }

    /// 作废进行中的 `@` 扫描（不阻塞：walk 在下一个条目处退出并丢弃结果）。
    pub(super) fn cancel_file_scan(&mut self) {
        if let Some(cancel) = self.file_scan_cancel.take() {
            cancel.store(true, AtomicOrdering::Relaxed);
        }
    }

    /// 上下移动补全选中项（越界回绕）。
    pub(super) fn move_suggestion(&mut self, delta: i32) {
        // 句柄先克隆：`suggest` 借着自己，滚动跟随还要用另一个字段
        let scroll = self.suggest_scroll.clone();
        let Some(suggest) = self.suggest.as_mut() else {
            return;
        };

        let len = suggest.items.len();
        if len == 0 {
            return;
        }

        let next = suggest.selected as i32 + delta;
        suggest.selected = next.clamp(0, len as i32 - 1) as usize;

        // 选中行超出面板时跟着滚，保证它始终在视口里
        overlay::reveal_row(&scroll, suggest.selected);
    }

    /// 把选中候选写进输入框：只补全，不执行（执行由 `submit` 负责）。
    /// `/` 命令与 `@` 文件都补一个尾随空格，便于接着输入。
    pub(super) fn apply_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(suggest) = self.suggest.clone() else {
            return;
        };

        let Some(item) = suggest.items.get(suggest.selected) else {
            return;
        };

        let end = self.editor.cursor_byte();
        let start = suggest.start.min(end);

        // 控制词（`@clear` / `@clear-all`）：Tab 只把词填进输入框，执行仍归 Enter（同 TUI）
        let action = suggest.trigger == Trigger::History
            && suggest_engine::history_action(&item.insert).is_some();

        // 子命令把 `/命令 查询词` 整段重写：命令名与子命令不会因重复采纳粘在一起
        let is_file = suggest.trigger == Trigger::File;
        let insert = match suggest.trigger {
            Trigger::Subcommand => format!("/{} {} ", suggest.command, item.insert),
            Trigger::Command => format!("{} ", item.insert),
            // 目录不带尾随空格，便于接着补全它的子路径（同 TUI）
            Trigger::File => file_completion_insert(&item.insert),
            // 历史：整行替换成 prompt 原文，不加尾随空格
            Trigger::History if action => format!("/history {}", item.insert),
            Trigger::History => item.insert.clone(),
        };
        let before_path = self
            .editor
            .text()
            .get(..start)
            .unwrap_or_default()
            .to_string();

        self.editor.replace_byte_range(start..end, &insert);
        self.removed_file_trigger = if is_file && item.insert.ends_with('/') {
            Some(RemovedFileTrigger {
                start,
                before: before_path,
                inserted: item.insert.clone(),
            })
        } else {
            None
        };
        self.suggest = None;
        // 填回去的 `/history @clear` 行首仍是同一个触发词：不压住这一位置，
        // 紧接着的重算会立刻把面板弹回来
        self.suggest_dismissed = action.then_some(suggest.start);
        self.marked_range = None;

        // 重算：命令补全完会换成子命令面板，子命令补全完则收起面板
        self.refresh_suggest(cx);
    }

    /// 面板里没有候选时按 Enter：把面板输入原样补成 `/命令 参数`（`@` 则是 `@路径`）写回输入框。
    ///
    /// 候选面板的分词只认触发符后的那段，`/session 2` 这种带参数的命令永远匹配不到候选；
    /// 不给这条出口的话，用户敲完参数就卡在「No matches」上，按 Enter 什么也不会发生。
    pub(super) fn commit_suggest_input(&mut self) {
        let Some(suggest) = self.suggest.clone() else {
            return;
        };

        let input = self.suggest_input.text();
        let text = match suggest.trigger {
            Trigger::Command => format!("/{input} "),
            Trigger::File if suggest.virtual_trigger => format!("{input} "),
            Trigger::File => format!("@{input} "),
            Trigger::Subcommand => format!("/{} {input} ", suggest.command),
            // 历史面板里没候选时没什么可补的，原样收手（别把 `/history …` 当 prompt 留下）
            Trigger::History => return,
        };

        let end = self.editor.cursor_byte();
        let start = suggest.start.min(end);
        self.editor.replace_byte_range(start..end, &text);
        self.suggest = None;
        self.suggest_dismissed = None;
        self.marked_range = None;
    }

    /// 鼠标移到候选行：高亮跟着走（与键盘共用 `selected`，只有一束高亮）。
    pub(super) fn hover_suggestion(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(suggest) = self.suggest.as_mut() {
            if suggest.selected == index {
                return;
            }
            suggest.selected = index;
            cx.notify();
        }
    }

    /// 点击候选：选中它并写入输入框。
    pub(super) fn pick_suggestion(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(suggest) = self.suggest.as_mut() {
            suggest.selected = index;
        }

        self.apply_suggestion(cx);
        cx.notify();
    }
}

/// 文件候选写回输入框的文本：目录保留尾随 `/` 便于继续补全，文件后补一个空格。
fn file_completion_insert(insert: &str) -> String {
    if insert.ends_with('/') {
        insert.to_string()
    } else {
        format!("{insert} ")
    }
}

/// 已移除 `@` 的文件 token 视图：上下文仍匹配当前文本时把 `@` 补回，供继续扫描内部路径。
fn completion_view(ctx: Option<&RemovedFileTrigger>, text_before: &str) -> Option<(String, usize)> {
    let ctx = ctx?;
    let end = text_before.len();
    if end < ctx.start || !text_before.starts_with(&ctx.before) {
        return None;
    }
    let token = &text_before[ctx.start..];
    if token.is_empty()
        || !token.starts_with(&ctx.inserted)
        || token.chars().any(is_autocomplete_separator)
    {
        return None;
    }
    Some((format!("{}@{}", ctx.before, token), ctx.start))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 目录补全后继续补全：路径本身以 `@` 开头时也保留字面 `@`，只补回被移除的触发符。
    #[test]
    fn completion_view_keeps_literal_at_in_path() {
        let ctx = RemovedFileTrigger {
            start: 0,
            before: String::new(),
            inserted: "@types/".to_string(),
        };
        assert_eq!(
            completion_view(Some(&ctx), "@types/g"),
            Some((format!("@{}", "@types/g"), 0))
        );
        assert_eq!(
            completion_view(Some(&ctx), "types/g"),
            None,
            "字面 @ 被删掉后不再沿用上下文"
        );
    }

    /// 补全写回输入框时不再带触发 `@`；目录不补空格，文件补一个空格。
    #[test]
    fn file_inserts_are_plain_paths() {
        for (insert, expected) in [
            ("src/main.rs", "src/main.rs "),
            ("src/", "src/"),
            ("@types/global.d.ts", "@types/global.d.ts "),
        ] {
            assert_eq!(file_completion_insert(insert), expected);
        }
    }
}
