//! 回归：宿主线程没有 tokio 运行时（桌面 GUI 的视图线程）时，`/channels start` 也必须真的起轮询。
//!
//! 单独一个测试二进制：`PRUX_AGENT_DIR` 与扩展注册表都是进程级状态，放进 lib 测试会污染其它用例。

use prux::core::extensions::{
    CommandHost, ExtensionMode, UiNotifyLevel, command_handler, register_extension,
    set_extension_enabled, set_extension_mode,
};
use prux::extensions::channels::{self, Channels};
use std::{any::Any, path::PathBuf, sync::mpsc, time::Duration};

/// 只记录聊天区消息的宿主替身。
#[derive(Default)]
struct Host {
    /// 收到的消息正文，按到达顺序。
    messages: Vec<String>,
}

impl CommandHost for Host {
    /// 记录一条消息。
    fn push_message(&mut self, text: &str, _level: UiNotifyLevel) {
        self.messages.push(text.to_string());
    }

    /// 与 [`Self::push_message`] 同义。
    fn push_markdown(&mut self, text: &str, _level: UiNotifyLevel) {
        self.messages.push(text.to_string());
    }

    /// 宿主没有停靠面板。
    fn show_dock(&mut self) {}

    /// 宿主没有停靠面板。
    fn dock_visible(&self) -> bool {
        false
    }

    /// 宿主没有扩展设置面板。
    fn open_extension_settings(&mut self, _ext: &str) {}

    /// 记录被当作提示发出的文本。
    fn send_prompt(&mut self, text: &str) {
        self.messages.push(text.to_string());
    }

    /// 宿主未选定模型。
    fn current_model(&self) -> Option<(String, String)> {
        None
    }

    /// 宿主不支持切换模型。
    fn switch_model(&mut self, _provider: &str, _model_id: &str) {}

    /// 宿主不支持换目录。
    fn set_cwd(&mut self, _path: &str) {}

    /// 当前目录（未使用）。
    fn cwd(&self) -> PathBuf {
        PathBuf::new()
    }

    /// 宿主永远空闲。
    fn is_busy(&self) -> bool {
        false
    }

    /// 记录状态栏文案。
    fn set_status(&mut self, text: &str) {
        self.messages.push(text.to_string());
    }

    /// 没有上一条用户消息。
    fn last_user_message(&self) -> Option<String> {
        None
    }

    /// `/debug info` 的空实现。
    fn debug_info(&mut self) {}

    /// `/debug system-prompt` 的空实现。
    fn debug_system_prompt(&mut self) {}

    /// `/debug tools` 的空实现。
    fn debug_tools(&mut self) {}

    /// `/debug context` 的空实现。
    fn debug_context_breakdown(&mut self) {}

    /// 内存会话没有文件路径。
    fn session_path(&self) -> Option<String> {
        None
    }

    /// 没有对话摘录。
    fn transcript_excerpt(&self, _max_messages: usize, _max_chars: usize) -> String {
        String::new()
    }

    /// 替身不支持下转型。
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[test]
fn start_polls_without_a_current_runtime() {
    let dir = tempfile::tempdir().expect("temp agent dir");
    // 进程级隔离：轮询任务在 runtime 线程上读配置，线程本地 override 传不过去
    unsafe { std::env::set_var("PRUX_AGENT_DIR", dir.path()) };
    let extensions = dir.path().join("extensions");
    std::fs::create_dir_all(&extensions).expect("extensions dir");
    // proxy 指向本机不可用端口：轮询与问候一发起就被拒，测试不碰真实网络
    std::fs::write(
        extensions.join("channels.json"),
        r#"{"telegram":{"botToken":"123456:test-token","allowedChatIds":[424242],"proxy":"http://127.0.0.1:1"}}"#,
    )
    .expect("write channels.json");

    // 复现 GUI 视图线程：本线程不跑运行时，只借用宿主（`gui::run`）进入的那个上下文
    assert!(
        tokio::runtime::Handle::try_current().is_err(),
        "test thread must not run inside a runtime"
    );
    let (ready_tx, ready_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("host runtime");
        ready_tx.send(runtime.handle().clone()).expect("hand out");
        std::thread::park();
        drop(runtime);
    });
    let host_rt = ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("host runtime handle");
    let _runtime_ctx = host_rt.enter();

    register_extension(Channels);
    set_extension_mode(ExtensionMode::Dev);
    assert!(
        set_extension_enabled("channels", true),
        "channels must be registered before enabling"
    );

    let handler = command_handler("channels").expect("/channels handler");
    let mut host = Host::default();
    handler(&mut host, "/channels start");
    assert!(
        channels::is_polling(),
        "start must poll even without a current runtime: {:?}",
        host.messages
    );

    handler(&mut host, "/channels stop");
    assert!(!channels::is_polling());
}
