//! Google AI Ultra 计划登录：Google OAuth（`Desktop app` 客户端 + loopback 回调 + PKCE + DPoP）。
//!
//! 与其它 provider 的差别：
//! - client id / secret 由**应用自己**在 Google 侧注册（Google 逐个应用审批，没有公共客户端），
//!   因此从环境变量 [`CLIENT_ID_ENV`] / [`CLIENT_SECRET_ENV`] 读；缺了直接报错而不是静默失败；
//! - token 端点要求 **DPoP**（RFC 9449）：刷新令牌绑定本机生成的一对 P-256 密钥，
//!   每次请求 token 端点都要带一个用该密钥签出的 proof；模型请求本身只带普通 Bearer；
//! - 回调路径固定 `/oauth2callback`，端口由系统分配（Desktop app 客户端接受任意端口）。

use super::{EXPIRY_SKEW_MS, LoginKind, OAuthCredential, OAuthLogin, Pkce, generate_pkce};
use crate::{
    error::{Error, Result},
    utils::{http, time::now_ms},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::{
    SecretKey,
    ecdsa::{Signature, SigningKey, signature::Signer},
    elliptic_curve::Generate,
};
use serde_json::{Value, json};

/// 客户端 id 的环境变量名（应用自己注册的 Google `Desktop app` 客户端）。
pub const CLIENT_ID_ENV: &str = "GOOGLE_AI_ULTRA_CLIENT_ID";
/// 客户端 secret 的环境变量名。
pub const CLIENT_SECRET_ENV: &str = "GOOGLE_AI_ULTRA_CLIENT_SECRET";
/// 授权端点
pub const AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// token 端点（换码与刷新共用）
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// 计划配额所需的 scope；换码后必须真的拿到它，否则这次登录用不了计划模型。
pub const QUOTA_SCOPE: &str = "https://www.googleapis.com/auth/generative-language.peruserquota";
/// 申请的全部 scope
pub const SCOPES: &str =
    "openid email profile https://www.googleapis.com/auth/generative-language.peruserquota";
/// 回调路径（Desktop app 客户端只认这个固定路径）
pub const CALLBACK_PATH: &str = "/oauth2callback";
/// 登录 UI 展示名
pub const PROVIDER_NAME: &str = "Google AI Ultra";

/// 一次登录的 DPoP 密钥对（P-256），序列化为 JWK JSON 存进凭据。
///
/// 只存 `kty` / `crv` / `x` / `y` / `d` 五个字段：DPoP proof 的头部只带公钥部分
/// （`x` / `y`），WebCrypto 导出的 `ext` / `key_ops` Google 会拒。
#[derive(Clone)]
struct DpopKey {
    /// 私钥的 JWK JSON 文本（落盘用）
    jwk: String,
    /// 已导入的签名密钥
    signing: SigningKey,
    /// 公钥 x 坐标（base64url）
    x: String,
    /// 公钥 y 坐标（base64url）
    y: String,
}

impl DpopKey {
    /// 生成一对新的 P-256 密钥并导出 JWK。
    fn generate() -> Result<Self> {
        let secret = SecretKey::generate();
        let public = secret.public_key().to_sec1_bytes();
        // SEC1 未压缩点：0x04 || X(32) || Y(32)
        if public.len() != 65 || public[0] != 4 {
            return Err(Error::msg("failed to export the DPoP public key"));
        }
        let x = URL_SAFE_NO_PAD.encode(&public[1..33]);
        let y = URL_SAFE_NO_PAD.encode(&public[33..65]);
        let d = URL_SAFE_NO_PAD.encode(secret.to_bytes());
        let jwk = json!({ "kty": "EC", "crv": "P-256", "x": x, "y": y, "d": d }).to_string();
        Ok(DpopKey {
            signing: SigningKey::from(secret),
            jwk,
            x,
            y,
        })
    }

    /// 从凭据里存的 JWK JSON 还原密钥；字段缺失或非法时返回 `None`（视为需要重新登录）。
    fn from_jwk(jwk: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(jwk).ok()?;
        let d = URL_SAFE_NO_PAD.decode(value.get("d")?.as_str()?).ok()?;
        let signing = SigningKey::from_slice(&d).ok()?;
        let public = signing.verifying_key().to_sec1_bytes();
        if public.len() != 65 || public[0] != 4 {
            return None;
        }
        Some(DpopKey {
            jwk: jwk.to_string(),
            signing,
            x: URL_SAFE_NO_PAD.encode(&public[1..33]),
            y: URL_SAFE_NO_PAD.encode(&public[33..65]),
        })
    }

    /// 签一个 DPoP proof（ES256 JWT）：`claims` 里的 `jti` / `nonce` / `iat` 直接进载荷。
    ///
    /// `htu` 固定为 token 端点——proof 只在这一处用，写成可配反而容易漏改。
    fn proof(&self, jti: &str, nonce: Option<&str>, iat: Option<i64>) -> String {
        let header = json!({
            "typ": "dpop+jwt",
            "alg": "ES256",
            "jwk": { "kty": "EC", "crv": "P-256", "x": self.x, "y": self.y },
        });
        let mut payload = json!({
            "jti": jti,
            "htm": "POST",
            "htu": TOKEN_URL,
            "iat": iat.unwrap_or_else(now_unix_seconds),
        });
        if let Some(nonce) = nonce {
            payload["nonce"] = json!(nonce);
        }
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(json_bytes(&header)),
            URL_SAFE_NO_PAD.encode(json_bytes(&payload))
        );
        // p256 的 ECDSA 签名是 raw R||S（64 字节），正是 DPoP 要的格式；DER 会被拒。
        let signature: Signature = self.signing.sign(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }
}

/// JSON 值的字节数组（序列化失败时给空对象，调用方已保证结构固定）。
fn json_bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec())
}

/// 当前 Unix 秒。
fn now_unix_seconds() -> i64 {
    (now_ms() / 1000) as i64
}

/// 32 字节随机串（base64url）；用作 `state`、`nonce` 与 proof 的 `jti`。
fn random_token() -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(super::random_bytes(32)?))
}

/// 这次登录要用的客户端 id / secret；缺失时给出怎么配的提示。
fn client_credentials() -> Result<(String, String)> {
    let id = std::env::var(CLIENT_ID_ENV).unwrap_or_default();
    let secret = std::env::var(CLIENT_SECRET_ENV).unwrap_or_default();
    if id.trim().is_empty() || secret.trim().is_empty() {
        return Err(Error::msg(format!(
            "Google AI Ultra sign-in needs this app's own Google OAuth client: set {CLIENT_ID_ENV} \
             and {CLIENT_SECRET_ENV} (Google approves each app's client separately, so none ships here)"
        )));
    }
    Ok((id.trim().to_string(), secret.trim().to_string()))
}

/// 拼接授权 URL：PKCE + `state` + OIDC `nonce`（两者共用同一个随机值，省一个回传字段）。
fn authorization_url(pkce: &Pkce, redirect: &str, client_id: &str, state: &str) -> String {
    let params = [
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("scope", SCOPES),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("nonce", state),
    ];
    let qs: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", http::urlencode(k), http::urlencode(v)))
        .collect();
    format!("{}?{}", AUTHORIZE_URL, qs.join("&"))
}

/// 启动 Google AI Ultra 登录：生成 PKCE + state，绑一个空闲 loopback 端口等回调。
///
/// 绑定失败（端口被禁用等）时不阻止登录——退化成让用户粘贴回调 URL。
pub fn start_authorize_flow() -> Result<OAuthLogin> {
    let (client_id, _) = client_credentials()?;
    let pkce = generate_pkce()?;
    let state = random_token()?;

    let mut server = super::CallbackServer::bind_raw(0, CALLBACK_PATH, true).ok();
    let port = server.as_ref().map(|s| s.port()).unwrap_or(0);
    let redirect = if port == 0 {
        String::new()
    } else {
        format!("http://127.0.0.1:{port}{CALLBACK_PATH}")
    };
    if port == 0 {
        server = None;
    }

    Ok(OAuthLogin {
        provider_id: PROVIDER_ID.to_string(),
        provider_name: PROVIDER_NAME.to_string(),
        kind: LoginKind::AuthorizeCode {
            auth_url: authorization_url(&pkce, &redirect, &client_id, &state),
            verifier: pkce.verifier,
            state,
            server,
        },
        manual_input: None,
    })
}

/// provider 标识（登录面板与凭据键都用它）。
pub const PROVIDER_ID: &str = "google-ai-ultra";

/// token 端点的响应体（换码与刷新共用）。
struct TokenResponse {
    /// HTTP 状态码
    status: u16,
    /// 解析后的 JSON（非 JSON 时为空对象）
    body: Value,
    /// `DPoP-Nonce` 响应头
    nonce: Option<String>,
    /// `Date` 响应头对应的 Unix 秒（本机时钟偏快时用它给 proof 的 `iat`）
    server_time: Option<i64>,
}

/// POST 到 token 端点，带 DPoP proof 与客户端凭据。
async fn post_token(
    client_id: &str,
    client_secret: &str,
    params: &[(&str, &str)],
    key: &DpopKey,
    jti: &str,
    nonce: Option<&str>,
    iat: Option<i64>,
) -> Result<TokenResponse> {
    let mut fields: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    fields.push(("client_id".to_string(), client_id.to_string()));
    fields.push(("client_secret".to_string(), client_secret.to_string()));
    let body = fields
        .iter()
        .map(|(k, v)| format!("{}={}", http::urlencode(k), http::urlencode(v)))
        .collect::<Vec<_>>()
        .join("&");

    let client = http::build_client()?;
    let response = client
        .post(TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .header("DPoP", key.proof(jti, nonce, iat))
        .body(body)
        .send()
        .await
        .map_err(|source| Error::msg(format!("Google token request failed: {source}")))?;

    let status = response.status().as_u16();
    let nonce = response
        .headers()
        .get("dpop-nonce")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    // 本机时钟偏快时 Google 会回 invalid_dpop_proof，重试要改用服务端时间。
    let server_time = response
        .headers()
        .get("date")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_http_date);
    let text = response.text().await.unwrap_or_default();
    let body = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    Ok(TokenResponse {
        status,
        body,
        nonce,
        server_time,
    })
}

/// 解析 HTTP `Date` 头（RFC 7231 的 IMF-fixdate）为 Unix 秒；解析不了返回 `None`。
fn parse_http_date(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc2822(value)
        .ok()
        .map(|t| t.timestamp())
}

/// token 端点报错时的文案（带状态码与 Google 自己的说明）。
fn token_error(prefix: &str, response: &TokenResponse) -> Error {
    let error = response
        .body
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let description = response
        .body
        .get("error_description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let raw = response
        .body
        .get("raw")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Error::msg(
        format!("{prefix}: {} {error} {description} {raw}", response.status)
            .trim_end()
            .to_string(),
    )
}

/// 登录已失效时的统一文案（Google 把这两种列为终态：授权过期或被撤销、客户端不再被允许）。
const SIGN_IN_AGAIN: &str =
    "Your Google AI Ultra plan sign-in is no longer valid. Run /login to sign in again.";

/// 校验 ID token 的 issuer / audience / nonce / 有效期。
///
/// 令牌是刚从 Google 的 token 端点经 TLS 拿到的，因此按 OpenID Connect Core 3.1.3.7
/// 只读声明、不验签。
fn check_id_token(id_token: Option<&str>, nonce: &str, client_id: &str) -> Result<()> {
    let Some(id_token) = id_token else {
        return Err(Error::msg("Google sign-in returned no ID token"));
    };
    let payload = id_token
        .split('.')
        .nth(1)
        .ok_or_else(|| Error::msg("Google sign-in returned a malformed ID token"))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| Error::msg("Google sign-in returned a malformed ID token"))?;
    let claims: Value = serde_json::from_slice(&bytes)
        .map_err(|_| Error::msg("Google sign-in returned a malformed ID token"))?;

    let issuer_ok = matches!(
        claims.get("iss").and_then(|v| v.as_str()),
        Some("https://accounts.google.com") | Some("accounts.google.com")
    );
    let audience_ok = claims.get("aud").and_then(|v| v.as_str()) == Some(client_id);
    let nonce_ok = claims.get("nonce").and_then(|v| v.as_str()) == Some(nonce);
    // 允许一分钟的本机时钟偏差
    let fresh = claims
        .get("exp")
        .and_then(|v| v.as_i64())
        .is_some_and(|exp| exp * 1000 > now_ms() as i64 - 60_000);
    if !(issuer_ok && audience_ok && nonce_ok && fresh) {
        return Err(Error::msg(
            "Google sign-in returned an ID token that failed validation",
        ));
    }
    Ok(())
}

/// 用授权码换 token。`state`：授权请求里的 state（同时用作 OIDC nonce）；
/// `verifier`：PKCE code_verifier；`redirect_uri`：与授权请求一致的回调地址。
pub async fn exchange_code(
    code: &str,
    verifier: &str,
    state: &str,
    redirect_uri: &str,
) -> Result<OAuthCredential> {
    let (client_id, client_secret) = client_credentials()?;
    let key = DpopKey::generate()?;
    // 换码的 proof 用**授权码的哈希**当 jti；随手一个随机值会被 Google 拒并烧掉这张一次性码。
    let jti = URL_SAFE_NO_PAD.encode(sha256_bytes(code.as_bytes()));
    let response = post_token(
        &client_id,
        &client_secret,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect_uri),
        ],
        &key,
        &jti,
        None,
        None,
    )
    .await?;

    let access = response.body.get("access_token").and_then(|v| v.as_str());
    let refresh = response.body.get("refresh_token").and_then(|v| v.as_str());
    if response.status != 200 || access.is_none() || refresh.is_none() {
        return Err(token_error("Google sign-in failed", &response));
    }
    let granted = response
        .body
        .get("scope")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !granted.split(' ').any(|s| s == QUOTA_SCOPE) {
        return Err(Error::msg(
            "Google did not grant access to the Google AI Ultra plan. Try signing in again.",
        ));
    }
    check_id_token(
        response.body.get("id_token").and_then(|v| v.as_str()),
        state,
        &client_id,
    )?;

    Ok(OAuthCredential {
        access: access.unwrap_or_default().to_string(),
        refresh: refresh.unwrap_or_default().to_string(),
        expires: now_ms() + access_lifetime_ms(&response.body),
        enterprise_url: None,
        available_model_ids: None,
        client_id: None,
        scopes: None,
        dpop_key: Some(key.jwk),
        dpop_nonce: response.nonce.clone(),
    })
}

/// access token 的生存期（毫秒，已扣掉提前量）；响应没给 `expires_in` 时按 Google 默认的 3599 秒。
fn access_lifetime_ms(body: &Value) -> u64 {
    let seconds = body
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3599);
    (seconds * 1000).saturating_sub(EXPIRY_SKEW_MS)
}

/// SHA-256 摘要。
fn sha256_bytes(input: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    Sha256::digest(input).to_vec()
}

/// 用 refresh token 换新的 access token（带 DPoP：nonce 与时钟偏差各重试一次）。
pub async fn refresh_token(cred: &OAuthCredential) -> Result<OAuthCredential> {
    let (client_id, client_secret) = client_credentials()?;
    let Some(jwk) = cred.dpop_key.as_deref() else {
        return Err(Error::msg(SIGN_IN_AGAIN));
    };
    let Some(key) = DpopKey::from_jwk(jwk) else {
        return Err(Error::msg(SIGN_IN_AGAIN));
    };

    let mut nonce = cred.dpop_nonce.clone();
    let mut retried_nonce = false;
    let mut retried_clock = false;
    let mut iat: Option<i64> = None;

    loop {
        let jti = random_token()?;
        let response = post_token(
            &client_id,
            &client_secret,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &cred.refresh),
            ],
            &key,
            &jti,
            nonce.as_deref(),
            iat,
        )
        .await?;

        let error = response
            .body
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        // 两种可重试：nonce 失效（换一个新的再来一次）、本机时钟偏快（改用服务端时间）。
        if error == "use_dpop_nonce"
            && !retried_nonce
            && let Some(fresh) = response.nonce.clone()
        {
            retried_nonce = true;
            nonce = Some(fresh);
            continue;
        }
        if error == "invalid_dpop_proof"
            && !retried_clock
            && let Some(server_time) = response.server_time
        {
            retried_clock = true;
            iat = Some(server_time);
            continue;
        }

        let Some(access) = response.body.get("access_token").and_then(|v| v.as_str()) else {
            if matches!(error, "invalid_grant" | "unauthorized_client") {
                return Err(Error::msg(SIGN_IN_AGAIN));
            }
            return Err(token_error("Google token refresh failed", &response));
        };

        return Ok(OAuthCredential {
            access: access.to_string(),
            expires: now_ms() + access_lifetime_ms(&response.body),
            dpop_nonce: response.nonce.clone().or(nonce),
            ..cred.clone()
        });
    }
}

/// `signedInLabel`：登录成功时的文案（provider 可覆盖默认的「Saved OAuth account for …」）。
pub fn signed_in_label() -> &'static str {
    "Google AI Ultra plan connected"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_client<T>(f: impl FnOnce() -> T) -> T {
        let _guard = crate::test_support::env_key_lock();
        unsafe {
            std::env::set_var(CLIENT_ID_ENV, "client-id");
            std::env::set_var(CLIENT_SECRET_ENV, "client-secret");
        }
        let out = f();
        unsafe {
            std::env::remove_var(CLIENT_ID_ENV);
            std::env::remove_var(CLIENT_SECRET_ENV);
        }
        out
    }

    /// 授权 URL 带 PKCE、`state` 与 OIDC `nonce`（两者同一个值）。
    #[test]
    fn authorization_url_carries_pkce_and_state() {
        with_client(|| {
            let login = start_authorize_flow().expect("应能启动登录");
            let LoginKind::AuthorizeCode {
                auth_url,
                state,
                server,
                ..
            } = &login.kind
            else {
                panic!("expected authorize-code flow");
            };
            assert!(auth_url.starts_with(AUTHORIZE_URL), "{auth_url}");
            assert!(
                auth_url.contains("code_challenge_method=S256"),
                "{auth_url}"
            );
            assert_eq!(
                auth_url.matches(&http::urlencode(state)).count(),
                2,
                "state 与 nonce 共用同一个随机值：{auth_url}"
            );
            if let Some(server) = server {
                assert!(auth_url.contains(&http::urlencode(&server.callback_url())));
            }
        });
    }

    /// 缺客户端凭据时直接报错并点名环境变量，而不是静默失败。
    #[test]
    fn missing_client_credentials_is_reported() {
        let _guard = crate::test_support::env_key_lock();
        unsafe {
            std::env::remove_var(CLIENT_ID_ENV);
            std::env::remove_var(CLIENT_SECRET_ENV);
        }
        let err = start_authorize_flow().expect_err("没有凭据不能启动登录");
        assert!(err.to_string().contains(CLIENT_ID_ENV), "got: {err}");
    }

    /// DPoP proof 是 ES256 的 header.payload.signature，头部带公钥 JWK、载荷指向 token 端点。
    #[test]
    fn dpop_proof_shape() {
        let key = DpopKey::generate().expect("生成密钥");
        let proof = key.proof("jti-1", Some("nonce-1"), Some(1_700_000_000));
        let parts: Vec<&str> = proof.split('.').collect();
        assert_eq!(parts.len(), 3, "{proof}");

        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "ES256");
        assert_eq!(header["typ"], "dpop+jwt");
        assert_eq!(header["jwk"]["kty"], "EC");
        assert_eq!(header["jwk"]["crv"], "P-256");
        assert!(header["jwk"].get("d").is_none(), "proof 头不得带私钥");

        let payload: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(payload["htm"], "POST");
        assert_eq!(payload["htu"], TOKEN_URL);
        assert_eq!(payload["nonce"], "nonce-1");
        assert_eq!(payload["iat"], 1_700_000_000);
        assert_eq!(payload["jti"], "jti-1");

        // 签名是 raw R||S（64 字节）
        assert_eq!(URL_SAFE_NO_PAD.decode(parts[2]).unwrap().len(), 64);
    }

    /// JWK 往返：存下来的 JSON 能还原出同一对密钥。
    #[test]
    fn dpop_key_survives_a_jwk_round_trip() {
        let key = DpopKey::generate().expect("生成密钥");
        let restored = DpopKey::from_jwk(&key.jwk).expect("还原密钥");
        assert_eq!(restored.x, key.x);
        assert_eq!(restored.y, key.y);
        // 残缺的 JWK 视为需要重新登录
        assert!(DpopKey::from_jwk("{}").is_none());
        assert!(DpopKey::from_jwk("not json").is_none());
    }

    /// ID token 的 iss / aud / nonce / exp 都要过。
    #[test]
    fn id_token_validation() {
        let claims = json!({
            "iss": "https://accounts.google.com",
            "aud": "client-id",
            "nonce": "n1",
            "exp": (now_ms() / 1000) + 3600,
        });
        let token = format!(
            "{}.{}.sig",
            URL_SAFE_NO_PAD.encode(b"{}"),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap())
        );
        check_id_token(Some(&token), "n1", "client-id").expect("合法令牌");
        assert!(check_id_token(Some(&token), "n2", "client-id").is_err());
        assert!(check_id_token(Some(&token), "n1", "other-client").is_err());
        assert!(check_id_token(None, "n1", "client-id").is_err());
    }

    /// provider 自定义的登录成功文案。
    #[test]
    fn signed_in_label_is_provider_specific() {
        assert_eq!(signed_in_label(), "Google AI Ultra plan connected");
    }
}
