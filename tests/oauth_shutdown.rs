//! OAuth 退出闸门：退出阶段禁止再启动新的刷新任务，只返回旧 token。

use prux::core::auth::{begin_oauth_shutdown, ensure_oauth_valid, write_oauth_credential};
use prux::core::oauth::OAuthCredential;
use prux::test_support::AgentDirGuard;
use std::time::Duration;

#[test]
fn ensure_oauth_valid_does_not_start_refresh_after_shutdown() {
    let _ad = AgentDirGuard::temp();
    let provider = "oauth-shutdown-test-provider";
    let cred = OAuthCredential {
        access: "stale-access".into(),
        refresh: "refresh-1".into(),
        expires: 1, // 早已过期
        enterprise_url: None,
        available_model_ids: None,
        client_id: None,
        scopes: None,
        dpop_key: None,
        dpop_nonce: None,
    };
    write_oauth_credential(provider, &cred).unwrap();

    begin_oauth_shutdown();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let out = rt
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(2), ensure_oauth_valid(provider)).await
        })
        .expect("shutdown 后 ensure_oauth_valid 必须立即返回，不得启动刷新")
        .unwrap();
    // 禁止刷新后返回旧 token（未知 provider 若真的启动刷新会立刻报错）
    assert_eq!(out.as_deref(), Some("stale-access"));
}
