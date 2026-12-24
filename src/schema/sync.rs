//! `sync` 域的接口形态（请求 / 响应）。

use cloud139::sync::ChangeKind;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EndpointKindRequest {
    Local,
    Cloud,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct EndpointRequest {
    #[serde(rename = "type")]
    pub kind: EndpointKindRequest,
    /// 本机目录或云端目录的路径（按 `type`）。
    pub path: String,
}

/// 同步选项（`SyncPlanRequest.options`），全部可省略。
#[derive(Deserialize, Default, schemars::JsonSchema)]
#[serde(default)]
pub struct SyncOptionsRequest {
    /// 连子目录一起同步；缺省 false。
    pub recursive: bool,
    /// 不同步的相对路径模式（如 `*.tmp`）。
    pub exclude: Vec<String>,
    /// 执行这份计划时只列出动作、不实际传输；缺省 false。
    pub dry_run: bool,
    /// 同时传输的文件数（1 ~ 32）；省略按 32，启用 `verify` 时固定为 1。
    pub jobs: Option<usize>,
    /// 删除目标端里来源端没有的条目；缺省 false。
    pub delete: bool,
    /// 比对并修复目标端的文件内容，仅支持本地 → 云端；缺省 false。
    pub verify: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SyncPlanRequest {
    pub source: EndpointRequest,
    pub dest: EndpointRequest,
    #[serde(default)]
    pub options: SyncOptionsRequest,
}

/// 同步动作计划传输的原因（`new` / `changed` / `verify`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SyncChange {
    /// 目标端缺少该文件。
    New,
    /// 文件大小或修改时间有差异。
    Changed,
    /// 需要校验内容。
    Verify,
}

impl From<ChangeKind> for SyncChange {
    fn from(change: ChangeKind) -> Self {
        match change {
            ChangeKind::New => Self::New,
            ChangeKind::Verify => Self::Verify,
            // ChangeKind 标了 non_exhaustive，跨 crate 匹配要留兜底：其余一律按 changed 处理。
            _ => Self::Changed,
        }
    }
}

/// 同步动作作用的一端（`local` / `cloud`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SyncTarget {
    /// 本地文件系统。
    Local,
    /// 云端个人空间。
    Cloud,
}

impl From<cloud139::sync::SyncTarget> for SyncTarget {
    fn from(target: cloud139::sync::SyncTarget) -> Self {
        match target {
            cloud139::sync::SyncTarget::Local => Self::Local,
            cloud139::sync::SyncTarget::Cloud => Self::Cloud,
        }
    }
}

/// 同步计划里的一条动作（`POST /api/sync/plan`、`POST /api/sync/tasks/{id}/preview`
/// 响应 `actions` 的元素，`action` 字段判别类型）。
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SyncPlanAction {
    /// 上传本地文件到云端。
    Upload {
        /// 相对同步根目录的路径。
        path: String,
        /// 源文件字节数。
        size: u64,
        /// 计划传输的原因。
        change: SyncChange,
    },
    /// 从云端下载文件到本地。
    Download {
        /// 相对同步根目录的路径。
        path: String,
        /// 源文件字节数。
        size: u64,
        /// 计划传输的原因。
        change: SyncChange,
    },
    /// 创建目录。
    CreateDir {
        /// 相对同步根目录的路径。
        path: String,
        /// 在哪一端创建。
        target: SyncTarget,
    },
    /// 删除目标端的多余条目。
    Delete {
        /// 相对同步根目录的路径。
        path: String,
        /// 删除哪一端的条目。
        target: SyncTarget,
    },
    /// 无需更改。
    Skip {
        /// 相对同步根目录的路径。
        path: String,
    },
    /// 两侧条目冲突，无法自动处理。
    Conflict {
        /// 相对同步根目录的路径。
        path: String,
        /// 冲突说明。
        reason: String,
    },
    /// 未知动作（库新增本端不认识的变体时的兜底）。
    Unknown,
}

impl From<&cloud139::sync::SyncAction> for SyncPlanAction {
    fn from(action: &cloud139::sync::SyncAction) -> Self {
        use cloud139::sync::SyncAction as A;
        match action {
            A::Upload {
                rel_path,
                size,
                change,
                ..
            } => Self::Upload {
                path: rel_path.clone(),
                size: *size,
                change: SyncChange::from(*change),
            },
            A::Download {
                rel_path,
                size,
                change,
                ..
            } => Self::Download {
                path: rel_path.clone(),
                size: *size,
                change: SyncChange::from(*change),
            },
            A::CreateDir {
                rel_path, target, ..
            } => Self::CreateDir {
                path: rel_path.clone(),
                target: SyncTarget::from(*target),
            },
            A::Delete {
                rel_path, target, ..
            } => Self::Delete {
                path: rel_path.clone(),
                target: SyncTarget::from(*target),
            },
            // SyncAction 的变体标了 non_exhaustive，解构一律带 `..` 留出扩展字段。
            A::Skip { rel_path, .. } => Self::Skip {
                path: rel_path.clone(),
            },
            A::Conflict {
                rel_path, reason, ..
            } => Self::Conflict {
                path: rel_path.clone(),
                reason: reason.to_string(),
            },
            // 变体标了 non_exhaustive，跨 crate 匹配要留兜底。
            _ => Self::Unknown,
        }
    }
}

/// `POST /api/sync/plan`、`POST /api/sync/tasks/{id}/preview` 的响应：同步计划。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SyncPlan {
    /// 交给 `POST /api/sync/execute`（或 `POST /api/sync/tasks/{id}/execute`）执行的计划 id。
    pub plan_id: String,
    /// 计划包含的动作。
    pub actions: Vec<SyncPlanAction>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SyncExecuteRequest {
    pub plan_id: String,
}
