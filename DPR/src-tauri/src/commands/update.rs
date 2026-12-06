//! 启动时查一次 GitHub 上的最新 release，发现比当前新就提示「去下载」。
//!
//! 只做提示，不下载也不安装：真正的自动更新要 updater 插件 + 签名密钥 + CI 产物，
//! 那是另一套发布流程。这里用 Rust 侧直接发请求而不是前端 `fetch`，
//! 是因为 `tauri.conf.json` 的 CSP `connect-src` 只放行 `ipc:`，浏览器侧发不出去。

use crate::*;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateInfo {
    /// 去掉前缀 `v` 的版本号，例如 `1.3.5`
    pub version: String,
    /// release 页面地址（浏览器打开）
    pub url: String,
    /// release 正文，目前只用来在提示里带一句，可为空
    pub notes: String,
}

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/DaogeMM/DPRecorder/releases/latest";

/// 把版本号解析成可比较的数字段：`v1.3.5` / `1.3.5-beta.2` → `[1, 3, 5]`。
/// 预发布后缀不参与比较（用户装到的是正式版，`1.3.5-beta` 不该被当成比 `1.3.5` 新）。
fn version_parts(version: &str) -> Vec<u64> {
    version
        .trim()
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.trim().parse::<u64>().unwrap_or(0))
        .collect()
}

/// `remote` 是否比 `current` 新。段数不同按缺省 0 补齐（`1.4` 与 `1.4.0` 相等）。
fn is_newer(remote: &str, current: &str) -> bool {
    let mut remote = version_parts(remote);
    let mut current = version_parts(current);
    let len = remote.len().max(current.len());
    remote.resize(len, 0);
    current.resize(len, 0);
    remote > current
}

/// 查询最新 release。离线、被墙、GitHub 限流都算「没有新版本」，不让启动流程因此卡住或报错。
#[tauri::command]
pub(crate) async fn check_update() -> Result<Option<UpdateInfo>, InvokeError> {
    let client = tauri_plugin_http::reqwest::Client::builder()
        .user_agent(concat!("DPRecorder/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .map_err(|err| InvokeError::from_anyhow(err.into()))?;

    let response = match client.get(LATEST_RELEASE_API).send().await {
        Ok(response) => response,
        Err(err) => {
            info!("[更新] 查询最新版本失败（按无更新处理）：{err}");
            return Ok(None);
        }
    };
    if !response.status().is_success() {
        info!("[更新] GitHub 返回 {}，按无更新处理", response.status());
        return Ok(None);
    }
    // `plugin-http` 没开 reqwest 的 `json` feature，先拿文本再自己解析
    let text = response
        .text()
        .await
        .map_err(|err| InvokeError::from_anyhow(err.into()))?;
    let body: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| InvokeError::from_anyhow(err.into()))?;

    let tag = body["tag_name"].as_str().unwrap_or_default().trim();
    let url = body["html_url"].as_str().unwrap_or_default().to_owned();
    let notes = body["body"].as_str().unwrap_or_default().to_owned();
    let version = tag.trim_start_matches('v').to_owned();
    if version.is_empty() || url.is_empty() {
        return Ok(None);
    }
    if !is_newer(&version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    info!("[更新] 发现新版本 {version}（当前 {}）", env!("CARGO_PKG_VERSION"));
    Ok(Some(UpdateInfo { version, url, notes }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_version_is_detected() {
        assert!(is_newer("1.3.5", "1.3.4"));
        assert!(is_newer("v1.4.0", "1.3.9"));
        assert!(is_newer("2.0", "1.9.9"));
        assert!(!is_newer("1.3.4", "1.3.4"));
        assert!(!is_newer("1.3.4", "1.3.5"));
        // 段数不同按 0 补齐：1.4 与 1.4.0 相等
        assert!(!is_newer("1.4", "1.4.0"));
        // 预发布后缀不参与比较
        assert!(!is_newer("1.3.5-beta.2", "1.3.5"));
    }
}
