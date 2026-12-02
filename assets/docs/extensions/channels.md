# channels（Telegram 桥）

`channels` 扩展用 Telegram Bot 的长轮询收消息：白名单内每个 chat 的消息都作为**用户消息**注入
当前会话（空闲时起一轮，忙碌时并进 steer 队列），再把这一轮**最后一条** assistant 回复发回发起
对话的那个 chat。模型、工具与会话历史与终端里完全一致。

**默认不启用**，且仅在 `Dev` / `Creator` 模式（及 `All`）下可用；需要你自己建 bot、填 token。
开启顺序：`/extension` 面板（或 `settings.json` 的 `enabledExtensions`）启用扩展 → 它按缺省值写出
`agent_dir()/extensions/channels.json`（已存在则不动）→ 改这个文件填 token 与 chat id。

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

`enabled`、`allowedChatIds` 在这段回复里**都没有**，别指望它给出 chat id。

token 等于这个 bot 的密码：谁拿到都能以它的身份收发消息。一旦它出现在聊天记录、日志、
提交或截图里，就当已泄露——去 BotFather 发 `/revoke` 换一串新的，旧的那串立刻失效。

## 2. 拿 chat id

先给刚建好的 bot 发一条消息（私聊里说句 `hi`），然后在本机执行：

```bash
curl -s "https://api.telegram.org/bot<TOKEN>/getMe" | jq '.result.id'
```

没装 `jq` 就退一步：

```bash
curl -s "https://api.telegram.org/bot<TOKEN>/getMe" | grep -o '"chat":{"id":-\?[0-9]*'
```

拿到的数字就是 chat id：

- 私聊是正数（如 `123456789`）；
- 群聊 / 频道是负数（如 `-1001234567890`），且必须先 @bot 或被回复一次，
  `getMe` 才看得到这个群；
- 返回 `[]` 或空列表：消息已被别处消费（**prux 自己正在轮询时就会这样**）——先别让扩展跑
  起来，或另建一个临时 bot 去查；
- 只想查自己的 id 可以找 `@userinfobot`，但群 id 仍得用上面的办法。

下面各节示例里的 `123456789` 是**占位符**，不是真值：照抄进 `allowedChatIds` 的结果是
名单里没有你，任何消息都不被应答。

## 3. 写配置

配置在 `agent_dir()/extensions/channels.json`（默认终端下是 `~/.prux/extensions/channels.json`），
键为 camelCase，未出现的键取缺省。首次启用扩展时文件按下面这份默认值落盘（已存在的文件不动），
所以启用后直接去改它就行：

```json
{
  "telegram": {
    "enabled": true,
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
| `enabled` | `true` | 扩展开着时是否连网轮询；设 `false` 则完全不出站，适合暂时停掉又不关扩展 |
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

## 4. 检查状态

`/channels` 打印一行当前状态：

```
channels: running · token configured · replies to 1 chat(s)
```

三段分别是轮询状态（`running` / `stopped`）、token 是否取到（`configured` / `missing`）、
应答范围（`nobody (allowedChatIds is empty)` / `N chat(s)` / `any chat (allowAllChats)`）。
它不锁 agent，随时可以敲。

## 行为边界

- **单会话**：注入的是**当前会话**，扩展不另建会话；在 TUI 里切会话，后续消息跟到新会话。
- **只回最后一次**：一轮里可能有多条 assistant 消息（工具调用之间），只在整轮 settle 时把最后
  一条的文本发回去，不逐条刷屏；被中断的一轮不回复。
- 改配置后不会自动重连：先关掉扩展 / 退出重启，新的 `channels.json` 才会被读。
