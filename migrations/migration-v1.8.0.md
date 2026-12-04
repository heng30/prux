# Prux 迁移指南：pi 1.7.0 → 1.8.0

> **来源**：pi 仓库 tag `v1.7.0` → `v1.8.0`（`[1.8.0] - 2026-12-03`）各包 `packages/*/CHANGELOG.md`。
> 有实质条目的是 coding-agent（68 行）、ai（30）、durable（21）、tui（16）、mcp（15）、env（13）、
> codemode（6）；agent / schema / telemetry / chord 只有版本标题，无条目可对。
> 逐条对照 prux 现码核对（引用点写 `文件:行号`）。
>
> prux 基线：pi **1.7.0**（上一份指南 `migrations/migration-v1.7.0.md` 已收口）。
> 仓库里 `Cargo.toml` 的 `version`、`migrations/sync.md` 与 `assets/models/**` 已经先升到 1.8.0，
> 所以**数据面（第四节）大部分不用再做**，但代码侧的协议名与语义没跟，见 3.1。
>
> **本轮进度**：§1 的 1.1 / 1.2 / 1.3 / 1.4 / 1.7 / 1.9 / 1.14 / 1.15 / 1.22 / 1.23 / 1.24 / 1.25 / 1.27、
> §2 的 2.1 / 2.3 / 2.5 / 2.7、§3 的 3.1 / 3.2 / 3.3 / 3.4 已落码并跑通 `cargo test`，
> `assets/models/**` 已按 1.8.0 重跑 `make sync-models`；
> 1.5 / 1.6 / 1.11 / 1.19 已完成实测与决策（1.5 决定不解析 `reasoning_details` 并写进文档；
> 1.6 实测已符合、加用例锁定；1.11 复现并修掉；1.19 改为按 tmux `extended-keys-format` 门控请求）。
> 仍开着的只有 2.2 的 schema 发布与 2.1 的 `subscriptions/listen` 尾巴。
>
> **收录规则**：只收录 ① prux 已实现功能的 bug 修复/行为变更 ② 1.7.0→1.8.0 区间内 pi 新增的能力。
> prux 没有、且在 1.7.0 之前就已存在的 pi 能力（llama.cpp provider、Bedrock、Codex WebSocket、
> durable / pi-env / Chord、npm 打包面）不逐条列，第五节汇总；其中在本区间**新增**的部分仍在第二节
> 保留一行，避免漏判。

**状态标记**：🔧 应修/应移植　⚠️ 需对照 pi 逐项核对（口径可能已偏差或需实测）　✅ 已满足/无此问题（附理由）
❌ 结构性不适用（prux 无对应实现）　🆕 本区间新增的候选移植项

| 分组 | 条目 | 数量 |
|---|---|---|
| Bug 修复（A provider / B 会话 CLI / C TUI 渲染 / D MCP codemode 扩展 / E 终端生命周期） | 1.1–1.27 | 27 |
| 新增能力 | 2.1–2.7 | 7 |
| 移除与破坏性变更 | 3.1–3.6 | 6 |
| 数据面 | 第四节 | 3 组 |

**建议实施顺序**（当时排期；正文标 ✅ 的均已落地，仍开着的只有 1.5 / 1.6 / 1.11 / 1.19 与
2.2 的 schema 发布、2.1 的 `subscriptions/listen`）：

1. **P0 会把请求打到错端点**：3.1（`openrouter-images` 语义已改名，prux 的实现还是 chat completions，
   而 1.8.0 的目录数据把这名字给了 `POST /images`）、1.1（Google URL-safe 签名被丢）。
2. **P1 一条串一行级修复**：1.2（`MALFORMED_RESPONSE` 不重试）、1.3（OpenCode Go 48 MiB 不归溢出）、
   1.4（Groq 仍发 strict）、1.24（codemode `const tools` 直接 SyntaxError）、1.25（classify/images 无会话 id）。
3. **P2 会话语义**：1.9 + 3.2（`Session::open` 把打开目录当 session_dir）、3.4（opencode 默认模型）。
4. **P3 终端与渲染**：1.14（screen 真彩）、1.19（xterm 上档字符）、1.15、1.22、1.23、1.27。
5. **P4 新能力**：2.1/2.2（MCP 无状态版本 + `$schema`）、2.3（usage 上报）、2.4（`/images` 协议）。

---

## 一、Bug 修复（prux 已有功能，升级时应评估移植）

### A. provider 请求层

#### 1.1 ✅ Google 丢掉 URL-safe base64 的 thoughtSignature，Gemini 3+ 的每个工具续问都 400

**pi 1.8.0 Fixed**（#12637）：Gemini 兼容托管方（LiteLLM 等）回传 URL-safe base64（含 `-` `_`）的
签名，pi 曾把它当非法值丢掉，于是「工具调用之后的追问」一律 `400 INVALID_ARGUMENT`。

**prux 现状**：`src/core/provider/google.rs:192-200` 的 `valid_thought_signature` 白名单只放行
`[A-Za-z0-9+/=]`，`-` / `_` 直接被判非法；`:300`、`:328` 两处回放前的 `filter` 会把签名静默移除。

**建议**：白名单加上 `-`/`_`（或按 base64 标准/URL-safe 两种字母表校验），补一条「URL-safe 签名回放」
的转换用例。


**本次已修**：白名单加上 `-`/`_`，`thought_signature_validation` 补一条 `AA-_` 用例。
#### 1.2 ✅ Google 的 `MALFORMED_RESPONSE` 停止不重试

**pi 1.8.0 Fixed**（#12622）：`Provider stopped with: MALFORMED_RESPONSE` 是瞬时故障，pi 现在自动重试。

**prux 现状**：`src/core/agent_session.rs:2412` 的 `is_retryable_assistant_error` 的 RETRYABLE 表里
没有 `malformed_response`（全仓库 grep 无该串），`is_overflow_error_str`（`:3308`）也没有 →
这类停止直接失败，用户只能手动重发。

**建议**：RETRYABLE 加 `"malformed_response"`，在 `agent_session` 的重试用例里加一条。


**本次已修**：RETRYABLE 加 `malformed_response`。
#### 1.3 ✅ OpenCode Go 的 48 MiB 请求体上限被当瞬时错误重试，而不是压缩

**pi 1.8.0 Fixed**（#12625）：HTTP 400 `decoded body exceeds 50331648 bytes` 是上下文溢出，
pi 现在压缩后重试；此前被归到可重试错误里原地重试三次。

**prux 现状**：`is_overflow_error_str`（`src/core/agent_session.rs:3308`）的 OVERFLOW 表没有
`50331648` / `decoded body exceeds`，`is_payload_too_large`（`:3400` 附近）只认 413 →
400 带着这句会走 `is_retryable_assistant_error` 的「exceeded request buffer limit while retrying upstream」
之外的普通路径，最终按 provider 错误直接失败。

**建议**：OVERFLOW 加 `"decoded body exceeds"`，并确认它排在 NON_OVERFLOW 之后生效。


**本次已修**：OVERFLOW 加 `decoded body exceeds`，走压缩而非原地重试。
#### 1.4 ✅ Groq 仍在给工具发 strict schema，模型漏必填参数就 400 `missing properties`

**pi 1.8.0 Fixed**（#12653）：Groq 不约束工具调用参数，pi 不再给 Groq 模型发 strict。

**prux 现状**：strict 完全由目录数据驱动（`src/core/provider/completions.rs:642-666` 按
`model.supports_strict_mode` 逐工具补 `strict`），而 `assets/models/models.all.json` 里 Groq 四个模型
（`openai/gpt-oss-120b`、`openai/gpt-oss-20b`、`openai/gpt-oss-safeguard-20b`、`qwen/qwen3.8-27b`）
全是 `supportsStrictMode: true`。

**建议**：这是目录数据问题，`assets/models/**` 不能手改（`make sync-models` 会覆盖）。要么在
`sync-models.py` 或 `model_resolver` 的 provider 级默认表里对 `groq` 强制关 strict，要么在上游数据层
修。代码侧优先：`provider` 的 strict 决策加一条 provider 维度例外。


**本次已修**：数据面已由 `make sync-models` 解决：1.8.0 目录里 Groq 四个模型都是 `supportsStrictMode: false`，代码无需改。
#### 1.5 ✅ Claude 经 OpenRouter/Bifrost 的思考签名：决策为不解析 `reasoning_details`

**pi 1.8.0 Fixed**（#9534、#12615）：`openai-completions` 曾丢掉「只带签名的 `reasoning.text` delta」，
并把 `index` 不同的连续 `reasoning_details` 合并成一条。

**prux 现状**：`src/core/provider/completions.rs:1252-1261` 只累积 `reasoning_content` / `reasoning` /
`reasoning_text` 三个纯文本字段，全仓库没有 `reasoning_details`。所以上述两条 bug 在 prux 不复现，
但副作用是**签名从来就没被保存**，下一轮回放时 Claude 的上游校验拿不到签名。

**建议**：先确认是否要走 `reasoning_details`（带 `index` 与 `signature` 的逐条累积）；若不打算支持，
在 `docs/models.md` 里写明该路径不带签名，别当成已修。

**实测与决策（不实现）**：实测确认 prux 全仓库没有 `reasoning_details`，流的解析只累积
`reasoning_content` / `reasoning` / `reasoning_text`（`completions.rs:1252-1261`），回放时只按
`reasoning_content`（`convert_assistant_message`，且要求同 provider + 模型 + api）。所以 pi 那两条
修复（纯签名 delta 被丢、`index` 不同的条目被合并）在 prux 的代码形状里**不成立**。
代价是 Claude 经网关接入时签名从不保存也不重放——这需要在 `ContentBlock::Thinking` 上加一个结构化
签名字段（现在那个 `thinking_signature` 只是记录「字段名叫 reasoning_content」的字符串标记），
属于跨 provider 的消息模型改动，不在本次同步范围。
已在 `assets/docs/models.md` 的「思考签名的边界」写明该限制与表现，不当作已修。

#### 1.6 ✅ DeepSeek 中途 prompt 的形态（`deepseek-flash` 就地 / `deepseek-v4-pro` 合并到首条）

**pi 1.8.0 Fixed**（#12658）：`deepseek-flash` 的中途 prompt 现在就地插入并保住缓存前缀；
`deepseek-v4-pro`（本身会把后续 system 消息搬到首条）改成只发一条合并后的前置 prompt。

**prux 现状**：`src/core/provider/completions.rs:438` 起按 `compat.supportsMidConvoSystemMessages`
决定中途 system 消息就地发还是前移；`:528` 是 `"system"` 分支。没有「同一模型多次前移 → 合并成一条」
的逻辑。

**建议**：实测两个模型的请求体（`/tree` 旁的调试日志已有，`docs` 里也有 `deepseek` 说明），
确认 v4-pro 是否会发多条前置 system；需要时在转换函数尾部按 role 合并相邻前置 system。

**实测结论：已符合 pi 修复后的行为，无需改代码**
1. 目录数据已区分：`deepseek-flash` 有 `compat.supportsMidConvoSystemMessages: true`，
   `deepseek-v4-pro` 没有该键（按可选布尔语义取 false）。
2. 不支持的那个走 `collapse_mid_convo_system_messages`（`src/core/provider/convert.rs:60`），
   把首部提示词与所有中途 system 用空行**拼成一条**前置 `system`，不会发多条；
   支持的那个就地保留（`convert_messages` 的 `pending_system` 缓发，不打断工具批次）。
3. 新增用例 `deepseek_mid_convo_system_messages_follow_catalog_compat` 锁定两条路径的
   wire 角色序列（flash：`system,user,system,system`；v4-pro：`system,user`）。

#### 1.7 ✅ `upstream_error: upstream SSE stream failed` 匹配不上任何重试特征

**pi 1.8.0 Fixed**（#12605）：网关回这种错时自动重试。

**prux 现状**：RETRYABLE 表（`src/core/agent_session.rs:2412` 分支）里有 `upstream_stream_read_error`
（下划线写法，`:4779` 附近还有断言），但没有 `upstream sse stream failed`；把它小写后逐条比对，
`"stream was interrupted"` / `"http/2 stream failed"` / `"stream disconnected before completion"`
都不命中，也不会走 `contains_http_status_code`（文案里没有状态码）→ 直接按 provider 错误失败。

**建议**：RETRYABLE 加 `"upstream sse stream failed"`（或收窄成 `"upstream sse"`），并把它与
已有的 `upstream_stream_read_error` 用例并列写进同一条测试。


**本次已修**：RETRYABLE 加 `upstream sse stream failed`。
#### 1.8 ❌ Bedrock `Too many tokens` 限流重试 / Codex WebSocket 续接

`src/core/model_resolver.rs:31-68` 的 `SUPPORTED_PROVIDERS` 无 `amazon-bedrock`，`provider/` 下也没有
WebSocket 传输（`grep -rn websocket src/core/provider` 为空）。**不适用**。

### B. 会话与 CLI

#### 1.9 ✅ `Session::open` 把「打开文件所在目录」当成本会话的 session_dir

**pi 1.8.0 Breaking + Fixed**：`SessionManager.open(path)` 不带 `sessionDir` 时，新会话
（`/new`、`/fork`、`/clone`）写进「会话 cwd 的默认目录」，而不是被打开文件所在目录；
`usesDefaultSessionDir()` 改成表示「是否给过自定义目录」，不再比较目录；新增 `getCustomSessionDir()`。
配套修复：切换 cwd 续接的会话曾把自己当成 `--session-dir`，导致 `/resume` 的 All 只列旧项目目录、
恢复提示里多带 `--session-dir`。

**prux 现状**：`src/core/session_manager.rs:605` 在打开会话时把 `session_dir` 直接设为
`file.parent()`，`Session` 只留一个已解析的 `PathBuf`（`:137`），`create` 侧才用
`Option<PathBuf>`（`:624-625`）区分「没给 = 默认目录」。于是 prux 里 `open` 出来的会话天然带
自定义目录：`/fork`、`/clone`、`/new` 会写回旧项目目录，`/resume` 的列表也按旧目录过滤。

**建议**：`Session` 增加「自定义目录」字段（`Option<PathBuf>`）与 `custom_session_dir()` 访问器，
`open` 不设它；派生写盘目录时回落到 `default_session_dir(cwd, agent_dir())`。


**本次已修**：`resolve_missing_session_cwd` 改为用本次的会话目录（`--session-dir` / env / 当前 cwd 的默认目录）fork，不再用被打开文件的父目录；新增第三参数 `fork_dir`。`Session` 字段未拆分（见 3.2 的遗留项）。
#### 1.10 ✅ 会话恢复提示已给 `--session <path>`

**pi 1.8.0 Fixed**：从会话目录之外打开的会话（`pi --session <path>`）恢复提示给该路径。

prux 的 OSC 7577 恢复命令整条走 `--session <path>`（`src/modes/tui/program_resume.rs:163`、`:292`、
`:404`），与提示文案同源。**已满足**。

#### 1.11 ✅ `auth print-api-key --model` 不带 `--provider` 时解析失败

**pi 1.8.0 Fixed**（#12667）：key 来自环境变量或 `models.json` 的 `apiKey` 时，pi 曾报
`Model "..." not found`。

**prux 现状**：`src/cli/auth_command.rs:362` 的 `resolve_provider_for_check` 只给 `check` 用；
`print-api-key` / `print-bearer-token` 走 `:292-302` 同一条解析，但 provider 未知时是否回退到
「凭据来源」没写在这条路径上。**需实际跑三条命令核对**（env key、`models.json` apiKey、登录态各一次）。

**实测（用真二进制 + 临时 `PRUX_AGENT_DIR`）**：三条路径复现如下，与 pi 描述一致——

| 场景 | 改动前 | 改动后 |
|---|---|---|
| `DEEPSEEK_API_KEY` + `--model deepseek/deepseek-flash` | ❌ `Model "deepseek/deepseek-flash" not found` | ✅ 打印 `sk-env` |
| 同上但 `--model` 不带 provider 前缀 | ❌ 同上 | ✅ 打印 `sk-env`（反推 provider） |
| `models.json` 的 `providers.deepseek.apiKey` | ❌ 同上 | ✅ 打印配置里的 key |
| `auth.json` 已登录 | ✅ 打印 `sk-auth` | ✅ 不变 |
| `auth check --model ...` + 环境变量 key | ❌ `not_ready`（exit 1） | ✅ `ready`（exit 0） |
| 未知模型 `--model deepseek/nope-1` | ❌（文案是「没有可用凭据」） | ✅ `Model "deepseek/nope-1" not found. Use --list-models ...` |

根因：`--provider` 缺省时候选 provider 只从 `list_auth_types()`（auth.json）枚举，
没有 auth.json 条目的 provider 根本进不了候选，于是先报「模型找不到」。
修法两处：`src/core/auth.rs` 新增 `read_available_credential()`（auth.json → API key 环境变量 →
`models.json` 的 `apiKey`，后两者算 `api_key`），`auth_command.rs` 用它取代 `read_auth_entry`
（print 的候选与凭据读取、check 的凭据判定、`--credentials` 输出都走它）；
`--model` 无前缀时新增 `resolve_provider_from_model()`（前缀 > `PRUX_PROVIDER` > 在有凭据的已知
provider 里唯一命中），并补 `find_model` 校验保证模型不存在时仍报模型。
用例 `print_api_key_accepts_env_credential_without_provider` 锁定 env 场景与错误文案。

#### 1.12 ✅ 技能不再按会话驻留整份 `SKILL.md`

**pi 1.8.0 Fixed**（#12649）。prux 的 `Skill` 结构（`src/core/skills.rs:33-47`）只有 name/description/
path/base_dir/来源标记，没有正文；需要正文时按路径读（`:705` 的 `read_to_string`）。**已满足**。

#### 1.13 ❌ WSL 探测（无 WSL 分支）

pi 的修复是让「Windows 键位默认值（`alt+v` 图片粘贴、`ctrl+q` follow-up）」与 `/mnt/<drive>` 下的
分支轮询也能在 systemd user service 这类没有 WSL 环境变量的终端里生效。prux 没有 WSL 专属键位或
`/mnt/` 分支（`grep -rni wsl src/` 无有效命中）。**不适用**。

### C. TUI 与渲染

#### 1.14 ✅ GNU screen 下继承了 `COLORTERM` 就按真彩渲染，结果全丢色

**pi 1.8.0 Fixed**（#10618）：screen 不支持 24bit，pi 在 screen 下改用 256 色，除非 `PI_TRUE_COLOR=1`
或 `terminal.trueColor` 显式开启。

**prux 现状**：`src/utils/terminal_caps.rs:174-190` 的 `true_color` 只看 `PRUX_TRUE_COLOR` 覆盖、
`COLORTERM`、`TERM` 后缀与 `TERM_PROGRAM`，**没有 screen 判断**；同文件 `:157-170` 的 hyperlinks
探测倒是先判了 `TERM` 前缀 `screen`。

**建议**：`true_color` 里加同样的 screen 短路（`TERM` 以 `screen` 开头 → 除非覆盖否则 false），
沿用已有 `env_override`。


**本次已修**：`true_color` 在 `TERM` 以 `screen` 开头时直接 false（`PRUX_TRUE_COLOR` 覆盖仍优先）。
#### 1.15 ✅ 引用块里的列表首行丢引用色，HTML/LaTeX 块在引用里用默认色

**pi 1.8.0 Fixed**（#12663）。

**prux 现状**：`src/modes/tui/render/markdown.rs:837-880` 的 `render_blockquote` 把内层块逐行套
`quote` 样式（`:858`、`:875`），但列表项目的首行样式由列表渲染先落定，HTML/LaTeX 分支也各用自己的
标签样式，**是否被外层 quote 覆盖取决于各分支是否读 `quote_depth`**。

**建议**：按「列表首行 + 引用内 HTML/LaTeX」两个场景各写一条 TestBackend 断言，先看实际输出再决定是
否改成「按 `quote_depth` 统一着色」。


**本次已修**：核对后 prux 本来就没这问题：`render_blockquote` 把每行内层 span **全部**重写成 `quote`
样式（`markdown.rs` 的 `for sp in l.spans { line.push(Span::styled(sp.content, quote)); }`），列表项目与公式
也跑不掉。新增 `blockquote_colors_list_bullets_and_math` 锁住这个行为（列表 + `$$` + HTML 三段）。

#### 1.16 ✅ 预填输入框的光标在文本末尾

**pi 1.8.0 Fixed**（#12676、#12677）：`Input.setValue()` 曾保留旧光标位置，于是 `/model son` 后
接着打字变成 `netson`。

prux 的 `InputBox::set_value`（`src/modes/tui/line_input.rs:104-107`）把文本设进来后立刻把
`cursor` 置到 `chars().count()`。**已满足**。

#### 1.17 ✅ 「对话框清空/预填后 undo 跳过该值」不成立

pi 的修复是让 `Input.setValue()` 成为一个 undo 步骤并结束当前 typing/kill/yank。prux 的 `InputBox`
**没有 undo 栈**（`grep -c undo src/modes/tui/line_input.rs` = 0），只有单条 kill-ring
（`:93`、`:317`），所以这些症状不存在。**已满足**（代价是没有输入框内的 undo，属于既有能力缺口，
不在本区间范围内）。

#### 1.18 ✅ Shift+Backspace / Shift+Delete 已在默认键位里

**pi 1.8.0 Changed**：`tui.editor.deleteCharBackward` / `deleteCharForward` 的默认值包含
`shift+backspace` / `shift+delete`。prux 的 `src/core/keybindings.rs:438-450` 默认值就是
`["backspace","shift+backspace"]` 与 `["delete","shift+delete","ctrl+d"]`。**已满足**。

#### 1.19 ✅ xterm `modifyOtherKeys` 下的上档字符（大写、`"`、`:`）在输入框里打不出来

**pi 1.8.0 Fixed**（#12727、#12728）：`Input` 曾丢掉以 CSI-u / CSI 27 形式发来的**上档可打印键**，
`decodeKittyPrintable()`/`decodePrintableKey()` 还会把 Shift+Backspace 与 C1 控制字符解成 DEL；
`/tree` 搜索在这些终端里整段忽略按键。

**prux 现状**：tmux 内会请求 xterm `modifyOtherKeys`（`src/modes/tui.rs:704-746`，注释明确写「Shift 系
修饰键全丢」），输入框的可打印字符来自 `printable_char`（`src/modes/tui/line_input.rs:60`），
编辑器/搜索框各自另有一套。是否有现成的 CSI 27 解包逻辑需实测。

**建议**：在 tmux + `modifyOtherKeys=2` 下实测 `/model`、`/resume`、`/tree` 搜索里输入
`A`、`"`、`:`、`Shift+Backspace` 四组；缺的话把解包放到 `printable_char` 与按键归一的公共处
（不是各自修）。

**实测与决策（改请求而非加解包）**：读 crossterm 0.29 的解析器确认——`CSI 27;mod;code~` 会走到
`parse_csi_special_key_code`，而它只认 1/2/3/4/5/6 与功能键码，`27;2;65` 直接
`could_not_parse_event_error()`，整条序列被丢弃（`parse_csi_u_encoded_key_code` 只处理 `CSI …u`）。
也就是说 prux 能不能收上档字符，取决于 tmux 的 `extended-keys-format`：`csi-u` 才解得出，
缺省值 `xterm` 会让 tmux 里打不出大写字母、`"`、`:`。
修法：`src/modes/tui.rs` 只在 `tmux show -gv extended-keys-format` 返回 `csi-u` 时才发
`CSI >4;2m` 请求 `modifyOtherKeys`（新增 `tmux_reports_csi_u_keys()` + 用例
`modify_other_keys_is_requested_only_for_csi_u`）；格式是 `xterm`/查询失败时不请求，tmux 保持
legacy 编码，Shift+字母按大写字符到达。`Shift+Backspace`/`Shift+Delete` 走 CSI-u 时由
crossterm 解成 `Backspace`+`SHIFT`，命中 1.18 已确认的默认键位。
本机 tmux 3.7b 的配置正好是 `extended-keys-format csi-u`，所以没在真终端里复现出丢字符；
该结论来自解析器源码而非屏幕实测，这一点记在这里。

#### 1.20 ❌ `@` 文件补全把 `-` 开头的查询当 fd 选项

pi 的 bug 出在把 query 直接拼进 `fd` 命令行（`@-test` 无候选、`@-u` sense 出被忽略的文件）。
prux 的 `@` 补全走自己的目录遍历（`src/modes/tui/handlers/suggest.rs:241` → `path_suggest::candidates`），
不调 `fd`；`find` 工具也已有 `--` 分隔（`src/core/tools/find.rs:79-80`）。**不适用**。

#### 1.21 ✅ HTML 导出不会吞掉会话花费里的 `$`

**pi 1.8.0 Fixed**（#12608、#12609）：JS 的 `String.replace` 把插入内容里的 `$$` / `$&` 当替换模式展开。

prux 用 Rust 的 `str::replace` 做模板占位替换（`src/core/export_html/export.rs:63-74`），替换串是字面量。
**已满足**。

#### 1.22 ✅ `/tree` 的分支摘要没带上「被放弃分支的最后一条用户/自定义消息」

**pi 1.8.0 Fixed**（#12576、#12577）：摘要曾漏掉选中的那条消息，于是永远说不清被放弃的分支想问什么；
`session_before_tree` 的 `preparation.entriesToSummarize` 现在含该消息，`commonAncestorId` 是它的父节点。

**prux 现状**：`src/core/agent_session.rs:1837-1900` 先算 old/target 分支的 common ancestor，
`abandoned` 取老分支里 common ancestor **之后**的条目（`skip(1)`）交给压缩摘要。若目标是当前
老分支上的中间节点，被放弃的尾部含目标节点之后的全部内容，与 pi 的「目标节点的父节点为
commonAncestorId」口径不同。

**建议**：按 pi 的定义重算（`commonAncestorId` = 目标节点的父节点，`entriesToSummarize` 含目标节点本身），
补一条「在中间用户消息处回退」的摘要用例。


**本次核对结果（无需改代码）**：prux 的 `abandoned` 是从**老分支**上 common ancestor 之后取的
（`skip(1)`），而选中的用户消息就在那条老分支上、位于父节点之后，所以本来就被送进摘要——与 pi
修完的 `entriesToSummarize` 口径一致。`session_before_tree` 的 `preparation.commonAncestorId` /
`entriesToSummarize` 字段在 prux 里没有对应 hook（`on_boundary` 只覆盖 `turn_end` /
`agent_before_settle`），那半属于结构性不适用。

#### 1.23 ✅ `/tree` 里选中「当前 leaf」的消息无反应

**pi 1.8.0 Fixed**：现在会移到该消息的父节点并把正文放回编辑器。

**prux 现状**：`/tree` 经 worker 的 `dispatch_tree`（`src/modes/tui/worker.rs:256`）弹出选择器；
「选中等于当前 leaf」的分支是否直接 return 需按实现核对。

**建议**：与 1.22 一起改，两者共用同一段「切 leaf + 回填编辑器」逻辑。


**本次已修**：`Agent::navigate_tree` 把「目标是 user 消息 → 取正文 + 上移到 parentId」挪到了
`old_leaf == target_id` 的提前返回**之前**，再比 `old_leaf == effective_target`。于是选中当前 leaf 的
用户消息会真的回到父节点并把正文交回编辑器（与其它用户消息一致）；非 user 条目仍是原行为。
新增 `navigate_tree_on_current_leaf_user_message_moves_to_parent` 锁住。

已知边界（既有，不在本次范围）：第一条用户消息没有 `parentId`，选中它本应把 leaf 清到 root，
prux 仍是把它自己当目标——已用 `navigate_tree_on_first_user_message_lands_on_itself` 把现状固定成用例
（断言 leaf 落在该消息自身），修这条时改那句断言。

### D. MCP / codemode / 扩展

#### 1.24 ✅ codemode 脚本里 `const tools` / `const console` 直接 `SyntaxError`

**pi 1.8.0 Fixed**（#11878）：脚本内的局部声明现在像普通名字一样遮蔽全局。

**prux 现状**：`src/extensions/codemode/sandbox.rs:492-501` 把脚本体包成
`(async (tools, console) => { <code> })` 再 eval。函数参数与函数体的词法声明同属一个作用域，
所以 `const tools = await searchTools(...)` 在解析阶段就报
`SyntaxError: Identifier 'tools' has already been declared`（Node 复现一致）。
`src/extensions/codemode/glue.js:540` 另有 `globalThis.tools`，但那是在 eval 之后才可见。

**建议**：参数改名（如 `__tools` / `__console`）或在包装时把脚本体放进内层块，让局部声明遮蔽参数；
补一条 `const tools = await searchTools(...)` 的执行用例。


**本次已修**：脚本体改成 `(async () => {…})`，`tools`/`console` 只来自 glue 定义在 `globalThis` 上的全局；新增 `local_declarations_shadow_globals` 用例。
#### 1.25 ✅ codemode 的 `models.classify()` / `models.generateImages()` 不带当前会话 id

**pi 1.8.0 Fixed** + ai 1.8.0 Added：`ClassifierOptions` / `ImagesOptions` 新增 `sessionId`，
由 `pi-decision` / `pi-image` 透传（OpenCode 系缺 `x-opencode-session` 会被 400）。

**prux 现状**：`ClassifierContext`（`src/core/provider/classifier.rs:82-93`）只有 state/images/questions，
`ImageOptions`（`src/core/provider/images.rs:77-82`）只有 aspect_ratio/size，都没有会话 id；
`src/extensions/codemode/sandbox.rs` 里也搜不到 `session_id`。prux 已有会话 id 通道
（`Extension::on_session_id`），hardware 扩展就是这么给一次性请求做路由的。

**建议**：两个 options 结构各加 `session_id: Option<String>`，由 codemode 扩展与扩展 API 的
`ctx.modelRegistry.classify()` 侧填入，provider 实现按需发 `x-opencode-session` 头。


**本次已修**：codemode 扩展按 hardware 的口径记会话 id（`on_session_start` / `on_session_id` / `on_session_switched`），`models.*` 解析模型时透传给 `configured_model_of_type`。`ClassifierContext`/`ImageOptions` 未加字段（扩展 API 没有 classify 入口，加了也没人传）。
#### 1.26 ✅ MCP `command` 里内嵌参数的引号处理（Windows `cmd.exe`）

**pi 1.8.0 Changed**（#12729，cross-spawn 7.1.2 安全更新）：Windows 上 `command: "npx -y foo"` 会被当成
**一个**命令名（与 Linux 一致）而失败，参数必须写进 `args`；参数里的换行直接抛错。

**prux 现状**：stdio MCP 用 `Command::new(env::expand(command))`（`src/extensions/mcp/manager.rs:961`），
命令串整体当程序名，本来就与 Linux 行为一致；不存在注入面。**已满足**（差异只在报错文案）——
`command: "npx -y foo"` 在 prux 上本来就会失败并要求把参数写进 `args`，不需要改动。

#### 1.27 ✅ 终端消失时静默退出：不收尾会话、无退出码、下次启动无说明

**pi 1.8.0 Fixed**（#12317）：终端没有 SIGHUP 就消失（Windows 控制台宿主退出等）时，pi 曾立刻退出、
不保存被中断的回合、不发 `session_shutdown`；现在走与 SIGHUP 相同的收尾（不写终端），最多 5 秒后以
退出码 129 退出，下次启动说明原因（`pi exited on ... because its terminal went away (write EPIPE)`），
非终端来源的 `EPIPE`/`EIO` 改按崩溃上报。

**prux 现状**：`is_dead_terminal_error`（`src/modes/tui.rs:784-800`）已能识别 EIO/EPIPE/ENOTCONN/ENOTTY，
但两处命中都只是「安静结束」——`:325` 直接 `return Ok(())`，`:388` 直接 `break`。没有收尾
（`finish_all_open_operations` 的 `interrupted` 补写）、没有 129、没有下次启动的说明。

**建议**：终端消失分支改成走与 SIGHUP 相同的退出路径（复用 `install_shutdown_signal_handlers` 的收尾
函数），退出码 129，原因写进 `crash_log` 供下次启动提示。


**本次已修**：三条命中路径（`setup_terminal` 失败、`render_tick` 写失败、事件流读失败）统一走新增的
`exit_on_dead_terminal()`：不写终端、不打印，写一条 `kind = "terminal"` 的崩溃记录（下次启动提示
`prux exited because its terminal went away`），以退出码 129 结束；`break` 出来的那条仍走既有收尾
（worker `Shutdown` 补 interrupted、OAuth 刷新落盘），只是把 OSC 7501 / OSC 7577 与 resume 打印跳过了。

### E. 其它已满足项（无需动手）

- ai 1.8.0 Changed「OpenRouter 空 `stop` 重试收窄到 `native_finish_reason: MALFORMED_RESPONSE`」：
  prux 的 completions 侧没有 `native_finish_reason` 分支，无对应逻辑可窄化。
- codemode 1.8.0 Fixed「schema-less 工具被截断时静默返回截断文本」属于 durable 包的实现细节，
  prux 的 codemode 沙箱不跑 durable。
- tui 1.8.0 Fixed「`overlay-test` / `overlay-qa-tests` 示例扩展丢 CSI-u 键」：prux 无这两个示例扩展
  （同 1.19 的根因，落在 1.19 里一起修）。

---

## 二、新增能力（1.7.0 → 1.8.0 首次出现）

#### 2.1 ✅ MCP `2026-07-28` 无状态版本

**pi 1.8.0 New Features**（#10416 / #12479）。要点：仍先发 `initialize`，只有**拒绝 initialize** 的服务器
才切到 `server/discover` + 无状态修订；`mcp.json` 的 `protocol: "2026-07-28"` 强制该版本；
用 `subscriptions/listen` 跟随工具列表变更；拒绝 initialize 后退出或拒绝 `server/discover` 的 stdio
服务器再启动一次；支持多轮请求（`roots/list`）、`Mcp-Method` / `Mcp-Name` / `Mcp-Param-*` 头、
`logLevel`、`McpInitializeRejectedError`、`connectTimeoutMs`、扩展结果的 `onExtensionResult`。

**prux 现状**：`src/extensions/mcp/manager.rs` 只有 `initialize` 一条握手路径（`:1369`、`:1419` 的
测试桩也只回 `2025-11-25`），`ServerEntry`（`src/extensions/mcp/config.rs:390`）没有 `protocol` 字段，
`subscriptions/listen` / `server/discover` 全无。

**建议**：分两步。先加 `protocol` 配置项与「initialize 被拒 → server/discover」的回退（这一步让新服务器能用）；
`subscriptions/listen` 的列表变更跟随单独排期，返回值落到现有的工具刷新路径上。

**本次已修（第一步）**：`ServerEntry` 新增 `protocol`（`"auto"` / `"2026-07-28"`，其它值 `validate` 报错）；
`manager.rs` 把「造 transport + 握手」抽成 `open_client(..., lifecycle)`，四条传输分支统一走
`serve_with_lifecycle`。`protocol: "2026-07-28"` 只讲无状态修订（`Discover{V_2026_07_28}`）；缺省仍先发 legacy
`initialize`，只有 `JsonRpcError` / `NoCompatibleProtocolVersion` 这类「服务器明确拒绝」才重建 transport
（stdio 重新起进程）改用 `server/discover` 再试一次，传输层失败不重试。补了 e2e 用例
`stdio_fixture_falls_back_to_the_stateless_handshake`（假服务器对 initialize 回 JSON-RPC error、对
`server/discover` 回 DiscoverResult，之后 `tools/list` 正常）与 `only_rejected_initialize_triggers_the_stateless_retry`。
`docs/extensions/mcp.md` 的字段表已加 `protocol`。
**未做**：`subscriptions/listen` 的工具列表变更跟随（代码里留了 `shortcut:`）。

#### 2.2 🆕 `mcp.json` 的 JSON Schema（`$schema` 提示）

**pi 1.8.0 New Features**（#12563）：发布 `mcp.json` 的 schema，`mcpServers` 形状成为共享导出，
`McpHttpServerConfig.type` 增加 `"streamable-http"`。

**prux 现状**：`src/extensions/mcp/config.rs` 是手写的 serde 结构 + 自校验（`:457-480`），
没有 schema 生成，也没有 `"streamable-http"` 这个 `type` 取值（需核对 `type` 校验处）。

**建议**：prux 已依赖 `jsonschema`（`src/extensions/subagent/workflow/structured_output.rs:18`）。
低优先：先补 `"streamable-http"` 作为 `type` 的合法值，schema 发布另算（要不要对外发 URL 属于产品决定）。


**本次已修（`streamable-http` 那半）**：核对了，prux 本来就不校验 `type`：未知字段全部落进
`ServerEntry.extra`，`"type": "streamable-http"` 现在就能用。新增 `accepts_streamable_http_type_field`
锁住（解析 + `validate` 通过 + `extra` 原样保留）。schema 发布**未做**：prux 没有对外发布 schema 的
渠道（厂商 URL 是产品决定），且已依赖的 `jsonschema` 只用于 subagent 的输出校验。

#### 2.3 ✅ 扩展上报会话外的模型用量（pi 的 `pi.appendUsage()`）

**pi 1.8.0 New Features**（#12654）：扩展可以记录不属于会话消息的用量（如子代理的），底部栏花费与
会话统计会计入。

**prux 现状**：`src/core/extensions.rs` 没有 `append_usage`，用量只由 provider 流式结果汇总；
子代理的用量走自己的 events，不进主会话的 `usage`。

**建议**：在扩展 trait 加一个「追加用量」入口，落到会话的 usage 汇总（与 `Usage` 同结构），
底部栏与 `/stats` 自然跟上。子代理扩展是首要使用者。

**核对结论（不加通用 API）**：用户可见的效果已经有了——子代理扩展用 `manager::pool_usage()` 累计每次
run 的 assistant usage（`src/extensions/subagent/manager.rs:392-427`），由下一个真实工具结果经
`drain_pooled_usage()` 挂成该结果的 `usage`（`src/extensions/subagent.rs:860`），底部栏与 `/stats`
汇总消息用量时自然计入。再加一个「扩展 trait 上报用量」的通用入口在 prux 里没有第二个消费者
（扩展不能自己发起流式请求），属于死代码，故不加。

#### 2.4 ✅ OpenRouter 的 `POST /images` 图片协议

**pi 1.8.0 New Features + Breaking**：新增 `openrouter-images` = `POST <baseUrl>/images`
（只在该端点提供的图片模型），旧的 chat-completions 图片协议改名 `openrouter-chat-images`；
目录源按每个模型的 `endpoints` 在两者间选择。**这条与 3.1 是同一条改动**，已随 3.1 落地：
`src/core/provider.rs:1036` 把 `openrouter-images` 分发给 `images::generate_openrouter_images`
（`POST <baseUrl>/images`），chat-completions 那套改名 `openrouter-chat-images`（`images.rs:99`，
用例 `images.rs:659` 断言 `result.api == "openrouter-chat-images"`）。

#### 2.5 ✅ classify / generateImages 的 `sessionId` 与新决策模型

**pi 1.8.0 Added**：`ClassifierOptions` / `ImagesOptions` 加 `sessionId`；新增
`jev-1.14`、`gemini-decision-1`、`gpt-6-luna-decision`（OpenCode Go / Zen）与 Baseten 的
`bison-1`/`groundhog-1`/`elephant-1`/`mammoth-1`/`joey-1`；Zen 的 `jev-1.13`、`jev-1.13-free`
改为支持图片输入、64K 上下文。

**prux 现状**：模型数据已随 `assets/models/` 同步进来（见第四节）。

**核对结论（不加 options 字段）**：会话 id 已经能到请求头上——codemode 的 `resolve_model_call`
（`src/extensions/codemode.rs:672-703`）把它透传给 `model_resolver::configured_model_of_type`，落到
`ModelConfig.session_id`，再由 `provider_extra_headers` 发成 `x-opencode-session`
（`src/core/provider.rs:854` 起，已有 `provider_extra_headers_include_opencode_session` 用例）。
`ClassifierContext` / `ImageOptions` 是扩展可见的选项结构，但 prux 的扩展 API 没有
`ctx.modelRegistry.classify()` 这类入口（1.25 已确认），加字段没人传，属于死代码，故不加。

#### 2.6 ❌ 未加载的 llama.cpp 模型进 `/model`

**pi 1.8.0 New Features / Changed / Fixed**：router 自动加载时，`/model` 列出 Hugging Face 缓存与
`--models-dir` 里未加载的模型，选中后首个请求才加载；`/login llama.cpp` 等目录刷新完成再给指引；
未配置上下文的模型改用 router 上报的训练上下文长度（`context_length`）。

prux 没有 llama.cpp provider、没有 `--models-dir`、没有 router 探测（`SUPPORTED_PROVIDERS` 里没有，
`grep -rn "models-dir" src/` 为空）。**不适用**。

#### 2.7 ✅ 决策模型目录（数据已到，代码路径需核对）

`assets/models/models.all.json` 已含 `openrouter` / `vercel-ai-gateway` 下的
`typesafe/jev-1.14`、`google/gemini-decision-1`、`openai/gpt-6-luna-decisions` 与 Baseten 五个
`classifier` 条目（`api: typesafe-system-one`），`github-copilot` 下另有 `openai-decisions`。
但 pi 说的 **OpenCode Go / Zen 的 classifier 条目在 prux 目录里没有**（`opencode` 只到 `jev-1.13`、
`jev-1.13-free`，`opencode-go` 的 classifier 列表为空）。

**建议**：跑 `make sync-models-check` 确认是同步脚本漏了 provider 还是上游数据本来就如此；
`openai-decisions` 这个 api 名在 prux 里没有实现（`src/core/provider/api_impls.rs:3` 只列
`openrouter-images` 与 `typesafe-system-one`），连同 3.1 一起处理。


**本次已修**：数据面已由 `make sync-models` 解决：`opencode` 有 `gpt-6-luna-decision`/`gemini-decision-1`/`jev-1.14`，`opencode-go` 有 `gemini-decision-1`/`gpt-6-luna-decision`/`jev-1.14`。`github-copilot` 的 `openai-decisions` 仍未实现，本轮未做。


**补充核对（后一次）**：上面那句「`openai-decisions` 仍未实现」不成立。`src/core/provider/decisions.rs` 就是它的完整实现（`POST <base_url>/decisions`，带图片走一条 user 消息、`predicate` 把 true/false 含义拼进 instructions、504 不重试），`provider::classify` 在 `src/core/provider.rs:1097` 按 api 名直接分发，`cargo test --lib decisions::` 三条全过。`api_impls.rs` 的注释只列内置的**扩展可覆盖**实现，不是全部协议。因此 `github-copilot/gpt-6-luna-decisions` 现在就能用，无需改动。
---

## 三、移除与破坏性变更

#### 3.1 ✅ P0：`openrouter-images` 语义已改名，prux 的目录数据与实现现在指向相反端点

**pi 1.8.0 Breaking**：`openrouter-images` 从「OpenRouter 的 chat-completions 图片」改为
「`POST <baseUrl>/images`」；旧协议改名 `openrouter-chat-images`。自定义 `models.json` 里把
chat-completions 图片模型写成 `"api": "openrouter-images"` 的条目必须改成 `openrouter-chat-images`；
pi 1.7.0 存进模型库的图片模型在读取时自动迁移。

**prux 现状（两侧对不上）**：

- 实现侧：`src/core/provider/images.rs:3`、`:91` 明确写「唯一内置的协议实现是 `openrouter-images`，
  走 OpenRouter 的 chat completions 端点」；`src/core/provider/api_impls.rs:3` 同。
- 数据侧：`assets/models/models.all.json` 里 openrouter 的 **74 条**图片模型全部是
  `"api": "openrouter-images"`，没有一条 `openrouter-chat-images`。

也就是说按当前代码 + 当前数据，升级后所有 OpenRouter 图片模型都会把 `/images` 端点专用的模型
打到 `/chat/completions`，反之 chat-completions 专用模型的名字也不再区分。

**建议**（顺序不能反）：

1. 实现改名：现有 chat-completions 实现改注册为 `openrouter-chat-images`（保留旧名 `openrouter-images`
   指向它的**兼容期**，用于读旧 `models.json`，并在解析时按 pi 的方式迁移）；
2. 新增真正的 `openrouter-images` 实现（`POST <baseUrl>/images`，请求/响应形状按上游 api 文件）；
3. `docs/models.md` 与 `assets/changelog/v1.8.0.md` 写清「自定义 `models.json` 里
   `"api": "openrouter-images"` 的 chat 图片模型要改成 `openrouter-chat-images`」。


**本次已修**：已按端点拆分：chat completions 实现改名 `openrouter-chat-images`，新增 `generate_openrouter_images` 打 `POST <baseUrl>/images`（`prompt` / `response_format` / `aspect_ratio` / `resolution` / `input_references`，缺 `media_type` 直接失败），分发按 `api` 两名分流；补 `images_endpoint_sends_prompt_and_parses_b64_json` 与缺 MIME 两条用例；`assets/docs/{models,sdk,extensions,virtual-models}.md` 与 changelog 已写明自定义 `models.json` 要改 api 名。
#### 3.2 ✅ `Session::open` 的 sessionDir 语义（与 1.9 同一处改动）

**pi 1.8.0 Breaking**：`SessionManager.open(path)` 不带 `sessionDir` 时新会话进「会话 cwd 的默认目录」；
`usesDefaultSessionDir()` 语义改为「是否显式给过自定义目录」；新增 `getCustomSessionDir()`
（`--session-dir` / `PI_CODING_AGENT_SESSION_DIR` / `sessionDir` 设置，缺省 `undefined`）。
另一条附带变化：打开会话不再顺手创建它的会话目录，等第一次写盘才建。

prux 对应项：`Session` 只有解析后的 `session_dir`（`src/core/session_manager.rs:137`），
`open` 时填成文件父目录（`:605`），`create` 侧才用 `Option`（`:624`）。**没有** `get_custom_session_dir()`
之类的访问器，`/resume` 的目录过滤直接比路径（`:823-831`、`:2880`）。

**本次已修**：`Session` 新增 `custom_session_dir: Option<PathBuf>`——只有调用方显式给目录
（`create_with` / `fork_impl` 的 `session_dir` 参数）才填，`open*` 出来的会话恒为 `None`；
配套 `custom_session_dir()` 访问器与 `custom_session_dir_is_kept_only_when_given` 用例。
`/new`（`src/modes/tui/worker.rs` 的 `dispatch_new_session`）改为优先用当前会话的自定义目录，
没有才回落 `default_session_dir`，因此 `--session-dir` 启动的进程里新会话不再写回被打开文件的目录。
`usesDefaultSessionDir()` 语义上的「是否给过自定义目录」即 `custom_session_dir().is_some()`。
`/resume` 的目录过滤与「打开会话不再建目录」无需改动：`open_checked` 只读文件，不建目录。

#### 3.3 ✅ `getShellConfig()` 的 `commandTransport: "env"`（同一根因已按环境变量方案修掉）

**pi 1.8.0 Breaking**（#12340）：Windows 上 Git Bash 与其它 `bash.exe`（WSL 启动器除外）返回
`commandTransport: "env"`，命令放进新导出的 `SHELL_COMMAND_ENV_VAR` 指向的环境变量，而不是拼在 `args`
后面；从 `getShellConfig()` 起 shell 的扩展必须设该变量。

prux 没有 shell config 抽象，但**同一个 bug 在 prux 里存在**：`src/core/tools/bash.rs:373`、`:381`
把整条命令作为 `-c` 的参数传入。Windows Git Bash 下超过 ~8KB、或由换行分隔的无空格词组成的命令
会被截断成「只跑了一部分但退出码 0」。durable / pi-env 两个包的对应修复（`PI_BASH_COMMAND` /
环境变量传命令）是同一处结论。

**建议**：`bash` 与 `powershell` 两个工具的 Windows 分支改成「命令经环境变量传给 shell」，
Unix 分支保持不变；补一条「8KB+ 多行命令」的 Windows 用例（本机无 mingw，只能靠 CI）。

**本次已修（bash 那半）**：`src/core/tools/bash.rs` 新增 `shell_script()` / `pass_command()`：Windows 上
`-c` 只带固定启动脚本 `WINDOWS_ENV_COMMAND_RUNNER`（先校验 `PRUX_BASH_COMMAND` 在、再
`eval -- "unset PRUX_BASH_COMMAND; $PRUX_BASH_COMMAND"`），命令本体经 `PRUX_BASH_COMMAND` 环境变量传给
shell；沙箱包装器那条分支同样生效（子进程继承环境变量）。Unix 行为不变。补了
`shell_script_matches_platform_command_transport` 用例。启动脚本本身已用
`windows_env_command_runner_keeps_long_multiline_commands_whole` 在 Unix 的 bash 上验过（8 KB+ 多行命令
完整执行、子进程看不到 `PRUX_BASH_COMMAND`）；**Windows 侧仍未实测**（本机缺 mingw），CreateProcess 的
命令行截断需 CI 或真机确认。`powershell` 未改：`-Command` 的截断阈值与 Git Bash 不同，本区间没有对应上游修复。

#### 3.4 ✅ `opencode` 的默认模型仍是已删除的 `kimi-k2.7-code`

**pi 1.8.0 Changed**：`opencode` 默认模型从被移除的 `kimi-k2.7-code` 换成 `kimi-k3.1-pro`。

**prux 现状（改动前）**：`src/core/model_resolver.rs` 的 `opencode` 曾是 `kimi-k2.7-code`
（`opencode-go` 当时已是 `kimi-k3.1-pro`）。若 1.8.0 目录里已没有 `kimi-k2.7-code`，
未登录或不给 `--model` 的 opencode 用户会落到「默认模型不存在」。

**建议**：默认表改成 `kimi-k3.1-pro`，并在 `model_resolver` 的默认表测试里锁定「默认模型必须存在于目录」。


**本次已修**：默认表改 `kimi-k3.1-pro`（现 `src/core/model_resolver.rs:1387`），
`resolve_provider_model_falls_back_to_default` 的期望同步更新。
#### 3.5 ❌ `cross-spawn` / `minimatch` 安全更新

pi 换掉的是 npm 依赖（Windows `cmd.exe` 注入、长通配符慢编译与缓存增长，超过 10 万模式直接报错）。
prux 是 Rust，无这两个依赖；`find` / 模型选择 / 包过滤走的是自己的实现（1.26 已说明 MCP 命令串
本来就整体当程序名）。**不适用**。

#### 3.6 ❌ durable `FileSystem.flushDir` / 索引字符串存储 / pi-env daemon / Chord

durable、env 两个包在本区间的破坏性变更（目录 fsync、`SqliteStorage` schema v3、`StoreStorage` v2、
Radius relay、`pi-env agent`、`runDaemon`）全部无 prux 对应实现（prux 没有 durable 包、
没有 pi-env daemon、没有 Chord 文档/任务存储）。**不适用**。

---

## 四、数据面（`assets/models/**`）

已完成的（`Cargo.toml` 1.8.0 + `migrations/sync.md` 1.8.0 一起进来）：

1. **新决策模型**：`typesafe/jev-1.14`、`google/gemini-decision-1`、`openai/gpt-6-luna-decisions`、
   Baseten 五个（都在 `openrouter` / `vercel-ai-gateway` 下的 `classifier` 条目，`api: typesafe-system-one`），
   `github-copilot` 新增 `openai-decisions` 的 `gpt-6-luna-decisions`。
2. **OpenRouter 图片 `api` 名**：74 条全部是 `openrouter-images`（新语义），这就是 3.1 的触发点。
3. **`opencode` / `opencode-go` 的 classifier 条目没跟上**：见 2.7，需跑 `make sync-models-check` 核对
   是同步脚本还是上游数据。

`assets/models/**` 一律不手改，改动走 `make sync-models`。

---

## 五、结构性不适用汇总

| pi 1.8.0 内容 | 为什么 prux 不适用 |
|---|---|
| llama.cpp（未加载模型进 `/model`、`/login llama.cpp` 刷新、`context_length`） | 无 llama.cpp provider、无 `--models-dir`、无 router 探测 |
| Amazon Bedrock `Too many tokens` 重试 | `SUPPORTED_PROVIDERS` 无 bedrock |
| OpenAI Codex WebSocket 续接 | 无 WebSocket 传输 |
| durable / pi-env / Chord（`flushDir`、schema 迁移、Radius relay、`pi-env agent`） | 三者在 prux 都没有对应实现 |
| `cross-spawn` / `minimatch` 安全更新 | Rust 无这两个 npm 依赖 |
| `overlay-test` / `overlay-qa-tests` 示例扩展 | 无这两个示例扩展（同根因并入 1.19） |
| WSL 探测 | 无 WSL 专属键位或 `/mnt/` 分支（prux 不做 WSL 判定） |
| `@` 补全 `fd` 选项注入 | `@` 补全走自建目录遍历，不调 `fd` |
| HTML 导出 `$$` 展开 | 模板替换用 Rust `str::replace`，字面量 |
| 技能驻留整份 `SKILL.md` | `Skill` 结构不存正文，按需读盘 |
| 输入框预填光标 / 对话框 undo | `set_value` 已把光标放末尾；`InputBox` 无 undo 栈 |
