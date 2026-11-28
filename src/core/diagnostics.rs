//! 会话装配/替换后发现的问题的统一出口。
//!
//! 生产者只登记、不打印：交互模式把未上报项送进聊天区，其余模式写 stderr。
//! 同一 `key` 只登记一次——`/resume`、`/fork` 反复载入同一会话不会重复刷屏。

use std::{
    collections::HashSet,
    sync::{Mutex, OnceLock},
};

/// 全局登记表的惰性初始化槽位。
static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();

/// 登记表：已登记过的 key + 尚未上报的消息（按登记顺序）。
struct Registry {
    /// 已经登记过的 key，含已上报的（用于去重）。
    seen: HashSet<String>,
    /// 尚未上报给用户的整句消息。
    unreported: Vec<String>,
}

/// 取全局登记表；首次调用时建表。
fn registry() -> &'static Mutex<Registry> {
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            seen: HashSet::new(),
            unreported: Vec::new(),
        })
    })
}

/// 登记一条诊断：`key` 相同的问题只记一次，`message` 是给用户看的整句（不含 `Warning:` 前缀）。
pub fn report(key: impl Into<String>, message: impl Into<String>) {
    // 锁中毒说明别的线程在持锁时 panic 过；诊断是附加信息，放弃登记比中断主流程好
    let Ok(mut reg) = registry().lock() else {
        return;
    };
    if reg.seen.insert(key.into()) {
        reg.unreported.push(message.into());
    }
}

/// 取出全部未上报的诊断（取走即清空，同一问题不会再报第二次）。
pub fn take_unreported() -> Vec<String> {
    let Ok(mut reg) = registry().lock() else {
        return Vec::new();
    };
    std::mem::take(&mut reg.unreported)
}

/// 把未上报的诊断写到 stderr，供无聊天区的模式（RPC / 脚本调用）使用。
pub fn flush_to_stderr() {
    for msg in take_unreported() {
        eprintln!("Warning: {msg}");
    }
}

/// 清空登记表（含去重 key），只给测试用例用。
#[cfg(test)]
pub fn reset() {
    if let Ok(mut reg) = registry().lock() {
        reg.seen.clear();
        reg.unreported.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_key_is_reported_once_and_take_drains() {
        reset();
        report("models-json-parse", "could not parse models.json");
        report("models-json-parse", "could not parse models.json");
        report("model-fallback|openai/x", "model openai/x unavailable");

        let first = take_unreported();
        assert_eq!(
            first,
            vec![
                "could not parse models.json".to_string(),
                "model openai/x unavailable".to_string()
            ]
        );
        // 取走即清空，但 key 仍记得：同一问题不会第二次上报
        report("models-json-parse", "could not parse models.json");
        assert!(take_unreported().is_empty());
        reset();
    }
}
