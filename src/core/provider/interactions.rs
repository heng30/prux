//! Google Interactions 协议（Google AI Ultra 计划，走用户自己的计划配额）。
//!
//! 关键差异点：
//! - 端点 `{baseUrl}/interactions:createPerUserQuota`，凭据是 OAuth access token（Bearer）
//! - 无状态：每次请求都带 `store: false` 与整段对话（typed steps），服务端不存交互
//! - 响应是 SSE 的 step 事件流（`step.start` / `step.delta` / `step.stop`），
//!   由 `interaction.completed` 收尾
//! - 思考用独立的 `thought` step（带 `signature` 续接推理链），正文用 `model_output` step

use super::{
    AgentMessage, ContentBlock, Cost, ModelConfig, PartialTranslator, RawStreamEvent, StreamResult,
    Usage,
    convert::{
        BRANCH_SUMMARY_PREFIX, BRANCH_SUMMARY_SUFFIX, COMPACTION_SUMMARY_PREFIX,
        COMPACTION_SUMMARY_SUFFIX, sanitize_surrogates, truncate_for_error,
    },
    json_args::{StreamingArgs, parse_tool_call_arguments},
    provider_extra_headers,
    retry::{DEFAULT_MAX_RETRIES, send_with_retry},
    track_stream_bytes,
    usage::compute_cost,
};
use crate::{
    core::{self, provider::apply_payload_hook},
    error::{Error, Result},
    utils::{http, time::now_ms},
};
use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

/// 官方文档给的「本轮的 function_call 没有签名思考时」的哨兵签名：Google 见到它就跳过校验。
const SKIP_THOUGHT_SIGNATURE: &str = "skip_thought_signature_validator";

/// 拼接交互端点 `{baseUrl}/interactions:createPerUserQuota`（baseUrl 去掉尾部 `/`）。
fn endpoint(model: &ModelConfig) -> String {
    format!(
        "{}/interactions:createPerUserQuota",
        model.base_url.trim_end_matches('/')
    )
}

/// 计划接口的错误分类提示：401 / 403（权限范围不足）提示重新登录；
/// 429 用同一个状态码下发「模型不在计划内」与「额度用尽」，文案相同、处置完全不同，
/// 所以在这里分开说清楚。
///
/// 命中时返回一句前缀（拼在原响应体前面），未命中返回 `None`（保持原样交给上层）。
fn plan_limit_hint(status: reqwest::StatusCode, body: &str) -> Option<&'static str> {
    let lower = body.to_ascii_lowercase();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Some("Please sign in again.");
    }
    if status == reqwest::StatusCode::FORBIDDEN
        && (lower.contains("access_token_scope_insufficient")
            || lower.contains("insufficient authentication scopes"))
    {
        return Some("Please sign in again.");
    }
    if status != reqwest::StatusCode::TOO_MANY_REQUESTS {
        return None;
    }

    if lower.contains("not-on-plan") || lower.contains("not_on_plan") {
        Some("this model is not included in the Google AI Ultra plan")
    } else if lower.contains("allowance") {
        Some("the Google AI Ultra plan allowance is used up")
    } else {
        None
    }
}

/// 把 thinking 级别解析成 Interactions 的 `thinking_level`（小写枚举值）；无法映射时返回 `None`。
///
/// 与 generative-ai 协议不同，这里**必须**是小写；目录把某级别映射成 null 时按不支持处理。
fn resolve_thinking_level(model: &ModelConfig, level: &str) -> Option<String> {
    let mapped = model
        .thinking_level_map
        .as_ref()
        .and_then(|m| m.get(level))
        .and_then(|v| v.as_deref())
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| level.to_string());
    matches!(
        mapped.as_str(),
        "minimal" | "low" | "medium" | "high" | "xhigh"
    )
    .then_some(mapped)
}

/// Interactions 的 `generation_config`：思考级别、输出上限与工具选择。
fn build_generation_config(
    model: &ModelConfig,
    reasoning_effort: Option<&str>,
    max_tokens: Option<u32>,
    tools_present: bool,
    tool_choice: Option<&str>,
) -> Option<Value> {
    let mut config = Map::new();
    if let Some(level) = reasoning_effort.and_then(|l| resolve_thinking_level(model, l)) {
        config.insert("thinking_level".into(), json!(level));
        config.insert("thinking_summaries".into(), json!("auto"));
    }
    if let Some(max) = max_tokens {
        config.insert("max_output_tokens".into(), json!(max));
    }
    if tools_present && let Some(choice) = tool_choice {
        config.insert("tool_choice".into(), json!(choice));
    }
    (!config.is_empty()).then(|| Value::Object(config))
}

/// 工具声明：`{type: "function", name, description, parameters}`。
fn convert_tools(tools: &[(String, String, Value)]) -> Vec<Value> {
    tools
        .iter()
        .map(|(name, description, parameters)| {
            json!({
                "type": "function",
                "name": name,
                "description": description,
                "parameters": parameters,
            })
        })
        .collect()
}

/// 一段用户输入的 `content` 数组：文本与图片按原顺序。
fn convert_user_content(msg: &AgentMessage, supports_images: bool) -> Vec<Value> {
    let mut content = Vec::new();
    for block in &msg.content {
        match block {
            ContentBlock::Text { text, .. } => {
                if text.trim().is_empty() {
                    continue;
                }
                content.push(json!({ "type": "text", "text": sanitize_surrogates(text) }));
            }
            ContentBlock::Image { data, mime_type } if supports_images => {
                content.push(json!({
                    "type": "image",
                    "mime_type": mime_type,
                    "data": data,
                }));
            }
            _ => {}
        }
    }
    content
}

/// 把整段对话转成 Interactions 的 `input` steps。
///
/// 思考 step 只在「同 provider 同模型」时回放：签名只对造它的模型有效。
fn convert_messages(messages: &[AgentMessage], model: &ModelConfig) -> Vec<Value> {
    let supports_images = model.input.iter().any(|m| m == "image");
    let mut steps: Vec<Value> = Vec::new();

    for msg in messages {
        match msg.role.as_str() {
            "user" => {
                let content = convert_user_content(msg, supports_images);
                if !content.is_empty() {
                    steps.push(json!({ "type": "user_input", "content": content }));
                }
            }
            "assistant" => {
                // 失败/中止的回合不回放：它们不代表模型的真实输出。
                if matches!(msg.stop_reason.as_deref(), Some("error") | Some("aborted")) {
                    continue;
                }
                let same_model = msg.provider.as_deref() == Some(model.provider.as_str())
                    && msg.model.as_deref() == Some(model.model_id.as_str());
                let mut signed = false;

                for block in &msg.content {
                    match block {
                        ContentBlock::Thinking {
                            thinking,
                            thinking_signature,
                            ..
                        } => {
                            if !same_model {
                                continue;
                            }
                            let signature = thinking_signature.as_deref().filter(|s| !s.is_empty());
                            signed |= signature.is_some();
                            let mut step = Map::new();
                            step.insert("type".into(), json!("thought"));
                            if let Some(signature) = signature {
                                step.insert("signature".into(), json!(signature));
                            }
                            if !thinking.trim().is_empty() {
                                step.insert(
                                    "summary".into(),
                                    json!([{ "type": "text", "text": sanitize_surrogates(thinking) }]),
                                );
                            }
                            steps.push(Value::Object(step));
                        }
                        ContentBlock::Text { text, .. } => {
                            if text.trim().is_empty() {
                                continue;
                            }
                            let content =
                                json!({ "type": "text", "text": sanitize_surrogates(text) });
                            // 相邻文本并入前一个 model_output，不各起一个 step。
                            if let Some(last) = steps.last_mut()
                                && last.get("type").and_then(|v| v.as_str()) == Some("model_output")
                            {
                                if let Some(items) =
                                    last.get_mut("content").and_then(|v| v.as_array_mut())
                                {
                                    items.push(content);
                                }
                                continue;
                            }
                            steps.push(json!({ "type": "model_output", "content": [content] }));
                        }
                        ContentBlock::ToolCall {
                            id,
                            name,
                            arguments,
                            ..
                        } => {
                            // 本轮的 function_call 前面没有签名思考时，Google 会拒；哨兵签名跳过校验。
                            if !signed {
                                steps.push(json!({
                                    "type": "thought",
                                    "signature": SKIP_THOUGHT_SIGNATURE,
                                }));
                                signed = true;
                            }
                            steps.push(json!({
                                "type": "function_call",
                                "id": id,
                                "name": name,
                                "arguments": arguments,
                            }));
                        }
                        _ => {}
                    }
                }
            }
            "toolResult" => {
                let images: Vec<&ContentBlock> = msg
                    .content
                    .iter()
                    .filter(|b| matches!(b, ContentBlock::Image { .. }))
                    .collect();
                let text = msg.text();
                // 结果里有图片时用内容数组，否则给纯文本（省一层包装）。
                let result = if images.is_empty() || !supports_images {
                    json!(sanitize_surrogates(&text))
                } else {
                    let mut parts = Vec::new();
                    if !text.trim().is_empty() {
                        parts.push(json!({ "type": "text", "text": sanitize_surrogates(&text) }));
                    }
                    for block in images {
                        if let ContentBlock::Image { data, mime_type } = block {
                            parts.push(json!({
                                "type": "image",
                                "mime_type": mime_type,
                                "data": data,
                            }));
                        }
                    }
                    Value::Array(parts)
                };
                let mut step = Map::new();
                step.insert("type".into(), json!("function_result"));
                step.insert(
                    "call_id".into(),
                    json!(msg.tool_call_id.clone().unwrap_or_default()),
                );
                step.insert(
                    "name".into(),
                    json!(msg.tool_name.clone().unwrap_or_default()),
                );
                step.insert("result".into(), result);
                if msg.is_error {
                    step.insert("is_error".into(), json!(true));
                }
                steps.push(Value::Object(step));
            }
            "compactionSummary" | "branchSummary" => {
                let (prefix, suffix) = if msg.role == "compactionSummary" {
                    (COMPACTION_SUMMARY_PREFIX, COMPACTION_SUMMARY_SUFFIX)
                } else {
                    (BRANCH_SUMMARY_PREFIX, BRANCH_SUMMARY_SUFFIX)
                };
                let text = format!("{}{}{}", prefix, msg.text(), suffix);
                steps.push(json!({
                    "type": "user_input",
                    "content": [{ "type": "text", "text": sanitize_surrogates(&text) }],
                }));
            }
            _ => {}
        }
    }

    steps
}

/// 组装请求体。`system_prompt` 非空时作为 `system_instruction` 单独下发。
fn build_body(
    model: &ModelConfig,
    messages: &[AgentMessage],
    system_prompt: &str,
    tools: &[(String, String, Value)],
    reasoning_effort: Option<&str>,
    max_tokens: Option<u32>,
    tool_choice: Option<&str>,
) -> Result<String> {
    let mut body = Map::new();
    body.insert("model".into(), json!(model.model_id));
    body.insert("store".into(), json!(false));
    body.insert("stream".into(), json!(true));
    if !system_prompt.trim().is_empty() {
        body.insert(
            "system_instruction".into(),
            json!(sanitize_surrogates(system_prompt)),
        );
    }
    if !tools.is_empty() {
        body.insert("tools".into(), Value::Array(convert_tools(tools)));
    }
    if let Some(config) = build_generation_config(
        model,
        reasoning_effort,
        max_tokens.or(model.max_tokens),
        !tools.is_empty(),
        tool_choice,
    ) {
        body.insert("generation_config".into(), config);
    }
    body.insert(
        "input".into(),
        Value::Array(convert_messages(messages, model)),
    );

    serde_json::to_string(&body).map_err(|source| Error::Json {
        context: "failed to serialize google interactions request".to_string(),
        source,
    })
}

/// Interactions SSE 解析：`data:` 行累积，空行 flush；`[DONE]` 是流结束标记，丢弃。
struct InteractionsSse {
    /// 尚未按换行切分的原始字节，跨 chunk 累积以免多字节 UTF-8 被截断
    buf: Vec<u8>,
    /// 当前事件已累积的 `data:` 行内容，遇空行时合并为一个事件并清空
    data_lines: Vec<String>,
}

impl InteractionsSse {
    /// 建一个空的 SSE 累积器。
    fn new() -> Self {
        InteractionsSse {
            buf: Vec::new(),
            data_lines: Vec::new(),
        }
    }

    /// 追加一段原始字节，按空行切分出完整的 SSE 事件（同一事件的 `data:` 行以 `\n` 连接）。
    ///
    /// 未消费的尾部字节留在 `buf` 里等后续 chunk；`[DONE]` 与 `event:` / 注释行被忽略。
    fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut events = Vec::new();
        let mut i = 0usize;
        let bytes = &self.buf;
        while i < bytes.len() {
            let mut line_end = i;
            while line_end < bytes.len() && bytes[line_end] != b'\n' {
                line_end += 1;
            }
            let at_eof = line_end >= bytes.len();
            let line = String::from_utf8_lossy(&bytes[i..line_end]);
            let l = line.strip_suffix('\r').unwrap_or(&line);
            if l.is_empty() {
                if !self.data_lines.is_empty() {
                    events.push(self.data_lines.join("\n"));
                    self.data_lines.clear();
                }
            } else if let Some(d) = l.strip_prefix("data:") {
                let d = d.strip_prefix(' ').unwrap_or(d);
                if d != "[DONE]" {
                    self.data_lines.push(d.to_string());
                }
            }
            if at_eof {
                break;
            }
            i = line_end + 1;
        }
        let consumed = i;
        if consumed > 0 {
            self.buf.drain(..consumed);
        }
        events
    }
}

/// 正在流式累积的一个 step：它在 assistant 消息里的块下标与累积状态。
enum OpenStep {
    /// 思考块（`thought` step）
    Thought {
        /// 内容块下标
        content_index: usize,
        /// 已累积的思考文本
        thinking: String,
        /// 已累积的签名
        signature: String,
    },
    /// 正文块（`model_output` step）
    Text {
        /// 内容块下标
        content_index: usize,
        /// 已累积的正文
        text: String,
    },
    /// 工具调用块（`function_call` step）
    ToolCall {
        /// 内容块下标
        content_index: usize,
        /// 工具调用 id
        id: String,
        /// 工具名
        name: String,
        /// 参数增量累积器（装箱：它比其它变体大一个数量级）
        args: Box<StreamingArgs>,
    },
}

/// Interactions 事件的流式状态机：把 step 事件映射成 [`RawStreamEvent`]。
struct StepConverter {
    /// 服务端 step 下标 → 正在累积的 step 状态
    open: HashMap<u64, OpenStep>,
    /// 已达成的最终状态（`interaction.completed` 给出）
    status: Option<String>,
    /// 交互 id
    response_id: Option<String>,
    /// `interaction.completed` 里的 usage（token 统计），逐事件覆盖
    usage: Option<Value>,
}

impl StepConverter {
    /// 建一个空的转换器。
    fn new() -> Self {
        StepConverter {
            open: HashMap::new(),
            status: None,
            response_id: None,
            usage: None,
        }
    }

    /// 消费一个 SSE 事件，把增量转发给 `on_event`。
    fn handle(
        &mut self,
        event: &Value,
        content_blocks: &mut Vec<ContentBlock>,
        next_content_index: &mut usize,
        on_event: &mut Option<&mut PartialTranslator<'_>>,
    ) -> Result<()> {
        match event
            .get("event_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
        {
            "step.start" => {
                let index = event.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                let Some(step) = event.get("step") else {
                    return Ok(());
                };
                let ci = *next_content_index;
                match step.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "thought" => {
                        let signature = step
                            .get("signature")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        content_blocks.push(ContentBlock::Thinking {
                            thinking: String::new(),
                            thinking_signature: (!signature.is_empty()).then(|| signature.clone()),
                            redacted: None,
                        });
                        *next_content_index += 1;
                        self.open.insert(
                            index,
                            OpenStep::Thought {
                                content_index: ci,
                                thinking: String::new(),
                                signature,
                            },
                        );
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::ThinkingStart { content_index: ci });
                        }
                    }
                    "model_output" => {
                        content_blocks.push(ContentBlock::Text {
                            text: String::new(),
                            text_signature: None,
                        });
                        *next_content_index += 1;
                        self.open.insert(
                            index,
                            OpenStep::Text {
                                content_index: ci,
                                text: String::new(),
                            },
                        );
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::TextStart { content_index: ci });
                        }
                    }
                    "function_call" => {
                        let id = step
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string();
                        let name = step
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string();
                        content_blocks.push(ContentBlock::ToolCall {
                            id: id.clone(),
                            name: name.clone(),
                            arguments: json!({}),
                            thought_signature: None,
                            namespace: None,
                            arguments_error: None,
                        });
                        *next_content_index += 1;
                        self.open.insert(
                            index,
                            OpenStep::ToolCall {
                                content_index: ci,
                                id,
                                name,
                                args: Box::new(StreamingArgs::new()),
                            },
                        );
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::ToolCallStart { content_index: ci });
                        }
                    }
                    // 服务端的工具步骤（代码执行、URL 上下文、搜索）暂不支持，忽略。
                    _ => {}
                }
                Ok(())
            }
            "step.delta" => {
                let index = event.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                let Some(delta) = event.get("delta") else {
                    return Ok(());
                };
                let kind = delta.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let Some(open) = self.open.get_mut(&index) else {
                    return Ok(());
                };

                match (kind, open) {
                    (
                        "text",
                        OpenStep::Text {
                            content_index,
                            text,
                        },
                    ) => {
                        let piece = delta.get("text").and_then(|v| v.as_str()).unwrap_or("");
                        text.push_str(piece);
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::TextDelta {
                                content_index: *content_index,
                                delta: piece.to_string(),
                            });
                        }
                    }
                    (
                        "thought_summary",
                        OpenStep::Thought {
                            content_index,
                            thinking,
                            ..
                        },
                    ) => {
                        let piece = delta
                            .get("content")
                            .and_then(|c| c.get("text"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if piece.is_empty() {
                            return Ok(());
                        }
                        thinking.push_str(piece);
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::ThinkingDelta {
                                content_index: *content_index,
                                delta: piece.to_string(),
                            });
                        }
                    }
                    ("thought_signature", OpenStep::Thought { signature, .. }) => {
                        signature.push_str(
                            delta
                                .get("signature")
                                .and_then(|v| v.as_str())
                                .unwrap_or(""),
                        );
                    }
                    (
                        "arguments_delta",
                        OpenStep::ToolCall {
                            content_index,
                            args,
                            ..
                        },
                    ) => {
                        let piece = delta
                            .get("arguments")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if piece.is_empty() {
                            return Ok(());
                        }
                        args.push(piece);
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::ToolCallDelta {
                                content_index: *content_index,
                                delta: piece.to_string(),
                            });
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
            "step.stop" => {
                let index = event.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                let Some(open) = self.open.remove(&index) else {
                    return Ok(());
                };
                match open {
                    OpenStep::Text {
                        content_index,
                        text,
                    } => {
                        if let Some(slot) = content_blocks.get_mut(content_index) {
                            *slot = ContentBlock::Text {
                                text: text.clone(),
                                text_signature: None,
                            };
                        }
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::TextEnd {
                                content_index,
                                content: text,
                            });
                        }
                    }
                    OpenStep::Thought {
                        content_index,
                        thinking,
                        signature,
                    } => {
                        if let Some(slot) = content_blocks.get_mut(content_index) {
                            *slot = ContentBlock::Thinking {
                                thinking: thinking.clone(),
                                thinking_signature: (!signature.is_empty())
                                    .then(|| signature.clone()),
                                redacted: None,
                            };
                        }
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::ThinkingEnd {
                                content_index,
                                content: thinking,
                            });
                        }
                    }
                    OpenStep::ToolCall {
                        content_index,
                        id,
                        name,
                        args,
                    } => {
                        let raw = args.text();
                        let (arguments, arguments_error) =
                            parse_tool_call_arguments((!raw.is_empty()).then_some(raw));
                        if let Some(slot) = content_blocks.get_mut(content_index) {
                            *slot = ContentBlock::ToolCall {
                                id: id.clone(),
                                name: name.clone(),
                                arguments: arguments.clone(),
                                thought_signature: None,
                                namespace: None,
                                arguments_error,
                            };
                        }
                        if let Some(f) = on_event.as_mut() {
                            f.push(RawStreamEvent::ToolCallEnd {
                                content_index,
                                id,
                                name,
                                arguments,
                            });
                        }
                    }
                }
                Ok(())
            }
            "interaction.completed" => {
                let Some(interaction) = event.get("interaction") else {
                    return Ok(());
                };
                if self.response_id.is_none() {
                    self.response_id = interaction
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                }
                self.status = interaction
                    .get("status")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                if let Some(usage) = interaction.get("usage") {
                    self.usage = Some(usage.clone());
                }
                Ok(())
            }
            "error" => {
                let message = event
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("google stream error");
                Err(Error::msg(message.to_string()))
            }
            _ => Ok(()),
        }
    }
}

/// `interaction.completed` 的 status → prux stop reason。
fn map_status(status: &str) -> &'static str {
    match status {
        "completed" => "stop",
        "requires_action" => "toolUse",
        "incomplete" => "length",
        _ => "error",
    }
}

/// 从 `interaction.completed` 的 usage 对象读 token 统计（四类 token 的语义见文档）。
fn read_usage(usage: &Value, model: &ModelConfig) -> Usage {
    let field = |name: &str| {
        usage
            .get(name)
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            .min(u32::MAX as u64) as u32
    };
    let cached = field("total_cached_tokens");
    let thought = field("total_thought_tokens");
    let mut parsed = Usage {
        input: field("total_input_tokens").saturating_sub(cached),
        output: field("total_output_tokens") + thought,
        cache_read: cached,
        cache_write: 0,
        cache_write_1h: None,
        reasoning: (thought > 0).then_some(thought),
        total_tokens: field("total_tokens"),
        cost: Cost::default(),
    };
    compute_cost(&mut parsed, model.cost.as_ref());
    parsed
}

/// 组装流式结果：把累积的 content block 包成 assistant 消息。
fn build_result(
    content_blocks: Vec<ContentBlock>,
    stop_reason: Option<String>,
    error_message: Option<String>,
    usage: Option<Usage>,
    response_id: Option<String>,
    model: &ModelConfig,
) -> Result<StreamResult> {
    let message = AgentMessage {
        role: "assistant".to_string(),
        thinking_level: None,
        content: content_blocks,
        tool_call_id: None,
        tool_name: None,
        is_error: false,
        stop_reason,
        error_message: error_message.clone(),
        model: Some(model.model_id.clone()),
        provider: Some(model.provider.clone()),
        api: Some(model.api.clone()),
        usage: usage.clone(),
        response_model: None,
        response_id,
        diagnostics: None,
        deferred: None,
        raw_stop_reason: None,
        end_turn: None,
        timestamp: now_ms(),
        duration_ms: None,
        entry_id: None,
        details: None,
        citations: None,
    };

    Ok(StreamResult {
        message,
        usage,
        error_message,
    })
}

/// 发起 Interactions 流式请求并解析 SSE，返回归一化后的 [`StreamResult`]。
///
/// `on_event` 接收增量/结束事件（[`PartialTranslator`]），`on_payload` 在发送前改写请求体；
/// 网络失败、非 2xx 响应，或流在 `interaction.completed` 之前结束时返回 `Err`。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn stream(
    model: &ModelConfig,
    messages: &[AgentMessage],
    system_prompt: &str,
    tools: &[(String, String, Value)],
    reasoning_effort: Option<&str>,
    max_tokens: Option<u32>,
    mut on_event: Option<&mut PartialTranslator<'_>>,
    on_payload: Option<crate::core::provider::PayloadHook>,
    tool_choice: Option<&str>,
) -> Result<StreamResult> {
    let client = http::build_client()?;
    let mut body_json = build_body(
        model,
        messages,
        system_prompt,
        tools,
        reasoning_effort,
        max_tokens,
        tool_choice,
    )?;
    apply_payload_hook(&mut body_json, on_payload.as_ref());

    let response = send_with_retry(
        || {
            client
                .post(endpoint(model))
                .header("Content-Type", "application/json")
                .header("Accept", "text/event-stream")
                .bearer_auth(&model.api_key)
                .headers(provider_extra_headers(model))
                .body(body_json.clone())
        },
        DEFAULT_MAX_RETRIES,
        model.max_retry_delay_ms,
    )
    .await?;

    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        let body = match plan_limit_hint(status, &text) {
            Some(hint) if hint.ends_with('.') => format!("{hint} {}", truncate_for_error(&text)),
            Some(hint) => format!("{hint}: {}", truncate_for_error(&text)),
            None => truncate_for_error(&text),
        };
        return Err(Error::ProviderStatus { status, body });
    }

    let mut stream = response.bytes_stream();
    let mut content_blocks: Vec<ContentBlock> = Vec::new();
    let mut next_content_index = 0usize;
    let mut converter = StepConverter::new();
    let mut sse = InteractionsSse::new();
    let mut total_bytes: usize = 0;

    // 供应商原始流事件：无扩展订阅时零开销（一次流只查一次）
    let capture_stream_events = core::extensions::has_provider_stream_event_handlers();

    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => return Err(Error::msg(format!("stream read failed: {}", e))),
        };
        track_stream_bytes(&mut total_bytes, chunk.len())?;
        for data in sse.push(&chunk) {
            let event: Value = match serde_json::from_str(&data) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if capture_stream_events {
                core::extensions::dispatch_provider_stream_event(
                    &model.provider,
                    &model.api,
                    &model.model_id,
                    &event,
                );
            }
            converter.handle(
                &event,
                &mut content_blocks,
                &mut next_content_index,
                &mut on_event,
            )?;
            if converter.status.is_some() {
                break;
            }
        }
        if converter.status.is_some() {
            break;
        }
    }

    // 流在 interaction.completed 之前结束属于中断的回合，不是短回答。
    let Some(status_text) = converter.status.clone() else {
        return Err(Error::msg(
            "Google stream ended before interaction.completed".to_string(),
        ));
    };

    // 未收尾的 step 按已累积内容定稿（服务端漏发 step.stop 时不能丢内容）。
    let mut leftover: Vec<u64> = converter.open.keys().copied().collect();
    leftover.sort_unstable();
    for index in leftover {
        let expel = json!({ "event_type": "step.stop", "index": index });
        converter.handle(
            &expel,
            &mut content_blocks,
            &mut next_content_index,
            &mut on_event,
        )?;
    }

    let usage = converter
        .usage
        .as_ref()
        .map(|usage| read_usage(usage, model));

    let stop_reason = map_status(&status_text).to_string();
    if stop_reason == "error" {
        return Err(Error::msg(format!(
            "Interaction ended with status {status_text}"
        )));
    }

    build_result(
        content_blocks,
        Some(stop_reason),
        None,
        usage,
        converter.response_id,
        model,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 429 的两种计划额度文案分开归类；其它状态码与普通响应体原样不动。
    #[test]
    fn plan_limit_hint_classifies_plan_errors() {
        let status = reqwest::StatusCode::TOO_MANY_REQUESTS;
        assert_eq!(
            plan_limit_hint(
                status,
                r#"{"error":{"details":[{"reason":"not-on-plan"}]}}"#
            ),
            Some("this model is not included in the Google AI Ultra plan")
        );
        assert_eq!(
            plan_limit_hint(
                status,
                r#"{"error":{"message":"plan allowance exhausted"}}"#
            ),
            Some("the Google AI Ultra plan allowance is used up")
        );
        assert_eq!(plan_limit_hint(status, "rate limited"), None);
        assert_eq!(
            plan_limit_hint(reqwest::StatusCode::BAD_REQUEST, "allowance"),
            None,
            "只有 429 才做这层分类"
        );
    }

    /// 401 与 403 权限范围不足统一提示重新登录；其它 403 不误判。
    #[test]
    fn plan_limit_hint_classifies_sign_in_errors() {
        assert_eq!(
            plan_limit_hint(reqwest::StatusCode::UNAUTHORIZED, "{}"),
            Some("Please sign in again.")
        );
        assert_eq!(
            plan_limit_hint(
                reqwest::StatusCode::FORBIDDEN,
                r#"{"error":{"details":[{"reason":"ACCESS_TOKEN_SCOPE_INSUFFICIENT"}]}}"#
            ),
            Some("Please sign in again.")
        );
        assert_eq!(
            plan_limit_hint(
                reqwest::StatusCode::FORBIDDEN,
                r#"{"error":{"message":"insufficient authentication scopes"}}"#
            ),
            Some("Please sign in again.")
        );
        assert_eq!(
            plan_limit_hint(reqwest::StatusCode::FORBIDDEN, "permission denied"),
            None
        );
    }
}
