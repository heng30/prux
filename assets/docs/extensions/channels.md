# channels（Telegram 桥）

`channels` 扩展用 Telegram Bot 的长轮询收消息：白名单内每个 chat 的消息都作为**用户消息**注入
当前会话（空闲时起一轮，忙碌时并进 steer 队列），再把这一轮**最后一条** assistant 回复发回发起
对话的那个 chat。模型、工具与会话历史与终端里完全一致。

**默认不启用**，且仅在 `Dev` / `Creator` 模式（及 `All`）下可用；需要你自己建 bot、填 token。
开启顺序：`/extension` 面板（或 `settings.json` 的 `enabledExtensions`）启用扩展 → 它按缺省值写出
`agent_dir()/extensions/channels.json`（已存在则不动）→ 改这个文件填 token 与 chat id →
在**要接管的那个 prux 进程**里敲 `/channels start`。

启扩展不等于开始连网：同一个 bot token 只能被一个进程长轮询（第二个进程会收到 Telegram 的
409 Conflict），自动启动只会让先起来的进程随机抢到它。所以轮询永远是手动起的。

## 1. 拿 bot token

1. 在 Telegram 里搜 `@BotFather`，发 `/newbot`，按提示起名字；
2. 它回一段排版固定的成功消息，里面**只有一个值能填进配置**：

   ```
   Use this token to access the HTTP API:
   8123456789:AAHoDdCNK1kG8xxxxxxxxxxxxxxxxx
   ```

   这一整串（`<数字>:AA<35 位>`）就是 `botToken`，原样照抄。

同一条回复里其它东西都不进配置：

| 回复里的内容 | 对应配置 |
|---|---|
| `Use this token to access the HTTP API:` 下面那一行 | `telegram.botToken` |
| `t.me/<名字>` 与 `<名字>`（如 `t.me/MyPruxBot`） | 无——bot 的用户名，只用来在 Telegram 里搜到它 |
| description / about / profile picture / `/help` / Bot Support / API 文档链接 | 无——BotFather 的客套话与引导 |

`allowedChatIds` 在这段回复里**没有**，别指望它给出 chat id。

token 等于这个 bot 的密码：谁拿到都能以它的身份收发消息。一旦它出现在聊天记录、日志、
提交或截图里，就当已泄露——去 BotFather 发 `/revoke` 换一串新的，旧的那串立刻失效。

## 2. 拿 chat id

私聊里 `chat.id` 就等于你自己的 user id，不用碰 bot API：在 Telegram 里搜 `@userinfobot`，
发 `/start`，它回一行 `Id: 123456789`，这个数字就是 chat id，直接填进 `allowedChatIds`。

群聊 / 频道的 id 与你的 user id 不同，且是负数（如 `-1001234567890`）：把 bot 拉进群，
再用会在群里报 id 的机器人（如 `@RawDataBot`）查。

下面各节示例里的 `123456789` 是**占位符**，不是真值：照抄进 `allowedChatIds` 的结果是
名单里没有你，任何消息都不被应答。

## 3. 写配置

配置在 `agent_dir()/extensions/channels.json`（默认终端下是 `~/.prux/extensions/channels.json`），
键为 camelCase，未出现的键取缺省。首次启用扩展时文件按下面这份默认值落盘（已存在的文件不动），
所以启用后直接去改它就行：

```json
{
  "telegram": {
    "botToken": "$TELEGRAM_BOT_TOKEN",
    "allowedChatIds": [123456789],
    "allowAllChats": false,
    "maxReplyChars": 3500,
    "pollTimeoutSecs": 25,
    "requestTimeoutSecs": 30
  }
}
```

| 键 | 缺省 | 说明 |
|---|---|---|
| `botToken` | 无 | token 本身，或 `$ENV_VAR` 形式引用环境变量（如 `$TELEGRAM_BOT_TOKEN`） |
| `botTokenEnv` | 无 | 从哪个环境变量读 token；`botToken` 有值时忽略 |
| `allowedChatIds` | `[]` | 允许应答的 chat id 列表 |
| `allowAllChats` | `false` | 放开白名单，任何 chat 都应答 |
| `maxReplyChars` | `3500` | 单条回复字符上限，超出截断并追加 `[truncated]` |
| `pollTimeoutSecs` | `25` | 长轮询在 Telegram 侧挂起等待新消息的秒数 |
| `requestTimeoutSecs` | `30` | 单次 HTTP 请求超时秒数 |

token 的解析顺序：`botToken` 字面量 → `botToken` 若是 `$VAR` 则读该变量 → `botTokenEnv` 指定的
变量 → `TELEGRAM_BOT_TOKEN`。四处都没有时扩展不启动，并在聊天区提示缺 token——把 token 留在
环境变量里（`botToken: "$TELEGRAM_BOT_TOKEN"`）可以避免把凭据写进配置文件。

**白名单是默认关门的**：`allowedChatIds` 为空且 `allowAllChats` 不是 `true` 时，谁都不应答。
未授权的 chat 一律**不回**——回了就等于对外确认「这个 bot 是活的」。`allowAllChats: true` 等于把
一个能读写本机的 bot 对全世界开放，慎用。

## 4. 启动、停止与状态

- `/channels start`：在当前进程开始长轮询；没有 token 时只在聊天区提示，不连网；
- `/channels stop`：停掉轮询，bot 交还给别的进程；
- `/channels status`（等同无参数的 `/channels`）：打印一行当前状态。
- 敲 `/channels ` 弹出子命令候选时，`status` 排在最前面，回车只会打印状态；`start` 要自己选。

```
channels: running · token configured · replies to 1 chat(s)
```

三段分别是轮询状态（`running` / `stopped`）、token 是否取到（`configured` / `missing`）、
应答范围（`nobody (allowedChatIds is empty)` / `N chat(s)` / `any chat (allowAllChats)`）。
这三条命令都不锁 agent，随时可以敲。

**没 start 就什么都不发**：扩展开着但 `stopped` 时既不收消息，也不会把终端里的回合推到聊天——
两边都没动静，不会只推一半。

**多开 prux 时**：bot 只跟着你敲了 `/channels start` 的那个进程；别的进程即便开着 channels 扩展
也不会去抢，它们要么没在轮询，要么会收到 409 报错——在你要用的那个进程里 `start` 即可。

## 5. 问卷接管

轮询运行期间，`ask_user_question` 的问卷除了照常弹在终端覆盖层上，还会发到 chat 里等一条回复：

```
The agent needs a few decisions from you.
Reply with one line per question, in order: the option number, its label, or your own text.
The (multi select) questions accept several picks: separate numbers with commas, e.g. 1, 3.
/cancel to skip.

1. Which database? [single select]
  1) Postgres — solid, needs a server
  2) SQLite — simple, single file

2. Which extras? [multi select]
  1) Cache — warm responses
  2) Metrics — usage counters
```

- **一行一题**：第 1 行答第 1 题，依次往下；只有一道题时整条回复都算这题的答案（可以多行）；
  多出来的行算整份问卷的备注；
- **认编号也认标签**：写 `2`、`Postgres`（不区分大小写）都算选中；多选写 `1, 3`；认不出的词
  当成自由作答原文交给模型；
- **`/cancel`**：弃答，模型收到「用户拒绝回答」；
- 问卷等作答期间，该 chat 发来的**任何**消息都算答案，不会再起新一轮对话；
- **先答的那边算数**：在终端答完，聊天里那条问卷随即作废（之后再发消息就是普通消息）；
  在聊天里答完，终端覆盖层自动收起。`/channels stop` 停掉轮询后问卷只弹在终端上。

## 6. 从聊天里发命令

只认下面五条，其它 `/xxx` 仍按普通用户消息进对话（不会误触发那些需要面板或参数的命令）：

- `/help`：列出这些命令；`/channels start` 成功后 bot 也会主动发一遍，不用记；
- `/stat`：把终端底栏当前显示的内容念回来（目录与分支、上下文占用、token 与费用、模型名等，
  取决于启用的是哪种底栏）。GUI 没有底栏，那里会回一句「没有底栏数据」；
- `/new`：开一个新会话，等同在终端敲 `/new`；
- `/compact`、`/compact <摘要指令>`：手动压缩上下文；
- `/cancel`：弃答当前问卷（只在问卷等作答时有效）。

命令执行后 bot 会回一句确认；**问卷等作答期间前四条不生效**——那时候这个 chat 发来的任何消息
都算答案，先答完或者发 `/cancel`。

## 行为边界

- **单会话**：注入的是**当前会话**，扩展不另建会话；在 TUI 里切会话，后续消息跟到新会话。
- **只回最后一次**：一轮里可能有多条 assistant 消息（工具调用之间），只在整轮 settle 时把最后
  一条的文本发回去，不逐条刷屏；被中断的一轮不回复。
- 改 `channels.json` 里的 `allowedChatIds`、`allowAllChats` 与轮询相关数值**不用重启**：
  每次轮询都重读配置（最迟一轮长轮询之后生效）；改 `botToken` 或 `requestTimeoutSecs` 则要重启。
- 关掉扩展（`/extension` 面板）或退出进程会停掉轮询，下次启动要重新 `/channels start`。
