//! `trace` 扩展：可验证的会话审计链。
//!
//! **问题**：会话文件能改——文本编辑器、脚本、或者 agent 自己都能把一条工具调用从历史里
//! 抹掉，事后没有任何办法证明「这个会话确实只做了这些事」。`review` 展示本次改了哪些文件，
//! 但它读的就是会话文件本身，会话文件被动过它也跟着变。
//!
//! **本扩展**：把每一轮的结果写成一条**哈希链**（append-only），并且定期用设备密钥给链头
//! 签名。链上每条记录都承诺前一条的哈希，因此改动任何一条都会让链断掉；签名把「到这一步
//! 为止的链」钉在本机的一对密钥上，重排、插入、删除条目都会被发现。
//!
//! # 记什么
//!
//! 只记**指纹，不记原文**：原文已经逐字躺在会话文件里，这里要做的是「能证明会话文件没被改」
//! 而不是「再存一份」。
//!
//! | 条目 `kind` | 时机 | body |
//! |---|---|---|
//! | `session` | 会话建立 | `session_id` / `cwd` / `prux` 版本 |
//! | `turn_end` | 每轮收尾 | 本轮序号、assistant 正文的 sha256 与字数、工具调用名与入参的 sha256 |
//! | `settled` | 整轮结算 | 是否被中断 |
//! | `checkpoint` | 结算时 | 被签名的 `seq` 与链头、公钥、签名 |
//!
//! # 弱点（照抄上游，需知情）
//!
//! 链**尾部被截断不会报错**：砍掉最后一个签名之后的条目，剩下的链依然自洽，`/trace verify`
//! 只把「最后一条签名之后还有 N 条」作为警告列出，不算失败。要证明「曾经存在过」得把文件
//! 存到别处比对（链头的哈希），本扩展不替用户做这件事。
//!
//! 密钥在 `agent_dir()/extensions/trace/device.key`（32 字节，0600），丢了就再也签不出可验证
//! 的链——旧链依然可校验，只是新的 checkpoints 会换一对公钥（`/trace verify` 会列出全部签名者）。
//!
//! 日志在 `agent_dir()/extensions/trace/<会话 id>.jsonl`，一轮一行。
//!
//! **默认不启用**，声明 `Dev` / `Creator` 两个模式（`Minimal` 下不可用）：它会持续写盘。

use crate::{
    core::{
        extensions::{
            CommandHost, Extension, ExtensionCommand, ExtensionHook, ExtensionMode, ExtensionTool,
            ForkProjectInfo, SubcommandDef, UiNotifyLevel,
        },
        provider::AgentMessage,
        session_manager::Session,
        settings_manager::agent_dir,
    },
    extensions::{
        EXTENSION_FACTORIES, ExtensionFactory, PRIORITY_TRACE, command_arg, util::notify_plain,
    },
    modes::tui,
    utils::{paths::resolve_path, time::now_ms},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::{
    SecretKey,
    ecdsa::{
        Signature, SigningKey, VerifyingKey,
        signature::{Signer, Verifier},
    },
    elliptic_curve::Generate,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

/// 扩展名（注册名，也是 `/extension` 面板里的名字）。
const EXT: &str = "trace";

/// 斜杠命令名（`/trace`）。
const CMD: &str = "trace";

/// `/trace` 的子命令（顺序 = 输入框候选顺序）。
const SUBCOMMANDS: &[SubcommandDef] = &[
    SubcommandDef {
        name: "status",
        description: "Show the current chain: entries, checkpoints, file (default)",
    },
    SubcommandDef {
        name: "verify",
        description: "Verify the current chain (or /trace verify <file>)",
    },
    SubcommandDef {
        name: "path",
        description: "Print the trace file path",
    },
    SubcommandDef {
        name: "clear",
        description: "Delete every chain file, keeping the signing key",
    },
    SubcommandDef {
        name: "reset",
        description: "Delete the signing key (a new one is made on the next session)",
    },
];

/// 创世前驱哈希：43 个 `0`，与 base64 编码的 32 字节 SHA-256 同宽。
const GENESIS: &str = "0000000000000000000000000000000000000000000";

/// 签名消息的域前缀：把签名绑定到本扩展的格式与具体会话。
const SIGNATURE_DOMAIN: &str = "prux.trace.v1";

/// 会话头条目的 `kind`。
const SESSION_KIND: &str = "session";

/// 签名条目本身的 `kind`。
const CHECKPOINT_KIND: &str = "checkpoint";

/// 相对 `agent_dir()` 的目录：设备密钥与各会话的链。
const DIR_REL: &str = "extensions/trace";

/// 设备密钥文件名。
const KEY_FILE: &str = "device.key";

/// 自声明工厂：linkme 分布式切片。
#[linkme::distributed_slice(EXTENSION_FACTORIES)]
static TRACE_FACTORY: ExtensionFactory = ExtensionFactory {
    priority: PRIORITY_TRACE,
    make: || -> Arc<dyn Extension> { Arc::new(Trace) },
};

/// 链上的一条记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// 从 0 开始的序号，必须与它在文件里的行号一致。
    seq: u64,
    /// Unix 毫秒时间戳。
    ts: u64,
    /// 前一条记录的 `hash`；首条是全零 [`GENESIS`]。
    prev: String,
    /// 记录类别：`session` / `turn_end` / `settled` / `checkpoint`。
    kind: String,
    /// 记录正文，形状随 `kind` 变化。
    body: Value,
    /// 本条记录的哈希：`sha256(canonical_json({seq, ts, prev, kind, body}))`。
    hash: String,
}

impl Entry {
    /// 按本条记录的字段重算哈希；与 `hash` 不等即说明内容被改过。
    fn compute_hash(&self) -> String {
        hash_parts(self.seq, self.ts, &self.prev, &self.kind, &self.body)
    }
}

/// 计算一条记录的哈希：对规范化后的 `{seq, ts, prev, kind, body}` 取 SHA-256，base64 编码。
fn hash_parts(seq: u64, ts: u64, prev: &str, kind: &str, body: &Value) -> String {
    let material = json!({ "seq": seq, "ts": ts, "prev": prev, "kind": kind, "body": body });
    URL_SAFE_NO_PAD.encode(Sha256::digest(canonical_json(&material).as_bytes()))
}

/// 被签名的消息：域前缀 + 会话 id + 序号 + 链头。
///
/// 绑定会话 id 是有意的——把别的会话的 checkpoint 搬过来会因为消息不同而验签失败。
fn signing_message(session_id: &str, seq: u64, head: &str) -> Vec<u8> {
    format!("{SIGNATURE_DOMAIN}\n{session_id}\n{seq}\n{head}").into_bytes()
}

/// checkpoint 条目的正文。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointBody {
    /// 被签名条目的序号（即本 checkpoint 的前一条）。
    signed_seq: u64,
    /// 被签名的链头哈希。
    signed_head: String,
    /// 签名者的公钥（SEC1 未压缩点，base64）。
    public_key: String,
    /// ECDSA P-256 签名（raw R‖S，64 字节，base64）。
    signature: String,
}

/// 往链上追加条目，并跟踪链头。
#[derive(Debug, Clone)]
struct ChainWriter {
    /// 链所属的会话 id，参与签名消息。
    session_id: String,
    /// 下一条记录的序号。
    next_seq: u64,
    /// 当前链头哈希。
    head: String,
}

impl ChainWriter {
    /// 从创世状态开始一条新链。
    fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            next_seq: 0,
            head: GENESIS.to_string(),
        }
    }

    /// 接着已有链继续写；调用方应先用 [`verify`] 校验它。
    fn resume(session_id: impl Into<String>, entries: &[Entry]) -> Self {
        let mut writer = Self::new(session_id);
        if let Some(last) = entries.last() {
            writer.next_seq = last.seq + 1;
            writer.head = last.hash.clone();
        }
        writer
    }

    /// 追加一条记录（不落盘），返回它。
    fn append(&mut self, ts: u64, kind: impl Into<String>, body: Value) -> Entry {
        let kind = kind.into();
        let hash = hash_parts(self.next_seq, ts, &self.head, &kind, &body);
        let entry = Entry {
            seq: self.next_seq,
            ts,
            prev: self.head.clone(),
            kind,
            body,
            hash,
        };
        self.next_seq += 1;
        self.head = entry.hash.clone();
        entry
    }

    /// 给当前链头签名并追加一条 checkpoint；空链返回 `None`。
    fn checkpoint(&mut self, ts: u64, key: &SigningKey) -> Option<Entry> {
        let signed_seq = self.next_seq.checked_sub(1)?;
        let signature: Signature =
            key.sign(&signing_message(&self.session_id, signed_seq, &self.head));
        let body = CheckpointBody {
            signed_seq,
            signed_head: self.head.clone(),
            public_key: URL_SAFE_NO_PAD.encode(key.verifying_key().to_sec1_bytes()),
            signature: URL_SAFE_NO_PAD.encode(signature.to_bytes()),
        };
        Some(self.append(ts, CHECKPOINT_KIND, serde_json::to_value(body).ok()?))
    }
}

/// 校验时发现的一处问题。
#[derive(Debug, thiserror::Error, Clone, PartialEq)]
enum Problem {
    /// 序号与它在链里的位置不一致（重排、插入或删除过条目）。
    #[error("entry {seq}: expected seq {expected}")]
    Sequence {
        /// 该条记录自己写的序号。
        seq: u64,
        /// 按位置应有的序号。
        expected: u64,
    },
    /// `prev` 不等于上一条的哈希。
    #[error("entry {seq}: prev does not match previous hash")]
    BrokenLink {
        /// 出问题的记录序号。
        seq: u64,
    },
    /// 记录内容与它自己的哈希对不上。
    #[error("entry {seq}: hash mismatch (content was modified)")]
    HashMismatch {
        /// 出问题的记录序号。
        seq: u64,
    },
    /// checkpoint 正文解析不出来。
    #[error("entry {seq}: malformed checkpoint")]
    MalformedCheckpoint {
        /// 出问题的记录序号。
        seq: u64,
    },
    /// checkpoint 签的不是它前一条记录的链头。
    #[error("entry {seq}: checkpoint signs a head that is not the preceding entry")]
    CheckpointHead {
        /// 出问题的记录序号。
        seq: u64,
    },
    /// 验签失败：内容被改、或者从别的会话搬过来的。
    #[error("entry {seq}: invalid checkpoint signature")]
    BadSignature {
        /// 出问题的记录序号。
        seq: u64,
    },
    /// 首条记录不是 `session` 头。
    #[error("first entry is not a session header")]
    MissingHeader,
}

/// 一次整链校验的结果。
#[derive(Debug, Clone, Default)]
struct Report {
    /// 会话 id（取自 `session` 头）。
    session_id: Option<String>,
    /// 条目总数。
    entries: u64,
    /// 整条链最终的链头哈希。
    head: Option<String>,
    /// checkpoint 条数。
    checkpoints: u64,
    /// 被有效签名覆盖到的最高序号。
    signed_through: Option<u64>,
    /// 产生过有效签名的公钥（base64）。
    signers: Vec<String>,
    /// 发现的问题；空即通过。
    problems: Vec<Problem>,
}

impl Report {
    /// 有没有问题。
    fn is_valid(&self) -> bool {
        self.problems.is_empty()
    }

    /// 最后一次有效签名之后还有多少条（已上链但未被签名覆盖）。
    fn unsigned_tail(&self) -> u64 {
        match self.signed_through {
            // +1 是 checkpoint 条目本身。
            Some(signed) => self.entries.saturating_sub(signed + 2),
            None => self.entries,
        }
    }
}

/// 校验整条链。首条必须是带 `session_id` 的 `session` 头；该 id 会参与每次验签。
///
/// 不短路：所有问题都收集进 [`Report::problems`]，便于一次看清被改了几处。
fn verify(entries: &[Entry]) -> Report {
    let mut report = Report {
        entries: entries.len() as u64,
        ..Default::default()
    };
    let Some(first) = entries.first() else {
        report.problems.push(Problem::MissingHeader);
        return report;
    };
    let session_id = match (
        first.kind.as_str(),
        first.body.get("session_id").and_then(Value::as_str),
    ) {
        (SESSION_KIND, Some(id)) => id.to_string(),
        _ => {
            report.problems.push(Problem::MissingHeader);
            return report;
        }
    };
    report.session_id = Some(session_id.clone());

    let mut prev_hash = GENESIS.to_string();
    for (index, entry) in entries.iter().enumerate() {
        let expected = index as u64;
        if entry.seq != expected {
            report.problems.push(Problem::Sequence {
                seq: entry.seq,
                expected,
            });
        }
        if entry.prev != prev_hash {
            report.problems.push(Problem::BrokenLink { seq: entry.seq });
        }
        if entry.compute_hash() != entry.hash {
            report
                .problems
                .push(Problem::HashMismatch { seq: entry.seq });
        }
        if entry.kind == CHECKPOINT_KIND {
            report.checkpoints += 1;
            match check_checkpoint(&session_id, entry, &prev_hash) {
                Ok(public_key) => {
                    report.signed_through = Some(entry.seq.saturating_sub(1));
                    if !report.signers.contains(&public_key) {
                        report.signers.push(public_key);
                    }
                }
                Err(problem) => report.problems.push(problem),
            }
        }
        prev_hash = entry.hash.clone();
    }
    report.head = Some(prev_hash);
    report
}

/// 校验一条 checkpoint：正文形状、链头绑定与签名。
///
/// 通过时返回签名者公钥（base64）。
fn check_checkpoint(session_id: &str, entry: &Entry, prev_hash: &str) -> Result<String, Problem> {
    let seq = entry.seq;
    let body: CheckpointBody = serde_json::from_value(entry.body.clone())
        .map_err(|_| Problem::MalformedCheckpoint { seq })?;
    if body.signed_head != prev_hash || body.signed_seq + 1 != seq {
        return Err(Problem::CheckpointHead { seq });
    }
    let public_key = URL_SAFE_NO_PAD
        .decode(&body.public_key)
        .map_err(|_| Problem::MalformedCheckpoint { seq })?;
    let signature = URL_SAFE_NO_PAD
        .decode(&body.signature)
        .map_err(|_| Problem::MalformedCheckpoint { seq })?;
    let verifying = VerifyingKey::from_sec1_bytes(&public_key)
        .map_err(|_| Problem::MalformedCheckpoint { seq })?;
    let signature =
        Signature::from_slice(&signature).map_err(|_| Problem::MalformedCheckpoint { seq })?;
    verifying
        .verify(
            &signing_message(session_id, body.signed_seq, &body.signed_head),
            &signature,
        )
        .map_err(|_| Problem::BadSignature { seq })?;
    Ok(body.public_key)
}

/// 规范 JSON：对象键按 UTF-16 码元排序、无多余空白。
///
/// 这个顺序刻意对齐 JavaScript 默认的 `sort`，任何语言重算哈希都能得到同一串字节。
fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

/// [`canonical_json`] 的递归实现。
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// 扩展的进程内状态。
#[derive(Default)]
struct State {
    /// 当前会话 id；空表示还没有会话。
    session_id: String,
    /// 当前链；没有会话时为 `None`。
    chain: Option<ChainWriter>,
    /// 当前链对应的文件。
    file: Option<PathBuf>,
    /// 已经写进文件的行数（用于 `/trace status`）。
    written: u64,
    /// 已签名覆盖到的最高序号。
    signed_through: Option<u64>,
    /// `on_session_start` 给到的会话工作目录，写进 `session` 头。
    cwd: String,
    /// 设备签名密钥；`None` 表示还没加载或加载失败。
    key: Option<Arc<SigningKey>>,
}

/// 扩展状态的进程级单例。
static STATE: Mutex<State> = Mutex::new(State {
    session_id: String::new(),
    chain: None,
    file: None,
    written: 0,
    signed_through: None,
    cwd: String::new(),
    key: None,
});

/// 取状态锁；锁被毒化时取回内部值。
fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|error| error.into_inner())
}

/// trace 目录（`agent_dir()/extensions/trace`）。
fn trace_dir() -> PathBuf {
    agent_dir().join(DIR_REL)
}

/// 会话 id 用作文件名时的安全形式：文件名里非字母数字的字符一律换成 `_`。
fn safe_name(session_id: &str) -> String {
    session_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// 加载或生成本机的签名密钥（32 字节，0600）。
///
/// 首次使用时在 trace 目录里生成并落盘；读到的文件内容不合法时返回错误而不覆盖它。
fn device_key() -> Result<SigningKey, String> {
    let dir = trace_dir();
    let path = dir.join(KEY_FILE);
    if let Ok(text) = fs::read_to_string(&path) {
        let bytes = URL_SAFE_NO_PAD
            .decode(text.trim())
            .map_err(|_| format!("{} is not a base64 key", path.display()))?;
        return SigningKey::from_slice(&bytes)
            .map_err(|_| format!("{} is not a 32-byte P-256 key", path.display()));
    }
    fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let secret = SecretKey::generate();
    let key = SigningKey::from(secret);
    fs::write(&path, URL_SAFE_NO_PAD.encode(key.to_bytes()))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    restrict(&path);
    Ok(key)
}

/// 把文件权限收成 0600（Unix）；其它平台不做任何事。
fn restrict(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// 读一个链文件；空文件返回空链。
fn read_entries(path: &Path) -> Result<Vec<Entry>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line)
                .map_err(|error| format!("{}: broken line: {error}", path.display()))
        })
        .collect()
}

/// 一行一条地追加写盘。
fn append_line(path: &Path, entry: &Entry) -> Result<(), String> {
    let line = serde_json::to_string(entry).map_err(|error| error.to_string())?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    writeln!(file, "{line}").map_err(|error| format!("{}: {error}", path.display()))?;
    restrict(path);
    Ok(())
}

/// 打开（或续上）某个会话的链。
///
/// 已有文件先校验：链完好就接着写，**损坏时绝不覆盖**——旧文件原样留在原地，
/// 本次会话改写到 `<名字>-<时间戳>.jsonl`，并在返回值里说明原因。
fn open_chain(state: &mut State, session_id: &str, cwd: &str) -> Option<String> {
    let dir = trace_dir();
    if let Err(error) = fs::create_dir_all(&dir) {
        return Some(format!("{}: {error}", dir.display()));
    }
    let mut path = dir.join(format!("{}.jsonl", safe_name(session_id)));
    let mut warning = None;

    let entries = match read_entries(&path) {
        Ok(entries) => entries,
        Err(error) => {
            warning = Some(error);
            Vec::new()
        }
    };
    let mut chain = ChainWriter::new(session_id);
    let mut written = 0;
    if !entries.is_empty() {
        let report = verify(&entries);
        if report.is_valid() {
            chain = ChainWriter::resume(session_id, &entries);
            written = entries.len() as u64;
        } else {
            // 已有链坏了：换一个文件，别把旧证据盖掉。
            path = dir.join(format!("{}-{}.jsonl", safe_name(session_id), now_ms()));
            warning = Some(format!(
                "previous chain in {} is broken ({} problem(s)); writing a new one",
                safe_name(session_id),
                report.problems.len()
            ));
        }
    }

    if written == 0 {
        let header = chain.append(
            now_ms(),
            SESSION_KIND,
            json!({
                "session_id": session_id,
                "cwd": cwd,
                "prux": env!("CARGO_PKG_VERSION"),
            }),
        );
        if let Err(error) = append_line(&path, &header) {
            return Some(match warning {
                Some(warning) => format!("{warning}; {error}"),
                None => error,
            });
        }
        written = 1;
    }

    state.session_id = session_id.to_string();
    state.chain = Some(chain);
    state.file = Some(path);
    state.written = written;
    state.signed_through = None;
    warning
}

/// 给当前链追加一条记录并写盘；没有链时静默跳过。
fn record(state: &mut State, kind: &str, body: Value) {
    let (Some(chain), Some(path)) = (state.chain.as_mut(), state.file.as_ref()) else {
        return;
    };
    let entry = chain.append(now_ms(), kind, body);
    if append_line(path, &entry).is_ok() {
        state.written += 1;
    }
}

/// 给当前链签名并写盘一条 checkpoint；没有链或密钥时静默跳过。
fn checkpoint(state: &mut State) {
    let (Some(chain), Some(path)) = (state.chain.as_mut(), state.file.as_ref()) else {
        return;
    };
    let Some(key) = state.key.clone() else {
        return;
    };
    let Some(entry) = chain.checkpoint(now_ms(), &key) else {
        return;
    };
    if append_line(path, &entry).is_ok() {
        state.written += 1;
        state.signed_through = Some(entry.seq.saturating_sub(1));
    }
}

/// 从一条 assistant 消息里取出正文：拼接所有 `text` 块。
fn message_text(message: &Value) -> String {
    let mut out = String::new();
    let Some(blocks) = message.get("content").and_then(Value::as_array) else {
        return out;
    };
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("text")
            && let Some(text) = block.get("text").and_then(Value::as_str)
        {
            out.push_str(text);
        }
    }
    out
}

/// 工具结果的摘要：只留工具名与入参哈希，不留正文。
fn tool_summaries(results: &[Value]) -> Vec<Value> {
    results
        .iter()
        .map(|result| {
            let name = result
                .get("toolName")
                .or_else(|| result.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let args = result.get("args").or_else(|| result.get("arguments"));
            let args_hash = args.map(|args| {
                URL_SAFE_NO_PAD.encode(Sha256::digest(canonical_json(args).as_bytes()))
            });
            json!({ "name": name, "args_sha256": args_hash })
        })
        .collect()
}

/// `trace` 扩展。
pub struct Trace;

impl Extension for Trace {
    /// 返回扩展标识常量 `EXT`（`"trace"`）。
    fn name(&self) -> &str {
        EXT
    }

    /// 返回 `/extension` 面板展示的说明文案。
    fn description(&self) -> &str {
        "Hash-chained, signed session audit: every turn appends an entry committing to the previous \
         hash, and each settle signs the chain head with a local P-256 key. /trace shows the chain, \
         /trace verify checks for modified, reordered or removed entries."
    }

    /// 声明本扩展移植自 lumo-code 的 `lumo-trace` crate，供 `/extension` 面板展示来源链接。
    fn fork_project(&self) -> Option<ForkProjectInfo> {
        Some(ForkProjectInfo {
            plugin_name: "lumo-code".to_string(),
            plugin_version: "0.6.5".to_string(),
            url: "https://github.com/ProtonLumo/lumo-code".to_string(),
        })
    }

    /// 默认不启用：会持续往磁盘追加记录。
    fn default_enabled(&self) -> bool {
        false
    }

    /// 只在 `Dev` / `Creator` 扩展模式下可用。
    fn modes(&self) -> Vec<ExtensionMode> {
        vec![ExtensionMode::Dev, ExtensionMode::Creator]
    }

    /// 不提供模型工具：审计链是给人查的，模型自己改不了它才有意义。
    fn tools(&self) -> Vec<ExtensionTool> {
        Vec::new()
    }

    /// 声明 `/trace`（`status` / `verify` / `path`）。
    fn commands(&self) -> Vec<ExtensionCommand> {
        vec![ExtensionCommand {
            name: CMD.to_string(),
            description:
                "Show or verify the session audit chain: /trace [status] | verify [file] | path"
                    .to_string(),
            // handler 只读内存状态与文件，不锁 agent。
            busy_safe: true,
            subcommands: SUBCOMMANDS.to_vec(),
        }]
    }

    /// 接线 `/trace` 执行入口（命令的"存在性"由 [`Self::commands`] 声明）。
    fn on_registered(&self) {
        tui::handlers::register_host_command(EXT, CMD, command_trace);
    }

    /// 订阅会话标识与 agent 事件。
    fn hooks(&self) -> Vec<ExtensionHook> {
        vec![ExtensionHook::AgentEvent]
    }

    /// 启动/恢复会话时立刻建链：不靠 `on_session_id`，它在全新启动时不会派发。
    fn on_session_start(&self, cwd: &str, _messages: &[AgentMessage], session: Option<&Session>) {
        lock().cwd = cwd.to_string();
        let Some(session) = session else {
            return;
        };
        warn(ensure_chain(&session.session_id));
    }

    /// 会话切换时换链：同一会话续写，新会话另起一条。
    fn on_session_id(&self, session_id: &str) {
        warn(ensure_chain(session_id));
    }

    /// `turn_end` 记一轮指纹，`agent_settled` 记结算并签名。
    fn on_agent_event(&self, event: &Value) {
        match event.get("type").and_then(Value::as_str) {
            Some("turn_end") => {
                let message = event.get("message").cloned().unwrap_or(Value::Null);
                let text = message_text(&message);
                let results = event
                    .get("toolResults")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let body = json!({
                    "turn": now_ms(),
                    "text_sha256": URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes())),
                    "text_chars": text.chars().count(),
                    "tools": tool_summaries(&results),
                });
                record(&mut lock(), "turn_end", body);
            }
            Some("agent_settled") => {
                let aborted = event
                    .get("aborted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut state = lock();
                record(&mut state, "settled", json!({ "aborted": aborted }));
                checkpoint(&mut state);
            }
            _ => {}
        }
    }

    /// 禁用时清空内存状态，但不删任何已写下的证据；启用时提醒链何时才会建立。
    fn on_enabled_changed(&self, enabled: bool) {
        if !enabled {
            *lock() = State::default();
            return;
        }
        // 刚在面板里开启时拿不到会话 id（on_session_start 早已跑过），只能等下一个时机。
        if lock().chain.is_none() {
            notify_plain(
                "trace: enabled; the chain is created when the session next starts or switches"
                    .to_string(),
                UiNotifyLevel::Info,
            );
        }
    }
}

/// `/trace` 命令入口：`status` / `verify [file]` / `path`。
fn command_trace(host: &mut dyn CommandHost, raw: &str) -> bool {
    let arg = command_arg(raw);
    let (subcommand, rest) = match arg.split_once(char::is_whitespace) {
        Some((head, tail)) => (head.trim(), tail.trim()),
        None => (arg.trim(), ""),
    };
    match subcommand {
        "" | "status" => host.push_message(&status_text(&lock()), UiNotifyLevel::Info),
        "path" => {
            let state = lock();
            match state.file.as_ref() {
                Some(path) => host.push_message(&path.display().to_string(), UiNotifyLevel::Info),
                None => host.push_message("trace: no session yet", UiNotifyLevel::Warning),
            }
        }
        "verify" => {
            let (text, level) = verify_text(&host.cwd(), rest);
            host.push_message(&text, level);
        }
        "clear" => {
            let (text, level) = clear_all();
            host.push_message(&text, level);
        }
        "reset" => {
            let (text, level) = reset_key();
            host.push_message(&text, level);
        }
        other => host.push_message(
            &format!("trace: unknown subcommand `{other}`"),
            UiNotifyLevel::Warning,
        ),
    }
    false
}

/// `/trace status` 的一行摘要。
fn status_text(state: &State) -> String {
    let Some(file) = state.file.as_ref() else {
        return "trace: no session yet".to_string();
    };
    let entries = read_entries(file).unwrap_or_default();
    let report = verify(&entries);
    let chain = match report.is_valid() {
        true => "chain ok".to_string(),
        false => format!("chain broken ({} problem(s))", report.problems.len()),
    };
    format!(
        "trace: session {} · {} entries · {} checkpoint(s) · {chain}\nfile: {}",
        state.session_id,
        report.entries,
        report.checkpoints,
        file.display()
    )
}

/// `/trace verify` 的正文与呈现级别。
///
/// 不带参数校验当前会话的链；带参数时按 `cwd` 解析（`~`、绝对路径、相对路径）。
fn verify_text(cwd: &Path, raw: &str) -> (String, UiNotifyLevel) {
    let path = if raw.is_empty() {
        match lock().file.clone() {
            Some(path) => path,
            None => {
                return ("trace: no session yet".to_string(), UiNotifyLevel::Warning);
            }
        }
    } else {
        resolve_path(raw, &cwd.to_string_lossy())
    };

    let entries = match read_entries(&path) {
        Ok(entries) => entries,
        Err(error) => return (format!("trace: {error}"), UiNotifyLevel::Warning),
    };
    if entries.is_empty() {
        return (
            format!("trace: {} has no entries", path.display()),
            UiNotifyLevel::Warning,
        );
    }

    let report = verify(&entries);
    let mut text = format!(
        "trace: {} · {} entries · {} checkpoint(s) · {} signer(s)\n",
        path.display(),
        report.entries,
        report.checkpoints,
        report.signers.len()
    );
    if report.is_valid() {
        text.push_str("chain ok");
        let tail = report.unsigned_tail();
        if tail > 0 {
            text.push_str(&format!(
                "\n! {tail} entr{} after the last signature (truncating the tail cannot be detected)",
                if tail == 1 { "y" } else { "ies" }
            ));
        }
        if let Some(head) = &report.head {
            text.push_str(&format!("\nhead: {head}"));
        }
        (text, UiNotifyLevel::Info)
    } else {
        text.push_str(&format!("{} problem(s):", report.problems.len()));
        for problem in report.problems.iter().take(10) {
            text.push_str(&format!("\n- {problem}"));
        }
        if report.problems.len() > 10 {
            text.push_str(&format!("\n- … {} more", report.problems.len() - 10));
        }
        (text, UiNotifyLevel::Warning)
    }
}

/// `/trace clear`：删掉全部链文件并重置内存状态，**保留签名密钥**。
///
/// 不二次确认：命令本身就是显式意图（与 `/backup rm-all` 同口径）。
/// 不删 `device.key`：密钥一丢，旧链就再也不能用本机身份签出新的 checkpoint，而清链的目的只是腾空间。
fn clear_all() -> (String, UiNotifyLevel) {
    let dir = trace_dir();
    let (files, bytes) = match clear_chains(&dir) {
        Ok(counts) => counts,
        Err(error) => return (format!("trace: {error}"), UiNotifyLevel::Warning),
    };
    // 链已经没了，内存里也不能再留着它；密钥原样接回去。
    let mut state = lock();
    let key = state.key.take();
    *state = State::default();
    state.key = key;
    drop(state);

    if files == 0 {
        return ("trace: nothing to clear".to_string(), UiNotifyLevel::Info);
    }
    (
        format!(
            "trace: removed {files} chain file(s), {} (the signing key is kept)",
            crate::utils::display::format_bytes(bytes)
        ),
        UiNotifyLevel::Info,
    )
}

/// `/trace reset`：删掉本机签名密钥。
///
/// 链文件**不动**——它们是历史证据，删了密钥也仍然可以校验，只是新的 checkpoint 会换一把公钥
/// （`/trace verify` 会把历次签名者全列出来）。下一会话会用新密钥重新生成 `device.key`。
fn reset_key() -> (String, UiNotifyLevel) {
    let path = trace_dir().join(KEY_FILE);
    lock().key = None;
    match fs::remove_file(&path) {
        Ok(()) => (
            format!(
                "trace: removed the signing key ({}); the next session signs with a new one",
                path.display()
            ),
            UiNotifyLevel::Info,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
            "trace: no signing key to reset".to_string(),
            UiNotifyLevel::Info,
        ),
        Err(error) => (
            format!("trace: {}: {error}", path.display()),
            UiNotifyLevel::Warning,
        ),
    }
}

/// 删掉目录下除 [`KEY_FILE`] 以外的全部文件，返回删掉的个数与总字节数。
///
/// 目录不存在时返回 `(0, 0)`；任一文件删不掉就中止并报错（免得报告一个不完整的数目）。
fn clear_chains(dir: &Path) -> Result<(u64, u64), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(error) => return Err(format!("{}: {error}", dir.display())),
    };
    let mut files = 0;
    let mut bytes = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().and_then(|name| name.to_str()) == Some(KEY_FILE) {
            continue;
        }
        let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        fs::remove_file(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        files += 1;
        bytes += size;
    }
    Ok((files, bytes))
}

/// 确保某个会话的链已经打开；已打开时什么都不做。
///
/// 返回需要**出锁后**再发的告警：持锁时调 UI 会走注册表，锁序是 registry → state。
fn ensure_chain(session_id: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut state = lock();
    if state.session_id == session_id && state.chain.is_some() {
        return warnings;
    }
    if state.key.is_none() {
        match device_key() {
            Ok(key) => state.key = Some(Arc::new(key)),
            Err(error) => warnings.push(format!("cannot create the signing key: {error}")),
        }
    }
    let cwd = state.cwd.clone();
    if let Some(warning) = open_chain(&mut state, session_id, &cwd) {
        warnings.push(warning);
    }
    warnings
}

/// 把 [`ensure_chain`] 攒下的告警发到聊天区。
fn warn(warnings: Vec<String>) {
    for warning in warnings {
        notify_plain(format!("trace: {warning}"), UiNotifyLevel::Warning);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    /// 跨测试串行锁：`STATE` 与 trace 目录都是进程级单例，并行跑时一个测试的
    /// `clear` / `reset` 会把另一个测试刚建好的状态抽掉。
    static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    /// 取得跨测试串行锁；锁被毒化时取回内部值。
    fn test_guard() -> MutexGuard<'static, ()> {
        TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// 生成一把测试用密钥。
    fn key() -> SigningKey {
        SigningKey::from(SecretKey::generate())
    }

    /// 一条含签名的小链。
    fn sample(key: &SigningKey) -> Vec<Entry> {
        let mut writer = ChainWriter::new("s-1");
        let mut entries = vec![writer.append(1, SESSION_KIND, json!({"session_id": "s-1"}))];
        entries.push(writer.append(2, "turn_end", json!({"text_chars": 2})));
        entries.push(writer.checkpoint(3, key).unwrap());
        entries.push(writer.append(4, "turn_end", json!({"text_chars": 5})));
        entries
    }

    #[test]
    fn valid_chain() {
        let key = key();
        let report = verify(&sample(&key));
        assert!(report.is_valid(), "{:?}", report.problems);
        assert_eq!(report.checkpoints, 1);
        assert_eq!(report.signed_through, Some(1));
        assert_eq!(report.unsigned_tail(), 1);
        assert_eq!(
            report.signers,
            vec![URL_SAFE_NO_PAD.encode(key.verifying_key().to_sec1_bytes())]
        );
    }

    #[test]
    fn tampered_body_is_detected() {
        let mut entries = sample(&key());
        entries[1].body = json!({"text_chars": 999});
        let report = verify(&entries);
        assert_eq!(report.problems, vec![Problem::HashMismatch { seq: 1 }]);
    }

    #[test]
    fn rehashed_tamper_breaks_the_link_and_the_signature() {
        let mut entries = sample(&key());
        entries[1].body = json!({"text_chars": 999});
        entries[1].hash = entries[1].compute_hash();
        let report = verify(&entries);
        assert!(report.problems.contains(&Problem::BrokenLink { seq: 2 }));
        assert!(
            report
                .problems
                .contains(&Problem::CheckpointHead { seq: 2 })
        );
    }

    #[test]
    fn deleted_entry_is_detected() {
        let mut entries = sample(&key());
        entries.remove(1);
        assert!(!verify(&entries).is_valid());
    }

    #[test]
    fn signature_is_bound_to_the_session() {
        let key = key();
        let mut writer = ChainWriter::new("other");
        let mut entries = vec![writer.append(1, SESSION_KIND, json!({"session_id": "s-1"}))];
        entries.push(writer.checkpoint(2, &key).unwrap());
        assert_eq!(
            verify(&entries).problems,
            vec![Problem::BadSignature { seq: 1 }]
        );
    }

    #[test]
    fn resume_continues_the_chain() {
        let key = key();
        let entries = sample(&key);
        let mut writer = ChainWriter::resume("s-1", &entries);
        let mut extended = entries.clone();
        extended.push(writer.append(5, "turn_end", json!({"text_chars": 7})));
        extended.push(writer.checkpoint(6, &key).unwrap());
        let report = verify(&extended);
        assert!(report.is_valid(), "{:?}", report.problems);
        assert_eq!(report.unsigned_tail(), 0);
    }

    #[test]
    fn canonical_json_sorts_nested_keys() {
        let value = json!({"b": 1, "a": {"z": [1, {"y": null, "x": "s"}], "c": true}});
        assert_eq!(
            canonical_json(&value),
            r#"{"a":{"c":true,"z":[1,{"x":"s","y":null}]},"b":1}"#
        );
    }

    #[test]
    fn tool_summaries_keep_only_names_and_argument_hashes() {
        let results = vec![
            json!({"toolName": "read", "args": {"path": "a.rs"}, "content": "secret"}),
            json!({"name": "bash", "arguments": {"command": "ls"}}),
        ];
        let summaries = tool_summaries(&results);
        assert_eq!(summaries[0]["name"], "read");
        assert_eq!(summaries[1]["name"], "bash");
        let text = serde_json::to_string(&summaries).unwrap();
        assert!(!text.contains("secret") && !text.contains("ls"), "{text}");
    }

    #[test]
    fn switching_sessions_opens_a_fresh_chain() {
        let _serial = test_guard();
        let _guard = crate::test_support::AgentDirGuard::temp();
        *lock() = State::default();
        lock().key = Some(Arc::new(key()));

        let mut state = lock();
        assert!(open_chain(&mut state, "session-a", "/tmp").is_none());
        assert_eq!(state.written, 1, "session header");
        record(&mut state, "settled", json!({"aborted": false}));
        checkpoint(&mut state);
        let first_file = state.file.clone().unwrap();
        assert_eq!(state.written, 3);
        assert_eq!(
            verify(&read_entries(&first_file).unwrap()).unsigned_tail(),
            0
        );
        drop(state);

        // 同一会话再次打开是续写，不是重建。
        let mut state = lock();
        open_chain(&mut state, "session-a", "/tmp");
        assert_eq!(state.written, 3, "resumed, not rewritten");
        drop(state);

        // 新会话另起一份文件。
        let mut state = lock();
        open_chain(&mut state, "session-b", "/tmp");
        let second_file = state.file.clone().unwrap();
        assert_ne!(first_file, second_file);
        assert_eq!(
            verify(&read_entries(&second_file).unwrap()).entries,
            1,
            "header only"
        );
    }

    #[test]
    fn clear_removes_the_chains_but_keeps_the_signing_key() {
        let _serial = test_guard();
        let _guard = crate::test_support::AgentDirGuard::temp();
        *lock() = State::default();
        // 先用真实密钥文件建立一条链，确认目录里确实有两类文件。
        let key = device_key().unwrap();
        let public = URL_SAFE_NO_PAD.encode(key.verifying_key().to_sec1_bytes());
        lock().key = Some(Arc::new(key));
        let mut state = lock();
        open_chain(&mut state, "session-a", "/tmp");
        record(&mut state, "settled", json!({ "aborted": false }));
        drop(state);

        let dir = trace_dir();
        assert!(dir.join(KEY_FILE).exists(), "the key was written");

        let (text, level) = clear_all();
        assert_eq!(level, UiNotifyLevel::Info);
        assert!(text.contains("removed 1 chain file(s)"), "{text}");
        assert!(dir.join(KEY_FILE).exists(), "the key survives");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "only the key left");

        let state = lock();
        assert!(state.session_id.is_empty() && state.chain.is_none());
        assert!(state.key.is_some(), "the key stays loaded");
        drop(state);

        // 再清一次不报错，密钥仍在。
        assert_eq!(clear_all().0, "trace: nothing to clear");
        assert!(dir.join(KEY_FILE).exists());

        // 新会话重新建链时用的是同一把密钥。
        let mut state = lock();
        let warning = open_chain(&mut state, "session-b", "/tmp");
        assert!(warning.is_none(), "{warning:?}");
        record(&mut state, "settled", json!({ "aborted": false }));
        checkpoint(&mut state);
        let file = state.file.clone().unwrap();
        drop(state);
        let report = verify(&read_entries(&file).unwrap());
        assert!(report.is_valid(), "{:?}", report.problems);
        assert_eq!(report.signers, vec![public], "same key as before");
    }

    #[test]
    fn reset_deletes_the_key_but_keeps_the_chains() {
        let _serial = test_guard();
        let _guard = crate::test_support::AgentDirGuard::temp();
        *lock() = State::default();
        let key = device_key().unwrap();
        let old_public = URL_SAFE_NO_PAD.encode(key.verifying_key().to_sec1_bytes());
        lock().key = Some(Arc::new(key));
        let mut state = lock();
        open_chain(&mut state, "session-a", "/tmp");
        record(&mut state, "settled", json!({ "aborted": false }));
        checkpoint(&mut state);
        let file = state.file.clone().unwrap();
        drop(state);

        let (text, level) = reset_key();
        assert_eq!(level, UiNotifyLevel::Info);
        assert!(text.contains("removed the signing key"), "{text}");
        assert!(!trace_dir().join(KEY_FILE).exists(), "the key is gone");
        assert!(lock().key.is_none(), "the in-memory key is gone too");

        // 链文件留着，而且仍然能校验。
        let report = verify(&read_entries(&file).unwrap());
        assert!(report.is_valid(), "{:?}", report.problems);
        assert_eq!(report.signers, vec![old_public.clone()]);

        // 再 reset 一次不报错。
        assert_eq!(reset_key().0, "trace: no signing key to reset");

        // 下次用到密钥时重新生成，公钥已经换了。
        let fresh = device_key().unwrap();
        let fresh_public = URL_SAFE_NO_PAD.encode(fresh.verifying_key().to_sec1_bytes());
        assert_ne!(fresh_public, old_public);
        assert!(trace_dir().join(KEY_FILE).exists());
    }
}
