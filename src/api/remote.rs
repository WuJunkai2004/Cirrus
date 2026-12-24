//! 远程访问设置的读写（`GET` / `PUT /api/system/remote`）：校验、持久化、在线重绑。

use std::net::IpAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use crate::config::{AppSettings, RemoteSettings};
use crate::error::{ApiError, ApiResult};
use crate::remote;
use crate::state::AppState;
use crate::{RebindRequest, effective_listen_host, no_public_listen};

/// 白名单条数上限：单条就够了大多数场景，64 条是防御性的宽松上限。
const MAX_LIST_ENTRIES: usize = 64;

/// `GET` / `PUT /api/system/remote` 的响应：当前设置（不回密码本身，只回
/// 是否已设置）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RemoteStatus {
    pub enabled: bool,
    pub allowed_ips: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub password_set: bool,
}

impl From<&RemoteSettings> for RemoteStatus {
    fn from(settings: &RemoteSettings) -> Self {
        Self {
            enabled: settings.enabled,
            allowed_ips: settings.allowed_ips.clone(),
            allowed_hosts: settings.allowed_hosts.clone(),
            password_set: settings.has_password(),
        }
    }
}

/// `GET /api/system/remote`：当前设置（不回密码本身，只回是否已设置）。
pub async fn get(State(state): State<Arc<AppState>>) -> ApiResult<Json<RemoteStatus>> {
    let snapshot = state.remote.snapshot();
    Ok(Json(RemoteStatus::from(snapshot.as_ref())))
}

/// `PUT /api/system/remote` 的请求体。**整份替换**：省略 `enabled` 就是关闭、省略
/// 白名单就是清空，所以要改就四项一起发。
///
/// `password` 是例外：省略 / null / 空串 = 不改密码；非空 = 设置新密码。
/// 两道开关合成一道后，请求体里多出来的旧字段 `listen` 由 serde 忽略。
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct RemoteSettingsRequest {
    /// 允许远程连接；开启要求已设置密码且白名单非空。
    pub enabled: bool,
    /// 允许连接的来源：单个 IP 地址或 CIDR（如 `192.168.1.0/24`）。
    pub allowed_ips: Vec<String>,
    /// 允许连接的域名（经反向代理 / 穿透时用，请求的 Host 必须在表里）。
    pub allowed_hosts: Vec<String>,
    /// 新密码；省略 / null / 空串 = 不改。
    pub password: Option<String>,
}

/// `PUT /api/system/remote`：更新设置并立即生效。
///
/// IP / 域名白名单与密码的变更即时生效（分类与认证读当前快照）；
/// 有效监听地址变化时在线重绑主监听，不重启进程。
pub async fn put(
    State(state): State<Arc<AppState>>,
    Json(dto): Json<RemoteSettingsRequest>,
) -> ApiResult<Json<RemoteStatus>> {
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
    Ok(Json(RemoteStatus::from(&next)))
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

/// 本模块进接口契约的类型；汇总与生成见 `api::contract`。
#[cfg(test)]
pub(crate) fn collect_contract(c: &mut crate::api::contract::Contract) {
    // GET /api/system/remote：当前设置（GET 与 PUT 的响应同形）
    c.response::<RemoteStatus>("GET /api/system/remote");
    // PUT /api/system/remote：请求体所有字段都可省略
    c.request::<RemoteSettingsRequest>("PUT /api/system/remote");
    c.response::<RemoteStatus>("PUT /api/system/remote");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dto(
        enabled: bool,
        ips: &[&str],
        hosts: &[&str],
        password: Option<&str>,
    ) -> RemoteSettingsRequest {
        RemoteSettingsRequest {
            enabled,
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
                &[" 203.0.113.7 ", "", "198.51.100.0/24"],
                &[" Cirrus.Example.COM "],
                None,
            ),
            None,
        )
        .unwrap();
        assert!(next.enabled);
        assert_eq!(next.allowed_ips, ["203.0.113.7", "198.51.100.0/24"]);
        assert_eq!(next.allowed_hosts, ["cirrus.example.com"]);
        assert_eq!(next.password_hash, "$argon2id$old");
    }

    /// 请求体里多出来的旧字段 `listen`（两道开关时代的遗留）由 serde 忽略，
    /// 解析照常成功。
    #[test]
    fn dto_ignores_extra_listen_field() {
        let dto: RemoteSettingsRequest = serde_json::from_str(
            r#"{"enabled": true, "listen": "public", "allowed_ips": ["10.0.0.1"], "allowed_hosts": [], "password": null}"#,
        )
        .expect("解析");
        assert!(dto.enabled);
        assert_eq!(dto.allowed_ips, ["10.0.0.1"]);
    }

    #[test]
    fn password_rules() {
        // 省略 / null / 空串 = 不改。
        let next =
            build_settings(&current(), &dto(true, &["10.0.0.1"], &[], Some("")), None).unwrap();
        assert_eq!(next.password_hash, "$argon2id$old");
        // 非空 = 新密码（哈希由调用方传入）。
        let next = build_settings(
            &current(),
            &dto(true, &["10.0.0.1"], &[], None),
            Some("$argon2id$new"),
        )
        .unwrap();
        assert_eq!(next.password_hash, "$argon2id$new");
    }

    #[test]
    fn rejects_invalid_ip_entries() {
        for bad in ["999.1.1.1", "10.0.0.0/33", "abc", "10.0.0.1/x"] {
            let err = build_settings(&current(), &dto(true, &[bad], &[], None), None).unwrap_err();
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
            let err = build_settings(&current(), &dto(true, &[], &[bad], None), None).unwrap_err();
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
        let dto = RemoteSettingsRequest {
            enabled: true,
            allowed_ips: ips,
            allowed_hosts: vec![],
            password: None,
        };
        let err = build_settings(&current(), &dto, None).unwrap_err();
        assert!(err.message.contains("IP"), "实际消息：{}", err.message);

        let hosts: Vec<String> = (0..=MAX_LIST_ENTRIES)
            .map(|i| format!("h{i}.example.com"))
            .collect();
        let dto = RemoteSettingsRequest {
            enabled: true,
            allowed_ips: vec![],
            allowed_hosts: hosts,
            password: None,
        };
        let err = build_settings(&current(), &dto, None).unwrap_err();
        assert!(err.message.contains("主机名"), "实际消息：{}", err.message);
    }

    /// 开启时的两条校验先密码后白名单：从未设置过密码（白名单也是空的），
    /// 报的是密码这条。
    #[test]
    fn rejects_enable_without_password() {
        let fresh = RemoteSettings::default();
        let err = build_settings(&fresh, &dto(true, &[], &[], None), None).unwrap_err();
        assert!(err.message.contains("密码"), "实际消息：{}", err.message);
    }

    /// 「白名单全空被拒」开启即校验：有密码但白名单全空，开启被拒；
    /// 有一项 IP 或域名即可。
    #[test]
    fn rejects_enable_without_whitelist() {
        let err = build_settings(&current(), &dto(true, &[], &[], None), None).unwrap_err();
        assert!(err.message.contains("白名单"), "实际消息：{}", err.message);
        build_settings(&current(), &dto(true, &["10.0.0.1"], &[], None), None).unwrap();
        build_settings(&current(), &dto(true, &[], &["a.example.com"], None), None).unwrap();
    }

    /// 关闭时不做这两条校验：什么都没填也能保存关闭状态。
    #[test]
    fn allows_disable_without_credentials() {
        let fresh = RemoteSettings::default();
        let next = build_settings(&fresh, &dto(false, &[], &[], None), None).unwrap();
        assert!(!next.enabled);
    }

    // ---- 响应体 ----

    /// 响应体的键名锁死（旧 `json!` 形态，各字段样本值互不相同）。
    #[test]
    fn remote_status_shape_is_locked() {
        let status = RemoteStatus {
            enabled: true,
            allowed_ips: vec!["203.0.113.7".to_string()],
            allowed_hosts: vec!["cirrus.example.com".to_string()],
            password_set: false,
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            json!({
                "enabled": true,
                "allowed_ips": ["203.0.113.7"],
                "allowed_hosts": ["cirrus.example.com"],
                "password_set": false,
            })
        );
    }

    #[test]
    fn json_exposes_password_set_only() {
        let value = serde_json::to_value(RemoteStatus::from(&current())).unwrap();
        assert_eq!(value["password_set"], json!(true));
        assert!(value.get("password_hash").is_none());
        let value = serde_json::to_value(RemoteStatus::from(&RemoteSettings::default())).unwrap();
        assert_eq!(value["password_set"], json!(false));
        // 两道开关合成一道后，响应体不再有 listen。
        assert!(value.get("listen").is_none());
    }
}
