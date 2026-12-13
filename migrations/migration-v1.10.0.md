# Prux 迁移指南：pi 1.9.0 → 1.10.0

> **来源**：pi 仓库 tag `v1.9.0` → `v1.10.0`（`[1.9.1] - 2026-12-10`、`[1.10.0] - 2026-12-11`）各包
> `packages/*/CHANGELOG.md`。有实质条目：coding-agent（1.9.1：New Features 1 / Changed 2 / Fixed 5；
> 1.10.0：New Features 3 / Breaking 1 / Added 2 / Changed 4 / Fixed 5）、tui（修复 4）、ai（新增 2 / 修复 1）、
> mcp（修复 2）、codemode（新增 2）、durable（新增 3 / 变更 1 / 新增 1）、
> env（破坏性 1 / 新增 4 / 变更 1 / 修复 2）、chord（破坏性 2 / 新增 3）；agent / schema / telemetry 只有版本标题。
>
> **prux 基线**：`Cargo.toml` 的 `version` 已是 **1.10.0**，`migrations/sync.md` 与 `assets/models/**`
> 已由 `make sync-models` 同步到 1.10.0（以上均在工作区未提交的暂存改动里）。
>
> **本轮进度**：`assets/changelog/v1.10.0.md` 已新建（`cargo check` 不再因缺文件失败）：
> 1.1 / 1.2 / 1.3 / 1.4 / 1.5 / 1.6 与 2.1 / 2.2 已全部落码；3.1 / 3.2 结构性不适用，无需动作。
>
> **收录规则**：只收录 ① prux 已实现功能的 bug 修复/行为变更 ② 1.9.0→1.10.0 区间内 pi 新增的能力。
> prux 没有、且在 1.9.0 之前就已存在的 pi 能力（llama.cpp provider、Bedrock、chord / pi-env /
> Durable / schema / telemetry、npm 包安装面、Radius 会员体系）不逐条列，第四节汇总。

**状态标记**：🔧 应修/应移植　⚠️ 需对照 pi 逐项核对（口径可能已偏差或需实测）　✅ 已满足/无此问题（附理由）
❌ 结构性不适用（prux 无对应实现）　🆕 本区间新增的候选移植项

| 分组 | 条目 | 数量 |
|---|---|---|
| Bug 修复（A 会话导出与统计 / B 模型与缓存提示 / C MCP / D 项目上下文与编辑队列 / E 统计一致性） | 1.1–1.6 | 6 |
| 新增能力 | 2.1–2.2 | 2 |
| 移除与破坏性变更 | 3.1–3.2 | 2 |
| 结构性不适用 | 第四节 | 6 组 |

**本轮的取舍**：

1. **已修（bug 面）**：1.1 导出页统计、1.2 缓存提示的服务端模型 id、1.3 MCP 过期与退出收尾、
   1.4 上下文文件按真实路径去重、1.5 / 1.6 随之收口。
2. **已做（能力面）**：2.1 系统提示 `model` 段（按 ① 方案，切换模型时重建提示，不复刻 pi 那个
   stale 模型 bug）、2.2 `thinking_budget` 上限（目录 `compat.thinkingTokenBudgetField` → 新设置
   `thinkingBudgets` → 请求体顶层字段）。

---

## 一、Bug 修复（prux 已有功能，升级时应评估移植）

### A. 会话导出与统计

#### 1.1 ✅ 导出页 header 的 Tokens / Cost 只算 assistant 回复，缓存保温与摘要调用的账全丢

pi：`/export`、`/share`、`--export` 的 header 统计与 `/session` 对齐——tool result usage、缓存保温、
compaction、branch summary 全部计入（#12763），且成本优先用 `usage.cost.total`（供应商上报总额，
缺省回落到分项之和，兼容旧会话）。

prux 现状：`assets/export-html/template.js:1376` 的 `computeStats()` 只遍历 `entry.type === 'message'`
里的 assistant `msg.usage`；`toolResult` 只 `toolResults++` 不计 usage，`compaction` / `branch_summary`
只计数不计 usage，`usage_record`（缓存保温，见 `src/core/session_v4.rs` 的 `LaneRecord::UsageRecord`，
序列化 tag 是 `usage_record` 而不是 pi 的 `usage`）**完全没被识别**。而 `/session` 的实现
（`src/modes/tui/worker.rs:1443` `usage_cost_breakdown()` + `accumulate_session_usage()`）把这四类都算了。
所以同一个会话 `/session` 显示 3.20 USD、导出页显示 1.10 USD。

移植口径：只改 `template.js`，与 Rust 侧口径逐项对齐：

- assistant 消息：`addUsage(msg.usage)`；
- `toolResult` 消息：`addUsage(msg.usage)`（prux 的嵌套调用用量并进调用方 toolResult，见
  `agent_session.rs` 里 `usage: t.usage`）；
- `entry.type === 'usage_record'`：`addUsage(entry.usage)`（**注意不是 pi 的 `'usage'`**）；
- `entry.type === 'compaction'` / `'branch_summary'`：各 `addUsage(entry.usage)`；
- 成本累加加一路 `cost.total`：`Cost` 有 `total` 与 `totalFromProvider`（`src/core/provider.rs:1123`），
  分项之和 ≠ `total`（1h 缓存写入按 input 价 ×2 计，且供应商上报总额可能不同），所以总额必须用
  `usage.cost.total`，分项只用于展示。

**已落码**：`computeStats()` 里抽出 `addUsage(usage)` 就地累加 token 与成本（含 `cost.total`），
assistant / `toolResult` / `usage_record` / `compaction` / `branch_summary` 五个来源全部调用它；
`renderHeader()` 的 `totalCost` 改成读 `globalStats.cost.total`。`Models:` 一项顺带改成
`msg.responseModel || msg.model`（与 1.2 的字段语义对齐，见 1.6）。

### B. 模型与缓存提示

#### 1.2 ✅ 缓存未命中提示：prux 用**服务端返回的**模型 id 去查目录 TTL，别名网关下永远查不到

pi：`cache-stats` 的 `servedModelKey()` 统一用 `responseModel ?? model`（#13024）——缓存键属于服务端
真正服务的那个模型，配置名与服务名拼写不同（Copilot 的 `claude-opus-5.5` 实际由 `claude-opus-5-5`
服务）时不该被误判成「换了模型」。

prux 现状：两处不一致，正好是两个方向的错。

- 消息字段本身不统一：`completions.rs:1561` 写 `model: self.response_model.or(Some(model_id))`
  （completions 下 `model` 存的是**服务端**模型名），而 anthropic（`anthropic.rs:1583`）、
  responses、google、`agent_loop` 都写 `model: Some(model.model_id)` 并把服务名放 `response_model`。
- `src/extensions/cache_watch.rs:248` `usage_view()` 只读 `message.model`，`:278` `cache_ttl_ms()`
  拿它去 `provider_models(provider).find(id == model)` 查 `promptCache`。于是：
  completions 系走别名网关时 `model` 是 `claude-opus-5-5`（目录里没有）→ `cache_ttl_ms` 返回 `None`
  → **冷缓存与意外未命中两条提示全部静默失效**；anthropic 系则相反，`model` 是配置名，查得到。

移植口径（两件事一起做，否则只是把错挪个地方）：

1. 先统一 `AgentMessage.model` 语义为「请求的模型 id」，服务端模型只放 `response_model`
   （`completions.rs:1561` 改成与其它协议一致的写法）。
2. `cache_watch` 的 TTL 查询与「是否同一模型」判定都改成 `response_model ?? model`；
   `/session` 的成本分列（`worker.rs:1467`）已经在用 `response_model.or(model)`，继续沿用。

注意这是**显示层**：只影响两条提示与成本分列，不影响计费。

**已落码**：

1. `completions.rs` 的 finish 改成 `model: Some(model.model_id.clone())` +
   `response_model: self.response_model.clone()`，四个协议现在字段语义一致；thinking 重放
   （`is_same_model`）、`virtual_models::previous_route`、`session_search` 的模型归因因此都读到
   请求 id（以前 completions 下读到的是服务端别名）。
2. `cache_watch.rs` 的 `usage_view()` 改成返回 `TurnUsage { provider, model, served, view }`
   （`served = message.responseModel ?? message.model`）；`CacheStamp` 同时记 `model`（查目录 TTL）
   与 `served`（判「还是同一个模型」）。用例
   `served_model_id_is_used_for_the_same_model_check` 覆盖「目录查配置名、模型判定用服务端名」。

### C. MCP 生命周期

#### 1.3 ✅ Windows 上 MCP stdio 进程树会残留；prux 退出时根本不收尾

pi 在这个区间修了两件事（#12749，coding-agent 与 mcp 包各一条）：

- `StdioTransport.close()` 在「启动器退出但有个进程还攥着 stdout/stderr」时**永不 resolve** →
  退出 / `/reload` / 禁用某台 MCP 服务器时 prux 会挂住；pi 现在约 2.5 秒放弃。
- Windows 上经包装器（`cmd /c x.bat`、`npx`）起的服务器，宿主退出时整棵进程树残留。

prux 现状：

- prux 走 rmcp 3.13 的 `TokioChildProcess::graceful_shutdown()`，它有 `MAX_WAIT_ON_DROP_SECS = 3`
  的等待 + Unix 的 SIGTERM + 最终 `kill()`，**是有界的**；`disconnect()`（`manager.rs:607`）调
  `client.cancel().await` 而不是无超时的 `close()`。这条大致 ✅，但要在有 launcher 残留的场景实测一次。
- **Unix 有进程组**：`manager.rs:954` `command_wrap()` 给子进程挂 `ProcessGroup::leader()`，
  rmcp 丢 transport 时走 `killpg`，`npx` 之类包装器不留残。**Windows 只杀直接子进程**（同一函数里
  `#[cfg(not(unix))]` 分支什么都没挂）。
- **更根本的问题**：prux 退出前**根本不调用 `disconnect_all()`**——`invalidate_manager()`
  （`mcp.rs:191`）只是把缓存槽置 `None`，`disconnect_all()` 只在测试与 `/mcp test` 里出现。
  进程退出后 rmcp 的 Drop 里 `tokio::spawn(kill)` 在 runtime 关闭时未必跑得起来，所以 stdio 服务器
  （尤其 Windows 下的包装器与它拉起的孙进程）会活着留在系统里。

移植口径：Windows 分支给 `command_wrap()` 加 `process_wrap` 的 job-object 包装
（`process-wrap` 11.1 的默认 feature，`CommandWrap` 上 `wrap(process_wrap::tokio::JobObject)` 即可，与
`ProcessGroup::leader()` 互斥、按平台二选一）；并在 TUI / GUI 的正常退出路径显式 await 一次
`disconnect_all()`（TUI 主循环已把 `finish_all_open_operations` 之类的收尾放在那里，位置够）。

**已落码**：

- `Cargo.toml` 的 `process-wrap` 打开 `job-object` feature（只影响 Windows 构建，Unix 侧仍走
  `process-group`）；`command_wrap()` 的 `#[cfg(not(unix))]` 分支现在 `wrap(JobObject)`，
  job object 的 `start_kill` 是 `TerminateJobObject`，包装器与其孙进程一起收。
- `mcp.rs` 新增 `pub async fn shutdown_all()`：把管理器缓存槽 `take()` 出来并 await
  `disconnect_all()`（返回是否真的关过）；TUI（`modes/tui.rs` 退出收尾）与 GUI
  （`modes/gui.rs` 尾部）各在一个 `tokio::time::timeout(3s)` 里调一次——卡住的服务器不拖住退出。
- 「`StdioTransport.close()` 到点即返回」这条依赖 rmcp 自身的 `MAX_WAIT_ON_DROP_SECS = 3` 两段等待
  + 最终 `kill()`，prux 侧不需要额外超时；`disconnect()` 走的是有界的 `client.cancel().await`。

### D. 项目上下文与编辑队列

#### 1.4 ✅ 同一个 AGENTS.md 可能被注入两次（符号链接 / Windows 大小写）

pi：上下文文件的去重改成按**真实路径 + 平台大小写归一**判定（对 `PI_CODING_AGENT_DIR` 指到
`C:\Temp\demo` 而祖先目录拼作 `C:\Temp\Demo` 的情况同样生效）；同时「扩展发现」对同一个被符号链接的
扩展文件只加载一次，文件编辑的串行队列也按归一后的路径取键（#13004 / #12534 / #8116 / #13027）。

prux 现状：`src/core/context.rs:102` `load_project_context_files()` 的 `seen_paths`
（`:110`、`:131`）拿的是 `dir.join(filename)` 的**原始字符串**，没 `canonicalize`。所以
`agent_dir` 若是指向祖先目录的符号链接（或在 Windows 上只是大小写不同），同一个文件会以两个
不同字符串各注入一次，项目上下文里出现两份同样的规则，白烧 token。

扩展发现那半条 ❌——prux 的扩展是编译期静态注册（`#[distributed_slice]`），没有从磁盘扫扩展文件的路径。

移植口径：`seen_paths` 的键改成 `std::fs::canonicalize()` 的结果，取不到时回落到原始路径
（Windows 上再叠一层 `to_lowercase()`；`canonicalize` 本身已处理 8.3 短名与符号链接）。
顺便核对 `src/core/agent_session.rs:3267` `mutation_key()`：它对已存在文件做了 `canonicalize`，但对
**新建文件**（此时文件还不存在）会回落到未归一路径，于是同一新文件的两种大小写会拿到两把不同的锁、
并发写进去——pi 的 #8116 就是这个，prux 侧同样成立，改法是归一失败时也叠一层平台大小写归一。

**已落码**：

- `context.rs` 新增 `dedupe_key(path)`（`canonicalize` 成功用真实路径，失败回落到原路径），
  `load_project_context_files()` 的两处 `seen_paths` 都改用它。用例
  `tests/context_skills_prompt.rs::symlinked_agent_dir_does_not_duplicate_a_context_file`
  （`#[cfg(unix)]`）把 agent_dir 做成祖先目录的符号链接，断言只注入一次。
- `mutation_key()` 在 `canonicalize` 失败（新建文件）时于 Windows 上叠一层 `to_lowercase()`，
  同一新文件的不同大小写共用一条编辑队列。

### E. 统计一致性

#### 1.5 ✅ 服务端模型别名在成本分列里已处理，但「换了模型」的判定还没统一

见 1.2，两处同源。这里单列是因为 `/session` 的**分列**（`worker.rs:1443` `usage_cost_breakdown`）
与**提示**（`cache_watch.rs`）读的是不同字段，修的时候容易只改一处：分列用
`response_model.or(model)`，提示只读 `model`。统一到 1.2 的口径后两边一致。

**已落码**：随 1.2 一起收口——提示侧改读 `responseModel ?? model`，分列侧原本就是这个口径。

#### 1.6 ✅ 导出页的 `Models:` 一项要跟着 1.2 的字段语义改

`template.js` 的 `models` 集合原本取 `msg.provider/msg.model`——1.2 之前 completions 的 `model`
存的是服务端名，所以「碰巧对」；1.2 把 `model` 统一成请求 id 后，这里不改就会退化成配置名。

**已落码**：改成 `msg.responseModel || msg.model`，展示的仍是服务端真正服务的模型。

---

## 二、新增能力（1.9.0 → 1.10.0 首次出现）

#### 2.1 ✅ 系统提示里的 `model` 段：告诉模型「你是谁」

pi 1.9.1 新增（`9a71cb569`）：系统提示多一个 `<model>` 段，内容形如
`You are powered by the model GPT-6.3 Astra (id: gpt-6.3-astra, provider: openai).`，
`name === id` 时降级成 `provider: <provider>`。动机写在代码注释里：Qwen4 这类模型在提示里
看不到自己的名字时，agent 回合里约一半会跳过推理。1.10.0 顺手修了它的一个 bug：
扩展通过 `before_agent_start` 的 `event.systemPrompt` / `systemPromptOptions` /
`ctx.getSystemPromptOptions()` 拿到的仍是上一次 reload 时的模型，于是扩展用旧模型名重建的提示被
发给了新模型。

prux 现状：`src/core/system_prompt.rs:18` 的 `SystemPromptOptions` 没有模型字段，
`build_default_system_prompt()`（`:223`）与 `build_custom_system_prompt()` 都不产出 `model` 段。

移植要点（**不要照抄这一个段，得先解决「提示不跟随模型切换」**）：

- `compose_tools()`（`agent_session.rs:198`）只在 `Agent::new`、`rebuild_tools()` 里跑；
  `switch_model()`（`:1316`）**不重建系统提示**。直接加 `model` 段 = 原样复刻 pi 1.10.0 修掉的那个
  stale 模型 bug（切换模型后提示里还是旧模型名）。
- 两条路：① `switch_model()` 里也调一次 `rebuild_tools()`（成本是一次提示重建，可接受）；
  ② 或把 `model` 段做成请求期注入——`apply_context_with_system()`（`agent_loop.rs:485`）本来就会把
  `agent.system_prompt` 拼成 `[0]` 再发给扩展，可以在那里替换。①更贴近 pi 的语义（提示就是会话状态）。
- 扩展侧 prux 没有 `before_agent_start` 这个钩子（`ExtensionHook` 列了 14 个，没有它），
  对应的能力是 `ContextWithSystem`，它拿到的是完整 transcript 而不是 options 结构体，
  所以 pi 那条「扩展缓存了旧 options」的修复在 prux 无对应面。
- 注意事项：缓存保温（`cache_warmer`）取的是 `agent.system_prompt`，加了 `model` 段后
  保温请求会带上它，行为一致，不需要额外处理。

**已落码**（走 ① 方案）：

- `system_prompt.rs` 新增 `PromptModel { name, id, provider }` 与 `SystemPromptOptions.model`，
  `model_section()` 渲染为 `<model>\nYou are powered by the model …\n</model>`，默认与自定义
  提示词都追加；`name == id` 时降级成 `provider: <provider>`，`model` 为 `None` 时整段不出现。
- `compose_tools()` 多收一个 `Option<&ModelConfig>`，用 `prompt_model()` 查目录要展示名
  （查不到的自定义模型回退成模型 id）。
- `switch_model()` 末尾调 `rebuild_tools()`；`agent_loop::start_turn` 里 `prepareNextTurn` 换模型
  后同样重建一次。两条路径因此都不会把旧模型名发给新模型（pi 1.10.0 修的就是这个）。
- `agent_loop` 的 `apply_context_with_system()` 不需要动：它拼的 `[0]` 就是重建后的
  `agent.system_prompt`。
- 用例：`system_prompt::tests::model_section_reports_name_and_id`、
  `agent_session::tests::switch_model_rebuilds_the_model_section`。

#### 2.2 ✅ `thinking_budget` 上限：给「只有开关、没有档位」的模型兜个底

pi 1.10.0（catalog-only，`1685f685f`，修 #12996）：Qwen Token Plan 有两类模型问题——

1. 带 thinking 开关（`type: "toggle"`）的模型，因为 effort 值里没有 `"none"`，`off` 被推导成 `null`
   → `clampThinkingLevel(model, "off")` 掉到 `low`，用户关不掉思考。修法是这类模型把 `off` 置
   `undefined`（即「允许关闭」），因为 qwen 格式是用 `enable_thinking: false` 关的。
2. 只有开关、没有 effort 档位的 qwen3.6 / qwen3.7，思考不设上限，可能把整个响应预算吃光。
   修法是给这些条目加 `compat.thinkingTokenBudgetField: "thinking_budget"`，客户端按档位发
   顶层 `thinking_budget`。

prux 现状：

- 数据面已到位：`assets/models/**` 已同步，`qwen3.6/3.7` 四个套餐共 14 条带
  `thinkingTokenBudgetField: "thinking_budget"`；`deepseek-v4.x`、`kimi-k3.1-pro`、`qwen3.8-*`
  的 `thinkingLevelMap` 里已经没有 `"off": null`，prux 的 `supported_thinking_levels()`
  （`provider.rs:442`）对缺键按「允许」处理 → `off` 现在是可用的 ✅。
- **客户端完全没实现**：`src/core/provider/completions.rs:47` 的 `ChatRequest` 没有预算字段，
  `serialize_request_body()`（`:1009`）只注入 `max_tokens` / `samplingParams` / routing；
  `ModelConfig.thinking_budgets`（`provider.rs:360`）虽存在但**从没被赋值也没被读过**
  （`model_config_from_entry` 恒写 `None`，`model_resolver.rs:1024`），catalog 的
  `compat.thinkingTokenBudgetField` 也没被解析进 `ModelEntry`。

移植口径（缺一不可）：

1. `ModelResolver` 解析 `compat.thinkingTokenBudgetField` → `ModelConfig` 新字段
   （注意 catalog 里是**字符串**字段名，不是 bool；pi 另有已废弃的 `supportsThinkingTokenBudget`
   布尔别名，回落成默认字段名 `thinking_token_budget`，prux 目录里 0 条命中但用户
   `models.json` 可能照 pi 的写法写，两行成本就一并支持）。
2. 设置项 `thinkingBudgets: { minimal, low, medium, high }`（pi 的默认值：1024 / 2048 / 8192 / 16384，
   `MIN_ANSWER_TOKENS = 1024`）。prux 的 `settings_manager` 目前没有这个键，要新增
   `read_settings_thinking_budgets()`；写进 `rebuild_ctx` 与 `model_config_from_entry` 的调用点
   需要注意 `model_config_from_entry` 是「唯一构造点」，没有 settings 上下文，所以要么在该函数里
   直接读 settings（与它已经读 `read_settings_temperature()` 的做法一致），要么加参数——
   **照 temperature 的做法直接读**，别改签名（`proxy` 网关也在调它）。
3. 发送：`budget = min(budgets[level], max(0, ceiling - 1024))`，`ceiling = max_tokens ?? model.max_tokens`，
   `budget > 0` 时把 `thinkingTokenBudgetField` 的值写到请求体顶层。`xhigh`/`max` 先按 pi 的
   `clampReasoning()` 折成 `high`。只在 `reasoning_effort.is_some()` 时发（关闭档不发）；
   `ceiling` 未知时同样不发（pi 那里会算出 NaN 并被 `budget > 0` 挡掉，等价于不设预算）。
4. `off` 只发 `thinkingLevelMap.off` 的**字符串**值（pi 的 `typeof offValue === "string"` 判定）；
   prux 的 `can_disable()` 已经把 `Some(None)` 当不支持，语义一致 ✅。

**已落码**：

- `ModelEntry.thinking_token_budget_field` 解析 `compat.thinkingTokenBudgetField`（字符串字段名），
  `model_config_from_entry()` 把它与 `settings_manager::read_settings_thinking_budgets()` 一起写进
  `ModelConfig.thinking_token_budget_field` / `thinking_budgets`——后者只对声明了字段名的模型填，
  其余模型仍是 `None`（不改变已序列化的配置形状）。
- 设置项 `thinkingBudgets.{minimal,low,medium,high}`，默认 `[1024, 2048, 8192, 16384]`
  （`DEFAULT_THINKING_BUDGETS`），逐档回落：只覆盖写了的档位，`0`/非法值用默认。
- `ModelConfig::thinking_budget_for_level(level, ceiling)` 按 `min(budgets[level], ceiling - 1024)`
  算预算、`xhigh`/`max` 折成 `high`、算出来 `<= 0` 时不发；`ceiling` 取 `max_tokens ?? model.max_tokens`。
- `completions::apply_thinking_config()` 在启用档位时把预算写进 `ChatRequest.thinking_budget`，
  `serialize_request_body()` 按 `thinking_token_budget_field` 落到请求体顶层；关闭档不发。
- `assets/docs/settings.md` 的「模型与思考」表新增 `thinkingBudgets` 一行。
- 用例：`settings_manager::tests::thinking_budgets_fall_back_per_level`、
  `model_resolver::tests::thinking_token_budget_field_parses_into_model_config`、
  `completions::tests::thinking_budget_is_sent_only_for_declared_models`。

---

## 三、移除与破坏性变更

#### 3.1 ❌ codemode `reachesTools` 改为返回空 + `pendingNamespaces`

pi 1.10.0：codemode 脚本不再等「可能触达的 MCP 服务器」就绪；扩展经 `tool_call` 处理器晚注册的工具
不再被 `reachesTools` 看见（官方给出的替代是 `pi.registerPendingNamespace()`）；`codemode` 段里
连接中的服务器标成 connecting，`api()` 搜索会点名「还在连的命名空间」。

prux 现状：**没有 `reachesTools` 这个扩展宿主 API**（prux 的 `ToolLoadout` 是每请求算好的一份快照，
`script_tools` 由宿主填），也没有 `registerPendingNamespace` / `getPendingNamespaces`；
MCP 工具在 prux 里是**聚合成单个 `mcp` 工具**由脚本调用（`description.rs:308` 那一段明说
"scripts can call through the `mcp` tool"），不存在「某台服务器的工具还没到」这种命名空间级空洞，
所以这条破坏性变更在 prux 无面。脚本启动也从不等 MCP 就绪（`manager_for()` 惰性建连）→ ✅ 语义已一致。

#### 3.2 ❌ Radius 会员体系（memberships / 默认模型 / 启动 intro）

pi 1.9.1 引入 Radius（付费推理接入），1.10.0 把默认模型改成 `deepseek-v4.1-flash`、退掉 `balanced`
虚拟模型，并去掉开机一次性 Pi→Radius 介绍动画。prux 没有订阅体系、没有虚拟模型退场、没有 intro，
`virtual_models` 是 prux 自己的机制（`deepseek-flash` 等），与此无关。结构性不适用。

---

## 四、结构性不适用（prux 无对应实现）

| 上游包 | 本轮条目 | 说明 |
|---|---|---|
| `coding-agent` / `ai` | llama.cpp 的思考档位（从 chat template 的 `reasoning_effort_levels` 取档、`chat_template_kwargs.enable_thinking`、休眠/未加载模型保留档位）、GPT-6.3 Astra 上 `openai-codex` 的一半 | prux 的 `SUPPORTED_PROVIDERS` 里没有 llama.cpp，也没有 `openai-codex`（订阅登录改走 `openai` 的 Sign in with ChatGPT，见 `model_resolver.rs` 注释）。Astra 的数据面已随 `make sync-models` 到位，`off` 不可用由 `thinkingLevelMap.off: null` 表达，prux 的 `clamp_thinking_level` 已按此钳制 ✅ |
| `tui` / `coding-agent` | 普通（inline）模式复用未变化行、非 ASCII 折行/截断/覆盖层合成的 `Intl.Segmenter` 快路径、`visibleWidth` 宽度缓存、流式 Markdown 增量重排版 | 全是 JS 实现独有的性能问题。prux 的 TUI 只有备用屏 + ratatui 逐帧 diff，Markdown 已有块级缓存（`render/markdown.rs:106` `BLOCK_CACHE` + `take_block_cache_misses()`）✅ |
| `durable` | `FileSystem.openFileSearch`（后台遍历 + nucleo 打分）、`ToolRegistration.namespace` 覆盖所属扩展、提示段 key 规则放宽（未打标签的段 key 允许任意非空文本）、`pi.tool` v5、`NestedToolExecutionResult.structured` | prux 没有 Durable 运行时。其中两条 prux 已有等价物：工具的 `namespace` 是**按工具**声明的（`ExtensionTool::with_namespace`，`core/extensions/tools.rs:479`）✅；嵌套结果的结构化值也已实现（声明了 `output_schema` 时脚本直接拿结构化值，见 `codemode` 的 `Host::script_value`）✅。提示段在 prux 恒为 `<tag>…</tag>` 形式，没有「未打标签」概念 |
| `env` | 全部（`pi-env` 的 data/state/Tools 目录重构与 `pi-env paths`、kept terminals、文件搜索排序、`detectPlatform` 绝对路径校验、`openTerminal` 后立刻写入被丢） | prux 没有 `pi-env` 守护进程。prux 的 `terminal` 扩展是**本地** portable-pty 会话（`src/extensions/terminal.rs`），`ssh_remote` 是自起系统 `ssh`，都不涉守护进程协议，也没有「连接返回了但 pty 还没就绪」这段时序。「同深度下同名优先于前缀命中」这条 prux 已等价实现 ✅：`path_score`（`src/utils/fuzzy.rs:141`）只出分数，次级排序在 `path_suggest.rs` 的 `RankedCandidate::cmp`——分数降序 → 深度升序 → 路径长度升序 → 字典序，与 pi 的 `scoreEntry` + `sort` 三档完全一致 |
| `chord` | 全部（页面 base bundle 改 ES module、`preload`、lazy page modules、host 包路径限制、`AppApi.files`） | prux 没有 chord（Web 协作层） |
| `agent` / `schema` / `telemetry` | 只有版本标题 | 无条目 |

---

## 附录：逐条索引（1.9.0 → 1.10.0 全部条目 → 本文归属）

| 上游条目 | 归属 |
|---|---|
| ai：`claudeCodeToolNames`（OAuth 下用具名工具而非 Claude Code 名字） | 第四节（prux 从不改名，`convert_anthropic_tools` 用原名字下发，等价于 `false`）✅ |
| ai：新增 GPT-6.3 Astra（openai + openai-codex，价格/长上下文档/工具搜索） | 数据面已同步 ✅；openai-codex 部分见第四节 |
| ai：修 Qwen Token Plan 带开关模型的 `off` 被钳到 `low`、toggle-only 模型无预算上限 | 2.2 ✅ |
| tui：非 ASCII 折行、截断、覆盖层合成快路径 | 第四节 |
| tui：普通模式不再逐帧处理全部 transcript 行 | 第四节 |
| tui：`visibleWidth` 宽度缓存（1.9.1） | 第四节 |
| tui：流式 Markdown 增量重排版（1.9.1） | 第四节（prux 已有块级缓存 ✅） |
| coding-agent：Radius 会员体系 / 默认模型切 `deepseek-v4.1-flash` / 去掉启动 intro | 3.2 ❌ |
| coding-agent：系统提示新增 `model` 段 | 2.1 ✅ |
| coding-agent：导出页 header 计入全部 usage | 1.1 ✅ |
| coding-agent：长 transcript 的 resize/重绘变慢 | 第四节 |
| coding-agent：`pi update` 保留 Bun shebang | 第四节（prux 无 `pi update` 安装面，`update-check` 扩展只打印下载地址） |
| coding-agent：MCP stdio 关闭在 launcher 残留时挂住 | 1.3 ✅（依赖 rmcp 自带的有界关闭） |
| coding-agent：Windows 退出时 MCP 包装器进程树残留 | 1.3 ✅ |
| coding-agent：llama.cpp 思考档位（新增 + 修复） | 第四节 |
| coding-agent：GPT-6.3 Astra（New Features / Added 两条） | 第四节（数据面已同步 ✅；`off` 不可用由 `thinkingLevelMap.off: null` 表达） |
| coding-agent：破坏性——codemode `reachesTools` 返回空 | 3.1 ❌ |
| coding-agent：新增 `registerPendingNamespace` / `getPendingNamespaces` | 3.1 ❌ |
| coding-agent：codemode 脚本不再等 MCP 服务器就绪 | 3.1 ✅（prux 从不等） |
| coding-agent：修 `model` 段在模型切换后仍写旧模型（扩展侧） | 2.1 ✅（prux 切换模型即重建提示；扩展侧无对应面） |
| coding-agent：修缓存未命中提示按服务端模型 id 比较 | 1.2 ✅ |
| coding-agent：AGENTS.md 符号链接/大小写重复注入、扩展发现去重、编辑队列按归一路径取键 | 1.4 ✅（扩展发现那半条 ❌） |
| codemode：pending namespaces、`comparableName` / `findToolNamed` / `pendingNamespaceOf` | 3.1 ❌ |
| codemode：命名空间工具就绪后成员名仍按 `__` 分段忽略大小写/标点比对 | 3.1 ✅（prux 的 `glue.js` `comparable()` 已把名字压成小写去标点，`tools.MCP.Docs.Search` 直接命中） |
| mcp：`StdioTransport.close()` 到点即返回 | 1.3 ✅ |
| mcp：Windows 宿主退出时杀进程树 | 1.3 ✅ |
| durable：`openFileSearch`（1.9.1） | 第四节 |
| durable：`ToolRegistration.namespace`（1.9.1） | 第四节 ✅（prux 已按工具声明 namespace） |
| durable：提示段 key 规则放宽（1.9.1） | 第四节 |
| durable：pending namespaces / `pi.tool` v5 / `NestedToolExecutionResult.structured` | 第四节（结构化值 ✅） |
| env：路径重构（破坏性）、`pi-env paths`、目录 helper、文件搜索排序、`detectPlatform`、kept terminals、`openTerminal` 写入丢失 | 第四节 |
| chord：ES module base bundle + `preload`、lazy page modules、host 包路径、`AppApi.files` | 第四节 |
| agent / schema / telemetry | 只有版本标题，无条目 |
