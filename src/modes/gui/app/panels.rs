//! 右侧面板与列表选择器：设置 / 扩展 / 技能 / 模型 / 会话选择页的构建与提交。

use super::*;
use crate::{
    cli::args::thinking_level_description,
    core::{self, skills::Skill, tools},
    extensions::skills,
    utils::paths,
};
use std::collections::{HashMap, HashSet};

/// 扫描全部技能并算出给定过滤规则下的启用集合（`/skills` 面板用）。
///
/// 返回全部技能行与启用集合；两条路径都用
/// `skills::load_skills`，所以「勾选框说开着」和「实际加载到」必然一致。
/// 技能行：`(名称, 描述, 来源, 是否禁模型调用, SKILL.md 路径)`。
type SkillRow = (String, String, String, bool, String);

/// `/skills` 面板需要的数据：全部技能行 + 当前规则下启用的技能名。
type SkillsSnapshot = (Vec<SkillRow>, HashSet<String>);

impl GuiApp {
    /// 数值型设置：弹输入框，Space 触发后 Enter 解析写入（temperature 留空 = 清除）。
    pub(super) fn start_number_setting(&mut self, key: SettingKey, cx: &mut Context<Self>) {
        let current = match key {
            SettingKey::RetryMaxRetries => {
                settings_manager::read_settings_retry_max_retries().to_string()
            }
            SettingKey::Temperature => settings_manager::read_settings_temperature()
                .map(|value| value.to_string())
                .unwrap_or_default(),
            SettingKey::CompactReserve => {
                settings_manager::read_settings_compact_reserve().to_string()
            }
            SettingKey::CompactKeepRecent => {
                settings_manager::read_settings_compact_keep_recent().to_string()
            }
            _ => String::new(),
        };

        let mut editor = Editor::new();
        editor.insert(&current);
        editor.select_all();
        self.dialog = Some(SessionDialog::Number { key, editor });
        cx.notify();
    }

    /// Ctrl-S：把扩展/技能面板的草稿落盘（面板打开时按键先被覆盖层分支吃掉，
    /// 所以要在覆盖层分发之前调用）。
    pub(super) fn save_panel_drafts(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(draft) = self.extensions_draft.take() {
            let mut changed = 0usize;
            for (name, enabled) in draft {
                if core::extensions::is_extension_enabled(&name) != enabled {
                    core::extensions::set_extension_enabled(&name, enabled);
                    changed += 1;
                }
            }

            if changed > 0 {
                if let Err(error) = core::extensions::persist_extension_states() {
                    self.toast(
                        format!("Cannot save extension state: {error}"),
                        ToastKind::Error,
                        cx,
                    );
                }
                _ = self.cmd_tx.send(AgentCommand::RebuildTools);
            }

            self.overlay = None;
            self.toast(
                format!("Applied {changed} extension change(s)"),
                ToastKind::Success,
                cx,
            );
            cx.notify();
            return true;
        }

        if let Some(patterns) = self.scoped_draft.take() {
            match settings_manager::write_enabled_models(Some(&patterns)) {
                Ok(()) => {
                    self.overlay = None;
                    self.toast(
                        format!("Model scope saved ({} enabled)", patterns.len()),
                        ToastKind::Success,
                        cx,
                    );
                }
                Err(error) => self.toast(
                    format!("Cannot write settings: {error}"),
                    ToastKind::Error,
                    cx,
                ),
            }
            cx.notify();
            return true;
        }

        if let Some(rules) = self.skills_draft.take() {
            match settings_manager::write_settings_skills(&rules) {
                Ok(()) => {
                    _ = self.cmd_tx.send(AgentCommand::Reload {
                        context_files: Vec::new(),
                        skills: Vec::new(),
                        system_prompt: None,
                        append_system_prompt: None,
                    });
                    self.overlay = None;
                    self.toast("Skill rules saved", ToastKind::Success, cx);
                }
                Err(error) => self.toast(
                    format!("Cannot write settings: {error}"),
                    ToastKind::Error,
                    cx,
                ),
            }
        }

        cx.notify();
        true
    }

    /// 数值设置落盘：解析失败只报错，对话框保留以便改回来。
    pub(super) fn confirm_number_setting(
        &mut self,
        key: SettingKey,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let value = text.trim();
        let result: Result<(), String> = match key {
            SettingKey::RetryMaxRetries => value
                .parse::<u32>()
                .map_err(|_| "needs a non-negative integer".to_string())
                .and_then(|v| {
                    settings_manager::write_settings_retry_max_retries(v).map_err(|e| e.to_string())
                }),
            SettingKey::Temperature => {
                if value.is_empty() {
                    settings_manager::write_settings_temperature(None).map_err(|e| e.to_string())
                } else {
                    value
                        .parse::<f64>()
                        .map_err(|_| "needs a decimal number".to_string())
                        .and_then(|v| {
                            settings_manager::write_settings_temperature(Some(v))
                                .map_err(|e| e.to_string())
                        })
                }
            }
            SettingKey::CompactReserve => value
                .parse::<u32>()
                .map_err(|_| "needs a non-negative integer".to_string())
                .and_then(|v| {
                    settings_manager::write_settings_compact_reserve(v).map_err(|e| e.to_string())
                }),
            SettingKey::CompactKeepRecent => value
                .parse::<u32>()
                .map_err(|_| "needs a non-negative integer".to_string())
                .and_then(|v| {
                    settings_manager::write_settings_compact_keep_recent(v)
                        .map_err(|e| e.to_string())
                }),
            _ => Ok(()),
        };

        match result {
            Ok(()) => {
                self.dialog = None;
                self.open_settings_panel(cx);
            }
            Err(error) => {
                self.transcript
                    .push_note(Note::Error(format!("Setting not saved: {error}")));
            }
        }
    }

    /// 设置面板：`Setting / Value / Notes` 三列表格，Space 改值并落盘到 settings.json。
    ///
    /// 面板已打开时只换行（改一项就会重开）：沿用过滤词与高亮行。
    pub(super) fn open_settings_panel(&mut self, _cx: &mut Context<Self>) {
        let entries = settings_entries(self.theme.is_dark);
        if let Some(Overlay::List(list)) = self.overlay.as_mut()
            && list.title == "Settings"
        {
            list.refresh("Settings", entries);
            return;
        }

        let mut list = List::new("Settings", entries);
        list.space_activates = true;
        list.columns = vec![
            Column::fixed("Setting", TABLE_SETTING_W),
            Column::fixed("Value", TABLE_VALUE_W),
            Column::flex("Notes"),
        ];
        self.overlay = Some(Overlay::List(list));
    }

    /// 内置工具面板：勾选列表，Space 切换并立即写盘（`+name` / `-name` 增量，手写的纯列表不被覆盖）。
    pub(super) fn open_builtin_tools_panel(&mut self, cx: &mut Context<Self>) {
        let enabled = builtin_tools_enabled();
        let mut entries: Vec<Entry> = tools::all_tool_names()
            .into_iter()
            .map(|name| Entry {
                label: name.clone(),
                detail: String::new(),
                action: Action::ToggleBuiltinTool(name.clone()),
                checked: Some(enabled.contains(&name)),
                cells: vec![tools::index::tool_description(&name).to_string()],
            })
            .collect();

        if entries.is_empty() {
            entries.push(Entry {
                label: "No built-in tools".into(),
                ..Entry::default()
            });
        }

        self.replace_list(
            "Built-in tools",
            entries,
            DetailSource::None,
            vec![
                Column::fixed("Tool", TABLE_NAME_W),
                Column::flex("Description"),
            ],
        );
        self.mark_space_activates();
        if let Some(Overlay::List(list)) = self.overlay.as_mut() {
            list.hint = Some(
                "↑↓ select · Space toggle · Esc close (takes effect on /reload or restart)"
                    .to_string(),
            );
        }
        cx.notify();
    }

    /// 扩展管理面板：`[x] 名称` 勾选态，Space/点击切换草稿，Ctrl-S 才落盘，Enter 看详情。
    pub(super) fn open_extension_panel(&mut self, cx: &mut Context<Self>) {
        if self.extensions_draft.is_none() {
            self.extensions_draft = Some(
                configurable_extensions()
                    .into_iter()
                    .map(|(name, enabled, _)| (name, enabled))
                    .collect(),
            );
        }
        self.rebuild_extension_panel(cx);
    }

    /// 用草稿重算扩展行：勾选态来自草稿，Ctrl-S 才落到注册表并写盘。
    pub(super) fn rebuild_extension_panel(&mut self, cx: &mut Context<Self>) {
        let draft = self.extensions_draft.clone().unwrap_or_default();
        let modes: HashMap<String, String> = configurable_extensions()
            .into_iter()
            .map(|(name, _, modes)| {
                let labels: Vec<String> = modes.iter().map(|m| m.as_str().to_string()).collect();
                (name, labels.join(" / "))
            })
            .collect();

        let mut entries: Vec<Entry> = draft
            .into_iter()
            .map(|(name, enabled)| {
                let modes_cell = modes.get(&name).cloned().unwrap_or_default();
                Entry {
                    label: name.clone(),
                    detail: String::new(),
                    action: Action::ToggleExtension(name),
                    checked: Some(enabled),
                    cells: vec![modes_cell], // 表格第二列：扩展可用的模式
                }
            })
            .collect();

        if entries.is_empty() {
            entries.push(Entry {
                label: "No extensions registered".into(),
                ..Entry::default()
            });
        }

        self.replace_list(
            "Extensions (Ctrl-S saves)",
            entries,
            DetailSource::Extension,
            vec![
                Column::fixed("Extension", TABLE_NAME_W),
                Column::fixed("Modes", TABLE_MODES_W),
            ],
        );
        self.mark_space_activates();
        if let Some(Overlay::List(list)) = self.overlay.as_mut() {
            list.hint = Some(TOGGLE_PANEL_HINT.to_string());
        }
        cx.notify();
    }

    /// `/skills check`：对全部可发现的技能跑运行前预检，问题写进对话区。
    ///
    /// 与 TUI 一样无过滤地扫描：已禁用的技能照样会被重新启用，没必要只报一半。
    pub(super) fn skills_check(&mut self, cx: &mut Context<Self>) {
        let skills = load_skills(&[]);
        let issues = skills::preflight::check_all(&skills);
        if issues.is_empty() {
            self.transcript.push_note(Note::Info(format!(
                "skills check: {} skill(s), no problems",
                skills.len()
            )));
        } else {
            self.transcript.push_note(Note::Error(format!(
                "skills check: {} problem(s) in {} skill(s)\n{}",
                issues.len(),
                skills.len(),
                issues.join("\n")
            )));
        }
        cx.notify();
    }

    /// `/skills`：按 TUI 的技能管理面板实现——列出全部可发现的技能并显示启用态，
    /// Space 在草稿里切换启停，Ctrl-S 落盘并重载，Enter 看详情，Esc 丢弃草稿。
    pub(super) fn open_skills_panel(&mut self, cx: &mut Context<Self>) {
        if self.skills_draft.is_none() {
            self.skills_draft = Some(settings_manager::read_settings_skills());
        }
        self.rebuild_skills_panel(cx);
    }

    /// 用当前草稿重算技能行并重新打开面板。
    pub(super) fn rebuild_skills_panel(&mut self, cx: &mut Context<Self>) {
        let rules = self.skills_draft.clone().unwrap_or_default();
        let (all, enabled) = skills_snapshot(&rules);
        let mut entries: Vec<Entry> = all
            .into_iter()
            .map(|(name, description, source, model_off, _path)| {
                let on = enabled.contains(&name);
                // model-off 罕见，标在描述前；完整说明在 Tab 详情页里
                let description = if model_off {
                    format!("[model-off] {description}")
                } else {
                    description
                };

                Entry {
                    label: name.clone(),
                    detail: String::new(),
                    action: Action::ToggleSkill { name, enable: !on },
                    checked: Some(on),
                    // 表格第 2、3 列：来源根目录（超宽截断）+ 描述
                    cells: vec![source, description],
                }
            })
            .collect();

        if entries.is_empty() {
            entries.push(Entry {
                label: "No skills found".into(),
                detail: String::new(),
                action: Action::None,
                ..Entry::default()
            });
        }

        self.replace_list(
            format!("Skills (Ctrl-S saves {} rules)", rules.len()),
            entries,
            DetailSource::Skill,
            vec![
                Column::fixed("Skill", TABLE_NAME_W),
                Column::fixed("Source", TABLE_SOURCE_W),
                Column::flex("Description"),
            ],
        );
        self.mark_space_activates();
        if let Some(Overlay::List(list)) = self.overlay.as_mut() {
            list.hint = Some(TOGGLE_PANEL_HINT.to_string());
        }
        cx.notify();
    }

    /// 当前列表面板改由 Space 触发条目动作（扩展 / 技能面板，详情走 Enter）。
    pub(super) fn mark_space_activates(&mut self) {
        if let Some(Overlay::List(list)) = self.overlay.as_mut() {
            list.space_activates = true;
        }
    }

    /// 重建当前列表面板：沿用旧的过滤框与选中行（切换勾选后不跳回第一行）。
    pub(super) fn replace_list(
        &mut self,
        title: impl Into<String>,
        entries: Vec<Entry>,
        detail_source: DetailSource,
        columns: Vec<Column>,
    ) {
        match self.overlay.as_mut() {
            Some(Overlay::List(list)) => {
                list.detail = None;
                list.detail_source = detail_source;
                list.columns = columns;
                list.refresh(title, entries);
            }
            _ => {
                let mut list = List::new(title, entries);
                list.detail_source = detail_source;
                list.columns = columns;
                self.overlay = Some(Overlay::List(list));
            }
        }
    }

    /// Enter：把当前选中项展开成只读详情页（扩展 / 技能），再按 Enter 或 Esc 回列表。
    pub(super) fn open_list_detail(&mut self) {
        let Some(Overlay::List(list)) = &self.overlay else {
            return;
        };

        let Some(name) = list.selected_label().map(|label| label.to_string()) else {
            return;
        };

        let lines = match list.detail_source {
            DetailSource::None => return,
            DetailSource::Extension => core::extensions::extension_detail_lines(&name),
            DetailSource::Skill => {
                skill_detail_lines(self.skills_draft.as_deref().unwrap_or_default(), &name)
            }
        };

        if lines.is_empty() {
            return;
        }

        if let Some(Overlay::List(list)) = &mut self.overlay {
            let rows = match list.detail_source {
                DetailSource::Extension => extension_rows(lines),
                _ => info_rows(lines),
            };
            list.detail = Some(Info::with_rows(name, rows));
        }
    }

    /// `/scoped-models`：勾选哪些模型进入 Ctrl-P 循环名单。
    /// 与扩展/技能面板一样只改草稿，Ctrl-S 才写回 settings 的 enabledModels。
    pub(super) fn open_scoped_models_panel(&mut self, cx: &mut Context<Self>) {
        if self.scoped_draft.is_none() {
            // settings 里没写等于全选：展开成完整名单，取消勾选才有对象可减
            let stored = settings_manager::read_enabled_models();
            self.scoped_draft = Some(if stored.is_empty() {
                scoped_catalog()
                    .into_iter()
                    .map(|(provider, id, _)| format!("{provider}/{id}"))
                    .collect()
            } else {
                stored
            });
        }
        self.rebuild_scoped_models_panel(cx);
    }

    /// 用草稿重算模型名单（勾选态来自草稿，Ctrl-S 才写 settings）。
    pub(super) fn rebuild_scoped_models_panel(&mut self, cx: &mut Context<Self>) {
        let enabled = self.scoped_draft.clone().unwrap_or_default();
        let mut on_count = 0usize;
        let mut entries: Vec<Entry> = scoped_catalog()
            .into_iter()
            .map(|(provider, id, name)| {
                let pattern = format!("{provider}/{id}");
                let on = enabled.iter().any(|rule| rule == &pattern || rule == &id);
                if on {
                    on_count += 1;
                }
                Entry {
                    label: id.clone(),
                    detail: String::new(),
                    action: Action::ToggleScopedModel(pattern),
                    checked: Some(on),
                    // 表格第 2、3 列：provider + 模型显示名
                    cells: vec![provider, name],
                }
            })
            .collect();

        if entries.is_empty() {
            entries.push(Entry {
                label: "No models configured".into(),
                action: Action::None,
                ..Entry::default()
            });
        }

        self.replace_list(
            format!("Scoped models — Ctrl+P cycling (Ctrl-S saves {on_count})"),
            entries,
            DetailSource::None,
            vec![
                Column::fixed("Model", TABLE_NAME_W),
                Column::fixed("Provider", TABLE_PROVIDER_W),
                Column::flex("Name"),
            ],
        );
        if let Some(Overlay::List(list)) = self.overlay.as_mut() {
            list.hint = Some(
                "↑↓ select · Space/Enter toggle · Ctrl+A all · Ctrl+X clear · Ctrl+P provider · Ctrl+S save · Esc close"
                    .to_string(),
            );
        }
        cx.notify();
    }

    /// `/scoped-models` 面板的批量键（同 TUI 面板）：Space 切换选中项、Ctrl+A 全选、
    /// Ctrl+X 清空、Ctrl+P 切换选中项所属 provider 的全部模型。
    ///
    /// 有搜索词时 A/X 只作用于当前过滤结果，否则作用于全部可用模型。
    /// 返回 `true` 表示已消费该键。
    pub(super) fn handle_scoped_models_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = keystroke.key.as_str();
        let primary = keystroke.modifiers.control || keystroke.modifiers.platform;
        let shift = keystroke.modifiers.shift;

        // 先把面板数据取出来，借用结束才能改草稿
        let Some(Overlay::List(list)) = self.overlay.as_ref() else {
            return false;
        };
        let pattern_at = |entry: &Entry| match &entry.action {
            Action::ToggleScopedModel(pattern) => Some(pattern.clone()),
            _ => None,
        };
        let filtered = list.filtered();
        let selected = filtered
            .get(list.selected)
            .and_then(|index| pattern_at(&list.entries[*index]));
        let all: Vec<String> = list.entries.iter().filter_map(pattern_at).collect();
        let bulk: Vec<String> = if list.query.is_empty() {
            all.clone()
        } else {
            filtered
                .iter()
                .filter_map(|index| pattern_at(&list.entries[*index]))
                .collect()
        };

        let Some(draft) = self.scoped_draft.clone() else {
            return false;
        };
        let next = match (key, primary, shift) {
            ("space", false, _) => match selected {
                Some(pattern) => {
                    // 这个空格不该再被 IME 写进过滤框
                    self.swallow_char = Some(' ');
                    toggled_pattern(&draft, &pattern)
                }
                None => return false,
            },
            ("a", true, false) => bulk,
            ("x", true, false) => draft
                .iter()
                .filter(|pattern| !bulk.contains(pattern))
                .cloned()
                .collect(),
            ("p", true, false) => match selected {
                Some(pattern) => provider_toggled(&draft, &pattern, &all),
                None => return false,
            },
            _ => return false,
        };

        if next != draft {
            self.scoped_draft = Some(next);
            self.rebuild_scoped_models_panel(cx);
        }
        true
    }

    /// `/extension` 与 `/skills` 面板的 Ctrl+A / Ctrl+X：把当前列表（有搜索词时为过滤结果）
    /// 里的条目整体开/关，只改草稿，`Ctrl+S` 才落盘。返回 `true` 表示已消费该键。
    pub(super) fn handle_panel_bulk_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        if !(keystroke.modifiers.control || keystroke.modifiers.platform)
            || keystroke.modifiers.shift
        {
            return false;
        }
        let enabled = match keystroke.key.as_str() {
            "a" => true,
            "x" => false,
            _ => return false,
        };

        let Some(Overlay::List(list)) = self.overlay.as_ref() else {
            return false;
        };
        let names = bulk_target_names(list);
        if names.is_empty() {
            return false;
        }

        if let Some(draft) = self.extensions_draft.as_mut() {
            for (name, on) in draft.iter_mut() {
                if names.contains(name) {
                    *on = enabled;
                }
            }
            self.rebuild_extension_panel(cx);
            return true;
        }

        if let Some(rules) = self.skills_draft.clone() {
            let next = names
                .iter()
                .fold(rules, |rules, name| skill_rules_with(&rules, name, enabled));
            self.skills_draft = Some(next);
            self.rebuild_skills_panel(cx);
            return true;
        }
        false
    }

    /// 模型选择器。
    ///
    /// Enter 只在本会话切模型（`persist: false`），Ctrl-S 才写默认值（见 [`Self::save_overlay_default`]）。
    pub(super) fn open_model_picker(&mut self, cx: &mut Context<Self>) {
        self.overlay = Some(Overlay::List(List::new(
            "Model",
            vec![Entry {
                label: "Reading models…".into(),
                detail: String::new(),
                action: Action::None,
                ..Entry::default()
            }],
        )));

        cx.spawn(async move |this, cx| {
            let models = cx
                .background_executor()
                .spawn(async {
                    let mut models = Vec::new();
                    for provider in core::auth::list_configured_providers() {
                        for (id, name) in core::model_resolver::list_models(&provider) {
                            models.push((provider.clone(), id, name));
                        }
                    }
                    models
                })
                .await;

            _ = this.update(cx, |app, cx| {
                let settings = settings_manager::read_settings();
                let default = settings.default_provider.zip(settings.default_model);
                let current = app
                    .snapshot
                    .as_ref()
                    .map(|snapshot| (snapshot.provider.clone(), snapshot.model.clone()));
                let same = |slot: &Option<(String, String)>, provider: &str, id: &str| {
                    slot.as_ref().is_some_and(|(p, m)| p == provider && m == id)
                };

                let mut entries: Vec<Entry> = models
                    .into_iter()
                    .map(|(provider, id, name)| Entry {
                        label: id.clone(),
                        cells: vec![
                            provider.clone(),
                            core::model_resolver::model_input_types(&provider, &id),
                            name,
                        ],
                        detail: model_badge(
                            same(&current, &provider, &id),
                            same(&default, &provider, &id),
                        ),
                        action: Action::Command(Box::new(AgentCommand::SwitchModel {
                            provider,
                            model_id: id,
                            persist: false,
                        })),
                        ..Entry::default()
                    })
                    .collect();

                if entries.is_empty() {
                    entries.push(Entry {
                        label: "No configured models".into(),
                        cells: vec![String::new(), String::new(), "Run `prux auth` first".into()],
                        action: Action::None,
                        ..Entry::default()
                    });
                }

                let mut list = List::new("Model", entries);
                list.columns = vec![
                    Column::fixed("Model", TABLE_NAME_W),
                    Column::fixed("Provider", TABLE_PROVIDER_W),
                    Column::fixed("Input", TABLE_INPUT_W),
                    Column::flex("Name"),
                ];
                list.save_as_default = true;
                list.hint = Some(
                    "↑↓ select · Enter switch · Ctrl+S set as default · Esc close".to_string(),
                );
                app.overlay = Some(Overlay::List(list));
                cx.notify();
            });
        })
        .detach();
    }

    /// 思考级别选择器。
    ///
    /// Enter 只在本会话切级别（`persist: false`），Ctrl-S 才写默认值。
    pub(super) fn open_thinking_picker(&mut self, _cx: &mut Context<Self>) {
        let levels = self
            .snapshot
            .as_ref()
            .map(|s| s.thinking_levels.clone())
            .unwrap_or_default();
        let current = self.snapshot.as_ref().and_then(|s| s.thinking.clone());
        let default = settings_manager::read_settings().default_thinking_level;

        let mut entries: Vec<Entry> = levels
            .into_iter()
            .map(|level| {
                let mut detail = thinking_level_description(&level);
                let badge = model_badge(
                    current.as_deref() == Some(level.as_str()),
                    default.as_deref() == Some(level.as_str()),
                );
                if !badge.is_empty() {
                    if !detail.is_empty() {
                        detail.push_str(" · ");
                    }
                    detail.push_str(&badge);
                }
                Entry {
                    label: level.clone(),
                    detail,
                    action: Action::Command(Box::new(AgentCommand::SetThinking {
                        level,
                        persist: false,
                    })),
                    ..Entry::default()
                }
            })
            .collect();

        if entries.is_empty() {
            entries.push(Entry {
                label: "This model has no thinking levels".into(),
                detail: String::new(),
                action: Action::None,
                ..Entry::default()
            });
        }

        let mut list = List::new("Thinking level", entries);
        list.save_as_default = true;
        list.hint =
            Some("↑↓ select · Enter confirm · Ctrl+S set as default · Esc close".to_string());
        self.overlay = Some(Overlay::List(list));
    }

    /// Ctrl-S：模型 / 思考级别面板把选中项同时写成默认值（Enter 只在本会话生效）。
    /// 返回 true 表示这次按键已被列表消费。
    pub(super) fn save_overlay_default(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(Overlay::List(list)) = &self.overlay else {
            return false;
        };
        if !list.save_as_default {
            return false;
        }
        let Some(Action::Command(command)) = list.take_action().cloned() else {
            return false;
        };
        // 只把「切换」重放成「切换 + 写默认值」；其它动作照旧
        let command = match *command {
            AgentCommand::SwitchModel {
                provider, model_id, ..
            } => AgentCommand::SwitchModel {
                provider,
                model_id,
                persist: true,
            },
            AgentCommand::SetThinking { level, .. } => AgentCommand::SetThinking {
                level,
                persist: true,
            },
            other => other,
        };
        _ = self.cmd_tx.send(command);
        self.overlay = None;
        self.toast("Saved as default", ToastKind::Success, cx);
        cx.notify();
        true
    }

    /// Shift+Tab：在当前模型支持的 thinking 级别里循环（同 TUI 的 `app.thinking.cycle`）。
    ///
    /// 当前级别不在列表里（或还不知道）时从头算，保证总能切到下一个。
    pub(super) fn cycle_thinking(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };

        let levels = snapshot.thinking_levels.clone();
        if levels.is_empty() {
            self.toast("This model has no thinking levels", ToastKind::Info, cx);
            return;
        }

        let current = snapshot.thinking.clone().unwrap_or_else(|| "off".into());
        let index = levels.iter().position(|level| *level == current);
        let next = levels[cycle_index(index, levels.len(), 1)].clone();

        _ = self.cmd_tx.send(AgentCommand::SetThinking {
            level: next,
            persist: false,
        });
    }

    /// Ctrl+P / Ctrl+Shift+P：在模型 scope 里前后循环（同 TUI 的 `app.model.cycleForward`）。
    ///
    /// scope 来自 `--models` / `settings.enabledModels`（`agent.model_cycle`）；为空时才退回全部已配置模型。
    pub(super) fn cycle_model(&mut self, dir: i32, cx: &mut Context<Self>) {
        let all: Vec<(String, String)> = core::auth::list_configured_providers()
            .iter()
            .flat_map(|provider| {
                core::model_resolver::list_models(provider)
                    .into_iter()
                    .map(|(id, _)| (provider.clone(), id))
            })
            .collect();

        let scoped = self
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.model_cycle.clone())
            .unwrap_or_default();

        let models = cycle_models(&scoped, &all);
        if models.is_empty() {
            self.toast("No models to cycle", ToastKind::Info, cx);
            return;
        }

        if models.len() == 1 {
            let hint = if scoped.is_empty() {
                "Only one model available"
            } else {
                "Only one model in scope"
            };
            self.toast(hint, ToastKind::Info, cx);
            return;
        }

        let current = self
            .snapshot
            .as_ref()
            .map(|snapshot| (snapshot.provider.clone(), snapshot.model.clone()));
        let index = current
            .as_ref()
            .and_then(|(provider, model)| {
                models
                    .iter()
                    .position(|(p, id)| p == provider && id == model)
            })
            .unwrap_or(0);

        let (provider, model_id) = models[cycle_index(Some(index), models.len(), dir)].clone();

        // scope 条目带了 thinking 时先同步思考级别再切模型（同 TUI）
        if let Some(level) = scoped
            .iter()
            .find(|scoped| scoped.provider == provider && scoped.id == model_id)
            .and_then(|scoped| scoped.thinking.clone())
        {
            _ = self.cmd_tx.send(AgentCommand::SetThinking {
                level,
                persist: false,
            });
        }

        _ = self.cmd_tx.send(AgentCommand::SwitchModel {
            provider,
            model_id,
            persist: false,
        });
    }

    /// 会话选择器：数据与检索完全复用 TUI 的 [`SessionSelector`]（树形/排序/范围/过滤），
    /// 这里只把它的显示行搬进覆盖层列表。
    pub(super) fn open_session_picker(&mut self, cx: &mut Context<Self>) {
        let current = self.snapshot.as_ref().and_then(|s| s.session_path.clone());
        self.session_selector
            .open(&self.cwd(), &settings_manager::agent_dir(), current);
        self.rebuild_session_picker(cx);
    }

    /// 用选择器的当前显示列表重画会话选择器（查询/排序/范围变化后调用）。
    pub(super) fn rebuild_session_picker(&mut self, cx: &mut Context<Self>) {
        let selector = &self.session_selector;
        let mut entries: Vec<Entry> = selector
            .display
            .iter()
            .filter_map(|node| {
                let row = selector.rows.get(node.idx)?;
                let mut label = String::new();
                for _ in 0..node.depth {
                    label.push_str("  ");
                }
                if node.depth > 0 {
                    label.push_str(if node.is_last { "└ " } else { "├ " });
                }
                label.push_str(row.name.as_deref().unwrap_or(&row.text));
                if row.is_current {
                    label.push_str(" ✓");
                }

                let mut cells = vec![row.age.clone(), row.msg_count.to_string()];
                if selector.show_path {
                    cells.push(row.cwd.clone());
                }

                Some(Entry {
                    label,
                    cells,
                    action: Action::LoadSession(row.path.to_string_lossy().to_string()),
                    ..Entry::default()
                })
            })
            .collect();

        if entries.is_empty() {
            entries.push(Entry {
                label: if selector.is_loading() {
                    "Loading sessions…".into()
                } else {
                    "No sessions match".to_string()
                },
                action: Action::None,
                ..Entry::default()
            });
        }

        let (loaded, total) = selector.loading_progress();
        let title = format!(
            "Sessions — {} · {} · {}{}",
            selector.scope_label(),
            selector.sort_label(),
            selector.name_filter_label(),
            if selector.is_loading() {
                format!(" · loading {loaded}/{total}")
            } else {
                String::new()
            },
        );

        let mut columns = vec![
            Column::flex("Title"),
            Column::fixed("Updated", TABLE_AGE_W),
            Column::fixed("Messages", TABLE_COUNT_W),
        ];
        if selector.show_path {
            columns.push(Column::flex("Path"));
        }

        self.replace_list(title, entries, DetailSource::None, columns);
        if let Some(Overlay::List(list)) = self.overlay.as_mut() {
            list.hint = Some(
                "↑↓ select · Enter resume · Tab scope · Ctrl-S sort · Ctrl-N named · Ctrl-P path · Ctrl-R rename · Ctrl-D delete · Ctrl-G next · Esc close"
                    .to_string(),
            );
            // 搜索框与选择器共用一个查询：重建后把已输入的文本放回去
            let query = self.session_selector.filter.value.clone();
            if list.query.text() != query {
                list.query.clear();
                list.query.insert(&query);
            }
        }
        cx.notify();
    }

    /// 外观选择器（明/暗）。
    pub(super) fn open_appearance_picker(&mut self, _cx: &mut Context<Self>) {
        let entries = vec![
            Entry {
                label: "dark".into(),
                detail: if self.theme.is_dark { "current" } else { "" }.into(),
                action: Action::SetDark(true),
                ..Entry::default()
            },
            Entry {
                label: "light".into(),
                detail: if self.theme.is_dark { "" } else { "current" }.into(),
                action: Action::SetDark(false),
                ..Entry::default()
            },
        ];
        self.overlay = Some(Overlay::List(List::new("Appearance", entries)));
    }

    /// 信息页。
    pub(super) fn open_info(&mut self, kind: InfoKind, _cx: &mut Context<Self>) {
        let info = match kind {
            InfoKind::Usage => {
                let usage = &self.usage;
                let mut lines = Vec::new();
                if usage.input + usage.output + usage.cache_read + usage.cache_write > 0 {
                    lines.push(format!("input tokens: {}", usage.input));
                    lines.push(format!("output tokens: {}", usage.output));
                    lines.push(format!("cache read: {}", usage.cache_read));
                    lines.push(format!("cache write: {}", usage.cache_write));
                    lines.push(format!("Context usage: {}", usage.context_tokens));
                    lines.push(format!("Total cost: ${:.4}", usage.cost));
                } else {
                    lines.push("No usage yet".to_string());
                }
                Info::with_rows("Usage", info_rows(lines))
            }
            // `/session`：当前会话概要（对齐 TUI 的 /session）
            InfoKind::Session => {
                let mut lines = vec![format!("Working directory: {}", self.cwd())];
                if let Some(snapshot) = &self.snapshot {
                    lines.push(format!("Model: {}/{}", snapshot.provider, snapshot.model));
                    if let Some(level) = &snapshot.thinking {
                        lines.push(format!("Thinking level: {level}"));
                    }

                    lines.push(format!("Messages: {}", snapshot.messages));
                    lines.push(format!(
                        "Session file: {}",
                        snapshot
                            .session_path
                            .as_deref()
                            .unwrap_or("(in-memory session)")
                    ));
                    lines.push(format!("Active tools: {}", snapshot.tools.join(", ")));
                }

                // 会话文件路径可点击复制到剪贴板；内存会话没有路径，不高亮
                let mut rows = info_rows(lines);
                for row in &mut rows {
                    row.copy = row.key == "Session file" && !row.value.starts_with('(');
                }
                Info::with_rows("Sessions", rows)
            }
            InfoKind::Help => {
                Info::with_rows("Keybindings", hotkey_rows()).with_headers("Keys", "Action")
            }
        };
        self.overlay = Some(Overlay::Info(info));
    }
}

/// `/hotkeys` 表格的行：左列键位（多个组合用 `/` 并列）、右列动作。
///
/// 与 TUI 共用同一张键位表：有对应动作 id 的行按**当前生效绑定**渲染（`keybindings.json`
/// 改过就显示新键），桌面独有的面板键没有 id，保持固定文案。
fn hotkey_rows() -> Vec<InfoRow> {
    // (动作 id, 说明)：与 TUI 的 `core::keybindings` 同一批 id，改键后这里跟着变
    const BOUND: &[(&str, &str)] = &[
        ("tui.input.submit", "Send message"),
        ("tui.input.newLine", "New line"),
        ("app.interrupt", "Abort turn"),
        ("app.clear", "Clear input"),
        ("tui.editor.cursorLeft", "Move by character"),
        ("tui.editor.cursorRight", "Move by character"),
        ("tui.editor.cursorWordLeft", "Move by word"),
        ("tui.editor.cursorWordRight", "Move by word"),
        ("tui.editor.cursorLineStart", "Line start"),
        ("tui.editor.cursorLineEnd", "Line end"),
        ("tui.editor.deleteCharBackward", "Delete char back"),
        ("tui.editor.deleteCharForward", "Delete char forward"),
        ("tui.editor.deleteWordBackward", "Delete word back"),
        ("tui.editor.deleteWordForward", "Delete word forward"),
        ("tui.editor.deleteToLineStart", "Delete to line start"),
        ("tui.editor.deleteToLineEnd", "Delete to line end"),
        ("tui.editor.yank", "Yank deleted text"),
        ("tui.editor.yankPop", "Yank older entry"),
        ("tui.input.copy", "Copy selection"),
        ("app.editor.copy", "Copy input"),
        ("app.message.copy", "Copy last reply"),
        ("app.clipboard.pasteImage", "Paste (image-aware)"),
        ("app.message.followUp", "Queue follow-up"),
        ("app.message.dequeue", "Restore queued"),
        ("app.message.scrollToTop", "Scroll to top"),
        ("app.message.scrollToBottom", "Scroll to bottom"),
        ("app.message.pageUp", "Page transcript up"),
        ("app.message.pageDown", "Page transcript down"),
        ("app.thinking.cycle", "Cycle thinking level"),
        ("app.thinking.toggle", "Show/hide thinking"),
        ("app.tools.expand", "Expand tools"),
        ("app.model.cycleForward", "Cycle model"),
        ("app.model.cycleBackward", "Cycle model backwards"),
        ("app.model.select", "Model picker"),
        ("app.theme.cycle", "Toggle light / dark"),
        ("app.session.toggleSort", "Session list: sort"),
        ("app.session.toggleNamedFilter", "Session list: named only"),
        ("app.session.togglePath", "Session list: show path"),
        ("app.session.rename", "Session list: rename"),
        ("app.session.delete", "Session list: delete"),
        ("app.session.next", "Session list: next"),
    ];

    let mut rows: Vec<InfoRow> = BOUND
        .iter()
        .filter_map(|(id, label)| {
            let keys = core::keybindings::key_display(id)?;
            Some(InfoRow {
                key: keys,
                value: (*label).to_string(),
                copy: false,
            })
        })
        .collect();

    // 桌面独有（TUI 键位表里没有对应动作 id）：固定键位
    let pairs = [
        ("Ctrl-Z / Ctrl-Shift-Z", "Undo / redo"),
        ("Ctrl-M", "Command palette"),
        ("Ctrl-Shift-O", "Session list"),
        ("Ctrl-Shift-B", "Toggle sidebar"),
        ("Ctrl-Shift-W", "Working directory"),
        ("Ctrl-Shift-E", "Toggle right panel"),
        ("Ctrl-Shift-F", "Files panel"),
        ("Ctrl-Shift-G", "Appearance"),
        ("Ctrl-Shift-U", "Usage"),
        ("Ctrl-Shift-H", "Session search"),
        ("Ctrl-I", "Skills"),
        ("Ctrl-,", "Settings"),
        ("Ctrl-Shift-A", "Select all"),
        ("Ctrl-= / Ctrl-0", "Zoom in / reset to 100%"),
        ("Ctrl-Shift--", "Zoom out"),
        ("Ctrl-Q", "Quit"),
        ("↑ ↓ / Ctrl-K Ctrl-J", "Move in lists"),
        ("Home / End", "First / last item"),
        ("PgUp / PgDn", "Page in lists"),
        ("Ctrl-C (in list)", "Close list"),
    ];

    rows.extend(pairs.into_iter().map(|(key, value)| InfoRow {
        key: key.to_string(),
        value: value.to_string(),
        copy: false,
    }));
    rows
}

/// 扫描技能（`filter` 为空 = 已启用与已禁用的都在内）。
fn load_skills(filter: &[String]) -> Vec<Skill> {
    core::skills::load_skills(
        &paths::cwd().to_string_lossy(),
        &settings_manager::agent_dir(),
        &paths::home_dir(),
        &[],
        &skills::bundled_skill_names(),
        true,
        true,
        filter,
    )
}

/// 扫描技能并返回快照（`rules` 是未落盘的草稿规则，启用态按它实算）。
fn skills_snapshot(rules: &[String]) -> SkillsSnapshot {
    let all = load_skills(&[]);
    let enabled: HashSet<String> = load_skills(rules)
        .into_iter()
        .map(|skill| skill.name)
        .collect();
    let rows = all
        .into_iter()
        .map(|skill| {
            (
                skill.name,
                skill.description,
                skill.source,
                skill.disable_model_invocation,
                skill.path.to_string_lossy().to_string(),
            )
        })
        .collect();
    (rows, enabled)
}

/// 设置面板的行：名称进第一列，当前值与说明进后两个单元格
/// （`theme_dark` 决定 `Theme` 行显示的当前值）。
pub(super) fn settings_entries(theme_dark: bool) -> Vec<Entry> {
    let on_off = |on: bool| if on { "on" } else { "off" };
    let config_dir = settings_manager::agent_dir().display().to_string();
    let row = |name: &str, value: String, notes: &str, action: Action| Entry {
        label: name.to_string(),
        cells: vec![value, notes.to_string()],
        action,
        ..Entry::default()
    };

    vec![
        row(
            "Theme",
            if theme_dark { "dark" } else { "light" }.into(),
            "Space to toggle",
            Action::ToggleSetting(SettingKey::GuiTheme),
        ),
        row(
            "Window frame",
            if settings_manager::read_settings_frame_gui() {
                "custom"
            } else {
                "native"
            }
            .into(),
            if cfg!(target_os = "windows") {
                "Always custom on this platform"
            } else {
                "Space to toggle"
            },
            Action::ToggleSetting(SettingKey::GuiFrame),
        ),
        row(
            "Auto-compact",
            on_off(settings_manager::read_settings_auto_compact()).into(),
            "Compact when near the limit",
            Action::ToggleSetting(SettingKey::AutoCompact),
        ),
        row(
            "Auto-retry",
            on_off(settings_manager::read_settings_retry_enabled()).into(),
            "Retry failed requests",
            Action::ToggleSetting(SettingKey::Retry),
        ),
        row(
            "Hide thinking",
            on_off(settings_manager::read_settings_hide_thinking()).into(),
            "Hide model reasoning",
            Action::ToggleSetting(SettingKey::HideThinking),
        ),
        row(
            "Auto-resize images",
            on_off(settings_manager::read_settings_images_auto_resize()).into(),
            "Downscale oversized images",
            Action::ToggleSetting(SettingKey::ImagesAutoResize),
        ),
        row(
            "Block images",
            on_off(settings_manager::read_settings_images_block_images()).into(),
            "Refuse image input",
            Action::ToggleSetting(SettingKey::ImagesBlockImages),
        ),
        row(
            "Expose session env",
            on_off(settings_manager::read_settings_expose_session_environment()).into(),
            "Pass session info to tools as env vars",
            Action::ToggleSetting(SettingKey::ExposeSessionEnvironment),
        ),
        row(
            "Cache miss notices",
            on_off(settings_manager::read_notice(
                settings_manager::NoticeKind::CacheMisses,
            ))
            .into(),
            "Notice the cost of a cache miss",
            Action::ToggleSetting(SettingKey::NoticesCacheMisses),
        ),
        row(
            "Cache warming notices",
            on_off(settings_manager::read_notice(
                settings_manager::NoticeKind::CacheWarming,
            ))
            .into(),
            "Notice the cost of warming the prompt cache",
            Action::ToggleSetting(SettingKey::NoticesCacheWarming),
        ),
        row(
            "Mermaid",
            on_off(settings_manager::read_settings_mermaid()).into(),
            "Render mermaid blocks as diagrams (restart to apply)",
            Action::ToggleSetting(SettingKey::Mermaid),
        ),
        row(
            "LaTeX",
            on_off(settings_manager::read_settings_latex()).into(),
            "Render $...$ math as unicode (restart to apply)",
            Action::ToggleSetting(SettingKey::LaTeX),
        ),
        row(
            "Show link URLs",
            on_off(settings_manager::read_settings_markdown_show_link_urls()).into(),
            "Print link targets after link text",
            Action::ToggleSetting(SettingKey::ShowLinkUrls),
        ),
        row(
            "Autocomplete max items",
            settings_manager::read_settings_autocomplete_max_visible().to_string(),
            "Space to cycle (3-20)",
            Action::ToggleSetting(SettingKey::AutocompleteMaxVisible),
        ),
        row(
            "History max entries",
            settings_manager::read_settings_history_max_entries().to_string(),
            "Prompt history kept on disk (0 = do not persist)",
            Action::ToggleSetting(SettingKey::HistoryMaxEntries),
        ),
        row(
            "Wheel scroll lines",
            settings_manager::read_settings_fullscreen_wheel_scroll_lines()
                .as_str()
                .to_string(),
            "Lines per wheel event ('auto' accelerates fast spins)",
            Action::ToggleSetting(SettingKey::WheelScrollLines),
        ),
        row(
            "Session share destination",
            settings_manager::read_settings_session_share_destination()
                .as_str()
                .to_string(),
            "Where /share uploads ('radius' is not available in this build)",
            Action::ToggleSetting(SettingKey::ShareDestination),
        ),
        row(
            "Default project trust",
            default_project_trust_label(),
            "Fallback when no saved trust decision decides",
            Action::ToggleSetting(SettingKey::DefaultProjectTrust),
        ),
        row(
            "Built-in tools",
            builtin_tools_label(),
            "Space to open the checklist",
            Action::ToggleSetting(SettingKey::BuiltinTools),
        ),
        row(
            "Steering mode",
            settings_manager::read_settings_steering_mode(),
            "Space to cycle",
            Action::ToggleSetting(SettingKey::SteeringMode),
        ),
        row(
            "Follow-up mode",
            settings_manager::read_settings_follow_up_mode(),
            "Space to cycle",
            Action::ToggleSetting(SettingKey::FollowUpMode),
        ),
        row(
            "Cache warming",
            settings_manager::read_settings_cache_warming(),
            "Space to cycle",
            Action::ToggleSetting(SettingKey::CacheWarming),
        ),
        row(
            "Max retries",
            settings_manager::read_settings_retry_max_retries().to_string(),
            "Space to edit",
            Action::ToggleSetting(SettingKey::RetryMaxRetries),
        ),
        row(
            "temperature",
            settings_manager::read_settings_temperature()
                .map(|value| value.to_string())
                .unwrap_or_else(|| "(model default)".into()),
            "Space to edit, empty restores default",
            Action::ToggleSetting(SettingKey::Temperature),
        ),
        row(
            "Compact reserve tokens",
            settings_manager::read_settings_compact_reserve().to_string(),
            "Space to edit",
            Action::ToggleSetting(SettingKey::CompactReserve),
        ),
        row(
            "Compact keep recent tokens",
            settings_manager::read_settings_compact_keep_recent().to_string(),
            "Space to edit",
            Action::ToggleSetting(SettingKey::CompactKeepRecent),
        ),
        row(
            "UI scale",
            format!("{}%", (theme::ui_scale() * 100.0).round()),
            "Space to reset 100%",
            Action::Scale(1.0),
        ),
        row(
            "Default model",
            String::new(),
            "Space to pick",
            Action::Open(ListKind::Model),
        ),
        row(
            "Thinking level",
            String::new(),
            "Space to pick",
            Action::Open(ListKind::Thinking),
        ),
        row("Config directory", String::new(), &config_dir, Action::None),
    ]
}

/// 扩展详情行 → 表格行：首行是整句描述（[`extension_detail_lines`] 的约定），/// 不拆；其余行才走 [`info_rows`] 拆键值。
/// 描述里的 `": "` 若跟着拆，整句会被塞进定宽左列折成好几行。
pub(super) fn extension_rows(lines: Vec<String>) -> Vec<InfoRow> {
    let mut iter = lines.into_iter();
    let Some(first) = iter.next() else {
        return Vec::new();
    };

    let mut rows = vec![InfoRow {
        key: "Description".to_string(),
        value: first.trim().to_string(),
        copy: false,
    }];
    rows.extend(info_rows(iter.collect()));
    rows
}

/// 详情行（`"  key: value"` / 纯描述）→ 表格行：`key: value` 拆成两列，
/// 不是键值对的行作描述；空行是分组分隔，丢掉。
pub(super) fn info_rows(lines: Vec<String>) -> Vec<InfoRow> {
    let mut rows = Vec::new();
    for line in lines {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }

        match text.split_once(": ") {
            Some((key, value)) => rows.push(InfoRow {
                key: key.to_string(),
                value: value.to_string(),
                copy: false,
            }),
            None => rows.push(InfoRow {
                key: "Description".to_string(),
                value: text.to_string(),
                copy: false,
            }),
        }
    }
    rows
}

/// 当前生效的内置工具集（`defaultTools` 未给出纯工具名时用基线）。
pub(super) fn builtin_tools_enabled() -> Vec<String> {
    settings_manager::read_settings_default_tools().unwrap_or_else(|| {
        settings_manager::DEFAULT_TOOL_NAMES
            .iter()
            .map(|s| s.to_string())
            .collect()
    })
}

/// 设置面板里「内置工具」一行显示的值。
fn builtin_tools_label() -> String {
    let enabled = builtin_tools_enabled();
    if enabled.is_empty() {
        "none".to_string()
    } else {
        enabled.join(", ")
    }
}

/// 设置面板里「默认项目信任」一行显示的值（取值同 TUI）。
fn default_project_trust_label() -> String {
    use crate::core::project_trust::{self, ProjectTrust};
    match project_trust::default_project_trust(&settings_manager::agent_dir()) {
        ProjectTrust::Ask => "Ask",
        ProjectTrust::Always => "Always trust",
        ProjectTrust::Never => "Never trust",
    }
    .to_string()
}

/// 切换一项启用态：草稿里有就删，没有就追加到末尾（顺序即 Ctrl-P 循环顺序）。
pub(super) fn toggled_pattern(draft: &[String], pattern: &str) -> Vec<String> {
    let mut next = draft.to_vec();
    match next.iter().position(|item| item == pattern) {
        Some(index) => {
            next.remove(index);
        }
        None => next.push(pattern.to_string()),
    }
    next
}

/// Ctrl+P：选中项所属 provider 的整组模型全开则全关，否则全开。
pub(super) fn provider_toggled(draft: &[String], pattern: &str, all: &[String]) -> Vec<String> {
    let Some((provider, _)) = pattern.split_once('/') else {
        return draft.to_vec();
    };
    let group: Vec<&String> = all
        .iter()
        .filter(|item| item.split_once('/').is_some_and(|(p, _)| p == provider))
        .collect();
    if group.is_empty() {
        return draft.to_vec();
    }

    let mut next = draft.to_vec();
    if group.iter().all(|item| next.contains(item)) {
        next.retain(|item| !group.contains(&item));
    } else {
        for item in group {
            if !next.contains(item) {
                next.push(item.clone());
            }
        }
    }
    next
}

/// 批量键的作用对象：列表当前可见行（有搜索词时为过滤结果）里的扩展 / 技能名。
pub(super) fn bulk_target_names(list: &List) -> Vec<String> {
    list.filtered()
        .iter()
        .filter_map(|index| match &list.entries[*index].action {
            Action::ToggleExtension(name) => Some(name.clone()),
            Action::ToggleSkill { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// 已配置 provider 的模型目录：`(provider, id, 显示名)`（本地 JSON，同步读足够快）。
fn scoped_catalog() -> Vec<(String, String, String)> {
    let mut models = Vec::new();
    for provider in core::auth::list_configured_providers() {
        for (id, name) in core::model_resolver::list_models(&provider) {
            models.push((provider.clone(), id, name));
        }
    }
    models
}

/// 模型/思考级别行的状态后缀：`default ✓`（既是默认又在用）/ `default` / `✓` / 空。
pub(super) fn model_badge(in_use: bool, is_default: bool) -> String {
    match (is_default, in_use) {
        (true, true) => "default ✓".to_string(),
        (true, false) => "default".to_string(),
        (false, true) => "✓".to_string(),
        (false, false) => String::new(),
    }
}

/// `/skills` 详情页（Tab）的行：启用态 + SKILL.md 头信息 + 来源 + 路径。
///
/// 技能不存在时返回空（调用方据此不打开详情页）。
fn skill_detail_lines(rules: &[String], name: &str) -> Vec<String> {
    let (all, enabled) = skills_snapshot(rules);
    let Some(row) = all.iter().find(|row| row.0 == name) else {
        return Vec::new();
    };

    vec![
        format!("  name: {name}"),
        format!("  enabled: {}", enabled.contains(name)),
        format!("  disable-model-invocation: {}", row.3),
        format!("  source: {}", row.2),
        format!("  path: {}", row.4),
        String::new(),
        format!("  description: {}", row.1),
    ]
}
