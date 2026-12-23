//! `codemode` 的工具描述与系统提示段
//!
//! 两者分工：
//! - 工具描述（[`create_description`]）**每个会话都一样**：只说怎么调、去哪查签名；
//! - 系统提示段（[`create_section`]）列出脚本能调的工具：命名空间一行一个、无命名空间的
//!   工具拼成一行，声明按 `inlineBudget` 预算跟在下面（默认 0 = 一个声明也不内联，
//!   模型用 `await api(...)` 现查）。

use super::{declarations, declarations::render_tool_sample};
use crate::core::{extensions::ExtensionTool, system_prompt};
use std::collections::{BTreeMap, HashSet};
use strum_macros::{EnumIter, EnumString, IntoStaticStr};

/// 估算 token 时的每 token 字符数（字符数 ÷ 4）。
pub const CHARS_PER_TOKEN: usize = 4;

/// 默认的内联预算（估算 token 数）：0 = 描述与段里都不内联声明，模型用 `await api(...)` 现查。
pub const DEFAULT_INLINE_BUDGET: usize = 0;

/// `models.*` 的五个全局签名（类型定义与字段语义在 codemode 文档里，**不进描述**）。
const MODEL_API_SIGNATURES: &str = r#"```ts
declare const models: {
  getModelsOfType(type: ModelType, provider?: string): Promise<ModelInfo[]>;
  getAvailableOfType(type: ModelType, provider?: string): Promise<ModelInfo[]>;
  getModelOfType(type: ModelType, provider: string, id: string): Promise<ModelInfo | undefined>;
  classify(model: ModelInfo, context: ClassifierContext): Promise<ClassifierResult>;
  generateImages(model: ModelInfo, context: ImagesContext): Promise<ImagesResult>;
};
```"#;

/// `models.classify()` / `models.generateImages()` 的调用约定（并发闸门、用量、图片展示）。
const MODEL_API_CONVENTIONS: &str = "At most four `classify()` / `generateImages()` calls run at once per script (the rest queue); their usage counts toward the session cost. Show generated images with `image(block)`, never print their `data`.";

/// codemode 文档的完整路径（模型可用 `read` 取回类型定义与更多例子）。
fn codemode_docs_path() -> String {
    system_prompt::docs_dir()
        .join("extensions")
        .join("codemode.md")
        .to_string_lossy()
        .to_string()
}

/// `models.*` 段：文档指引 + 签名清单 + 调用约定。
fn model_api_section() -> String {
    format!(
        "Model API (`ModelType` is `\"chat\" | `\"image\" | `\"classifier\"`; field types and semantics are in the codemode doc):\n{}\n{}",
        MODEL_API_SIGNATURES, MODEL_API_CONVENTIONS
    )
}

/// 指令段（[`INTRO`] 填上文档路径后的成品）。
fn intro_section() -> String {
    INTRO.replace("{docs}", &codemode_docs_path())
}

/// 指令段：脚本全局、输出助手、返回值语义。
///
/// 刻意压到 6 行以内（这部分是每次请求的固定开销）：沙箱细节、`@options` 字段含义、
/// `searchTools` 选项与命名空间别名等都在 codemode 文档里，模型需要时用 `read` 取。
///
/// `{docs}` 由 [`intro_section`] 替换为文档绝对路径。
const INTRO: &str = r#"Run JavaScript code to orchestrate/compose tool calls
- Runs as the body of an async function in a fresh QuickJS sandbox: top-level `await`/`return` work; no Node or browser APIs (process, require, fs, fetch, timers), filesystem or network; 256 MB heap.
- `tools.<name>(args)` calls a nested tool and rejects with its error text on failure, denial or bad arguments; a tool that declares an output schema resolves with its value even on failure. Calls are real and have side effects.
- `text(value)` / `console.log(...)` append output, `image(<base64 data URI>)` appends an image and saves it to a temp file (the result names its path), top-level `return value` appends like `text()`, `exit()` ends it successfully. With several text items each starts with a `==> text N/M <==` line, and `console` lines follow the other output in one `<console_output>` block.
- `store(key, value)` / `load(key)` keep JSON values across scripts; `ALL_TOOLS` lists nested tools; `await api(...)` shows a namespace, a tool's documentation, or `{ query, namespace? }`.
- Optional first line: `// @options: {"max_output_tokens": 1000, "timeout_ms": 60000}` (output token budget, hard deadline). Docs and examples: {docs}"#;

/// `codemode.mode`：脚本可调的工具在模型侧怎么呈现。
///
/// 两个变体的差别集中在三处：是否给 `direct` 工具追加脚本调用样例、`codemode` 自己的描述
/// 列哪些工具、以及是否把工具声明从请求里摘掉。具体处理见 [`build_loadout`]。
/// 变体名与配置字符串的互转由 `strum` 派生（全小写、大小写不敏感），见 [`Mode::as_str`] / [`Mode::parse`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, EnumIter, EnumString, IntoStaticStr)]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum Mode {
    /// `on`（默认；[`Mode::parse`] 对无法识别的取值返回 `None`，调用方兜底到这个）：
    ///
    /// - `declared` 中属于 `callable` 的工具，描述改写成「原文 + `codemode tool declaration` 代码块」，模型既能直接调，也知道能写进脚本；
    /// - `codemode` 自己的描述只列 `!is_direct` 的工具，即模型侧没有独立声明的那些
    ///   （`codemode` exposure 的 MCP 工具、`deferred` 工具）；
    /// - 不隐藏任何声明（`hidden_declarations` 为空）。
    ///
    /// 注意 `deferred` 工具会同时出现在自身声明和 `codemode` 描述里：`is_direct` 只认
    /// `ToolExposure::Direct`，而激活不改变曝光类型。
    #[default]
    On,
    /// `only`：可调工具**在请求里不再声明**，模型只能经脚本调。
    ///
    /// - `callable` 全量进 `codemode` 的描述（含 `direct` 工具），因此不再追加脚本调用样例；
    /// - `direct` 且出现在 `declared` 里的工具名进入 `hidden_declarations`，由 `agent_loop`
    ///   在发请求前从工具表里过滤掉——只是不发给模型，工具仍激活、仍可被脚本和嵌套调用。
    Only,
}

impl Mode {
    /// 该模式在配置里的字符串（`strum` 派生的小写名：`on` / `only`）。
    pub fn as_str(self) -> &'static str {
        self.into()
    }

    /// 解析配置字符串（去首尾空白、大小写不敏感）；无法识别时返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        value.trim().parse().ok()
    }
}

/// 一次描述生成的结果：`codemode` 自身的描述 + 需要改写的其它工具描述 + 要隐藏声明的工具。
#[derive(Debug, Clone, Default)]
pub struct Loadout {
    /// 按工具名覆盖的描述（含 `codemode` 自己）
    pub descriptions: BTreeMap<String, String>,
    /// `only` 模式下从请求里摘掉声明的工具名
    pub hidden_declarations: Vec<String>,
    /// 追加进系统提示的段：`(标签名, 正文)`
    pub sections: Vec<(String, String)>,
}

/// 单个工具在描述里的一段：`### \`id\` (\`raw name\`)` + 描述与声明。
fn render_tool_section(tool: &ExtensionTool) -> String {
    let id = declarations::to_codemode_identifier(&tool.name);
    let heading = if id == tool.name {
        format!("### `{id}`")
    } else {
        format!("### `{id}` (`{}`)", tool.name)
    };

    let sample = render_tool_sample(
        &tool.name,
        &tool.description,
        &tool.prompt_guidelines,
        Some(&tool.parameters),
        tool.output_schema.as_ref(),
    );

    format!("{heading}\n{}", sample.trim())
}

/// 目录里的一项
struct CatalogEntry<'a> {
    /// 工具
    tool: &'a ExtensionTool,
    /// 它的段文本
    section: String,
    /// 估算成本
    cost: usize,
    /// 是否属于 deferred。
    deferred: bool,
}

/// 按命名空间分组（`None` 组排在最前，其余按命名空间名字典序）。
fn group_by_namespace<'a>(
    tools: &[&'a ExtensionTool],
) -> Vec<(Option<String>, Vec<CatalogEntry<'a>>)> {
    let mut groups: BTreeMap<Option<String>, Vec<CatalogEntry<'a>>> = BTreeMap::new();

    for tool in tools {
        let section = render_tool_section(tool);
        let cost = section.chars().count().div_ceil(CHARS_PER_TOKEN);

        groups
            .entry(tool.namespace.clone())
            .or_default()
            .push(CatalogEntry {
                tool,
                section,
                cost,
                deferred: false,
            });
    }

    // `None`（无命名空间的工具）排最前，其余按名字典序。
    let mut out: Vec<(Option<String>, Vec<CatalogEntry<'a>>)> = groups.into_iter().collect();
    out.sort_by(|a, b| match (&a.0, &b.0) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(x), Some(y)) => x.cmp(y),
    });

    out
}

/// 在预算内挑选要内联的工具段：每轮让每个分组放它当前最便宜的一个，
/// 放不下的分组退出而其余继续——保证每个命名空间先被代表，再被列全
fn select_catalog(
    groups: &[(Option<String>, Vec<CatalogEntry<'_>>)],
    budget: Option<usize>,
) -> HashSet<String> {
    let mut queues: Vec<Vec<&CatalogEntry<'_>>> = groups
        .iter()
        .map(|(_, entries)| {
            let mut listable: Vec<&CatalogEntry<'_>> =
                entries.iter().filter(|e| !e.deferred).collect();
            listable.sort_by_key(|e| e.cost);
            listable
        })
        .filter(|q| !q.is_empty())
        .collect();

    if budget.is_none() {
        return queues
            .iter()
            .flat_map(|q| q.iter().map(|e| e.tool.name.clone()))
            .collect();
    }

    let mut remaining = budget.unwrap_or(0);
    let mut shown = HashSet::new();
    loop {
        let mut progressed = false;
        queues.retain_mut(|queue| {
            let Some(next) = queue.first().copied() else {
                return false;
            };

            if next.cost > remaining {
                return false;
            }

            remaining -= next.cost;
            shown.insert(next.tool.name.clone());
            queue.remove(0);
            progressed = true;
            !queue.is_empty()
        });

        if !progressed {
            break;
        }
    }

    shown
}

/// `codemode` 的工具描述：**每个会话都一样**，只说怎么调、签名去哪查。
///
/// 脚本能调的工具列在系统提示的 `codemode` 段里（[`create_section`]），描述只指向 `api()`。
pub fn create_description() -> String {
    format!("{}\n\n{}", intro_section(), model_api_section())
}

/// `codemode` 系统提示段：脚本能调的工具清单，`inline_budget` 预算内的声明跟在下面。
///
/// - 命名空间一行一个（含只含 deferred 工具的命名空间），后面跟该命名空间内被选中的声明；
/// - 无命名空间的工具拼成一行名字；
/// - `mcp_servers`（`codemode` exposure 的 MCP 服务器，`(名字, 摘要)`）一台一行列在末尾；
/// - 没有任何可调工具、也没有 MCP 服务器时返回 `None`（不输出空段）。
pub fn create_section(
    callable: &[&ExtensionTool],
    deferred: &HashSet<String>,
    inline_budget: usize,
    mcp_servers: &[(String, String)],
) -> Option<String> {
    if callable.is_empty() && mcp_servers.is_empty() {
        return None;
    }

    let mut groups = group_by_namespace(callable);
    for (_, entries) in groups.iter_mut() {
        for entry in entries.iter_mut() {
            entry.deferred = deferred.contains(&entry.tool.name);
        }
    }

    let shown = select_catalog(&groups, Some(inline_budget));
    let mut lines: Vec<String> = Vec::new();

    let plain: Vec<&CatalogEntry<'_>> = groups
        .iter()
        .filter(|(namespace, _)| namespace.is_none())
        .flat_map(|(_, entries)| entries.iter())
        .collect();
    let listed: Vec<String> = plain
        .iter()
        .filter(|entry| !shown.contains(&entry.tool.name))
        .map(|entry| declarations::to_codemode_identifier(&entry.tool.name))
        .collect();
    if !listed.is_empty() {
        lines.push(format!("Tools scripts can call: {}", listed.join(", ")));
    }
    for entry in plain.iter().filter(|e| shown.contains(&e.tool.name)) {
        lines.push(format!("\n{}", entry.section));
    }

    let namespaces: Vec<&(Option<String>, Vec<CatalogEntry<'_>>)> = groups
        .iter()
        .filter(|(namespace, _)| namespace.is_some())
        .collect();
    if !namespaces.is_empty() {
        lines.push(
            "Namespaces of tools scripts can call; a namespace is not a tool, `api(\"<namespace>\")` shows its tools:"
                .to_string(),
        );
    }
    for (namespace, entries) in namespaces {
        let count = entries.len();
        lines.push(format!(
            "- {} ({count} tool{})",
            namespace.as_deref().unwrap_or_default(),
            if count == 1 { "" } else { "s" }
        ));
        for entry in entries.iter().filter(|e| shown.contains(&e.tool.name)) {
            lines.push(format!("\n{}", entry.section));
        }
    }

    if !mcp_servers.is_empty() {
        lines.push(
            "MCP servers whose tools scripts can call through the `mcp` tool (search, describe, call):"
                .to_string(),
        );
        for (name, summary) in mcp_servers {
            lines.push(if summary.is_empty() {
                format!("- {name}")
            } else {
                format!("- {name}: {summary}")
            });
        }
    }

    Some(lines.join("\n"))
}

/// 由激活集合算出本次装载的全部改动（`on`/`only` 两种模式，差别见 [`Mode`]）。
///
/// 返回的 `descriptions` 按工具名覆盖描述（含 `codemode` 自己），`hidden_declarations` 是本次请求
/// 不该声明的工具名，`sections` 是追加进系统提示的 `codemode` 段。
///
/// - `declared`：模型可见的工具（`direct` + 已激活 `deferred` 等）
/// - `callable`：脚本可调的工具（⊇ `declared`，含 `codemode` exposure 的）
/// - `is_direct`：按工具名回答它在 `declared` 里是否 `direct` 曝光；决定 `codemode` 段列哪些工具、
///   `only` 模式下隐藏哪些声明
/// - `deferred`：可调但默认不内联的工具名（预算足够时也不内联）
/// - `mcp_servers`：`codemode` exposure 的 MCP 服务器 `(名字, 摘要)`，列在段末尾
#[allow(clippy::too_many_arguments)] // 都是一个调用点的装配参数，拆成结构体只会多一层壳
pub fn build_loadout(
    codemode_tool_name: &str,
    declared: &[ExtensionTool],
    callable: &[ExtensionTool],
    is_direct: &dyn Fn(&str) -> bool,
    deferred: &HashSet<String>,
    mode: Mode,
    inline_budget: usize,
    mcp_servers: &[(String, String)],
) -> Loadout {
    let callable_refs: Vec<&ExtensionTool> = callable.iter().collect();
    let callable_names: HashSet<&str> = callable.iter().map(|t| t.name.as_str()).collect();

    let mut descriptions = BTreeMap::new();
    if mode == Mode::On {
        for tool in declared {
            if callable_names.contains(tool.name.as_str()) {
                descriptions.insert(
                    tool.name.clone(),
                    render_tool_sample(
                        &tool.name,
                        &tool.description,
                        &tool.prompt_guidelines,
                        Some(&tool.parameters),
                        tool.output_schema.as_ref(),
                    ),
                );
            }
        }
    }
    descriptions.insert(codemode_tool_name.to_string(), create_description());

    // 段里列“模型没单独声明”的可调工具：`on` 下 direct 工具已经有自己的声明与样例，不必重列。
    let listed: Vec<&ExtensionTool> = callable_refs
        .iter()
        .copied()
        .filter(|t| mode == Mode::Only || !is_direct(&t.name))
        .collect();
    let sections = create_section(&listed, deferred, inline_budget, mcp_servers)
        .map(|body| vec![(codemode_tool_name.to_string(), body)])
        .unwrap_or_default();

    let hidden_declarations = match mode {
        Mode::Only => callable
            .iter()
            .filter(|t| {
                t.name != codemode_tool_name
                    && is_direct(&t.name)
                    && declared.iter().any(|d| d.name == t.name)
            })
            .map(|t| t.name.clone())
            .collect(),
        Mode::On => Vec::new(),
    };

    Loadout {
        descriptions,
        hidden_declarations,
        sections,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 造一个扩展工具（描述 + 参数 schema + 可选命名空间）。
    fn tool(name: &str, description: &str, namespace: Option<&str>) -> ExtensionTool {
        let mut t = ExtensionTool::simple(
            name,
            description,
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            "",
        );
        t.namespace = namespace.map(|s| s.to_string());
        t
    }

    /// 工具描述**不含工具声明**：只讲怎么调、签名去哪查。
    #[test]
    fn description_is_static() {
        let text = create_description();
        assert!(text.contains("Model API"), "{text}");
        assert!(!text.contains("Nested tools"), "{text}");
        assert!(!text.contains("### `"), "{text}");
    }

    /// 预绾 0 时段只列名字与命名空间，不内联任何声明。
    #[test]
    fn section_lists_names_without_budget() {
        let tools = [
            tool("read", "Read a file", None),
            tool("bash", "Run a command", None),
        ];
        let refs: Vec<&ExtensionTool> = tools.iter().collect();
        let text = create_section(&refs, &HashSet::new(), 0, &[]).unwrap();
        assert!(
            text.contains("Tools scripts can call: read, bash"),
            "{text}"
        );
        assert!(!text.contains("### `"), "{text}");
    }

    /// 预绾够时把声明内联进段里。
    #[test]
    fn section_inlines_declarations_within_budget() {
        let tools = [tool("read", "Read a file", None)];
        let refs: Vec<&ExtensionTool> = tools.iter().collect();
        let text = create_section(&refs, &HashSet::new(), 10_000, &[]).unwrap();
        assert!(text.contains("codemode tool declaration:"), "{text}");
        assert!(text.contains("### `read`"), "{text}");
        // 声明展示后就不再重复列名
        assert!(!text.contains("Tools scripts can call"), "{text}");
    }

    /// 命名空间一行一个（带工具数）；无命名空间的工具拼成一行名字排在前面。
    #[test]
    fn section_groups_by_namespace() {
        let tools = [
            tool("read", "Read a file", None),
            tool("mcp__a__x", "A", Some("ologs")),
            tool("mcp__a__y", "B", Some("ologs")),
        ];
        let refs: Vec<&ExtensionTool> = tools.iter().collect();
        let text = create_section(&refs, &HashSet::new(), 0, &[]).unwrap();
        assert!(text.contains("Tools scripts can call: read"), "{text}");
        assert!(text.contains("- ologs (2 tools)"), "{text}");
        let listed = text.find("Tools scripts can call").unwrap();
        let grouped = text.find("- ologs").unwrap();
        assert!(listed < grouped, "{text}");
    }

    /// deferred 工具可调但不内联（预绾足够时也只进计数）。
    #[test]
    fn deferred_tools_are_not_inlined() {
        let tools = [tool("hidden_one", "Deferred", None)];
        let refs: Vec<&ExtensionTool> = tools.iter().collect();
        let deferred: HashSet<String> = ["hidden_one".to_string()].into_iter().collect();
        let text = create_section(&refs, &deferred, 10_000, &[]).unwrap();
        assert!(!text.contains("### `hidden_one`"), "{text}");
        assert!(
            text.contains("Tools scripts can call: hidden_one"),
            "{text}"
        );
    }

    /// 对脚本开放的 MCP 服务器带摘要列在段尾（无摘要只留名字）。
    #[test]
    fn section_lists_codemode_mcp_servers() {
        let servers = vec![
            (
                "docs-server".to_string(),
                "Documentation lookup".to_string(),
            ),
            ("bare-server".to_string(), String::new()),
        ];
        let text = create_section(&[], &HashSet::new(), 0, &servers).unwrap();
        assert!(
            text.contains("scripts can call through the `mcp` tool"),
            "{text}"
        );
        assert!(
            text.contains("- docs-server: Documentation lookup"),
            "{text}"
        );
        assert!(text.contains("- bare-server"), "{text}");
        assert!(!text.contains("- bare-server:"), "{text}");

        // 只有 MCP 服务器、没有可调工具时也要出段
        assert!(create_section(&[], &HashSet::new(), 0, &[]).is_none());
    }

    /// 没有任何可调工具时不输出空段。
    #[test]
    fn empty_catalog_has_no_section() {
        assert!(create_section(&[], &HashSet::new(), 0, &[]).is_none());
    }

    /// 描述带 `models.*` 的签名清单与文档路径；类型定义已搬进文档，不得再回描述里。
    #[test]
    fn description_includes_model_api_signatures_and_docs_path() {
        let text = create_description();
        assert!(text.contains("Model API"), "{text}");
        assert!(
            text.contains("getModelsOfType(type: ModelType, provider?: string)"),
            "{text}"
        );
        assert!(
            text.contains("classify(model: ModelInfo, context: ClassifierContext)"),
            "{text}"
        );
        assert!(
            text.contains("generateImages(model: ModelInfo, context: ImagesContext)"),
            "{text}"
        );
        let docs = crate::core::system_prompt::docs_dir()
            .join("extensions")
            .join("codemode.md")
            .to_string_lossy()
            .to_string();
        assert!(text.contains(&docs), "应指向 codemode 文档 {docs}: {text}");
        // 类型块搬走后不得再回来（固定开销主要靠这一条守住）
        assert!(!text.contains("interface ModelInfo"), "{text}");
        assert!(!text.contains("type ClassifierQuestion"), "{text}");
        assert!(!text.contains("type ModelType"), "{text}");
    }

    /// 固定开销（压缩后的 INTRO + Model API）压到 ~500 token 量级。
    ///
    /// 真正要守的是「类型定义与工具声明不回流描述」（见上下两个用例）；
    /// 数值是量出来的：类型块搬走后降到 ~460，2.7 补上 image 落盘与输出分隔说明后 ~520，上限定 530。
    #[test]
    fn fixed_overhead_stays_small() {
        let text = create_description();
        let tokens = text.chars().count().div_ceil(CHARS_PER_TOKEN);
        assert!(
            tokens <= 530,
            "固定开销 {tokens} token，已超出 ~500 的目标（类型定义或工具声明又回描述里了？）: {text}"
        );
    }

    /// `on` 模式：direct 工具的声明改写成「描述 + 脚本声明」，段里只列非 direct。
    #[test]
    fn on_mode_appends_declarations_to_direct_tools() {
        let declared = [tool("read", "Read a file", None)];
        let callable = [
            tool("read", "Read a file", None),
            tool("mcp_x", "MCP tool", None),
        ];
        let loadout = build_loadout(
            "codemode",
            &declared,
            &callable,
            &|n| n == "read",
            &HashSet::new(),
            Mode::On,
            0,
            &[],
        );
        assert!(
            loadout.descriptions["read"].contains("codemode tool declaration:"),
            "{:?}",
            loadout.descriptions
        );
        let section = &loadout.sections[0];
        assert_eq!(section.0, "codemode");
        assert!(
            section.1.contains("Tools scripts can call: mcp_x"),
            "{section:?}"
        );
        assert!(!section.1.contains("read"), "{section:?}");
        assert!(loadout.hidden_declarations.is_empty());
    }

    /// `only` 模式：direct 工具的声明进 hidden_declarations，段里仍然列它们。
    #[test]
    fn only_mode_hides_direct_declarations() {
        let declared = [tool("read", "Read a file", None)];
        let callable = [tool("read", "Read a file", None)];
        let loadout = build_loadout(
            "codemode",
            &declared,
            &callable,
            &|n| n == "read",
            &HashSet::new(),
            Mode::Only,
            0,
            &[],
        );
        assert_eq!(loadout.hidden_declarations, vec!["read".to_string()]);
        assert!(
            loadout.sections[0]
                .1
                .contains("Tools scripts can call: read"),
            "{:?}",
            loadout.sections
        );
    }

    /// 可调工具为空时不出段，描述也不提工具清单。
    #[test]
    fn no_callable_tools_makes_no_section() {
        let loadout = build_loadout(
            "codemode",
            &[],
            &[],
            &|_| false,
            &HashSet::new(),
            Mode::On,
            0,
            &[],
        );
        assert!(loadout.sections.is_empty(), "{:?}", loadout.sections);
        assert!(!loadout.descriptions["codemode"].contains("Tools scripts can call"));
    }

    /// strum 派生的双向转换：`as_str` 是规范小写名，`parse` 去空白且大小写不敏感。
    #[test]
    fn mode_strum_conversions() {
        assert_eq!(Mode::On.as_str(), "on");
        assert_eq!(Mode::Only.as_str(), "only");
        assert_eq!(Mode::parse("only"), Some(Mode::Only));
        assert_eq!(Mode::parse(" ON "), Some(Mode::On));
        assert_eq!(Mode::parse("weird"), None);
        assert_eq!(Mode::default(), Mode::On);
    }
}
