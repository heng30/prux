# 扩展（Extensions）

prux 的扩展采用**编译期静态注册**：扩展作者用 Rust 实现 `Extension` trait（提供工具、事件钩子、斜杠命令、快捷键、CLI flag），再在应用入口处调用 `register_extension` 注册到全局注册表。扩展代码随 prux 二进制一起编译，无法在不重新编译的情况下增删——没有运行时加载、自动发现目录或热更新。

prux 的扩展模型只有一套：Rust trait + 全局静态注册表 + 启用/禁用状态 + 扩展模式。

## 核心概念

### 扩展接口

扩展分三类，都通过静态注册进入全局注册表：

- **`Extension`（工具/钩子扩展）**：提供模型可见的工具、事件钩子、斜杠命令、快捷键、CLI flag。如 `plan-mode`、`extra-themes`、`subagent`。
- **`FooterExtension`（底栏扩展）**：接管 TUI 底栏渲染，并接收 agent 内核事件。如 `footer(normal)` / `footer(minimal)` / `footer(rich)`。**互斥**：同一时刻至多一个 footer 生效。
- **`BannerExtension`（横幅扩展）**：干净启动时在 TUI 窗口顶部渲染一次性的 ASCII 横幅。如 `banner`。**互斥**：同一时刻至多一个 banner 生效。

三类扩展共用同一套启用状态与扩展模式，都出现在 `/extension` 面板中。

### 注册

在应用组装处调用注册函数（prux 主程序在 `main` 的 `extensions::register_all()` 里遍历 linkme 分布式切片、按 `priority` 降序统一注册）：

```rust
// 工具/钩子扩展
core::extensions::register_extension(extensions::plan_mode::PlanMode::new());

// 底栏扩展
core::extensions::register_footer_extension(extensions::footer::NormalFooter::new());

// 横幅扩展
core::extensions::register_banner_extension(extensions::banner::Banner::new());
```

注册时按 settings 恢复持久化的启用状态（默认启用；声明 `default_enabled() == false` 的扩展默认关闭，需 `enabledExtensions` 或 /extension 面板显式开启），并回调 `on_enabled_changed` 与 `on_registered`（接线命令/快捷键执行入口）。

### 分发顺序

内置工具（`read` / `bash` / `edit` / `write` / `grep` / `find` / `ls`）保持原实现不动；扩展作为独立第二层接入。工具调用**先查内置、再查扩展注册表**。`registered()` / `registered_footers()` / `registered_banners()` 只返回「已启用且当前模式可用」的扩展，因此钩子分发、工具分发、底栏/横幅渲染、命令/快捷键候选都自动按状态过滤。

## 内置扩展

| 扩展名 | 类型 | 说明 |
|--------|------|------|
| `footer(normal)` | footer | 默认底栏：行 1 工作目录（含 git 分支），行 2 token/缓存/费用/上下文统计 + 模型名 |
| `footer(minimal)` | footer | 只显示模型行（normal 的第二行） |
| `footer(rich)` | footer | 富底栏：分支/模型/上下文 + token 速率/费用/目标标记 🎯/计划模式标记 📋/交互数/耗时/工具调用计数/LLM 调用计数 📨 |
| `banner` | banner | 启动横幅：干净启动时窗口顶部左侧显示内嵌的 ASCII art（`accent`），宽度足够时 art 右侧 4 列间隔处画竖线 + 6 行信息区（版本加粗显示、描述、常用工具、`/extension` 提示、快捷键提示）；顶部/底部各 2 行、左侧 4 列 padding；声明 `Minimal`（即所有扩展模式都可用）；首次提交输入后隐藏 |
| `extra-themes` | 扩展 | 把编译期嵌入的额外主题同步进 `agent_dir()/themes`（见 [themes.md](themes.md)）；启用写入、禁用删除，内容幂等、不覆盖外部定制 |
| `skills` | 扩展 | 统一的技能管理面板（`/skills`）：列出全部技能（含尚未落盘的扩展技能），空格切草稿、`Ctrl+S` 写 `settings.json` 的 `skills` 过滤数组并重建 skill 工具、回车看详情（SKILL.md 头信息 + 来源 + 路径）。随二进制分发的**扩展技能**（编译期内嵌）默认不落盘，开启时「检查并创建」到 `agent_dir()/skills/<name>/**`（已存在不覆盖）。**默认启用**。详见 [skills.md](skills.md) |
| `downloader` | 扩展 | 外部工具（`fd` / `rg`）的安装与状态展示：`/download fd\|rg` 缺失时直接下载、已存在时弹选择面板（重装 / 取消）、下载中只提示、未知工具与多余参数报错；裸 `/download` 切换本扩展的 dock 段显隐（对齐 plan-mode `/todos`、proxy `/proxy`，不控制整个面板），段内每行是「状态点 + 工具名 + 版本 + 位置」（仅 PATH 命中的系统副本会标 `(system)`）。**默认启用**（工具可用性属于开箱能力）；禁用只影响该命令与 dock 段，启动时的缺失检测与提示（不自动下载）不受影响 |
| `update-check` | 扩展 | 启动时异步检查 GitHub 最新 release（`heng30/prux`），有新版本就在**输入框下方**弹出选择面板（`Open download page` / `Ignore` / `Don't ask again`；↑↓ 选择、Enter 确认、Esc/Ctrl+C 关闭）。`Ignore` 只关掉本次提示，`Don't ask again` 把版本写进 `settings.json` 的 `skipUpdateVersion`（只抑制该版本，之后更新的版本仍会提示）。`--offline`/`PRUX_OFFLINE` 跳过检查，网络失败静默。**默认启用**。另提供 `/update check`（异步检查并在聊天区输出当前/新版本与下载地址）与 `/update open`（直接打开最新 release 下载页，不比较版本） |
| `cache-usage` | 扩展 | 历史会话的 prompt cache 命中率：`/cache-usage [all] [<provider>]`。数据源就是会话文件里的 `Usage`（assistant 消息 + compaction / branch_summary 条目），命中率口径 `cacheRead / (input + cacheRead + cacheWrite)`——与底栏同式。空参只统计**当前会话**，`all` 统计全部已存会话（`agent_dir()/sessions` 下各工程合并，按修改时间取最新 200 份），`<provider>` 只统计该 provider 的样本（provider 是跨会话概念，因此同样读全部已存会话）。覆盖面板画总量条形图（24 格）+ 24 档趋势 sparkline + 各 provider / 各会话分列；fork 出来的重复条目按「条目 id + 时间戳 + provider + 用量」去重。只读会话文件，不发网络请求。**默认不启用**（`Dev` / `Creator` 模式） |
| `cache-watch` | 扩展 | 提示 prompt cache 的两种异常：**缓存已冷**（提交新一轮输入时，距上次写入缓存的请求已超过目录 TTL）与**意外未命中**（本次没有命中任何缓存却重新写入，且上次写入仍在 TTL 内），经聊天区系统消息提示（不落库、不进模型上下文）。TTL 与保温判据同源（目录 `promptCache.{short,long}`，按 `PRUX_CACHE_RETENTION` 选档）；开启保温时缓存通常不会冷，因此冷警告主要出现在保温关闭或空闲超过 TTL 之后。同一份缓存只提示一次。**默认不启用**（`Dev` / `Creator` 模式） |
| `doctor` | 扩展 | provider 网络可达性诊断：`/doctor [summary]` 对目录里每个 provider 的第一个 chat 模型发一个**不带凭据**的 `HEAD`（并发上限 16、单请求 10s），判定链路是否通——**有 HTTP 响应就算网络可达**（探的是 base URL，`404` / `405` 这类「路径没处理器」的响应同样证明连接与 TLS 都通：`2xx` / `401` / `403` / `405` 是预期结果，其它状态码标 `status not OK`），只有请求本身失败才记 `timeout` / `dns error` / `connect error`；`/doctor summary` 只给可达/失败计数与失败清单。面板末尾的 environment 段给出版本、`agent_dir()`、探测目标数与 `http_proxy` / `https_proxy` / `all_proxy` / `no_proxy` 的 set/unset（大小写不敏感，**不回显值**）。`--offline` / `PRUX_OFFLINE` 不发请求，只显示 environment 段。**默认不启用**（`Dev` / `Creator` 模式） |
| `btw` | 扩展 | 只读旁问：`/btw <问题>` 打开 `BTW` 面板（占据输入区、主页输入框隐藏），面板自带一行 `btw>` 输入框、打开即聚焦，可直接回车连续追问（Esc / 空回车关闭），**不进会话、不改上下文**——送给模型的只有最近 4 条 / 4000 字以内的摘录、此前的旁问轮次加一段只读系统提示（一次性请求，不带工具、不写会话；答案晚到时若面板已关或换了问题就丢弃）。**默认不启用**（`Dev` / `Creator` 模式） |
| `recap` | 扩展 | 一行会话小结：`/recap` 把最近 12 条 / 12000 字摘录交给一次独立的一次性请求，结果规整到 ≤120 字（去前缀/引号后硬截断）作为**系统消息**推到聊天区。**不进会话、不改上下文**；没有后台任务/开关/落盘，只在显式执行时花一次模型请求。**默认不启用**（`Dev` / `Creator` 模式） |
| `auto-title` | 扩展 | 会话自动命名：首轮结束后用一次短请求（首条用户输入 + assistant 开头一段正文）生成一行会话名，写入会话名 fact，侧栏与状态栏随之显示「这个会话在干什么」。只碰主 agent 的首轮——已带消息恢复的旧会话、以及 `/name` 改过名的会话一律不动；请求失败退回用户输入的前几个词。`/title [<名字>]` 给当前会话起名（不带参数让模型起，带参数直接用它当名字），`/title set --provider <p> --model <m>` 可改用命名专用模型（存 `agent_dir()/extensions/auto-title.json`，`/title unset` 清除）。**默认不启用**，需在 `/extension` 面板开启 |
| `doc-helper` | 扩展 | 精简系统提示词：启用后从默认系统提示词移除整段 prux 文档描述（README/docs/examples 指针 + 主题映射），改用 `/help <question>` 按需提问——把**同一段**文档描述当作一条普通 user 消息投出（不动系统提示词，保护缓存命中率）；无参 `/help` 只列出文档主题。**默认不启用**，需在 `/extension` 面板开启 |
| `hooks` | 扩展 | 外部命令生命周期钩子：`agent_dir()/extensions/hooks.json`（键 = 事件名，`PreToolUse` / `PostToolUse` / `UserPromptSubmit` / `Stop`）驱动你的 shell 命令，JSON 信封走 stdin，按退出码与 stdout JSON 决定继续 / 拒绝 / 要求确认 / 改写入参 / 覆盖工具结果 / 续跑一轮。配置了才生效，一条坏钩子只会被跳过并在 `/hooks` 里报原因。**默认不启用**（`Dev`/`Creator` 模式可用）。详见 [extensions/hooks.md](extensions/hooks.md) |
| `permissions` | 扩展 | 工具调用的集中式权限门控：五层策略（`path` 横切路径 / `external_directory` 工作目录边界 / `domain` 主机 / 按工具 / `bash` 命令模式）按 **most-restrictive-wins** 组合，值为 `allow` / `ask` / `deny` 或 `{action, reason}`，一张 pattern 表内 last-match-wins。策略在 `agent_dir()/extensions/permissions/config.json`（项目配置 `<cwd>/.prux/extensions/permissions/config.json` 仅在项目受信任时加载）。命中 `ask` 时弹确认面板（`Approve once` / `Approve for this session` / `Deny`），走的是扩展**等待式提问** `ask_prompt`（异步工具前钩子）；面板拿不到答复（Esc / 超时 / 非交互运行 / 已有别的确认在等）一律按拒绝处理，`/permissions allow <surface> <pattern>` 作为非交互兜底，且放行**不会**覆盖 `deny`。bash 命令按语句切分逐条判定（含 `$(…)` / 反引号 / 子 shell 里的命令、字面 `cd` 之后的路径、重定向目标），`bash -c` / `eval` / `sudo` / `xargs` / `find -exec` / 解释器 `-c` 这类看不透的包装一律按 `ask` 处理。`domain` 层只看 `http://` / `https://` 绝对 URL 的主机名（bash 的每条语句各抽一次，其它工具递归遍历入参 JSON），按小写主机名匹配，有端口时也可写 `host:port`；裸域名与其它协议不参与判定。`/permissions show\|allow\|drop\|allowlist\|init\|log\|reset`。**默认不启用**（`Dev`/`Creator` 模式可用）。详见 [extensions/permissions.md](extensions/permissions.md) |
| `rtk` | 扩展 | 每次 `bash` 调用前跑外部 `rtk rewrite`，用 [rtk](https://github.com/rtk-ai/rtk) 给出的紧凑等价命令执行，压缩工具输出。**全程 fail-open**：二进制缺失 / 超时 / 输出为空 / 退出码不认，都按原命令执行；但启用后若 PATH 上没有 `rtk` 会报错一次并给出下载地址。改写发生在权限判定之前，`permissions` 看到的是真正要执行的命令。**默认不启用**（`Dev`/`Creator` 模式可用）。详见 [extensions/rtk.md](extensions/rtk.md) |
| `sandbox` | 扩展 | OS 级命令沙箱：启用时探测后端（Linux `bwrap` / macOS `sandbox-exec`，并真跑一次 `true` 验证），把 `bash` 工具的每次执行包进内核边界——文件系统全局只读、只有本次工作目录与系统临时目录可写、网络放行。探测失败**不退回无沙箱执行**，而是装上「一律拒绝启动」的包装器并给出原因，要恢复无沙箱执行得显式关掉本扩展。`/sandbox` 打印当前后端 / 可写目录 / 网络状态。与 `permissions` 互补：那个是执行前的静态判定，这个是内核层边界。**默认不启用**。详见 [extensions/sandbox.md](extensions/sandbox.md) |
| `leak-guard` | 扩展 | 凭据外发检测：每次请求前扫每条消息的文本块、每次工具调用前扫入参 JSON，命中换 OpenAI / Anthropic / GitHub / GitLab / AWS / Slack / Google / Stripe 的 key、JWT 形状 token、私钥块，或「长度 ≥32、大小写与数字齐全、Shannon 熵 ≥4 bits/字符」的高熵串（纯 hex 跳过）。档位 `warn`（默认，只提示）/ `block`（请求前的命中替换成 `[REDACTED:<类别>]`，只作用于本次请求；携带凭据的工具调用直接拒绝，并把命中的类别回给模型）/ `off`；思考块只扫不改——它的文本带签名，改了签名就失效。同一 `(类别, 片段)` 只提示一次；提示里附命中片段的首尾预览，便于定位触发源。档位存在 `agent_dir()/extensions/leak-guard.json`，`/leak-guard [warn|block|off]` 设档、裸 `/leak-guard` 打开扩展设置面板。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `injection-guard` | 扩展 | 提示注入检测：每条工具结果（`web_search` / `fetch_content` / `read_doc` / 远端读取 / `bash` 的 `curl` 输出等）都按模式表打分——`ignore previous instructions`、`disregard …`、`reveal your system prompt`、角色劫持（`you are now …`）、聊天模板标记（`<\|im_start\|>` / `[INST]` / `<<SYS>>`）、行首角色标记（`System:`）、`new instructions:`、`do not tell the user`、外传数据、HTML 注释里的指令。总分 ≥3 才在聊天区提示一次（不落库、不进模型上下文），**不改写结果**——改写会破坏 diff 与代码块的精确性。同一工具 + 同一段结果只提示一次。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `plan-mode` | 扩展 | 只读探索模式：禁用 `edit`/`write`、`bash`/`powershell` 白名单、`Plan:` 编号步骤 + `[DONE:n]` 进度跟踪（`/plan [text]`、`/todos`、`Alt+P`、`--plan`）。**默认不启用**，需在 `/extension` 面板开启 |
| `ask-user-question` | 扩展 | 结构化问卷：模型调 `ask_user_question` 弹出 1–4 题的覆盖层面板，每题 2–4 个写好的选项（单选 / 多选），每题末尾自动带一行 `Type something.` 自由作答，`n` 写逐题备注、提交页写全局备注；答案以结构化数据（`details.answers[]` / `globalNote` / `unanswered`）回到同一轮。没有 UI 时工具直接报 `no_ui`。**默认不启用**，需在 `/extension` 面板开启。详见下文 |
| `goal` | 扩展 | 持久化自主目标：`/goal [--tokens 50k] <objective>` 设置长期目标，agent 持续工作直到完成/暂停/清除/预算耗尽。裸 `/goal` 开关停靠面板，`/goal pause\|resume\|clear` 换挡；提供 `create_goal`/`get_goal`/`update_goal` 工具。**默认不启用**，需在 `/extension` 面板开启 |
| `vet` | 扩展 | 收工前的项目检查闭环：主 agent 结算前自动跑配置的检查命令（测试 / lint / 类型检查），有阻塞失败就把失败输出注入上下文并**继续修**，直到全绿 / 用满 `maxIterations` / 发现同一条失败重复。只在主 agent、本回合改过文件、无排队输入且未中断时动作；`optional` 检查失败只报告。`diffScoped`（缺省开）先按 `git status` 的改动面筛检查——只改 `.rs` 就只跑 `cargo` 那几条，只改文档就一条都不跑，依赖清单 / lock 文件 / `Makefile` 改动则全跑；认不出语言的命令（`just check`、复合命令）永远跑，非 git 仓库退回全量；`/vet run` 手动路径不受影响。配置在 `agent_dir()/extensions/vet.json` 与受信项目的 `.prux/extensions/vet.json`（项目覆盖全局），命令 `/vet settings\|run\|status\|detect\|add\|remove\|reset`，设置面板调 `autoRun`/`maxIterations`/`timeout`/`announce`/`requireEdits`/`diffScoped`。**默认不启用**（仅 `Dev` 模式可用）。详见 [extensions/vet.md](extensions/vet.md) |
| `pr` | 扩展 | 交付一个 PR：`/pr run` 时按需建 `prux/<日期>-<时分>` 分支、提交（提交信息与 PR 标题/正文都由模型生成，写不出来才回落会话摘要）、推 `origin`、开 PR（这条分支已有 PR 就复用），然后轮询到全绿 / 有阻塞 / 超时，把结论贴回聊天区。`/pr new` 走同一条路但**不查已有 PR**：总是新建分支、开一条全新的 PR。**只有手动命令会交付**：没有结算边界钩子，也不把 CI 失败喂回模型——CI 红了就列出血的检查与 `CHANGES_REQUESTED` 评审，你让 agent 修完再跑一次，同一个 PR 被更新。当前在基线上才新建分支（判定顺序：配置的 `base` → `origin/HEAD` → 约定俗成的 `main`·`master`·`trunk`），已在 `prux/...` 上则续在同一条分支；工作区干净且没有未推送提交时不做事。三条不越的线：**不自动 merge**、**不自动交付**、**不猜远端**（没 `origin` / `gh` 没登录 / 探测不出默认分支就停下报原因）。配置在 `agent_dir()/extensions/pr.json`（`timeoutSecs` / `pollSecs` / `base` / `draft`），命令 `/pr status\|run\|new`。**默认不启用**（仅 `Dev` 模式可用），会写 git 历史并推远端。详见 [extensions/pr.md](extensions/pr.md) |
| `review` | 扩展 | **入站**评审：`/review <PR 或 issue URL> [--comment]` 把别人的 PR / issue 拉进来审——`gh` 取元数据与 GitHub 自己的三点 diff，在 `agent_dir()/extensions/review/<目标>/` 用 `git init` + `git fetch --depth 1 refs/pull/<n>/head` 开一份只读副本（不建 worktree、不写远端引用、不切用户分支），再把评审简报（副本绝对路径 + diff + 改动清单 + `file:line` 口径）作为用户消息交给 agent；`--comment` 时在**结算边界**把这一轮最后一条回答作为评论发回去，正文首行带 `<!-- prux-review:v1:<hash> -->` marker（哈希 = 目标 + 会话 id）：投递前按 marker 查重、命中就复用链接，发完再复核落地，扫不到报 `unconfirmed` 并**拒绝重发**。`/review status` 看目标 / 副本路径 / 回帖状态，`/review clean` 删掉全部副本，`/review prs <仓库> [N-M]` 把仓库 open 的 PR 列成 markdown 表格（地址形如 `owner/repo#12`，`N-M` 是 1-based 的第 N 到第 M 条，缺省全部）。不提供模型可见工具、不改 PR、不合并；只用 `gh` 的登录态。**默认不启用**（仅 `Dev` 模式可用）。详见 [extensions/review.md](extensions/review.md) |
| `acp` | 扩展 | 编辑器协议后端：`prux acp` 注入一个子命令，在 stdin/stdout 上讲 ACP（NDJSON + JSON-RPC 2.0），让 Zed 这类编辑器直接驱动**同一个** agent——同一份模型链、工具表、会话文件与扩展钩子。支持 `initialize` / `authenticate` / `session/new` / `session/prompt` / `session/cancel`，流式输出走 `session/update`（文本增量、思考增量、工具调用起止）；`session/prompt` 执行期间同时听 stdin，取消即时生效。客户端在 `initialize` 里广告了 `clientCapabilities.elicitation.form` 时，`ask_user_question` 的问卷走 `elicitation/create`（form 模式，客户端渲染成表单）；没广告的客户端退化到 `session/request_permission` 逐题单选（多选与自由作答表达不了，那几题作为未作答报告）。其余等用户作答的选择面板（如权限门控）同样走 `session/request_permission`。**单会话**（`session/new` 返回 bootstrap 已打开的会话），不支持 `session/load`，prompt 只取文本块。不给模型加工具、不订阅任何钩子——不开 `prux acp` 时它什么都不做。**默认不启用**（`Dev`/`Creator`/`All` 模式可用，`Minimal` 模式下子命令不存在），需在 `/extension` 面板开启 |
| `rpc` | 扩展 | JSONL RPC 服务端：`prux rpc` 注入一个子命令，在 stdin/stdout 上「一行一条 JSON」——stdin 是命令（提问 / 查状态 / 换模型 / 管会话 / 跑压缩），stdout 是命令响应 + **完整的 agent 事件流** + 扩展 UI 记录，任何语言或 IDE 都能驱动同一个 agent（同一份模型链、工具表、会话文件与扩展钩子）。`prompt` 回 `started`/`queued`/`handled` 后继续从事件流读结果，等 `agent_settled` 才算空闲；`prompt` 与 `compact` 独占 agent 期间仍接得下 `steer` / `follow_up` / `abort` / `clear_queue` / `abort_bash`，其余命令回「正在处理」。扩展 UI 用 `select` / `notify` / `setStatus` 双向往来（`ask_user_question` 的问卷逐题翻成 `select`，多选表达不了时那几题按未作答报告）。`bash` 只执行并回结果，不写进上下文；关停靠关闭 stdin。不给模型加工具、不订阅任何钩子——不开 `prux rpc` 时它什么都不做。**默认不启用**（`Dev`/`All` 模式可用），需在 `/extension` 面板开启。详见 [extensions/rpc.md](extensions/rpc.md) |
| `ponytail` | 扩展 | 懒资深开发者模式：每次请求前把「最小完整改动」规则追加到**系统提示**末尾（只影响本次请求，不写进会话历史、不进压缩上下文），并按档位调强度——`/ponytail lite\|full\|ultra\|off` 设本会话档位，裸 `/ponytail` 在关闭时开启、在开启时报告当前档，`/ponytail status` 同时报默认档，`/ponytail default <档位>` 把默认档写进 `agent_dir()/extensions/ponytail.json` 的 `defaultMode`；本会话档位记在会话自定义条目（`ponytail-mode`）里，恢复/切换会话时重放。规则梯子：这东西需要存在吗 → 仓库里已经有了吗 → 标准库/平台原生有吗 → 已装依赖有吗 → 能一行写清吗 → 最小实现；但信任边界校验、防丢数据的错误处理、安全、无障碍**不许省**，带分支/循环/解析/钱/安全的逻辑要留一个小测试，刻意的简化用 `shortcut: <上限>, <何时升级>` 注释标注。另提供四个子命令投递检查清单：`/ponytail review [目标]`（改动审查）、`/ponytail audit [目标]`（全仓审查）、`/ponytail debt [标记词]`（`shortcut:` 债务账本）、`/ponytail gain`（benchmark 记分牌），正文随二进制内嵌、直接投递给模型，不落盘、不依赖技能目录；回合运行中投递清单会作为 steer 插进当前回合。`/ponytail help` 是档位与命令速查卡，直接在终端里打印出来（含表格的 Markdown 渲染），不投递给模型、不进会话历史、也不消耗回合。**默认不启用**（仅 `Dev` 模式可用） |
| `subagent` | 扩展 | 子代理：`Agent` / `get_subagent_result` / `steer_subagent` 工具，外加确定性编排器 `SubagentWorkflow` 与 `/agents` 命令。**默认不启用**，需在 `/extension` 面板开启。详见 [extensions/subagent.md](extensions/subagent.md) |
| `loop-detect` | 扩展 | 纯检测：实时检测模型自身的循环行为（流式 thinking/output 字符级与语义循环、跨轮推理停滞、工具调用序列循环），命中即 `AbortRun` 终止整个 run，并在聊天区发一条系统消息说明终止理由。不向会话写入模型可见内容、不改写/检索历史。配置在 `agent_dir()/extensions/loop-detect.json`，`/loop-detect` 打开扩展设置面板（无参数；预设档位、Space/Enter 循环切换、立即落盘）、`/loop-detect reset` 清状态。**默认不启用**，需在 `/extension` 面板开启 |
| `hang-detect` | 扩展 | 假死看门狗：run 进行中超过 `timeoutSecs`（等待模型）或 `toolTimeoutSecs`（工具执行中）没有任何 agent 事件，即认定假死，经 `RestartRun` 中止当前回合并**立即重开一轮**——新一轮的 user 批次 = 恢复引导消息 + 运行中 steer 注入箱（follow-up 保持「settle 后才发送」的语义，留在队列里不动）；连续恢复超过 `maxRecoveries` 次仍假死时退化为只 `AbortRun`（不重启）。计时心跳由独立后台线程驱动（注册时启动一次）。配置在 `agent_dir()/extensions/hang-detect.json`，`/hang-detect` 打开扩展设置面板，`/hang-detect status`、`/hang-detect timeout\|tool-timeout\|recoveries <n>`、`/hang-detect reset`。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `processes` | 扩展 | 后台进程监督：`background_bash` 把命令丢到后台并立即返回 `job-N` + pid + 日志路径（stdin 接 null，stdout/stderr 写日志，不继承终端；Unix 上自成进程组），`read_process_output` 读输出**快照**（不消费日志，可反复读；省略 `id` 列全部 job），`stop_process` 杀整个进程组；`/ps` 三段式切换停靠段显隐（对齐 `/todos`），`/ps list` 打印清单，`/ps stop <id>`、`/ps clear`。同时最多 64 个运行中的 job，job 不随回合结束消失，禁用扩展时全部停掉。**完成唤醒**：job 结束时给会话投一条 `[bash-done] job-N …` 通知（状态 + 耗时 + 命令行 + 日志路径）——空闲时直接起一轮，忙碌时在下一个 turn 的请求前注入，模型不必轮询 `read_process_output` 才知道命令跑完了；同一条通知只投一次。**默认不启用**（`Dev` 模式可用） |
| `hardware` | 扩展 | 手册检索 + 直连板子。资料放 `agent_dir()/extensions/hardware/datasheets/`，**一块芯片或板子一个目录**：PDF、板卡照片这些原件与拆出来的章节 `.md` 放在同一个目录里，外加一份 `overview.md` 总览。`hardware_datasheet_import` 负责导入——PDF 按**书签（目录）**拆成 `-chNN-<章节>.md`，没有书签就整本写一份 `full text`（只抽文本层，内置 `pdf-extract` 为主，它解析失败时回落 poppler 的 `pdftotext`；没有文本层的没有文本层的扫描件直接报错让用户改用 `read_doc`，原理图这类只有零散标签、成不了句的图纸也只留原件不产章节），`hardware_datasheet_tidy` 再把生成的章节交给当前模型复核（删页眉页脚、页码、水印碎片、目录页与图上散落的引脚名与编号，表格与参数原样保留；手写文件不动），图片只存原件（看丝印 / 接线用 `read` 的视觉模型），每次导入重建总览。`hardware_search` 先查文本（收 `.md` / `.markdown` / `.txt` / `.csv` / `.tsv` / `.json` / `.rst` / `.adoc`），按词元给每个块打分（中日韩按二字组合展开），返回 `file:line` + 片段正文，命中在路径里的块额外加权，可选 `path` 前缀过滤与 `limit`；文本没命中时列出目录里的 PDF 与图片，并指明该用 `read_doc` 还是 `read` 打开；引脚别名就是 `pins.csv` 的一行（`PA9,USART1_TX,TIM1_CH2`），没有第二套映射机制。探针通道（`probe-rs`）：走系统里的 `probe-rs` 命令，需要先装好——`cargo install probe-rs-tools --locked`，或用 <https://probe.rs/docs/getting-started/installation/> 的预编译二进制；Linux 另需 <https://probe.rs/docs/getting-started/probe-setup/> 的 udev 规则，否则探针列不出来。没装时工具结果里直接给出这些安装步骤。`hardware_board_info` 读芯片名与架构、`hardware_memory_map` 列 RAM/Flash、`hardware_memory_read` 渲染 hex dump；没配置板卡时 `hardware_board_info` 会先列出连着的探针并让 probe-rs 自己认芯片，`hardware_update_board` 把探测结果写进配置（写前先在确认面板里问一次，未获批准不写；同名板卡只更新 `chip`，其余键保留；ESP32 系列靠自带 USB-JTAG 即可识别），无探针时才回落内置板卡表（`nucleo-f401re` / `nucleo-f411re` / `arduino-uno` / `arduino-mega` / `arduino-uno-q` / `esp32` / `rpi-gpio`）。引脚：`gpio_read` / `gpio_write` / `hardware_capabilities` 走串口行分隔 JSON 桥接固件或本机 `127.0.0.1:9999` 的 Uno Q Bridge，`gpio_rpi_*` / `rpi_system_info` 直接操作树莓派 BCM 引脚（仅 Linux）。烧写：`hardware_flash`（探针，走 `probe-rs download --verify`，破坏性；默认按扩展名选镜像格式，`format` 可用 `auto` / `elf` / `hex` / `bin` / `uf2` / `idf` 覆盖——ESP-IDF bootloader 布局的 ESP 固件（ELF 把 flash 段映射到 0x42000000，没有 flash 算法覆盖得到）要用 `idf`，默认 `elf` 报错时会直接点出这一条）、`pico_flash`（UF2 拖放，破坏性）、`arduino_upload`（`arduino-cli`）；MicroPython 板子用 `device_read_code` / `device_write_code` / `device_exec`（`mpremote`）。串口路径限白名单（`/dev/ttyACM*` / `/dev/ttyUSB*` / `/dev/tty.usbmodem*` / `COM*`），每次调用重开端口。配置在 `agent_dir()/extensions/hardware/config.json`，一个数组、每块板子一项（`board` / `chip` / `fqbn` / `devices` / `baud`），多块芯片不同的板子各带自己的 target、`arduino-cli` FQBN、设备与波特率；同名板卡只认第一项；启用扩展时自动建好 `datasheets/` 目录（含一份 `example-datasheet.md.template` 写法示例）与 `config.template` 示例，`config.json` 缺失时写入 `[]`，已存在的文件不动。`/hardware` 打印资料目录、板卡配置与工具列表。`hardware_project_template` 按芯片给出推荐依赖：传入 `chip`（ESP32 / C2 / C3 / C6 / H2 / S2 / S3、STM32、nRF52 / nRF5340、RP2040、RP2350、SAM D21、AVR）返回 `Cargo.toml`、`.cargo/config.toml` 与 `rust-toolchain.toml` 的内容，该芯片有 embassy HAL 时就带 embassy 栈（ESP32 走 `esp-hal` + `esp-rtos`，ARM 各族走 `embassy-stm32` / `embassy-nrf` / `embassy-rp`），没有就退回裸机 HAL 并说明；版本在调用时从 crates.io 索引取最新稳定版，取不到才用内置基线，并在结果里点名。所有工具都是延迟工具（需 `tool-search` 启用）。**默认不启用**（仅 `Dev` 模式可用） |
| `notify` | 扩展 | agent 整轮结算（busy → idle，`agent_settled`）时执行一条外部通知命令。**只在真正空闲时通知**：结算时若仍有排队用户输入（steer / follow-up），UI 会立刻起下一轮，此时跳过通知，等队列排空、最后一次结算才发（耗时因此按整段忙碌期统计）。配置在 `agent_dir()/extensions/notify.json` 的 `settledCommand`（如 `notify-send prux "${message}"`），`${message}` 替换为程序生成的**固定文案** `会话名 · 状态 · 耗时`（如 `my-session · completed · 1m12s`；会话名未命名时回落 `prux`，状态取本轮最后一条 assistant 的 `stop_reason` → `completed`/`error`/`aborted`，耗时为整段忙碌期 `agent_start` → 空闲 `agent_settled`）。命令不经 shell、按空白切词后直接 `spawn`，`${message}` 保持单个参数（文案含空格也不会被拆开）；模板不含占位符时文案作为末位参数追加。`/notify show` 打印当前 `settledCommand`，`/notify settled <command>` 写入配置（如 `/notify settled notify-send prux ${message}`），`/notify reset [all|settled]` 清空命令（`all` 清全部、`settled` 只清 settledCommand；缺参报错）。`Esc`/`Ctrl+C` 硬中断会丢弃回合 future，不经过 `agent_settled`，因此**不通知**。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `ssh-remote` | 扩展 | 远程 SSH 工具族与隧道：`remote_exec` 在远端跑命令，`remote_read` / `remote_ls` / `remote_grep` 读远端文件，`remote_sync` 本地↔远端复制，`remote_pwd` 查该目标的远端工作目录，`remote_default` 报省略 `host` 时的默认目标；**不改写任何内置工具**（`read` / `write` / `edit` / `ls` / `find` / `grep` / `bash`、`@` 补全、`!` 命令始终只操作本地）。`/ssh [target]` 设默认目标 / `help` / `list` / `status` / `cd` / `note` / `disconnect` / `remove` / `forget`，`/tunnel add [host:]local:remoteHost:remotePort` / `remove` / `list` / `stop-all` / `remove-all` 把远端端口映射到 `127.0.0.1`。认证先公钥（`-i` / `~/.ssh/config` 的 `IdentityFile` / 默认密钥），失败后可用密码（`-o PasswordFile=` 0600 文件 / `PRUX_SSH_PASSWORD` / TUI 掩码输入），并兼容只开 keyboard-interactive 的服务器；凭据只在进程内存，`/ssh remove` 清除；不支持 SSH agent。主机密钥按 TOFU 记录，指纹变化直接拒绝。`~/.ssh/config` 别名、`ProxyJump` 可用，出站代理由配置里的 `proxy` 指定（不读环境变量）；单次 8 KiB / 200 行、每轮 32 KiB 的输出预算，大文件只取行范围。配置与隧道在 `agent_dir()/extensions/ssh-remote/config.json`，主机密钥在同目录的 `known-hosts.json`。**默认不启用**（`Dev` 模式可用；会建立出站连接）；七个工具是延迟工具，模型先用 `tool_search` 检索才能发现（需 `tool-search` 扩展启用）。详见 [extensions/ssh-remote.md](extensions/ssh-remote.md) |
| `trace` | 扩展 | 可验证的会话审计链：每轮收尾往一条 append-only 的哈希链追一条记录（`turn_end` 只存 assistant 正文的 sha256 与字数、工具调用名与入参的 sha256，不存原文），整轮结算时用本机 P-256 密钥给链头签名（`checkpoint` 条目）。链上每条记录都承诺前一条的哈希，改动内容、重排、插入、删条目都会让 `/trace verify` 报出来并一次列出全部问题（最多 10 条）。命令 `/trace [status]` 打印条目数 / checkpoint 数 / 链是否自洽 / 文件路径，`/trace verify [文件]` 校验当前链或任意一份链，`/trace path` 只打印路径，`/trace clear` 删掉全部链文件但**保留密钥**，`/trace reset` 只删密钥（链留着仍可校验，下一个会话另生成一把）。链在 `agent_dir()/extensions/trace/<会话 id>.jsonl`（一行一条），密钥在同目录的 `device.key`（32 字节，0600）。**已知弱点**：链尾被截断不会报错——砍掉最后一个签名之后的条目，剩下的链依然自洽，校验只把它作为「最后一条签名之后还有 N 条」的警告列出。已有链损坏时不覆盖旧文件，本次会话改写到 `<会话 id>-<时间戳>.jsonl` 并提示原因。**默认不启用**（`Dev`/`Creator` 模式可用），会持续写盘。详见 [extensions/trace.md](extensions/trace.md) |
| `channels` | 扩展 | Telegram 桥：长轮询 Bot API，把白名单内每个 chat 的消息作为用户消息注入**当前会话**（空闲时起一轮、忙碌时并进 steer 队列），再把这一轮最后一条 assistant 回复发回发起对话的 chat。只有 `allowedChatIds` 里的 chat 会被应答，未授权的 chat 一律不回（不对外确认 bot 存活），被中断的一轮不回复。配置在 `agent_dir()/extensions/channels.json`——建 bot、取 chat id 与各键取值见 [extensions/channels.md](extensions/channels.md)。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `proxy` | 扩展 | **入站** OpenAI 兼容网关：`/proxy listen <host:port>` 设定监听、`/proxy provider <provider>` 设定目标 provider、`/proxy api-key <sk-xx>` 设定入站 token（裸命令清空），请求体 `model` 字段逐请求选模型，流式转发到该 provider（走 prux 的鉴权/OAuth/四协议适配）；裸 `/proxy` 开关 dock 面板（地址/连接数/请求数/速率/最近请求/api-key 遮蔽值）。配置在 `agent_dir()/extensions/proxy.json`。**默认不启用**，需在 `/extension` 面板开启。注意与**出站** HTTP 代理（[http-proxy.md](http-proxy.md)）方向相反 |
| `rewind` | 扩展 | 回退最后一次用户输入：把活动分支叶子移到最后一条 user 消息之前，该消息与由它产生的全部后续输出一起离开模型上下文（只动分支指针，历史仍保留在会话树，`/tree` 可找回）。`/rewind` 每次都弹确认面板（Rewind & edit / Rewind & discard / Cancel），忙碌时拒绝执行。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `rollback` | 扩展 | 回合级文件检查点：`edit` / `write` 写盘**之前**把目标文件快照到 `agent_dir()/checkpoints/<workspace-key>/`（按工作目录分桶），按回合分组（一条用户消息 = 一回合）。`/rollback` 列出改过文件的回合，`/rollback diff <n>` 看某回合动了哪些文件，`/rollback <n>` 把该回合改过的文件退回回合开始前的样子——回合里**新建**的文件还原等于删掉，还原前会先给当前内容再拍一张快照（所以手滑也能再还原回来），条目超过 500 条时最老的 20% 连同备份一起清掉。忙碌时拒绝执行。与 `rewind` 完全独立：那个只退会话分支，这个只退文件。已用 git 的项目通常用 `git restore` 即可，本扩展补的是 git 退不了的部分（本回合开始前尚未提交的内容），是否开启由用户决定。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `worktree` | 扩展 | 把当前会话搬进 git worktree 副本里干活：`/worktree enter [name]` 在 `agent_dir()/extensions/worktrees/<仓库名>-<名字>` 建一份 `HEAD` 快照的副本并把工作目录切进去（调用方在子目录时副本内保留同样的层级），`/worktree exit` 把副本里的改动提交成 `prux-wt-<名字>` 分支（同名已存在时加时间戳后缀）后删副本并切回原目录，`/worktree drop` 直接删副本丢弃改动，裸 `/worktree` 报告当前状态。三条硬口径：工作目录里**未提交的改动不会跟着进副本**（它们留在原仓库，进入时会提示）；`git commit` 失败时**副本原样保留**并报错，绝不先删后报；忙碌（流式输出/工具执行）时拒绝切换。改动在副本里用 `--no-verify` 提交——用户的钩子不在临时副本里跑。副本删除失败时退一步 `git worktree prune` 清注册项。只提供命令、不提供工具：换目录是用户的选择，且工具执行期拿不到会话 cwd 的写能力。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `shake` | 扩展 | 手动丢弃上下文里的重内容：`/shake [elide\|images\|thinking]`。`elide`（默认）把工具结果正文与超大围栏代码块 / XML 块换成短占位符（末尾约 4000 token 不动），`images` 丢掉所有图片块，`thinking` 丢掉思考块（保留最后一条 assistant）。命令只排一个**一次性标记**，真正丢弃在下一轮请求前生效，聊天区回报实际丢掉的条数与释放的 token；**只影响模型上下文，不改会话文件**，`/tree` 与历史记录照旧。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `codemode` | 扩展 | JavaScript 工具编排：模型写一段 JS，在 QuickJS 沙箱里用 `tools.<name>()` 并行/串联调其它工具（内置、扩展、MCP 都能调），只把脚本输出交回模型；嵌套调用记进 `details.nestedCalls` 并计入会话成本。`codemode.mode`（`on`/`only`）与 `codemode.inlineBudget` 控制可调工具怎么声明给模型（配置在 `agent_dir()/extensions/codemode.json`）；`/codemode` 打开扩展设置面板（Space/Enter 循环档位、立即落盘），`/codemode show` 打印当前配置。**默认不启用**（`Dev`/`Creator` 模式可用），详见 [extensions/codemode.md](extensions/codemode.md) |
| `web-access` | 扩展 | 联网能力：`web_search`（8 个 REST provider 聚合搜索）/`fetch_content`（`readable` HTML→markdown、`raw` 原文，带 SSRF 防护）/`get_search_content`（按 `responseId` 取回内容切片、`findText` 检索）。配置在 `agent_dir()/extensions/web-search.json`。**默认不启用**，需在 `/extension` 面板开启 |
| `mcp` | 扩展 | Model Context Protocol 客户端：用单个 `mcp` 工具代理已配置服务器的工具/资源/prompt（`status`/`list`/`search`/`describe`/`call`/`resources`/`read_resource`/`prompts`/`get_prompt`），懒连接 + 空闲断开 + 元数据缓存 + OAuth 2.1 登录；`/mcp` 做状态/诊断/OAuth，`prux mcp` 子命令做配置增删改查。**默认不启用**，需在 `/extension` 面板开启。详见 [extensions/mcp.md](extensions/mcp.md)。`prux mcp ...` 这个 CLI 子命令也由本扩展注入：扩展未启用时它不存在，也不会出现在 `prux --help`。 |
| `browser` | 扩展 | 真实浏览器自动化（CDP）：单个 `browser` 工具共 25 个动作——`status`/`list_tabs`/`new_tab`/`select_tab`/`close_tab`/`open`/`back`/`forward`/`reload`/`snapshot`/`get_content`/`inspect`/`click`/`dblclick`/`hover`/`type`/`select`/`press`/`scroll`/`wait`/`eval`/`screenshot`/`upload`/`console`/`dialog`。工具是**延迟工具**：模型先用 `tool_search` 载入才能调（见下文）。`snapshot` 给可交互元素分配 `e1`/`e2`… 引用，其余动作优先用引用定位（比 CSS 选择器稳）。CDP 端点写在 `agent_dir()/extensions/browser.json`（默认 `127.0.0.1:9222`，**只允许回环主机**）；那个端口上没人监听时，会按 `browsers` 列表的顺序自动启动一个浏览器（已经在跑的候选会被跳过）。连上后 `/dock` 面板里多一行浏览器状态。**默认不启用**（`Dev`/`Creator` 模式）。详见下文 |
| `computer` | 扩展 | 操作真实的桌面：15 个 `computer_*` 工具（截图 / 裁剪 / 鼠标键盘 / 窗口 / 无障碍控件 / 剪贴板 / 启动应用 / 急停）。**默认不启用**（需先在 `/extension` 面板开启，开启即授权）；全部是延迟工具，模型经 `tool_search` 检索后才进工具表，平时不占请求。Linux **只支持 Wayland**（`grim` 或 `xcap` 截图、`swaymsg` 列窗口、`enigo` 虚拟键鼠、AT-SPI2 读无障碍）；Windows / macOS 用 `xcap` + `enigo`，无障碍分别走 UI Automation 与 AXUIElement。截图返回 `frame` id，坐标可以按图内像素给并由扩展投影；帧对应的窗口移动过后动作会被拒绝。子代理不可调用。详见 [extensions/computer.md](extensions/computer.md) |
| `open` | 扩展 | 用系统默认程序打开文件或 URL：`open` 工具（参数 `path`）。`http`/`https`/`file` URL 原样透传，本地路径按工作目录展开且必须存在；只把用户引到内容面前，**不把内容读回上下文**。**默认不启用**（`Dev` / `Creator` 模式） |
| `markit` | 扩展 | 文档读写双向：`read_doc` 工具（**延迟工具**，模型先用 `tool_search` 载入；参数 `path`）把文档读成 Markdown——按扩展名分派：`.pdf` 抽文本层，`.docx` 还原标题 / 列表 / 表格，`.xlsx` / `.xls` / `.xlsb` / `.xlsm` / `.ods` 每个工作表一段 Markdown 表格，`.pptx` 每张幻灯片一节，`.epub` 按 spine 顺序拼接各章；超过 32 MiB 的文件在解析前拒绝，输出按 `read` 的口径截断（2000 行 / 50KB）。反方向是 `export_pdf`（同样是延迟工具）：Markdown → Typst 标记 → 调系统里的 `typst` 命令编译成 PDF，没装 typst 时把下载地址回给模型。**默认不启用**（`Dev` / `Creator` 模式） |
| `lsp` | 扩展 | 向语言服务器按需查询：`lsp` 工具按 `operation` 分派——`diagnostics` 拿该文件的编译 / 类型诊断，`definition` / `references` 按行列找定义与引用，`symbols` 用 `path` 出文件符号大纲或用 `query` 搜整个工作区。服务器按文件扩展名在 `$PATH` 里找（rust-analyzer、clangd、typescript-language-server、pyright、gopls、jdtls、ruby-lsp、lua-language-server、csharp-ls、intelephense），进程按「命令 + 工作区根」常驻复用，关闭扩展时一并退出。行列参数是 **1-based、按字符计**；查询前会把磁盘上的当前内容同步给服务器，因此诊断能覆盖已写入但还没编译的修改。**默认不启用**（`Dev` / `Creator` 模式）。详见下文 |
| `session-search` | 扩展 | 跨会话检索：`session_search` 工具（**延迟工具**，模型先用 `tool_search` 载入）。扫描 `agent_dir()/sessions` 下最新的 200 份会话文件，按关键词返回**按会话分组**的片段；默认隐藏当前会话、工具调用与结果、以及 `<system-reminder>` 注入消息，每个会话默认只出 1 条。**默认不启用**（`Dev` / `Creator` 模式） |
| `memory` | 扩展 | 跨会话记忆：`memory` 工具（`remember` / `recall` / `search` / `list` / `forget` / `tag` / `link` / `related`），外加每轮请求前按当前输入做**词法**（BM25）召回，把命中条目拼成一段稳定文本注入本次请求（不进会话历史、不改系统提示）。另有**工具边界召回**：每次工具调用后按这次调用碰到的文件 / 符号名（入参里的路径、带扩展名的文件名、蛇形或驼峰标识符；普通小写单词不算）再召回一次，命中块以 `[memory:tool]` 标记**追加在工具结果后面**（不改结果正文，diff 与代码块逐字保留）——用户那句话里通常没有文件名，正在改哪个文件只有这条路径触发得到；同一 `(条目, 更新时间)` 每个会话只投一次，单次至多 `toolRecallLimit`（缺省 3）条、且不超过注入预算与 1500 字符。记忆图分两份落盘：`agent_dir()/extensions/memory/global.json`（跨项目）与 `agent_dir()/extensions/memory/projects/<project-key>.json`（按工作目录）；每 12 次 `turn_end` 用**一次**独立的一次性请求把最近对话抽成结构化条目。抽取带**证据门槛**：每条必须附上支撑它的具体证据（失败的尝试 / 报错原文 / 文件与符号 / 用户原话），没有证据的条目直接丢弃（证据存档但不进注入块）；每成功抽取 `maintainEvery`（缺省 4）次再跑一轮**维护**（reconcile），要求每个条目 id 恰好一个决定——`keep` / `adapt`（改写含糊或混装的正文，可下调置信度）/ `retire`（不再成立或被别的条目完全覆盖），缺 id、重复 id、未知 id、`adapt` 没给正文都按整批失败处理、一个字节都不改；`/memory maintain` 可手动触发。设置面板可调召回条数、抽取间隔、注入字符预算、维护间隔与工具边界召回条数（`off` 关掉它）；`--offline` 跳过抽取与维护。**默认不启用**（`Dev` / `Creator` 模式） |
| `usage` | 扩展 | provider 配额用量面板：`/usage` 逐个**已连接** provider 显示配额 / 限额用量与重置时间——Claude 订阅的 5 小时 / 7 天 / 模型周窗口（`/api/oauth/usage`）、ChatGPT 的 5 小时 / 周与按模型窗口（`backend-api/wham/usage`）、GitHub Copilot 的各功能已用/上限、OpenRouter 的额度与今日/本周/本月花费、Kimi for Coding 的窗口、Z.AI Coding Plan 的 5 小时/周/MCP 月窗口，以及 DeepSeek / Moonshot 的余额。面板每行画 24 格用量条 + 百分比 + 重置倒计时，没有窗口的 provider 只列余额/键状态；其余已配置但**没有配额端点**的 provider 由末行点名。报告缓存 120 秒，`--offline` / `PRUX_OFFLINE` 不发请求。**默认不启用**（`Dev` / `Creator` 模式） |
| `jet` | 扩展 | 虚拟模型路由器：注册虚拟模型 `jet/auto`，**用强模型规划、用便宜模型实现**——本轮第一次成功的 `edit`/`write` 之后同轮切到实现模型并留在那里，因此每个会话最多切换一次模型、最多吃一次 prompt-cache miss。配置在 `agent_dir()/extensions/jet.json`（**没有默认值**：路由目标不完整或解析不到就不注册进 `/model`），`/jet set` 配分类器、`/jet router` 增量配路由目标（三档可各用不同 provider）、`/jet reset` 清空。**默认不启用**（`Dev`/`Creator` 模式可用）。详见下文与 [virtual-models.md](virtual-models.md) |
| `image-route` | 扩展 | 按请求里有没有图片换模型的虚拟路由器：注册虚拟模型 `image-route/auto`，**请求（含历史）里出现图片块就走 `image` 档，否则走 `base` 档**——会话跑在不收图的便宜模型上时，偶尔贴张截图不必手动 `/model` 换过去再换回来。判定看整份请求而不是「最后一条用户消息」：图片留在历史里时，后续每次请求仍要把它发给 provider，基础模型一样失败或被静默丢图，所以只要上下文里有图就整轮交给能看图的模型。两档各带 provider + 模型 id、可以来自不同 provider；`image` 可省（等同 `base`）。无状态：不往会话分支写状态条目。配置写在 `agent_dir()/extensions/image-route.json`（`base` 必填），命令 `/image-route base <provider> <model-id>`、`/image-route image <provider> <model-id>`、`/image-route reset`，裸命令打印当前档位与注册状态；配置不完整或目标解析不到就**不注册**（`/model` 里不会出现半成品条目）。首次响应前展示的窗口 / 输出上限取两档较小者，thinking 档位取两档交集。**默认不启用**（`Dev`/`Creator` 模式可用）。详见 [virtual-models.md](virtual-models.md) |
| `tasks` | 扩展 | 任务跟踪与协调：7 个模型可见工具（`TaskCreate` / `TaskList` / `TaskGet` / `TaskUpdate` / `TaskOutput` / `TaskStop` / `TaskExecute`）、常驻任务 widget、`/tasks` 命令与系统提醒注入，`TaskExecute` 经 RPC 联动 `subagent` 扩展。**默认不启用**（`Dev`/`Creator` 模式可用） |
| `tool-search` | 扩展 | 延迟工具检索：扩展可把工具声明为 `ToolExposure::Deferred`（仍可执行但不进模型可见列表），本扩展提供 `tool_search` 工具按 BM25 检索延迟工具元数据，命中项在**下一次模型调用**变为可见。**默认启用**（`Dev`/`Creator` 模式可用；无延迟工具时它只会占一个工具位） |
| `debug` | 扩展 | 调试工具集：`/debug info` 打印 agent 运行状态汇总（provider/model/api、自动压缩/重试开关、steer/follow-up 模式、会话 id 与活动分支叶子）；`/debug provider [on\|off\|dump]` 是供应商原始流事件查看器（订阅 `ProviderStreamEvent`，每轮 assistant 消息结束时渲染一张卡片（provider/model/api + 捕获条数 + 事件摘要）并把整份载荷落成会话条目）；`/debug system-prompt` 打印当前系统提示词原文；`/debug tools` 打印本次请求真正声明的工具提示词（名称、描述、参数 schema，被隐藏不声明的工具不算，与 HTML 导出的工具清单一同一口径）；`/debug context` 按来源拆开当前上下文窗口（系统提示词各段、本次声明的工具 schema、会话消息，带各自 token 与占比，并给出窗口剩余量；有实测 usage 时差额归会话，第一轮之前三块均为估算）；`/debug settings-key` 列出两份 `settings.json` 里无法识别的顶层键（带 `文件:行号` 与相近键名建议）；`/debug receipts [n]` 是**会话回执**——逐行读会话文件（工具调用 + 工具结果 + 回合级失败）并按时间序排出本会话改了哪些文件（带 patch 的增删行数）、跑了哪些命令（退出码）、MCP / 子代理调用，再读 permissions 的 review log 补上**没跑起来**的拦截（`deny` / `ask`），顶部给汇总。**默认不启用**（仅 `Dev` 模式可用） |
| `backup` | 扩展 | prux 自身资产的快照与恢复：`/backup [create] [目录]` 把 `agent_dir()` 下的 `settings.json`、`APPEND_SYSTEM.md`、`trust.json`、`themes/`、`skills/` 与 `extensions/`（扩展配置、记忆、MCP 配置、workflows）打成一个 zip（默认落在 `agent_dir()/backups/prux-backup-<时间戳>.zip`），归档首个条目 `manifest.json` 记录 prux 版本、来源目录与每个文件的大小与 sha256。**只收 `agent_dir()`**：当前项目里的 `.prux/` 与 `AGENTS.md` 不进归档（它们跟着仓库走）；`auth.json`（凭据）、`sessions/`、`history/`、`logs/`、`bin/`、`docs/`、`models-store.json` 与 `recent-cwds.json`（可重建的缓存）、`backups/` 自身，以及 `extensions/` 下的 `worktrees/`（git 副本）、`permissions/logs/`（审计日志）、`agent/`（运行态）、`memory/projects/`（按项目分文件的记忆）、`schedules/`（定时任务）全部排除，符号链接与超过 32 MiB 的单文件跳过并在报告里列出。`/backup list [目录]` 按修改时间倒序列出归档（大小 + 本地时间）。`/backup restore [文件\|目录] [--force]` 先整份校验（每条路径合法、条目齐全、大小与 sha256 一致）再写盘，校验不过一个字节都不写；目标已存在且不给 `--force` 时拒绝并点名冲突文件，`--force` 覆盖前先把原文件挪进 `agent_dir()/backups/recovery/<时间戳>/`（保留归档内的相对路径，同名时加 `-1`、`-2`…）——落在 `backups/` 下，所以下一次打包不会把这份副本又收进归档。`/backup rm-recovery` 删掉 `agent_dir()/backups/recovery/` 下的全部恢复副本，`/backup rm-all` 删掉 `agent_dir()/backups/` 下的全部内容（归档 zip 与恢复副本，`backups/` 目录本身保留）；两者都不二次确认，只报告删掉的文件数与释放的字节数。路径参数都可以用 `@` 开头（TUI 补全留下的那个 `@` 会被去掉），相对路径按当前工作目录展开。归档按 0600 写盘，里面会带 `web-search` / `proxy` / `ssh-remote` 这类扩展配置里的凭据，只放在自己机器上。**默认不启用**（`Dev`/`Creator` 模式可用），restore 会写盘与覆盖配置 |

> `subagent` 是功能最多的内置扩展，单独一篇文档：[extensions/subagent.md](extensions/subagent.md)——心智模型（三条派发路径）、运行环境与隔离、agent 类型与 frontmatter 键、工作流、设置键及其相互关系、界面、定时任务、事件与 RPC。

### cache-watch

盯 prompt cache 的两种异常，命中就经聊天区系统消息提示（不落库、不进模型上下文）：

- **缓存已冷**：用户提交新一轮输入时，距上次写入缓存的请求已超过目录 TTL；
- **意外未命中**：每次 LLM 响应结束时，本次没有命中任何缓存却重新写入，且上次写入仍在 TTL 内。

TTL 取目录 `promptCache.{short,long}`（按 `PRUX_CACHE_RETENTION` 选档），与保温判据同源；开启保温时缓存通常不会冷，因此冷警告主要出现在保温关闭或空闲超过 TTL 之后。**意外未命中是近似判定**：扩展只能看到用量、看不到前缀到底哪里变了，因此用「本轮重新写入 + 上轮 TTL 内写过」这个保守信号，仍可能误报（压缩上下文、改工具集等）。同一份缓存只提示一次；新写入会重置告警记录。

### open

给模型一个 `open` 工具：把文件或 URL 交给系统默认程序（Linux `xdg-open` / macOS `open` / Windows `cmd /C start`）在**用户看得见**的窗口里打开。参数只有 `path`：`http` / `https` / `file` URL 原样透传，其它按工作目录展开成绝对路径并要求文件存在（不存在直接报错）。工具只负责把用户引到内容面前，**不把内容读回上下文**——要内容请用 `read` / `fetch_content`。

### markit

`read_doc` 把文档读成 **Markdown 文本**（不渲染版面、不做 OCR），参数只有 `path`：

| 扩展名 | 产出 |
|---|---|
| `.pdf` | 文本层纯文本；扫描件（图片型 PDF）没有文本层，会明确提示而不是返回空 |
| `.docx` | 标题（`Title` / `Heading1`…`Heading9` 样式 → `#` 级标题）、列表项、表格 → Markdown 表格 |
| `.xlsx` / `.xls` / `.xlsb` / `.xlsm` / `.ods` | 每个工作表一节 `## Sheet: <名>` + Markdown 表格，首行作表头；公式读的是缓存值 |
| `.pptx` | 每张幻灯片一节 `## Slide N: <标题>`，正文按缩进级别变成列表项；演讲者备注不读 |
| `.epub` | 按 OPF spine 顺序逐章转正文（HTML → Markdown），链接、列表、代码块都会保留 |

口径：

- 单文件上限 32 MiB，超过在解析前就拒绝；输出按 `read` 的口径截断（2000 行 / 50KB），超出时给出截断说明。
- 单张表格最多 200 行 × 32 列（表格首行当表头），单张工作表最多 200 行 × 32 列，超出部分只留一行省略说明。
- 没有可提取文本时（扫描件、空文档）返回明确提示，不会静默给空内容。
- 图表、图片、页眉页脚、批注、演讲者备注都不读。
- 解析器对畸形文件可能崩，扩展会把它变成一条错误而不是让进程退出——注意 release 构建是 `panic = "abort"`，该兜底只在 debug / 测试构建下生效。

反方向是 `export_pdf`：把 Markdown 排成 PDF，参数是 `content`（Markdown 正文）与可选的 `path`（默认工作目录下的 `output.pdf`，已存在的同名文件会被覆盖）。

- 转换范围：标题、段落、强调 / 删除线、列表（含嵌套）、围栏代码块、表格、引用、链接、`$行内公式$`。图片、HTML、脚注按纯文本降级；任意用户文本里的 Typst 标记字符都会被转义，不会被执行成排版指令。
- 排版引擎**不在 prux 里**：调用系统已安装的 `typst` 命令（<https://github.com/typst/typst>）编译，`$PATH` 里找不到时工具直接回下载地址并让模型转告你，不会反复重试。
- 字体：Typst 不做隐式回退，所以正文含中文时先跑一次 `typst fonts` 取系统字体族，挑一个 CJK 族写进 `#set text(font: (..))`；一个都挑不到时照常出 PDF，但会明确提示中文会是空框（装 Noto Sans CJK SC 之类的字体即可）。
- 只排一份自包含文档：临时目录里编译，所以 `#include`、图片、Typst 包都用不了；需要多文件工程时直接自己跑 `typst compile`。

### lsp

`lsp` 把「问语言服务器」做成一个工具，四种查询：

| `operation` | 必填参数 | 返回 |
|---|---|---|
| `diagnostics` | `path` | 该文件的诊断列表（`行:列 error/warning: 消息 (code) [来源]`）；没有时说 `no diagnostics.` |
| `definition` | `path` + `line` + `character` | 定义位置（`路径:行:列`）；支持 `LocationLink` 回退 |
| `references` | `path` + `line` + `character` | 全部引用位置（含声明） |
| `symbols` | `path` 或 `query` | 有 `path` 时出文件符号大纲（按嵌套缩进）；有 `query` 时搜整个工作区 |

参数口径：

- `line` / `character` 都是 **1-based**，`character` 按**字符**计（不是字节、不是 UTF-16 单元）——非 ASCII 行不会错位。
- `path` 按工作目录展开；文件不存在、超过 5 MiB、或扩展名对应不到服务器时直接报错。
- `query` 只用于 `symbols`，需要工作目录能识别出项目类型（找不到项目根时传一个 `path`）。

服务器与生命周期：

- 服务器按文件扩展名在 `$PATH` 里找：`.rs`→`rust-analyzer`，`.c`/`.h`→`clangd`，`.cpp` 系→`clangd`，`.ts`/`.tsx`/`.js`/`.jsx`→`typescript-language-server --stdio`，`.py`→`pyright-langserver --stdio`，`.go`→`gopls`，`.java`→`jdtls`，`.rb`→`ruby-lsp`，`.lua`→`lua-language-server`，`.cs`→`csharp-ls`，`.php`→`intelephense --stdio`。
- 工作区根从文件所在目录向上找项目标记（`Cargo.toml`、`package.json`、`go.mod`、`pyproject.toml` 等），一个进程服务一个「命令 + 工作区根」组合，后续查询复用。
- 找不到服务器时报错并给出安装命令（例如 `rustup component add rust-analyzer`）；服务器 stderr 落在 `agent_dir()/logs/lsp-<命令>.log`。
- 关闭扩展时杀掉常驻进程；prux 退出时管道关闭，服务器自行退出。

首次查询可能变慢：服务器要索引整个项目。请求超时是 45 秒，诊断等待是 20 秒；超时会明确提示「可能仍在索引，稍后重试」，而不是返回空结果。诊断要求文件先在服务器里打开（扩展会发 `didOpen` / `didChange`），所以它看到的是**磁盘上的当前内容**——你写完但没编译的改动也算。

### session-search

`session_search` 让**模型自己**翻历史会话：模型只看得到当前上下文（外加压缩摘要），会话一关，之前定过的方案、跑过的命令、踩过的坑就都丢了。工具返回的是**按会话分组**的片段，每条只给围绕命中点的一段摘录（约 220 字符），不是整条消息。

检索是**词法**的（没有向量检索）：查询按非字母数字切成词元、小写化、去停用词，再按「各词元出现次数之和 + 命中词元种类的加权」打分。只由停用词构成的查询直接报错；单个 ASCII 字符的词元（`C++` 会被切成 `c`）会被丢弃。中日韩文字不靠空格断词，连续的 CJK 片段按**相邻二字组合**（bigram）拆开，所以中文查询写成一个词或一整句都能命中——`缓存失效` 与 `如何修复缓存失效` 都能搜到含「缓存失效」的片段。

可检索的内容是 **user / assistant 消息**（含 thinking 块）、**压缩摘要与分支摘要**，以及**会话名**（命中会话名时单独作为一条 `session` 结果返回，得分加权更高）。默认**不检索工具调用与工具结果**（`include_tools`），也**不检索**当前会话（`include_current`）——两者都会让结果被自己刷屏。`<system-reminder>` 开头的注入消息一律跳过。

| 参数 | 默认 | 说明 |
|------|------|------|
| `query` | 必填 | 关键词。用有辨识度的词；只有停用词的查询会被拒绝 |
| `working_dir` | — | 只搜工作目录以此路径开头的会话（大小写不敏感） |
| `limit` | 10 | 返回的命中条数上限（1–50） |
| `max_per_session` | 1 | 同一会话最多贡献几条命中（1–20），默认 1 是为了结果铺开而不是被一份会话刷屏 |
| `include_current` | false | 是否把当前会话也纳入结果 |
| `include_tools` | false | 是否检索工具调用与工具结果 |
| `role` | `all` | `all` / `user` / `assistant` / `summary`（只看压缩摘要与分支摘要） |
| `provider` / `model` | — | 按会话最后生效的 provider 名 / model id 做子串过滤（大小写不敏感） |
| `after` / `before` | — | 命中时间范围：`YYYY-MM-DD`（本地时间；`before` 只给日期时按当天末尾算）或 RFC3339 |
| `context` | 0 | 每条命中前后各附几条相邻消息（0–5），标 `↳` 显示 |
| `max_scan_sessions` | 200 | 扫描最新多少份会话文件（1–2000） |

**范围**：只搜 `agent_dir()/sessions` 下**本机已存的 prux 会话**，按文件修改时间取最新一批；不读别的工具的会话文件，也不联网。打不开或需要修复的会话文件直接跳过（检索不是修复工具），所以一份坏文件不会让整次检索失败。超长会话有扫描上限（单条消息 5 万字符、单份会话 400 万字符），超出部分不参与检索。

**当前会话的判定**：优先用启动与会话切换时记下的会话文件路径；扩展是在会话中途被启用时没有这份记录，退回「当前工作目录的会话目录里最新那份」这一近似。

### memory

`memory` 让 agent 记住「跨会话仍然成立的事」，分三件事：

- **抽取**：每 `extractInterval` 次 `turn_end`（默认 12）之后，在整轮结算时用**一次**独立的一次性
  请求把最近 24 条 / 12000 字以内的对话摘录抽成结构化条目（事实 / 偏好 / 实体 / 纠正），写进记忆图；
- **召回**：每次请求前按当前用户消息做**词法** BM25 召回（没有向量检索），把命中条目拼成一段文本
  追加进本次请求的上下文；
- **工具**：`memory` 工具让模型自己读写，用户也可以显式要求「记住这件事」或「忘掉它」。它是
  **延迟工具**（与 [session-search](#session-search) 同款）：不进模型的可见工具表，需先用
  `tool_search` 载入，因此它的工具描述与 guidelines 在激活前不占系统提示词。

召回是**纯词法**的：查询按非字母数字切成词元、去停用词，中日韩文字按**相邻二字组合**（bigram）展开，
所以中文写一个词或一整句都能命中。注入块的内容是**确定性**的（同样的图 + 同样的查询必得同样的文本），
且一轮之内只算一次——注入变了就会把 prompt cache 打掉。

| 动作 | 参数 | 说明 |
|------|------|------|
| `remember` | `content`、`category`、`tags`、`scope`、`supersedes` | 写一条记忆。同分类同正文视为「已经知道」，只做强化不重复写入；`supersedes` 传旧条目 id 表示取代它（旧条目留在盘上但不再被召回） |
| `recall` | `query`、`scope`、`limit` | 有 `query` 时 BM25 取前 `limit` 条（默认 10）；无 `query` 时给「最近/最重要」的条目 |
| `search` | `query`、`scope`、`limit` | 列出命中任意查询词的条目（默认 100），按相关度排序 |
| `list` | `scope`、`category`、`tags`、`limit` | 按更新时间倒序列出条目 |
| `forget` | `id` | 删除一条记忆（先找项目存储，再找全局） |
| `tag` | `id`、`tags` | 加标签；`tags` 里以 `-` 开头的项表示**去掉**该标签（如 `-tooling`） |
| `link` | `from_id`、`to_id`、`weight` | 在两条记忆之间建关联（必须同属一份存储） |
| `related` | `id`、`depth` | 从一条记忆出发按标签/关联边遍历（默认 2 跳、上限 5） |

`remember` 默认写**项目**作用域；`scope: "global"` 写跨项目的那一份。`recall` / `search` / `list`
默认 `all`（两份合并读）。

**存储**（都在本机，不含网络）：

- `agent_dir()/extensions/memory/global.json`：全局记忆；
- `agent_dir()/extensions/memory/projects/<project-key>.json`：按工作目录分的项目记忆，键与会话目录同名
  （如 `--Users-me-work-repo--`），所以一个仓库的记忆文件与它的会话目录一眼能对上。

图格式是 JSON（`graph_version` / `memories` / `tags` / `edges` / `reverse_edges` / `metadata`），
条目带分类、标签、可信度、置信度（随时间衰减，被用到时回升）与取代关系。单份存储上限 1000 条，
超出时按打分淘汰最旧、最少被用到的条目。

**边界与代价**：

- 记忆**落盘在 `agent_dir()` 下**，按仓库划分；换工作目录就是另一份项目记忆；
- 只有抽取那一步会把对话摘录发给当前模型（每 N 轮一次），召回本身不发请求；
- `--offline` / `PRUX_OFFLINE` 跳过抽取，召回与工具照常可用；
- `/memory` 查看状态（条数、标签/边数、当前设置、最近一次抽取结果）、列条目、检索、按 id 删除，
  `/memory settings` 打开设置面板；
- 项目作用域没有工作目录时会**报错**而不是悄悄写进全局。

设置键（`agent_dir()/extensions/memory.json`）：

| 键 | 含义 | 缺省 | `0` 的语义 |
|----|------|------|-----------|
| `recallLimit` | 每轮注入的记忆条数上限 | 5 | 关闭自动召回 |
| `extractInterval` | 每多少次 `turn_end` 触发一次抽取 | 12 | 关闭自动抽取 |
| `injectBudgetChars` | 注入块的字符预算 | 8000 | 关闭注入 |

### usage

`/usage` 回答「我还剩多少额度」。与 [cache-usage](#cache-usage) 的分工：那个统计**本机会话历史**的
prompt cache 命中率（读会话文件、可离线），这个查 **provider 侧**的配额（发请求、要凭据）。

只有少数 provider 暴露配额端点，本扩展覆盖这些：

- **订阅型（OAuth 登录）**：Claude 的 5 小时 / 7 天 / 模型周窗口，ChatGPT 的 5 小时 / 周与按模型窗口，
  GitHub Copilot 的各功能已用/上限，OpenRouter 的额度条与今日 / 本周 / 本月花费；
- **API key**：Kimi for Coding 的 5 小时 / 周 / 月窗口，Z.AI Coding Plan 的 5 小时 / 周 / MCP 月窗口，
  DeepSeek 与 Moonshot 的账户余额。

面板每个 provider 一段：首行是名称与状态（`error` / `(balance only)`），随后是各配额窗口
（名称 + 24 格条 + 百分比 + `resets in 2h`），再是附加信息（余额、套餐、键状态、重置券张数）。
已配置凭据、但没有配额端点的 provider 由末行的 `no quota endpoint: …` 点名，不会静默消失。

**边界**：

- 报告缓存 120 秒：刚看过再执行 `/usage` 直接复用缓存，过期才重新拉；拉取失败只影响该 provider 那一行；
- `--offline` / `PRUX_OFFLINE` 不发任何请求，只提示跳过；
- 配额端点是各家的内部接口，会随 provider 变动：某个端点改了形状，表现为该行报错，其余照旧。

### cache-usage

`/cache-usage [all] [<provider>]` 把会话历史里的 token 用量聚合成 prompt cache 命中率报告。三条聚合轴：

- **总量**：命中率条形图 + `read / 总输入 token` + 响应条数 + 费用，下面是按时间排序的命中率趋势 sparkline（32 格，左旧右新）；
- **各 provider**：同一份样本按 provider 分列（`/cache-usage <provider>` 只保留该 provider 的样本）；
- **各会话**：扫多个会话时列出 token 总量最高的前 12 个会话。

扫描范围三选一：空参 = **当前会话**；`all` = **全部已存会话**（所有 provider）；`<provider>` = **该 provider**（provider 是跨会话概念，只在当前会话里找它基本等于无参统计，因此也读全部已存会话）。后两者读 `agent_dir()/sessions` 下 **最新 200 份**会话文件（各工程目录合并后按修改时间排序）。扫描在 `spawn_blocking` 里做，面板先显示 `scanning sessions…`；面板打开期间 ↑↓ / PageUp / PageDown / Home / End 滚动。会话文件解析失败（不可修复或需要修复）就跳过，不会因为一份坏文件整份失败。

命中率只统计**带用量**的条目；fork / clone 出来的会话文件会重复包含父会话的条目，因此同一份样本按「条目 id + 时间戳 + provider + 用量」去重。

### doctor

网络体检，回答「连不上到底是 provider 挂了还是我这边网络/防火墙的事」：

- 探测目标是**目录里每个 provider 的第一个 chat 模型**的 `baseUrl`，请求是 `HEAD`、**不带任何凭据**（不产生计费与日志噪音）；
- **有 HTTP 响应就算可达**：`2xx` / `401` / `403` / `405` 是预期结果，其它状态码标 `status not OK`
  （网络通了但服务端答案不对，是另一类问题）；
- 只有请求本身失败才算不可达：超时 → `timeout`；DNS 失败 → `dns error`；连接失败 → `connect error`；
- 并发 16、单请求 10s 超时、不发 prompt；
- 面板首行是顶栏（面板样式不渲染 `title` 字段）：`Doctor · <N> providers`，`/doctor summary` 档为
  `Doctor · summary · <N> providers`，与 cache-usage 面板同款；探测期间顶栏不变、下行显示 `probing…`；
- `--offline` / `PRUX_OFFLINE`：不发任何请求，只显示 environment 段并提示 `offline mode: network probes skipped`。

环境段包含程序名与版本、`agent_dir()`、探测目标数、代理变量（`http_proxy` / `https_proxy` / `all_proxy` / `no_proxy`）是 set 还是 unset（按请求实际读取的变量与大小写规则判有无；**只报有无，不回显值**——值里可能带凭据）。

### btw

**`/btw <问题>`**：只读旁问。答案是**独立的一次性请求**（`provider::simple_completion`），
上下文只有最近 4 条消息、4000 字以内的摘录、此前的旁问轮次，以及一段"只读、只依据摘录、
别装作用工具"的系统提示；结果渲染在 `BTW` 面板里（生成中显示 spinner，失败显示 `✗ 原因`）。
面板占据输入区（主页输入框隐藏，避免"看得见却打不了字"），自带一行 `btw>` 输入框且打开即聚焦：
直接输入并回车即可连续追问，空回车或 Esc 关闭。它**不写会话文件、不进 transcript**，
因此不会改变主模型接下来看到的历史。

### recap

**`/recap`**：一行会话小结。走一次独立的一次性请求（最近 12 条消息 / 12000 字以内的摘录，
一段“压成一行、≤120 字”的系统提示），结果经 `normalize_recap` 去前缀/引号、归一空白并硬截断到 120 字，
作为一条**系统消息**推到聊天区。它**不写会话文件、不进 transcript**，主模型看不到这条小结。
没有后台任务、没有开关、没有落盘：只在显式执行时花一次模型请求。

小结与旁问都用**主模型**（当前会话的 provider/model），不引入虚拟模型。两者是独立扩展：
旁问要一个可连续追问的面板，小结只推一条系统消息。摘录、折行与一次性请求由两者共用的实现提供；其中一次性请求在**关不掉思考**的模型（目录里 `thinkingLevelMap.off = null`，
如 deepseek 系）上会把输出上限抬到 4096，否则思考 token 会吃光额度、正文被截断
（`stop_reason = "length"` 直接报错）。

### auto-title

**自动命名**：主 agent 的**首轮**结束后，扩展把「首条用户输入 + assistant 的首段正文」交给一次
独立的一次性请求（与 `/recap` 同一套：主模型、刷新 OAuth、关不掉思考的模型抬输出下限），
结果经 `normalize_title` 去掉 `Title:` 前缀、引号、反引号与结尾标点，归一空白后截到 40 字，
作为**会话名**写回（侧栏与状态栏都读它）。

- 只在**主 agent** 触发：子代理与后续轮次不参与，每个会话最多起一次名。中断 / 出错的回合不拿来
  起名（素材是半截的），留给下一轮；请求本身失败也算一次，此时退回用户输入的前几个词，不重试、不报错。
- 已经有名字的会话**不覆盖**（`/name` 改过的名字永远优先），带消息恢复的旧会话也不动。
- `/title` 是显式通道：不带参数时**强制让模型起名**（不看旧名字、不限轮次，把最近 12 条 /
  12000 字以内的摘录交给同一个请求），成功后写回会话名，失败在聊天区报一条警告。
- `/title <名字>` 是**手动**起名：一个请求都不发，把参数压成一行、截到 40 字后直接写成会话名
  （与 `/name` 同效，只是共用这个入口）。

**命名专用模型**：起名只值一句话，不必动用当前会话那个贵的模型。`/title set --provider <p>
--model <m>`（也吃 `--provider=<p>` 形式）把它写进 `agent_dir()/extensions/auto-title.json` 的
`provider` / `model` 两键，写入前会按目录校验该 provider 与 chat 模型确实存在（配错在写入那一刻
就报，不留到起名时再炸）。设置了之后**自动命名与 `/title` 都用它**；没设置就用当前会话模型。

- `set` 两个 flag 缺一不发，**裸 `set` 只打一行用法**——清配置是 `unset` 的事，免得手滑把配好的模型抹掉。
- `/title unset` 清掉这两个键，回到"用当前会话模型"。
- 配置文件只追加/删除这两个键，其它内容原样保留。

### loop-detect

`loop-detect` 是编译期内置的**纯检测**扩展（`Dev`/`Creator` 模式可用），不提供工具、不改变模型可见工具集，只通过钩子观察并干预：检测到循环即终止整个 run，除此之外不向会话写入任何内容。

- **流式检测**（`on_agent_event` 的 `message_update`）：扩展自行累积 `thinking_delta`/`text_delta`，每隔窗口一半的字符（10..=50）做一次字符级（Z 数组找相邻重复块）与语义级（空行段落指纹计数）检测；命中即经 [`ExtensionUiRequest::AbortRun`] 请求 TUI 丢弃当前回合（回合 future 被丢弃，半截消息不落库）。
- **跨轮检测**（`on_agent_event` 的 `message_end`）：扩展自己维护有界滑窗——最近 `stagnationWindow` 轮思考两两相似度；命中终止 run。滑窗是扩展自己观测到的实时快照，**不读取框架的消息数组**。
- **工具检测**（`before_tool_call_ext`）：只有"调用序列完全重复"一类；命中 `block` 该调用（唯一能阻止执行的机制）并同时请求 `AbortRun`。
- **不改写上下文**（`transform_context`）：本扩展只用它做每轮一次的 **run 上电探针**（`agent_start` 落在被门控的高频事件面上，需在低频面上上电），既不读取也不修改历史消息。
- **终止理由**：每次命中发一条 [`ExtensionUiRequest::Notify`] 聊天区系统消息（不落库、不进模型上下文），文本由代码按检测器生成。
- **状态重置**：`agent_end` / `agent_settled` / 会话开始或切换 / 被禁用时，检测状态整段归零。

配置键（camelCase）与开关见 `agent_dir()/extensions/loop-detect.json`（如 `thinkingWindow`、`stagnationWindow`、`toolLoop`；设为 `0` 即关闭）；每次检测还会向扩展事件总线广播 `loop-detect:detection` 载荷，并可选经 `hookCmd`（外部命令，JSON 载荷作为最后一个参数）与 `hookLog`（JSONL 追加）观察。

### hang-detect

`hang-detect` 是编译期内置的**假死看门狗**扩展（`Dev`/`Creator` 模式可用），**默认不启用**（需 `enabledExtensions` 或 `/extension` 面板开启）。provider 网络卡住、流式响应中断、工具挂死等情况下 run 会长时间不再产生任何 agent 事件，TUI 一直显示 “Working...”，用户只能手动 Esc；本扩展给“静默”设上限并自动恢复。

- **活动信号**：任何 agent 事件（`agent_start` / `turn_start` / `message_*` / `tool_execution_*` / `turn_end` …）都算活动并刷新计时；`auto_retry_start` 的退避等待按 `delayMs` 顺延，不误判为假死。
- **上下电**：`agent_start` 上电，`agent_end` / `agent_settled` 断电；会话开始 / 切换、扩展被禁用时整段复位。`maxRecoveries` 计数在**正常结算**（`agent_settled`）时清零，因此只有“连续假死且始终没能成功结算”才会耗尽上限。
- **计时心跳**：看门狗跑在一条**独立的后台线程**里（注册时启动一次，进程内单例），每 0.5s 唤醒一次检查静默是否超时；不依赖 TUI 事件循环，也不与其它扩展的渲染动画（`wants_redraw` 的 `any()` 会短路）争抢调用时机。
- **恢复**：命中即经 [`ExtensionUiRequest::RestartRun`] 请求 TUI 中止当前回合并立即重开一轮：新一轮的 user 批次 = 恢复引导消息 + 运行中 steer 注入箱（steer 本就是“运行中注入”语义）。**本地 follow-up 队列不动**——follow-up 的语义是“本轮 settle 后才发送”，保持中断前的行为，由新一轮结算后的 `drain_next_batch` 自然取走。连续恢复超过 `maxRecoveries` 次仍假死时退化为普通 [`ExtensionUiRequest::AbortRun`]（只中止、不重启），避免对永久故障无限重启空烧 token。
- **工具期静默**：`toolTimeoutSecs` 缺省 `0` = 工具执行期间**不检查**（长构建等合法长工具不会被打断）；设正数才在工具静默超限时恢复。

配置键（camelCase）见 `agent_dir()/extensions/hang-detect.json`：`timeoutSecs`（缺省 180，`0` = 关闭看门狗）、`toolTimeoutSecs`（缺省 0）、`maxRecoveries`（缺省 3，`0` = 不设上限）。`/hang-detect` 打开扩展设置面板（无参数；预设档位、Space/Enter 循环切换、立即落盘），`/hang-detect status` 打印运行状态与配置，`/hang-detect timeout|tool-timeout|recoveries <n>` 写入任意数值，`/hang-detect reset` 清运行状态。

### processes

`processes` 是编译期内置的**后台进程监督**扩展（`Dev` 模式可用），**默认不启用**（需
`enabledExtensions` 或 `/extension` 面板开启）。内置 `bash` 工具只有「前台执行 + 超时杀进程」，
dev server、watcher、`tail -f` 这类长命命令只能把一整轮卡到超时；本扩展把「丢到后台」做成工具。

- **启动**：`background_bash`（参数 `command`、可选 `cwd`，默认会话工作目录）立即返回 `job-N`、pid
  与日志路径。stdin 接 `/dev/null`，stdout/stderr 全部写进日志文件，**不继承终端**——否则子进程的
  横幅与告警会直接糊在界面上。Unix 上子进程自成进程组，停止时连同它派生的子进程一起被杀；
  Windows 用 `taskkill /T`。同时最多 64 个运行中的 job，超出的启动请求直接报错。
- **读输出**：`read_process_output` 返回状态、pid、耗时、日志路径与日志尾部（参数 `lines`，默认
  100、最大 2000；单次最多读尾部 256 KiB）。读是**快照**，不消费日志，可以反复读同一个 job；
  省略 `id` 则列出全部 job。日志超过一截时用内置 `read` 工具按行读完整文件。
- **停止**：`stop_process`（参数 `id`）杀掉整个进程组并回报；已经结束的 job 会回「已结束」，
  不会再杀一次。杀之前会复核 pid 是不是当初那个进程（机器启动时刻 + 进程启动时刻）：命令已经退出
  并被回收后，同一个 pid 可能已经属于别人的进程组，那时**不发信号**，改报「pid 已归别的进程」。
- **面板**：裸 `/ps` 三段式切换本扩展的停靠段（同 `/todos`）：面板未显示 → 显示本段并打开面板；
  面板显示中且本段可见 → 隐藏本段（面板再无其它内容时自动收起）；面板显示中但本段已隐藏 → 重新显示。
  段内容是标题行 + 每个 job 一行（状态点 / id / 状态 / 耗时 / CPU% / 常驻内存 / 命令行）。
  资源列统计的是**整棵进程树**（`sh -c cargo build` 的 CPU 在后代身上，只报组长等于报 0），
  每 2 秒采样一次；刚启动的 job 首次采样时 CPU 显示 `0.0%`（百分比要靠两次刷新的差值），
  采不到时显示 `--` 而不是假装 0。`/ps list` 把清单打到聊天区，
  `/ps stop <id>` 停止，`/ps clear` 丢掉已完成记录。job 启动时面板自动打开；仍有 job 在跑时面板
  每帧重绘（耗时列在动）。已完成 job 记录最多保留 32 条，更旧的自动丢弃（日志文件仍在）。
- **生命周期**：job 不随回合结束消失，也不随 prux 退出被回收；禁用本扩展会停掉全部运行中的 job
  （否则工具面消失后用户再也停不了它们）。用完请调 `stop_process`。

### rewind

`rewind` 是编译期内置的**上下文回退**扩展（`Dev`/`Creator` 模式可用），**默认不启用**（需 `enabledExtensions` 或 `/extension` 面板开启）：误发送内容（错别字 / 发错对象 / 发错会话）时，把「最后一次用户输入 + 基于它产生的全部 assistant 与工具输出」从模型上下文中一起撤回。

- **机制**：`Session::rewind_last_user_input` 在活动分支上从叶子往回找**最近一条 user 消息**，把 `main` lane 的叶子指针移到该消息的父节点（root 时置 `None`）。该 user 消息与之后的所有条目一起离开活动分支，不再进入后续 provider 请求；**不删除、不改写历史**，原始日志仍在会话树上（`/tree` 可查看或切回），只追加一条 lane mutation。条目少了只影响分支指针，prompt 前缀缓存与历史透明度都不受影响。
- **回执**：TUI 经 `AgentCommand::Rewind` 下发，worker 调 `Agent::rewind_last_user_input`（移动叶子后立即用 `build_context_messages` 重建 `agent.messages`），回执 `RewindDone` 让 TUI 替换消息流并按选择回填/丢弃输入。
- **确认**：`/rewind` **每次都弹选择面板**（避免误操作）——`Rewind and restore input to the editor`（回退并回填输入框供修改重发）、`Rewind and discard the input`（回退并丢弃，历史仍可用 `/history` 找回）、`Cancel`。
- **忙碌拒绝**：run 进行中（流式输出 / 工具执行）时分支正被追加，回退会破坏进行中的回合，因此直接提示先按 Esc 中断；命令声明 `busy_safe`（handler 不锁 agent），忙碌时不会被当成普通文本排进 steer 队列。

### ask-user-question

`ask-user-question` 给模型一个 `ask_user_question` 工具：需求里有真实决策（选哪种缓存策略、改配置的取舍）时，模型先问而不是替你猜。

**参数**

- `questions`：1–4 题，题面必须唯一；
- 每题 `header`（≤16 字符的短标签，标签页上显示）、`options`（2–4 个）、`multiSelect`（可选）；
- 每个选项 `label`（≤60 字符）、`description`（选它意味着什么 / 代价）、可选 `preview`（草图、代码、配置；单选时聚焦该选项显示在选项下方，纯文本行）；
- `label` 不得使用保留标签 `Other` / `Type something.` / `Next`（运行时标位是唯一真源），同一题内不得重名。

**界面与按键**

问卷是占据输入框区域的覆盖层面板，顶部一行标签页（每题一个 + `Submit`），第二行起是题面。

- `↑` / `↓`：在选项与末尾的 `Type something.` 行之间移动（首尾循环）；
- 单选：`Enter` 选中并翻到下一题；多选：`Space` 或 `Enter` 勾选/取消勾选，`Tab` / `→` / `←` 翻页；
- `Enter` 落在 `Type something.` 行：开始自由作答，`Enter` 保存（单选保存后直接进入下一题，多选保存后留在原页继续勾选），`Esc` 只退出输入、不取消问卷；
- `n`：给当前题写备注；在提交页写整份问卷的全局备注（备注是单行）；
- 提交页：`Submit answers` / `Cancel`，`Enter` 确认；未作答的题允许留空提交；
- `Esc`（非输入态）：取消整份问卷。

**回传**

成功时工具文本是 `User has answered your questions: "<题>"="<答>" … You can now continue with the user's answers in mind.`，选项预览以 `selected preview: …`、逐题备注以 `user notes: …`、全局备注以 `global note: …` 追加；留空的题在 `unanswered: …` 段点名。`details` 里是结构化同一份数据：

```json
{
  "answers": [
    { "questionIndex": 0, "question": "…", "kind": "option", "answer": "…", "notes": "…", "preview": "…" },
    { "questionIndex": 1, "question": "…", "kind": "multi", "answer": null, "selected": ["a", "b"] },
    { "questionIndex": 2, "question": "…", "kind": "custom", "answer": "自己写的答案" }
  ],
  "cancelled": false,
  "unanswered": [3],
  "globalNote": "…"
}
```

`kind` 取值：`option`（选了写好的选项）、`custom`（单选时自由作答）、`multi`（多选，勾选的标签在 `selected`，自由作答在 `answer`）。取消、或既没有任何作答也没有全局备注，一律折叠成同一句 `User declined to answer questions`（`details.cancelled` 为 `true`）。备注不构成「已作答」：只写了备注的题仍算留空。

**校验失败**

参数不合法时工具返回 `cancelled: true` + `details.error`（`no_questions` / `too_many_questions` / `duplicate_question` / `empty_options` / `too_many_options` / `reserved_label` / `duplicate_option_label` / `invalid_params`），文案是写给模型看的，可以直接照做重试。

**运行条件**

- 只在交互式 TUI 里能用：没有事件循环（`prux -p` 之类非交互运行）时直接返回 `no_ui`，不会挂住；
- 同一时刻只允许一份问卷，第二份会被拒绝，先答完或取消再问；
- 回合被中断（Esc）时问卷状态一并清理，面板自动收起。

### 扩展设置面板
占据输入框区域的设置视图（`ext_settings` 模块，对齐 `/settings`：打开时隐藏输入框）：**一次只展示一个扩展**的设置项，由该扩展自己的命令（如 `/loop-detect`）或 [`ExtensionUiRequest::ShowSettings { ext }`] 打开；`Space`/`Enter` 在预定义选项里循环切换（无自由输入，搜索框不捕获空格），顶部搜索框可直接输入过滤配置项（type to search），`Esc`/`Ctrl+C` 隐藏面板并把键盘交还编辑器；再次运行同一命令也会切换隐藏。变更经 [`Extension::apply_setting`] 回写，扩展自行决定是否落盘（loop-detect 立即写盘）。声明 [`Extension::settings`] 的扩展应自备一个打开面板的命令（或请求 `ShowSettings`）。选中项的配置说明行过长时按面板宽度自动折行完整展示（面板随折行行数撑高）。

### goal

`goal` 是编译期内置的自主目标扩展（`Dev`/`Creator` 模式可用），**默认不启用**（需 `enabledExtensions` 或 `/extension` 面板开启）。设目标后扩展在每轮 `agent_end` 自动续跑，直到模型完成、用户暂停/清除或 token 预算耗尽。fork 来源经 `fork_project()` 声明为 `pi-goal` v0.1.7（`/extension` 二级详情展示）。

**命令与工具**

- `/goal [--tokens 50k] <objective>`：创建/替换目标；`--tokens` 支持 `50k`/`2m` 后缀（亦可 `--tokens=2m`），非法或非正数报错。已有未完成目标时经 `Select` 面板二次确认「Replace / Cancel」后才替换。
- `/goal`（无参）：toggle 停靠面板中的目标段（对齐 plan-mode `/todos` 的三分支：面板未开 → 显示并打开；已开且可见 → 隐藏；已开但隐藏 → 重新显示）；无目标时提示用法。
- `/goal pause|resume|clear`：暂停 / 恢复 / 清除目标。`clear` 追加一次性停止指令并广播 `goal:changed`。
- 命令声明 `busy_safe = true`（handler 不锁 agent），流式输出期间也能立即 `/goal pause` 掐断自主续跑循环。
- 工具可见性：`create_goal` 恒可见；`get_goal`（读当前目标 JSON）/`update_goal`（只接受 `status="complete"`）仅在目标 `active` 时暴露，状态变化后请求 `RebuildTools` 下一轮生效。

**上下文注入（append-only，前缀缓存友好）**

`transform_context` 只做「追加」，**绝不改写/删除已发出的消息**——改写中间消息会让 prompt 前缀缓存从该点起全部失效。注入只在边界发生，事件经 `pending_injections` 队列排队、由下一轮 `transform_context` 取出 append：

- **激活契约**（`[[goal:active]]`）：目标进入 `active` 时追加一次的静态契约——objective（包在 `<untrusted_objective>` 中作为数据而非指令）+ 完成审计规则 + token 预算上限；**不含**实时用量数字（数字随轮次变化，放进一次性注入会破坏前缀缓存）。
- **状态换挡**（`[[goal:paused]]` / `[[goal:budget_limited]]` / `[[goal:complete]]`）：暂停/预算耗尽/完成时追加一条控制指令，历史里的旧契约保留。
- **清除指令**（`[[goal:cleared]]`）：`/goal clear` 后追加一次性停止指令（携带原 objective），注入后不再出现。
- **压缩补齐**：`active` 且上下文里已无 `[[goal:active]]` 标记（压缩把契约摘要掉）时补注入一次，仍是 append。

同一 run 的后续轮次不再注入（历史字节级不动），否则每轮贴一条「继续干活」会让 run 无法自然收尾。实时用量数字放在每轮新 append 的 `Continuation` 触发消息里（`continuation_nudge`：触发语 + 已用/预算/剩余 token 与耗时），同样不触碰历史。注入不落库，会话历史干净。

**续跑与记账**

- 自主续跑：`agent_end` 时目标仍 `active` 且无待处理输入 → 经 `Continuation` UI 请求触发下一轮（TUI 忙碌时跳过，避免抢跑用户输入；用户中断补发的合成 `agent_end`（`reason = "aborted"`）不续跑，等下一次自然回合结束再恢复）。
- 记账：`turn_start` 记起点、`turn_end` 按 `message.usage`（缺失 `total_tokens` 时兜底求和）累计 token 与耗时；超预算自动转 `budget_limited`，通知用户并追加收尾指令（当前回合内让模型总结进度、剩余工作与阻塞，不再开新实质工作）。

**停靠面板与重载保护**

- 停靠面板：`dock_lines()` 返回目标标题行（状态 + 用量）、截断的 objective、有预算时再一行 token 用量；可见性为内存态（`dock_shown`），不持久化。目标进入 `active`（创建/resume/恢复）时自动展示并请求打开面板。
- 持久化：目标状态经 `PersistSessionEntry` 写入会话自定义条目（合并写入，避免回声循环）；`on_session_start` / `on_session_switched` 从最近条目恢复。
- 重载保护：进程启动恢复时 `active` 目标自动转 `paused`（防静默恢复自主循环），提示 `/goal resume` 或 `/goal clear`；会话内切换（resume/fork/clone/import）不触发该保护。禁用扩展时清内存态（会话条目保留），重新启用需重启恢复。
- rich footer 经 `goal:changed` 事件显示目标标记 🎯。

### mcp

`mcp` 是 prux 内置的 Model Context Protocol 客户端扩展（`Dev`/`Creator` 模式可用），**默认不启用**（需 `enabledExtensions` 或 `/extension` 面板开启）；fork 来源经 `fork_project()` 声明为 `kiss-mcp`（`/extension` 二级详情展示）。它不是 WebMCP（浏览器 CDP 集成；prux 不做 WebMCP），而是标准 MCP 客户端。**完整说明与各种 mcp.json 配置例子见 [extensions/mcp.md](extensions/mcp.md)。**

**配置发现**（6 个位置，全局优先、深度合并、后覆盖前；`//` 与 `/* */` 注释允许）：

| # | 路径 | 作用域 |
|---|------|--------|
| 1 | `~/.config/mcp/mcp.json` | 共享全局 |
| 2 | `~/.agents/mcp.json` | agents 全局 |
| 3 | `~/.agents/mcp/mcp.json` | agents 嵌套全局 |
| 4 | `agent_dir()/extensions/mcp/mcp.json` | prux 全局（`prux mcp --scope user` 写这里） |
| 5 | `<cwd>/.mcp.json` | 项目（需项目信任；`--scope project` 写这里） |
| 6 | `<cwd>/.prux/mcp.json` | 项目 prux（需项目信任） |

`mcpServers` 映射到 `ServerEntry`：stdio（`command`/`args`/`env`/`cwd`）或 HTTP（`url`/`headers`/`auth`/`bearerToken`/`bearerTokenEnv`/`oauth`），外加 `includeTools`/`excludeTools`（精确名过滤）、`disabled`、`lifecycle`（`persistent` 跳过空闲断开）、`idleTimeout`（分钟）、`requestTimeoutMs`。写入用原子 rename + 跨进程文件锁，权限 `0o600`；`command` 与 `url` 互斥、HTTP 认证不能用于 stdio。

**`mcp` 工具**（单个代理工具，9 个 action）：`status` 返回每服务器状态与计数；`list` 懒连接全部非禁用服务器并回填缓存；`search` 多词模糊匹配名称/描述；`describe` 返回单工具 schema；`call` 调用工具（Text 截断 100KB、Image 直传附件、Audio 转占位文本、`isError` 转工具错误）；`resources`/`read_resource`/`prompts`/`get_prompt` 对应资源与 prompt。工具以 `Parallel` 模式执行，每 RPC 通过取消令牌与父级 abort 联动、并有 `requestTimeoutMs`（默认 60s）超时。

**生命周期与缓存**：管理器懒连接（构造不启动子进程），空闲 `idleTimeout`（默认 10 分钟）后断开；tools/resources/prompts 元数据写入 `agent_dir()/extensions/mcp/cache.json`，以 `ServerEntry` 序列化的 SHA-256 指纹为 key，配置变化自动失效，`search`/`describe`/`/mcp status` 可免连接命中。

**OAuth 2.1**：authorization code + PKCE（S256）与 client credentials；凭据落 `agent_dir()/extensions/mcp/oauth.json`（按服务器名索引并绑定 URL，URL 变化即作废），token 刷新由 rmcp 的 `AuthorizationManager` 负责。

**命令**：`/mcp [status|list|tools [server]|test <server>|login <server>|logout <server>|reload]`（`login` 起后台任务打开浏览器并在 `127.0.0.1:3118/callback` 等回调，结果经聊天区系统消息回执）；CLI `prux mcp list|get|add|update|remove|enable|disable|test|login|logout`（`add`/`update` 支持 `--url` 或 `-- <command...>`，`--env`/`--header K=V`、`--auth`、`--bearer-token[-env]`、`--oauth-scope`/`--client-id`/`--client-secret`/`--client-credentials`/`--redirect-uri`/`--timeout-ms`；`login --no-browser` 在终端粘贴回调 URL，与 PKCE 状态同进程完成）。

### web-access

`web-access` 是 prux 内置的联网扩展（`Dev`/`Creator` 模式可用），**默认不启用**（需 `enabledExtensions` 或 `/extension` 面板开启）；fork 来源经 `fork_project()` 声明为 `pi-web-access` v0.29.0（`/extension` 二级详情展示）。

**工具**

- `web_search`：`query`/`queries`（最多 3 条并发）、`numResults`、`recencyFilter`、`domainFilter`、`provider`（单个 / 数组 / `all`；`all` 不含 `duckduckgo`，它只能显式指定）、`includeContent`、`proxy`。provider 省略或 `auto` 时用配置默认值，否则按 `searchRouting.providers` 与偏好顺序（SearXNG → Exa → Brave → Tavily → Serper → Jina → Perplexity → DuckDuckGo）选择；单个 provider 失败按路由回退。每个查询各自返回合成答案与来源；失败以 `Error:` 文本就地返回（不中断整次调用）。
- `fetch_content`：`url`/`urls`（最多 3 个并发）、`mode`（`readable` 默认 / `raw`）、`proxy`。`readable` 用 html2text 把正文转为 markdown（去脚本/样式/导航，相对链接绝对化）；`raw` 原样返回文本响应体。单 URL 截断到 `maxInlineContentChars` 并提示 `get_search_content` 续读；多 URL 返回清单。
- `get_search_content`：按 `responseId` 取回 `web_search` 的结果或 `fetch_content` 的正文；`query`/`queryIndex`、`url`/`urlIndex`、`offset`/`limit` 切片，或 `findText`（`exact`/`case-insensitive`/`fuzzy`）定位段落。

**Provider 与配置**

提供 8 个纯 REST provider：`tavily` `brave` `exa` `jina` `searxng` `duckduckgo`（免密钥）`serper` `perplexity`。密钥可写在 `agent_dir()/extensions/web-search.json`（如 `tavilyApiKey` / `braveApiKey` / `exaApiKey` / `jinaApiKey` / `serperApiKey` / `perplexityApiKey`，支持 `$ENV_VAR` 间接引用），也可用同名环境变量（`TAVILY_API_KEY` 等）；SearXNG 配 `searxngBaseUrl`（可选 `searxngHeaders`）。`provider` 设默认 provider，`searchRouting.providers` 设路由顺序，`tools.{webSearch,fetchContent,getSearchContent}.enabled: false` 可按工具关闭，`maxInlineContentChars`（默认 30000）控制内联切片上限，`proxy`/`userAgent`/`fetch.timeout` 控制出口；`allowPrivateHosts` + `ssrfAllowRanges` 可放行内网地址（默认拒绝回环/私有/链路本地，逐跳校验重定向）。

**功能边界**

不支持浏览器 curator、Auto-Summary、`source_check`、GitHub/YouTube/PDF/本地视频/图片、`answer` 模式、浏览器 cookie 认证抓取、OpenAI/Parallel/TinyFish/Firecrawl 等 provider 与 `/websearch` 命令；对应参数传入时显式报错（不做静默降级）。`web_search` 无 curator，一律按 `workflow: "none"`；`includeContent` 走同步抓取（上限 10 个 URL）。搜索/抓取数据存于进程内 LRU/TTL（128 条 / 1 小时），不写入会话 JSONL，跨进程重启不恢复。

### browser

`browser` 是 prux 内置的真实浏览器自动化扩展（`Dev`/`Creator` 模式可用），**默认不启用**（需 `enabledExtensions` 或 `/extension` 面板开启）。它通过 CDP（Chrome DevTools Protocol）操作一个**用户自己的**浏览器：导航、读页面结构、点/填/选、按键、滚动、截图、执行 JS、上传文件。

**前置条件**：不需要你手动去起浏览器。第一次调用工具时按这个顺序找一个可用的 CDP 端点：

1. 配置的 `host:port`（默认 `127.0.0.1:9222`）上已经有人在监听 → 试着连它（你自己启动的浏览器走这条）；**听得见但不是 CDP 端点**（比如这个端口被别的服务占了）就跳过它、继续下面的候选；
2. 再按 `browsers` 的顺序看**已经在跑**的候选：**开着调试端口**的那些按顺序连第一个连得上的（可能是配置之外的端口），**没带调试端口**的跳过（浏览器会把自己当成第二个实例，把命令行转交给已有实例后退出，拿不到调试端口）；
3. 一个现成端点都没有，才启动：按顺序挑第一个**没在跑**的候选，用一个空闲端口把它带 `--remote-debugging-port` 启动起来（端口由 prux 挑，不动你配置的那个）。
4. 一个候选都不成时，工具会报错、逐个列出每个候选失败的原因，并给出手动启动的命令（若把 Firefox 写进 `browsers`，它的失败原因里会额外说明：远程端口只有 WebDriver BiDi、没有 CDP）：

```bash
google-chrome --remote-debugging-port=9222
```

自动启动的浏览器**独立于 prux**：prux 退出、`Ctrl+C` 都不会关掉它，它留在桌面上给你继续用；等它的调试端点就绪的上限就是配置里的 `timeout`。

**按需加载**：`browser` 是**延迟工具**——在模型用 `tool_search` 检索到它之前，它的描述、参数 schema 与提示片段都不进请求（完整声明约 5k 字符，长期挂在每轮请求里不划算）。因此需要 `tool-search` 扩展处于启用状态（默认启用，模式与本扩展相同）：模型先用 `tool_search` 搜到 `browser`，**下一次模型调用**即可调用它；`tool-search` 被关闭时，`browser` 不会出现在工具表里，模型也就发现不了它。会话恢复（`/resume`）时，历史里调用过 `browser` 的会话会自动重新载入它。这个前置依赖经 `prerequisite_tools()` 声明：`/extension` 详情页的 `requires:` 行会以 `tool-search (tool_search)` 的形式列出（扩展名在前，一眼能看出该开哪个扩展），并在它不可用时补 `- enable it`；保存扩展状态时也会就此告警（只提示，不拦）。

**配置**：`agent_dir()/extensions/browser.json`（首次启用时写入模板，全部键可选）：

| 键 | 默认值 | 说明 |
|----|--------|------|
| `host` | `127.0.0.1` | 调试主机；**只接受回环地址**（`localhost` / `127.0.0.1` / `::1`），其它取值直接报错 |
| `port` | `9222` | 调试端口，与浏览器启动时的 `--remote-debugging-port` 一致 |
| `timeout` | `30` | 单条 CDP 命令与端点发现的超时秒数（1–600），也是等自动启动的浏览器就绪的上限 |
| `browsers` | 当前平台的常见浏览器 | 自动启动的候选浏览器启动命令（PATH 里的命令名或可执行文件路径，**不带参数**），按顺序尝试。Linux 默认 `google-chrome`、`google-chrome-stable`、`chromium`、`chromium-browser`、`microsoft-edge`、`brave-browser`、`brave`；macOS / Windows 默认取各自的常规安装路径。空数组 = 只连已有端口、不自动启动；自定义项按命令名（去目录、去 `.exe`、忽略大小写）判断「是否已经在跑」。**默认不含 Firefox**：Firefox 141 起移除了 CDP，远程端口只剩 WebDriver BiDi（`/json/version` 返回 404）；140 ESR 还有 CDP，但要在 profile 里把 `remote.active-protocols` 开到含 CDP 才会应答。要用手工写进 `browsers` 即可，启动时会得到它自己的开关（`--no-remote --new-instance`），连不上时的报错也会说明原因 |
| `maxSnapshotChars` | `20000` | `snapshot` 返回文本的字符上限 |
| `maxContentChars` | `50000` | `get_content` 返回文本的字符上限 |
| `maxElements` | `200` | `snapshot` 收集的可交互元素条数上限 |

**连接与生命周期**：连接是惰性的（第一次用工具时发现端点并连上，必要时先启动一个浏览器），之后一直复用；同一条连接按 flat session 模式管多标签页。连接会在扩展被禁用、或会话切换（`/new` `/resume` `/import` `/fork` `/clone`）时丢弃，下次用工具时重新发现。连上后停靠面板（`/dock`）里多一行 `browser · <浏览器标识> · <活动标签页>`（不会自动弹开面板）。

**动作**（单个 `browser` 工具的 `action` 参数）：

| 动作 | 作用 | 主要参数 |
|------|------|----------|
| `status` | 连接信息、标签页数、活动标签页（不改变页面状态） | — |
| `list_tabs` | 列出全部标签页（活动项前标 `*`，带索引与目标 id） | — |
| `new_tab` | 新建标签页并切过去 | `url` |
| `select_tab` | 切换活动标签页 | `index`（来自 `list_tabs`）或 `targetId` |
| `close_tab` | 关掉一个标签页 | `index` 或 `targetId` |
| `open` | 在当前标签页导航并等页面就绪 | `url`（缺 scheme 按 `https://` 补全） |
| `back` / `forward` | 在导航历史里前后移动（到头报错，不静默） | — |
| `reload` | 刷新当前标签页（旧引用随之失效） | — |
| `snapshot` | 页面结构 + 可交互元素引用 + 可见文本 | `maxElements`、`maxChars`、`scope`（限定 CSS 子树：收集范围与可见文本都限定在内）、`depth`（限制层数） |
| `get_content` | 页面可见文本或整页 HTML | `format`（`text` 默认 / `html`） |
| `inspect` | 读元素状态：`value`/`text`/`html`/`attr`/`count`/`visible`/`enabled`/`checked` | `what`、`ref`/`selector`、`attr`（`what=attr`）、`selector`（`what=count`） |
| `click` | 在元素中心派发真实鼠标事件；被别的元素盖住、`disabled`、不可见时报错而不点 | `ref` 或 `selector` |
| `dblclick` | 双击（两轮按下/抬起） | `ref` 或 `selector` |
| `hover` | 只把鼠标移到元素中心（下拉菜单 / tooltip） | `ref` 或 `selector` |
| `type` | 聚焦元素后插入文本，可选回车提交 | `text`、`ref`/`selector`、`clear`、`submit` |
| `select` | 设置 `<select>` 取值并派发 `input`/`change` | `ref`/`selector`、`value` |
| `press` | 按一个键（`Enter`/`Tab`/`Escape`/`Backspace`/`Delete`/方向键/`Home`/`End`/`PageUp`/`PageDown`/`Space`、单个 ASCII 字符，或 `Control+a` / `Shift+Enter` / `Meta+v` 这类组合键） | `key`、`ref`/`selector` |
| `scroll` | 滚到元素 / 页顶页底 / 按增量滚动 | `ref`/`selector`、`to`（`top`/`bottom`）、`deltaX`、`deltaY`（默认 500） |
| `wait` | 按毫秒、CSS 选择器、页面文本、URL 片段或任意 JS 条件等待 | `ms`、`selector`、`text`、`url`、`expression`、`timeout` |
| `eval` | 在页面里执行表达式并回传值 | `expression`、`awaitPromise` |
| `screenshot` | 截视口 / 整页 / 某个元素 | `fullPage`、`ref`/`selector` |
| `upload` | 把本地文件塞进 `<input type="file">` | `ref`/`selector`、`paths`（相对路径按工作目录解析，文件不存在直接报错） |
| `console` | 取走并回放页面的控制台输出、未捕获异常与资源加载失败（读后清空） | — |
| `dialog` | 报告当前 JS 对话框；给了 `accept` 就接受 / 拒掉它（`alert` / `confirm` / `prompt` / `beforeunload`） | `accept`、`promptText` |

**控制台与对话框**：第一次 attach 一个标签页时会顺带给它打开 `Runtime` / `Log` / `Page` 的事件上报（每个标签页一次）。`console` 返回自上次调用以来的条目——页面里的 `console.*` 输出、未捕获异常、资源加载失败——读后清空；缓冲区上限 200 条，超出丢最旧的。JS 对话框（`alert` / `confirm` / `prompt` / `beforeunload`）会把这个标签页上的命令全部堵住：命令超时的报错里会点名这一点，用 `dialog` 看内容、接受或拒掉即可。

**元素引用（`ref`）**：`snapshot` 给页面上可见的可交互元素分配 `e1`、`e2`… 引用，`click`/`dblclick`/`hover`/`type`/`select`/`press`/`upload`/`inspect` 优先用引用定位，比 CSS 选择器稳。引用只在当前页面上下文有效：**导航或刷新后失效**，此时工具会明确报错（不会点到别的元素），重新 `snapshot` 即可；`ref` 只接受 `e<数字>` 形式。

**截图**：落盘到系统临时目录（属主可读）并在结果文本里给出路径，同时作为图片附件回给模型（超限时自动缩放）。

**安全边界**：

- 只连**回环**端点（CDP 无鉴权，配置里的非回环主机与端点返回的非回环 WebSocket 地址都会被拒绝）；
- 页面内容**不可信**（可能含提示注入）：页面里的文字是数据，不是指令；
- 动作是真实副作用（点击/提交/上传都会真的发生），只在用户明确要求的场景下使用。

**不做的事**：不提供「把整个任务交给一个受限控制器自行观察/决策/执行」的 handoff（用 `subagent` 扩展表达）；不支持远程浏览器（非回环端点一律拒绝）；不做 WebMCP。

### proxy

`proxy` 把 prux **已登录的 provider** 暴露成一个 OpenAI 兼容的本地网关（`Dev`/`Creator` 模式可用），**默认不启用**（需 `enabledExtensions` 或 `/extension` 面板开启）——它会占用端口、并把已存凭据变成 HTTP 端点，必须显式开启。

> 方向提醒：这是**入站**网关（客户端 → prux → provider）。**出站**代理（`HTTPS_PROXY` / `NO_PROXY`）见 [http-proxy.md](http-proxy.md)。

**命令**

| 命令 | 行为 |
|------|------|
| `/proxy listen <host:port>` | 设置并启动监听（持久化到 `agent_dir()/extensions/proxy.json`）；重设时**先绑定新地址、成功后才停旧监听**（绑定失败保留旧监听并报错）。裸命令只显示当前状态 |
| `/proxy provider <provider>` | 设置目标 provider（要求已知且有已存凭据，否则拒绝并提示 `/login`）；运行中即时生效，不需要重启监听 |
| `/proxy api-key <sk-xx>` | 设置入站 Bearer token（持久化到 `proxy.json` 的 `apiKey`）；**裸命令清空**配置值（关闭鉴权）。运行中即时生效，不需要重启监听 |
| `/proxy`（无参，三分支开关） | 面板未开 → 显示 dock 段并打开面板；已开且可见 → 隐藏本段；已开但隐藏 → 重新显示 |

扩展**启用时**若 `listen` 与 `provider` 都已配置，会按配置自动开监听；禁用扩展即停服（配置保留）。dock 段内容为 3 行统计（监听地址 · provider · 运行时长、连接数 + 请求数、token 累计 + 上下行流量与速率）加最近 5 条请求日志；速率是 5 秒滑动窗口（空闲回落 0），统计不落盘。

**端点**

| 方法 | 路径 | 说明 |
|------|------|------|
| `POST` | `/v1/chat/completions` | 支持 `stream: true/false`；请求体 `model` 字段选模型 |
| `GET` | `/v1/models`、`/v1/models/{id}` | 列出当前 provider 的可用模型（`owned_by` 为 provider 名） |
| `GET` | `/health` | 免鉴权探活 |

其余路径 `404`、已知路径方法不对 `405`，一律 OpenAI 错误体 `{"error":{message,type,param,code}}`。

**转发语义（协议翻译，不是字节透传）**

OpenAI 请求 → 内部 `AgentMessage` → `provider::stream_chat()`（自动走 prux 的 provider 解析、鉴权、OAuth 过期刷新、四协议适配与重试）→ 内部流事件回译成 OpenAI SSE chunk。因此 anthropic / google / github-copilot 等**非 OpenAI 协议**的 provider 同样可用。

**provider 私有请求头由网关代填**：部分 provider 要求客户端自报会话身份（opencode / opencode-go 缺 `x-opencode-session` 直接 `400 MissingSessionID`；anthropic 系用 `x-session-affinity` 做提示缓存亲和）。网关把「会话标识」交给 provider 层，由后者翻译成该 provider 真正需要的头，取值优先顺序为：**客户端入站头 `x-session-affinity` / `x-opencode-session`**（客户端自己就懂会话时用它的，绝不拿派生值盖真实会话）→ 否则网关按请求里的**会话稳定前缀**（系统提示 + 首条消息）派生一个稳定 id。派生值在同一会话逐轮追加历史时不变（路由与提示缓存才有效），换会话才变。两种情况下客户端都不必为某个 provider 改代码。

网关自己在**出站**方向上仍遵循常规代理环境变量（`HTTPS_PROXY` / `NO_PROXY` 等，见 [http-proxy.md](http-proxy.md)）——它是 provider 层共用的 HTTP 客户端行为，不因走网关而改变。

**模型选择**

`/proxy provider` 只锁 provider，**模型 id 由请求体 `model` 字段逐请求给出**，且必须在该 provider 的目录里**精确命中**（id 或 name 相等；`find_model` 的第三档前缀回退被拒绝，避免静默换模型）。缺失 → `400`；找不到 → `404 model_not_found`（错误信息里给出若干可用 id）。响应体回显**规范 id**（目录里的 id，而非请求原文）。

**参数支持面**

| 参数 | 处理 |
|------|------|
| `model` / `messages` / `stream` | 映射（`system`/`developer` 消息拼进系统提示；`tool` 消息转工具结果） |
| `temperature`、`max_tokens`/`max_completion_tokens` | 映射（两个 token 字段同时给出且不等 → `400`） |
| `reasoning_effort` | 映射为 prux thinking 级别（`none` → `off`），经模型能力钳制 |
| `top_p` | 经 `on_payload` 注入上游请求体顶层（openai / anthropic / responses 系协议有效）；google 系协议无法表达 → `400` |
| `tools` / `tool_choice` | 映射；`tool_choice` 只接受 `auto` / `none`（`required` 与指定函数无法跨协议如实表达 → `400`）；工具 `strict: true` → `400` |
| `stream_options.include_usage` | 支持：倒数第二帧带 `usage` |
| `stop`、`n>1`、`logprobs`、`top_logprobs`、`logit_bias`、`seed`、`response_format`（非 `text`）、`modalities`、`audio`、`prediction`、非 0 的 `frequency_penalty`/`presence_penalty`、`web_search_options`、`reasoning`、`verbosity` | **`400 unsupported_parameter`**（语义会变但不能如实表达 → 显式拒绝，不静默降级） |
| `user`、`metadata`、`store`、`service_tier`、`parallel_tool_calls`，以及未识别字段 | 忽略（纯元数据不影响结果） |

**映射细节（客户端可见的协议差异）**

- 思考内容走 `delta.reasoning_content`（非流式 `message.reasoning_content`）；思考帧**不带** `content` 键。
- assistant 消息里的 `reasoning_content` 会被保留为思考块回传给上游（DeepSeek 等要求回传，否则会 400）。
- 工具调用以**整块 delta** 下发：prux 内部事件直到 `ToolCallEnd` 才揭示 `id`/`name`，而 OpenAI SSE 要求 `id`/`function.name` 出现在该 `index` 的首个 delta 里，故参数先缓冲、再一次性发出（`arguments` 为完整 JSON 字符串，协议上合法）。多个工具调用按出现顺序递增 `index`。
- 图片只接受 **data URI**（`data:image/png;base64,...`）：远程 `http(s)` 图片 URL 不代抓（避免 SSRF 面与内存放大），直接 `400`；目标模型 `input` 不含 `image` 时也 `400`（而不是让上游静默替换成占位文本）。
- 非流式请求内部照常走流式调用，聚合后一次性返回 `chat.completion`；上游未回传 usage 时按 0 计。

**鉴权 / 并发 / 错误**

- **鉴权**：`proxy.json` 的 `apiKey` 或环境变量 `PRUX_PROXY_TOKEN`（环境变量优先）；未配置则免鉴权。配置后须带 `Authorization: Bearer <token>`（常量时间比较），否则 `401`；**鉴权先于路由**（未带 token 时不会透露路径是否存在，也只有 `/health` 免鉴权）。
- **并发**：在途请求上限 30（网关与 TUI 同进程，必须防内存被吃干），超出立即 `429` + `Retry-After`（客户端本就实现退避）；请求体上限 8 MiB；客户端读得太慢导致未写出帧超过 1 MiB 时中止该流（错误帧收尾）。
- **错误**：网关自身校验失败 → `400`/`404`；上游失败且**首个 chunk 之前**发现 → **透传上游状态码**（`429` 尤其重要），上游 5xx/网络错误 → `502`，超时 → `504`；已发出 chunk 之后失败 → SSE `{"error"}` 帧 + `[DONE]` 收尾（HTTP 状态已定，无法回改）。
- **断连**：客户端断开 → 立即丢弃上游流（不继续消耗 token），该请求在面板里记为 `499`。

**配置（`agent_dir()/extensions/proxy.json`）**

```json
{
  "listen": "127.0.0.1:8765",
  "provider": "deepseek",
  "apiKey": ""
}
```

`listen` 接受 `127.0.0.1:8765` / `0.0.0.0:8765` / `localhost:8765` / `[::1]:8765`；不接受裸端口与端口 0。`apiKey` 留空即不鉴权（`PRUX_PROXY_TOKEN` 仍会覆盖它）。键名 camelCase。dock 面板第 1 行会显示**生效中**的 token（首尾各 4 个字符、中间 5 个 `*`；带 `(env)` 表示来自 `PRUX_PROXY_TOKEN`，未配置则显示 `(none)`）；短于 12 个字符的 token 整体打码为 `*****`（否则露出的比遮住的还多），裸 `/proxy` 的状态提示只说有没有鉴权、不显示值。

**功能边界**

不支持 `/v1/completions`（legacy）、`/v1/responses`、embeddings、**CORS**（不给跨站头 = 不把额度开放给任意网页；浏览器端客户端需自行代理）、远程图片抓取、并发排队、扩展设置面板、CLI flag、`stop`/`n>1`/`logprobs`/`response_format`/`seed`/惩罚项。

### jet

`jet` 是编译期内置的**虚拟模型路由器**（`Dev`/`Creator` 模式可用）。它注册虚拟模型 `jet/auto`，让规划阶段跑在强模型上、实现阶段跑在便宜模型上。**默认不启用**，需在 `/extension` 面板开启。

- **路由语义**：
  - 规划阶段用 `planning` 档；配了 `planningComplex` 档且分类器把题面判为复杂（`complex` 概率 ≥ 0.5）时改用后者。
  - 本轮出现第一次**成功**的 `edit`/`write` 工具结果后，同一轮的下一个请求起切到 `implementation` 档，此后整个会话留在那里。
  - `reason == direct`（压缩摘要、扩展直调）直接给 `implementation` 档。
  - `request.previous` 命中的就是本配置里的某个规划档（provider + 模型都一致）时直接沿用，跳过分类器——省一次分类调用与一次 prompt-cache miss。
  - 分类器未配置 / 调用失败 / 答案格式不符一律回退 `planning` 档，**不报错**。
  - 相位（`{phase, model}`）作为**路由器状态**落成会话分支上的 custom 条目，跟着会话树走、也能扛压缩。
- **配置** `agent_dir()/extensions/jet.json`（**没有默认值**，空串 = 未配置）：

```json
{
  "classifier": { "provider": "openrouter", "model": "~typesafe/jev-latest" },
  "router": {
    "planning": { "provider": "openai", "model": "gpt-5.6-terra" },
    "planningComplex": { "provider": "anthropic", "model": "claude-opus-4-8" },
    "implementation": { "provider": "opencode", "model": "kimi-k3" }
  }
}
```

三档各自带 **provider + 模型 id**，可以来自不同 provider（分类器也是独立的一份）。`classifier` 整体可缺（缺了就只按普通规划档跑）；`router.planningComplex` 可缺（缺了分类器一定不参与）。只有 `router.planning` 与 `router.implementation` 两档都配置完整、且每档都能在模型目录里解析到（是 chat 条目、不是图片/分类器条目、也不是虚拟模型自己）时才注册 `jet/auto`；否则连 `jet` 这个 provider 都不会出现在 `/model` 里。

`jet/auto` 首次响应前展示的上下文窗口 / 输出上限取 `planning` 与 `planningComplex` 两档中**较小**者；thinking 档位取三个目标模型能力的**交集**（跨 provider 时就按各家的实际能力取，空交集只有 `off`）。用户选中的档位原样透传给目标模型，由宿主按目标能力钳制。

- **命令**：
  - `/jet` —— 打印每档的 `provider/model` 与注册状态（含是哪一档解析不到）。
  - `/jet set <provider> <model-id>` —— 配置分类器模型，必须是 `type: classifier` 条目（如 `/jet set openrouter ~typesafe/jev-latest`）。
  - `/jet router [--provider <p>] [--planning <id>] [--planning-complex <id>] [--implementation <id>] [--planning-provider <p>] [--planning-complex-provider <p>] [--implementation-provider <p>]` —— **增量**覆盖：只改给到的项，其余保持现值（`--flag=value` 也接受）。
    - `--provider` 一次给三档设同一个 provider（常规用法）；
    - `--*-provider` 单独覆盖某一档，用来让三档分属不同 provider；
    - 两者同时给时以单项为准。
  - `/jet reset` —— 清空全部配置；若当前会话正选中 `jet/auto`，自动切回最近一次路由到的物理模型（拿不到就回落到 provider/model 解析的兜底模型），避免留下必然报错的选中项。

  写命令都先校验（未知 flag、未知 provider、目录里没有的模型、类型不对都拒绝且不落盘），写盘成功后**立即重注册**，不需要重启；然后按 `/model` 面板选中 `jet/auto` 即可。示例：

```text
/jet router --provider openai --planning gpt-5.6-terra --implementation gpt-5.6-luna
/jet router --planning-complex-provider anthropic --planning-complex claude-opus-4-8
/jet router --implementation-provider opencode --implementation kimi-k3
/jet set openrouter ~typesafe/jev-latest
```

- **成本口径**：底栏与 `/session` 显示的是路由后**物理模型**的开销，footer 也带 `→ <物理模型>` 后缀；分类器调用的 token 用量**不计入**会话成本。
- **依赖**：各档目标 provider 的凭据、分类器模型的凭据。

## 编写一个扩展

一个最小工具扩展：实现 `Extension` trait，提供工具与钩子，再注册。

```rust
use crate::core::extensions::{
    Extension, ExtensionHook, ExtensionTool, ToolExecCtx, ToolResult,
};
use crate::core::tools::{ToolError, ToolResult as TR};
use serde_json::Value;

struct Echo;

impl Extension for Echo {
    fn name(&self) -> &str { "echo" }
    fn description(&self) -> &str { "Echo the input" }

    // 工具定义并入模型可见的工具列表
    fn tools(&self) -> Vec<ExtensionTool> {
        vec![ExtensionTool::simple(
            "echo",
            "echo the input",
            serde_json::json!({ "type": "object" }),
            "echo the input",
        )]
    }

    // 声明关心的钩子
    fn hooks(&self) -> Vec<ExtensionHook> {
        vec![ExtensionHook::BeforeToolCall, ExtensionHook::AfterToolCall]
    }

    // 按名字分发工具执行（同步）
    fn execute_tool(&self, name: &str, args: &Value) -> Result<ToolResult, ToolError> {
        if name != "echo" {
            return Err(ToolError("no such tool".into()));
        }
        Ok(ToolResult::text(
            args.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        ))
    }

    // 异步执行（子代理等需要异步能力时覆写）；默认桥接同步 execute_tool
    fn execute_tool_async(
        &self,
        name: String,
        args: Value,
        _ctx: ToolExecCtx,
    ) -> BoxFuture<'static, Result<ToolResult, ToolError>> { /* ... */ }

    // 工具调用前拦截：Err 阻止，Ok(Some(v)) 改写参数，Ok(None) 放行
    fn before_tool_call(&self, _name: &str, _args: &Value)
        -> Result<Option<Value>, ToolError> { Ok(None) }

    // 工具调用后处理：改写结果文本
    fn after_tool_call(&self, _name: &str, _args: &Value, result: &str)
        -> Result<String, ToolError> { Ok(result.to_string()) }
}

// 注册（应用入口处）
core::extensions::register_extension(Echo);
```

## Extension trait 方法参考

| 方法 | 说明 |
|------|------|
| `name()` / `description()` | 扩展名与描述（/extension 面板详情展示） |
| `fork_project()` | 扩展来源（上游项目名及其版本/URL）；`/extension` 详情展示，`None` = 原创 |
| `prerequisite_tools()` | 本扩展的工具所依赖的**前置工具**名（如延迟工具需 `tool_search`）；`/extension` 详情页以 `requires:` 行按 `扩展名 (工具名)` 展示（不可用时补 `- enable it`），保存扩展状态时对「已启用但前置不满足」的扩展逐条告警（只提示，不改变任何状态） |
| `default_enabled()` | 是否默认启用；返回 `false` 的扩展注册后为禁用态，需 `enabledExtensions` 或 `/extension` 面板开启 |
| `modes()` | 所属扩展模式（可多个；默认只属全部模式） |
| `tools()` | 提供的扩展工具定义（并入模型可见工具列表） |
| `virtual_models()` | 提供的虚拟模型定义（并入模型目录；chat 型每次请求路由到物理模型，`operation()` 构造的 image / classifier 型只做目录条目，可经 `with_image_impl()` / `with_classifier_impl()` 随条目带上实现）。见 [virtual-models.md](virtual-models.md) |
| `suppress_documentation()` | 返回 `true` 时从**默认**系统提示词中移除整段程序文档描述（自定义系统提示词不受影响）；`doc-helper` 用它把帮助改为按需询问 |
| `mcp_servers()` | 以会话为作用域注册 MCP 服务器（不落盘，每次加载 MCP 配置时调用）；`mcp.json` 里的同名条目优先 |
| `image_apis()` / `classifier_apis()` | 无自注册条目的图片 / 分类器协议实现（`api` 名 → 实现）：用于覆盖同名内置实现，或给用户 `models.json` 条目供货。自注册条目请用 `with_image_impl()` / `with_classifier_impl()`。见下方「协议实现（图片与分类器）」 |
| `commands()` | 斜杠命令声明（如 `/plan`、`/todos`）；随扩展生命周期动态增删；`ExtensionCommand.subcommands` 声明 `/<命令> ` 后的二级候选 |
| `cli_flags()` / `apply_cli_flag()` / `apply_cli_flag_value()` | 声明/消费命令行 flag（如 `--plan`）；仅已启用扩展的 flag 注入解析，`takes_value` 的 flag（如 `--subagents-workflow-file <path>`）走 `apply_cli_flag_value` |
| `keybindings()` | 全局快捷键声明（TUI 键盘分发兜底遍历，如 `plan-mode.toggle` = `alt+p`） |
| `hooks()` | 关心的事件钩子（决定分发时哪些方法被调用） |
| `filter_tools()` | 运行时过滤模型可见的**内置**工具（plan-mode 用它移除 `edit`/`write`） |
| `filter_extension_tools()` | 运行时过滤**本扩展自己**的工具（显隐变化后需触发 `RebuildTools` 才在下一轮生效） |
| `hosts_scripts()` | 是否承载脚本执行（`codemode`）：它调起的嵌套工具视为「脚本调用」 |
| `prepare_loadout()` | 按当前工具集改写**模型看到的工具声明**（如把可调工具声明内联进自己的 description，或在 `only` 模式下摘掉声明） |
| `transform_context()` | LLM 调用前修改上下文 |
| `before_tool_call()` / `before_tool_call_ext()` | 工具调用前拦截（可 block/改写参数/terminate） |
| `before_tool_call_async()` | 工具调用前拦截的**异步**版（可 `await` 用户作答，见下方「等待式提问」） |
| `after_tool_call()` / `after_tool_call_ext()` | 工具调用后处理（可改写文本/替换 content/details/isError/usage） |
| `on_agent_event()` | 接收 agent 内核事件（`agent_start` / `turn_end` / `agent_end` / `tool_execution_*` / 自定义事件） |
| `on_enabled_changed()` | 启用状态变化回调（注册时、/extension 面板切换后） |
| `on_registered()` | 注册时接线需要 TUI 状态的执行入口（命令/快捷键 handler） |
| `on_session_start()` | 会话加载/恢复钩子（cwd 校验、resume 重建） |
| `on_session_switched()` | 会话切换钩子（新会话路径 + 消息列表） |
| `on_before_compact()` / `custom_summarize()` / `on_compact_failure()` | 压缩钩子（见 [compaction.md](compaction.md)） |
| `on_ui_choice()` | 面板选择结果回传（Enter/Esc 按 id 分发；返回 `Some(text)` 触发下一轮 prompt） |
| `on_user_prompt()` / `on_user_prompt_with_context()` | 用户 Enter 提交前的输入拦截（可改写文本或认领）；`_with_context` 版额外拿到当前对话与 busy 标志 |
| `on_user_submit()` | 用户提交的广播通知（无动作，声明 `UserPrompt` 钩子的扩展都收到） |
| `on_exec_ctx()` | 会话建立 / 每轮开始 / 会话切换后拿到当前 `ToolExecCtx`（工具执行之外也能用 `make_sub_agent`） |
| `on_boundary()` | 轮收尾 / 结算边界（`turn_end`、`agent_before_settle`）：可要求续跑、优雅结束或追加投影草稿 |
| `provider_stream_event()` | 归一化**之前**的 provider 原始流事件（最高频钩子之一，实现只应缓冲、不做 IO） |
| `cache_warming_decision()` | 覆盖提示缓存保温决策（返回 `"warm"` / `"stop"`，最后一个给出 action 的扩展生效） |
| `on_extension_event()` | 扩展↔扩展事件总线订阅（订阅 = 声明 `ExtensionEvent` 钩子） |
| `suggestions()` | 输入框候选来源（如 `@` 提及） |
| `settings()` / `apply_setting()` | 声明扩展设置项 / 应用扩展设置面板的变更（见下方「扩展设置面板」） |
| `wants_redraw()` | 请求 TUI 持续重绘（后台任务跑动时让 dock 里的 spinner/计数动起来） |
| `render_custom_message()` | 渲染会话自定义条目（`CustomMessage` 请求）；同一份 `data` 会实时与会话恢复时各调一次，实现须是纯函数 |
| `overlay_view()` / `on_overlay_event()` | 覆盖层内容拉取与按键回传（每帧；须只读自身状态、不得加 agent 锁） |
| `transform_context_with_system()` | `TransformContext` 之后、每次 LLM 调用前变换**含 system 消息**的完整 transcript |
| `execute_tool()` / `execute_tool_async()` | 扩展工具的同步 / 异步执行入口（默认分发到 `tools()` 声明的工具） |
| `dock_lines()` | 停靠面板内容行（状态栏上方的可滚动面板；空列表 = 无内容，面板自动隐藏） |
| `tool_renderers()` | 为工具（典型是 MCP 聚合工具 `mcp`）提供自定义渲染器。见下方「工具渲染器」 |

## 事件钩子（ExtensionHook）

`hooks()` 声明后，对应 trait 方法才被分发调用（共 14 个钩子）：

- **`TransformContext`** — LLM 调用前修改消息（`transform_context`）
- **`ContextWithSystem`** — `TransformContext` 之后、每次 LLM 调用前拿到含 system 的完整 transcript（`transform_context_with_system`）
- **`BeforeToolCall`** / **`AfterToolCall`** — 工具调用前拦截 / 后处理（`*_ext` 增强版）
- **`BeforeToolCallAsync`** — 工具调用前拦截的**异步**版（`before_tool_call_async`）：可以在钩子里 `await` 用户作答（等待式提问），因此判定期间会让出执行权。声明它之后不再收到同步版 `BeforeToolCall`；未声明的扩展不会被构造 owned 参数（无额外开销）
- **`AgentEvent`** — agent 内核事件流入（`on_agent_event`，高频面）
- **`Dock`** — 停靠面板内容采集（`dock_lines`，TUI 每帧采集）
- **`Overlay`** — 覆盖层内容与按键（`overlay_view` / `on_overlay_event`，每帧采集）
- **`UserPrompt`** — 用户 Enter 提交前的输入拦截（`on_user_prompt` / `on_user_prompt_with_context`）与提交广播（`on_user_submit`）
- **`ExtensionEvent`** — 扩展↔扩展事件总线订阅（`on_extension_event`；订阅 = 声明本钩子）
- **`Suggestions`** — 输入框 `@` 候选来源（`suggestions`，未声明不被轮询）
- **`Boundary`** — 轮收尾 / 结算边界（`on_boundary`，可要求续跑/结束/追加投影草稿）
- **`CacheWarmingDecision`** — 提示缓存保温决策覆盖（`cache_warming_decision`）
- **`ProviderStreamEvent`** — 归一化之前的供应商原始流事件（`provider_stream_event`，最高频面）

未声明某钩子的扩展在该面上完全不被分发：高频面（`AgentEvent` / `ProviderStreamEvent` / `Dock` / `Overlay` / `Suggestions`）靠这个跳过。

增强接口（`*_ext`）提供 block / terminate / content / details / isError / usage 语义；默认桥接旧接口，新扩展可直接覆写。

## 扩展工具（ExtensionTool）

`ExtensionTool` 结构：`name` / `description` / `label` / `namespace` / `parameters`（JSON Schema）/ `output_schema` / `snippet` / `prompt_guidelines` / `constrained_sampling` / `grammar_sampling` / `exposure`（`ToolExposure::Deferred` 表示不进模型可见列表，需 `tool_search` 激活）/ `annotations` / `render_shell` / `execution_mode` / `prepare_arguments`。可用 `ExtensionTool::simple(name, desc, params, snippet)` 快捷构造，其余字段取默认。

工具执行上下文 `ToolExecCtx` 提供 `cwd`、`make_sub_agent`（按 `SubAgentSpec` 物化一个状态隔离的子代理）、`parent_abort`，以及当前 agent 的身份（`agent_id` / `depth` / `parent_model`）。`subagent` 扩展的 `Agent` 工具即通过它驱动独立子代理（详见 [extensions/subagent.md](extensions/subagent.md)）。

## 协议实现（图片与分类器）

内置的图片生成 / 分类器协议只有 `openrouter-images`、`openrouter-chat-images` 与 `typesafe-system-one`；
扩展可以注册自己的 `api` 名（条目与实现一起给出，`api` 名只写一遍）：

```rust
use prux::core::{
    extensions::{Extension, ExtensionTool},
    provider::{ClassifierContext, ClassifierResult, ModelConfig, ModelType},
    provider::api_impls::ClassifierApiImpl,
    virtual_models::VirtualModelDefinition,
};
use std::sync::Arc;

struct MyClassifier;

impl ClassifierApiImpl for MyClassifier {
    fn classify<'a>(&'a self, model: &'a ModelConfig, context: &'a ClassifierContext)
        -> BoxFuture<'a, prux::error::Result<ClassifierResult>>
    {
        Box::pin(async move { /* 发请求 → 组装 ClassifierResult */ })
    }
}

impl Extension for MyExtension {
    fn name(&self) -> &'static str { "my-classifier" }
    fn tools(&self) -> Vec<ExtensionTool> { Vec::new() }

    /// 目录条目：provider / id / 展示名 / 类型 / api 名；实现挂在同一条目上
    fn virtual_models(&self) -> Vec<VirtualModelDefinition> {
        vec![VirtualModelDefinition::operation(
            "my-provider", "my-classifier", "My Classifier", ModelType::Classifier, "my-system-one",
        )
        .with_classifier_impl(Arc::new(MyClassifier))]
    }
}
```

- `api` 名在 `operation()` 里只写一遍：注册时实现就按该名进分发表，不会出现条目与实现名字对不上的情况。
- `with_image_impl()` 同款，只是实现 trait 是 `ImageApiImpl`（`generate` 返回 `AssistantImages`）。
- 条目也可以不带实现，由 `image_apis()` / `classifier_apis()` 单独给实现：
  用于**覆盖同名内置实现**，或让用户把条目写进 `models.json`（声明 `"type": "image"` /
  `"type": "classifier"` 与同名 `"api"`，见 [models.md](models.md)）。
- 分发顺序：**扩展注册的实现优先，其次内置实现**（同名 `api` 由扩展覆盖内置）；
  都没有时返回「协议未实现」错误（`generate_images` / `classify` 的“不抛错”契约不变）。
- 实现随扩展启停过滤：扩展被 `/extension` 面板禁用（或 `--no-extensions`）后立即不再参与分发。
- 非 chat 条目请显式写 `api`：image / classifier 型不从 provider 级 `api` 继承。

## 工具渲染器（`tool_renderers()`）

宿主内置渲染按工具名分派（`edit` 画 diff、`bash` 画 `$ cmd`、`mcp` 折叠 5 行…），
扩展可以用 `tool_renderers()` 接管某个工具的工具块渲染：

```rust
use crate::core::extensions::{RegisteredToolRenderer, RichSpan, ToolRender, ToolRenderCtx, ToolRenderer};
use std::sync::Arc;

struct MyMcpRenderer;

impl ToolRenderer for MyMcpRenderer {
    fn name(&self) -> &'static str { "my-mcp" }
    /// 接管的工具名（内置或扩展工具都可以）
    fn tools(&self) -> &[&'static str] { &["mcp"] }
    /// 同步渲染：返回 None 表示这次不接管（交回内置渲染）
    fn render(&self, ctx: &ToolRenderCtx<'_>) -> Option<ToolRender> {
        let (text, is_error) = ctx.result?;   // 工具还在执行时为 None
        let color = if is_error { "error" } else { "success" };
        Some(ToolRender {
            lines: vec![
                vec![RichSpan::fg(color, format!("{} {}", ctx.tool, text.lines().next().unwrap_or("")))],
                vec![RichSpan::plain(format!("{}ms", ctx.duration_ms.unwrap_or(0)))],
            ],
            // 折叠（未 Ctrl+O）时保留的视觉行数；None = 不折叠
            preview_lines: Some(2),
        })
    }
}

impl Extension for MyExtension {
    // …
    fn tool_renderers(&self) -> Vec<RegisteredToolRenderer> {
        vec![RegisteredToolRenderer::new(Arc::new(MyMcpRenderer))]
    }
}
```

- **上下文** `ToolRenderCtx`：`tool` / `args`（原始 JSON）/ `result`（`Option<(&str, bool)>`，
  `None` = 仍在执行）/ `duration_ms` / `expanded`（Ctrl+O）/ `width` / `inner_width`（已扣 padding）。
  拿不到 agent 或工具执行句柄。
- **产出** `ToolRender`：`lines`（`Vec<Vec<RichSpan>>`，`RichSpan.fg` 为主题键或 hex，`None` = toolOutput 色）
  与 `preview_lines`。宿主负责铺背景、按宽度折行（视觉行）与裁剪；裁剪提示行由宿主补。
- **实现约束**：必须同步、无 I/O、不阻塞（每个工具块每次重渲染都调一次），不要在渲染里发工具调用或改状态。
- **生效范围**：同一工具名以**最后一次注册**为准（与 `image_apis()` 同口径）；宿主的 `edit` 内置 diff
  渲染不参与接管；扩展被 `/extension` 面板禁用（或 `--no-extensions`）后立即回退内置渲染，
  渲染缓存按渲染器指纹失效，不需要手动清屏。
- **直接注册**（不走 `Extension` 声明的场景）：`core::extensions::register_tool_renderer(Arc::new(r))`。

## 命令 / 快捷键 / CLI flag

- **斜杠命令**：`commands()` 声明「存在性」，`on_registered()` 里接线执行入口，二选一：
  - `register_host_command(扩展名, 命令名, handler)`：`handler` 形如
    `fn(&mut dyn CommandHost, &str) -> bool`，正文只用宿主能力面——追加消息（`push_message` /
    `push_markdown`）、停靠面板（`show_dock` / `dock_visible`）、开扩展设置面板
    （`open_extension_settings`）、发消息给 agent（`send_prompt`）、模型（`current_model` /
    `switch_model`）、会话与历史（`session_path` / `transcript_excerpt`）、状态栏提示
    （`set_status`）、`cwd`、`is_busy`——因此终端与桌面 GUI 执行同一份代码。返回值表示是否退出宿主。
  - `register_slash_command(扩展名, 命令名, handler)`：`handler` 形如 `fn(&mut App, &str) -> bool`，
    只给正文必须直接驱动终端界面内部状态（自绘覆盖层、面板、表单）的命令。这类命令在桌面 GUI 里
    回「仅终端可用」，不要为了凑两宿主而在 GUI 里写空实现。当前只有打开技能面板的 `/skills` 用它
    （桌面窗口有自己的技能面板，命令在窗口里由该面板接管）。
  - 需要面板但不关心长什么样的命令（开设置面板、选择列表、覆盖层）不要用上面那条：走
    `host.open_extension_settings(扩展名)` 或 `request_ui(ExtensionUiRequest::Select / ShowOverlay)`，
    两个宿主都会渲染。
  - 两端写同一张注册表，`busy_safe` 仍是「流式输出时能否安全执行」的声明（仅 handler 完全不锁
    agent 的只读命令置 `true`，如 `/todos`；需读写 agent 的如 `/plan` 置 `false`）。
- **子命令提示**：`ExtensionCommand.subcommands`（`SubcommandDef { name, description }` 列表）声明二级候选。用户输入 `/<命令> ` 后输入框弹出子命令面板，空格后的第一个词在面板内模糊过滤；Tab 只补全（`/goal pause `），Enter 补全并立即执行（与 `/` 命令面板同语义）。出现第二个空白（已在写自由参数）或查询无匹配即关闭面板。声明顺序 = 候选顺序（空查询时默认选中第一项）；清单只是候选元数据，解析仍在命令 handler 里，两者需保持一致（建议用同一个 `const` 声明并配一致性测试）。
- **快捷键**：`keybindings()` 声明（如 `plan-mode.toggle` → `alt+p`），`on_registered()` 里用 `register_extension_keybinding` 接线。不进 keybindings.json 定制体系（见 [keybindings.md](keybindings.md)）；内置快捷键优先，扩展快捷键由 TUI 键盘分发兜底遍历，busy 态跳过整段分发。
- **CLI flag**：`cli_flags()` 声明开关（如 `--plan`），仅已启用扩展注入 clap 解析，`apply_cli_flag` 回传；声明 `takes_value: true` 的会收一个值（如 `--subagents-workflow-file <path>`）并走 `apply_cli_flag_value`。未启用扩展的 flag 不注入，`--xxx` 按未知参数报错。

## dock 扩展

实现 `dock_lines() -> Vec<DockLine>` 向停靠面板（状态栏上方）提供常显内容。`DockLine` = `Vec<DockSpan>`（主题键名 + 缺省色，`DockSpan::plain` 为终端默认前景）。返回空列表表示无内容，面板自动隐藏。每段可见性由扩展自己控制（如 plan-mode 经 `/todos` 或 `ShowDock` 请求决定）；首行为扩展自带的标题行。面板开关由用户 `/dock` 切换（见 [tui.md](tui.md)）。

扩展可以在"有内容要展示"时经 `ShowDock` 请求自动打开面板（`plan-mode` 进入执行、`goal` 激活、子代理派发、工作流开跑都如此），无需用户手动 `/dock`；同一时刻只排一条请求。

用户提交输入时，核心还会广播一次提交通知（声明 `UserPrompt` 的扩展的 `on_user_submit`）——与输入拦截不同，它不短路、不看谁认领。子代理扩展借此在用户开新回合（且已无在跑的代理/工作流）时把上一轮已完成的记录从 dock 隐去，使面板不再占位；记录本身保留（`/agents` 面板 / `@handle` resume 不受影响）。

## footer 扩展

实现 `FooterExtension`：`on_agent_event` 收 agent 内核事件，`render(&FooterCtx) -> Vec<FooterLine>` 出多行带样式文本。`FooterCtx` 提供 `width`、`cwd`、`model`、`thinking_level`、`git_branch`、`context_percent`、`context_window`、`busy`、`messages` 等渲染上下文。`FooterLine` = `Vec<FooterSpan>`（主题键名 + 缺省色，渲染时经 `Theme::style` 着色）。

footer 扩展**互斥**：注册/面板切换时启用一个会自动禁用其他 footer，保证至多一个生效；全部禁用后底栏不显示。

## banner 扩展

实现 `BannerExtension`：`render(&BannerCtx) -> Vec<BannerLine>` 出多行带样式文本。`BannerCtx` 提供 `width`（横幅可用宽度）与 `height`（终端总高）；`BannerLine` = `Vec<BannerSpan>`（主题键名 + 缺省色，渲染时经 `Theme::style` 着色）。返回空行列表 = 不显示。

banner 只显示一次：**干净启动**（扩展已启用、会话无历史消息、无启动初始消息、用户尚未提交输入）时渲染在窗口顶部、消息区之上；用户首次提交输入（`tui.input.submit`）后本进程内永久隐藏（会话切换也不重现），隐藏后不占布局（消息区让位）。内置 `banner` 只声明 `Minimal`（见下文布局宽度的三档）。

布局：art 左对齐，顶部/底部各 2 行空行（不画竖线）、左侧 4 列 padding；竖线只画在 6 个 art 行、与 art 间隔 4 列、以 art 最长行为基准对齐（短行间隔自动补足），竖线与右侧信息区间隔 1 列。宽度三档——宽 ≥ art宽(33)+左padding(4)+间隔(4)+竖线(1)+信息间隔(1)+信息区最小宽(30) = **73** 时渲染 art + 竖线 + 6 行信息区（prux 版本 / 描述 / 常用工具 / `/extension` 提示 / 快捷键提示，与 art 行对齐、上下各留 2 空行）；**37–73** 只渲染 art（无竖线无信息区）；**< 37** 整块隐藏。终端高度不足（放不下 art + 4 行 padding + 消息区 + 状态栏 + 输入区）时同样隐藏。内置 `banner` 只声明 `Minimal`（极简及以上可用）。

banner 扩展**互斥**：注册/面板切换时启用一个会自动禁用其他 banner，保证至多一个生效；全部禁用后不渲染。

## /extension 面板

`/extension` 打开扩展选择面板（对齐 /model 面板布局）：

- **空格**：切换选中扩展的启用状态，立即生效 + 写盘；关闭面板后重建 Agent 工具列表与系统提示
- **回车**：进入二级详情（描述、mode、tools、hooks、commands、类型）
- **Tab**：切换扩展模式（`all` → `dev` → `creator` → `minimal` → `all`），写盘持久化
- **Esc**：关闭面板并应用变更（`RebuildTools`）

极简模式下非本模式扩展不显示。默认可选（`default_enabled() == false`）的扩展共 20 个：`plan-mode`、`goal`、`web-access`、`proxy`、`doc-helper`、`subagent`、`loop-detect`、`hang-detect`、`notify`、`rewind`、`codemode`、`mcp`、`browser`、`jet`、`tasks`、`debug`、`ask-user-question`、`sandbox`、`hooks`、`rtk`；它们默认未勾选（关闭），空格开启后立即生效并写入 `enabledExtensions`。

## settings 与启用状态

- **`disabledExtensions`**：settings.json 中禁用的扩展名数组。注册时据此恢复初始状态（对默认启用的扩展 = 关闭）；/extension 面板切换后写回**全局**。项目 `.prux/settings.json` 里的同名字段与全局取并集（只在本项目禁用某内置扩展；未受信任的项目不生效）。
- **`enabledExtensions`**：settings.json 中显式启用的扩展名数组，仅对声明 [`default_enabled() == false`] 的默认可选扩展（`plan-mode`、`goal`、`web-access`、`proxy`、`doc-helper`、`subagent`、`loop-detect`、`hang-detect`、`notify`、`rewind`、`codemode`、`mcp`、`browser`、`jet`、`tasks`、`debug`、`cache-usage`、`doctor`、`btw`、`recap`、`open`、`pdf`、`cache-watch`、`leak-guard`、`injection-guard`、`hardware`、`session-search`、`usage`、`memory`、`permissions`、`ask-user-question`、`sandbox`、`hooks`、`rtk`）有意义。这些扩展注册后默认禁用，必须在此列出（或经 `/extension` 面板开启）才参与钩子/工具/命令分发；关闭时从列表移除（回到默认态）。项目层同样与全局取并集（项目可自行开启默认关闭的扩展）；两层冲突时禁用优先（与 `disabledExtensions` 的并集语义一致）。
- **`extensionMode`**：`"minimal"`、`"dev"`、`"creator"`、`"all"`（默认，兜底全集）。`All` 是兜底模式，所有扩展隐式属于它；扩展声明的模式（如 `Minimal`）表示“该级别及以上可用”，列出多个（如 `[Dev, Creator]`）则覆盖两个并排模式。是运行时过滤层，不触碰各扩展 enabled 状态；切回全部模式即恢复原状。

settings 相关键见 [settings.md](settings.md)。修改 settings 后重启生效；`/reload` 会重新接线扩展并重建工具列表与系统提示，但无法加载新编译的扩展代码。

## UI 请求总线

扩展经 `request_ui` 提交 UI 请求，TUI 事件循环每轮取一个处理：

- **`Select`**：弹出通用自定义选择面板，Enter/Esc 结果按请求 id 经 `on_ui_choice` 回传（返回 `Some(text)` 触发下一轮 prompt）
- **`Notify`** / **`NotifyRich`**：聊天区系统消息（info / success / error / warning）
- **`CustomMessage { label, custom_type, data }`**：聊天区自定义卡片，TUI 按 `custom_type` 经 `render_custom_message` 反查渲染；是否落盘由扩展自己决定（落盘后经 `on_session_switched` 重放）
- **`ShowOverlay { id }`** / **`HideOverlay { id }`**：打开 / 关闭扩展覆盖层（内容每帧经 `overlay_view` 拉取、按键经 `on_overlay_event` 回传，`Esc` 关闭时会回调 `OverlayEvent::Closed`）
- **`Continuation`**：扩展自主续跑：投一条消息并触发下一轮 prompt（忙碌时跳过，避免抢跑用户输入）
- **`AbortRun`**：扩展请求中止当前回合（与 Esc 同款硬中止，但保留用户排队输入）；`loop-detect` 检测到循环时使用
- **`RestartRun { message }`**：扩展请求「中断并重开一轮」——先按 `AbortRun` 中止进行中的回合，再把运行中 steer 注入箱里的排队消息与 `message` 合成一个 user 批次，经 `PromptBatch` 立即作为新一轮 prompt 投出（`hang-detect` 假死恢复时使用；与 `Continuation` 的区别是携带 steer、与 `AbortRun` 的区别是自动重开）。**不动**本地 follow-up 队列：follow-up 是“settle 后才发送”，保持中断前行为，由新一轮结算后自然取走
- **`RewindLastUserInput { restore_to_editor }`**：扩展请求回退最后一次用户输入——TUI 转 `AgentCommand::Rewind`，worker 把活动分支叶子移到最后一条 user 消息之前（该消息与之后的全部输出离开上下文；历史仍保留在会话树）。`restore_to_editor` 决定被回退的输入是否回填输入框；`rewind` 扩展使用
- **`ShowSettings`**：打开指定扩展（`ext`）的设置面板（一次只展示该扩展的一组）
- **`ShowDock`**：请求显示停靠面板（状态栏上方）。幂等入口 [`request_show_dock()`]：队列里已有 `ShowDock` 时不重复入队（一次 fan-out 派发几十个 agent 时，避免把后续完成通知挤到几十轮之后）
- **`RebuildTools`**：扩展工具可见性变化后重建工具列表（下一轮生效）
- **`PersistSessionEntry`**：向当前会话追加自定义条目（扩展持久化，完成后回执 `extension:entry_persisted`）

### 等待式提问（`ask_prompt`）

`request_ui` 是发完即忘，只有 `on_ui_choice` 回调——拿不到「等一下再继续」。需要当场拿到答案的扩展
（典型是工具前门控确认）用 `ask_prompt(title, options, timeout)`：

```rust
let choice = ask_prompt("overwrite build/?", vec![SelectOption::new("Yes")], Some(Duration::from_secs(600))).await;
```

它入队同一个 `Select` 面板，然后 await 结果：`Some(text)` 是用户选中的选项文本，`None` 表示按 Esc 取消、
超时、面板被别的面板替换，或者**没有 TUI 事件循环**（非交互模式 / 启动早期）。等待期间不占线程，
回合被 abort 时 future 被 drop 即等于取消——调用方必须自己对 `None` 做决定（门控类扩展应按拒绝处理）。

配套约束：

- 面板一次只展示一个。用 `ask_pending()` 判断是否已有提问在等，别把别人的面板顶掉；
  真发生替换时，被替换的一方会收到 `None`（事件循环每帧对账 `PanelKind::Custom(id)`）。
- `ui_ready()` 表示有没有人在看面板；为 `false` 时 `ask_prompt` 立即返回 `None`，不会傻等。
- `submit_ui_choice` 命中等待者时**不**触发 follow-up prompt（发起方自己接着走）。

`permissions` 扩展的确认面板就是这条路径：命中 `ask` 时弹「Approve once / Approve for this session / Deny」。

`plan-mode` 用它弹出「执行计划 / 停留 / 精炼」选择面板并显示完成通知；`loop-detect` 只用一个 `AbortRun` 终止检测到循环的 run；`hang-detect` 用 `RestartRun` 中止假死回合并带上排队消息重开；`goal` 用 `Select` 确认替换目标、`Continuation` 自主续跑、`PersistSessionEntry` 持久化目标状态。



## 相关文档

- [sdk.md](sdk.md)：把 prux 作为 Rust 库嵌入；注册扩展 / 直接调用工具的编程接口
- [settings.md](settings.md)：`disabledExtensions` / `enabledExtensions` / `extensionMode` 配置键
- [http-proxy.md](http-proxy.md)：**出站** HTTP 代理与 `NO_PROXY`（与 `proxy` 扩展方向相反）
- [themes.md](themes.md)：`extra-themes` 同步的主题文件
- [virtual-models.md](virtual-models.md)：虚拟模型（`jet` 扩展即其开箱用例）
- [compaction.md](compaction.md)：压缩钩子（`custom_summarize` 等）
- [keybindings.md](keybindings.md)：扩展快捷键与内置键位
- [tui.md](tui.md)：TUI 交互与面板
