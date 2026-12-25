//! cloud139 传输进度桥接。
//!
//! 库会为每个传输文件通过工厂请求一个独立的进度对象；这里把每个
//! 文件的字节增量聚合到所属任务上，并按 ≥250ms 的间隔节流广播 SSE。
//! 重试场景（分片回退、断流重下）通过 `reset`/`set_position` 扣减或
//! 覆盖任务级计数，保证不虚报。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cloud139::progress::TransferProgress;

use crate::core::state::AppState;
use crate::core::transfer::Transfer;

/// 绑定单个传输文件的任务级进度实现。
pub struct FileProgress {
    state: Arc<AppState>,
    transfer: Arc<Transfer>,
    /// 本文件已上报的字节数（增量/回退扣减的依据）。
    pos: AtomicU64,
    confirmed_pos: AtomicU64,
    /// 本文件的预期大小（由工厂入参和 `set_length` 维护）。
    expected: AtomicU64,
}

impl FileProgress {
    /// `expected` 以工厂给的文件大小起步：任务总量已在 `make_progress` 里按它累计过，
    /// 库随后调 `set_length` 报同一个大小时差值为 0——从 0 起步会让总量翻倍、完成时停在 50%。
    pub fn new(state: Arc<AppState>, transfer: Arc<Transfer>, expected: u64) -> Self {
        Self {
            state,
            transfer,
            pos: AtomicU64::new(0),
            confirmed_pos: AtomicU64::new(0),
            expected: AtomicU64::new(expected),
        }
    }

    fn notify(&self, force: bool) {
        self.state.emit_transfer(&self.transfer, force);
    }
}

impl TransferProgress for FileProgress {
    /// 重新开始本次尝试：把本文件已上报的字节从任务计数中扣回。
    fn reset(&self) {
        let dropped = self.pos.swap(0, Ordering::Relaxed);
        self.transfer.add_processed(-(dropped as i64));
        let dropped = self.confirmed_pos.swap(0, Ordering::Relaxed);
        self.transfer.add_confirmed(-(dropped as i64));
        self.notify(false);
    }

    /// 精化本文件大小：按差值修正任务总量（库重试时会重复调用同值）。
    fn set_length(&self, bytes: u64) {
        let old = self.expected.swap(bytes, Ordering::Relaxed);
        self.transfer.add_total(bytes as i64 - old as i64);
        self.notify(false);
    }

    fn start(&self) {}

    fn inc(&self, bytes: u64) {
        self.pos.fetch_add(bytes, Ordering::Relaxed);
        self.transfer.add_processed(bytes as i64);
        self.notify(false);
    }

    /// 回退/跳转到指定位置（如重试分片前回到分片起点）。
    fn set_position(&self, bytes: u64) {
        let old = self.pos.swap(bytes, Ordering::Relaxed);
        self.transfer.add_processed(bytes as i64 - old as i64);
        self.notify(false);
    }

    fn confirm(&self, bytes: u64) {
        self.confirmed_pos.fetch_add(bytes, Ordering::Relaxed);
        self.transfer.add_confirmed(bytes as i64);
        self.notify(false);
    }

    /// 单文件完成：补齐差额，保证 processed 逼近 total。
    fn finish(&self) {
        let expected = self.expected.load(Ordering::Relaxed);
        let old = self.pos.swap(expected, Ordering::Relaxed);
        self.transfer.add_processed(expected as i64 - old as i64);
        self.notify(true);
    }

    /// 单文件失败：不改任务状态（目录上传会继续其余文件），立即广播一次。
    fn fail(&self) {
        self.notify(true);
    }
}
