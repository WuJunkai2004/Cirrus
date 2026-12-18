//! 远程访问设置的读写（`GET` / `PUT /api/system/remote`）：校验、持久化、在线重绑。

use std::net::IpAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::RebindRequest;
use crate::config::{AppSettings, RemoteListen, RemoteSettings};
use crate::error::{ApiError, ApiResult};
use crate::remote;
use crate::state::AppState;

/// 白名单条数上限：单条就够了大多数场景，64 条是防御性的宽松上限。
const MAX_LIST_ENTRIES: usize = 64;

/// `GET /api/system/remote`：当前设置（不回密码本身，只回是否已设置）。
pub async fn get(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    Ok(Json(remote_json(&state.remote.snapshot())))
}

/// `PUT /api/system/remote` 的请求体。
///
/// `password` 可省略：省略 / null / 空串 = 不改密码；非空 = 设置新密码。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RemoteSettingsDto {
    pub enabled: bool,
    /// 宽类型接收，取值由 `build_settings` 校验（serde 层拒绝的话，
    /// 错误是纯文本而不是统一的 JSON）。
    pub listen: Option<String>,
    pub allowed_ips: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub password: Option<String>,
}

/// `PUT /api/system/remote`：更新设置并立即生效。
///
/// IP / 域名白名单与密码的变更即时生效（分类与认证读当前快照）；
/// 有效监听地址变化时在线重绑主监听，不重启进程。
pub async fn put(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RemoteSettingsDto>,
) -> ApiResult<Json<Value>> {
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

    // 有效监听地址变化 → 先重绑（此时旧监听还在，设置未落盘；
    // 重绑失败则监听保持在旧地址，设置同样不落盘）。
    let old_host = snapshot.listen_host();
    let new_host = next.listen_host();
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
    // 落盘成功才刷新快照：白名单与密码的变更立即生效。
    state.remote.replace(next.clone());
    tracing::info!(
        "远程访问设置已更新：{}（监听 {}）",
        if next.enabled { "开启" } else { "关闭" },
        next.listen_host()
    );
    Ok(Json(remote_json(&next)))
}

/// 当前设置的响应体（GET / PUT 共用）。
fn remote_json(settings: &RemoteSettings) -> Value {
    json!({
        "enabled": settings.enabled,
        "listen": match settings.listen {
            RemoteListen::Loopback => "loopback",
            RemoteListen::Public => "public",
        },
        "allowed_ips": settings.allowed_ips,
        "allowed_hosts": settings.allowed_hosts,
        "password_set": settings.has_password(),
    })
}

/// 根据请求体构建新的远程访问设置（纯函数）。
///
/// `new_password_hash` 是本次显式提供的新密码的哈希；未提供时沿用当前哈希。
/// 校验失败返回 400，调用方保证此时不改动任何状态。
fn build_settings(
    current: &RemoteSettings,
    dto: &RemoteSettingsDto,
    new_password_hash: Option<&str>,
) -> Result<RemoteSettings, ApiError> {
    let listen = match dto.listen.as_deref().map(str::trim) {
        None | Some("") => current.listen,
        Some("loopback") => RemoteListen::Loopback,
        Some("public") => RemoteListen::Public,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "listen 只能是 loopback 或 public，得到 {other:?}"
            )));
        }
    };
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
        listen,
        allowed_ips,
        allowed_hosts,
        password_hash,
    };
    if next.enabled && !next.has_password() {
        return Err(ApiError::bad_request("开启远程访问需要先设置密码"));
    }
    if next.enabled
        && next.listen == RemoteListen::Public
        && next.allowed_ips.is_empty()
        && next.allowed_hosts.is_empty()
    {
        return Err(ApiError::bad_request(
            "公网监听需要至少一项 IP 或域名白名单，否则所有连接都会被重置",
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
mod tests {
    use super::*;

    fn dto(
        enabled: bool,
        listen: Option<&str>,
        ips: &[&str],
        hosts: &[&str],
        password: Option<&str>,
    ) -> RemoteSettingsDto {
        RemoteSettingsDto {
            enabled,
            listen: listen.map(str::to_string),
            allowed_ips: ips.iter().map(|s| s.to_string()).collect(),
            allowed_hosts: hosts.iter().map(|s| s.to_string()).collect(),
            password: password.map(str::to_string),
        }
    }

    fn current() -> RemoteSettings {
        RemoteSettings {
            password_hash: "$argon2id$old".to_string(),
            ..RemoteSettings::default()
        }
    }

    // ---- build_settings 的每条校验规则 ----

    #[test]
    fn builds_valid_settings_and_normalizes_entries() {
        let next = build_settings(
            &current(),
            &dto(
                true,
                Some("public"),
                &[" 203.0.113.7 ", "", "198.51.100.0/24"],
                &[" Cirrus.Example.COM "],
                None,
            ),
            None,
        )
        .unwrap();
        assert!(next.enabled);
        assert_eq!(next.listen, RemoteListen::Public);
        assert_eq!(next.allowed_ips, ["203.0.113.7", "198.51.100.0/24"]);
        assert_eq!(next.allowed_hosts, ["cirrus.example.com"]);
        assert_eq!(next.password_hash, "$argon2id$old");
    }

    #[test]
    fn listen_omitted_keeps_current() {
        // listen 省略 = 沿用当前值（公网）；白名单是整体替换语义，
        // 需要在请求体里带上（这里带同一项，保持校验通过）。
        let next = build_settings(
            &RemoteSettings {
                listen: RemoteListen::Public,
                allowed_ips: vec!["10.0.0.1".to_string()],
                ..current()
            },
            &dto(true, None, &["10.0.0.1"], &[], None),
            None,
        )
        .unwrap();
        assert_eq!(next.listen, RemoteListen::Public);
        assert_eq!(next.allowed_ips, ["10.0.0.1"]);
    }

    #[test]
    fn rejects_invalid_listen() {
        let err = build_settings(&current(), &dto(true, Some("world"), &[], &[], None), None)
            .unwrap_err();
        assert!(err.message.contains("listen"), "实际消息：{}", err.message);
    }

    #[test]
    fn password_rules() {
        // 省略 / null / 空串 = 不改。
        let next = build_settings(&current(), &dto(true, None, &[], &[], Some("")), None).unwrap();
        assert_eq!(next.password_hash, "$argon2id$old");
        // 非空 = 新密码（哈希由调用方传入）。
        let next = build_settings(
            &current(),
            &dto(true, None, &[], &[], None),
            Some("$argon2id$new"),
        )
        .unwrap();
        assert_eq!(next.password_hash, "$argon2id$new");
    }

    #[test]
    fn rejects_invalid_ip_entries() {
        for bad in ["999.1.1.1", "10.0.0.0/33", "abc", "10.0.0.1/x"] {
            let err =
                build_settings(&current(), &dto(true, None, &[bad], &[], None), None).unwrap_err();
            assert!(
                err.message.contains("IP"),
                "条目 {bad} 应被拒绝，实际消息：{}",
                err.message
            );
        }
    }

    #[test]
    fn rejects_invalid_host_entries() {
        for bad in [
            "https://x.example",
            "x.example:8443",
            "a b.example",
            "x.example/",
        ] {
            let err =
                build_settings(&current(), &dto(true, None, &[], &[bad], None), None).unwrap_err();
            assert!(
                err.message.contains("主机名"),
                "条目 {bad} 应被拒绝，实际消息：{}",
                err.message
            );
        }
    }

    #[test]
    fn rejects_lists_beyond_capacity() {
        let ips: Vec<String> = (0..=MAX_LIST_ENTRIES)
            .map(|i| format!("10.0.0.{i}"))
            .collect();
        let dto = RemoteSettingsDto {
            enabled: true,
            listen: None,
            allowed_ips: ips,
            allowed_hosts: vec![],
            password: None,
        };
        let err = build_settings(&current(), &dto, None).unwrap_err();
        assert!(err.message.contains("IP"), "实际消息：{}", err.message);

        let hosts: Vec<String> = (0..=MAX_LIST_ENTRIES)
            .map(|i| format!("h{i}.example.com"))
            .collect();
        let dto = RemoteSettingsDto {
            enabled: true,
            listen: None,
            allowed_ips: vec![],
            allowed_hosts: hosts,
            password: None,
        };
        let err = build_settings(&current(), &dto, None).unwrap_err();
        assert!(err.message.contains("主机名"), "实际消息：{}", err.message);
    }

    #[test]
    fn rejects_enable_without_password() {
        // 从未设置过密码，本次也没提供。
        let fresh = RemoteSettings::default();
        let err = build_settings(&fresh, &dto(true, None, &[], &[], None), None).unwrap_err();
        assert!(err.message.contains("密码"), "实际消息：{}", err.message);
    }

    #[test]
    fn rejects_public_listen_without_whitelist() {
        let err = build_settings(&current(), &dto(true, Some("public"), &[], &[], None), None)
            .unwrap_err();
        assert!(err.message.contains("白名单"), "实际消息：{}", err.message);
        // 有一项 IP 或域名即可。
        build_settings(
            &current(),
            &dto(true, Some("public"), &["10.0.0.1"], &[], None),
            None,
        )
        .unwrap();
        build_settings(
            &current(),
            &dto(true, Some("public"), &[], &["a.example.com"], None),
            None,
        )
        .unwrap();
        // loopback 监听不要求白名单（本机仍可用）。
        build_settings(
            &current(),
            &dto(true, Some("loopback"), &[], &[], None),
            None,
        )
        .unwrap();
    }

    #[test]
    fn allows_disable_without_credentials() {
        let fresh = RemoteSettings::default();
        let next = build_settings(&fresh, &dto(false, None, &[], &[], None), None).unwrap();
        assert!(!next.enabled);
    }

    // ---- 有效监听地址的换算 ----

    #[test]
    fn listen_host_conversion() {
        assert_eq!(
            RemoteSettings::default().listen_host().to_string(),
            "127.0.0.1"
        );
        let loopback = RemoteSettings {
            enabled: true,
            listen: RemoteListen::Loopback,
            ..RemoteSettings::default()
        };
        assert_eq!(loopback.listen_host().to_string(), "127.0.0.1");
        let public = RemoteSettings {
            enabled: true,
            listen: RemoteListen::Public,
            ..RemoteSettings::default()
        };
        assert_eq!(public.listen_host().to_string(), "0.0.0.0");
        // 未开启时即使 listen = public 也仍回环。
        let public_disabled = RemoteSettings {
            enabled: false,
            listen: RemoteListen::Public,
            ..RemoteSettings::default()
        };
        assert_eq!(public_disabled.listen_host().to_string(), "127.0.0.1");
    }

    // ---- 响应体 ----

    #[test]
    fn json_exposes_password_set_only() {
        let value = remote_json(&current());
        assert_eq!(value["password_set"], json!(true));
        assert!(value.get("password_hash").is_none());
        let value = remote_json(&RemoteSettings::default());
        assert_eq!(value["password_set"], json!(false));
        assert_eq!(value["listen"], json!("loopback"));
    }
}
