# Prux 迁移指南：pi 1.10.0 → 1.11.0

> **来源**：pi 仓库 tag `v1.10.0` → `v1.11.0`，`packages/*/CHANGELOG.md` 中 `[1.11.0] - 2026-12-21`
> 的全部条目。有实质条目：coding-agent、ai、agent、tui、codemode、mcp；
> chord / durable / env 的 1.11.0 破坏性变更与 schema / telemetry 的版本标题见第四节。
>
> **prux 基线**：当前代码对应 pi 1.10.0。工作区已把 `Cargo.toml`、`migrations/sync.md`、
> `migrations/migration-prompt.md` 的版本号改到 **1.11.0**，并已运行 `make sync-models`
> 把 `assets/models/**` 同步到 1.11.0（46 个文件，新增 Claude Opus/Sonnet 5.6、
> Gemini Helium 等）；`assets/changelog/v1.11.0.md` 还没有（`cargo` 编译会因缺该文件失败）。
> 动手前先补该 changelog。
>
> **收录规则**：沿用前几轮口径——只收录 ① prux 已实现功能的 bug 修复/行为变更
> ② 1.10.0→1.11.0 首次出现的能力（含依赖 prux 尚未实现的 provider 的新条目，按结构不适用归口）。
> prux 本来没有、且 1.9.0 之前就存在的 pi 能力（Radius 会员体系本体、Bedrock、llama.cpp provider、
> chord / pi-env / Durable / schema / telemetry、npm 包安装面）不逐条列，只在第四节汇总。

**状态标记**：🔧 应改/应移植　⚠️ 需核对现状（可能已有等价实现或需实测）　🆕 1.11 新增待评估
✅ 已满足/无此问题　❌ 结构性不适用（prux 无对应实现）

| 分组 | 条目 | 数量 |
|---|---|---|
| Bug 修复与行为变更（A 模型协议与认证 / B 工具层 / C TUI 与交互 / D codemode） | 1.1–1.19 | 19 |
| 新增能力 | 2.1–2.6 | 6 |
| 移除与破坏性变更 | 3.1–3.3 | 3 |
| 结构性不适用 | 第四节 | 6 组 |

**建议优先级**：

1. **P0（会影响可用性/正确性）**：数据面同步 + changelog 建文件、1.9 工具路径与 `@` 补全
   （去掉破坏性 Unicode 空格归一与 `@` 剥离）、1.11 `read` 图片结果带文件名、1.10 Gemini
   `compat` 开关、1.12 Windows shell 查找缓存与 `POWERSHELL_TELEMETRY_OPTOUT`、
   1.17–1.19 渲染/编辑器长文本与状态刷新（按需）。
2. **P1（行为对齐）**：1.1/1.2 Claude 5.6 与 Gemini strict/schema 重试、1.8/1.9 模型目录刷新竞态、
   1.13 codemode 直调错误、1.14 思考级别文案、1.15 压缩提示框、1.16 Markdown 文件链接与
   `showLinkUrls`、1.7 OAuth 退出等待复核。
3. **P2（新增候选）**：2.1–2.6。Radius 相关（2.4、2.5 的 Radius 部分）与 `ai` 的 TS 包 API
   新增均无 Rust 对应面，只记录不实现。

---

## 一、Bug 修复与行为变更（prux 已有功能）

### A. 模型协议与认证

#### 1.1 🔧 Gemini 无版本号模型的 thinking 档位 / tool call id / strict 工具：应读目录 compat，不再只猜 model id

pi 1.11.0 修复：`gemini-helium`、`gemini-pro-latest`、`gemini-robotics-er-2-preview` 等无版本号
Gemini 被当成 token budget 模型，未发 tool call id、未开 strict；`gemini-flash-latest` /
`gemini-flash-lite-latest` 的档位与价格也错（数据面修正）。新增
`compat.thinkingConfig`（`"level"` / `"budget"`）、`compat.requiresToolCallId`、
`compat.supportsStrictMode` 给 `google-generative-ai` / `google-vertex` 模型。

prux 现状：

- `src/core/provider/google.rs:92` `requires_tool_call_id()` 只按 model id 正则猜（`gemini-3+`，
  另有 `claude-*` / `gpt-oss-*` 特判）；`:101` `uses_validated_tools()` 只读
  `supports_strict_mode` 再回退版本猜想；`:115` `uses_google_thinking_level()` 也是 id 正则
  （含 `gemini-flash-latest` / `gemini-flash-lite-latest` / Gemma 4）。三个开关都不读新 compat
  字段。
- `ModelEntry` / `ModelConfig` 没有 `requires_tool_call_id`、`thinking_config` 概念
  （只有 `thinking_token_budget_field`，是 chat 系预算字段，不是 google 的
  `thinkingConfig` 形态）。

移植口径：解析 `compat.thinkingConfig`（`"level"` → 离散档位，`"budget"` → `thinkingBudget`）、
`compat.requiresToolCallId`、`compat.supportsStrictMode` 进 `ModelEntry`/`ModelConfig`，
`google.rs` 三个判定改为「compat 显式值优先，缺失才走现有版本启发式」。同时跑
`make sync-models` 拿到 `gemini-helium` 与修正后的 `gemini-flash-latest` 数据（阿里/小米等
目录条目也会一起更新，注意目录测试的固定模型名）。`google-vertex` 本身在 prux 的
`SUPPORTED_PROVIDERS` 外，只做 google。

#### 1.2 🔧 Claude Opus/Sonnet 5.6 strict schema 被拒与 `schema_enforcement_failed` stop reason

pi 1.11.0 修复两半：

1. Claude 5.6 拒绝含 JSON Schema 之外关键字（如 OpenAPI `nullable`）的 strict 工具 schema
   → Anthropic/Bedrock 适配器改发 non-strict 并重试；
2. `stop_reason = schema_enforcement_failed` 此前落到「Unhandled stop reason」，
   改为可重试错误，并从下一请求起把这些 `strict: "prefer"` 工具按 non-strict 发送。

prux 现状：

- `src/core/provider/anthropic.rs:699` `convert_anthropic_tools()` 只留
  `properties` / `required` 与 `$defs` 等根键，**从不发送 strict 标记**，所以第一半
  （strict schema 被拒）目前不会被 prux 自己触发；但 adopt 1.11 的 strict 能力时
  必须带 `schema_is_strict_safe()` 逐工具降级（`src/core/provider.rs:116` 已有该判定）。
- `src/core/provider/anthropic.rs:849` `map_anthropic_stop_reason()` 对未知原因直接返回
  `Err("Anthropic unhandled stop reason: …")`，没有 `schema_enforcement_failed` 分支，
  也不带「本会话后续工具改 non-strict」的状态。completions/responses 的 stop reason
  映射同样需对照检查。

移植口径：把 `schema_enforcement_failed` 归到可重试错误（retryable + 错误文案说明），
记录本会话该模型改 non-strict 的标记；Anthropic 工具转换支持 strict 时按
`schema_is_strict_safe` 逐工具选择。新增模型数据见 2.2。

#### 1.3 ⚠️ OAuth：`ModelRuntime.dispose` 与退出时刷新落盘、`checkAuth` 不得刷新

pi 1.11.0 做了三件事：

1. 新增 `ModelRuntime.dispose()`：停止该 runtime 的目录刷新与认证解析，等已开始的凭据写盘
   完成；`AgentSessionRuntime` 在替换会话时调用；
2. 修复 `/new`、`/resume`、`/fork`、RPC `new_session` 后退出时，旧 runtime 的 OAuth 刷新
   尚未写完导致登录丢失（此前只等当前会话的凭据写盘）；
3. 修复 `Models.checkAuth()` / `getAvailable()` 会刷新过期 OAuth token（检查认证不得触发刷新）。

prux 现状：

- prux 没有 `ModelRuntime` / `AgentSessionRuntime` 对象；OAuth 刷新是全局的：
  `src/core/auth.rs:642` `ensure_oauth_valid()` 把刷新丢到独立 task，用进程级
  `OAUTH_REFRESH_INFLIGHT` 计数；`:732` `flush_oauth_refreshes()` 等**全部**在途刷新，
  TUI（`modes/tui.rs:517`）、GUI（`modes/gui.rs:168`）、RPC（`extensions/rpc/server.rs:231`）、
  ACP（`extensions/acp/server.rs:114`）退出时都已调用。**第 2 条基本已满足**。
- 第 1 条的「替换会话后启动新刷新」在 prux 无 per-session runtime：`/new` 等不会取消全局刷新，
  也不会启动第二套刷新器。🆕 只需核对会话切换时是否有新的 `ensure_oauth_valid` 晚于退出等待
  启动（当前退出流程会先停事件循环；如实测有窗口，在 `flush` 前加禁止新刷新的原子flag即可）。
- 第 3 条：prux `cli/auth_command.rs:395` `check_provider_auth()` 的 `auth check` 默认
  **会**刷新过期 OAuth（`--no-refresh` 可关），这是 prux 已写进帮助文案的显式命令行为；
  模型列表（`model_resolver.rs`）只用同步密钥解析，不走 `ensure_oauth_valid`。需要分清：
  若目标是「所有仅检查/列模型的路径绝不触发刷新」，当前已满足；`auth check` 保持现状或
  改为默认不刷新需另作产品决定，别顺手改掉已文档化的 `--no-refresh` 语义。

移植口径：无结构改动；核对会话切换 + 退出竞态，必要时把全局刷新开关在退出开始时置为
「禁止新刷新」，不要强行仿造 TS 的 `ModelRuntime.dispose` 接口。

#### 1.4 ⚠️ `models.json` 覆盖 headers 的优先级

pi 1.11.0 修复：`models.json` 的 `modelOverrides.headers` 输给扩展模型定义上的同名 header，
尽管覆盖元数据应优先；现在覆盖 headers 最后应用。

prux 现状：`src/core/provider.rs:885` `provider_extra_headers()` 顺序是
身份头 → 目录 `provider_headers` → 会话亲和头 → opencode 会话头 → `models.json`
`configured_request_headers()` → `authHeader`；`model_config.rs:383` 的
`configured_request_headers()` 内部顺序是 provider 级 headers → `modelOverrides.headers`
→ `models` 条目自身 headers（后者覆盖前者）。

差异：prux 没有扩展模型定义上的 headers 通道（扩展虚拟模型定义不参与
`provider_headers` 的合并视图），所以上游那条具体 bug 无对应面；但 `models.json` 内
「overrides 对 models 条目」的优先级与「override metadata wins」相反。建议核对：
若 `models` 里声明的模型只是 base 定义、`modelOverrides` 才是用户覆盖，应把
`modelOverrides.headers` 放到 `models` 条目 headers 之后且 `authHeader` 最后。

#### 1.5 ✅/❌ 模型类型与 provider 实现的 API 列表（`chatApis` / `classifierApis` / `imageApis`）

pi 1.11.0 新增 `Provider.chatApis` / `classifierApis` / `imageApis` 并修了：

- `models.json`/扩展的 chat 模型在 llama.cpp API 上在首模型出现前走到通用客户端；
- 目录刷新删掉 provider 最后一个模型时请求在客户端间切换；
- 决策模型声明了 provider 未实现的 api 仍被发过去（现报「has no classifier implementation」）。

prux 现状：没有 `Provider` 对象或按 provider 选客户端；`stream_chat` / `generate_images` /
`classify` 都是按 `ModelConfig.api` 直接分派（`src/core/provider.rs:1043`、`:1090`），
模型类型在入口校验（`model_type != Image/Classifier` 直接报类型不符），不存在
「provider 的模型列表空了就换实现」的状态。llama.cpp、`Provider.chatApis` 等属于结构性不适用。
唯一建议：确认错误文案目前是
`provider <p> does not support classification (api: <a>)` / `... image generation ...`，与
pi 的新文案「has no classifier implementation」不要求逐字一致，保持 prux 现有风格即可。

#### 1.6 ❌ Radius 凭据网关隔离、Radius 目录缓存隔离、OpenRouter `source` 字段

pi 1.11.0 修复：

- 发往非签发网关的 Radius 凭据被拒（`PI_RADIUS_GATEWAY` 改变等），凭据记录签发 gateway，
  刷新/请求/目录刷新前校验；
- 另一网关的 Radius 目录缓存不得恢复（缓存带 gateway，旧缓存丢弃重拉）；
- `ModelsStoreEntry.source` 记录目录来源，`personalizeOpenRouterCatalog()` 拆成独立模块等。

prux：没有 Radius provider（`radius` 仅保留 `/share` 目标占位，且 TUI/GUI 都明说未实现），
没有 `ModelsStore` 的 `source`/gateway 概念。`model_refresh.rs` 的 OpenRouter `/models/user`
按 key 收窄已实现（目录仅缓存当前支持 provider）。全部 ❌ → 见第四节。

#### 1.7 ⚠️ 模型目录刷新的跨 provider / 取消竞态

pi 1.11.0 修复：

- 登录某个 provider 或刷新其目录，会让模型选择器显示「另一个 provider 上账号不可用」的模型；
- 取消某 provider 的目录刷新，可能让已移除的模型残留，或让旧模型设置被继续使用。

prux 现状：`src/core/model_refresh.rs:57` `refresh_provider_models(provider, force)` 按
provider 读写 `models-store.json`（`MODELS_STORE_LOCK` 串行写，读走缓存），
`personalize_catalog` 只取 `openrouter` 凭据；但刷新在 `spawn_blocking`/异步任务里进行，
没有「请求代次/凭据快照」校验：在请求发出后用户 `/login` 换凭据或取消刷新，返回的旧目录仍可能
写回。需要核对 `pending_refresh` 与模型选择器的读取路径，给每次刷新带凭据代次/取消标记，
写回前检查，并且模型列表只列当前有凭据的 provider。标 ⚠️ 而不是直接判 bug：prux 的 store
是 per-provider 的，跨 provider 串用的具体链路可能不存在，但旧刷新覆盖新目录的窗口存在。

### B. 工具层

#### 1.8 🔧 文件工具不得再替换 Unicode 空格、剥离前导 `@`；统一路径变体查找

pi 1.11.0 修复两条合一的根因：

1. 文件工具把路径里的 Unicode 空格当普通空格（`会議　メモ.md` 的 U+3000 被改成 ASCII 空格），
   导致该文件读不到/写错文件；
2. 文件工具剥掉路径开头的 `@`（`read @types/global.d.ts` 去读 `types/...`，`write` 新建了
   错误的 `types/` 目录）——这个 `@` 本来是 pi 旧版 `@` 补全塞进输入里的副作用。

pi 新语义：

- `write` 原样用给定路径；`read` / `edit` / `ls` / `grep` / `find` 先按**原样**路径试，
  再试 macOS 变体（`AM`/`PM` 前 U+202F、NFD、弯引号），再试「Unicode 空格→ASCII 空格」的变体
  及其 macOS 变体；只变「用户给的拼写」（`file://` 解码后的路径也算），**绝不改 cwd**。
- 「按原名存在的条目」永远优先（只读文件、目录、悬空链接、期望文件却是目录等），命中原名时
  报它打不开的原因；命中替代拼写时 `edit` 的提示与 patch 里写实际命中的拼写。
- 自定义操作后端（`access` / `isDirectory` / `exists`）在路径不存在时：`access`（`read`/`edit`）
  与 `isDirectory`（`grep`）报 `ENOENT` 拒绝，`exists`（`ls`/`find`）返回 `false`；
  `edit` 查文件期间保留它在文件变更队列里的位置。
- 内部路径助手的 `normalizeUnicodeSpaces` 选项删除；扩展/资源路径（settings、`--extension`、
  包 manifest）不再替换 Unicode 空格，只 trim 首尾空白。

prux 现状：

- `src/core/tools/index.rs:669` `normalize_tool_path()` 正是旧行为：把所有 Unicode 空格
  （`0x00A0`、`0x2000..0x200A`、`0x202F`、`0x205F`、`0x3000`）**替换成 `' '`**，再
  `strip_prefix('@')`。`resolve_tool_path()` 对 read/write/edit/ls/grep/find/patch 全部生效。
- 只有 `src/core/tools/read.rs:173` `resolve_read_path_variant()` 实现了 5 个变体中的
  「AM/PM→U+202F、NFD、弯引号、NFD+弯引号」，**没有「Unicode 空格→ASCII」及其变体**，
  也没有统一的 `access`/`exists` 语义；`edit` / `write` / `ls` / `grep` / `find` 完全没有变体解析。
- `src/core/tools/operations.rs` 的 `ToolOperations` 已有 `exists` / `access` / `stat` /
  `read_file` 等抽象，可实现「try variants」逻辑而不破坏自定义后端。
- prux 的扩展是编译期静态注册，没有从磁盘扫描扩展文件；`--extension` 是扩展名而非文件路径。
  因此「扩展/资源路径不替换 Unicode 空格」在 prux 无对应实现面（已有的路径工具除
  `normalize_tool_path` 外没有这类替换）。

移植口径（一次做成共享 helper）：

1. 删掉 `normalize_tool_path()` 的空格替换与 `@` 剥离，`resolve_tool_path()` 只做 cwd 拼接；
2. 新增路径变体枚举（原名 → U+202F / NFD / 弯引号 → 空格归一版及其组合）与统一的
   「找存在的拼写」函数；`read`/`edit`/`ls`/`grep`/`find` 共用；`write` 不搜变体、按原名写；
   `edit` 命中原名但不可读时直接报原名错误，命中变体时在提示与 patch 文件名里写命中的拼写；
3. 自定义 `ToolOperations` 保持 `ENOENT`/`false` 约定（现有 `operations.rs` 需补测试）；
4. 改测试：`index.rs` 里 normalize 相关单测、`read.rs` 里 `Read image file [mime]`（见 1.11）、
   `tests/` 中依赖 `@` 剥离或 Unicode 空格替换的用例全部改成新语义，新增
   `会議　メモ.md` 读写/搜索与 `@types/global.d.ts` 用例；
5. `src/modes/gui` 的导入/拖拽路径、`cli/file_processor.rs`（CLI `@file` 参数是发消息附件，
   与工具路径不同，不要混改）核对一遍是否调用了 `normalize_tool_path`。

#### 1.9 🔧 `@` 文件补全改为插入纯路径、去掉触发 `@`，并修过期候选替换错范围

pi 1.11.0 变更：

- `@` 文件补全选中的文件/目录写入提示词时是**纯路径（不带 `@`）**；此前带 `@`，模型会把 `@`
  抄进工具路径（正是 1.8 的诱因）。补全项新增 `AutocompleteItem.trigger` 记录打开补全的前导字符，
  应用时把触发 `@` 一并替换掉，但编辑器仍按触发 token 维持补全上下文；目录后继续在该目录内补全。
- 路径本身以 `@` 开头（`@types/global.d.ts`）保留该 `@`；路径在提示词开头会被当命令时写成路径
  形式（`./!date`、`"/export"`）。
- 延后到达的旧补全列表（新鲜列表到达前用户又敲了一键）被接受时不再替换错误文本区间：
  按当前 token 原样替换；光标离开 token 则关闭列表且不改文本。

prux 现状：

- `src/modes/tui/handlers/suggest.rs:447` `apply_suggestion()`（TUI 与 GUI 共用的补全应用）
  构造函数是 `line[..start] + trigger + replacement + suffix + line[col..]`：**保留触发 `@`**，
  把路径接在 `@` 后面（`@src/main.rs `）。文件候选来自 `utils/path_suggest.rs:166`
  `candidate_item()`，`insert` 是路径文本本身，`SuggestionKind::Files` 的 `start` 是 `@` 的列。
- `path_suggest.rs` 没有「以 `@` 开头保留 `@`」与「会被当命令的路径加 `./` 或引号」处理；
  候选替换用 `suggestion.start`，异步结果返回时 `apply_file_scan_result` 会比对
  `at_char != result.start || current != result.query` 直接丢弃（防过期已有一半），但
  `apply_suggestion` 本身没有按当前 token 重算区间。
- `src/modes/tui/handlers/commands.rs` 里 `/import`、`/agents` 等命令参数仍手写
  `strip_prefix('@')`（`:742`、`:901`）——那是命令参数不是文件路径，按需保留；但 1.8 后
  扩展自定义工具不需要再剥 `@`，检查扩展工具实现里是否也有把用户路径剥 `@` 的代码。

移植口径：

1. `apply_suggestion` 对 `Files` 用 `start..token_end` 替换（把触发 `@` 也换掉），插入纯路径；
   目录可继续补全依赖编辑器认为当前 token 还在（可加类似 `trigger` 的字段保存，或在
   `refresh_file_suggestions` 里把「光标前是路径而非 `@`」也算 token 延续）；
2. `path_suggest::candidate_item` 处理：文件/目录名以 `@` 开头时保留；补全结果会以 `!`、`/`
   等开头时按 pi 规则写 `./` 或加引号（保留现有引号规则）；
3. 过期候选：接受前用当前行/列重算 token 区间，区间已变或光标离开 token 就关列表不改文本；
4. 同步 GUI 的 `modes/gui/suggest.rs` 与 `path_suggest` 共用逻辑（GUI 也走 `apply_suggestion`）；
5. 更新相关测试：`handlers/suggest.rs`、`modes/gui/suggest.rs`、`path_suggest.rs` 单测，
   以及 CLI/GUI 快照里依赖 `@` 前缀的断言。

#### 1.10 🔧 `read` 工具图片结果写出文件名

pi 1.11.0：`Read image file shots/a.png [image/png]`（原来只有 `Read image file [image/png]`），
连续读多张图后模型能对应文件名。

prux 现状：`src/core/tools/read.rs:345`（block_images）、`:360`（无法处理）、`:365`（正常）、
`:394`（过大不发送）四处都只拼 `Read image file [mime]`，`read_image_result_inner` 没接 path。
`src/extensions/codemode.rs` 与多个测试（`read.rs:565/664`、`completions.rs:1930/1977/2002/2038`、
`agent_session.rs:10736`、`gui/transcript.rs:2887`）硬编码旧文案。

移植口径：给 `read_image_result` / `read_image_result_inner` 传入实际命中的路径（不是用户
原始输入，若命中变体写命中拼写；与 1.8 一致），文案改为
`Read image file {path} [{mime}]`；同步改上述测试与 codemode/导出相关 fixture。注意图片路径
可能含空格，保持与 pi 一致不加引号（原样分隔）。

#### 1.11 🔧 `powershell` / Windows shell 查找缓存与 PowerShell 遥测关闭

pi 1.11.0：

- `powershell` 工具在 spawn 前设置 `POWERSHELL_TELEMETRY_OPTOUT=1`（环境已有该变量则不覆盖），
  PowerShell 7 跳过启动遥测，省约 25ms；
- 修复 Windows 上 `powershell` 与 `bash` 每条命令前都重新查找 shell：会拉起 `where.exe`
  （Git 不在 `Program Files` 时还跑 `git var`），阻塞 100–250ms。现在缓存找到的 shell
  （包括 Store/MSIX 的 `pwsh.exe`），只有文件消失时才重新查找；Linux/macOS 不变。

prux 现状：

- `src/core/tools/powershell.rs:29` `find_powershell()` 每次都走
  `find_in_path("pwsh")` → ProgramFiles → `find_in_path("powershell")` → SystemRoot，**没有缓存**；
  `:96` spawn 时也没设置 `POWERSHELL_TELEMETRY_OPTOUT`。
- `src/core/tools/bash.rs:246` `find_bash()` 已经把结果放在 `BASH_PATH: OnceLock`（含 Windows
  的 `git var GIT_SHELL_PATH` 探测，即后者最多执行一次），比上游旧实现好；但 `OnceLock`
  永不失效：缓存文件被删后不会重找。`resolve_shell()` 的 `shellPath` 配置每次读设置，
  不缓存是合理的（用户可改设置）。
- Windows 上 `powershell` 命令参数的 timeout / structured 输出已实现；此处只需 shell 查找与 env。

移植口径：

- `powershell.rs`：`find_powershell()` 改 `OnceLock<Option<PathBuf>>` 或带失效检查的缓存
  （cached path 用 `is_file()` 检查，不在就清缓存重找）；spawn 时
  `if std::env::var_os("POWERSHELL_TELEMETRY_OPTOUT").is_none() { cmd.env("POWERSHELL_TELEMETRY_OPTOUT", "1"); }`，
  并确保继承的环境变量不被无条件覆盖。
- `bash.rs`：`find_bash()` 命中缓存后若 `!path.is_file()` 则重新查找一次（`OnceLock` 改
  `Mutex<Option<PathBuf>>` 或用 `get_or_init` 不能让失效重查，需换存储）；非 Windows 行为
  保持一致（Linux/macOS 查找便宜，也可统一）。
- 注意 `Windows` 测试需要 `cfg(windows)` gating；Linux 测试用可注入的查找函数覆盖缓存命中/
  失效逻辑，别在 CI 依赖真装 `pwsh`。

#### 1.12 🔧 `codemode` 直调错误文案与工具描述补充「无 Node/browser API」

pi 1.11.0：

- `codemode` 激活时，模型直接调用「只能由脚本触达」的工具（codemode 暴露的 MCP 工具、
  未加载的 `codemode`/`deferred` 工具）不再报 `Tool X not found`，而报
  `Tool X is not available as a direct tool call: call it from a codemode script, as await tools.X(args)`；
  扩展可经 `ToolDefinition.directCallError(name, loadout)` 提供自定义错误文本，agent 侧
  `AgentLoopConfig.missingToolError` 同样可定制。
- `CODEMODE_DESCRIPTION` 明确脚本环境没有 Node/browser API（`process`、`require`、`fs`、
  `fetch`、timers），避免模型在脚本里写 `process.cwd()`。

prux 现状：

- `src/extensions/codemode/description.rs:63` 的 `INTRO` 已写
  `Runs as the body of an async function in a fresh QuickJS sandbox: top-level await/return work; no Node, filesystem, network or timers; 256 MB heap.`
  ——已表达无 Node/文件/网络/timers，可补一句 `(process, require, fs, fetch, browser APIs)` 对齐
  （避免 `process.cwd()`）。非必须但成本极低。
- 直接调用错误：`src/core/agent_session.rs:2837` 在 `ToolIndex::resolve` 不存在时固定
  `Tool {name} not found`；`:4253` 嵌套路径同样 `Tool {name} not found`；`:4333`、`:4618`
  扩展分发兜底也是 `Tool {name} not found`。prux 有 `ToolExposure`（`direct` / `model-only` /
  `codemode` / `hidden` / `deferred`）与 `ToolIndex`，但没有 `missingToolError` /
  `directCallError` 扩展 API，也没有「codemode 激活时给 script-only 工具专门文案」。
  prux 的 `AgentSession` 在 `prepareToolCall` 附近能拿到当前 loadout / exposure 与
  `is_deferred_tool_activated`，可在此判断：若工具在扩展注册表里存在但本次不在直接可见集合，
  且历史里 codemode 已启用/工具暴露为 `codemode`/未激活 `deferred`，返回上述提示文案；
  扩展自定义错误文本可后置（prux 无对应 `ToolDefinition` 字段，如确有扩展需要再加）。
- `codemode` 脚本的 `tools.<name>` 仍能调用 script-callable 工具（`agent_session.rs` 的
  `is_nested_callable`），不受此错误影响。

测试：新增 `codemode` 下直调 MCP/codemode/deferred 工具的 immediate error 断言；
别改动真 `not found`（不存在于任何注册表）的文案。

#### 1.13 🔧 思考级别选择器不再显示 token 数

pi 1.11.0：`/thinking` 选择器此前把 `high` 标成 `~16k tokens`、`xhigh` 标成 `~32k`，但多数
模型（自适应 Claude、GPT-5、Gemini 3）只接受 effort 档位，token 数不对；budget 类模型的
`xhigh` 也实际发 16k。现在选择器只写级别描述，不带 token 数。

prux 现状：`src/cli/args.rs:24` `THINKING_LEVEL_TEXTS` 仍带
`("high", "Deep reasoning", "~16k tokens")`、`("xhigh", "Extra-high reasoning", "~32k tokens")`，
`thinking_level_description()` 拼成 `Deep reasoning (~16k tokens)`，被 `/thinking` 面板
（`src/modes/tui/handlers/panels.rs:74`）与 GUI 设置详情（`src/modes/gui/app/panels.rs:735`）使用；
`completions::apply_thinking_config` 对 `xhigh` 实际经 `thinking_budget_for_level` 折成 `high`
档（与 1.10 的 2.2 一致）。

移植口径：把 `src/cli/args.rs:24-32` 的第三列 token 估算清空（保留前两列描述），参数名/类型可
简化为 `(&str, &str)` 两列；同步删/改 `thinking_level_description` 相关测试与文档里对
`~16k`/`~32k` 的断言。不要在不清空 `thinkingBudgets` 的前提下改预算发送逻辑——那是 1.10 的
功能（`ModelConfig::thinking_budget_for_level`），只改 UI 文案。

#### 1.14 🔧 压缩后聊天顶部提示「更早消息已压缩进摘要 / `/tree` 可看全历史」

pi 1.11.0 修复：会话打开期间发生 compaction 后，重绘的聊天从第一条保留消息开始，没有任何
提示说明前面的消息没了。现在聊天顶部显示一个框说明「earlier messages were compacted into the
summary below and `/tree` shows the full history」；重新打开的会话本来就以摘要开头，不显示框。

prux 现状：`src/core/compaction` 后 agent 消息列表确实会以 `compactionSummary` 开头
（`agent_session.rs` 相关测试）；TUI `render/messages.rs:524` 只渲染摘要块本身
（`render_summary`，`[compaction]` 标签），没有顶部提示框；GUI transcript 也一样。
需要区分「本次会话运行中压缩」与「恢复已压缩会话」：prux 在 `worker.rs` / `agent_session` 的
compaction 事件里可置一个 `compaction_notice` 状态（记录压缩发生/摘要位置），渲染消息区顶部时
显示，`/new`、`/resume`、`/import`、`/tree` 等切换后按“会话是否由加载而来”重置；
重载历史或 `/tree` 后不显示。

实现要点：只加一行/多行 block（可折叠或纯提示），不影响模型上下文；TUI 与 GUI 各接一处渲染；
写一条快照测试：live compaction 后首帧含提示、`/resume` 同一会话不含提示。

#### 1.15 ⚠️ 主题缓存 / 自渲染工具行 / footer 会话名查找等帧刷新问题

pi 1.11.0 的若干帧级 bug 修复（逐条对照 prux）：

- **自渲染工具行（`edit`）每帧重建行**：prux 的消息区已有 `App.msg_cache`（按
  `(ts, seq)` 与宽度/展开态缓存行，`render/messages.rs`），工具行缓存命中时不重建 → ✅ 需确认
  `edit` diff 预览行也在缓存键内。
- **主题变化后隐藏编辑器/对话框的缓存颜色过期**：prux `App.cache_theme_fp` 参与 `msg_cache`
  失效（`app.rs:707`），`reload_theme()` / `/settings` 切换后是否同步隐藏的 overlay/panel
  样式缓存需实测；`theme_view` 已发布。⚠️ 新增测试：打开 overlay 时切主题再关闭/重开、主题
  文件坏掉回退、`session_start` 对话框打开时主题文件变化，颜色不残留。
- **footer 每帧遍历全部 session 项查会话名**：prux 的 rich footer 从扩展事件累计计数，
  `status.rs` 的 footer 收集路径与 session 名来源（`program_status.rs`）不是 pi 的 session
  entries 线性扫描；⚠️ 仅需确认没有每帧 `load_session`/遍历全部条目的路径。
- **Mermaid 无 `"mermaid"` 词时不 lex 全文**：prux 用 pulldown-cmark 解析（`markdown.rs:520`
  `render_with` → `parsed_events`），没有 pi 的 Mermaid transformer 前缀 lex 步骤；
  `parsed_events` 有跨主题/宽度缓存（见 `markdown.rs` 注释），无此 bug → ✅。
- **`markdown.showLinkUrls`**：见 2.3。

#### 1.16 ⚠️ 长文本/长提示词性能与撤销栈上限

pi 1.11.0 性能类修复：

- 流式消息帧按最近帧成本间隔渲染（自适应 16–100ms），长 transcript 最多吃半个核心；
- 编辑器 Cursor 移动/输入长文本共享布局，1,000 行 Up 0.5ms（原 365ms）；
- 编辑器 undo 历史最多保留 1,000 步（原无限增长）；
- 未变化组件不每帧拷贝/比较，嵌套容器只 join 一次，`visibleWidth` 宽度缓存 4,096 行；
- 全屏 resize 时保持滚动位置。

prux 现状（Rust/ratatui 实现，不是同一架构）：

- **undo 栈**：`src/modes/tui/editor.rs:84` `mark()` 已经限制 200 条（`>200` 丢最旧），比 pi
  的 1,000 更早收口 → ✅ 无无限增长问题。若对齐 pi 可改 1,000，不必要。
- **长提示词**：prux `Editor` 用 `Vec<String>` 逐字符编辑，插入是 O(line)；`move_up` 用逻辑行
  与 `visual_width`，不会每次重排全文本。但与 pi 的「1,000 行 0.5ms」无同一保证；⚠️ 若要优化，
  优先给 `editor.rs` 光标垂直移动的视觉行计算做缓存/只测可见段，并加 1,000 行 benchmark 单测。
- **帧节流**：`src/modes/tui.rs:436` 事件循环 80ms poll tick + `dirty` 重绘，已有
  `msg_cache` / block cache；是否需要在流式期间按渲染耗时动态调间隔，⚠️ 用 `TestBackend`
  或 benchmark 测一帧 4,500 条消息的耗时再决定，不要照抄 pi 的 JS 调度器。
- **全屏 resize 滚动位置**：prux `handlers.rs:147` resize 100ms 节流并重绘，滚动状态由
  `app.scroll`（消息区）维护；⚠️ 需核对宽度变化后 scroll 是否按「可见行锚点」保持而不是
  旧行号。此处是真实可能复现的行为，建议补测试：长 transcript 滚到中部，改窄/改宽后可见
  内容不跳走。
- **组件拷贝/`visibleWidth`**：prux ratatui/自定义 `render/messages.rs` 已有 `Line<'static>`
  与缓存，无 pi 的 `Spacer`/`Box`/`Container` API；❌ 结构不适用（对应优化已在 prux 侧另行
  实现，按 benchmark 决定是否继续）。

#### 1.17 🔧 Markdown 文件链接可点击、不可打开链接退化为纯文本 + `markdown.showLinkUrls`

pi 1.11.0：

- Markdown 里指向相对/绝对文件路径的链接此前可点击但点不开；现在存在的文件在会话 cwd 下解析为
  `file://`（丢弃行号后缀），点得开；终端打不开的链接按纯文本显示（并附目标）；
- 新增设置 `markdown.showLinkUrls`（`/settings` 里「Show Link URLs」），把链接目标打印在可点击
  链接旁边。`MarkdownTheme.resolveLink` / `showLinkUrls` 是 tui 包 API。

prux 现状：

- `src/modes/tui/render/markdown.rs` 的 `link_target()`（`:522`）把裸文本/邮箱补 `mailto:`，
  但不像 pi 那样按会话 cwd 解析文件路径；`src/modes/tui/render/hyperlink.rs:39` `linkable()
  只检查非空和 ≤8192 字符，**不检查 scheme**，所有链接都会加 OSC8；鼠标点击
  `handlers/mouse.rs:321` 用 `webbrowser::open(url)`，相对文件路径通常打不开。
- `link_target` 无法拿到 cwd（渲染函数无会话上下文）；需要把 cwd 或 path resolver 传入
  `render_markdown*`/`collect_link_spans` 或使用全局会话 cwd（注意多会话切换）。
- 设置里没有 `showLinkUrls`；`settings_selector.rs` 的 Markdown 分组需要新增布尔项，
  `settings_manager.rs` 读写 `markdown.showLinkUrls`（默认 false/未设置，对齐 pi）。
- `render/markdown.rs` 已有 `mdLinkUrl` 样式在文本≠href 时渲染 ` (url)`，它的语义与
  `showLinkUrls` 不同（后者对可点击链接也打印目标）；避免重复显示同一段。

移植口径：

1. 判断链接 href：http/https/mailto 及可解析的 file 路径；相对/绝对路径先与 session cwd
   拼接并对「存在的文件」生成 `file://` URL（去掉 `:line` 后缀；不存在或非 file scheme 的
   不生成可点击链接）；不可打开链接渲染为「文本 + 目标」（沿用 `mdLinkUrl` 样式）而不是 OSC8；
2. `hyperlink::apply`/`LinkRow` 继续只对 `linkable(url)` 注入 OSC8；把 scheme/文件判定放在
   链接收集处，确保鼠标命中区只包含真正可打开的链接；
3. 设置项 `markdown.showLinkUrls`（`/settings` 与 `settings.json`，英文设置名按 pi 文案
   「Show Link URLs」；中文文档在 `assets/docs/settings.md` 补一行），渲染时对已可点击链接
   追加目标文本；
4. GUI 的 `modes/gui/transcript.rs` 如也渲染 markdown 链接，复用同一 resolver；导出 HTML
   的链接规则不要被误改（导出页走 `template.js` 的 `sanitizeMarkdownUrl`）。

#### 1.18 ⚠️ 全屏外部编辑器 `Ctrl+G` 清 scrollback 并打印完整 transcript

pi 1.11.0 修复：全屏模式 `Ctrl+G` 打开外部编辑器时，只看到会话第一行；现在清 scrollback 并打印
完整 transcript。

prux 现状：`src/modes/tui/handlers/tools.rs:16` `Ctrl+G` 外部编辑器流程会
`restore_terminal`/`clear`? 现有测试 `ctrl_g_external_editor_restores_text_and_requests_full_redraw`
（`:148`）验证读回与 `full_redraw`。需要确认 `full_redraw` 是否同时清 scrollback（`terminal.clear()`
在 `render_tick` 的 `full_redraw` 分支调用，见 `modes/tui.rs:1253` 附近），以及是否在非
fullscreen 的 prux（prux 全程备用屏，无 inline 模式）也会出现同问题。⚠️ 核对后写一个用例：
`Ctrl+G` 返回后 `full_redraw == true` 且下一帧 `terminal.clear()` 被调用；若已有 ✅ 标注。

#### 1.19 ✅/⚠️ 其余小项

- **`read` 图片文件名**：见 1.10。
- **Mermaid 无词快路径**：见 1.15。
- **思考级别只写 effort**：见 1.13。
- **`models.json` 覆盖 headers**：见 1.4。
- **`read` 扩展/资源路径空格**：prux 无动态扩展文件加载 → ✅/❌（见 1.8 说明）。
- **`Ctrl+G`**：见 1.18。
- **模型目录刷新竞态**：见 1.7。
- **OAuth 退出/check**：见 1.3。
- **Windows shell 查找/遥测**：见 1.11。
- **Mermaid 性能**：见 1.15。
- **对话顶部 compaction 提示**：见 1.14。

---

## 二、新增能力（1.10.0 → 1.11.0 首次出现）

#### 2.1 🔧 `models.json` 声明 classification / image 模型及 `classifierModelOverrides` / `imageModelOverrides`

pi 1.11.0 New Feature：在任意 provider 的 `models.json` 里声明
`"type": "classifier"` / `"type": "image"` 模型并各自带 `api`；内置的 decision/image API 可服务
没有自带实现的 provider；每个 provider 新增 `classifierModelOverrides` / `imageModelOverrides`
（对应 chat 的 `modelOverrides`）。旧版本会忽略 `type` 把条目当 chat 模型。

prux 现状：

- `ModelType::{Chat, Image, Classifier}`、`models.json` 条目的 `type` 解析、按类型
  `find_model_of_type`、`virtual_models` 注册 image/classifier 条目、`api_impls` 分发、
  OpenRouter 的 FLUX / 图片条目等**已经存在**（`src/core/model_resolver.rs:265` 起、`:306`、
  `:750`；`src/core/provider.rs:1043/1090`）；`models.json` 的 `models` 条目能带 `type`。
- 缺：`ProviderConfig` 只解析 `modelOverrides`（`src/core/model_config.rs:142`），
  `model_resolver.rs:296` 只对 chat 条目应用；**没有** `classifierModelOverrides` /
  `imageModelOverrides` 字段与解析/应用逻辑。
- `apply_models_json()` 的 `baseUrl` 覆盖所有类型、`compat` 跳过 image，`models` 按
  `(kind, id)` upsert 只对同类型（文档注释仍写 chat 条目，需核对是否允许 image/classifier
  条目自定义模型定义通过 `models` 加入；当前 `find_model_defaults` 已按 kind 找缺省）。
- API 与类型错配：`apply_models_json` / `resolve` 不校验「声明了内置 chat API 但 type=classifier」
  的条目，会在请求时按 `api` 分派得到类型不符或错误协议。pi 1.11 明确拒绝，prux 需补一条
  启动/解析期校验（或至少 `find_model_of_type` 时给出明确错误）。

移植口径：

1. `ProviderConfig` 新增 `classifier_model_overrides` / `image_model_overrides`（JSON 键
   `classifierModelOverrides` / `imageModelOverrides`，`Vec<(String, Value)>`）；
2. `apply_models_json` 在 `modelOverrides` 之后，按 `id + ModelType` 匹配对应类型条目，
   复用 `apply_model_override()`（它的深合并字段对 classifier/image 同样适用；若某字段只对
   chat 有意义则跳过）；
3. `configured_request_headers` 读取对应类型的 overrides（与 chat 的 `modelOverrides` 并列）；
4. 增加「`api` 属于其他模型类型的内置 API」校验（如 `openai-decisions` 不能挂在 chat，
   `openai-responses` 不能挂在 image）——先列内置 API 归属表，再在 `provider_models` 合并后过滤
   并写诊断，避免坏模型进选择器；
5. 文档：`assets/docs/models.md` 若有 `models.json` 章节，补 `type` 与两个 overrides 的说明
   （只写 prux 自己的契约，不提 pi 迁移）。
6. 测试：`model_config.rs` 解析 + `model_resolver.rs` 对内置 provider 应用
   classifier/image overrides（provenance/headers 也验证）。

#### 2.2 🔧 新模型与 Google AI Ultra 默认模型

- Claude Opus 5.6（`claude-opus-5-6`）、Claude Sonnet 5.6（`claude-sonnet-5-6`）加入
  `anthropic`，effort 档位 `low` 到 `max`；Sonnet 5.6 在 models.dev 收录前用目录内定义。
- Gemini Helium（`gemini-helium`）加入 `google-ai-ultra`，档位 `minimal` 到 `xhigh`；
  Google AI Ultra 计划默认模型改为 `gemini-helium`（原 Gemini 4 Hydrogen）；Gemini 4 系名称
  去掉 '4' 的显示名（ID 不变）。
- Gemini 无版本号模型见 1.1；数据面都在 `assets/models/**`。

prux 现状：已运行 `make sync-models`，`assets/models/**` 已是 1.11.0 目录（`anthropic` 18 条，
含 `claude-opus-5-6` / `claude-sonnet-5-6`；`google-ai-ultra` 5 条，含 `gemini-helium`）。
`src/core/model_resolver.rs:1423` `default_model_id()` 仍没有 `google-ai-ultra` 条目，默认会
回退合并视图第一个 chat 条目；需要加 `"google-ai-ultra" => "gemini-helium"`。
`anthropic` 默认模型表仍写 `claude-opus-5-5`（是否随 pi 改为 5.6 需对照上游
`defaultModelTable`，本轮 changelog 只新增模型，未说改默认；保守保持 5.5 或同步核对 pi 源码后决定）。

移植口径：数据面已同步 ✅；新增/更新默认模型表与相关测试（如 `default_model_follows_pi_table`
若要断言已知目录条目要确保模型存在）；不要再手改 `assets/models/**`。

#### 2.3 🆕 Markdown 链接显示目标设置与可点击文件链接

属于 1.17 的 UI 新能力，单独列为 2.3 以便追踪：`markdown.showLinkUrls` 设置
（「Show Link URLs」）、`MarkdownTheme.resolveLink` 行为。prux 改动清单见 1.17（设置项 + 渲染）。
GUI/导出/文档同步：`assets/docs/settings.md` 的「终端与显示」类加该布尔项；
不引入 pi 的 `MarkdownTheme`/`resolveLink` TS API，Rust 侧在 `render/markdown.rs` 内部做。

#### 2.4 🆕 OAuth 登录页外观与安全

pi 1.11.0：

- OAuth 登录落地页跟随系统浅色/深色外观（原来只有深色）；ChatGPT 登录页文案改为
  「Signed in to ChatGPT」。
- ai 包新增可审计的 `oauthPageHtml()` / `OAUTH_PAGE_STYLE`（带 logo、内联样式可做 CSP hash），
  `AuthInteraction.catchRedirect`、`AuthPrompt.select.default`、Radius 粘贴回调 URL 与端口被占
  时回退随机端口等 API。

prux 现状：

- `src/core/oauth.rs:347` `oauth_html()` 写死深色配色（`#09090b`/`#fafafa`），可加
  `@media (prefers-color-scheme: light)` 覆盖颜色；`success_html()`/`error_html()` 共用它；
  回调服务器 `:221` `TcpListener::bind(("127.0.0.1", port))` 对指定端口占用目前直接失败，
  可加回退随机端口（`bind(("127.0.0.1", 0))`）并对用户展示实际端口；没有 `catchRedirect` /
  登录 prompt 默认项 / Radius 等 TS API（Rust CLI 不暴露这些宿主扩展点）。
- 末尾「OAuth 登录页」属于用户可见的体验小改，非阻塞 bug。

移植口径：给 `oauth_html` 的 `<style>` 加 `background/color` 的
`@media (prefers-color-scheme: light)` 分支；若有指定回调端口逻辑，占用时回退到
`127.0.0.1:0` 并输出实际 URI（对齐 pi「falls back to a free port when its callback port is
taken」）。`AuthPrompt.default` 等 TS 宿主 API 结构性不适用。

#### 2.5 🆕 Radius 默认模型与账单标识（结构性不适用，但属 1.11 新增）

pi 1.11.0 新增：

- Radius 用户无会话/保存模型时默认用 Radius 推荐模型；footer 在会话成本旁显示 `(sub)`
  （会员额度）或 `(payg)`（按量付费），并在 Radius 报告从会员切到按量时即时警告；
- `Provider.getDefaultModelId()`、`Provider.chatApis/classifierApis/imageApis`、Radius OAuth
  凭据 gateway / catalog source / product、`ModelsStoreEntry.source` 等支撑 API。

prux：没有 Radius provider 与订阅体系（`/share` 的 `radius` 目标仍是占位报错，见
`modes/tui/worker.rs:624`、`modes/gui/app/panels.rs:1321`）。prux 的模型目录也没有
`source`/gateway 字段；`Provider` 不是对象。以上全部按 1.11 新增记录，但**无对应实现面**
→ ❌，不计划移植，直到 prux 引入类似订阅 provider。

#### 2.6 🆕 `ai` / `agent` / `mcp` / `tui` 的宿主 API 新增

这些是 pi TypeScript 包对外/内部扩展 API，Rust 重写没有相同宿主接口：

- `ai`：`mergeHeaders()`、`catchRedirect`、`ModelsStoreEntry.source`、`AuthPrompt.select.default`、
  `getBuiltinModelDataGeneratedAt()`、`@earendil-works/pi-ai/providers/model-data-generated-at`、
  `openrouter-user-models`/`personalizeOpenRouterCatalog`、
  `Provider.chatApis/classifierApis/imageApis`、classifier API registry、
  `oauthPageHtml()/OAUTH_PAGE_STYLE`、`RadiusOAuthOptions.product`、Claude/Gemini 新模型、
  google compat（见 1.1）、`Provider.getDefaultModelId()`。
- `agent`：`AgentLoopConfig.missingToolError`（对应 1.12 直调错误）。
- `tui`：`Spacer.render()` 返回 `readonly string[]`（复用数组）、`AutocompleteItem.trigger`、
  `MarkdownTheme.resolveLink/showLinkUrls`、`Box` 后台缓存失效 `invalidate()`。
- `mcp`：`startMcpSignIn()/completeMcpSignIn()`/`createMcpAuthProvider()` 的 `fetch` 选项；
  包加载不再加载 undici（Node 专属）。

prux 只需覆盖其中带用户行为的条目（1.1、1.8、1.9、1.12、1.17），其余 API 形态结构性不适用。
注意 `ModelRuntime.dispose` 归入 1.3；`Spacer` 只读返回数组是 tui 包性能实现，Rust ratatui
无对应类型。

---

## 三、移除与破坏性变更

#### 3.1 🔧 内部路径助手的 `normalizeUnicodeSpaces` 选项删除、`@` 路径不再被工具修正

pi 1.11 删除内部 `normalizeUnicodeSpaces` 选项，文件工具改按给定拼写查找（见 1.8）。
prux 对应的删除项是 `src/core/tools/index.rs:669` `normalize_tool_path()` 的全部替换/剥离逻辑；
这是 1.8 的实现步骤，不是独立破坏性 API（prux 未对外暴露该选项）。

#### 3.2 ❌ tui `Spacer.render()` 返回类型收紧；`Box` 不再每帧调用背景函数

pi 1.11 破坏性变更：`Spacer.render()` 返回 `readonly string[]`（复用同一数组），修改返回值需
先复制；`Box` 不再每帧调用背景函数探测变化，需要主题变化时调用 `invalidate()`（pi 在主题变化
时调用）。prux 用 ratatui + 自己的 `render/messages.rs` / `theme_view`，无 `Spacer`/`Box`
组件；主题变化缓存失效见 1.15 的 ⚠️ 核对（`App.cache_theme_fp` / `theme_view` 已有机制）。
结构性不适用。

#### 3.3 ❌ chord / durable / env 包的 1.11 破坏性变更

`chord` store schema v4（entry 无变化不再写版本 3 拒绝的 store）、`durable`;
`Conversation.abort()`/`ConversationHandle.abort()` 返回 `ConversationAbortResult { withdrawn }`；
`env` `RemoteTerminal.foreground()` 返回 tagged `TerminalForeground` 且 daemon `ptyForeground`
同形。prux 没有 chord / pi-env 守护进程 / Durable 运行时（1.9 之前就不存在），且不属于 1.11
新增能力，按收录规则不逐条列，仅记录确认无需动作。

---

## 四、结构性不适用（prux 无对应实现，且非 1.11 新增）

| 上游包 | 本轮条目 | 说明 |
|---|---|---|
| `coding-agent` / `ai` | Radius（默认模型推荐、`(sub)`/`(payg)` footer、网关隔离、目录 gateway、`product`、OAuth 浏览器重定向与回退端口） | prux 无 Radius provider；仅 `/share radius` 占位报错。1.11 新增的 2.5 已单列，不实现 |
| `ai` | `llama.cpp` provider、Bedrock、`google-vertex` 单独 provider | `SUPPORTED_PROVIDERS` 无这些条目（`src/core/model_resolver.rs:43` 起）；Gemini 的 google 部分已按 1.1 覆盖 |
| `ai` | `chatApis` / `classifierApis` / `imageApis` provider 路由、`Provider` 对象、`ModelRuntime` | prux 按 `api` 串直接分派且无持久 ModelRuntime；仅保留 `ensure_oauth_valid` / 全局刷新计数 |
| `ai` / `mcp` / `tui` | 各包 TS API 新增（`mergeHeaders`、`catchRedirect`、`ModelsStoreEntry.source`、`getBuiltinModelDataGeneratedAt`、`personalizeOpenRouterCatalog` 导出、classifier registry、`oauthPageHtml`、`AgentLoopConfig.missingToolError`、`Spacer`/`Box`/`AutocompleteItem.trigger` 等） | prux 无 TS 扩展包表面；对应行为归并到第一、二节 |
| `mcp` | 登录/认证 provider 的 `fetch` 选项、加载不再引 undici | 纯 Node 包实现问题；prux MCP 走 rmcp 与 Rust HTTP，无 undici |
| `chord` / `durable` / `env` | store schema v4、`abort()` 返回 `withdrawn`、`TerminalForeground` 标签化 | 三个包在 prux 中不存在，且非 1.11 新能力，按规则不逐条列；详见 3.3 |
| `schema` / `telemetry` | 仅版本号标题，无行为条目 | 无动作 |

---

## 附录：本轮上游条目 → 本文归属速查

| 上游条目（1.11.0） | 归属 |
|---|---|
| coding-agent：`models.json` classifier/image + overrides、`chatApis` 等 API 列表、类型错配拒绝 | 2.1 🔧（type/内置协议已有，两个 overrides 与错配校验待补） |
| coding-agent：Claude Opus/Sonnet 5.6、Gemini Helium、默认模型改 Helium | 2.2 🔧 + 1.1 🔧（数据面需 `make sync-models`） |
| coding-agent：Radius 默认模型/账单 footer/OAuth 回退端口/粘贴 URL | 2.4 🆕（回退端口/浅色页可做）+ 2.5 ❌（Radius） |
| coding-agent：`@` 补全纯路径、AutocompleteItem.trigger、不替换 Unicode 空格与不剥离 `@`、路径变体 | 1.8 🔧 + 1.9 🔧 |
| coding-agent：`read` 图片结果写文件名 | 1.10 🔧 |
| coding-agent：`powershell` 遥测、Windows shell 查找缓存 | 1.11 🔧 |
| coding-agent：`codemode` 直调错误、`directCallError`/`missingToolError`、脚本无 Node/browser API 文案 | 1.12 🔧 |
| coding-agent：`markdown.showLinkUrls`、文件链接 `file://`、不可打开链接纯文本 | 1.17 🔧 + 2.3 🆕 |
| coding-agent：思考级别选择器不显 token 数 | 1.13 🔧 |
| coding-agent：压缩后顶部提示框 | 1.14 🔧 |
| coding-agent：主题缓存、自渲染工具行缓存、footer 遍历、长文本/mermaid/undo/全屏 resize | 1.15 ⚠️ + 1.16 ⚠️（undo 与缓存 prux 已有，部分需实测） |
| coding-agent：`models.json` override headers 优先级 | 1.4 ⚠️ |
| coding-agent：OAuth 刷新退出丢失 / `checkAuth` 不刷新 / `ModelRuntime.dispose` | 1.3 ⚠️（prux 已全局 `flush_oauth_refreshes`，需核对会话切换竞态） |
| coding-agent：`models.json`/扩展 chat 模型在 llama.cpp 客户端切换、provider 目录刷新取消 | 1.5 ❌/1.7 ⚠️（刷新竞态可核对） |
| coding-agent：Radius 网关凭据/目录隔离 | 1.6 ❌（无 Radius） |
| coding-agent：Gemini 无版本号模型 compat（`thinkingConfig` / `requiresToolCallId` / `supportsStrictMode`） | 1.1 🔧 |
| coding-agent：Claude 5.6 strict schema 降级 + `schema_enforcement_failed` | 1.2 🔧 |
| coding-agent：`Ctrl+G` 全屏外部编辑器清 scrollback | 1.18 ⚠️ |
| coding-agent：模型目录/签名跨 provider 泄漏、取消刷新残留 | 1.7 ⚠️ |
| ai：新模型、compat、provider API、`mergeHeaders`、`oauthPageHtml`、Radius product、Google Ultra 默认模型 | 2.2 / 1.1 / 2.4 / 2.6 |
| agent：`missingToolError` | 1.12 🔧 |
| tui：`Spacer`、`AutocompleteItem.trigger`、MarkdownTheme、Box 缓存、流式帧调度、Editor 性能/undo、fullscreen 滚动、fuzzy 模型搜索 | 1.16 ⚠️ / 1.9 🔧 / 1.17 🔧 / 3.2 ❌ |
| codemode：`CODEMODE_DESCRIPTION` 无 Node/browser API | 1.12 🔧（prux 已写无 Node/无文件/网络/timers，可补 API 名） |
| mcp：`fetch` 选项、不再加载 undici | 2.6 / 四节 ❌ |
| chord / durable / env / schema / telemetry | 3.3 / 四节（非 prux 能力、非新增，不逐条实现） |

**注意**：`assets/changelog/v1.11.0.md` 目前不存在，而 `Cargo.toml` 已升到 1.11.0，编译
`src/core/changelog.rs` 的 `include_str!` 会直接失败；无论本轮先做哪一项，都需先创建该
changelog（中英两节、一个功能一条）后再验证 `cargo check`。

---

## 五、本轮 bug 处理结果（逐项，不代表新功能）

**已落码并验证 `cargo check --tests`**：

- 1.1 🔧→✅ Gemini `compat.thinkingConfig` / `requiresToolCallId` / `supportsStrictMode`
  接入 `google.rs`（新增 `model_resolver::compat_field`）；目录数据已同步。
- 1.2 🔧→✅ Anthropic strict 工具：模型目录声明 `compat.supportsStrictTools` 时，按
  `constrainedSampling` 与 schema 可严格化逐工具发送 `strict: true`；400 strict 拒绝会标记
  会话并立刻按非 strict 重试，`schema_enforcement_failed` 保留为可重试错误并同样标记会话
  （测试见 `anthropic.rs` 单测与 `mock_tests.rs`）。
- 1.4 🔧→✅ `models.json` 的 `modelOverrides.headers` 改为在 models 条目 headers 之后应用。
- 1.7 🔧→✅ `model_refresh` 增加按 provider 的刷新代次，旧刷新在写回前被丢弃。
- 1.8 🔧→✅ 文件工具去掉 Unicode 空格归一与 `@` 剥离，改为原样路径 + 变体查找
  （`read`/`edit`/`ls`/`grep`/`find`；`write` 原样写）。
- 1.9 🔧→✅ `@` 文件补全写入纯路径并移除触发 `@`，目录内可继续补全，单段绝对路径与 `!`
  开头路径按规则加引号。
- 1.10 🔧→✅ `read` 图片结果写出命中文件名。
- 1.11 🔧→✅ PowerShell 遥测环境变量 + shell 查找缓存/失效重查。
- 1.12 🔧→✅ `codemode` 直调 script-only 工具错误文案；扩展可经
  `Extension::direct_call_error(name, loadout)` 自定义该文案，Agent 组装与 `prepare_loadout`
  同口径的 `ToolLoadout` 传入；描述补 Node/browser API 说明。
- 1.13 🔧→✅ 思考级别描述去掉 token 估算文案。
- 1.17 🔧→✅ Markdown 文件链接按会话 cwd 解析为 `file://`、去行号后缀，不可打开链接
  退化为纯文本 + 目标。
- 2.1 🔧→✅ `models.json` 新增 `imageModelOverrides` / `classifierModelOverrides`（含按类型
  headers）；`provider_models` 过滤内置 api 与模型类型错配的条目并登记诊断。
- 2.2 🔧→✅ 新模型数据已同步；`google-ai-ultra` 默认模型设为 `gemini-helium`。
- 2.3 🔧→✅ 新增 `markdown.showLinkUrls` 设置（`/settings`、`settings.json`、TUI/GUI
  渲染）：默认不显示可点击链接目标，开启后在链接文本后追加目标；不可打开链接仍附目标。
- 2.4 🔧→✅ OAuth 回调落地页增加 `prefers-color-scheme: light` 配色；ChatGPT 登录成功页
  文案改为「Signed in to ChatGPT」；回调端口占用回退已存在（Anthropic 先试固定端口再取随机
  端口，OpenAI ChatGPT 的 1455 按设计报错）。
- 1.3 🔧→✅ 退出阶段新增 `begin_oauth_shutdown()` 闸门：进入退出后禁止再启动新刷新任务，
  随后才 `flush_oauth_refreshes`；TUI/GUI/RPC/ACP 退出路径均接入，并用独立集成测试
  `tests/oauth_shutdown.rs` 覆盖。

**明确不适用/已满足，跳过（不再列为待修）**：

- 1.5 ❌ prux 按模型 `api` 串直接分派，没有 `Provider` 对象与按 provider 模型列表选实现的
  路由；模型类型错配已在入口报错，`chatApis/classifierApis/imageApis` 无对应结构。
- 1.6 ❌ 无 Radius provider/会员/网关体系；`/share radius` 仅占位报错。
- 1.14 ❌ prux TUI 对话记录是追加式时间线，压缩不会清空历史记录后从保留消息重绘，因此不存在
  pi 的「压缩后旧消息消失且无提示」视图状态；摘要块已有自己的展开/折叠提示，跳过新增顶部框。
- 1.15 ✅/❌ 消息缓存按主题指纹/宽度/展开态失效（`cache_theme_fp`、`msg_cache`），自渲染
  工具行命中缓存复用；新增覆盖层 `MessageCache` 主题切换重建与 overlay 切主题/重开颜色测试；
  footer 由事件计数维护、不逐帧遍历 session 条目；mermaid 走块级缓存与 pulldown-cmark 事件
  缓存，无 pi 的逐帧 Mermaid 词法扫描。无对应性能缺陷，跳过。
- 1.16 ✅/❌ prux 编辑器 undo 栈已限制 200 条；消息渲染有块级/消息级缓存；流式/长提示词
  性能是 pi TS 实现专属调度问题，prux 架构不同，无同一缺陷，跳过（需要另做 benchmark 才谈
  优化）。宽度变化时按旧视口顶部可见行文本锚定 `scroll`（`find_resize_anchor_start`），新增
  `resize_keeps_visible_anchor_in_long_transcript` 覆盖改窄/改宽不跳走。
- 1.18 ✅ prux 的 `Ctrl+G` 外部编辑器返回后置 `full_redraw=true`，下一帧
  `terminal.clear()` 全量清屏重绘（prux 全程备用屏，没有 inline rollback）。
