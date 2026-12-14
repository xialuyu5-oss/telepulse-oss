//! `core-telegram`: Telegram 官方协议适配器，内置纯 Rust `grammers` 真实 MTProto 2.0 客户端，
//! 同时保留官方 `tdjson` 动态库加载能力与离线演示沙盒条目。

pub mod mtproto_live;
#[cfg(feature = "tdjson-legacy")]
pub mod tdjson_dyn;

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use core_bus::{CoalescingEventHub, EngineEvent};
use core_memory::BoundedSlabPool;
use core_ports::{
    ActionIntent, AuthState, ChatMediaDiscoveryPort, ComplianceGuard, ComplianceMode,
    MediaDescriptor, MediaDiscoveryFilter, MediaId, MediaResolverPort, PortError,
    ProtectionPolicy, RequestContext, StreamSessionPort, TelegramLink, VideoStreamMeta,
};
pub use mtproto_live::{
    build_video_title_and_filename, format_title_stem_with_ellipsis, render_qr_rgba,
    split_known_video_ext, JoinedChatSummary, LiveMtProtoManager, SavedConnectionConfig,
    MAX_DISPLAY_TITLE_CHARS, MAX_TITLE_STEM_CHARS,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendRunMode {
    /// 已通过纯 Rust MTProto 2.0 真实连接至 Telegram 官方服务器
    LiveMtProto,
    /// 尚未配置连接凭证，处于本地就绪待连接状态
    AwaitingConnection,
}

#[derive(Clone)]
pub struct TelegramConfig {
    pub data_dir: PathBuf,
    pub compliance_mode: ComplianceMode,
}

impl Default for TelegramConfig {
    fn default() -> Self {
        let cwd_data = PathBuf::from(".telepulse_data");
        if cwd_data.exists() {
            return Self {
                data_dir: cwd_data,
                compliance_mode: ComplianceMode::Strict,
            };
        }
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(exe_dir) = exe_path.parent() {
                let beside_exe = exe_dir.join(".telepulse_data");
                if beside_exe.exists() {
                    return Self {
                        data_dir: beside_exe,
                        compliance_mode: ComplianceMode::Strict,
                    };
                }
                // 若在 target/debug 下启动，回溯检查工程根目录的 .telepulse_data
                if let Some(workspace_root) = exe_dir.parent().and_then(|p| p.parent()) {
                    let root_data = workspace_root.join(".telepulse_data");
                    if root_data.exists() {
                        return Self {
                            data_dir: root_data,
                            compliance_mode: ComplianceMode::Strict,
                        };
                    }
                }
            }
        }
        Self {
            data_dir: cwd_data,
            compliance_mode: ComplianceMode::Strict,
        }
    }
}

/// Telegram 核心适配器：整合真实 MTProto 会话、分片内存池读取与合规校验
type LoopbackUrlBuilder = Arc<dyn Fn(&MediaId) -> String + Send + Sync>;

#[derive(Clone)]
pub struct TelegramMediaAdapter {
    live: Arc<LiveMtProtoManager>,
    compliance_mode: ComplianceMode,
    auth_state: Arc<RwLock<AuthState>>,
    catalog: Arc<RwLock<HashMap<MediaId, MediaDescriptor>>>,
    slab_pool: BoundedSlabPool,
    event_hub: CoalescingEventHub,
    loopback_url_builder: Arc<RwLock<Option<LoopbackUrlBuilder>>>,
    inflight_prefetches: Arc<Mutex<HashSet<(MediaId, u64)>>>,
}

impl TelegramMediaAdapter {
    pub fn new(
        config: TelegramConfig,
        slab_pool: BoundedSlabPool,
        event_hub: CoalescingEventHub,
    ) -> Self {
        let live = Arc::new(LiveMtProtoManager::new_with_mode(
            &config.data_dir,
            event_hub.clone(),
            config.compliance_mode,
        ));
        let adapter = Self {
            live,
            compliance_mode: config.compliance_mode,
            auth_state: Arc::new(RwLock::new(AuthState::LoggedOut)),
            catalog: Arc::new(RwLock::new(HashMap::new())),
            slab_pool,
            event_hub,
            loopback_url_builder: Arc::new(RwLock::new(None)),
            inflight_prefetches: Arc::new(Mutex::new(HashSet::new())),
        };
        adapter.seed_builtin_catalog();
        adapter
    }

    pub async fn restore_saved_session(&self) -> Option<AuthState> {
        if let Some(st) = self.live.try_restore_saved_session().await {
            self.set_auth_state(st.clone());
            Some(st)
        } else {
            None
        }
    }

    pub async fn run_mode(&self) -> BackendRunMode {
        if self.live.is_connected().await {
            BackendRunMode::LiveMtProto
        } else {
            BackendRunMode::AwaitingConnection
        }
    }

    pub fn load_saved_config(&self) -> Option<SavedConnectionConfig> {
        self.live.load_saved_config()
    }

    pub async fn connect_telegram(&self, cfg: SavedConnectionConfig) -> Result<AuthState, String> {
        let st = self.live.connect_with_config(cfg).await?;
        self.set_auth_state(st.clone());
        Ok(st)
    }

    pub async fn export_or_poll_qr(&self) -> Result<AuthState, String> {
        let st = self.live.export_or_poll_qr_login().await?;
        self.set_auth_state(st.clone());
        Ok(st)
    }

    pub async fn send_phone_code(&self, phone: &str) -> Result<AuthState, String> {
        let st = self.live.send_phone_code(phone).await?;
        self.set_auth_state(st.clone());
        Ok(st)
    }

    pub async fn verify_phone_code(&self, code: &str) -> Result<AuthState, String> {
        let st = self.live.verify_phone_code(code).await?;
        self.set_auth_state(st.clone());
        Ok(st)
    }

    pub async fn verify_2fa_password(&self, password: &str) -> Result<AuthState, String> {
        let st = self.live.verify_2fa_password(password).await?;
        self.set_auth_state(st.clone());
        Ok(st)
    }

    pub async fn logout_async(&self) -> AuthState {
        let st = self.live.logout().await;
        self.set_auth_state(st.clone());
        st
    }

    pub fn set_download_concurrency(&self, max_tasks: usize, workers_per_task: usize) {
        self.live
            .set_download_concurrency(max_tasks, workers_per_task);
    }

    pub fn download_concurrency(&self) -> (usize, usize) {
        self.live.download_concurrency()
    }

    pub async fn fetch_thumbnail_bytes(
        &self,
        media_id: &MediaId,
    ) -> Result<Option<Vec<u8>>, PortError> {
        self.live.fetch_document_thumbnail(media_id).await
    }

    pub async fn download_to_disk(
        &self,
        media_id: &MediaId,
        cancel_token: CancellationToken,
        delete_partial_on_cancel: Arc<AtomicBool>,
    ) -> Result<PathBuf, PortError> {
        let desc = self.lookup_descriptor(media_id).await?;
        self.live
            .download_video_to_disk(&desc, cancel_token, delete_partial_on_cancel)
            .await
    }

    pub async fn download_to_disk_custom(
        &self,
        media_id: &MediaId,
        custom_out_dir: Option<PathBuf>,
        custom_file_name: Option<String>,
        cancel_token: CancellationToken,
        delete_partial_on_cancel: Arc<AtomicBool>,
    ) -> Result<PathBuf, PortError> {
        let desc = self.lookup_descriptor(media_id).await?;
        self.live
            .download_video_to_disk_custom(
                &desc,
                custom_out_dir,
                custom_file_name,
                cancel_token,
                delete_partial_on_cancel,
            )
            .await
    }

    pub async fn list_joined_chats(&self, limit: usize) -> Result<Vec<JoinedChatSummary>, PortError> {
        self.live.list_joined_chats(limit).await
    }

    pub fn purge_partial_files_for(&self, media_id: &MediaId) {
        self.live.purge_partial_files_for(media_id);
    }

    pub async fn scan_chat_videos(
        &self,
        chat_id: i64,
        limit: usize,
        min_size_bytes: u64,
        keyword: &str,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        let raw_items = self
            .live
            .scan_chat_videos(chat_id, limit, min_size_bytes, keyword)
            .await?;
        let mut finalized_vec = Vec::with_capacity(raw_items.len());
        {
            let mut guard = self.catalog.write().expect("catalog lock");
            for item in raw_items {
                let finalized = self.attach_stream_url(item);
                guard.insert(finalized.media_id.clone(), finalized.clone());
                finalized_vec.push(finalized);
            }
        }
        Ok(finalized_vec)
    }

    fn spawn_stream_prefetch(&self, media_id: &MediaId, next_slab: u64, total_size: u64, slab_size: usize) {
        let total_slabs = total_size.div_ceil(slab_size.max(1) as u64);
        for offset in 1..=2u64 {
            let idx = next_slab + offset;
            if idx >= total_slabs {
                break;
            }
            if self.slab_pool.get(media_id, idx).is_some() {
                continue;
            }
            let key = (media_id.clone(), idx);
            {
                let mut inflight = self.inflight_prefetches.lock().expect("prefetch lock");
                if !inflight.insert(key.clone()) {
                    continue;
                }
            }
            let live = Arc::clone(&self.live);
            let pool = self.slab_pool.clone();
            let inflight_ref = Arc::clone(&self.inflight_prefetches);
            let mid = media_id.clone();
            tokio::spawn(async move {
                if let Ok(bytes) = live.fetch_slab_512k(&mid, idx).await {
                    if !bytes.is_empty() {
                        pool.put(&mid, idx, bytes);
                    }
                }
                inflight_ref.lock().expect("prefetch lock").remove(&key);
            });
        }
    }

    /// 保留测试用同步模拟授权辅助函数（供自动化单元测试验证门面契约）
    pub fn set_mock_authorized_for_test(&self) -> AuthState {
        let next = AuthState::Authorized {
            user_id: 801928374,
            display_name: "Test User".into(),
            username: Some("test_user".into()),
        };
        self.set_auth_state(next.clone());
        next
    }

    pub fn bind_loopback_url_builder<F>(&self, builder: F)
    where
        F: Fn(&MediaId) -> String + Send + Sync + 'static,
    {
        let mut guard = self.loopback_url_builder.write().expect("builder lock");
        *guard = Some(Arc::new(builder));
        drop(guard);
        self.refresh_catalog_stream_urls();
    }

    pub fn auth_state(&self) -> AuthState {
        self.auth_state.read().expect("auth lock").clone()
    }

    pub fn is_authorized(&self) -> bool {
        matches!(self.auth_state(), AuthState::Authorized { .. })
    }

    pub fn list_cached_descriptors(&self) -> Vec<MediaDescriptor> {
        let guard = self.catalog.read().expect("catalog lock");
        let mut list: Vec<_> = guard.values().cloned().collect();
        list.sort_by_key(|b| std::cmp::Reverse(b.message_id));
        list
    }

    fn set_auth_state(&self, next: AuthState) {
        {
            let mut guard = self.auth_state.write().expect("auth lock");
            *guard = next.clone();
        }
        self.event_hub
            .emit_immediate(EngineEvent::AuthStateChanged { state: next });
    }

    fn attach_stream_url(&self, mut desc: MediaDescriptor) -> MediaDescriptor {
        let allowed = ComplianceGuard::verify_with_mode(
            &desc.protection,
            ActionIntent::LoopbackStreamPlay,
            self.compliance_mode,
        )
        .is_ok();
        if allowed {
            if let Some(builder) = self
                .loopback_url_builder
                .read()
                .expect("builder lock")
                .as_ref()
            {
                desc.loopback_stream_url = Some(builder(&desc.media_id));
            }
        } else {
            desc.loopback_stream_url = None;
        }
        desc
    }

    fn refresh_catalog_stream_urls(&self) {
        let builder_opt = self
            .loopback_url_builder
            .read()
            .expect("builder lock")
            .clone();
        let Some(builder) = builder_opt else {
            return;
        };
        let mut guard = self.catalog.write().expect("catalog lock");
        for desc in guard.values_mut() {
            if ComplianceGuard::verify_with_mode(
                &desc.protection,
                ActionIntent::LoopbackStreamPlay,
                self.compliance_mode,
            )
            .is_ok()
            {
                desc.loopback_stream_url = Some(builder(&desc.media_id));
            } else {
                desc.loopback_stream_url = None;
            }
        }
    }

    fn seed_builtin_catalog(&self) {
        let samples = vec![
            MediaDescriptor {
                media_id: MediaId("tg:public_open_cinema_1042".into()),
                tdlib_file_id: 1042,
                chat_id: -1001100220033,
                message_id: 1042,
                title: "[架构演示样例] RISC-V 开源芯片纪录片 (登录真实账号后粘贴任意 t.me 视频链接即可真实拉流)".into(),
                source_label: "演示样例 · 公开频道".into(),
                original_link: "https://t.me/open_cinema_lab/1042".into(),
                video: VideoStreamMeta {
                    file_name: "riscv_documentary_4k.mp4".into(),
                    mime_type: "video/mp4".into(),
                    file_size_bytes: 8 * 1024 * 1024,
                    duration_secs: 2538,
                    width: 3840,
                    height: 2160,
                    video_codec: "HEVC".into(),
                    audio_codec: "AAC".into(),
                    supports_streaming: true,
                    dc_id: 5,
                },
                protection: ProtectionPolicy {
                    user_has_view_permission: true,
                    can_be_saved: true,
                    chat_has_protected_content: false,
                    is_self_destructing: false,
                },
                media_album_id: None,
                loopback_stream_url: None,
            },
            MediaDescriptor {
                media_id: MediaId("tg:protected_209918231_312".into()),
                tdlib_file_id: 312,
                chat_id: -100209918231,
                message_id: 312,
                title: "[合规拦截样例] 开启了禁止保存保护的群视频 (noforwards)".into(),
                source_label: "受保护私密群 c/209918231".into(),
                original_link: "https://t.me/c/209918231/312".into(),
                video: VideoStreamMeta {
                    file_name: "restricted_preview.mp4".into(),
                    mime_type: "video/mp4".into(),
                    file_size_bytes: 2 * 1024 * 1024,
                    duration_secs: 312,
                    width: 1920,
                    height: 1080,
                    video_codec: "H.264".into(),
                    audio_codec: "AAC".into(),
                    supports_streaming: true,
                    dc_id: 4,
                },
                protection: ProtectionPolicy {
                    user_has_view_permission: true,
                    can_be_saved: false,
                    chat_has_protected_content: true,
                    is_self_destructing: false,
                },
                media_album_id: None,
                loopback_stream_url: None,
            },
        ];

        let mut guard = self.catalog.write().expect("catalog lock");
        for item in samples {
            guard.insert(item.media_id.clone(), item);
        }
    }

    fn synthesize_slab_bytes(slab_index: u64, slab_size: usize) -> Bytes {
        let mut buf = BytesMut::with_capacity(slab_size);
        let base_offset = slab_index * (slab_size as u64);
        for i in 0..slab_size {
            let pos = base_offset + (i as u64);
            buf.extend_from_slice(&[((pos.wrapping_mul(31).wrapping_add(17)) & 0xFF) as u8]);
        }
        buf.freeze()
    }
}

#[async_trait]
impl MediaResolverPort for TelegramMediaAdapter {
    fn provider_name(&self) -> &'static str {
        "telegram-mtproto-live"
    }

    fn can_handle(&self, raw_input: &str) -> bool {
        TelegramLink::parse(raw_input).is_ok()
    }

    async fn resolve(
        &self,
        raw_input: &str,
        _ctx: &RequestContext,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        let parsed = TelegramLink::parse(raw_input)?;

        // 若已建立真实 Telegram MTProto 连接（无论是否登录账号），执行真实线上解析！
        if self.live.is_connected().await {
            let live_items = self.live.resolve_link(&parsed, raw_input.trim()).await?;
            let mut finalized_vec = Vec::with_capacity(live_items.len());
            {
                let mut guard = self.catalog.write().expect("catalog lock");
                for item in live_items {
                    let finalized = self.attach_stream_url(item);
                    guard.insert(finalized.media_id.clone(), finalized.clone());
                    finalized_vec.push(finalized);
                }
            }
            self.event_hub.emit_immediate(EngineEvent::MediaResolved {
                items: finalized_vec.clone(),
            });
            return Ok(finalized_vec);
        }

        // 尚未建立连接时：要求先配置 API ID 并连接（服务器要求账号登录一次，之后会话自动恢复）
        if !self.is_authorized() {
            return Err(PortError::AuthRequired(
                "请先点击右上角「账号登录」配置 API ID 并登录 Telegram（登录一次后会话自动恢复）".into(),
            ));
        }

        // 单元测试离线态回退路径
        let fallback = match parsed {
            TelegramLink::PrivatePost {
                internal_chat_id,
                tdlib_chat_id,
                message_id,
                ..
            } => {
                let is_protected = internal_chat_id == 209918231;
                let key = if is_protected && message_id == 312 {
                    MediaId("tg:protected_209918231_312".into())
                } else {
                    MediaId(format!("tg:priv_{internal_chat_id}_{message_id}"))
                };
                let desc = MediaDescriptor {
                    media_id: key,
                    tdlib_file_id: message_id as i32,
                    chat_id: tdlib_chat_id,
                    message_id,
                    title: format!("私密群视频 c/{internal_chat_id} #{message_id}"),
                    source_label: format!("私密群 c/{internal_chat_id}"),
                    original_link: raw_input.trim().to_string(),
                    video: VideoStreamMeta {
                        file_name: format!("private_{internal_chat_id}_{message_id}.mp4"),
                        mime_type: "video/mp4".into(),
                        file_size_bytes: 4 * 1024 * 1024,
                        duration_secs: 300,
                        width: 1920,
                        height: 1080,
                        video_codec: "H.264".into(),
                        audio_codec: "AAC".into(),
                        supports_streaming: true,
                        dc_id: 5,
                    },
                    protection: ProtectionPolicy {
                        user_has_view_permission: true,
                        can_be_saved: !is_protected,
                        chat_has_protected_content: is_protected,
                        is_self_destructing: false,
                    },
                    media_album_id: None,
                    loopback_stream_url: None,
                };
                let f = self.attach_stream_url(desc);
                self.catalog
                    .write()
                    .expect("catalog lock")
                    .insert(f.media_id.clone(), f.clone());
                vec![f]
            }
            _ => self.list_cached_descriptors(),
        };
        Ok(fallback)
    }
}

#[async_trait]
impl StreamSessionPort for TelegramMediaAdapter {
    async fn lookup_descriptor(&self, media_id: &MediaId) -> Result<MediaDescriptor, PortError> {
        self.catalog
            .read()
            .expect("catalog lock")
            .get(media_id)
            .cloned()
            .map(|d| self.attach_stream_url(d))
            .ok_or_else(|| PortError::NotFound(media_id.0.clone()))
    }

    async fn read_chunk(
        &self,
        media_id: &MediaId,
        offset: u64,
        length: usize,
    ) -> Result<Bytes, PortError> {
        let desc = self.lookup_descriptor(media_id).await?;
        ComplianceGuard::verify_with_mode(
            &desc.protection,
            ActionIntent::LoopbackStreamPlay,
            self.compliance_mode,
        )?;

        let total_size = desc.video.file_size_bytes;
        if offset >= total_size || length == 0 {
            return Ok(Bytes::new());
        }

        let max_readable = (total_size - offset).min(length as u64) as usize;
        let slab_size = self.slab_pool.slab_size();
        let mut out = BytesMut::with_capacity(max_readable);
        let mut cursor = offset;
        let mut remaining = max_readable;
        let is_live_doc = self.live.has_live_document(media_id);

        while remaining > 0 {
            let slab_idx = cursor / (slab_size as u64);
            let offset_in_slab = (cursor % (slab_size as u64)) as usize;

            let slab_bytes = match self.slab_pool.get(media_id, slab_idx) {
                Some(hit) => hit,
                None => {
                    let is_demo = matches!(
                        media_id.0.as_str(),
                        "tg:public_open_cinema_1042" | "tg:protected_209918231_312"
                    );
                    let fetched = if is_demo {
                        Self::synthesize_slab_bytes(slab_idx, slab_size)
                    } else {
                        self.live.fetch_slab_512k(media_id, slab_idx).await?
                    };
                    if fetched.is_empty() {
                        break;
                    }
                    self.slab_pool.put(media_id, slab_idx, fetched.clone());
                    if is_live_doc && !is_demo {
                        let known_total = self.live.get_media_total_size(media_id).unwrap_or(total_size);
                        self.spawn_stream_prefetch(media_id, slab_idx, known_total, slab_size);
                    }
                    fetched
                }
            };

            if offset_in_slab >= slab_bytes.len() {
                break;
            }
            let available = slab_bytes.len() - offset_in_slab;
            let take_n = remaining.min(available);
            out.extend_from_slice(&slab_bytes[offset_in_slab..offset_in_slab + take_n]);

            cursor += take_n as u64;
            remaining -= take_n;
        }

        Ok(out.freeze())
    }

    fn update_playback_cursor(&self, _media_id: &MediaId, _byte_offset: u64) {}
}

#[async_trait]
impl ChatMediaDiscoveryPort for TelegramMediaAdapter {
    async fn discover_in_authorized_chat(
        &self,
        tdlib_chat_id: i64,
        filter: MediaDiscoveryFilter,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        if !self.is_authorized() {
            return Err(PortError::AuthRequired("筛选群组媒体需先登录".into()));
        }
        let guard = self.catalog.read().expect("catalog lock");
        Ok(guard
            .values()
            .filter(|d| tdlib_chat_id == 0 || d.chat_id == tdlib_chat_id)
            .take(filter.limit.max(1))
            .cloned()
            .map(|d| self.attach_stream_url(d))
            .collect())
    }
}
