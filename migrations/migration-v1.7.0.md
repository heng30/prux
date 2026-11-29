# Prux 迁移指南：pi 1.5.2 → 1.7.0

> **来源**：pi 仓库 tag `v1.5.2` → `v1.7.0`（含 `[1.6.0]` / `[1.6.1]` / `[1.7.0]` 三段，末尾另记
> `[Unreleased]`）各包 `packages/*/CHANGELOG.md`，逐条对照 prux 现码核对（引用点写了 `文件:行号`）。
> prux 基线：pi **1.5.2**（上一份指南 `migrations/migration-v1.5.2.md` 已收口）。
> 状态：第一节的 🔧 与 ⚠️ 条目（1.16 / 1.27 为明确不实现或不修）、第二节的 2.1–2.7、第四节数据面
> 与 1.26 的导出链接均已完成，落点写在各自条目的「本次已修」里；仍开着的是 2.8（Radius / `pi-image` /
> `pi-decision`，需新增 provider，不排期）、2.9（无移植价值），以及 1.5 / 1.25 的 Windows 分支
> （代码已就位但本仓工具链交叉编译缺 mingw，未跑过类型检查，也未实测）。
>
> **收录规则**：只收录 ① prux 已实现功能的 bug 修复/行为变更 ② 1.5.2→1.7.0 区间内 pi 新增的能力。
> prux 没有、且在本区间之前就已存在的 pi 能力（Bedrock、Radar/Radius、openai-codex、Codex CLI、
> llama.cpp 扩展、mistral/cloudflare provider、Anthropic message threads、安装遥测、npm 扩展包、
> node/nix 打包面）不逐条列，第五节汇总；其中在本区间**新增**的部分（Radius 图片/决策模型、
> `--agent-dir`、OSC 7577）仍在第二节保留一行，避免漏判。

**状态标记**：🔧 应修/应移植　⚠️ 需对照 pi 逐项核对（口径可能已偏差或需实测）　✅ 已满足/无此问题（附理由）
❌ 结构性不适用（prux 无对应实现）　🆕 本区间新增的候选移植项

---

## 零、总体判断

| 分类 | 条目 | 数量 |
|---|---|---|
| 🔧 应修（改动明确、收益直接） | 1.1、1.3–1.5、1.8–1.10、1.13–1.15、1.18、1.21–1.23、1.28–1.32、1.36 | 20 |
| ⚠️ 需核对（口径/实测依赖） | 1.2、1.6、1.11、1.12、1.16、1.19、1.20、1.24、1.25、1.26（最后一条）、1.33、1.35 | 12 |
| ✅ 已满足 / ❌ 不适用 / 明确不修 | 1.7、1.17、1.34、1.37、**1.27（依赖内部，等上游）**、第三节、第五节 | — |
| 🆕 新增能力（候选移植） | 2.1–2.9 | 9 |
| 数据面（需 `sync-models` + 代码侧默认表） | 第四节 | 6 组 |

**建议实施顺序**：

1. **P0 一行级修复**：1.18（models.json 解析失败静默）、1.22（`!command` 凭据状态误报）、
   1.21（`/copy` 拿到空文本）、1.9（`request_too_large` 子串误判）、1.8（重试串补齐）、
   1.36（MCP 摘要回退 instructions）。
2. **P1 工具语义**：1.1（find pattern 相对搜索目录）、1.2（read 图片提示落库）、
   1.3/1.4（bash 截断与临时文件失败）、1.5（Windows Git Bash 探测）。
3. **P2 协议正确性**：1.10（strict 工具三处）、1.11（`developer` role 与 `requiresNonNullAssistantContent`）、
   1.12（Gemini 前缀 ID 与 block 原因）、1.16（Copilot 缓存字段接线）。
4. **P3 渲染/终端**：1.28–1.32（清屏后图片重传、超链接上限、历史去重、剪贴板 MIME、Mermaid 提示）、
   1.33（键位提示取配置）。
5. **P4 新能力**：2.1/2.2（OSC 7577 + `--agent-dir`）、2.3/2.4（codemode 图片与 `responseId`）、
   2.6/2.7（ext 对话框 kind、逐条 notices 设置）。
6. **数据面**：先跑 `make sync-models`，再动第四节列的默认表与登录 key。

---

## 一、Bug 修复（prux 已有功能，升级时应评估移植）

### A. 工具层

#### 1.1 🔧 find 的 pattern 语义：没有相对搜索目录，`**/` 还会越过搜索根

**pi 1.6.0 Changed**（#12066）：pattern 现在相对「搜索目录」（同 grep 的 `glob`）：`src/*.ts` 能匹配
`src/a.ts`，但不再匹配 `pkg/src/a.ts`；不含 `/` 的 pattern 仍按文件名任意深度匹配。

**prux 现状**：`src/core/tools/find.rs:75-79` 对含 `/` 的 pattern 加 `--full-path` 并改写成
`**/pattern`，从不相对化到 `search_path`。于是两条上游 bug 都还在：`src/**/*.ts` 在主仓根目录搜
`src` 时能命中任意深度的同名目录；`./` 前缀那半已修（`find.rs:72` 的 `trim_start_matches("./")`）。
「恰好 limit 条」的提示已按 `+1` 探测（`find.rs:68-70`），不是问题。

**建议**：pattern 先相对 `search_path` 归一（子进程 `current_dir` 设到搜索结果根，或把 pattern
剥成相对形式再交 fd），`**/` 只按「零或多级」语义展开。补「path 是子目录 + pattern 带子目录」
与「项目根下有同名子目录」两条用例。

**本次已修**：带 `/` 的 pattern 改成按搜索目录拼 `"{search}/{pattern}"` 再配 `--full-path`，不再改写成
`**/<pattern>`——`path: "src"` 下 `src/*.ts` 只命中 `src/a.ts`，`**/src/*.ts` 才按任意深度匹配。

#### 1.2 ⚠️ read 把「模型不支持图片」写进会话正文

**pi 1.6.0 Fixed**（#12131）：read 曾把「当前模型不支持图片」的提示存进工具结果，切到视觉模型后
这条陈旧文本仍会被回放给模型；现在图片仍按请求替换成占位符，警告只在 TUI 显示（折叠时也显示）。

**prux 现状**：按请求替换占位符那半已做（`src/core/provider/anthropic.rs:250-266`），但
`src/core/tools/read.rs:380-383` 仍把 `... not supported by this model.]` 写进 `ToolResult` 正文
并落库，切模型后照样回放；也没有「仅 TUI」的警告通道。

**建议**：正文只留占位符本身，把「不支持图片」改成渲染层的一次性警告（复用 `note_warning_once`，
`src/core/agent_session.rs:604-611`）。

**本次已修**：正文只写 `[Image content omitted: no image was attached.]`，原因落 details 的
`imageOmitted: model_does_not_support_images`，可回放文本里不再出现「模型不支持图片」。
TUI 一次性警告没加：原因已在 details 且该提示每次 read 都会出现，加警告等于重复。

#### 1.3 🔧 bash：输出以「超长行 + 空行」结尾时返回 `(no output)`

**pi 1.6.1 Fixed**（#12350）：50KB 以上的行后面跟一个空行时，尾巴截断结果为空，工具曾返回
`(no output)`；现在显示该行的结尾。另一条「一行超过 ~100KB 结尾」已按 `last_line_partial` 处理。

**prux 现状**：`src/core/tools/bash.rs:786-792` 的 `last_line_partial` 分支覆盖了 100KB 那半；
但「大行 + 空行」时 `truncate_tail` 剩余为空，`:776-800` 只拼截断提示（形如
`[Showing lines 3-2 of 2 (50KB limit)...]`），临时文件也没建成时直接落回 `(no output)`
（`bash.rs:521`、`:797`）。

**建议**：尾巴为空但发生过截断时，回退到「该行结尾 N 字符」而不是 `(no output)`；补两条用例
（大行 + 空行、大行 + 空行且临时文件不可写）。

**本次已修**：截断提示统一由 `build_bash_output` 拼：`last_line_partial` 时报「该行结尾 N 字符 + 行长」，
并按 `full_output_note` 说明存档去向，「大行 + 空行」不再出现 `3-2` 这种倒挂区间，也不再落回 `(no output)`。

#### 1.4 🔧 bash：完整输出临时文件写失败被静默吞掉

**pi 1.6.1 Fixed + Added**（#10585）：`/tmp` 满、超额或无权限时 pi 曾崩溃；现在保留截断输出并说明
「完整输出为什么存不下来」，并把原因作为结构化输出 `full_output_error` / details `fullOutputError`
与 `BashResult`、`BashExecutionMessage` 的字段暴露出来。未知原因导致的截断在没有存档时也要在
模型上下文和 TUI 里说明。

**prux 现状**：`src/utils/output_files.rs:71-76` 只返回 `io::Error`，`src/core/tools/bash.rs:677-679`
用 `if let Ok(...)` 吞掉失败——不崩溃，但既不说明原因也不给任何提示；`:53-65` 的 details 结构体
只有 `output/truncated/fullOutputPath/exitCode/wallTimeSeconds`，没有 `fullOutputError`。

**建议**：`ToolOperations::write_output_file` 改成带原因的 `Result`，把原因放进 details 的新字段
（新增字段见 2.5），TUI 与模型上下文都要能看到。

**本次已修**：写失败的原因经 `full_output_error` 带到 details 的 `fullOutputError`，上下文里按三种情形
说明——有存档给路径、存不下给原因（`Full output could not be saved: <err>`）、没尝试存档给
`Full output was not saved.`。

#### 1.5 🔧 Windows：找不到 Git for Windows 时退回 WSL 的 `System32\bash.exe`

**pi 1.6.1 Fixed**（#12408）：装在 Program Files 之外的 Git for Windows 会漏检，命令被交给 WSL
启动器；现在先问 PATH 上 `git.exe` 的 `git var GIT_SHELL_PATH`（Git 2.47+），再用它的 Git Bash。

**prux 现状**：`src/core/tools/bash.rs:209-243` 的 `find_bash` 只查 `$PATH` 与 `/bin/bash`，
没有 `git var` 探测，PATH 里 WSL 的 `bash.exe` 会被优先命中（Windows 专属）。

**建议**：Windows 分支先 `git var GIT_SHELL_PATH`，失败再退回现有的 PATH 扫描；结果缓存一次。

**本次已修**：`git_bash_path()` 先问 PATH 上的 `git var GIT_SHELL_PATH`（并校验可执行），失败才退回 PATH
扫描与 `/bin/bash`；结果由 `BASH_PATH` 的 `get_or_init` 缓存一次。Windows 分支同上一条，未实测。

#### 1.6 ⚠️ 键位提示与「取消键」写死，没跟配置走

**pi 1.7.0 Fixed**（#12518，另有一批同类）：扩展编辑器与会话重命名提示写死而不是
`tui.input.submit`；`/hotkeys` 取消补全应写 `tui.select.cancel`；设置子菜单、`/config` 选择器、
会话选择器、全屏复制设置曾用硬编码键名；运行 `!` 命令时的取消提示也没跟 `app.interrupt` 走。

**prux 现状**：`!`/`!!` 在本机同步阻塞执行（`src/modes/tui/handlers.rs:722-731`、
`src/modes/tui/handlers/tools.rs:111`），运行中没有提示，那半无从修；但「提示写死」普遍存在：
`src/modes/tui/render/settings_selector.rs:135,207` 写死 Enter/Esc，`keybindings.rs:775` 的
`display_for` 只在少数位置使用（`panel.rs` 等 20 余处仍是字面 `escape/ctrl+c`）。

**建议**：把设置列表、选择器、确认面板的键名统一走 `keybindings::display_for`，
`/hotkeys` 里的取消项改 `tui.select.cancel`。

**本次已修**：`render::key_hint()`（`src/modes/tui/render.rs`）统一取全局绑定的展示文本，
设置列表与子菜单、扩展设置面板、`/model` 与 `/thinking` 面板、会话列表空态全部改为它
（`render/{settings_selector,ext_settings,panel,session_selector}.rs`）。`!` 命令同步执行那半仍无从修。

#### 1.7 ✅ `!!` 已在上下文之外，`!` 才进上下文

**pi 1.7.0 Fixed**（#12513）：`!!` 命令曾计入上下文估算，导致大输出提前触发压缩。prux 一开始就把
`!!` 的输出排除在上下文外（`src/modes/tui/handlers.rs:715-737`），无此问题。

### B. provider / 协议层

#### 1.8 🔧 可重试错误清单缺一批串

**pi 1.6.0/1.6.1 Fixed**（#12064、#12128、#12206、#12227、#12240）：`Connection closed.`、
Node socket 错误码（`read ECONNRESET` / `write EPIPE` / `connect ETIMEDOUT`）、Cloudflare HTTP 525、
网关四条文案（"provider is temporarily unavailable" / "ended the response before it was complete" /
"connection to the provider was reset" / "reported a failure while generating the response"）、
Anthropic 流内 `api_error`、OpenRouter 空响应与 "stopped before completing the response"、
`finish_reason: "error"`、"request rate increased too quickly" 类限流，都应自动重试。

**prux 现状**：判定在 `src/core/agent_session.rs:2399` `is_retryable_assistant_error`（`retry.rs` 只管
状态码）。已满足：`Connection closed.`（靠 `:2452` 的裸 `"connection"` 命中）、Anthropic 流内错误
（`anthropic.rs:1714` 事件名 `error` 直接 `Err`）、未知 `finish_reason`→error（`completions.rs:1620`）。
仍缺：HTTP 525（`:2544` 的 CODES 只有 429/500/502/503/504/520/524）、三条网关文案（只有
`:2437` "the service is temporarily unavailable"）、`request rate increased too quickly`
（`:2432-2433` 只有 `rate limit` / `too many requests`）、errno 形式（有 `connection reset`、
`timed out`，无 `EPIPE`）、空响应/提前停止（无检测）。

**建议**：按上游四个 PR 的字符串补表，并给「宽泛命中」加一层收窄——现在裸 `"connection"`
会把参数校验类错误也判成可重试。

**本次已修**：CODES 补 525；文案补 `the provider is temporarily unavailable`、
`ended the response before it was complete`、`the connection to the provider was reset`、
`reported a failure while generating the response`、`request rate increased too quickly`。

#### 1.9 🔧 `request_too_large` 子串误判成上下文溢出

**pi 1.6.1 Fixed**（#12343 / #12438）：`plugin_request_too_large` 这类嵌在长标识符里的错误码曾被
当成溢出，进而压缩重试。

**prux 现状**：`src/core/agent_session.rs:3306` 用裸子串判断，同 bug。**建议**：按上游改成
「错误码整体等于/始于已知溢出码」，或要求词边界匹配。

**本次已修**：`request_too_large` 改由 `contains_identifier` 判独立错误码（前后不能紧邻标识符字符），
`plugin_request_too_large` 不再触发压缩重试。

#### 1.10 🔧 strict 工具：三处口径不对

**pi 1.6.0/1.6.1 Fixed**（#12049、#12286、#12067、#12212）：
① schema 里含没有 `type` 的节点（`items: {}`、`Type.Unknown()`、裸 `const`）时 OpenAI 会 400，
应退回非 strict，`strict: "require"` 在本地直接报错，只有 `enum` 的节点保持 strict；
② GitHub Copilot 的 Responses API 模型（GPT/Grok/MAI-Code）以前根本不发 `strict`，Copilot 当 strict
处理，导致可选参数被填空字符串或臆造值，应显式 `strict: false`（schema 约束采样的工具 `true`）；
③ 非 strict 的 Anthropic 工具丢根 `additionalProperties` 与 Draft 7 tuple 的 `$schema`。

**prux 现状**：① `src/core/provider/completions.rs:644-666` 只补 required/additionalProperties，
无「无 `type` 节点退回非 strict」，也没有 `strict: "require"` 的本地失败；②
`src/core/provider/responses.rs:503-529` 从不发 `strict` 字段；③ `src/core/provider/anthropic.rs:702-714`
的 `input_schema` 只取 `type/properties/required/$defs`，根 `additionalProperties` 与 `$schema` 恒丢。

**建议**：抽一个共用的 schema 体检函数（遍历找缺 `type` 的节点 + 判 tuple），completions / responses /
anthropic 三处各自消费；补金样例测试。

**本次已修**：新增 `provider::schema_is_strict_safe`（递归找缺 `type` 的节点），completions 与 responses
都按它决定是否给单个工具下发 `strict`；Responses 现在显式发 `strict`（Copilot 不再误按 strict 处理）；
Anthropic 的非 strict 工具保留根 `additionalProperties` 与 `$schema`。

#### 1.11 ⚠️ system 消息角色：`developer` 只该给 `api.openai.com`

**pi 1.6.0 Fixed**（#10741）：推理模型的 system 消息（系统提示词与中途 system 消息）只在
`api.openai.com` 用 `developer` role，其它 host（Azure、OpenRouter）用 `system`，`compat.supportsDeveloperRole`
可覆盖；Groq Qwen 曾因 `developer` 报 `400 Unexpected message role`。

**prux 现状**：`src/core/provider/convert.rs:93-101` 依赖 `supports_developer_role`，而
`src/core/model_resolver.rs:850` 的默认值是 **false**——即永远发 `system`。不会撞 Groq 那个 400，
但 OpenAI 侧也拿不到 `developer` 语义，与上游有偏差。另一条：工具调用后无文本时 Cloudflare Workers AI
曾因发 `null` 而 400，prux 有 `requiresNonNullAssistantContent` 开关（`completions.rs:186-195`），
但 `assets/models/models.all.json` 里 **0 条模型声明**，实际恒发 `null`。

**建议**：默认值改成「按 baseUrl 是否 api.openai.com 判定」，并给目录补 `supportsDeveloperRole`；
`requiresNonNullAssistantContent` 按上游模型清单落到同步脚本的派生规则里。

**本次已修**：`supports_developer_role` 的默认值改为 `is_openai_api_host(&base_url)`
（`model_resolver.rs`），`compat.supportsDeveloperRole` 仍可覆盖。
`requiresNonNullAssistantContent` 不补：全仓无 cloudflare worker-ai provider（第五节），没有模型需要它。

#### 1.12 ⚠️ Google：带前缀的 Gemini 3+ ID 拿不到 tool-call id，block 原因不报

**pi 1.6.1 Fixed**（#12321、#12330，另加 #12184）：`vendor-gemini-4-argon` 这类带前缀的 ID 曾被
当成旧 Gemini，拿不到 strict 工具与 tool-call ID；prompt 被 block 时曾报「不完整流」，现在报出
block 原因与 safety ratings；`xhigh` 曾报 `Unsupported Google thinking level mapping ...`。

**prux 现状**：`xhigh` 已兜底（`google.rs:139-152` 未知档落 `HIGH`）；thinking 档位正则也认前缀 ID
（`google.rs:103-110`）；但 `google.rs:86` 的 `requires_tool_call_id` 用 `strip_prefix("gemini")` 判版本，
前缀 ID 拿不到 tool-call id；`google.rs:603-608` 只把未知 `finishReason` 转错误，全仓没有
`promptFeedback` / `safetyRatings` 解析，`google.rs:1197` 仍报 "ended without a finish reason"。

**建议**：版本判定改成「含 `gemini-N` 子串」的正则；`promptFeedback.blockReason` 与
`safetyRatings` 拼进错误文案。

**本次已修**：`requires_tool_call_id` 改用 `gemini-(?:live-)?(\d+)` 正则（带前缀 / `-live` 中缀都认）；
新增 `google_prompt_block()`，流结束仍无 `finishReason` 时优先报拦截原因与逐条 safety ratings。

#### 1.13 🔧 图片/分类器 usage 丢 reasoning，且没有 `imageOutput` 两个字段

**pi 1.7.0 Fixed + Added**（#12462 之外的计费一族）：图片与分类器调用的 `usage.reasoning` 恒丢；
新增 `Usage.imageOutput`（图片输出 token，是 `output` 的子集）与 `cost.imageOutput`（图片输出单价），
`calculateCost()` 按拆分计价，没有拆分时全部 output 按图片价。

**prux 现状**：`src/core/provider/images.rs:255`、`classifier.rs:562` 都是 `reasoning: None`；
`src/core/provider/usage.rs:43-90` 的 `Usage`/`Cost` 无 `image_output` 字段。

**建议**：先加两个可选字段（序列化兼容），再把 OpenRouter 的
`completion_tokens_details.{reasoning_tokens,image_tokens}` 与 `image_output` 单价接上。

**本次已修**：`Usage` / `Cost` 加 `image_output`，图片与分类器都从
`completion_tokens_details.reasoning_tokens` 接上 `reasoning`；`apply_image_output_rate` 按
`cost.imageOutput` 把图片那部分输出 token 重算，没有拆分单价时全部按文本价。

#### 1.14 🔧 OpenRouter 图片生成失败仍报成功，也不用上报金额

**pi 1.7.0 Fixed**：没有 `choices`、provider 返回错误、`finish_reason` 不成功时曾报成功；现在还应
使用 OpenRouter 上报的实付金额（含上下文分档）。

**prux 现状**：`src/core/provider/images.rs:159-220` 恒置 `stop_reason:"stop"`，不校验
`choices`/`error`/`finish_reason`，费用走目录单价（`:171`）。

**建议**：按 chat 侧同一套判定处理（`completions.rs:1620` 已有 finish_reason 归类可复用）。

**本次已修**：没有 `choices`、`finish_reason` 非 `stop`、响应带 `error` 都按失败返回；
费用先走目录单价再用 `apply_reported_cost` 采用 OpenRouter 上报的实付金额。

#### 1.15 🔧 分类器结果没有 `responseId`，也不采用上报金额

**pi 1.6.1 Added**：分类器结果新增 `responseId`（OpenRouter System One 填 generation ID），其计费金额
替换目录估算（`totalFromProvider: true`）。

**prux 现状**：`src/core/provider/classifier.rs:122-145` 的 `ClassifierResult` 无 `response_id`，
费用只走 `compute_cost` 估算。

**建议**：字段与 `usage` 里的 `totalFromProvider` 一起加（与 chat 侧 1.5.2 迁移的 2.11 同口径）。

**本次已修**：`ClassifierResult.response_id` 落地（OpenRouter System One 的 generation id），金额同样走
`apply_reported_cost`，上报值优先于目录估算。

#### 1.16 ❌ 明确不实现：Copilot 的改工具缓存失效与 `reasoning_opaque` 回传

**结论：不实现。** `supportsMidConvoToolChanges` 与 `reasoning_opaque` 都只在 GitHub Copilot 的
Claude 5.x / GPT-6 上生效，prux 侧没有可验证的 Copilot 订阅环境：两项都无法用真实请求确认是否
触发了上游要修的行为，改动只能靠猜。`supportsMidConvoEffort` 已在 `model_resolver.rs` /
`anthropic.rs` 接好，目录侧 `promptCache.{short,long}` 保温（`src/core/cache_warmer.rs`）也已在，
缺口只剩这两项，不影响非 Copilot provider。

**pi 1.7.0 Fixed + Changed**（#12316、#12418）：Copilot 的 Claude 5.x 在改工具时以消息形式告知模型
（`supportsMidConvoToolChanges`），GPT-6 用 `configuration_update`；openai-completions 上的 Copilot
模型把 `reasoning_opaque` 存到 thinking block 随 `reasoning_text` 回传，曾回合间丢推理状态。

#### 1.17 ✅ 已满足的重试/角色细项

- Anthropic 流内 `api_error` 已按错误结束（`anthropic.rs:1714`）。
- Google `xhigh` 已有兜底（`google.rs:139-152`）。
- 扩展 provider 刷新无「随目录规模二次」问题：`src/core/model_refresh.rs:57-152` 每 provider 一次抓取，
  无 per-model 目录扫描。
- `mistral-medium-3.5`、`llama.cpp` 默认端口、`pi update` 的 WSL/Windows 分支：prux 无对应 provider/命令。

### C. 会话 / CLI / 设置 / 导出

#### 1.18 🔧 `models.json` 解析失败被静默吞掉

**pi 1.7.0 Fixed**（#12522 / #12523）：写错（如 `"contextWindow": "32000"`）时只有真正取模型的路径报
`Model "..." not found` 或 `No API key found`；现在把错误作为 warning 放进 diagnostics，所有模式都报，
交互模式按警告而不是错误显示。

**prux 现状**：`src/core/model_config.rs:56-61` 的 `read_file()` 解析失败直接返回 `None`，
既不 warning 也不进 diagnostics，症状与上游修之前一致。

**建议**：`read_file` 返回 `Result`（或附带 `Option<String>` 诊断），由启动路径统一收集一条 warning，
交互模式进聊天、其它模式写 stderr。

**本次已修**：解析失败走 `diagnostics::report`（key 为 `models-json-parse|<path>`），`read_file` 仍返回
`None` 让调用方按内置目录继续；TUI 启动与会话切换把未上报项送进聊天区，RPC 写 stderr。

#### 1.19 ⚠️ 「模型回落」只在启动时报

**pi 1.6.0 Fixed**：`Could not restore model <provider>/<model>. Using <fallback>` 曾只在交互式启动时
显示；`/resume`、`/fork` 或 print/JSON/RPC 模式换了模型却不提示。

**prux 现状**：只有启动路径 `eprintln!`（`src/cli/startup.rs:256-261`、`:456-460`），
切换会话/分叉后无提示。

**建议**：与 1.18 共用诊断通道，在「会话载入模型」处统一产生。

**本次已修**：`src/core/diagnostics.rs`（`report` / `take_unreported` / `flush_to_stderr`，同 key 只记一次），
启动回退的两处 `eprintln!`（`startup.rs` 的「模型不可用」与「回退后仍不可用」）改走 `report`；
会话载入/替换回执（`handlers/events.rs` 的 `on_session_switched`）统一把未上报项送进聊天区。

#### 1.20 ⚠️ 会话替换后发现的问题没有统一出口

**pi 1.6.0 Fixed**（#11264 一族）：`/new`、`/resume`、`/fork` 或 RPC 替换会话时发现的问题
（扩展加载失败、`enabledModels` 一个都没匹配）曾完全不显示；现在交互模式进聊天、print/JSON/RPC 写
stderr，同一问题只报一次（SDK 侧 `takeUnreportedDiagnostics()`）。

**prux 现状：** 只有工具告警的一次性去重（`src/core/agent_session.rs:604-611` 的 `note_warning_once`），
没有会话级 diagnostics 集合，也没有「取出未上报项」的接口。

**建议**：先落一个 `Vec<Diagnostic>`（带 key 去重）挂在会话运行时上，1.18/1.19 一并接进来。

**本次已修**：落地的是进程级登记表而不是会话运行时（prux 无 SDK 侧 `takeUnreportedDiagnostics`）；
生产者：`models.json` 解析失败（`model_config::read_file`）、模型回落（`startup.rs` 两处）、
`enabledModels` 的 NoMatch / InvalidThinkingLevel / Ambiguous（`startup.rs` 的 scope 诊断）；
消费者：TUI 启动（`tui::init_app`）与会话切换（`on_session_switched`）进聊天区，RPC 启动
（`extensions/rpc/server.rs`）写 stderr。

#### 1.21 🔧 `/copy` 与 `get_last_assistant_text` 在工具调用中途拿到空文本

**pi 1.6.0 Fixed**（#12119 / #12121）：工具调用中途按 Esc 或 provider 报错后，`/copy` 曾说
`No agent messages to copy yet.`；现在复制上一条回答，RPC 的 `get_last_assistant_text` 跳过同样的消息。

**prux 现状**：`src/modes/tui/handlers/mouse.rs:649-651`、`src/extensions/rpc/server.rs:1021-1023`
都只取最后一条 `role=="assistant"`，不跳过空文本。

**建议**：两处共用同一个「最后一条有正文的 assistant 消息」helper。

**本次已修**：新增 `agent_session::last_assistant_text`（跳过没有正文的 assistant 消息），
`/copy`（`handlers/mouse.rs`）与 RPC `get_last_assistant_text` 共用。

#### 1.22 🔧 `/login` 对失败的 `!command` 凭据仍显示「已配置」

**pi 1.6.1 Fixed**（#12164）：auth.json 里是取不出来的 `!command` 时 `/login` 显示已配置、请求却报
`No API key found`；现在显示 `stored key did not resolve`、`{configured:false, source:"stored"}`，
再次输入同一 `!command` 会重新执行而不是复用缓存失败。

**prux 现状**：失败结果不入缓存那半已对（`src/core/auth.rs:147-152` 只在成功后 `cache.insert`）；
但 `src/core/model_config.rs:239-241` 的 `config_value_configured` 对 `!` 开头恒返回 `true`。

**建议**：`config_value_configured` 对 `!` 开头实际跑一次（结果短缓存），失败返回未配置 + 原因。

**本次已修**：`config_value_configured` 对 `!` 开头改走 `cached_command_key`（带 TTL 缓存，失败与空输出
都不入缓存），解析不出值即算未配置。

#### 1.23 ✅ 已修：`showCacheMissNotices` 已拆成逐类别的 notices 设置
**本次已修**：`NoticeKind` + `read_notice` / `write_notice`（`src/core/settings_manager.rs`），
键为 `notices.{cacheMisses,cacheWarming,compactionCosts,reasoningDrops}`；未单独设置的类别回退到旧键
`showCacheMissNotices`（等价于旧值迁移，不额外写盘）。TUI `/settings` 与 GUI 设置面板各给
「Cache miss notices」「Cache warming notices」两条；压缩费用与推理丢弃两类目前没有发提示的点，
只保留 schema 键。

**pi 1.6.1 Breaking + New**：单项 `showCacheMissNotices` 被换成 `notices.cacheMisses`、
`notices.cacheWarming`、`notices.compactionCosts`、`notices.reasoningDrops`（在 `/settings` 的 Notices
分组下），旧值迁移为四项全开；`get/setShowCacheMissNotices` 删除。

**prux 现状**：仍是单项（`src/core/settings_manager.rs:1349-1358`），`/settings` 只有一条
"Cache miss notices"（`src/modes/tui/settings_selector.rs:443-448`），压缩费用与推理丢弃没有独立开关。

**建议**：设置结构改成四个 bool + 旧键迁移（读一次 `showCacheMissNotices` 写四项），
面板加 Notices 分组。注意 1.6.0 那条「OpenAI 丢弃 reasoning item 的转录提示」也归 `notices.reasoningDrops`。

#### 1.24 ⚠️ 启动前对话框不带 blocked 程序状态

**pi 1.6.1 Fixed**（#12439）：项目信任、会话目录不存在、首次设置这些在交互模式启动前弹出的对话框曾
不带 `blocked` 状态（OSC 7501）；多行标题的 blocked 消息现在只取第一行，信任提示与首次设置报
`kind=permission`。

**prux 现状**：`first_line` 已做（`src/modes/tui/program_status.rs:446`）；但
`src/modes/tui/app.rs:871-897` 明确把项目信任/会话修复对话框排除在 `program_status_blocked` 之外，
`kind=permission` 报不出来。首次设置流程 prux 没有，不适用。

**建议**：把信任对话框纳入 `program_status_blocked` 并给 `BlockedKind::Permission`。

**本次已修**：`PanelKind::ProjectTrust` / `ProjectTrustDialog` → `BlockedKind::Permission`（`app.rs`），
回归测试补在 `program_status_blocked_only_covers_extension_and_login_dialogs`。

#### 1.25 ⚠️ Windows：Ctrl+Break 与控制台关闭没走正常退出

**pi 1.7.0 / 1.6.1 Fixed**（#12133、#12283 一族）：控制台 Ctrl+Break 曾让 pi 不恢复终端就退出；
关闭控制台窗口/终端标签页会跳过 `session_shutdown` 并留下 bash 工具起的命令；外部 `kill -TSTP`
会让 pi 停在全屏备用屏里（鼠标追踪与 Kitty 键盘协议残留），现在按 Ctrl+Z 一样挂起并在 `fg` 后重绘。

**prux 现状**：Unix 有 SIGTERM/SIGHUP（`src/modes/tui.rs:118-123`），**Windows 分支是空实现**
（`:126-128`）；SIGTSTP 完全没有 handler，Ctrl+Z 直接 `raise(SIGTSTP)`（`handlers.rs:552`）
且不先还原终端。`!` 命令是同步执行，无后台子进程可清理，那半不适用。

**建议**：Windows 侧接 `SetConsoleCtrlHandler`（至少 Ctrl+Break/Ctrl+Close → 正常 teardown）；
Unix 侧给 SIGTSTP 装 handler（先 `restore_terminal_modes`，`SIGCONT` 后整帧重绘）。

**本次已修**：Unix 侧完成——`SIGTSTP` handler 先 `restore_terminal_modes()` 再按默认动作重抛，
`SIGCONT` 置 `RESUME_REQUESTED`，主循环心跳分支重新 `enter_terminal_modes()` + 整帧重绘
（`src/modes/tui.rs`，`setup_terminal` 的终端初始化已抽成可重入的 `enter_terminal_modes`）。
**Windows 侧本次也接了**：`SetConsoleCtrlHandler` 接管 Ctrl+Break / 关闭控制台 / 注销 / 关机，
只置位 `SHUTDOWN_REQUESTED` 并返回 TRUE（Ctrl+C 不接管，TUI 里它是中断回合的快捷键），
`Cargo.toml` 补 `Win32_System_Console` feature。本机无 Windows 工具链（交叉编译缺 mingw），未实测。

#### 1.26 ✅ 已满足的会话/CLI 项

- 会话替换重载后选中项按路径恢复（`src/modes/tui/session_selector.rs:302-345`），不会选错会话。
- 压缩后十几万条目的上下文构建是循环 + `HashSet` 防环（`src/core/session_v4.rs:2753-2783`），无爆栈。
- `/tree` 导航只回填编辑框，不改 prompt 历史（`handlers/events.rs:179-182`；历史只在提交时
  `prompt_history::append`）。
- `enabledModels` 警告只在启动时 `eprintln!`（`src/cli/startup.rs:646-657`），不会在 `/new` 时糊到 TUI。
- 退出时直接 `write!`+`flush` 控制序列（`src/modes/tui.rs:1462-1479`），不存在「队列未刷完」的窗口。
- `/export` HTML 的模板替换用 Rust `String::replace`（`src/core/export_html/export.rs:61-72`），
  不存在 `$$`/`$&` 被当替换模式的问题（对应 `[Unreleased]` 那条）。
- ⚠️ 同一处仍有缺口：自定义工具输出里的 OSC 8 超链接转义码会原样进 HTML（上游 1.6.0 修的是
  「链接变成不可点的原始转义码」）。
  **本次已修**：`strip_escapes()`（`src/core/export_html/export.rs`）只剥 OSC 8 以外的转义序列，
  OSC 8 标记原样带进页面；导出页的 `splitOsc8Links()` / `escapeWithLinks()`
  （`assets/export-html/template.js`）把工具输出里的 OSC 8 转成
  `<a href target=_blank rel=noopener>`，URL 仍过 `sanitizeMarkdownUrl` 白名单。
  语法高亮路径（`highlightWithLinks()`）同样拆成链接，代价是各段独立高亮，链接边界会重置高亮状态。

### D. TUI / 终端 / 渲染

#### 1.27 ❌ 明确不修：Kitty 图像 ID 不在有符号 32 位范围内（Konsole 丢图）
**结论：不修。** ID 由 `ratatui-image` 的 `Picker::new_protocol_raw` 内部生成（`rand::random::<u32>()`），
`Kitty` 的字段与 `new_protocol` 用到的 `needs_resize` / `round_pixel_size_to_cells` 都是私有，
prux 侧无法注入自己的 ID；唯一能做到的是 repatch 或复刻它的缩放/补边/切块逻辑，两者都不划算
（维护一个 vendored 副本，还可能与上游渲染漂移）。影响面限于按有符号 32 位解析 ID 的终端（主要是
Konsole），kitty / WezTerm 接受无符号 ID，sixel / iTerm2 / halfblocks 不受影响。等上游修复后再擦掉这条。

**pi 1.7.0 Fixed**（#12548）：`allocateImageId()` 改成返回有符号 32 位内的 ID。

**prux 现状**：`src/utils/terminal_image.rs:176` 只选协议；ID 由 `ratatui-image` 生成
（`picker.rs:261` 的 `rand::random::<u32>()`），上界是有符号范围的两倍。

**建议**：自己生成 ID 后传给 picker（或包一层 `& 0x7fff_ffff`）。

#### 1.28 ✅ 已修：全屏重绘后图片重新传输
**本次已修**：`render_tick` 的 `full_redraw` 分支在 `terminal.clear()` 后调 `render::image::reset_cache()`
（`src/modes/tui.rs`），缓存与一次性传输闩一起丢掉，下一帧重新编码并传输。

**pi 1.6.0 Fixed**（#12010）：清屏让 Kitty 释放了缓存数据，随后的重绘尝试复用已失效的缓存。

**prux 现状**：`src/modes/tui.rs:1027-1034` 的全屏重绘只 `terminal.clear()`，不调
`image::reset_cache()`；而 kitty 传输是一次性闩（`kitty.rs:44` 的 `transmitted.swap(true)`），
清屏后不会重传。

**建议**：`clear()` 之后把传输闩与缓存一起复位。

#### 1.29 🔧 超链接没有长度上限，数 MB 的 URL 会吃爆堆

**pi 1.6.1 Fixed**（#12416）：`hyperlink()` 不再给超过 8192 字符的 URL 加链接。

**prux 现状**：`src/modes/tui/render/hyperlink.rs:34` 无上限，整条 URL 都塞进 cell symbol。

**建议**：超过 8192 字符直接按纯文本输出。

**本次已修**：`MAX_HYPERLINK_URL_CHARS = 8192`，`linkable()` 超限即不加链接，按纯文本渲染。

#### 1.30 🔧 prompt 历史重复入栈

**pi 1.6.1 / 1.6.0 Fixed**（#12279）：`Editor.addToHistory()` 对已在历史里的 prompt 会再存一遍，
现在挪到最新位置。

**prux 现状**：`src/modes/tui/editor.rs:854` 无条件 `history.push`，去重只在落盘加载时做
（`src/core/prompt_history.rs:284-301`）。

**建议**：push 前先按文本查一次并移除旧项。

**本次已修**：`Editor::submit` 先 `rposition` 找到同文本的旧条目并 `remove`，再 `push` 到最新位置。

#### 1.31 🔧 Wayland 下 `wl-copy` 猜错 MIME，剪贴板内容被丢弃

**pi 1.6.1 Fixed**（#12446）：以 `def` 开头的文本会被猜成 `application/x-ruby` 一类非文本类型，
Klipper 等剪贴板管理器直接丢弃；现在固定 `text/plain`。

**prux 现状**：`src/utils/clipboard.rs:298` 调 `wl-copy <text>`，没带 `--type text/plain`。

**建议**：加 `--type text/plain`。

**本次已修**：`wl-copy` 固定带 `--type text/plain`，不再按内容嗅探 MIME。

#### 1.32 🔧 Mermaid 超宽时静默回退源码

**pi 1.6.1 Fixed**（#12324）：图比终端宽时无解释地回退成源码，现在提示需要多少列。

**prux 现状**：`src/core/mermaid.rs:59-73` 把 `TooWide{requested,actual}` 直接吞成 `None`，
`src/modes/tui/render/markdown.rs:782` 静默渲染源码。

**建议**：把 `TooWide` 的列数带到渲染层，附一行说明（与 pi 文案同义即可）。

**本次已修**：`render_mermaid` 的 `TooWide` 不再吞成 `None`，改回
`(None, Some("Mermaid diagram needs N columns, but only M are available; showing the source."))`，
渲染层把这行提示挂在代码块里。

#### 1.33 ⚠️ 设置列表提示写死键名（与 1.6 同源）

**pi 1.7.0 Fixed**：`SettingsList` 的提示写死 Enter/Esc，应写 `tui.select.confirm` / `tui.select.cancel`；
搜索框里用 Left/Right/Home/End 移动光标时曾把选中项拉回第一条。

**prux 现状**：`src/modes/tui/render/settings_selector.rs:135,207` 写死；搜索框光标移动那半已满足
（`handlers/settings.rs:673-681` 只产生 `Moved`，不 `recompute`）。

**本次已修**：与 1.6 同一次改动，`render::key_hint()` 读 `tui.select.confirm` / `tui.select.cancel`。

#### 1.34 ✅ 已满足/结构不适用

- 图像盖住 overlay：`render.rs:173-175` 每帧清空 `image_rects`，全屏覆盖层提前返回（`:228-231`），
  关层后重画；旁边面板不受影响。
- 全屏滚动 CPU 打满：滚轮只置 dirty（`handlers/mouse.rs:120`），渲染走消息级缓存（`render/history.rs:167-190`）。
- 容器逐帧复制全部行：只克隆可见窗口（`render.rs:807-815`）；无 ASCII 列切片快径（可选优化）。
- Markdown `+$50` 之后整段变原文：已有回归测试（`render/markdown.rs:1975`）。
- 路径菜单/斜杠命令参数菜单 Enter 提交 prompt：prux 只在命令名/子命令菜单提交
  （`handlers.rs:369-372`、`:694-698`）。
- 语法高亮继承终端前景色：`render/syntax_hl.rs:56-61` 每个 span 都显式带 RGB 前景。
- crash log 写入失败顶掉渲染错误/留在 raw：panic 钩子先 `restore_terminal_modes()`（`tui.rs:1503-1516`），
  记录失败静默（`crash_log.rs:158`）。
- 常规模式（内联）清滚动历史、多行内联图叠字、`StdinBuffer` 二次复杂度、Tabby 右键双粘贴、
  扩展组件 `render()` 返回只读数组：prux 全屏备用屏 + crossterm + Rust 借用检查，结构性不适用。

### E. MCP / codemode / 扩展

#### 1.35 ⚠️ `/reload` 后由 `tool_search` 加载的工具只靠进程内状态

**pi 1.6.0 Fixed**（#11996）：某个扩展在 `session_start` 只停用自己的工具（`toolActivation: "auto"`
的 pi-web-access / pi-subagents）时，`tool_search` 加载出来的 MCP 工具会在 resume 与 `/reload` 时被丢掉。

**prux 现状：** resume 侧有 `restore_deferred_activations`（`src/core/extensions.rs:1218,1252` 经
`src/modes/tui/worker.rs:1215`）；`/reload`（`worker.rs:1137`）只 `rebuild_tools`，不清也不重建激活集
——靠进程内集合侥幸存活，但没有落盘，重启即丢。

**建议**：把延迟激活集写进会话（或 `agent_dir` 的会话旁挂数据），`/reload` 后按同一入口恢复。

**本次已修**：`/reload` 走 `restore_deferred_activations(&messages)` + `rebuild_tools()`，
与 resume 同一入口（`worker.rs::dispatch_reload`）；激活依据是已落盘的工具调用历史，不再依赖
进程内集合。没有另加旁挂文件。

#### 1.36 ✅ 已修：MCP 摘要回退 `initialize.instructions`
**本次已修**：`Runtime.instructions` 在握手成功时存下 `peer_info().instructions`，
`McpManager::server_instructions` 用 `try_lock` 读它；`servers_section()` 在配置没写 `description`
时回退该文本（`src/extensions/mcp/manager.rs`、`src/extensions/mcp.rs`）。

**pi 1.6.0 Added**：系统提示词里服务器的单行摘要 = 配置 `description` 首行，否则
`initialize` 返回的 instructions 首行。

**prux 现状**：`src/extensions/mcp.rs:534-538` 只取配置 `description` 首行，全仓无 `instructions` 字段。

**建议**：连接后把 `instructions` 存进服务器状态，摘要按两级回退。

#### 1.37 ✅ 已满足

- MCP 服务器把请求 id 回成字符串：`rmcp` 的 `matches_response_id` 已做数字↔字符串匹配（#12205）。
- Streamable HTTP SSE 分很多 chunk 到达的二次复杂度：`sse-stream` 用 `unfinished_line` 线性累加，
  未复现（#12224）。
- 扩展 `ctx.ui.select/confirm/input` 的 `blockedKind`：见 2.6（本次已做）。
- 扩展组件 `render()` 破坏性变更、扩展 npm 依赖解析、`pi.events` handler 的 `console.error` 通道：
  结构性不适用（Rust 扩展无 JS 运行时、无 npm 包、无 `console`）。

---

## 二、本区间新增能力（候选移植）

#### 2.1 🆕 OSC 7577 程序恢复（Program Resume Protocol）

pi 1.7.0 新增：终端设置 `OSC7577_TOKEN` 时，交互模式上报 `pi --session <id>`，终端重启后可原样恢复
会话；同时从自己启动的每个子进程环境里删掉该 token。退出时打印的 resume 命令也补全了启动时的
限制与资源参数（`--tools`、`--no-extensions`、`-e`、`--skill`、`--system-prompt` 等）。

**prux 现状**：只有 OSC 7501（`src/modes/tui/program_status.rs`），无 7577，也没有退出打印 resume 命令。

**建议**：与 `program_status.rs` 同层实现（查询/上报/清除 + 子进程环境清洗），退出提示顺带补上。
收益是「终端重启后能接回会话」，成本低但需要终端配合实测。

**本次已修**：新增 `src/modes/tui/program_resume.rs`——`take_token()` 在 `bootstrap` 最早期取走
`OSC7577_TOKEN` 并从进程环境删除（子进程不再继承）；`ProgramResumeReporter` 按协议拼
`ESC]7577;pid=…:time=…:argv=<base64,…>[:cwd=…]:mac=<sha256(body:token)>ESC\`，命令不可上报
（相对路径 / 控制字符 / 超 2048 字节）时改发 `clear=1`；主循环每帧 `report_program_resume` 上报
当前会话的恢复命令（去重），用户主动退出时清掉终端持有的命令（信号退出保留），退出后打印
`To resume this session:` + shell 转义后的命令。启动限制参数由 `Args::resume_restrictions()` 采集，
cwd 与进程当前目录不一致时整条不上报。

#### 2.2 🆕 `--agent-dir <dir>`

pi 1.7.0 新增命令行形式（环境变量 `PI_CODING_AGENT_DIR` 的对等物），并让 resume 命令带上它。

**prux 现状**：`PRUX_AGENT_DIR` 环境变量已生效（`src/core/settings_manager.rs:343`），
`src/cli/args.rs:110-127` 无对应参数。**建议**：加一个 clap 参数并写进同一处 agent_dir 解析；
需与 2.1 的 resume 命令一起做才有意义。

**本次已修**：`Args` 新增 `--agent-dir <DIR>`；`Args::apply_agent_dir_arg()` 在 `bootstrap` 最开头
（早于扩展注册、`bin` 入 PATH、崩溃钩子）从原始 argv 扫描该参数，解析成绝对路径后写进
`PRUX_AGENT_DIR`，`--` 之后的参数不参与；2.1 的 resume 命令在 agent 目录非默认时自动带上它
（`settings_manager::uses_default_agent_dir()`）。

#### 2.3 🆕 codemode 图片生成的 `{ aspectRatio, size }` 与图片计费字段

pi 1.7.0：`models.generateImages()` 新增可选第三参数，OpenRouter 透传到 `image_config`；
`Usage.imageOutput` / `cost.imageOutput` 见 1.13。

**prux 现状**：`src/extensions/codemode.rs:737` 只认 `input`，`src/core/provider/images.rs:134-160`
的 `build_body` 无 `image_config`。

**本次已修**：`models.generateImages()` 接受可选第三参数 `{ aspectRatio?, size? }`
（`images_options_arg`：未知键直接报错、两个字段都必须是非空字符串、全空等同不传）；
`ImageOptions` 贯通到 `provider::generate_images` 与 `ImageApiImpl::generate`，
`build_body` 在非空时写入 `image_config: { aspect_ratio, image_size }`（字段名按 provider 约定）。

#### 2.4 🆕 分类器 `responseId` 与上报金额

见 1.15（既是缺口也是新字段）。分类器目录侧另有 GitHub Copilot 的 `gpt-6-luna-decisions` 与
Radius 决策模型——前者需 `sync-models` 带进目录，后者 prux 无 Radius provider。

#### 2.5 🆕 bash 结构化输出 `full_output_error`

见 1.4。新增字段 `full_output_error`（结构化输出）/ `fullOutputError`（details）/
`BashResult` / `BashExecutionMessage`；未知原因的截断在没有存档时也要在上下文里说明。

#### 2.6 🆕 扩展对话框的 `blockedKind`

pi 1.6.1 新增：`ctx.ui.select()/confirm()/input()` 接受 `blockedKind`，可把对话框上报成
permission / question / login。

**prux 现状**：`BlockedKind` 存在（`src/modes/tui/program_status.rs:57`），但
`ExtensionUiRequest::Select`（`src/core/extensions/ui.rs:117-124`）没有 kind 字段，类型只能由宿主按
`PanelKind` 推导（`app.rs:876-894`）。

**本次已修**：core 侧新增 `DialogBlockedKind`（permission / question / login，默认 question），
`Select` 多一个 `blocked_kind: Option<DialogBlockedKind>` 字段；`ask_prompt_with_kind()` 可直接声明，
`ask_prompt()` 保持原义（等价于不声明）。TUI 把它落到 `PanelLayer::blocked_kind` 上，
`program_status_blocked()` 对 `PanelKind::Custom` 优先用它、未声明时仍推导成 question；
`permissions` 与 `hooks` 的门控对话框已声明为 `Permission`。

#### 2.7 🆕 逐条转录提示的设置项

见 1.23（`notices.*` 四项）。附带一条新提示：OpenAI 丢弃 reasoning item 时（如压缩后
`prefix_mismatch`）要在转录里说明，且只在「比上一次丢得更多」时提示。

**本次已修**：provider 侧统计本次请求丢掉的 reasoning / thinking 块数（跨模型回放签名失效、
同模型无有效签名都算），挂到结果消息的 `diagnostics.droppedReasoning` 上（Responses 与 Anthropic
各一份）；TUI 在 `message_end` 时按 `notices.reasoningDrops` 提示
`Provider dropped N reasoning items from the request (details in session)`，
且只在与上一条 assistant 的计数相比更大时提示——回放同一条历史不会重复刷同一句。

#### 2.8 🆕 Radius 的图片/决策模型

pi 1.7.0 新增 `pi-image` API、Radius 图片模型（`/v1/config` 的 `images[]` 落目录并可离线恢复），
1.6.1 新增 `pi-decision` API。prux 无 radius provider（`src/core/model_resolver.rs:31-68`），
要支持得先加 provider 与目录条目——**按现状不建议排期**，仅在需要时作为「新增 provider」整体做。

#### 2.9 🆕 MCP 结果封装的两个函数

pi 1.6.1 把 `createMcpResultSchema(outputSchema)` 与 `toMcpModelContent(server, result, options)`
从 coding-agent 挪进 mcp 包（给宿主程序用的公开 API）。prux 的对应逻辑在扩展内部已成一体，
**无移植价值**，仅记录来源。

---

## 三、移除 / 废弃

| pi 条目 | prux 判定 |
|---|---|
| 移除安装遥测（`/api/report-install`、`enableInstallTelemetry`、`PI_TELEMETRY`） | ❌ prux 从来没有安装遥测，无需动作 |
| 移除 `mapStopReasonString` 导出 / npm 包结构变动 | ❌ Rust 侧无对应导出 |
| 删除依赖升级（`undici` 安全公告、`@google/genai` 3.6.1、`openai` 7.59.0） | ❌ 依赖面不同（prux 用自己的 provider 实现）；Google 侧只需 1.12 的 `XHIGH` 口径 |
| `deepseek-v3.2` / `deepseek-v4-flash` 从 Qwen Token Plan Team 退役 | ⚠️ prux 目录里仍在，归第四节数据面 |
| 下线模型（`gpt-5-chat-latest`、Groq 三个 ID、未文档化的 `mistral-medium-3.5`） | ✅ prux 目录里已无这四条（见第四节 4） |

---

## 四、数据面（`assets/models/**` 由 `make sync-models` 生成，不要手改）

1. **GPT-6.2 ✅已改**（`default_model_id` 的 `openai` / `azure` → `gpt-6.2-sol`）：目录里目前只有 `gpt-6-astra` / `gpt-6-sol` / `gpt-6.1-sol`
   （`src/core/model_resolver.rs:1364-1367` 一带），而上游 `openai` / `azure` / `openai-codex` 的默认
   已改 `gpt-6.2-sol`。prux 删了 `openai-codex`（`model_resolver.rs:2240`），只需补 openai/azure
   两个 provider 的默认值。两者都拒绝 `off`/`minimal`，`off` 档不可用。
2. **ant-ling ✅已改**（默认改 `Ling-3.1-flash`，`thinkingFormat` 按 `deepseek` 别名接受）：默认模型仍是退役的 `Ring-2.6-1T`（`model_resolver.rs:1353`），上游改
   `Ling-3.1-flash` 并从 models.dev 的 `bailing` 目录加载；`thinkingFormat: "ant-ling"` 应作为
   `"deepseek"` 的别名接受（prux 现为独立分支，`:618`）。
3. **Qwen Token Plan ✅已改**（`login_registry` 四个套餐换成新网关，`api_key_env_var` 拆成四个变量，
旧的两个共享变量不再读取）：网关仍是 `maas.aliyuncs.com`（`src/core/auth.rs:361-362`、
   `login_registry.rs:188`），上游换成 `token-plan.maas.{qwencloudapi,qianwenaiapi}.com`；
   Individual 没有 `qwen4-max`/`deepseek-v4.1-flash`；缺四个分套餐 key 变量
   （`QWEN_TOKEN_PLAN_TEAM_API_KEY`、`QWEN_TOKEN_PLAN_TEAM_CN_API_KEY`、
   `QWEN_TOKEN_PLAN_INDIVIDUAL_API_KEY`、`QWEN_TOKEN_PLAN_INDIVIDUAL_CN_API_KEY`；上游说旧的共享变量继续
   有效，prux 不保留该回退，只用四个新变量）。
4. **下线模型清理 ✅已核对**：`gpt-5-chat-latest`、Groq 的 `llama-3.1-8b-instant` /
   `llama-3.3-70b-versatile` 已不在目录里；Groq 当前只剩 `gpt-oss-*` 三条与 `qwen/qwen3.8-27b`，
   与 pi 1.7.0 的 `groq.json` 逐条一致（`make sync-models-check` 报 0 差异）。
   目录里余下的 `qwen/qwen3.6-27b` 属于 openrouter 与 vercel-ai-gateway，不是 Groq 条目，保留。
5. **`compat` 声明**：`supportsDeveloperRole` ✅已在代码侧按 baseUrl 派生（见 1.11），目录不必补声明；
   `requiresNonNullAssistantContent` 已能读但目录里 0 条声明——prux 无 cloudflare provider，**判定不适用**；
   Google 的 `supportsStrictMode` ✅已接线：目录声明时照用，未声明时按模型版本默认
   （`gemini-3+` 默认支持），支持时在请求里下发
   `toolConfig.functionCallingConfig.mode = "VALIDATED"`（`src/core/provider/google.rs` 的
   `uses_validated_tools`，带单测）。
6. **不适用**：`cloudflare-*` 默认模型、llama.cpp 端口、`mistral-*` 默认模型、Bedrock
   `compat.supportsReasoningReplay`、Anthropic message threads 的默认放宽、`/llama` 命令——
   prux 无这些 provider/扩展。

---

## 五、结构性不适用（一句话结论）

| 上游能力 | 理由 |
|---|---|
| Amazon Bedrock（含 Kimi K3/K3.1/GLM 5.3 的 thinking、`supportsReasoningReplay`、SSO 走代理） | provider 未支持 |
| `openai-codex`（thinking 起步档、`configuration_update`、WebSocket 60 分钟、`maxTokens`、系统提示词缓存） | provider 已被删除（`model_resolver.rs:2224-2241`） |
| Radius / Radar、`pi-image`、`pi-decision` API | provider 未支持（新增部分见 2.8） |
| llama.cpp 扩展（默认端口 9931、决策模型吃图） | prux 无该扩展 |
| 安装遥测、首次运行设置（logo / analytics / system theme）、`pi update` | prux 无对应流程 |
| 扩展 npm 包依赖解析、`git`/`npm` 安装输出遮挡 TUI | 无 npm 包体系 |
| 组件 `render()` 返回只读数组、`Container` 缓存复用 | Rust 侧无共享渲染数组 |
| `StdinBuffer`/`pi.exec` 等 TS 运行时内部接口 | Rust 侧无等价层（codemode 的 `tools.bash` 被信号结束时 `exitCode` 为空，属可选项） |

---

## 六、`[Unreleased]`（尚未进 1.7.0 包，供后续对照）

- **WSL 检测**：上游改成所有 WSL 判断共用一个检测、缺失环境变量时回退读 `/proc/version`，用于
  Windows 键位默认值（`alt+v` 贴图、`ctrl+q` follow-up）与 `/mnt/<drive>` 下的分支轮询。
  prux 若已有 WSL 特判，升级时应改成同一口径；若没有，忽略。
- **HTML 导出吃掉 `$` / 改坏内嵌 highlight.js**：`$$`/`$&` 被当替换模式。prux 用 Rust
  `String::replace`（`src/core/export_html/export.rs:61-72`），已无双替换问题；但自定义工具输出里的
  OSC 8 超链接转义码仍会原样进 HTML（见 1.26 最后一条，同一条修复的 1.6.0 部分）。

---

## 附：核对方式与已知风险

- 逐条对照的引用行号来自本次只读核查，代码变动后会漂移；实施时以函数名为准。
- 第 1.3（大行 + 空行）的 `[Showing lines 3-2 of 2]` 是按 `truncate_tail` 逻辑推演，未跑集成测试实测。
- 第 4 节数据面结论基于当前 `assets/models/**`；跑一次 `make sync-models` 后需重新核对
  「目录里还有什么」这类条目。
- 第 1.8 的「裸 `"connection"` 命中」意味着 prux 现在可能把参数校验类错误误判成可重试，
  补串之前不要只加不减。
