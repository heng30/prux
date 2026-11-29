//! Program Resume Protocol（OSC 7577）：告诉终端重启后用什么命令接回这个会话。
//!
//! 协议规范见 <https://www.superlogical.com/rex/docs/build/program-resume>。终端只在环境变量
//! `OSC7577_TOKEN` 有值时才参与：prux 启动时取走该值并从进程环境删除，子进程不再继承；
//! 上报内容带 `sha256(body:token)` 的 MAC，终端据此确认命令来自同一个程序实例。
//!
//! **上报内容含启动参数**（`--tools`、`--no-extensions`、`--skill` 等），因此只在会话有文件时上报；
//! 用户在另一个目录里敲的限制参数带相对路径时会指向别处，此时整条命令不上报。

use crate::{APP_NAME, utils::time::now_secs};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::path::Path;

/// 终端用来传入恢复令牌的环境变量名。
const TOKEN_ENV: &str = "OSC7577_TOKEN";

/// 单条序列的字节上限（含 `ESC ] 7577 ;` 与终结符）。
const MAX_SEQUENCE_BYTES: usize = 2048;

/// `argv` 的元素个数上限（超出说明这不是一条值得恢复的命令）。
const MAX_ARGV_ELEMENTS: usize = 64;

/// 一条待上报的恢复命令：接回会话的完整 argv 与它的工作目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeCommand {
    /// `[APP_NAME, --agent-dir …, --session <绝对路径>, 启动限制参数…]`。
    pub argv: Vec<String>,
    /// 命令的运行时目录（会话 cwd）；必须是绝对路径。
    pub cwd: String,
}

/// 从进程环境取走 `OSC7577_TOKEN`（取走即删除，子进程不再继承）。
pub fn take_token() -> Option<String> {
    let token = std::env::var(TOKEN_ENV).ok()?;
    // SAFETY: 启动早期单线程，尚无其它线程读环境变量。
    unsafe { std::env::remove_var(TOKEN_ENV) };
    (!token.is_empty()).then_some(token)
}

/// 上报的发射方身份：进程 id、上报时刻（unix 秒）与终端给的 token。
struct Sender {
    /// 进程 id，终端据此区分同一会话的不同实例。
    pid: u32,
    /// 上报时刻（unix 秒）。
    time: u64,
    /// 终端在 `OSC7577_TOKEN` 里给的令牌，用于计算 MAC。
    token: String,
}

impl Sender {
    /// 当前进程的发射方身份；`time` 在每次上报时刷新。
    fn new(token: String) -> Self {
        Sender {
            pid: std::process::id(),
            time: now_secs(),
            token,
        }
    }
}

/// base64（标准字母表，带 padding）。
fn encode_text(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

/// 按协议拼一条上报序列：`ESC]7577;pid=..:time=..:<pairs>:mac=<hex>ESC\`。
fn format_report(pairs: &[String], sender: &mut Sender) -> String {
    sender.time = now_secs();
    let body = format!(
        "pid={}:time={}:{}",
        sender.pid,
        sender.time,
        pairs.join(":")
    );
    let mac = Sha256::digest(format!("{body}:{}", sender.token).as_bytes());
    let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
    format!("\x1b]7577;{body}:mac={hex}\x1b\\")
}

/// 协议只能承载「无控制字符」的文本。
fn is_reportable_text(text: &str) -> bool {
    !text.chars().any(|c| c.is_control())
}

/// 这条命令是否值得上报：程序名是裸命令名或绝对路径，cwd 是绝对路径，元素都无控制字符。
fn is_reportable_command(cmd: &ResumeCommand) -> bool {
    let Some(program) = cmd.argv.first() else {
        return false;
    };
    if cmd.argv.len() > MAX_ARGV_ELEMENTS {
        return false;
    }
    // 裸命令名（交给 PATH）或绝对路径；`./foo` 这类相对路径在恢复时指向别处
    let bare_name =
        !program.is_empty() && !program.starts_with('-') && !program.contains(['/', '\\']);
    if !bare_name && !Path::new(program).is_absolute() {
        return false;
    }
    if !Path::new(&cmd.cwd).is_absolute() || !is_reportable_text(&cmd.cwd) {
        return false;
    }
    cmd.argv.iter().all(|arg| is_reportable_text(arg))
}

/// 上报一条恢复命令的序列；命令不可上报或序列超长时为 `None`（终端这时应清掉旧命令）。
fn format_resume(cmd: &ResumeCommand, sender: &mut Sender) -> Option<String> {
    if !is_reportable_command(cmd) {
        return None;
    }
    let argv = cmd
        .argv
        .iter()
        .map(|arg| encode_text(arg))
        .collect::<Vec<_>>()
        .join(",");
    let pairs = vec![
        format!("argv={argv}"),
        format!("cwd={}", encode_text(&cmd.cwd)),
    ];
    let sequence = format_report(&pairs, sender);
    (sequence.len() <= MAX_SEQUENCE_BYTES).then_some(sequence)
}

/// 清除终端持有的恢复命令（用户主动退出时上报）。
fn format_clear(sender: &mut Sender) -> String {
    format_report(&["clear=1".to_string()], sender)
}

/// 把命令按 shell 规则拼成可复制的单行文本。
pub fn format_shell_command(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            let safe = !arg.is_empty()
                && arg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./=:@+,".contains(c));
            if safe {
                arg.clone()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 组出接回某个会话的命令行。
///
/// `restrictions` 是启动时键入的限制/资源参数，原样带上（会话不能丢掉自己的限制）；
/// 它们含相对路径时只有在与 `cwd` 相同的目录里才成立，由调用方用 [`Self::report`] 的
/// cwd 判断处理。
pub fn resume_args(
    session_file: &str,
    extra_agent_dir: Option<&str>,
    restrictions: &[String],
) -> Vec<String> {
    let mut argv = vec![APP_NAME.to_string()];
    if let Some(dir) = extra_agent_dir {
        argv.push("--agent-dir".to_string());
        argv.push(dir.to_string());
    }
    argv.push("--session".to_string());
    argv.push(session_file.to_string());
    argv.extend_from_slice(restrictions);
    argv
}

/// OSC 7577 的上报器：终端没给 token 时全部操作都是空转。
pub struct ProgramResumeReporter {
    /// 终端给的令牌；None = 终端不支持该协议。
    sender: Option<Sender>,
    /// 终端当前持有的命令（argv 与 cwd 的稳定键集）；None = 没有。
    reported: Option<String>,
    /// 待写入终端的序列。
    pending: Option<String>,
}

impl ProgramResumeReporter {
    /// 建立一个不上报的上报器（非 TUI 模式与测试用）。
    pub fn disabled() -> Self {
        ProgramResumeReporter {
            sender: None,
            reported: None,
            pending: None,
        }
    }

    /// 按 `OSC7577_TOKEN` 建立上报器；取走 token 后子进程不再继承它。
    pub fn from_env() -> Self {
        Self::new(take_token())
    }

    /// 按已取走的 token 建立上报器（token 在 `bootstrap` 里取走，以早于任何子进程）。
    pub fn new(token: Option<String>) -> Self {
        ProgramResumeReporter {
            sender: token.map(Sender::new),
            reported: None,
            pending: None,
        }
    }

    /// 终端是否参与该协议。
    pub fn supported(&self) -> bool {
        self.sender.is_some()
    }

    /// 上报当前命令（与上一次相同则什么都不做）；`None` 表示清掉终端持有的命令。
    ///
    /// `cwd` 与进程当前目录不同时，带限制参数的会话不能恢复（相对路径会指向别处），因此按 `None` 处理。
    pub fn report(&mut self, command: Option<ResumeCommand>) {
        let Some(sender) = self.sender.as_mut() else {
            return;
        };

        let key = command
            .as_ref()
            .map(|cmd| format!("{}\u{0}{}", cmd.argv.join("\u{0}"), cmd.cwd));
        if key == self.reported {
            return;
        }

        let sequence = match command {
            Some(cmd) => format_resume(&cmd, sender).unwrap_or_else(|| format_clear(sender)),
            None => format_clear(sender),
        };
        self.reported = key;
        self.pending = Some(sequence);
    }

    /// 用户主动退出：清掉终端持有的命令（信号退出不清，那正是终端要用它的时候）。
    pub fn clear(&mut self) {
        let Some(sender) = self.sender.as_mut() else {
            return;
        };
        if self.reported.is_none() {
            return;
        }
        self.reported = None;
        self.pending = Some(format_clear(sender));
    }

    /// 取走待写入终端的序列。
    pub fn take_pending(&mut self) -> Option<String> {
        self.pending.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 从上报序列里取出 `mac=` 之前的 body（测试断言用）。
    fn body_of(sequence: &str) -> &str {
        let rest = sequence
            .strip_prefix("\x1b]7577;")
            .and_then(|s| s.strip_suffix("\x1b\\"))
            .expect("sequence shape");
        rest.rsplit_once(":mac=").expect("mac field").0
    }

    /// 校验序列里的 MAC 与给定 token 一致。
    fn mac_matches(sequence: &str, token: &str) -> bool {
        let rest = sequence
            .strip_prefix("\x1b]7577;")
            .and_then(|s| s.strip_suffix("\x1b\\"))
            .unwrap();
        let (body, mac) = rest.rsplit_once(":mac=").unwrap();
        let expected: String = Sha256::digest(format!("{body}:{token}").as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        mac == expected
    }

    /// 解码序列里的 base64 字段。
    fn decode(encoded: &str) -> String {
        String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap(),
        )
        .unwrap()
    }

    fn sample() -> ResumeCommand {
        ResumeCommand {
            argv: vec![
                "prux".to_string(),
                "--agent-dir".to_string(),
                "/tmp/agent".to_string(),
                "--session".to_string(),
                "/tmp/s.jsonl".to_string(),
            ],
            cwd: "/tmp".to_string(),
        }
    }

    #[test]
    fn resume_sequence_carries_argv_cwd_and_mac() {
        let mut sender = Sender::new("tok".to_string());
        let sequence = format_resume(&sample(), &mut sender).unwrap();
        assert!(sequence.starts_with("\x1b]7577;pid="));
        assert!(mac_matches(&sequence, "tok"), "{sequence}");

        let body = body_of(&sequence);
        let argv_field = body
            .split(':')
            .find_map(|p| p.strip_prefix("argv="))
            .unwrap();
        let decoded: Vec<String> = argv_field.split(',').map(decode).collect();
        assert_eq!(decoded, sample().argv);
        assert_eq!(
            body.split(':')
                .find_map(|p| p.strip_prefix("cwd="))
                .map(decode)
                .as_deref(),
            Some("/tmp")
        );
    }

    #[test]
    fn unreportable_commands_yield_no_sequence() {
        let mut sender = Sender::new("tok".to_string());
        let mut relative_program = sample();
        relative_program.argv[0] = "./prux".to_string();
        assert!(format_resume(&relative_program, &mut sender).is_none());

        let mut relative_cwd = sample();
        relative_cwd.cwd = "tmp".to_string();
        assert!(format_resume(&relative_cwd, &mut sender).is_none());

        let mut control_char = sample();
        control_char.argv.push("a\u{7}b".to_string());
        assert!(format_resume(&control_char, &mut sender).is_none());

        let mut empty = sample();
        empty.argv.clear();
        assert!(format_resume(&empty, &mut sender).is_none());
    }

    #[test]
    fn overlong_command_is_dropped() {
        let mut sender = Sender::new("tok".to_string());
        let mut long = sample();
        long.argv.push("x".repeat(MAX_SEQUENCE_BYTES));
        assert!(format_resume(&long, &mut sender).is_none());
    }

    #[test]
    fn reporter_dedups_and_clears() {
        let mut reporter = ProgramResumeReporter {
            sender: Some(Sender::new("tok".to_string())),
            reported: None,
            pending: None,
        };

        reporter.report(Some(sample()));
        let first = reporter.take_pending().unwrap();
        assert!(first.contains("argv="));

        reporter.report(Some(sample()));
        assert!(reporter.take_pending().is_none(), "同一命令不重复上报");

        reporter.clear();
        let cleared = reporter.take_pending().unwrap();
        assert!(cleared.contains("clear=1"), "{cleared}");
        assert!(mac_matches(&cleared, "tok"));

        reporter.clear();
        assert!(reporter.take_pending().is_none(), "没有命令时不必再清");
    }

    #[test]
    fn unsupported_terminal_never_writes() {
        let mut reporter = ProgramResumeReporter {
            sender: None,
            reported: None,
            pending: None,
        };
        reporter.report(Some(sample()));
        reporter.clear();
        assert!(reporter.take_pending().is_none());
        assert!(!reporter.supported());
    }

    #[test]
    fn restriction_flags_are_carried_verbatim() {
        let argv = resume_args(
            "/tmp/s.jsonl",
            Some("/tmp/agent"),
            &[
                "--tools".to_string(),
                "read".to_string(),
                "--no-extensions".to_string(),
            ],
        );
        assert_eq!(
            argv,
            vec![
                "prux",
                "--agent-dir",
                "/tmp/agent",
                "--session",
                "/tmp/s.jsonl",
                "--tools",
                "read",
                "--no-extensions"
            ]
        );
        assert_eq!(resume_args("/tmp/s.jsonl", None, &[])[0], "prux");
    }

    #[test]
    fn shell_command_quotes_only_when_needed() {
        let argv: Vec<String> = ["prux", "--session", "/tmp/a b.jsonl", "it's"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            format_shell_command(&argv),
            "prux --session '/tmp/a b.jsonl' 'it'\\''s'"
        );
    }
}
