//! 单实例：探测首选端口上是否已有 Cirrus 实例，并通知它打开窗口 / 退出。
//!
//! 不用 OS 级互斥量：以「绑定失败 + `/api/system/info` 应答是 Cirrus」为准。

use std::time::Duration;

use serde_json::Value;

/// 探测请求的超时：占用方不是 Cirrus 时最多等这么久。
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// 探测 `http://127.0.0.1:{port}` 上是否有 Cirrus 实例在运行。
pub async fn detect_at(port: u16) -> Option<u16> {
    let body = fetch_info(port).await?;
    info_is_cirrus(&body).then_some(port)
}

/// 从首选端口起最多扫描 21 个端口，返回第一个 Cirrus 实例（`--quit` 用）。
pub async fn find_running(preferred: u16) -> Option<u16> {
    for offset in 0..=20u16 {
        let port = preferred.saturating_add(offset);
        if detect_at(port).await.is_some() {
            return Some(port);
        }
    }
    None
}

/// 让已运行实例打开（或聚焦）窗口；失败只记录。
pub async fn notify_open(port: u16) {
    post(port, "open").await;
}

/// 让已运行实例退出；失败只记录。
pub async fn notify_quit(port: u16) {
    post(port, "quit").await;
}

async fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .build()
        .ok()
}

async fn fetch_info(port: u16) -> Option<String> {
    client()
        .await?
        .get(format!("http://127.0.0.1:{port}/api/system/info"))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()
}

async fn post(port: u16, action: &str) {
    let Some(client) = client().await else {
        tracing::warn!("HTTP 客户端构建失败，无法通知已运行实例");
        return;
    };
    let url = format!("http://127.0.0.1:{port}/api/system/{action}");
    match client.post(url).send().await {
        Ok(resp) if resp.status().is_success() => {}
        Ok(resp) => tracing::warn!("通知已运行实例失败：HTTP {}", resp.status()),
        Err(e) => tracing::warn!("通知已运行实例失败：{e}"),
    }
}

/// 判断 `/api/system/info` 的响应体是否来自 Cirrus（纯函数，便于单测）。
fn info_is_cirrus(body: &str) -> bool {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            let name = v.get("name")?.as_str()?;
            Some(name == "Cirrus")
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_cirrus_info() {
        assert!(info_is_cirrus(
            r#"{"name":"Cirrus","version":"0.1.0","port":13900}"#
        ));
    }

    #[test]
    fn rejects_other_service_and_garbage() {
        assert!(!info_is_cirrus(r#"{"name":"Other"}"#));
        assert!(!info_is_cirrus(r#"{"version":"0.1.0"}"#));
        assert!(!info_is_cirrus("not json"));
        assert!(!info_is_cirrus(""));
    }
}
