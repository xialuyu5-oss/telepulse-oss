//! `core-bus`: CQRS 有界背压命令通道、任务取消注册表与 60Hz 节流聚合事件中心 (`CoalescingEventHub`)。
//!
//! 解决高频 MTProto 分片进度更新冲垮跨端 FFI 桥与 UI 主线程的问题。

use core_memory::{MemoryPressureLevel, MemoryTelemetry};
use core_ports::{AuthState, ClientFormFactor, MediaDescriptor, MediaId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, Notify};
use tokio_util::sync::CancellationToken;

/// UI 向核心引擎下发的控制指令（CQRS Command）
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum EngineCommand {
    RequestQrLogin,
    SubmitPhone { phone_number: String },
    SubmitCode { code: String },
    SubmitTwoFactorPassword { password: String },
    Logout,
    ResolveLink {
        raw_input: String,
        form_factor: ClientFormFactor,
    },
    SyncSavedMessages {
        limit: usize,
        form_factor: ClientFormFactor,
    },
    CancelMediaTask {
        media_id: MediaId,
    },
    TrimMemory {
        level: MemoryPressureLevel,
    },
}

impl fmt::Debug for EngineCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RequestQrLogin => f.write_str("RequestQrLogin"),
            Self::SubmitPhone { .. } => f
                .debug_struct("SubmitPhone")
                .field("phone_number", &"[REDACTED]")
                .finish(),
            Self::SubmitCode { .. } => f
                .debug_struct("SubmitCode")
                .field("code", &"[REDACTED]")
                .finish(),
            Self::SubmitTwoFactorPassword { .. } => f
                .debug_struct("SubmitTwoFactorPassword")
                .field("password", &"[REDACTED]")
                .finish(),
            Self::Logout => f.write_str("Logout"),
            Self::ResolveLink {
                raw_input,
                form_factor,
            } => f
                .debug_struct("ResolveLink")
                .field("raw_input", raw_input)
                .field("form_factor", form_factor)
                .finish(),
            Self::SyncSavedMessages { limit, form_factor } => f
                .debug_struct("SyncSavedMessages")
                .field("limit", limit)
                .field("form_factor", form_factor)
                .finish(),
            Self::CancelMediaTask { media_id } => f
                .debug_struct("CancelMediaTask")
                .field("media_id", media_id)
                .finish(),
            Self::TrimMemory { level } => f
                .debug_struct("TrimMemory")
                .field("level", level)
                .finish(),
        }
    }
}

/// 下载队列任务阶段状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DownloadPhase {
    Queued,
    #[default]
    Downloading,
    Paused,
    Completed,
}

/// 分片传输与缓冲高频快照
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferProgress {
    pub media_id: MediaId,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    #[serde(default)]
    pub phase: DownloadPhase,
    #[serde(default)]
    pub active_workers: u8,
}

/// 核心引擎推送至 UI 层的领域事件（CQRS Event）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EngineEvent {
    AuthStateChanged { state: AuthState },
    MediaResolved { items: Vec<MediaDescriptor> },
    ProgressBatch { updates: Vec<TransferProgress> },
    MemoryTrimmed {
        freed_bytes: usize,
        telemetry: MemoryTelemetry,
    },
    ErrorOccurred {
        code: String,
        message: String,
    },
}

/// 有界命令发送端（默认容量 64，自带异步背压）
#[derive(Clone)]
pub struct CommandBus {
    tx: mpsc::Sender<EngineCommand>,
}

impl CommandBus {
    pub fn new(capacity: usize) -> (Self, mpsc::Receiver<EngineCommand>) {
        let (tx, rx) = mpsc::channel(capacity.max(8));
        (Self { tx }, rx)
    }

    pub async fn dispatch(&self, cmd: EngineCommand) -> Result<(), String> {
        self.tx
            .send(cmd)
            .await
            .map_err(|_| "核心命令通道已关闭".to_string())
    }
}

struct CancelEntry {
    gen_id: u64,
    auth_epoch: u64,
    token: CancellationToken,
    delete_flag: Arc<AtomicBool>,
}

#[derive(Default)]
struct CancelRegistryState {
    min_auth_epoch: u64,
    cancel_epoch: u64,
    entries: HashMap<MediaId, CancelEntry>,
}

/// 按 `MediaId` 管理的协作式取消令牌与删除标志表（统一加锁，切换账号或取消下载时原子化中止）
#[derive(Clone, Default)]
pub struct TaskCancellationRegistry {
    state: Arc<Mutex<CancelRegistryState>>,
    next_gen: Arc<AtomicU64>,
}

impl TaskCancellationRegistry {
    pub fn register(&self, media_id: MediaId) -> CancellationToken {
        let (_, tok) = self.register_scoped(media_id);
        tok
    }

    pub fn register_scoped(&self, media_id: MediaId) -> (u64, CancellationToken) {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        if let Some(prev) = guard.entries.remove(&media_id) {
            prev.token.cancel();
        }
        let gen_id = self.next_gen.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        let token = CancellationToken::new();
        let entry = CancelEntry {
            gen_id,
            auth_epoch: guard.min_auth_epoch,
            token: token.clone(),
            delete_flag: Arc::new(AtomicBool::new(false)),
        };
        guard.entries.insert(media_id, entry);
        (gen_id, token)
    }

    pub fn unregister_scoped(&self, media_id: &MediaId, gen_id: u64) -> bool {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        if matches!(guard.entries.get(media_id), Some(e) if e.gen_id == gen_id) {
            guard.entries.remove(media_id);
            true
        } else {
            false
        }
    }

    /// 若 `gen_id` 仍为当前活跃任务，则在持锁期间同步执行清理回调，消除注销与重试注册之间的竞态窗口
    pub fn unregister_scoped_and_run_if_active<F>(
        &self,
        media_id: &MediaId,
        gen_id: u64,
        on_active: F,
    ) -> bool
    where
        F: FnOnce(),
    {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        if matches!(guard.entries.get(media_id), Some(e) if e.gen_id == gen_id) {
            on_active();
            guard.entries.remove(media_id);
            true
        } else {
            false
        }
    }

    pub fn is_latest_or_absent(&self, media_id: &MediaId, gen_id: u64) -> bool {
        let guard = self.state.lock().expect("cancel registry poisoned");
        guard.entries.get(media_id).is_none_or(|e| e.gen_id <= gen_id)
    }

    pub fn cancel(&self, media_id: &MediaId) -> bool {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        if let Some(entry) = guard.entries.remove(media_id) {
            entry.token.cancel();
            true
        } else {
            false
        }
    }

    pub fn cancel_with_delete_mode(&self, media_id: &MediaId, delete_partial: bool) -> bool {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        if let Some(entry) = guard.entries.remove(media_id) {
            entry.delete_flag.store(delete_partial, Ordering::SeqCst);
            entry.token.cancel();
            true
        } else {
            false
        }
    }

    pub fn current_epoch(&self) -> u64 {
        self.state.lock().expect("cancel registry poisoned").cancel_epoch
    }

    pub fn register_scoped_for_epoch(
        &self,
        media_id: MediaId,
        expected_epoch: u64,
    ) -> Option<(u64, CancellationToken)> {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        if guard.cancel_epoch != expected_epoch {
            return None;
        }
        if let Some(prev) = guard.entries.remove(&media_id) {
            prev.token.cancel();
        }
        let gen_id = self.next_gen.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        let token = CancellationToken::new();
        let entry = CancelEntry {
            gen_id,
            auth_epoch: guard.min_auth_epoch,
            token: token.clone(),
            delete_flag: Arc::new(AtomicBool::new(false)),
        };
        guard.entries.insert(media_id, entry);
        Some((gen_id, token))
    }

    /// 原子校验 `auth_epoch` 后统一注册取消令牌与删除标志，避免过期请求误取消新账号任务
    pub fn register_for_auth_epoch<F>(
        &self,
        media_id: MediaId,
        expected_auth_epoch: u64,
        current_auth_epoch_fn: F,
    ) -> Option<(u64, CancellationToken, Arc<AtomicBool>)>
    where
        F: FnOnce() -> u64,
    {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        let now_epoch = current_auth_epoch_fn();
        if now_epoch > guard.min_auth_epoch {
            guard.min_auth_epoch = now_epoch;
            guard.entries.retain(|_, e| {
                if e.auth_epoch < now_epoch {
                    e.token.cancel();
                    false
                } else {
                    true
                }
            });
        }
        if now_epoch != expected_auth_epoch || expected_auth_epoch < guard.min_auth_epoch {
            return None;
        }
        if let Some(prev) = guard.entries.remove(&media_id) {
            prev.token.cancel();
        }
        let gen_id = self.next_gen.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        let token = CancellationToken::new();
        let delete_flag = Arc::new(AtomicBool::new(false));
        guard.entries.insert(
            media_id,
            CancelEntry {
                gen_id,
                auth_epoch: expected_auth_epoch,
                token: token.clone(),
                delete_flag: Arc::clone(&delete_flag),
            },
        );
        Some((gen_id, token, delete_flag))
    }

    /// 仅取消低于 `min_valid_auth_epoch` 的旧账号任务，绝不误伤已按新账号代次注册的下载
    pub fn invalidate_below_auth_epoch(&self, min_valid_auth_epoch: u64) -> usize {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        if min_valid_auth_epoch > guard.min_auth_epoch {
            guard.min_auth_epoch = min_valid_auth_epoch;
        }
        guard.cancel_epoch = guard.cancel_epoch.saturating_add(1);
        let threshold = guard.min_auth_epoch;
        let before = guard.entries.len();
        guard.entries.retain(|_, e| {
            if e.auth_epoch < threshold {
                e.token.cancel();
                false
            } else {
                true
            }
        });
        before.saturating_sub(guard.entries.len())
    }

    pub fn cancel_all(&self) -> usize {
        let mut guard = self.state.lock().expect("cancel registry poisoned");
        guard.cancel_epoch = guard.cancel_epoch.saturating_add(1);
        let count = guard.entries.len();
        for (_, entry) in guard.entries.drain() {
            entry.token.cancel();
        }
        count
    }

    #[cfg(test)]
    pub fn active_len(&self) -> usize {
        self.state.lock().expect("cancel registry poisoned").entries.len()
    }
}

struct HubTaskGuard(tokio::task::AbortHandle);

impl Drop for HubTaskGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct DirtyProgressState {
    epoch: u64,
    items: HashMap<MediaId, (u64, TransferProgress)>,
}

/// 60Hz 节流合并事件总线：关键状态即时广播，高频进度脏数据按代次合并后批量投递
#[derive(Clone)]
pub struct CoalescingEventHub {
    tx: broadcast::Sender<EngineEvent>,
    dirty_progress: Arc<Mutex<DirtyProgressState>>,
    _task_guard: Arc<HubTaskGuard>,
}

impl CoalescingEventHub {
    pub fn new(channel_capacity: usize, flush_interval: Duration) -> Self {
        let (tx, _) = broadcast::channel(channel_capacity.max(32));
        let dirty_progress = Arc::new(Mutex::new(DirtyProgressState {
            epoch: 1,
            items: HashMap::new(),
        }));

        let tx_clone = tx.clone();
        let dirty_clone = dirty_progress.clone();
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(flush_interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                let mut guard = dirty_clone.lock().expect("dirty progress poisoned");
                if guard.items.is_empty() {
                    continue;
                }
                let batch_epoch = guard.epoch;
                let batch: Vec<TransferProgress> = guard
                    .items
                    .drain()
                    .filter_map(|(_, (ep, v))| if ep == batch_epoch { Some(v) } else { None })
                    .collect();
                if !batch.is_empty() {
                    let _ = tx_clone.send(EngineEvent::ProgressBatch { updates: batch });
                }
            }
        });

        Self {
            tx,
            dirty_progress,
            _task_guard: Arc::new(HubTaskGuard(handle.abort_handle())),
        }
    }

    /// 立即发布低频关键状态事件（登录变更、解析完成、告警等）
    pub fn emit_immediate(&self, event: EngineEvent) {
        let _ = self.tx.send(event);
    }

    pub fn current_progress_epoch(&self) -> u64 {
        self.dirty_progress
            .lock()
            .expect("dirty progress poisoned")
            .epoch
    }

    pub fn advance_epoch_and_clear_progress(&self) -> u64 {
        let mut guard = self
            .dirty_progress
            .lock()
            .expect("dirty progress poisoned");
        guard.epoch = guard.epoch.saturating_add(1);
        guard.items.clear();
        guard.epoch
    }

    /// 记录高频分片传输进度（O(1) 覆盖旧值，不阻塞拉流线程，等待下一帧统一刷新；保护同帧终态不被在途进度覆盖）
    pub fn record_progress(&self, progress: TransferProgress) {
        let mut guard = self
            .dirty_progress
            .lock()
            .expect("dirty progress poisoned");
        let cur_epoch = guard.epoch;
        if matches!(progress.phase, DownloadPhase::Queued | DownloadPhase::Downloading) {
            if let Some((ep, existing)) = guard.items.get(&progress.media_id) {
                if *ep == cur_epoch
                    && matches!(existing.phase, DownloadPhase::Paused | DownloadPhase::Completed)
                {
                    return;
                }
            }
        }
        guard
            .items
            .insert(progress.media_id.clone(), (cur_epoch, progress));
    }

    pub fn record_progress_for_epoch(&self, expected_epoch: u64, progress: TransferProgress) {
        let mut guard = self
            .dirty_progress
            .lock()
            .expect("dirty progress poisoned");
        if guard.epoch != expected_epoch {
            return;
        }
        if matches!(progress.phase, DownloadPhase::Queued | DownloadPhase::Downloading) {
            if let Some((ep, existing)) = guard.items.get(&progress.media_id) {
                if *ep == expected_epoch
                    && matches!(existing.phase, DownloadPhase::Paused | DownloadPhase::Completed)
                {
                    return;
                }
            }
        }
        guard
            .items
            .insert(progress.media_id.clone(), (expected_epoch, progress));
    }

    pub fn clear_pending_progress(&self, media_id: &MediaId) {
        if let Ok(mut guard) = self.dirty_progress.lock() {
            guard.items.remove(media_id);
        }
    }

    pub fn clear_pending_progress_for_epoch(&self, media_id: &MediaId, expected_epoch: u64) {
        if let Ok(mut guard) = self.dirty_progress.lock() {
            if guard.epoch == expected_epoch
                && guard
                    .items
                    .get(media_id)
                    .is_some_and(|(ep, _)| *ep == expected_epoch)
            {
                guard.items.remove(media_id);
            }
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.tx.subscribe()
    }
}

#[derive(Debug)]
struct PermitPoolState {
    limit: usize,
    active: usize,
}

/// 跨下载引擎共享的原子动态并发许可池（`core-telegram` 与 `telepulse-tauri` 共用，修复 P2 #3）。
///
/// 将 `active` 与 `limit` 收敛到单一互斥状态中：下调并发限额时与任务释放许可在同一次状态转移中严格串行，
/// 确保当前在途数降到新限额以下之前，任何等待任务都不可能抢占到新许可。
pub struct DynamicPermitPool {
    state: Arc<Mutex<PermitPoolState>>,
    notify: Arc<Notify>,
    min_limit: usize,
    max_limit: usize,
}

pub struct DynamicPermitGuard {
    state: Arc<Mutex<PermitPoolState>>,
    notify: Arc<Notify>,
}

impl Drop for DynamicPermitGuard {
    fn drop(&mut self) {
        let should_wake = {
            let mut g = self.state.lock().expect("permit pool state lock");
            g.active = g.active.saturating_sub(1);
            g.active < g.limit
        };
        if should_wake {
            self.notify.notify_one();
        }
    }
}

impl DynamicPermitPool {
    pub fn new(initial: usize, min_limit: usize, max_limit: usize) -> Self {
        let min_l = min_limit.max(1);
        let max_l = max_limit.max(min_l);
        let init = initial.clamp(min_l, max_l);
        Self {
            state: Arc::new(Mutex::new(PermitPoolState {
                limit: init,
                active: 0,
            })),
            notify: Arc::new(Notify::new()),
            min_limit: min_l,
            max_limit: max_l,
        }
    }

    pub fn set_limit(&self, desired: usize) {
        let target = desired.clamp(self.min_limit, self.max_limit);
        let wake_all = {
            let mut g = self.state.lock().expect("permit pool state lock");
            let prev = g.limit;
            g.limit = target;
            target > prev && g.active < target
        };
        if wake_all {
            self.notify.notify_waiters();
        }
    }

    pub fn current_limit(&self) -> usize {
        self.state.lock().expect("permit pool state lock").limit
    }

    pub fn active_count(&self) -> usize {
        self.state.lock().expect("permit pool state lock").active
    }

    pub async fn acquire(&self) -> DynamicPermitGuard {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            // 必须在读取/检查条件之前或持锁期间注册通知，避免唤醒丢失
            notified.as_mut().enable();
            {
                let mut g = self.state.lock().expect("permit pool state lock");
                if g.active < g.limit {
                    g.active += 1;
                    return DynamicPermitGuard {
                        state: Arc::clone(&self.state),
                        notify: Arc::clone(&self.notify),
                    };
                }
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dynamic_permit_pool_enforces_atomic_shrink_during_concurrent_release() {
        let pool = Arc::new(DynamicPermitPool::new(3, 1, 8));
        let p1 = pool.acquire().await;
        let p2 = pool.acquire().await;
        let p3 = pool.acquire().await;
        assert_eq!(pool.active_count(), 3);

        // 并发发起第 4 个等待者，同时把限额降到 1 并释放 p1（此时 active 仍为 2 >= 1，第 4 个绝不能被放行）
        let pool_w = Arc::clone(&pool);
        let waiter = tokio::spawn(async move { pool_w.acquire().await });
        tokio::task::yield_now().await;

        pool.set_limit(1);
        drop(p1);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(
            !waiter.is_finished(),
            "waiter must remain blocked while active(2) >= new limit(1)"
        );
        assert_eq!(pool.active_count(), 2);

        // 释放 p2（active=1，仍等于限额 1，继续阻塞）
        drop(p2);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(
            !waiter.is_finished(),
            "waiter must remain blocked while active(1) >= new limit(1)"
        );

        // 释放 p3（active=0 < 1），等待者立刻获得唯一许可
        drop(p3);
        let p4 = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("waiter should acquire after drain")
            .expect("join ok");
        assert_eq!(pool.active_count(), 1);
        drop(p4);
        assert_eq!(pool.active_count(), 0);
    }

    #[tokio::test]
    async fn coalesces_hundreds_of_progress_updates_into_single_frame_batch() {
        let hub = CoalescingEventHub::new(64, Duration::from_millis(20));
        let mut rx = hub.subscribe();
        let id = MediaId("tg:video_1".into());

        // 模拟 500 次密集 TDLib updateFile 进度回调
        for i in 1..=500 {
            hub.record_progress(TransferProgress {
                media_id: id.clone(),
                downloaded_bytes: i * 1024,
                total_bytes: 500 * 1024,
                speed_bps: 20_000_000,
                phase: DownloadPhase::Downloading,
                active_workers: 4,
            });
        }

        let evt = tokio::time::timeout(Duration::from_millis(120), rx.recv())
            .await
            .expect("timed out waiting for coalesced batch")
            .expect("broadcast closed");

        match evt {
            EngineEvent::ProgressBatch { updates } => {
                assert_eq!(updates.len(), 1);
                assert_eq!(updates[0].downloaded_bytes, 500 * 1024);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
