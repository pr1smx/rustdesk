use crate::hbbs_http::{create_http_client_async, get_url_for_tls};
use hbb_common::{
    anyhow::{anyhow, Context},
    bail,
    bytes::Bytes,
    config::Config,
    tls::{get_cached_tls_type, upsert_tls_cache, TlsType},
    ResultType,
};
use serde_derive::Deserialize;

include!(concat!(env!("OUT_DIR"), "/custom_update_config.rs"));

#[inline]
pub(crate) fn update_github_owner() -> &'static str {
    CUSTOM_UPDATE_GITHUB_OWNER
}

#[inline]
pub(crate) fn update_github_repo() -> &'static str {
    CUSTOM_UPDATE_GITHUB_REPO
}

#[inline]
pub(crate) fn is_custom_github_updater() -> bool {
    !(CUSTOM_UPDATE_GITHUB_OWNER == "rustdesk" && CUSTOM_UPDATE_GITHUB_REPO == "rustdesk")
}

#[inline]
pub(crate) const fn trusted_update_public_key() -> [u8; 32] {
    CUSTOM_UPDATE_ED25519_PUBLIC_KEY
}

#[derive(Deserialize)]
struct GitHubLatestRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
}

/// Fetches the latest non-prerelease GitHub release URL from the configured
/// custom repository and returns a JSON payload matching `hbb_common::VersionCheckResponse`
/// (`{"url": "https://github.com/<owner>/<repo>/releases/tag/<tag>"}`) so the
/// upstream verification and UI notification pipeline can stay unchanged.
pub(crate) async fn fetch_custom_github_latest_release_response() -> ResultType<Bytes> {
    let owner = update_github_owner();
    let repo = update_github_repo();
    let api_url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    let proxy_conf = Config::get_socks();
    let tls_url = get_url_for_tls(&api_url, &proxy_conf);
    let tls_type = get_cached_tls_type(tls_url);
    let is_tls_not_cached = tls_type.is_none();
    let tls_type = tls_type.unwrap_or(TlsType::Rustls);

    let send_req = |t: TlsType| {
        let client = create_http_client_async(t, false);
        client
            .get(&api_url)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", format!("RustDesk/{}", crate::VERSION))
            .send()
    };

    let (used_tls_type, response) = match send_req(tls_type).await {
        Ok(resp) => (tls_type, resp),
        Err(err) => {
            if is_tls_not_cached && err.is_request() {
                let fallback = TlsType::NativeTls;
                let resp = send_req(fallback).await?;
                (fallback, resp)
            } else {
                return Err(err.into());
            }
        }
    };

    upsert_tls_cache(tls_url, used_tls_type, false);
    let status = response.status();
    if !status.is_success() {
        bail!(
            "Custom GitHub release check failed for {owner}/{repo} with HTTP status: {status}"
        );
    }

    let body = response.bytes().await?;
    let release: GitHubLatestRelease =
        serde_json::from_slice(&body).context("invalid GitHub latest release JSON")?;
    let tag = release.tag_name.trim();
    if tag.is_empty() {
        return Err(anyhow!("GitHub latest release returned empty tag_name"));
    }

    let canonical_url = format!("https://github.com/{owner}/{repo}/releases/tag/{tag}");
    let release_url = if release.html_url == canonical_url {
        release.html_url
    } else {
        canonical_url
    };

    let payload = serde_json::json!({ "url": release_url }).to_string();
    Ok(Bytes::from(payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_or_configured_repo_is_non_empty() {
        assert!(!update_github_owner().is_empty());
        assert!(!update_github_repo().is_empty());
        assert_eq!(trusted_update_public_key().len(), 32);
    }
}
