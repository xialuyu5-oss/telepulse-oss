//! `ffi-bridge`: 面向原生独立桌面端 (`telepulse-desktop`) 与移动端 Flutter 的统一核心门面。

use core_bus::{CoalescingEventHub, EngineEvent, TaskCancellationRegistry};
use core_memory::{BoundedSlabPool, MemoryPressureLevel, MemoryTelemetry};
use core_ports::{
    AuthState, ChatMediaDiscoveryPort, ClientFormFactor, MediaDescriptor, MediaDiscoveryFilter,
    MediaId, MediaResolverPort, PortError, RequestContext,
};
use core_stream_bridge::LocalLoopbackBridge;
use core_telegram::TelegramMediaAdapter;
pub use core_telegram::{
    build_video_title_and_filename, format_title_stem_with_ellipsis, render_qr_rgba,
    split_known_video_ext, BackendRunMode, JoinedChatSummary, SavedConnectionConfig,
    TelegramConfig, MAX_DISPLAY_TITLE_CHARS, MAX_TITLE_STEM_CHARS,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeSnapshot {
    pub backend_mode: BackendRunMode,
    pub auth_state: AuthState,
    pub loopback_bridge_addr: String,
    pub memory: MemoryTelemetry,
    pub items: Vec<MediaDescriptor>,
}

#[derive(Clone)]
pub struct TelePulseRuntime {
    slab_pool: BoundedSlabPool,
    event_hub: CoalescingEventHub,
    cancel_registry: TaskCancellationRegistry,
    delete_flags: Arc<Mutex<HashMap<MediaId, Arc<AtomicBool>>>>,
    telegram: Arc<TelegramMediaAdapter>,
    bridge: LocalLoopbackBridge,
}

impl TelePulseRuntime {
    pub async fn bootstrap(
        form_factor: ClientFormFactor,
        tg_config: TelegramConfig,
    ) -> Result<Self, String> {
        let slab_pool = BoundedSlabPool::for_form_factor(form_factor);
        let event_hub = CoalescingEventHub::new(128, Duration::from_millis(16));
        let cancel_registry = TaskCancellationRegistry::default();

        let telegram = Arc::new(TelegramMediaAdapter::new(
            tg_config,
            slab_pool.clone(),
            event_hub.clone(),
        ));

        let bridge = LocalLoopbackBridge::spawn(telegram.clone()).await?;
        let bridge_clone = bridge.clone();
        telegram.bind_loopback_url_builder(move |media_id| bridge_clone.stream_url_for(media_id));

        let tg_restore = telegram.clone();
        tokio::spawn(async move {
            let _ = tg_restore.restore_saved_session().await;
        });

        Ok(Self {
            slab_pool,
            event_hub,
            cancel_registry,
            delete_flags: Arc::new(Mutex::new(HashMap::new())),
            telegram,
            bridge,
        })
    }

    pub async fn snapshot(&self) -> RuntimeSnapshot {
        RuntimeSnapshot {
            backend_mode: self.telegram.run_mode().await,
            auth_state: self.telegram.auth_state(),
            loopback_bridge_addr: self.bridge.local_addr().to_string(),
            memory: self.slab_pool.telemetry(),
            items: self.telegram.list_cached_descriptors(),
        }
    }

    pub fn auth_state_now(&self) -> AuthState {
        self.telegram.auth_state()
    }

    pub fn memory_now(&self) -> MemoryTelemetry {
        self.slab_pool.telemetry()
    }

    pub fn items_now(&self) -> Vec<MediaDescriptor> {
        self.telegram.list_cached_descriptors()
    }

    pub fn load_saved_config(&self) -> Option<SavedConnectionConfig> {
        self.telegram.load_saved_config()
    }

    pub fn bridge_addr(&self) -> SocketAddr {
        self.bridge.local_addr()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<EngineEvent> {
        self.event_hub.subscribe()
    }

    // --- 下载并发队列与多线程控制 ---
    pub fn set_download_concurrency(&self, max_tasks: usize, workers_per_task: usize) {
        self.telegram
            .set_download_concurrency(max_tasks, workers_per_task);
    }

    pub fn download_concurrency(&self) -> (usize, usize) {
        self.telegram.download_concurrency()
    }

    pub async fn fetch_media_thumbnail_bytes(
        &self,
        media_id: &MediaId,
    ) -> Result<Option<Vec<u8>>, PortError> {
        self.telegram.fetch_thumbnail_bytes(media_id).await
    }

    // --- 真实 Telegram MTProto 连接与登录 ---
    pub async fn connect_telegram(&self, cfg: SavedConnectionConfig) -> Result<AuthState, String> {
        self.telegram.connect_telegram(cfg).await
    }

    pub async fn export_or_poll_qr_login(&self) -> Result<AuthState, String> {
        self.telegram.export_or_poll_qr().await
    }

    pub async fn send_phone_code(&self, phone: &str) -> Result<AuthState, String> {
        self.telegram.send_phone_code(phone).await
    }

    pub async fn verify_phone_code(&self, code: &str) -> Result<AuthState, String> {
        self.telegram.verify_phone_code(code).await
    }

    pub async fn verify_2fa_password(&self, password: &str) -> Result<AuthState, String> {
        self.telegram.verify_2fa_password(password).await
    }

    pub async fn logout(&self) -> AuthState {
        self.telegram.logout_async().await
    }

    // --- 链接解析与断点续传队列控制 ---
    pub async fn resolve_telegram_link(
        &self,
        raw_url: &str,
        form_factor: ClientFormFactor,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        let ctx = RequestContext {
            form_factor,
            prefer_album_expansion: true,
        };
        self.telegram.resolve(raw_url, &ctx).await
    }

    /// 入队或从断点恢复多线程下载
    pub async fn download_video_to_disk(&self, media_id: MediaId) -> Result<PathBuf, PortError> {
        self.download_video_to_disk_custom(media_id, None, None).await
    }

    /// 入队下载并应用自定义归档目录/命名规则
    pub async fn download_video_to_disk_custom(
        &self,
        media_id: MediaId,
        custom_out_dir: Option<PathBuf>,
        custom_file_name: Option<String>,
    ) -> Result<PathBuf, PortError> {
        let (gen_id, token) = self.cancel_registry.register_scoped(media_id.clone());
        let delete_flag = Arc::new(AtomicBool::new(false));
        self.delete_flags
            .lock()
            .expect("delete_flags poisoned")
            .insert(media_id.clone(), delete_flag.clone());

        struct RuntimeDownloadCleanup<'a> {
            cancel_registry: &'a TaskCancellationRegistry,
            delete_flags: &'a Mutex<HashMap<MediaId, Arc<AtomicBool>>>,
            media_id: MediaId,
            gen_id: u64,
            delete_flag: Arc<AtomicBool>,
        }
        impl Drop for RuntimeDownloadCleanup<'_> {
            fn drop(&mut self) {
                self.cancel_registry
                    .unregister_scoped(&self.media_id, self.gen_id);
                if let Ok(mut flags) = self.delete_flags.lock() {
                    if flags
                        .get(&self.media_id)
                        .is_some_and(|existing| Arc::ptr_eq(existing, &self.delete_flag))
                    {
                        flags.remove(&self.media_id);
                    }
                }
            }
        }
        let _cleanup = RuntimeDownloadCleanup {
            cancel_registry: &self.cancel_registry,
            delete_flags: &self.delete_flags,
            media_id: media_id.clone(),
            gen_id,
            delete_flag: delete_flag.clone(),
        };

        let res = self
            .telegram
            .download_to_disk_custom(&media_id, custom_out_dir, custom_file_name, token, delete_flag)
            .await;
        if res.is_err() {
            self.event_hub.clear_pending_progress(&media_id);
        }
        res
    }

    pub async fn list_joined_chats(&self, limit: usize) -> Result<Vec<JoinedChatSummary>, PortError> {
        self.telegram.list_joined_chats(limit).await
    }

    pub async fn scan_chat_videos(
        &self,
        chat_id: i64,
        limit: usize,
        min_size_bytes: u64,
        keyword: &str,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        self.telegram
            .scan_chat_videos(chat_id, limit, min_size_bytes, keyword)
            .await
    }

    /// 暂停下载并保留 `.part` 与 `.resume.json` 断点位图（后续点击继续即可秒级续传）
    pub fn pause_download(&self, media_id: &MediaId) {
        if let Some(flag) = self
            .delete_flags
            .lock()
            .expect("delete_flags poisoned")
            .get(media_id)
        {
            flag.store(false, Ordering::Relaxed);
        }
        self.cancel_registry.cancel(media_id);
    }

    /// 彻底取消下载任务并删除该任务绑定的 `.part` 与 `.resume.json` 临时文件
    pub fn cancel_and_purge_media(&self, media_id: &MediaId) -> usize {
        if let Some(flag) = self
            .delete_flags
            .lock()
            .expect("delete_flags poisoned")
            .get(media_id)
        {
            flag.store(true, Ordering::Relaxed);
        }
        self.cancel_registry.cancel(media_id);
        self.telegram.purge_partial_files_for(media_id);
        self.slab_pool.purge_media(media_id)
    }

    pub async fn discover_chat_videos(
        &self,
        tdlib_chat_id: i64,
        filter: MediaDiscoveryFilter,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        self.telegram
            .discover_in_authorized_chat(tdlib_chat_id, filter)
            .await
    }

    pub fn trim_memory(&self, level: MemoryPressureLevel) -> MemoryTelemetry {
        let freed = self.slab_pool.on_memory_pressure(level);
        let telemetry = self.slab_pool.telemetry();
        self.event_hub.emit_immediate(EngineEvent::MemoryTrimmed {
            freed_bytes: freed,
            telemetry: telemetry.clone(),
        });
        telemetry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn end_to_end_private_link_requires_login_then_exposes_loopback_stream() {
        let runtime = TelePulseRuntime::bootstrap(
            ClientFormFactor::DesktopMouse,
            TelegramConfig {
                data_dir: PathBuf::from("target/test_telepulse_data"),
                ..TelegramConfig::default()
            },
        )
        .await
        .unwrap();

        let err = runtime
            .resolve_telegram_link(
                "https://t.me/c/198273645/889",
                ClientFormFactor::DesktopMouse,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, PortError::AuthRequired(_)));

        let _ = runtime.telegram.set_mock_authorized_for_test();
        let resolved = runtime
            .resolve_telegram_link(
                "https://t.me/c/198273645/889",
                ClientFormFactor::DesktopMouse,
            )
            .await
            .unwrap();
        assert_eq!(resolved.len(), 1);
        assert!(resolved[0]
            .loopback_stream_url
            .as_deref()
            .unwrap()
            .starts_with("http://127.0.0.1:"));
    }
}
