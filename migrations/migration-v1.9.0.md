# Prux 迁移指南：pi 1.8.0 → 1.9.0

> **来源**：pi 仓库 tag `v1.8.0` → `v1.9.0`（`[1.9.0] - 2026-12-09`）各包 `packages/*/CHANGELOG.md`。
> 有实质条目：coding-agent（新功能 3 / 新增 3 / 变更 4 / 修复 7）、codemode（新增 3 / 变更 3）、
> ai（新增 3 / 修复 1）、mcp（新增 1 / 变更 1 / 修复 3）、tui（新增 1）、durable（新增 2 / 变更 5 / 修复 1）、
> chord（破坏性 10 / 新增 3 / 变更 1 / 修复 8）、env（破坏性 1 / 新增 5 / 变更 2 / 修复 1）；
> agent / schema / telemetry 只有版本标题。
>
> prux 基线：`Cargo.toml` 的 `version` 已升到 **1.9.0**（上一份指南 `migrations/migration-v1.8.0.md`
> 已收口；`assets/changelog/v1.9.0.md` 随本轮修复新建）。
>
> **本轮进度**：1.1 / 1.2 / 1.3 / 1.4 / 1.6 / 1.8 / 1.9 / 1.10 / 1.11 已确认满足；
> 2.1（`api()` 全局 + `codemode` 系统提示段 + 描述瘦身 + `mcp_servers` 合并）、2.2（`rank`/`label`）、
> 2.3（Google AI Ultra + 429 计划额度分类）、2.4（命名空间成员写法）、3.1（`inlineBudget` 默认 0）已落码。
> 1.5 判定为结构性不适用（见下），1.7 / 3.2 / 3.3 结构性不适用，2.5 无消费者（不做）。
> 无剩余待办。
>
> **收录规则**：只收录 ① prux 已实现功能的 bug 修复/行为变更 ② 1.8.0→1.9.0 区间内 pi 新增的能力。
> prux 没有、且在 1.8.0 之前就已存在的 pi 能力（Bedrock、Codex WebSocket、llama.cpp provider、
> chord / pi-env / Durable / schema / telemetry、npm 包安装面）不逐条列，第四节汇总。

**状态标记**：🔧 应修/应移植　⚠️ 需对照 pi 逐项核对（口径可能已偏差或需实测）　✅ 已满足/无此问题（附理由）
❌ 结构性不适用（prux 无对应实现）　🆕 本区间新增的候选移植项

| 分组 | 条目 | 数量 |
|---|---|---|
| Bug 修复（A 模型数据 / B 会话 CLI / C MCP / D codemode） | 1.1–1.10 | 10 |
| 新增能力 | 2.1–2.5 | 5 |
| 移除与破坏性变更 | 3.1–3.3 | 3 |
| 结构性不适用 | 第四节 | 6 组 |

**建议实施顺序**：

1. **P0 能一枪打穿所有请求的**：1.5（`direct` 暴露的 MCP 工具参数名被 provider 拒，整请求 400）——
   1.2 已做。
2. **P1 便宜且用户可见**：1.1、1.4 均已做。
3. **P2 体验层**：2.1（codemode `api()` + 提示段瘦身，工作量最大）、2.2（`rank`/`label`）、2.3（Google AI Ultra）。
4. **P3 顺手**：1.8（描述尾巴 token 优化）、2.4（命名空间成员写法）、2.5（`getPenalty`，只在做 2.2 时才有意义）。

---

## 一、Bug 修复（prux 已有功能，升级时应评估移植）

### A. 模型数据与 provider

#### 1.1 ✅ 非法 `keybindings.json`（如尾随逗号）被静默忽略，用户以为键位生效了

pi：交互模式在启动时和 `/reload` 后**告警**并回落默认键位（#12735）。

prux 现状：`core/keybindings.rs:829` 的 `load_user_config` 在 JSON 解析失败、根不是对象、
值不是字符串数组这三种情况下都直接 `return HashMap::new()`，一个字都不说；`init_global`
（`keybindings.rs:107`）与 `/reload` 的 `set_global`（`keybindings.rs:120`）都不带任何反馈。
用户改错一个逗号，症状是「改了键位但没反应」，且没有任何线索。

**已落码**：`load_user_config` 里文件读不出来（`NotFound` 除外）、JSON 解析失败、根不是对象三种情况
都经 `core::diagnostics::report` 登记一条 `could not use <path>: <原因> (default keybindings are used)`，
键里带文件 mtime——所以改过文件后 `/reload` 会再提示一次，同一份坏文件只提示一次。
启动与 `/reload` 都走 `load_user_config`，两种时机都覆盖；用例
`keybindings::tests::unusable_user_config_is_reported_instead_of_silently_ignored`。

#### 1.2 ✅ stdio MCP 服务器自行退出后，包装器/helper 进程继续存活

pi：`StdioTransport` 在服务器自己退出时**终止它的进程组**，`npx` 之类的包装器与自带管道的
helper 不再残留。

prux 现状：`extensions/mcp/manager.rs:953` 的 `open_client` 用 `TokioChildProcess::builder(process)`
直接起子进程，全仓没有对 MCP 子进程调用 `process_group(0)`；读端断开后只得到
`ConnectionClosed("server exited")`（`manager.rs:1504`），子进程树的其他成员无人回收。
**已落码**：改用 process-wrap 的 `CommandWrap` + `ProcessGroup::leader()`（`manager.rs` 的
`command_wrap`），rmcp 丢弃 transport 时走 `ProcessGroupChild::start_kill` 的 `killpg`，整组一起收掉；
`utils/process.rs` 那套不用动。Windows 上仍只有直接子进程（`ProcessGroup` 是 Unix 专有），
与 pi 的边界一致。用例 `extensions::mcp::manager::tests::stdio_child_runs_in_its_own_process_group`。

#### 1.3 ✅ MCP OAuth 回调收到非 URL 的请求目标：pi 回 400，prux 直接把整次登录判失败

pi：`OAuthCallbackServer` 对不是 URL 的 request target 回 **400**，不再从 request handler 里抛出。

prux 现状：`extensions/mcp.rs:1560` 起的 `receive_callback` 只 `accept` 一次，请求行取不出目标
（`invalid OAuth callback request line`）或 `base.join(target)` 失败时直接 `Err`，
整条 `/mcp login` 失败。浏览器先打 `/favicon.ico`、或用户手敲了半截地址，都会把这次登录废掉。

**已落码**：`receive_callback` 改成循环接收，只有**路径与 `redirect_uri` 一致**的目标才算回调
（`/favicon.ico` 这类直接 400 并继续等），总时长仍由 `CALLBACK_TIMEOUT` 的 600s 卡住。
用例 `extensions::mcp::tests::receive_callback_answers_400_and_keeps_waiting`。

#### 1.4 ✅ `mcp_servers` 段把「以冒号结尾的标题行」当作服务器摘要

pi：`mcpServerSummary()` 跳过以冒号结尾的标题行（如 `Azure MCP server usage rules:`）。

prux 现状：`extensions/mcp.rs:614` 的 `server_summary` 与 `mcp_servers` 段共用 `first_line`
（`mcp.rs:606`），只取第一行并 trim，不判标题。多行说明的服务器会把自己的小标题当摘要塞进
系统提示。**已落码**：`first_line` 跳过 `ends_with(':')` 的行（全是标题行时回落第一行），
`server_summary` 也改用同一个 `first_line`（原先它连第一行都不取，直接把多行说明截断）。
用例 `extensions::mcp::tests::first_line_skips_heading_lines`。

#### 1.5 ❌ 结构性不适用：prux 不逐个声明 MCP 工具

pi：新增 `isMcpInputSchemaDeclarable(schema)`（每个属性名都是 LLM 工具 API 能接受的形态），
检测到 `$vectorSearch` / `StartTime<` 这类名字时把该工具改由 codemode 提供，并在 `/mcp` 里说明原因。
不修的症状是**每一条请求**都被 Anthropic 400 掉，且错误指向不到某个 MCP 工具。

prux：`McpExtension::tools`（`extensions/mcp.rs:266`）**只声明一个聚合的 `mcp` 工具**，
带一份硬编码的静态 JSON Schema（`action` / `server` / `name` / `query` / `uri` / `arguments`）；
服务器的 `inputSchema` 只在 `describe` 动作的返回文本里出现（`mcp/manager.rs:76` 是内部结构体，
从不交给 provider）。所以「某个参数名让整请求 400」在 prux 没有发生路径——移植
`isMcpInputSchemaDeclarable` 会是死代码。

### B. 会话、CLI 与 TUI

#### 1.6 ✅ 模型层没有「导出类型」这一层，`samplingParamsByThinkingLevel` / classifier `compat` 不会丢

pi：`ProviderModelConfig` 导出类型漏了 `samplingParamsByThinkingLevel` 与分类器模型的 `compat`
（`pi.registerProvider()` 实际已经应用），两边共用一份定义。

prux：没有扩展注册 provider 的 API，`models.json` 的 provider 级 `compat`
（`core/model_config.rs:51`）直接合并进每个模型条目，`sampling_params_by_thinking_level`
是 `ModelEntry` 的实字段（`core/model_resolver.rs:519`）。同类丢失在 prux 不存在。

#### 1.7 ❌ `pi update` 给 `autoload: false` 的项目包装了一份独立副本并误报更新

prux 的 `update-check` 扩展（`extensions/update_check.rs`）只查 GitHub release 与二进制下载地址，
没有「包/扩展安装」这一面，不存在项目副本与 `autoload` 过滤。结构性不适用。

### C. MCP

#### 1.8 ✅ `codemode.mode = on` 时，工具描述末尾的「脚本取值」只该给有结构化输出的工具

pi：只有「脚本调用会 resolve 成值」的已声明工具在描述末尾保留接种（`` `tools.bash()` to
`{ output, exitCode, ... }` ``），`edit` / `write` / `grep` 这类 resolve 成文本的工具不再写
"resolves to a string"（约 13 token/工具）。

prux 现状：`extensions/codemode/description.rs:122` 的 `render_tool_section` 与
`codemode.rs` 的 `prepare_loadout` 给可调工具拼 description 时都无条件传入 `tool.output_schema`，
但两处都只经 `declarations::render_tool_sample`（`declarations.rs:103`）把它渲染成 TS 返回类型；
全仓 grep 无 "resolves to a string" 文案，也就是 pi 删掉的那条尾巴在 prux 从来没有过。
已核对：mode=on / only 两条路径都不追加取值说明 → 语义已与 pi 改后一致，无需改动。

#### 1.9 ✅ `searchTools(query, { namespace })` 按命名空间的共享描述排序，一个词命中该命名空间全部工具

pi：命中词来自命名空间自己的 description/instructions，而它被该命名空间内每个工具共享。

prux：`extensions/codemode.rs:372` 的 `search_tools` 把每个工具自己的
`tool_search::tool_document` 建索引，该函数（`extensions/tool_search.rs:229`）只吃
`tool.description` / `label` / `parameters` / `output_schema`，命名空间名只进 `name_parts`，
命名空间级描述根不进检索文本。同类放大不存在。

#### 1.10 ✅ codemode 脚本里大小写/标点不同的工具名已经不是错误

pi：`tools.Bash` / `tools.MCP__Docs__search` 命中唯一同名工具，等它背后的 MCP server 就绪，
不再报 "Did you mean"。

prux：`extensions/codemode/glue.js:259` 的 `comparable()` 已经把名字归一成
小写去标点（`lowerCase().replace(/[^a-z0-9]/g,"")`），`guard`（`glue.js:262`）先按归一形式求
精确匹配，`tools.Bash` 直接落到 `bash`。已有测试锁住（`sandbox.rs:902` 一带）。

### D. codemode 其他

#### 1.11 ✅ 脚本里 `const api = await api(...)` 遮蔽全局时，报错要说清楚

pi：从 QuickJS 的裸 `api is not initialized` 改成「自己的 const/let 遮蔽了全局，改名」。

prux：没有 `api()` 全局（见 2.1），但同类遮蔽问题对 `tools` / `searchTools` / `store` 同样成立：
目前由 `guard` 的 Proxy 报「tools.X does not exist」。**若移植 2.1，必须同时给全局加这层遮蔽检测**，
否则用户会撞上和 pi 1.8.0 一样的裸错误。

---

## 二、新增能力（1.8.0 → 1.9.0 首次出现）

#### 2.1 🆕 codemode `api()` 发现接口 + 描述瘦身 + 独立 `codemode` 系统提示段

pi 的三处联动改动，缺一不可：

1. `api(...)` 全局：`api()` 概览、`api("ns")` 一个命名空间的签名（命名空间大时给工具名索引）、
   `api("github")` / `api("mcp__github__get_me")` / `api("github.get_me")` 任意写法找一个工具、
   `api({ query, namespace? })` 搜索；返回紧凑 TypeScript。由 `@earendil-works/pi-codemode/discovery`
   的 `discover(catalog, global, args)` 实现。
2. `codemode` 工具描述缩到约三分之一，且每个会话都一样，明确要求模型「先用 `api()` 查 API 再写脚本」。
3. 脚本能调的工具（含 MCP）搬进独立的 `codemode` 系统提示段：命名空间一行一个，**含延迟工具**
   的命名空间；已连接的 MCP 服务器带摘要列在那里，不再单列 `mcp_servers`。
   `codemode.inlineBudget` 默认值从 3000 改成 **0**（声明不再内联进描述，改由 `api()` 现查）；
   `"mode": "only"` 藏起来的工具仍然列在段里，带声明与 guidelines。

**三条都已落码**：

1. `api()`：`Host::api` / `api_overview` / `api_namespace_view` / `api_find_tool` / `api_search`
   在 `extensions/codemode.rs`，以 `ScriptGlobal { name: "api", spread: true }` 注册。
   用例 `script_api_answers_namespaces_tools_and_searches`。
2. 描述瘦身：`description.rs::create_description` 现在只有 INTRO + `models.*` 签名，**一个工具声明
   都不内联**，每个会话都一样。用例 `description_is_static` / `fixed_overhead_stays_small`。
3. 段：`description.rs::create_section` 生成 `<codemode>` 段——无命名空间的工具拼一行名字、
   命名空间一行一个（含只装 deferred 工具的命名空间）、末尾列 `codemode` exposure 的 MCP 服务器
   （`- <名字>: <摘要>`，来源 `extensions::mcp::codemode_servers()`）。同时 `extensions/mcp.rs`
   的 `mcp_servers` 段只剩 `tool_search`/`deferred` 服务器（`has_tool_search_tools`），
   `codemode` 系不再两处重复。`DEFAULT_INLINE_BUDGET` 改为 **0**（即 3.1），
   面板档位 `none/small/normal/large/huge` 不变。

同时做了 1.11（遮蔽全局的报错）：`glue.js` 的 `guard` 支持 `hint` 为函数，报告里指向
`await api("X")` 而不是只给 `searchTools`。

#### 2.2 🆕 模型的 `rank` / `label` 字段，`/model`、`--list-models`、`--model` 排序按 rank

pi / ai / tui 三处配套：

- ai：模型条目新增可选 `rank`（同族里把次要条目排后面）与 `label`（标明模型来源，如
  `preset` / `hf cache` / `draft for <preset>`）。
- tui：`fuzzyFilter` 新增可选 `getPenalty`，加到每个匹配分上——**降权但不隐藏**。
- coding-agent：`/model` 与 `/scoped-models` 显示 `label` 并把它纳入搜索，同类匹配按 `rank` 排；
  `--list-models` 在 provider 内按 rank 排；模糊 `--model` 先取 rank 最小的；扩展 provider 可设这两个字段。

prux 现状：`ModelEntry`（`core/model_resolver.rs:489`）与 `CatalogModel`
（`model_resolver.rs:1146`）都只有 `id` / `name` / `provider` / `kind`；
`cli/list_models.rs:6` 只是按 id 字典序（`list_models` 内排序）打印 `id: name` 并按 id/name 做子串过滤；
`/model` 选择器与 `--model` 解析走 `core/model_scope.rs`（`fuzzy` 打分，见 `utils/fuzzy.rs`），
没有 penalty 概念。`models.json` 里写 `rank` / `label` 现在会被忽略。

移植口径：`models.json` 条目与 `assets/models/**` 两个来源都要能带这两个字段（目录数据由
`make sync-models` 生成，1.9.0 的目录已可能含 `rank`/`label`，**先跑一次
`make sync-models-check` 看数据面是否已经带上**，再决定是否必须实现）。排序只影响展示与模糊
选模型，不影响请求，风险低。

**已落码**：`core/model_resolver.rs` 新增 `ListedModel { id, name, rank, label }` 与
`listed_models` / `listed_models_of_type`（`list_models` 委托它们），按 `rank` 稳定排序，
虚拟模型 rank 恒为 0。`cli/list_models.rs` 打印 `id: name (label)` 并让搜索也匹配 label；
`core/model_scope.rs` 的 `AvailableModel` 带 `rank`，`fuzzy_single_match` 先比 rank、
再比非日期别名；`/model` 与 `/scoped-models` 面板显示 label 并把它纳入搜索
（`panel.rs` 只对 `Model | ScopedModels` 放开 desc/name 搜索）。
数据面核对：`assets/models/models.all.json` 的 1503 个模型里 **0 个带 rank / 0 个带 label**，
`sync-models.py --check` 报无差异，所以这项目前只服务于手写 `models.json`。

#### 2.3 🆕 Google AI Ultra 计划登录（`/login google-ai-ultra`）+ OAuth `signedInLabel`

pi：新增 `googleAiUltraProvider({ clientId, clientSecret })`（`@earendil-works/pi-ai/providers/google-ai-ultra`），
走新的 `google-interactions` API，给 Gemini 4 Hydrogen / Neon / Carbon 与 Gemini 3.5 Flash-Lite；
**不放进 `builtinProviders()`**——Google 逐个 app 审批 OAuth client，应用得自己注册。
配套新增 OAuth 文案 `signedInLabel`（默认 `Logged in to <provider>`）。

prux 现状：`google` provider 只有 API key 一条路（`core/provider/google.rs`，`GEMINI_API_KEY`）；
`core/login_registry.rs` 的 OAuth 名单里没有 Google（现有 anthropic / github-copilot / xai 等），
也没有 `google-interactions` 协议实现。这是**新协议 + 新 OAuth 应用**，不是加一个 provider id 的事：
要新写一个 interactions API 的流式适配器（消息形状与 `generateContent` 不同）、注册 OAuth 应用、
再加 `signedInLabel` 这类文案位。

**已落码**（整条做完，不只 `signedInLabel`）：

- `core/provider/interactions.rs`：新协议 `google-interactions` 的流式实现——请求体是
  `{ model, store: false, stream: true, system_instruction, tools, generation_config, input: steps }`，
  对话按 typed steps（`user_input` / `thought` / `model_output` / `function_call` / `function_result`）
  整段重发；响应是 SSE 的 `step.start` / `step.delta` / `step.stop`，由 `interaction.completed`
  收尾（`status` → `stop` / `toolUse` / `length` / `error`）。签名思考只在同 provider 同模型时回放；
  本轮 `function_call` 前没有签名思考时补 Google 文档的 `skip_thought_signature_validator` 哨兵。
  已接进 `stream_chat` 与 `is_chat_protocol_api`。
- `core/oauth/google_ai_ultra.rs`：Google OAuth（PKCE + loopback + `/oauth2callback` + DPoP）。
  客户端凭据**不随程序发布**（Google 逐个应用审批），从 `GOOGLE_AI_ULTRA_CLIENT_ID` /
  `GOOGLE_AI_ULTRA_CLIENT_SECRET` 读，缺了直接报错并点名这两个变量。DPoP 用 `p256` 生成 P-256
  密钥并签 ES256 proof（raw R||S，DER 会被拒）；换码的 `jti` 是授权码的 SHA-256（随手随机会烧掉
  一次性码）；刷新对 `use_dpop_nonce` 与 `invalid_dpop_proof`（本机时钟偏快）各重试一次；凭据新增
  `dpopKey` / `dpopNonce` 两个字段（`auth.json` 同名字段，`OAuthCredential` 可选字段）。
- `login_registry` 新增 `google-ai-ultra`（`is_subscription: true` / `supports_api_key: false`）：
  `/login` 的账号登录列表能看到它，且它是本版唯一没有 API key 路径的 provider。
- `assets/models/**` 已由 `make sync-models` 同步（37 个 provider，新增 `google-ai-ultra` 四条 chat 模型）。
- `signedInLabel`：`oauth::signed_in_label(provider_id, provider_name)`，默认
  `Saved OAuth account for <provider>`，`google-ai-ultra` 覆盖为 `Google AI Ultra plan connected`
  （TUI / CLI / GUI 三处登录成功文案共用）。

429 分类也已落码：`interactions.rs::plan_limit_hint` 把 `not-on-plan`（模型不在套餐内）与
`allowance`（套餐额度用尽）从通用 429 里分出来，在 `Error::ProviderStatus` 的 body 前面加一句
结论——两者处置完全不同（换模型 / 等额度），原文里一个字也看不出来。用例
`plan_limit_hint_classifies_plan_errors`。

未做（有意）：DSD（`d` 之外的 WebCrypto `ext` / `key_ops` 无关，因为 prux 自己序列化 JWK）。

#### 2.4 🆕 codemode 脚本可以用成员形式写命名空间工具

pi：`tools.mcp__radius.members_list()` 与 `tools.mcp.radius.members_list()` 等价于
`tools.mcp__radius__members_list()`；命名空间不列进 `tools` / `ALL_TOOLS`；写错成员报错时列出该
命名空间的成员，把命名空间当函数调（`tools.mcp__radius({...})`）报错时给出正确写法。

prux 原状：`glue.js` 的 `toolsProxy` 是扁平 Proxy，命名空间只作为工具名的前缀存活。

**已落码**：`glue.js` 新增 `namespaceOf(prefix)`，`tools` 的 Proxy `get` 先查真名，
再下钻命名空间（`a__b.c()` 与 `a.b.c()` 都归到 `a__b__c()`）；命名空间是一个冻结的空函数，
不列进 `ALL_TOOLS`，被当函数调时抛 `is a namespace, not a tool: call one of its tools, …`。
`guard` 新增两个可选参数：`resolve`（成员不存在时下钻）与 `called`（apply trap）。
用例 `namespace_tools_accept_member_form`。

#### 2.5 ❌ 无消费者：prux 没有模糊打分选模型的路径

pi 把它加在 `@earendil-works/pi-tui` 的 fuzzy 排序上，用途就是把 `rank` 小的模型在同分里提前。

prux：`/model` 面板的过滤是 `contains`（`modes/tui/panel.rs:243`），`--model` 走
`core/model_scope.rs` 的包含匹配；`utils/fuzzy.rs` 只服务命令 / 文件 / 设置，不碰模型。
加 `getPenalty` 就是一个没人传的参数。rank 的效果已折进 `fuzzy_single_match` 的排序（2.2）。

---

## 三、移除与破坏性变更

#### 3.1 ✅ `codemode.inlineBudget` 默认值 3000 → 0

这是 2.1 的一部分，但它是**对已有用户可见的默认值变更**：默认状态下模型不再在工具描述里看到
声明，必须写脚本调 `api()` 才看得到。

**已落码**：`description.rs` 的 `DEFAULT_INLINE_BUDGET` 改成 `0`，`config.rs` 的档位表保持
`none=0` 可用（面板默认值随之显示 `none`）。已在 `codemode.json` 里显式设过 `inlineBudget`
的用户不受影响（文件覆盖缺省）。`assets/docs/extensions/codemode.md` 与 changelog 已写明
「默认一个声明也不内联，签名用 `await api(...)` 现查」，并给出恢复内联的办法。

#### 3.2 ❌ chord 的插件布局 / 链接协议 v5 / `clearStaleLock` 删除 / `processLock` 在 AIX+SunOS 抛错

prux 没有 chord（协作/链接协议）这一层，也没有进程锁 API。结构性不适用。

#### 3.3 ❌ `Transport.close` 返回 `void | Promise<void>`、`SshTarget.identityAgent` / `controlPath`、
`SshConnectOptions.binary` 可为函数、X25519MLKEM768

pi-env 包（`pi-env agent` 守护进程 + 受控 ssh 通道）在 prux 没有对应实现：prux 的
`extensions/ssh_remote.rs` 是**自己起系统 `ssh` 命令**做远程工具族与端口隧道，不走 `pi-env` 守护进程，
也没有「应用自己持有的 control socket / identity agent」这类概念。除一个例外值得记一笔：
pi 把 `ssh` 的 host-key 信任收窄到应用自己的 known-hosts（`KnownHostsCommand none` /
`VerifyHostKeyDNS no` / `UpdateHostKeys no`）——prux 的 `ssh` 调用点如果依赖用户的
`~/.ssh/config` 与 `known_hosts`，语义就是另一套，**属于产品选择而非 bug**，不跟。

---

## 四、结构性不适用（prux 无对应实现）

| 上游包 | 本轮条目 | 说明 |
|---|---|---|
| `durable` | `discoveryCatalog`、`pi.live` v4 的 `retry.from`、只发变化的提示段/工具（`getToolStateChanges`） | prux 没有 Durable 运行时；「只发变化」那套是中间层优化，prux 每轮重建提示 |
| `chord` | 全部（插件布局、brand 类型、`BuildMemo`、hold `follow`、链接协议 v5） | 无协作/链接层 |
| `env` | 全部（守护进程、ssh 控制、混合 PQ 密钥交换） | 见 3.3 |
| `ai` / `coding-agent` | Bedrock 自定义 `fetch`、llama.cpp 的模型目录与 `LLAMA_BASE_URL` 空列表、`pi update` 的 `autoload: false` 项目副本 | prux 没有 Bedrock 适配器、没有 llama.cpp provider、没有包安装面 |
| `schema` / `telemetry` / `agent` | 只有版本标题 | 无条目 |
| `mcp` 库层 | `createMcpResultSchema()` 把内容块 schema 命名为 `McpContent` | prux 的声明渲染在 `extensions/codemode/declarations.rs` 里自己拼，没有跨包去重问题；**但若做 2.1，注意别把同一段 schema 在每个命名空间里重复渲染一次** |

---

## 附录：逐条索引（1.9.0 全部条目 → 本文归属）

| 上游条目 | 归属 |
|---|---|
| ai：`rank` / `label` 模型字段 | 2.2 ✅ |
| ai：Google AI Ultra provider + `google-interactions` | 2.3 ✅ |
| ai：OAuth `signedInLabel` | 2.3 ✅ |
| ai：Bedrock 自定义 `fetch` 流 | 第四节 |
| tui：`fuzzyFilter` 的 `getPenalty` | 2.5 ❌（无消费者） |
| codemode：`discovery`（`discover` / `api` / `CODEMODE_DESCRIPTION` / `codemodeSection` / `searchCatalog`） | 2.1 ✅ |
| codemode：`describeToolOutput` / `offeredToolsLine` 搬家 | 2.1 ✅（实现细节） |
| codemode：命名空间成员写法 | 2.4 ✅ |
| codemode：大小写/标点不同的成员名 | 1.10 ✅ |
| codemode：不存在的工具指向 `api()` / `ALL_TOOLS` | 2.1 ✅ |
| codemode：遮蔽全局的报错 | 1.11 ✅（做 2.1 时一并处理） |
| coding-agent：`/login google-ai-ultra` | 2.3 ✅ |
| coding-agent：codemode `api()` + 提示段 + 描述瘦身 | 2.1 ✅ |
| coding-agent：`/model` 的 rank/label 排序与搜索 | 2.2 ✅ |
| coding-agent：`pi.getAllTools()` 报 `outputSchema` | 第四节（prux 无扩展 `getAllTools` 宿主 API；唯一消费者 codemode 已经读 `output_schema`，见 `codemode.rs:346`） |
| coding-agent：`searchTools(namespace)` 排序 | 1.9 ✅ |
| coding-agent：MCP 参数名被 provider 拒 | 1.5 ❌ |
| coding-agent：llama.cpp 空列表 / 标签 | 第四节 |
| coding-agent：`ProviderModelConfig` 类型漏字段 | 1.6 ✅ |
| coding-agent：`keybindings.json` 静默忽略 | 1.1 ✅ |
| coding-agent：`pi update` 项目副本 | 1.7 ❌ |
| coding-agent：stdio MCP 残留下游进程 | 1.2 ✅ |
| coding-agent：MCP OAuth 回调非 URL 目标 | 1.3 ✅ |
| mcp：`isMcpInputSchemaDeclarable` | 1.5 ❌ |
| mcp：`createMcpResultSchema()` 命名为 `McpContent` | 第四节 |
| mcp：`mcpServerSummary()` 跳过冒号标题行 | 1.4 ✅ |
| mcp：`StdioTransport` 终止进程组 | 1.2 ✅ |
| mcp：`OAuthCallbackServer` 回 400 | 1.3 ✅ |
| durable / chord / env / schema / telemetry / agent | 第四节（durable 的 codemode 条目等价于 2.1） |
