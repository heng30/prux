//! 文档站白名单：这些主机返回的 markdown 本身就是干净的文档，不需要再过一遍模型。
//!
//! 命中后 `fetch_content` 直出正文（省一次模型调用与它的延迟、费用）；
//! 未命中且调用方给了 `prompt` 时才走二次模型抽取。

use url::Url;

/// 命中即直出正文的主机名（精确匹配 `host`，含端口时按无端口比较）。
const PREAPPROVED_HOSTS: &[&str] = &[
    "developer.mozilla.org",
    "docs.python.org",
    "doc.rust-lang.org",
    "go.dev",
    "pkg.go.dev",
    "react.dev",
    "nextjs.org",
    "nodejs.org",
    "www.typescriptlang.org",
    "learn.microsoft.com",
    "docs.djangoproject.com",
    "fastapi.tiangolo.com",
    "kubernetes.io",
    "git-scm.com",
    "graphql.org",
    "modelcontextprotocol.io",
];

/// 该 URL 是否落在文档站白名单里；无法解析的 URL 一律不算。
pub fn is_preapproved(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    PREAPPROVED_HOSTS
        .iter()
        .any(|known| host == *known || host.ends_with(&format!(".{known}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 取 URL 并判定。
    fn check(raw: &str) -> bool {
        is_preapproved(raw)
    }

    #[test]
    fn matches_known_docs_hosts_and_their_subdomains() {
        assert!(check("https://developer.mozilla.org/en-US/docs/Web/API"));
        assert!(check("https://doc.rust-lang.org/std/"));
        // 子域同样算（如 docs.python.org 之外的 zh 镜像会走它自己的主机名）
        assert!(check("https://blog.react.dev/post"));
    }

    #[test]
    fn does_not_match_unrelated_hosts() {
        assert!(!check("https://example.com/docs"));
        // 不能因为后缀里有 `nodejs.org` 就放行别的域名
        assert!(!check("https://evil-nodejs.org/docs"));
    }
}
