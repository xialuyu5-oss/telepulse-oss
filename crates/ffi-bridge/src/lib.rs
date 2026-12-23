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
    split_known_video_ext, AuthSnapshot, BackendRunMode, JoinedChatSummary, SavedConnectionConfig,
    SavedTelegramAccount, TelegramConfig, MAX_DISPLAY_TITLE_CHARS, MAX_TITLE_STEM_CHARS,
};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::PathBuf;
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
    restore_warning: Arc<Mutex<Option<(String, String)>>>,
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

        let restore_warning: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let tg_restore = telegram.clone();
        let hub_restore = event_hub.clone();
        let warn_restore = restore_warning.clone();
        tokio::spawn(async move {
            let had_saved = tg_restore.load_saved_config().is_some()
                && !tg_restore.list_saved_accounts().is_empty();
            if tg_restore.restore_saved_session().await.is_none() && had_saved {
                let code = "SESSION_RESTORE_SKIPPED".to_string();
                let message = "未能自动恢复上次保存的 Telegram 会话，请在需要时重新连接".to_string();
                if let Ok(mut slot) = warn_restore.lock() {
                    *slot = Some((code.clone(), message.clone()));
                }
                hub_restore.emit_immediate(EngineEvent::ErrorOccurred { code, message });
            }
        });

        Ok(Self {
            slab_pool,
            event_hub,
            cancel_registry,
            restore_warning,
            telegram,
            bridge,
        })
    }

    pub async fn snapshot(&self) -> RuntimeSnapshot {
        let backend_mode = self.telegram.run_mode().await;
        let (auth_state, items) = self.telegram.consistent_auth_and_items();
        RuntimeSnapshot {
            backend_mode,
            auth_state,
            loopback_bridge_addr: self.bridge.local_addr().to_string(),
            memory: self.slab_pool.telemetry(),
            items,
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

    pub fn update_saved_download_dir(&self, download_dir: &str) -> Result<(), String> {
        if let Some(mut cfg) = self.telegram.load_saved_config() {
            cfg.download_dir = download_dir.to_string();
            self.telegram.save_config(&cfg)?;
        }
        Ok(())
    }

    pub fn list_saved_accounts(&self) -> Vec<SavedTelegramAccount> {
        self.telegram.list_saved_accounts()
    }

    pub fn active_home_dc(&self) -> u8 {
        self.telegram.active_home_dc()
    }

    pub fn auth_snapshot(&self) -> AuthSnapshot {
        self.telegram.auth_snapshot()
    }

    pub fn bridge_addr(&self) -> SocketAddr {
        self.bridge.local_addr()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<EngineEvent> {
        self.event_hub.subscribe()
    }

    pub fn take_restore_warning(&self) -> Option<(String, String)> {
        self.restore_warning.lock().ok().and_then(|mut slot| slot.take())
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
    pub async fn connect_telegram(&self, cfg: SavedConnectionConfig) -> Result<AuthSnapshot, String> {
        let prev = self.telegram.auth_state();
        let snap = self.telegram.connect_telegram(cfg).await?;
        let changed_identity = match (&prev, &snap.state) {
            (
                AuthState::Authorized { user_id: a, .. },
                AuthState::Authorized { user_id: b, .. },
            ) => a != b,
            (AuthState::Authorized { .. }, _) => true,
            _ => false,
        };
        if changed_identity {
            self.cancel_registry
                .invalidate_below_auth_epoch(snap.auth_epoch);
        }
        Ok(snap)
    }

    pub async fn export_or_poll_qr_login(&self) -> Result<AuthSnapshot, String> {
        self.telegram.export_or_poll_qr().await
    }

    pub async fn send_phone_code(&self, phone: &str) -> Result<AuthSnapshot, String> {
        self.telegram.send_phone_code(phone).await
    }

    pub async fn verify_phone_code(&self, code: &str) -> Result<AuthSnapshot, String> {
        self.telegram.verify_phone_code(code).await
    }

    pub async fn verify_2fa_password(&self, password: &str) -> Result<AuthSnapshot, String> {
        self.telegram.verify_2fa_password(password).await
    }

    pub async fn logout(&self) -> AuthSnapshot {
        let snap = self.telegram.logout_async().await;
        self.cancel_registry
            .invalidate_below_auth_epoch(snap.auth_epoch);
        snap
    }

    pub async fn begin_add_account(&self) -> Result<AuthSnapshot, String> {
        let snap = self.telegram.begin_add_account().await?;
        self.cancel_registry
            .invalidate_below_auth_epoch(snap.auth_epoch);
        Ok(snap)
    }

    pub async fn switch_account(&self, user_id: i64) -> Result<AuthSnapshot, String> {
        let (snap, changed) = self.telegram.switch_account(user_id).await?;
        if changed {
            self.cancel_registry
                .invalidate_below_auth_epoch(snap.auth_epoch);
        }
        Ok(snap)
    }

    pub async fn remove_saved_account(&self, user_id: i64) -> Result<AuthSnapshot, String> {
        let (snap, logged_out) = self.telegram.remove_saved_account(user_id).await?;
        if logged_out {
            self.cancel_registry
                .invalidate_below_auth_epoch(snap.auth_epoch);
        }
        Ok(snap)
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
        let start_auth_epoch = self.telegram.current_auth_epoch();
        let progress_epoch = self.event_hub.current_progress_epoch();
        let Some((gen_id, token, delete_flag)) = self.cancel_registry.register_for_auth_epoch(
            media_id.clone(),
            start_auth_epoch,
            || self.telegram.current_auth_epoch(),
        ) else {
            return Err(PortError::Engine("账号会话已切换，已取消下载任务".into()));
        };

        struct RuntimeDownloadCleanup<'a> {
            cancel_registry: &'a TaskCancellationRegistry,
            media_id: MediaId,
            gen_id: u64,
        }
        impl Drop for RuntimeDownloadCleanup<'_> {
            fn drop(&mut self) {
                let _ = self
                    .cancel_registry
                    .unregister_scoped(&self.media_id, self.gen_id);
            }
        }
        let _cleanup = RuntimeDownloadCleanup {
            cancel_registry: &self.cancel_registry,
            media_id: media_id.clone(),
            gen_id,
        };

        let res = self
            .telegram
            .download_to_disk_custom(&media_id, custom_out_dir, custom_file_name, token, delete_flag)
            .await;
        if res.is_err() {
            let _ = self
                .cancel_registry
                .unregister_scoped_and_run_if_active(&media_id, gen_id, || {
                    self.event_hub
                        .clear_pending_progress_for_epoch(&media_id, progress_epoch);
                });
        } else {
            let _ = self.cancel_registry.unregister_scoped(&media_id, gen_id);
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

    pub async fn scan_chat_media(
        &self,
        chat_id: i64,
        limit: usize,
        min_size_bytes: u64,
        keyword: &str,
        media_kind: Option<&str>,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        self.telegram
            .scan_chat_media(chat_id, limit, min_size_bytes, keyword, media_kind)
            .await
    }

    pub fn has_live_media(&self, media_id: &MediaId) -> bool {
        self.telegram.has_live_media(media_id)
    }

    /// 暂停下载并保留 `.part` 与 `.resume.json` 断点位图（后续点击继续即可秒级续传）
    pub fn pause_download(&self, media_id: &MediaId) {
        self.cancel_registry
            .cancel_with_delete_mode(media_id, false);
    }

    /// 彻底取消下载任务并删除该任务绑定的 `.part` 与 `.resume.json` 临时文件
    pub fn cancel_and_purge_media(&self, media_id: &MediaId) -> usize {
        self.cancel_registry.cancel_with_delete_mode(media_id, true);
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
