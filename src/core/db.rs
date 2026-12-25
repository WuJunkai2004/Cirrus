//! SQLite 状态库：持久化运行时状态（目前是同步任务运行历史）。
//!
//! 数据库位于 `<config_dir>/cirrus.db`。只存不适合写进 TOML 的历史 / 明细，
//! 配置（`config.toml`、`sync-tasks.toml`）仍是人可读的文件。
//!
//! 连接用 `Mutex` 串行化：写入只有每次同步运行收尾的一行，读取是打开历史
//! 弹窗时的小查询，阻塞时间可以忽略；不引入额外的异步连接池。

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, params};

use crate::schema::sync_tasks::{RunStatus, SyncRunFailure, SyncRunRecord};

/// 单个任务保留的历史条数上限（防止长期定时任务把库撑大）。
const MAX_RUNS_PER_TASK: u32 = 500;

pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    /// 打开 / 创建数据库并建表。
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        Self::from_connection(conn)
    }

    fn from_connection(conn: Connection) -> rusqlite::Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // WAL：读写不互相阻塞；单连接下也足够稳。
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS sync_runs (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id     TEXT    NOT NULL,
                task_name   TEXT    NOT NULL,
                direction   TEXT    NOT NULL,
                local_dir   TEXT    NOT NULL,
                cloud_dir   TEXT    NOT NULL,
                trigger     TEXT    NOT NULL,
                status      TEXT    NOT NULL,
                at          TEXT    NOT NULL,
                duration_ms INTEGER NOT NULL,
                message     TEXT,
                uploaded    INTEGER NOT NULL,
                downloaded  INTEGER NOT NULL,
                deleted     INTEGER NOT NULL,
                failed      INTEGER NOT NULL,
                skipped     INTEGER NOT NULL,
                failures    TEXT    NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_sync_runs_task_id
                ON sync_runs (task_id, id DESC);
            "#,
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// 追加一条同步运行记录，返回自增 id；同时裁掉该任务超出上限的旧记录。
    pub fn insert_sync_run(&self, run: &SyncRunRecord) -> rusqlite::Result<i64> {
        let failures = serde_json::to_string(&run.failures).unwrap_or_else(|_| "[]".into());
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sync_runs (
                task_id, task_name, direction, local_dir, cloud_dir, trigger, status,
                at, duration_ms, message, uploaded, downloaded, deleted, failed, skipped, failures
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                run.task_id,
                run.task_name,
                enum_text(&run.direction),
                run.local_dir,
                run.cloud_dir,
                enum_text(&run.trigger),
                enum_text(&run.status),
                run.at,
                i64::try_from(run.duration_ms).unwrap_or(i64::MAX),
                run.message,
                i64::try_from(run.uploaded).unwrap_or(i64::MAX),
                i64::try_from(run.downloaded).unwrap_or(i64::MAX),
                i64::try_from(run.deleted).unwrap_or(i64::MAX),
                i64::try_from(run.failed).unwrap_or(i64::MAX),
                i64::try_from(run.skipped).unwrap_or(i64::MAX),
                failures,
            ],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "DELETE FROM sync_runs
             WHERE task_id = ?1
               AND id NOT IN (
                   SELECT id FROM sync_runs WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2
               )",
            params![run.task_id, MAX_RUNS_PER_TASK],
        )?;
        Ok(id)
    }

    /// 列出某任务最近的运行记录（新 → 旧）。
    pub fn list_sync_runs(
        &self,
        task_id: &str,
        limit: u32,
    ) -> rusqlite::Result<Vec<SyncRunRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, task_name, direction, local_dir, cloud_dir, trigger,
                    status, at, duration_ms, message, uploaded, downloaded, deleted, failed,
                    skipped, failures
             FROM sync_runs WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![task_id, limit], map_row)?;
        rows.collect()
    }

    /// 某任务最近一次运行。
    pub fn latest_sync_run(&self, task_id: &str) -> rusqlite::Result<Option<SyncRunRecord>> {
        Ok(self.list_sync_runs(task_id, 1)?.into_iter().next())
    }

    #[cfg(test)]
    pub(crate) fn open_in_memory() -> rusqlite::Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }
}

fn u64_col(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<u64> {
    let value: i64 = row.get(column)?;
    u64::try_from(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SyncRunRecord> {
    let failures: String = row.get(16)?;
    let failures: Vec<SyncRunFailure> = serde_json::from_str(&failures).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(16, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(SyncRunRecord {
        id: row.get(0)?,
        task_id: row.get(1)?,
        task_name: row.get(2)?,
        direction: parse_enum(&row.get::<_, String>(3)?, 3)?,
        local_dir: row.get(4)?,
        cloud_dir: row.get(5)?,
        trigger: parse_enum(&row.get::<_, String>(6)?, 6)?,
        status: parse_enum(&row.get::<_, String>(7)?, 7)?,
        at: row.get(8)?,
        duration_ms: u64_col(row, 9)?,
        message: row.get(10)?,
        uploaded: u64_col(row, 11)?,
        downloaded: u64_col(row, 12)?,
        deleted: u64_col(row, 13)?,
        failed: u64_col(row, 14)?,
        skipped: u64_col(row, 15)?,
        failures,
    })
}

/// 枚举 → SQLite 文本（serde 的线上形态：小写）。
fn enum_text<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// SQLite 文本 → 枚举；不认识的字符串按数据损坏报错。
fn parse_enum<T: serde::de::DeserializeOwned>(text: &str, column: usize) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

/// `SyncRunRecord` 的摘要形态（加载任务时填 `last_run`）；最新一条是否失败
/// 用于恢复 `last_error`。
impl SyncRunRecord {
    pub fn summary(&self) -> crate::schema::sync_tasks::SyncRunSummary {
        crate::schema::sync_tasks::SyncRunSummary {
            at: self.at.clone(),
            trigger: self.trigger,
            status: self.status,
            message: self.message.clone(),
            uploaded: self.uploaded,
            downloaded: self.downloaded,
            deleted: self.deleted,
            failed: self.failed,
            skipped: self.skipped,
        }
    }

    pub fn is_failure(&self) -> bool {
        matches!(self.status, RunStatus::Partial | RunStatus::Failed)
    }
}

#[cfg(test)]
#[path = "../../test/core/db.rs"]
mod tests;
