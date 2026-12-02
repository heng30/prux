//! `channels` 的配置层：`agent_dir()/extensions/channels.json`。
//!
//! 只声明本扩展消费的键，未知键忽略；每个字段可选，缺失取缺省。
//! 凭据支持 `$ENV_VAR` 间接引用（见 [`resolve_credential`]）。

use crate::core::{config_cache::ConfigCache, settings_manager::agent_dir};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::RwLock,
};

/// 配置目录子路径
const CONFIG_SUBDIR: &str = "extensions";

/// 配置文件名（位于 `agent_dir()/extensions/` 下）
const CONFIG_FILE: &str = "channels.json";

/// 默认回复字符上限（Telegram 单条消息上限 4096，留出余量）。
const DEFAULT_MAX_REPLY_CHARS: usize = 3500;
/// 默认长轮询超时秒数。
const DEFAULT_POLL_TIMEOUT_SECS: u64 = 25;

/// 默认单次 HTTP 请求超时秒数。
const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 30;

/// 首次启用扩展时落盘的默认配置文本：只在文件不存在时写入，已存在的文件不动。
const DEFAULT_CONFIG_TEXT: &str = r#"{
  "telegram": {
    "botToken": "$TELEGRAM_BOT_TOKEN",
    "allowedChatIds": [],
    "allowAllChats": false,
    "maxReplyChars": 3500,
    "pollTimeoutSecs": 25,
    "requestTimeoutSecs": 30,
    "proxy": ""
  }
}
"#;

/// channels.json 读写锁（读配置与并发写盘）。
static CONFIG_LOCK: RwLock<()> = RwLock::new(());

/// channels.json 的缓存层（锁序恒为「RwLock → 缓存 Mutex」）。
static CONFIG_CACHE: ConfigCache = ConfigCache::new();

/// 配置文件路径：`agent_dir()/extensions/channels.json`
pub fn config_path() -> PathBuf {
    agent_dir().join(CONFIG_SUBDIR).join(CONFIG_FILE)
}

/// 顶层配置。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChannelsConfig {
    /// Telegram 通道
    pub telegram: TelegramChannelConfig,
}

/// Telegram 通道配置。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TelegramChannelConfig {
    /// bot token 字面量；空则回退 [`Self::bot_token_env`] 再回退 `TELEGRAM_BOT_TOKEN`
    pub bot_token: Option<String>,
    /// 从哪个环境变量读 token（优先于默认的 `TELEGRAM_BOT_TOKEN`）
    pub bot_token_env: Option<String>,
    /// 允许应答的 chat id 列表；空且未放开 `allow_all_chats` 时谁都不答
    pub allowed_chat_ids: Vec<i64>,
    /// 放开白名单，任何 chat 都应答（默认关闭：暴露一个能读本机的 bot 风险很高）
    pub allow_all_chats: bool,
    /// 单条回复的字符上限（超出截断并加标记）
    pub max_reply_chars: usize,
    /// 长轮询的超时秒数（Telegram 侧挂起等待新消息的时长）
    pub poll_timeout_secs: u64,
    /// 单次 HTTP 请求的超时秒数
    pub request_timeout_secs: u64,
    /// 代理地址（如 `socks5://127.0.0.1:1084`）；设置后覆盖环境变量代理，空或未设置则沿用环境
    pub proxy: Option<String>,
}

impl Default for TelegramChannelConfig {
    fn default() -> Self {
        Self {
            bot_token: None,
            bot_token_env: None,
            allowed_chat_ids: Vec::new(),
            allow_all_chats: false,
            max_reply_chars: DEFAULT_MAX_REPLY_CHARS,
            poll_timeout_secs: DEFAULT_POLL_TIMEOUT_SECS,
            request_timeout_secs: DEFAULT_REQUEST_TIMEOUT_SECS,
            proxy: None,
        }
    }
}

impl TelegramChannelConfig {
    /// 该 chat 是否允许应答：`allow_all_chats` 或命中白名单。
    pub fn permits(&self, chat: i64) -> bool {
        self.allow_all_chats || self.allowed_chat_ids.contains(&chat)
    }
}

/// 读凭据：字面量优先，其次 `$ENV_VAR` 形式的环境变量名，最后回退 `fallback_env`。
///
/// 返回 `None` 表示三处都没有值（调用方按「未配置」处理）。
pub fn resolve_credential(
    inline: Option<&str>,
    env_name: Option<&str>,
    fallback_env: &str,
) -> Option<String> {
    if let Some(value) = inline.map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(name) = value.strip_prefix('$') {
            return std::env::var(name.trim())
                .ok()
                .filter(|v| !v.trim().is_empty());
        }
        return Some(value.to_string());
    }
    let name = env_name.map(str::trim).filter(|v| !v.is_empty());
    std::env::var(name.unwrap_or(fallback_env))
        .ok()
        .filter(|v| !v.trim().is_empty())
}

/// 首次启用扩展时写出默认配置；文件已存在则不动。
pub fn ensure_file() {
    let path = config_path();
    // 锁序固定为「RwLock → 缓存 Mutex」（见 `ConfigCache` 模块文档）。
    let _guard = CONFIG_LOCK.write().unwrap_or_else(|e| e.into_inner());
    if path.exists() {
        return;
    }
    if let Some(parent) = path.parent() {
        _ = std::fs::create_dir_all(parent);
    }
    _ = std::fs::write(&path, DEFAULT_CONFIG_TEXT);
}

/// 从磁盘加载配置；文件缺失或解析失败时返回缺省值。
pub fn load() -> ChannelsConfig {
    let path = config_path();
    // 锁序固定为「RwLock → 缓存 Mutex」（见 `ConfigCache` 模块文档）。
    let _guard = CONFIG_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let value = CONFIG_CACHE.read(&path, || read_uncached(&path));
    serde_json::from_value(value).unwrap_or_default()
}

/// 实际读盘；文件不存在或不是对象时返回空对象（交给 serde 取缺省）。
fn read_uncached(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_conservative() {
        let cfg = ChannelsConfig::default();
        assert!(!cfg.telegram.allow_all_chats, "默认不放开白名单");
        assert!(cfg.telegram.allowed_chat_ids.is_empty());
        assert_eq!(cfg.telegram.max_reply_chars, DEFAULT_MAX_REPLY_CHARS);
        assert!(!cfg.telegram.permits(1), "空名单默认谁都不答");
    }

    #[test]
    fn parses_camel_case_and_partial_config() {
        let cfg: ChannelsConfig = serde_json::from_str(
            r#"{
                "telegram": {
                    "allowedChatIds": [42, 43],
                    "maxReplyChars": 100,
                    "proxy": "socks5://127.0.0.1:1084"
                }
            }"#,
        )
        .unwrap();
        assert_eq!(cfg.telegram.allowed_chat_ids, vec![42, 43]);
        assert_eq!(cfg.telegram.max_reply_chars, 100);
        assert_eq!(
            cfg.telegram.proxy.as_deref(),
            Some("socks5://127.0.0.1:1084")
        );
        // 未出现的键取缺省
        assert_eq!(cfg.telegram.poll_timeout_secs, DEFAULT_POLL_TIMEOUT_SECS);
        assert!(!cfg.telegram.allow_all_chats);
    }

    #[test]
    fn writes_default_file_once() {
        let _g = crate::test_support::AgentDirGuard::temp();
        ensure_file();
        assert_eq!(
            std::fs::read_to_string(config_path()).unwrap(),
            DEFAULT_CONFIG_TEXT
        );

        // 已存在的文件不动，哪怕它是坏 JSON。
        std::fs::write(config_path(), "{}").unwrap();
        ensure_file();
        assert_eq!(std::fs::read_to_string(config_path()).unwrap(), "{}");

        // 模板本身必须是可解析的合法配置。
        let cfg: ChannelsConfig = serde_json::from_str(DEFAULT_CONFIG_TEXT).unwrap();
        assert!(cfg.telegram.allowed_chat_ids.is_empty());
    }

    #[test]
    fn credential_prefers_inline_then_env() {
        // 字面量
        assert_eq!(
            resolve_credential(Some("abc"), None, "CHANNELS_TEST_TOKEN"),
            Some("abc".to_string())
        );
        // 空白字面量视为未提供
        assert_eq!(
            resolve_credential(Some("   "), None, "CHANNELS_TEST_MISSING_TOKEN"),
            None
        );
    }

    #[test]
    fn credential_reads_dollar_env_indirection() {
        let _lock = crate::test_support::env_key_lock();
        // SAFETY: 测试内串行持有 env_key_lock，且用完即删。
        unsafe { std::env::set_var("CHANNELS_TEST_INDIRECT", "from-env") };
        assert_eq!(
            resolve_credential(Some("$CHANNELS_TEST_INDIRECT"), None, "CHANNELS_NOPE"),
            Some("from-env".to_string())
        );
        unsafe { std::env::remove_var("CHANNELS_TEST_INDIRECT") };
    }
}
