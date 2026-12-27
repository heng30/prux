# Prux 迁移指南：pi 1.11.0 → 1.12.0

> **来源**：pi 仓库 tag `v1.11.0` → `v1.12.0`，各包 `packages/*/CHANGELOG.md` 中
> `[1.12.0] - 2026-12-25` 的全部条目。有实质条目：`ai`（新增 2 / 变更 1）、
> `coding-agent`（变更 2 / 修复 2）、`durable`（新增 2 / 变更 1 / 修复 2）、`env`（新增 1 / 变更 1 / 修复 3）、
> `chord`（破坏性 3 / 新增 4 / 修复 2 / 移除 2）；`agent` / `codemode` / `mcp` / `schema` / `telemetry` / `tui`
> 本轮只有版本标题，无条目。
>
> **prux 基线**：当前代码行为对应 pi 1.11.0。工作区已把 `Cargo.toml`、`migrations/sync.md`
> 与 `assets/models/**` 升/同步到 1.12.0；`assets/changelog/v1.12.0.md` 已补上本轮修复条目。
> **本轮修复**：1.1 / 1.2 / 1.3 / 1.4 已落码（见各条末尾的「已修」说明）；
> 2.1 / 2.2 / 2.3 已实现（见各条末尾的「已实现」说明）。
>
> **收录规则**：只收录 ① prux 已实现功能的 bug 修复/行为变更 ② 1.11.0→1.12.0 首次出现的能力。
> prux 没有且在 1.11.0 之前就存在的 pi 能力（Radius、chord、pi-env 守护进程、Durable 运行时、
> npm 包安装面等）不逐条列，统一归入第四节。

**状态标记**：🔧 应修/应移植　⚠️ 需核对现状（可能已有等价实现或需实测）　✅ 已满足/无此问题
❌ 结构性不适用（prux 无对应实现）　🆕 本区间新增的候选移植项

| 分组 | 条目 | 数量 |
|---|---|---|
| Bug 修复与行为变更 | 1.1–1.7 | 7 |
| 新增能力 | 2.1–2.3 | 3 |
| 移除与破坏性变更 | 3.1–3.2 | 2 |
| 结构性不适用 | 第四节 | 5 组 |

---

## 一、Bug 修复与行为变更（prux 已有功能）

### A. Google AI Ultra 计划登录与错误提示

#### 1.1 ✅ 登录失效 / 请在计划端签到错误不再提 `/login` 命令

pi 1.12.0：

- `ai` `oauth/google-ai-ultra.ts` 的 `SIGN_IN_AGAIN`：
  `Your Google AI Ultra plan sign-in is no longer valid. Run /login to sign in again.`
  → `Your Google AI Ultra plan sign-in is no longer valid. Please sign in again.`
- `ai` `api/google-interactions-errors.ts` 的 `SIGN_IN_AGAIN`：
  `Run /login to sign in again.` → `Please sign in again.`（401、以及 403
  `ACCESS_TOKEN_SCOPE_INSUFFICIENT` 两类错误附加这句提示）。
- `coding-agent` CHANGELOG 同步记一条：Google AI Ultra 过期与签到错误改为 `Please sign in again`。

prux 现状：

- `src/core/oauth/google_ai_ultra.rs:305-306` 的 `SIGN_IN_AGAIN` 仍是旧文案
  `... Run /login to sign in again.`（刷新失败的两条终态 `invalid_grant` / `unauthorized_client`
  和 `DpopKey` 缺失都复用它）。
- `src/core/provider/interactions.rs:47-59` 的 `plan_limit_hint()` 只在 429 上补
  「模型不在计划内 / 额度用尽」前缀；对 401、403（`ACCESS_TOKEN_SCOPE_INSUFFICIENT`）**没有**
  附加登录提示（原样返回 Google 响应体）。这是 1.12 之前就存在的对齐缺口，本轮修文案时一并核对。
- `Try signing in again.`（scope 未授予，`google_ai_ultra.rs:385`）pi 保持未改。

移植口径：改 `SIGN_IN_AGAIN` 文案；`interactions.rs` 如需补齐 401/403 的
`Please sign in again.` 提示，加在 `plan_limit_hint` 同一处（只对 401 与 403 insufficient
scopes 生效，保留 429 现有分类）。同步改单测/文案断言。

**已修**：`google_ai_ultra.rs` 的 `SIGN_IN_AGAIN` 改为 `Please sign in again.`；
`interactions.rs` 的 `plan_limit_hint` 对 401 与 403 `ACCESS_TOKEN_SCOPE_INSUFFICIENT` /
`insufficient authentication scopes` 返回 `Please sign in again.`，并补单测。

#### 1.2 ✅ 粘贴回调地址的解析统一为共享逻辑（含 `error` 参数）

pi 1.12.0：`ai` `oauth/google-ai-ultra.ts` 手动粘贴分支改用共享的
`authorizationCodeFromRedirect(address, "Google AI Ultra plan", state)`：
校验 `state`、有 `error` 时抛
`Google AI Ultra plan authorization failed: <error_description 或 error>`、缺 `code` 抛
`Missing authorization code`；非 URL 抛 `Expected the full address from the browser's address bar`。

prux 现状：

- 没有共享 `authorizationCodeFromRedirect`；通用解析在 `src/core/oauth.rs:449`
  `parse_authorization_input()`，URL 只取 `code` / `state` / `client_id`，**完全忽略 `error` /
  `error_description`**（带 `error=access_denied` 的回调 URL 会落到「没有 code」分支）。
- state 校验在 `src/modes/tui/oauth_flow.rs:394-398` 与 `src/cli/auth_login.rs:361-365` 各自做
  （`OAuth state mismatch` / `OAuth state mismatch.`），与 pi 的 `State mismatch` 文案不同。
- `google_ai_ultra.rs` 自己也绑 loopback 回调，失败时退化为粘贴 URL（`start_authorize_flow`
  bind 失败时 `server=None`），走同一套 `parse_authorization_input`。

移植口径：在 `parse_authorization_input` 的 URL 分支读取 `error` / `error_description`，
把 provider 名与 state 校验收进共享逻辑（或至少上调错误），让 TUI / CLI / Google AI Ultra
不再各自拼。保持 prux 其它 provider（anthropic/openai/openrouter）现有输入形态兼容。

**已修**：`AuthorizationInput` 新增 `error` / `error_description`，URL 与 query 串均解析；
新增共享 `validate_authorization_input` 统一处理 `State mismatch`、`{provider} authorization
failed: <detail>`、`Missing authorization code`，TUI / GUI / CLI 全部改走它（TUI 对授权错误
直接取消登录，其余输入错误保留原提示重试行为）。补解析与校验单测。

### B. 工具与压缩

#### 1.3 ✅ bash 超时文案的 shell 退出时间与计时起点（#11613）

pi 1.12.0（coding-agent）：shell 的计时与 deadline 从 `spawn()` 返回后开始，且不把
`spawn()` 的工作算进去（此前 `startedAt` 放在后续 setup 之后，导致慢 setup 时 shell 已退出
但报告 `exited with code 3 after 0 seconds`）；超时回调的 timeout 剩余量用
`timeoutMs - (now - startedAt)`。

prux 现状：`src/core/tools/bash.rs:576-591` 已有同一文案
`Command timed out after N seconds. The shell exited with code X after Y seconds, but background
processes it started kept writing output until the timeout.`，并有回归测试
`bash_timeout_reports_shell_exit_when_pipes_stay_open`（`bash.rs:1154`）。计时起点在
`bash.rs:443` 的 `started_at`（`cmd.spawn()` 之前），deadline 由 `started_at + timeout` 计算，
setup 不会推后起点；唯一差别是 `spawn()` 自身耗时被计入（pi 明确不计）。
**已修**：`started_at` 已移到 `spawn()` 成功返回后，严格对齐 pi。

#### 1.4 ✅ `powershell` 工具超时文案与计时未跟上 bash

pi 1.12.0（durable）：`bash` 与 `powershell` 超时且 shell 已退出、只剩后台进程写输出时，
都会补上 shell 退出码与运行时间（同 #11613）；`ExecutionError.exited = { exitCode, afterMs }`
承载同样的信息。

prux 现状：`src/core/tools/powershell.rs:172-215` 超时只输出
`Command timed out after N seconds`，不记录 `shell_exit`，也不区分「shell 已退出、管道仍被
后台进程占用」；`started_at` 在 `powershell.rs:134`（spawn 之后）但 timeout 只包住
`child.wait()`，且随后 `collect.await` 不受 deadline 约束。这是 pi 旧实现就有的问题，
本轮随 bash 一起补。

移植口径：比照 `bash.rs` 的 `shell_exit` 记录与文案，用统一的 deadline 覆盖 wait 与输出
收集读完；保留 prux 的 `hide_console()` 与 `POWERSHELL_TELEMETRY_OPTOUT` 逻辑。

**已修**：`powershell.rs` 改为与 bash 相同的 `started_at + deadline` 结构，deadline 同时约束
`child.wait()` 与输出收集；超时时 `kill_process_tree` 并补上 shell 提前退出时的退出码/耗时
文案，输出拼接改用共享 `append_status`。本机无 `pwsh`，powershell 超时分支未做实测。

#### 1.5 ⚠️ `bash` / `powershell` 的 `structuredOutput` 输出上限与 `truncated` 语义

pi 1.12.0（durable）：面向程序化调用方（codemode / 其它工具）的 `structuredOutput.output`
最多 1 MiB（或工具自己的 `maxBytes` 更高时取其高），超出时保留首尾并插入省略标记；
`truncated` 表示该值本身是否有省略（不再复用模型侧保留尾部的截断标志）；
wrapper 若改写了 `api.output` 必须把 `api.outputWindow` 置 `undefined`。

prux 现状：`bash.rs:42` `STRUCTURED_OUTPUT_MAX_BYTES = 1024 * 1024`，`BashOutputCollector::read_full_output`
（`bash.rs:778-801`）读完整日志、超限取首尾各半并插入 `[... N bytes omitted ...]`；
`BashStructuredOutput.truncated` 正是 `over_limit`。`powershell.rs:232-245` 复用同一常量与
`read_full_output`。prux 没有可配置的 `maxBytes`（模型侧固定 `DEFAULT_MAX_BYTES` 50KB），
所以「1 MiB 或更高 maxBytes」恒等于 1 MiB，无需处理 `outputWindow` 变换。✅ 等价已满足。
注意 prux 的 `structured` 仅在拿到 `exit_code` 时生成（超时/取消/启动失败为 `None`），
pi durable 的超时是抛错不产出 structuredOutput，口径一致。

#### 1.6 ✅ 压缩摘要请求不再按 `0.8 * reserveTokens` 封顶（#13546）

pi 1.12.0（durable）：`SummaryRequest` 去掉 `maxTokens` 字段，压缩摘要请求不传
`maxTokens`（此前封顶 `0.8 * reserveTokens`，默认 13,107，high/max 思考级别下被 thinking
吃光导致 `Summarization hit the token limit` 且后续每轮都失败）；改为 provider 按模型输出
上限与请求上下文自行定输出额度，`reserveTokens` 只决定何时开始压缩。

prux 现状：`src/core/agent_session.rs:1698-1706` 已用
`limit_model.max_tokens.filter(|m| *m > 0)` 作为摘要输出上限（注释写明 `reserveTokens` 只决定
压缩时机），branch summary 同口径（`agent_session.rs:4791` `branch_summary_max_tokens`）。
无 `0.8 * reserveTokens` 封顶。✅ 已满足。
（若日后 provider 侧实现 pi 的「按上下文动态定输出额度」，这里可改为传 `None`，目前等价。）

#### 1.7 ✅ 版本区间解析 ReDoS（semver 7.8.6）

pi 1.12.0（coding-agent）：`semver` 升到 7.8.6 修 GHSA-rfgr-cjwv-66j6。
prux 是 Rust 实现，无版本区间解析与 JS `semver` 依赖（`Cargo.lock` 里的 `semver` 是
Rust crate 传递依赖，用途不同）。✅ 无此问题，无动作。

---

## 二、新增能力（1.11.0 → 1.12.0 首次出现）

#### 2.1 ✅ `providers/preferred`：provider 列表的优先排序与 `isPreferredProvider`

pi 1.12.0（ai Added）：新增 `@earendil-works/pi-ai/providers/preferred`，导出
`PREFERRED_PROVIDER_IDS = ["radius", "openrouter"]`、`isPreferredProvider()`、
`compareProviders()`（优选的 partner 按顺序排最前，其余按显示名 `localeCompare` 排序）。
该排序行为在 1.11 的 coding-agent 内部已存在，本轮只是搬到 pi-ai 导出，供 `/login` 认证
选择器与 `/logout` 列表使用，并给优选 provider 行加品牌标记/动画。

prux 现状：`src/core/login_registry.rs:34` 的 `LOGIN_PROVIDERS` 是静态注册顺序，
`api_key_provider_ids()` / `oauth_provider_ids()` 按数组顺序过滤；`/login` 面板
（`src/modes/tui/handlers/auth.rs:51-108`）原样展示，没有「openrouter 优先、其余按名排序」，
也没有优选标记。Radius 不在 `SUPPORTED_PROVIDERS` / `LOGIN_PROVIDERS` 中。
🆕/⚠️ 若要跟随：在 `login_registry` 增加 `PREFERRED_PROVIDER_IDS = ["openrouter"]` 排序，
对 `api_key_provider_ids()` / `oauth_provider_ids()` 的展示顺序排序（`/model` 面板如也列
provider 可复用同一比较器）；Radius 保持不做。

**已实现**：`login_registry.rs` 新增 `PREFERRED_PROVIDER_IDS` 与 `compare_providers()`（优选按序在前，
其余按展示名忽略大小写排序），`api_key_provider_ids()` / `oauth_provider_ids()` 与 TUI `/logout`
列表均按其排序；Radius 仍未加入。

#### 2.2 ✅ device-code 登录事件新增 `verificationUriComplete`

pi 1.12.0（ai Added）：`AuthEvent` 的 `device_code` 事件新增可选 `verificationUriComplete`：
把码拼进地址的完整链接，供链接或二维码使用；目前由 Radius 的设备授权响应设置。

prux 现状：`src/core/oauth/xai.rs:80-90` 已解析 RFC 8628 的 `verification_uri_complete` 并
直接写进 `verification_uri`（码已内置）；`copilot.rs:227-237` 只读 `verification_uri`；
prux 的 device-code 信息结构与展示只有 `verification_uri` / `user_code`，没有独立字段。
Radius 不在 prux。⚠️ 无 Radius 时仅剩「copilot 若返回 complete URL 是否使用」的实际影响
（GitHub 设备流通常不返回）；可低优先级处理，不建议为它引入新 UI 字段。

**已实现**：`DeviceInfo` / `DeviceFlow` 新增独立可选字段 `verification_uri_complete`，
xAI / Kimi / Copilot 解析并保留；CLI、TUI、GUI 开浏览器（含 TUI 确认/点击）优先打开完整链接，
界面展示仍用 `verification_uri` + `user_code`，未新增 UI 字段。

#### 2.3 ✅ `ToolExecutionApi.caller`：模型调用可跳过只为程序准备的 `structuredOutput` 开销

pi 1.12.0（durable Added）：工具调用带 `caller: "model" | "tools"`，工具可只在程序
（codemode 脚本 / 其它嵌套调用）读取时计算昂贵的 `structuredOutput`；模型侧结果不读它。

prux 现状：没有 `ToolExecutionApi`，`src/core/agent_session.rs:842` 把每次工具结果的
`structured_content` 并入 `details.structuredContent`（模型与程序同形）；`bash.rs:596` /
`powershell.rs:232` 无论调用方是谁都会调用 `read_full_output`（可能读 1 MiB 完整日志文件）。
🆕 收益仅在超大输出时省一次文件读；如要跟，按调用方（模型直调 vs codemode/嵌套调用）决定
是否填充 `structured_content` 即可，无需复刻 durable 的 API 命名。

**已实现**：新增 `tools::index::ToolCaller`（`Model` / `Tools`）。`Agent::execute_builtin_tool`
按调用方透传：模型直调 `bash` / `powershell` 传 `Model`，不再调用 `read_full_output`
构建 `structured_content`；`codemode` 与其它嵌套调用（`run_nested_tool`）传 `Tools`，行为不变。

---

## 三、移除与破坏性变更

#### 3.1 ❌ `chord` 移除 app kit（`@earendil-works/chord/app` 与 `/app/files`）

pi 1.12.0（chord Removed）：移除 `startServer`、`startWorker`、sign-ins、owner link、设备配对、
邀请、用户、临时登录、按地址导出/导入，以及 `Files` / `FilesFolder` / `filesFacet` /
`copyFiles` / `privateDirectory` / `privateStore`；应用需自行用 Chord 组件接线。
同轮还有 `flushDir` 从 `app/files` 移到 `@earendil-works/chord/files`。
prux 没有 chord，❌ 无动作。

#### 3.2 ❌ `chord` 移除 workers 组件及模块路径调整

pi 1.12.0（chord Breaking/Removed）：移除 `createWorkers`、`workerMain` 及其类型；
`@earendil-works/chord/workers/child` → `@earendil-works/chord/workers`（`processLock`、
`processLockState`、错误/重载上报等）；`BuildMemo` 只保留 base bundles（移除 `workerBase`）。
prux 没有 chord，❌ 无动作。

---

## 四、结构性不适用（prux 无对应实现，且非 1.12 新增）

| 上游包 | 本轮条目 | 说明 |
|---|---|---|
| `coding-agent` / `ai` | Radius：MCP 安装提示文案（`using the <provider> login`、交互提示改「Configure the ... MCP ...」并 reload 后显示状态）、`verificationUriComplete` 由 Radius 设置、Radius OAuth 新增 `product` / 网关字段等 | prux 无 Radius provider（仅 `radius` 不在 `SUPPORTED_PROVIDERS`）；2.2 的通用字段见第二节 |
| `ai` | TS 包导出面：`providers/preferred` 的子路径导出（行为见 2.1）、OAuth 页面共享样式 `oauthPageHtml` 等 | prux 无 TS 扩展包 API，行为对齐归入第二节 |
| `ai` / `coding-agent` | `google-interactions-errors.ts` 的 401/403 计划错误提示链路 | 见 1.1：prux 只有 429 分类提示，无完整 401/403 提示表；需补齐时按 1.1 落 |
| `durable` / `env` | `ExecutionError.exited`（超时但进程已在 deadline 前退出时带 `{exitCode, afterMs}`）、`NodeExecutionEnv` / `RemoteExecutionEnv` / `DaemonCommandsExecutionEnv`、`SummaryRequest` 字段删除、`env`：macOS Pi Roam 启动、Windows daemon/ssh 隐藏控制台、macOS kept terminal TMPDIR 回退、`RemoteExecutionEnv.writeFile` 512 KiB 分阶段写 | prux 无 Durable 运行时与 pi-env 守护进程/远程执行环境；prux 的 `ssh_remote` 是独立直连实现，不涉及上述 daemon/staged-write。工具侧可观察部分已归入 1.3–1.6、2.3 |
| `chord` | 3.1 / 3.2 的移除与模块迁移，以及 `plugins.acceptInstall`、`packageHashOf`、`buildFailure`、`watchStore.subscribe`、discovery `node_modules` 修复、`dirty` 误报修复 | prux 无 chord；无动作 |

---

## 附录：1.12.0 上游条目 → 本文归属速查

| 上游条目（1.12.0） | 归属 |
|---|---|
| `ai`：Google AI Ultra 登录错误文案 `Please sign in again` | 1.1 🔧 |
| `ai`：Google AI Ultra 粘贴地址改用 `authorizationCodeFromRedirect` | 1.2 ⚠️ |
| `ai`：`providers/preferred`（`PREFERRED_PROVIDER_IDS` / `isPreferredProvider` / `compareProviders`） | 2.1 ✅ |
| `ai`：device_code 事件 `verificationUriComplete` | 2.2 ✅ |
| `coding-agent`：Google AI Ultra 过期/签到错误文案 | 1.1 🔧 |
| `coding-agent`：Radius MCP 安装描述 | 四节 ❌ |
| `coding-agent`：semver 7.8.6 ReDoS | 1.7 ✅ |
| `coding-agent`：bash 超时计时从 `spawn()` 返回起算 | 1.3 ✅（prux 已实现，计时含 `spawn()` 耗时，可选微调） |
| `durable`：`ExecutionError.exited` | 四节 ❌（prux 超时文案侧见 1.3/1.4） |
| `durable`：`ToolExecutionApi.caller` | 2.3 ✅ |
| `durable`：bash/powershell `structuredOutput` 至多 1 MiB 或更高 `maxBytes`、`truncated` 语义 | 1.5 ⚠️（prux 已等价，恒为 1 MiB） |
| `durable`：bash/powershell 超时补 shell 退出码与耗时 | 1.3 ✅ / 1.4 🔧（powershell 未做） |
| `durable`：压缩摘要请求去掉 `maxTokens` 封顶 | 1.6 ✅ |
| `env`：timeout/aborted 带 `exitCode`/`exitedAfterMs`、macOS Pi Roam、Windows 无控制台、TMPDIR、writeFile 分阶段写 | 四节 ❌ |
| `chord`：Breaking 3 / Added 4 / Fixed 2 / Removed 2 | 三、3.1–3.2 ❌ / 四节 ❌ |
| `agent` / `codemode` / `mcp` / `schema` / `telemetry` / `tui` | 仅版本标题，无条目 |
