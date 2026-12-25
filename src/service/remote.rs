//! `remote` 域业务逻辑：远程访问设置的读取、校验、持久化与在线重绑。
//!
//! 不依赖 axum；`build_settings` / `sanitize_list` 是纯函数，校验失败不改动任何状态。

use std::net::IpAddr;
use std::sync::Arc;

use crate::core::config::{AppSettings, RemoteSettings};
use crate::core::error::{ApiError, ApiResult};
use crate::core::state::AppState;
use crate::schema::remote::{RemoteSettingsRequest, RemoteStatus};
use crate::security::remote;
use crate::{RebindRequest, effective_listen_host, no_public_listen};

/// 白名单条数上限：单条就够了大多数场景，64 条是防御性的宽松上限。
const MAX_LIST_ENTRIES: usize = 64;

/// `GET /api/system/remote`：当前设置（不回密码本身，只回是否已设置）。
pub async fn get(state: &Arc<AppState>) -> RemoteStatus {
    let snapshot = state.remote.snapshot();
    RemoteStatus::from(snapshot.as_ref())
}

/// `PUT /api/system/remote`：更新设置并立即生效。
///
/// IP / 域名白名单与密码的变更即时生效（分类与认证读当前快照）；
/// 有效监听地址变化时在线重绑主监听，不重启进程。
pub async fn put(state: &Arc<AppState>, dto: RemoteSettingsRequest) -> ApiResult<RemoteStatus> {
    let snapshot = state.remote.snapshot();
    // 新密码先过 argon2（可能失败）；构建与校验保持纯函数，便于单测。
    let hash = match dto.password.as_deref() {
        Some(password) if !password.is_empty() => Some(
            remote::hash_password(password)
                .map_err(|e| ApiError::internal(format!("密码哈希失败：{e}")))?,
        ),
        _ => None,
    };
    let next = build_settings(&snapshot, &dto, hash.as_deref())?;

    // 有效监听地址变化（开启 ↔ 关闭 = 回环 ↔ `0.0.0.0`）→ 先重绑（此时旧
    // 监听还在，设置未落盘；重绑失败则监听保持在旧地址，设置同样不落盘）。
    // 两侧都过 `CIRRUS_NO_PUBLIC_LISTEN` 钩子：钩子生效时实际监听一直是
    // 回环，两侧一致才不会在无变化的保存上触发多余的重绑。
    let old_host = effective_listen_host(snapshot.listen_host(), no_public_listen());
    let new_host = effective_listen_host(next.listen_host(), no_public_listen());
    if new_host != old_host {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        state
            .rebind_tx
            .send(RebindRequest {
                host: new_host,
                port: state.port,
                reply: reply_tx,
            })
            .map_err(|_| ApiError::internal("主服务监听任务已退出，无法重绑"))?;
        reply_rx
            .await
            .map_err(|_| ApiError::internal("主服务监听任务未应答重绑请求"))?
            .map_err(ApiError::internal)?;
    }

    // 重绑成功后落盘。落盘失败时把监听换回旧地址再报错。
    let base = state.settings.read().unwrap().clone();
    if let Err(e) = state.replace_settings(AppSettings {
        remote: next.clone(),
        ..base
    }) {
        if new_host != old_host {
            // 发送端仍在（serve_loop 存活，否则上面已报错）；忽略应答，
            // 由 serve_loop 保证恢复失败时进程退出。
            let _ = state.rebind_tx.send(RebindRequest {
                host: old_host,
                port: state.port,
                reply: tokio::sync::oneshot::channel().0,
            });
        }
        return Err(ApiError::internal(format!("保存设置失败：{e}")));
    }
    // 落盘成功后刷新快照：白名单、密码与账号表的变更立即生效（replace_settings 统一同步）。
    tracing::info!(
        "远程访问设置已更新：{}（监听 {new_host}）",
        if next.enabled { "开启" } else { "关闭" },
    );
    Ok(RemoteStatus::from(&next))
}

/// 根据请求体构建新的远程访问设置（纯函数）。
///
/// `new_password_hash` 是本次显式提供的新密码的哈希；未提供时沿用当前哈希。
/// 校验失败返回 400，调用方保证此时不改动任何状态。开启时的两条校验先
/// 密码后白名单，哪条先不满足就返回哪条。
fn build_settings(
    current: &RemoteSettings,
    dto: &RemoteSettingsRequest,
    new_password_hash: Option<&str>,
) -> Result<RemoteSettings, ApiError> {
    let password_hash = match new_password_hash {
        Some(hash) => hash.to_string(),
        None => current.password_hash.clone(),
    };
    let allowed_ips = sanitize_list(&dto.allowed_ips, "IP / CIDR", |entry| {
        entry.parse::<IpAddr>().is_ok() || entry.parse::<ipnet::IpNet>().is_ok()
    })?;
    let allowed_hosts = sanitize_list(&dto.allowed_hosts, "主机名", remote::valid_hostname)?;
    let next = RemoteSettings {
        enabled: dto.enabled,
        allowed_ips,
        allowed_hosts,
        password_hash,
    };
    if next.enabled && !next.has_password() {
        return Err(ApiError::bad_request("允许远程连接需要先设置密码"));
    }
    if next.enabled && next.allowed_ips.is_empty() && next.allowed_hosts.is_empty() {
        return Err(ApiError::bad_request(
            "允许远程连接需要至少一项 IP 或域名白名单，否则所有连接都会被重置",
        ));
    }
    Ok(next)
}

/// 清洗一个白名单列表（纯函数）：trim、跳过空行、逐条校验、限制条数。
fn sanitize_list(
    entries: &[String],
    label: &str,
    valid: impl Fn(&str) -> bool,
) -> Result<Vec<String>, ApiError> {
    let mut cleaned = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue; // 空行忽略
        }
        if !valid(trimmed) {
            return Err(ApiError::bad_request(format!(
                "非法的{label}白名单条目：{trimmed:?}"
            )));
        }
        cleaned.push(trimmed.to_ascii_lowercase());
    }
    if cleaned.len() > MAX_LIST_ENTRIES {
        return Err(ApiError::bad_request(format!(
            "{label}白名单最多 {MAX_LIST_ENTRIES} 项"
        )));
    }
    Ok(cleaned)
}

#[cfg(test)]
#[path = "../../test/service/remote.rs"]
mod tests;
