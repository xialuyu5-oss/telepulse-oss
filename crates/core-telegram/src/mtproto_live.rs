//! `mtproto_live`: 基于纯 Rust `grammers` (MIT/Apache-2.0) 的真实 Telegram 官方 MTProto 2.0 引擎。
//!
//! 无需外部 `tdjson.dll` C++ 动态库，原生支持：
//! 1. SOCKS5 代理穿透（自动兼容 Clash 7890 / v2rayN 10808 等本地端口）
//! 2. 真实手机 Telegram 扫码登录 (`auth.exportLoginToken` + 跨 DC 自动迁移 `MigrateTo` + 2FA 衔接)
//! 3. 真实手机号 + 验证码 + 两步验证密码 (SRP 2FA) 登录与会话落盘持久化
//! 4. 真实公开频道、已加入私密群聊 (`t.me/c/...`) 与个人收藏夹 (`Saved Messages`) 视频解析、
//!    按发行版本区分的 `noforwards` 合规守卫（Store 合规版严格拦截，Pro 版对已加入群组放开）、
//!    512KB 对齐分片流读取与高速本地文件下载。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use bytes::Bytes;
use core_bus::{
    CoalescingEventHub, DownloadPhase, DynamicPermitPool, TransferProgress,
};
use core_ports::{
    ActionIntent, AuthState, ComplianceGuard, ComplianceMode, MediaDescriptor, MediaId, PortError,
    ProtectionPolicy, TelegramLink, VideoStreamMeta,
};
use grammers_client::{
    client::{LoginToken, PasswordToken},
    media::{Document, Downloadable, Media, Photo, PhotoSize},
    message::Message,
    peer::Peer,
    Client, SignInError,
};
use grammers_mtsender::{ConnectionParams, SenderPool};
use grammers_session::{
    storages::MemorySession,
    types::{DcOption, PeerId, PeerInfo, PeerKind, PeerRef, UpdateState, UpdatesState},
    BoxFuture, Session, SessionData,
};
use grammers_tl_types as tl;
use qrcode::{render::svg, QrCode};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

const MAX_CACHED_LIVE_DOCS: usize = 512;
const MAX_CACHED_PHOTOS: usize = 24;
const MAX_PHOTO_CACHE_BYTES: usize = 48 * 1024 * 1024;
pub const FORBIDDEN_BUILTIN_API_ID: i32 = 2040;

enum ExtractedLiveMedia {
    Document(Document),
    Photo(Photo),
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn sanitize_download_leaf_name(raw: &str) -> Result<String, PortError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.contains(':')
        || trimmed.chars().any(|c| c.is_control())
        || trimmed == "."
        || trimmed == ".."
    {
        return Err(PortError::Engine(format!(
            "非法下载文件名（包含路径分隔符或越界字符）: {raw}"
        )));
    }
    let mut comps = Path::new(trimmed).components();
    let leaf = match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => trimmed.to_string(),
        _ => return Err(PortError::Engine(format!("非法下载文件名: {raw}"))),
    };
    let stem = leaf.split('.').next().unwrap_or(&leaf).trim().to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    ) {
        return Err(PortError::Engine(format!(
            "非法下载文件名（包含系统保留设备名）: {raw}"
        )));
    }
    Ok(leaf)
}
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;

/// 持久化在本地 `.telepulse_data/credentials.json` 的连接与下载配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedConnectionConfig {
    pub api_id: i32,
    pub api_hash: String,
    pub proxy_url: Option<String>,
    pub download_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedTelegramAccount {
    pub user_id: i64,
    pub display_name: String,
    #[serde(default)]
    pub username: Option<String>,
    pub home_dc: u8,
    pub session_file: String,
    pub last_active_unix: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SavedTelegramAccountsIndex {
    #[serde(default)]
    active_user_id: Option<i64>,
    #[serde(default)]
    legacy_migrated: bool,
    #[serde(default)]
    accounts: Vec<SavedTelegramAccount>,
}

const ACCOUNTS_INDEX_FILE: &str = "mtproto_accounts.json";
const LEGACY_SESSION_FILE: &str = "mtproto_session.json";
const STAGING_SESSION_FILE: &str = "mtproto_session_staging.json";

fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_file() && !m.file_type().is_symlink())
        .unwrap_or(false)
}

fn remove_non_symlink_file(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("检查待删除文件 {} 失败: {e}", path.display())),
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            Err(format!("拒绝删除符号链接或非普通文件: {}", path.display()))
        }
        Ok(_) => std::fs::remove_file(path)
            .map_err(|e| format!("删除文件 {} 失败: {e}", path.display())),
    }
}

fn is_auth_revoked_rpc_error(e: &grammers_mtsender::InvocationError) -> bool {
    matches!(
        e,
        grammers_mtsender::InvocationError::Rpc(rpc)
            if rpc.is("AUTH_KEY_UNREGISTERED")
                || rpc.is("AUTH_KEY_INVALID")
                || rpc.is("AUTH_KEY_PERM_EMPTY")
                || rpc.is("SESSION_REVOKED")
                || rpc.is("SESSION_EXPIRED")
                || rpc.is("USER_DEACTIVATED")
                || rpc.is("USER_DEACTIVATED_BAN")
    )
}

/// 原子一致性认证快照（避免并发切换时 state / home_dc / saved_accounts 来自不同代次）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthSnapshot {
    pub state: AuthState,
    pub home_dc: u8,
    pub saved_accounts: Vec<SavedTelegramAccount>,
    #[serde(default)]
    pub auth_epoch: u64,
}

pub fn account_session_leaf_name(user_id: i64) -> Result<String, String> {
    if user_id <= 0 {
        return Err("无效的 Telegram 用户 ID（必须为正整数）".into());
    }
    Ok(format!("mtproto_session_u{user_id}.json"))
}

pub fn is_valid_account_session_leaf(name: &str) -> bool {
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return false;
    }
    let Some(rest) = name.strip_prefix("mtproto_session_u") else {
        return false;
    };
    let Some(digits) = rest.strip_suffix(".json") else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn unix_secs_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl SavedConnectionConfig {
    pub fn default_download_dir() -> String {
        if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
            let mut p = PathBuf::from(home);
            p.push("Downloads");
            p.push("TelePulse");
            return p.to_string_lossy().to_string();
        }
        "TelePulse_Downloads".to_string()
    }

    /// 自动规范化代理地址：若用户输入 `127.0.0.1:7890` 或 `http://127.0.0.1:7890`，自动转为 `socks5://127.0.0.1:7890`
    pub fn normalize_proxy(raw: Option<&str>) -> Option<String> {
        let trimmed = raw?.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.starts_with("socks5://") {
            Some(trimmed.to_string())
        } else if let Some(stripped) = trimmed
            .strip_prefix("http://")
            .or_else(|| trimmed.strip_prefix("https://"))
            .or_else(|| trimmed.strip_prefix("socks://"))
        {
            Some(format!("socks5://{stripped}"))
        } else {
            Some(format!("socks5://{trimmed}"))
        }
    }
}

/// 纯 Rust JSON 序列化会话快照（避免非字符串 HashMap Key 导致 JSON 报错）
#[derive(Serialize, Deserialize)]
struct SerializableSessionSnapshot {
    home_dc: i32,
    dc_options: Vec<DcOption>,
    peer_infos: Vec<PeerInfo>,
    updates_state: UpdatesState,
}

#[derive(Debug)]
pub struct FileSessionError(String);

impl std::fmt::Display for FileSessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for FileSessionError {}

/// 自动落盘持久化的纯 Rust MTProto Session 实现
pub struct PersistentFileSession {
    data: Mutex<SessionData>,
    file_path: Mutex<PathBuf>,
    persist_seq: AtomicU64,
    persist_write_lock: Mutex<u64>,
    retired: std::sync::atomic::AtomicBool,
    external_retired: Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>,
    slot_io_lock: Mutex<Option<Arc<Mutex<()>>>>,
}

impl PersistentFileSession {
    pub fn new_empty(path: impl AsRef<Path>) -> Self {
        Self {
            data: Mutex::new(SessionData::default()),
            file_path: Mutex::new(path.as_ref().to_path_buf()),
            persist_seq: AtomicU64::new(0),
            persist_write_lock: Mutex::new(0),
            retired: std::sync::atomic::AtomicBool::new(false),
            external_retired: Mutex::new(None),
            slot_io_lock: Mutex::new(None),
        }
    }

    pub fn attach_external_retired(&self, flag: Arc<std::sync::atomic::AtomicBool>) {
        *lock_unpoisoned(&self.external_retired) = Some(flag);
    }

    pub fn attach_slot_io_lock(&self, lock: Arc<Mutex<()>>) {
        *lock_unpoisoned(&self.slot_io_lock) = Some(lock);
    }

    fn is_retired_any(&self) -> bool {
        self.retired.load(Ordering::SeqCst)
            || lock_unpoisoned(&self.external_retired)
                .as_ref()
                .is_some_and(|f| f.load(Ordering::SeqCst))
    }

    pub fn try_load_existing(path: impl AsRef<Path>) -> Result<Self, String> {
        let file_path = path.as_ref().to_path_buf();
        let meta = std::fs::symlink_metadata(&file_path)
            .map_err(|e| format!("无法访问会话文件: {e}"))?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err("会话文件路径异常（拒绝符号链接或非普通文件）".into());
        }
        let raw = core_ports::fs_persist::read_and_upgrade_protected_secret_bytes(&file_path)
            .map_err(|e| format!("解密或读取会话文件失败（已保留原文件）: {e}"))?;
        let snap: SerializableSessionSnapshot = serde_json::from_slice(&raw)
            .map_err(|e| format!("会话文件格式损坏（已保留原文件）: {e}"))?;
        let mut session_data = SessionData {
            home_dc: snap.home_dc,
            updates_state: snap.updates_state,
            ..Default::default()
        };
        for dc in snap.dc_options {
            session_data.dc_options.insert(dc.id, dc);
        }
        for peer in snap.peer_infos {
            session_data.peer_infos.insert(peer.id(), peer);
        }
        Ok(Self {
            data: Mutex::new(session_data),
            file_path: Mutex::new(file_path),
            persist_seq: AtomicU64::new(0),
            persist_write_lock: Mutex::new(0),
            retired: std::sync::atomic::AtomicBool::new(false),
            external_retired: Mutex::new(None),
            slot_io_lock: Mutex::new(None),
        })
    }

    pub fn load_or_create(path: impl AsRef<Path>) -> Result<Self, String> {
        let file_path = path.as_ref();
        match std::fs::symlink_metadata(file_path) {
            Ok(_) => Self::try_load_existing(file_path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::new_empty(file_path)),
            Err(e) => Err(format!("检查会话文件失败: {e}")),
        }
    }

    pub fn has_dc_auth_keys(&self) -> bool {
        lock_unpoisoned(&self.data)
            .dc_options
            .values()
            .any(|dc| dc.auth_key.is_some())
    }

    pub fn current_path(&self) -> PathBuf {
        lock_unpoisoned(&self.file_path).clone()
    }

    pub fn snapshot_for_persist(&self) -> Option<(u64, Vec<u8>)> {
        let guard = lock_unpoisoned(&self.data);
        let snap = SerializableSessionSnapshot {
            home_dc: guard.home_dc,
            dc_options: guard.dc_options.values().cloned().collect(),
            peer_infos: guard.peer_infos.values().cloned().collect(),
            updates_state: guard.updates_state.clone(),
        };
        let seq = self.persist_seq.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        drop(guard);
        match serde_json::to_vec_pretty(&snap) {
            Ok(bytes) => Some((seq, bytes)),
            Err(e) => {
                tracing::warn!("snapshot_for_persist 序列化会话失败: {e}");
                None
            }
        }
    }

    pub fn flush_snapshot_bytes(&self, seq: u64, bytes: &[u8]) {
        let io_lock = lock_unpoisoned(&self.slot_io_lock).clone();
        let _io_guard = io_lock.as_ref().map(|l| lock_unpoisoned(l));
        let mut last_written = lock_unpoisoned(&self.persist_write_lock);
        if self.is_retired_any() || seq <= *last_written {
            return;
        }
        let target_path = lock_unpoisoned(&self.file_path).clone();
        if let Err(e) = core_ports::fs_persist::write_protected_secret_bytes(&target_path, bytes) {
            tracing::warn!(
                "flush_to_disk 写入加密会话 {} 失败: {e}",
                target_path.display()
            );
        } else {
            *last_written = seq;
        }
    }

    pub fn rebind_path_and_flush(&self, new_path: PathBuf) -> Result<(), String> {
        let io_lock = lock_unpoisoned(&self.slot_io_lock).clone();
        let _io_guard = io_lock.as_ref().map(|l| lock_unpoisoned(l));
        let mut last_written = lock_unpoisoned(&self.persist_write_lock);
        if self.is_retired_any() {
            return Err("会话已被注销，拒绝写入磁盘".into());
        }
        let (seq, bytes) = self
            .snapshot_for_persist()
            .ok_or_else(|| "序列化 MTProto 会话快照失败".to_string())?;
        core_ports::fs_persist::write_protected_secret_bytes(&new_path, &bytes)?;
        *lock_unpoisoned(&self.file_path) = new_path;
        if seq > *last_written {
            *last_written = seq;
        }
        Ok(())
    }

    pub fn flush_to_disk(&self) {
        if self.is_retired_any() {
            return;
        }
        if let Some((seq, bytes)) = self.snapshot_for_persist() {
            self.flush_snapshot_bytes(seq, &bytes);
        }
    }

    pub fn clear_disk(&self) -> Result<(), String> {
        let io_lock = lock_unpoisoned(&self.slot_io_lock).clone();
        let _io_guard = io_lock.as_ref().map(|l| lock_unpoisoned(l));
        let mut last_written = lock_unpoisoned(&self.persist_write_lock);
        self.retired.store(true, Ordering::SeqCst);
        *last_written = u64::MAX;
        *lock_unpoisoned(&self.data) = SessionData::default();
        let target_path = lock_unpoisoned(&self.file_path).clone();
        remove_non_symlink_file(&target_path)
    }

    /// 导出当前已授权的完整会话快照（含全部 DC 的 2048-bit `auth_key`），供独立多线程 TCP 连接池克隆复用
    pub fn snapshot_session_data(&self) -> Option<SessionData> {
        let guard = lock_unpoisoned(&self.data);
        Some(SessionData {
            home_dc: guard.home_dc,
            dc_options: guard.dc_options.clone(),
            peer_infos: guard.peer_infos.clone(),
            updates_state: guard.updates_state.clone(),
        })
    }
}

impl Session for PersistentFileSession {
    type Error = FileSessionError;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        Ok(lock_unpoisoned(&self.data).home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            lock_unpoisoned(&self.data).home_dc = dc_id;
            self.flush_to_disk();
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, Self::Error> {
        Ok(lock_unpoisoned(&self.data).dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        let dc_option = dc_option.clone();
        Box::pin(async move {
            lock_unpoisoned(&self.data)
                .dc_options
                .insert(dc_option.id, dc_option);
            self.flush_to_disk();
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        Box::pin(async move {
            Ok(lock_unpoisoned(&self.data).peer_infos.get(&peer).cloned())
        })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut guard = lock_unpoisoned(&self.data);
            guard
                .peer_infos
                .entry(peer.id())
                .or_insert_with(|| peer.clone())
                .extend_info(&peer);
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        Box::pin(async move { Ok(lock_unpoisoned(&self.data).updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut guard = lock_unpoisoned(&self.data);
            match update {
                UpdateState::All(all) => guard.updates_state = all,
                UpdateState::Primary { pts, date, seq } => {
                    guard.updates_state.pts = pts;
                    guard.updates_state.date = date;
                    guard.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => guard.updates_state.qts = qts,
                UpdateState::Channel { .. } => {}
            }
            Ok(())
        })
    }
}

struct ConnectedClient {
    config: SavedConnectionConfig,
    session: Arc<PersistentFileSession>,
    client: Client,
    runner_abort: AbortHandle,
    generation: u64,
    account_user_id: Arc<std::sync::atomic::AtomicI64>,
}

impl Drop for ConnectedClient {
    fn drop(&mut self) {
        self.client.disconnect();
        self.runner_abort.abort();
    }
}

pub(crate) fn is_dropped_runner_error(msg: &str) -> bool {
    msg.contains("SenderPoolRunner was dropped") || msg.contains("request error: dropped")
}

fn is_fatal_or_dropped_rpc(e: &grammers_mtsender::InvocationError) -> bool {
    if is_dropped_runner_error(&e.to_string()) {
        return true;
    }
    if let grammers_mtsender::InvocationError::Rpc(rpc) = e {
        return rpc.is("AUTH_KEY_UNREGISTERED") || rpc.is("AUTH_KEY_INVALID");
    }
    false
}

fn spawn_mtproto_pool(
    session: Arc<PersistentFileSession>,
    cfg: &SavedConnectionConfig,
) -> (Client, AbortHandle) {
    let params = ConnectionParams {
        device_model: "TelePulse Native Desktop".into(),
        app_version: "0.2.0".into(),
        proxy_url: cfg.proxy_url.clone(),
        ..Default::default()
    };

    let pool = SenderPool::with_configuration(session, cfg.api_id, params);
    let client = Client::new(pool.handle);
    let runner = pool.runner;
    let join_handle = tokio::spawn(async move {
        runner.run().await;
    });
    (client, join_handle.abort_handle())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ResumeManifest {
    #[serde(default)]
    app: String,
    #[serde(default)]
    media_id: String,
    #[serde(default)]
    chat_id: i64,
    #[serde(default)]
    message_id: i64,
    #[serde(default)]
    document_id: i64,
    total_bytes: u64,
    chunk_size: usize,
    done: Vec<bool>,
}

/// 已加入的 Telegram 群组/频道/收藏夹摘要（供内置群组视频浏览器使用）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinedChatSummary {
    pub chat_id: i64,
    pub title: String,
    pub kind: String,
    pub username: Option<String>,
    pub is_protected: bool,
}

/// 真实 MTProto 登录、消息解析与多线程断点续传下载核心管理器
pub struct LiveMtProtoManager {
    data_dir: PathBuf,
    compliance_mode: ComplianceMode,
    conn: AsyncMutex<Option<ConnectedClient>>,
    auth_op_lock: AsyncMutex<()>,
    accounts_lock: Mutex<()>,
    slot_retired_flags: Mutex<HashMap<i64, Arc<std::sync::atomic::AtomicBool>>>,
    slot_io_lock: Arc<Mutex<()>>,
    cache_epoch_lock: Mutex<()>,
    account_epoch: AtomicU64,
    next_conn_gen: AtomicU64,
    min_valid_conn_gen: AtomicU64,
    connect_req_seq: AtomicU64,
    committed_req_seq: AtomicU64,
    pending_phone_token: AsyncMutex<Option<(u64, LoginToken)>>,
    pending_2fa_token: AsyncMutex<Option<(u64, PasswordToken)>>,
    live_docs: Mutex<HashMap<MediaId, Document>>,
    live_photos: Mutex<HashMap<MediaId, Photo>>,
    desc_meta: Mutex<HashMap<MediaId, (String, i64, u64)>>,
    live_doc_order: Mutex<VecDeque<MediaId>>,
    photo_bytes_cache: Mutex<HashMap<MediaId, Bytes>>,
    photo_cache_order: Mutex<VecDeque<MediaId>>,
    photo_fetch_locks: Mutex<HashMap<MediaId, Arc<AsyncMutex<()>>>>,
    custom_paths: Mutex<HashMap<MediaId, (PathBuf, String)>>,
    known_partials: Mutex<HashMap<MediaId, (PathBuf, PathBuf)>>,
    completed_registry: Mutex<HashMap<PathBuf, (String, i64)>>,
    completed_registry_persist_lock: Mutex<()>,
    media_locks: Mutex<HashMap<MediaId, Arc<AsyncMutex<()>>>>,
    next_run_id: std::sync::atomic::AtomicU64,
    in_flight_paths: Mutex<HashMap<PathBuf, (MediaId, u64)>>,
    permit_pool: DynamicPermitPool,
    max_concurrent_tasks: AtomicUsize,
    workers_per_task: AtomicUsize,
    event_hub: CoalescingEventHub,
}

impl LiveMtProtoManager {
    pub fn new(data_dir: impl AsRef<Path>, event_hub: CoalescingEventHub) -> Self {
        Self::new_with_mode(data_dir, event_hub, ComplianceMode::Strict)
    }

    pub fn new_with_mode(
        data_dir: impl AsRef<Path>,
        event_hub: CoalescingEventHub,
        compliance_mode: ComplianceMode,
    ) -> Self {
        let dir = data_dir.as_ref().to_path_buf();
        let _ = std::fs::create_dir_all(&dir);
        let initial_completed = load_completed_registry_from_disk(&dir.join("mtproto_completed_index.json"));
        Self {
            data_dir: dir,
            compliance_mode,
            conn: AsyncMutex::new(None),
            auth_op_lock: AsyncMutex::new(()),
            accounts_lock: Mutex::new(()),
            slot_retired_flags: Mutex::new(HashMap::new()),
            slot_io_lock: Arc::new(Mutex::new(())),
            cache_epoch_lock: Mutex::new(()),
            account_epoch: AtomicU64::new(1),
            next_conn_gen: AtomicU64::new(1),
            min_valid_conn_gen: AtomicU64::new(1),
            connect_req_seq: AtomicU64::new(0),
            committed_req_seq: AtomicU64::new(0),
            pending_phone_token: AsyncMutex::new(None),
            pending_2fa_token: AsyncMutex::new(None),
            live_docs: Mutex::new(HashMap::new()),
            live_photos: Mutex::new(HashMap::new()),
            desc_meta: Mutex::new(HashMap::new()),
            live_doc_order: Mutex::new(VecDeque::new()),
            photo_bytes_cache: Mutex::new(HashMap::new()),
            photo_cache_order: Mutex::new(VecDeque::new()),
            photo_fetch_locks: Mutex::new(HashMap::new()),
            custom_paths: Mutex::new(HashMap::new()),
            known_partials: Mutex::new(HashMap::new()),
            completed_registry: Mutex::new(initial_completed),
            completed_registry_persist_lock: Mutex::new(()),
            media_locks: Mutex::new(HashMap::new()),
            next_run_id: std::sync::atomic::AtomicU64::new(1),
            in_flight_paths: Mutex::new(HashMap::new()),
            permit_pool: DynamicPermitPool::new(2, 1, 5),
            max_concurrent_tasks: AtomicUsize::new(2),
            workers_per_task: AtomicUsize::new(8),
            event_hub,
        }
    }

    pub fn set_download_concurrency(&self, max_tasks: usize, workers_per_task: usize) {
        let clamped_tasks = max_tasks.clamp(1, 5);
        let clamped_workers = workers_per_task.clamp(1, 16);
        self.workers_per_task
            .store(clamped_workers, Ordering::Relaxed);
        let prev = self
            .max_concurrent_tasks
            .swap(clamped_tasks, Ordering::Relaxed);
        if prev != clamped_tasks {
            self.permit_pool.set_limit(clamped_tasks);
        }
    }

    pub fn download_concurrency(&self) -> (usize, usize) {
        (
            self.max_concurrent_tasks.load(Ordering::Relaxed),
            self.workers_per_task.load(Ordering::Relaxed),
        )
    }

    fn config_path(&self) -> PathBuf {
        self.data_dir.join("credentials.json")
    }

    fn session_path(&self) -> PathBuf {
        self.data_dir.join(LEGACY_SESSION_FILE)
    }

    fn staging_session_path(&self) -> PathBuf {
        self.data_dir.join(STAGING_SESSION_FILE)
    }

    fn accounts_index_path(&self) -> PathBuf {
        self.data_dir.join(ACCOUNTS_INDEX_FILE)
    }

    fn try_load_accounts_index_locked(&self) -> Result<SavedTelegramAccountsIndex, String> {
        let p = self.accounts_index_path();
        match std::fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(SavedTelegramAccountsIndex::default());
            }
            Err(e) => return Err(format!("访问多账号索引失败: {e}")),
            Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
                return Err("多账号索引路径异常（拒绝符号链接或非普通文件）".into());
            }
            Ok(_) => {}
        }
        let raw = core_ports::fs_persist::read_and_upgrade_protected_secret_bytes(&p)
            .map_err(|e| format!("读取/解密多账号索引失败（已保留现有会话）: {e}"))?;
        serde_json::from_slice(&raw)
            .map_err(|e| format!("解析多账号索引失败（已保留现有会话）: {e}"))
    }

    fn save_accounts_index_locked(&self, idx: &SavedTelegramAccountsIndex) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(idx).map_err(|e| e.to_string())?;
        core_ports::fs_persist::write_protected_secret_bytes(&self.accounts_index_path(), &bytes)
    }

    fn valid_account_session_path(&self, account: &SavedTelegramAccount) -> Option<PathBuf> {
        if account.user_id <= 0 || !is_valid_account_session_leaf(&account.session_file) {
            return None;
        }
        let expected = account_session_leaf_name(account.user_id).ok()?;
        if account.session_file != expected {
            return None;
        }
        let p = self.data_dir.join(expected);
        is_regular_non_symlink_file(&p).then_some(p)
    }

    fn fresh_slot_retired_flag(&self, user_id: i64) -> Arc<std::sync::atomic::AtomicBool> {
        let mut map = lock_unpoisoned(&self.slot_retired_flags);
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        map.insert(user_id, flag.clone());
        flag
    }

    fn retire_slot_flag(&self, user_id: i64) {
        let mut map = lock_unpoisoned(&self.slot_retired_flags);
        if let Some(prev) = map.remove(&user_id) {
            prev.store(true, Ordering::SeqCst);
        }
    }

    fn remove_account_slot_file(&self, user_id: i64) -> Result<(), String> {
        let _io_guard = lock_unpoisoned(&self.slot_io_lock);
        self.retire_slot_flag(user_id);
        let leaf = account_session_leaf_name(user_id)?;
        remove_non_symlink_file(&self.data_dir.join(leaf))
    }

    pub fn account_epoch(&self) -> u64 {
        self.account_epoch.load(Ordering::SeqCst)
    }

    pub fn list_saved_accounts(&self) -> Vec<SavedTelegramAccount> {
        let _g = lock_unpoisoned(&self.accounts_lock);
        let Ok(idx) = self.try_load_accounts_index_locked() else {
            return Vec::new();
        };
        let mut out: Vec<SavedTelegramAccount> = idx
            .accounts
            .into_iter()
            .filter(|a| self.valid_account_session_path(a).is_some())
            .collect();
        out.sort_by(|a, b| {
            b.last_active_unix
                .cmp(&a.last_active_unix)
                .then_with(|| a.user_id.cmp(&b.user_id))
        });
        out
    }

    pub fn active_home_dc(&self) -> u8 {
        if let Ok(guard) = self.conn.try_lock() {
            if let Some(ref c) = *guard {
                if let Ok(dc) = c.session.home_dc_id() {
                    if (1..=5).contains(&dc) {
                        return dc as u8;
                    }
                }
            }
        }
        let (active_dc, allow_legacy) = {
            let _g = lock_unpoisoned(&self.accounts_lock);
            match self.try_load_accounts_index_locked() {
                Ok(idx) => (
                    idx.active_user_id.and_then(|uid| {
                        idx.accounts
                            .iter()
                            .find(|a| a.user_id == uid)
                            .map(|a| a.home_dc)
                    }),
                    !idx.legacy_migrated && idx.accounts.is_empty(),
                ),
                Err(_) => (None, false),
            }
        };
        if let Some(dc) = active_dc {
            return dc.clamp(1, 5);
        }
        if allow_legacy && is_regular_non_symlink_file(&self.session_path()) {
            if let Ok(raw) = core_ports::fs_persist::read_protected_secret_bytes(&self.session_path()) {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw) {
                    if let Some(n) = val.get("home_dc").and_then(|v| v.as_u64()) {
                        return (n as u8).clamp(1, 5);
                    }
                }
            }
        }
        5
    }

    fn resolve_startup_session_path(&self) -> Result<(PathBuf, Option<i64>, bool), String> {
        let _g = lock_unpoisoned(&self.accounts_lock);
        let idx = self.try_load_accounts_index_locked()?;
        if let Some(active_uid) = idx.active_user_id {
            if let Some(acct) = idx.accounts.iter().find(|a| a.user_id == active_uid) {
                if let Some(p) = self.valid_account_session_path(acct) {
                    return Ok((p, Some(active_uid), false));
                }
            }
        }
        if idx.legacy_migrated || !idx.accounts.is_empty() {
            return Ok((self.staging_session_path(), None, true));
        }
        Ok((self.session_path(), None, false))
    }

    fn upsert_account_index(
        &self,
        user_id: i64,
        display_name: String,
        username: Option<String>,
        home_dc: u8,
        session_file: String,
    ) -> Result<(), String> {
        let _g = lock_unpoisoned(&self.accounts_lock);
        let mut idx = self.try_load_accounts_index_locked()?;
        let entry = SavedTelegramAccount {
            user_id,
            display_name,
            username,
            home_dc: home_dc.clamp(1, 5),
            session_file,
            last_active_unix: unix_secs_now(),
        };
        if let Some(existing) = idx.accounts.iter_mut().find(|a| a.user_id == user_id) {
            *existing = entry;
        } else {
            idx.accounts.push(entry);
        }
        idx.legacy_migrated = true;
        idx.active_user_id = Some(user_id);
        self.save_accounts_index_locked(&idx)
    }

    fn remove_account_from_index(
        &self,
        user_id: i64,
        clear_active_if_none: bool,
    ) -> Result<bool, String> {
        let _g = lock_unpoisoned(&self.accounts_lock);
        let mut idx = self.try_load_accounts_index_locked()?;
        idx.accounts.retain(|a| a.user_id != user_id);
        if idx.active_user_id == Some(user_id) || (clear_active_if_none && idx.accounts.is_empty()) {
            idx.active_user_id = None;
        }
        let is_empty = idx.accounts.is_empty();
        self.save_accounts_index_locked(&idx)?;
        Ok(is_empty)
    }

    fn set_active_account_index(&self, active_user_id: Option<i64>) -> Result<(), String> {
        let _g = lock_unpoisoned(&self.accounts_lock);
        let mut idx = self.try_load_accounts_index_locked()?;
        idx.active_user_id = active_user_id;
        self.save_accounts_index_locked(&idx)
    }

    fn clear_ephemeral_account_caches(&self) {
        let _epoch_guard = lock_unpoisoned(&self.cache_epoch_lock);
        self.account_epoch.fetch_add(1, Ordering::SeqCst);
        lock_unpoisoned(&self.live_docs).clear();
        lock_unpoisoned(&self.live_photos).clear();
        lock_unpoisoned(&self.photo_bytes_cache).clear();
        lock_unpoisoned(&self.photo_cache_order).clear();
        lock_unpoisoned(&self.desc_meta).clear();
        lock_unpoisoned(&self.live_doc_order).clear();
    }

    async fn clear_auth_tokens_and_caches(&self) {
        *self.pending_phone_token.lock().await = None;
        *self.pending_2fa_token.lock().await = None;
        self.clear_ephemeral_account_caches();
    }

    async fn record_authorized_session(
        &self,
        session: &Arc<PersistentFileSession>,
        acct_uid_slot: &Arc<std::sync::atomic::AtomicI64>,
        user_id: i64,
        display_name: String,
        username: Option<String>,
    ) -> Result<(), String> {
        let home_dc = session.home_dc_id().unwrap_or(5).clamp(1, 5) as u8;
        let leaf = account_session_leaf_name(user_id)?;
        let target_path = self.data_dir.join(&leaf);
        let prev_path = session.current_path();
        let sess_clone = session.clone();
        let target_clone = target_path.clone();
        let slot_flag = self.fresh_slot_retired_flag(user_id);
        session.attach_external_retired(slot_flag);
        tokio::task::spawn_blocking(move || sess_clone.rebind_path_and_flush(target_clone))
            .await
            .map_err(|e| format!("持久化 Telegram 会话线程异常: {e}"))??;
        self.upsert_account_index(user_id, display_name, username, home_dc, leaf)?;
        acct_uid_slot.store(user_id, Ordering::SeqCst);
        if prev_path != target_path
            && prev_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == LEGACY_SESSION_FILE || n == STAGING_SESSION_FILE)
        {
            if let Err(e) = remove_non_symlink_file(&prev_path) {
                tracing::warn!("清理旧临时会话文件失败: {e}");
            }
        }
        Ok(())
    }

    pub fn load_saved_config(&self) -> Option<SavedConnectionConfig> {
        let raw = core_ports::fs_persist::read_and_upgrade_protected_secret_bytes(&self.config_path()).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    pub fn save_config(&self, cfg: &SavedConnectionConfig) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
        core_ports::fs_persist::write_protected_secret_bytes(&self.config_path(), &bytes)
    }

    /// 使用已保存的凭证自动重连并恢复登录态（应用启动时自动调用）
    pub async fn try_restore_saved_session(&self) -> Option<AuthState> {
        let cfg = self.load_saved_config()?;
        if cfg.api_id == FORBIDDEN_BUILTIN_API_ID {
            tracing::warn!("检测到已停用的内置 API ID ({FORBIDDEN_BUILTIN_API_ID})，已跳过自动恢复会话");
            return None;
        }
        let has_saved = {
            let _g = lock_unpoisoned(&self.accounts_lock);
            let Ok(idx) = self.try_load_accounts_index_locked() else {
                return None;
            };
            idx.active_user_id
                .and_then(|uid| idx.accounts.iter().find(|a| a.user_id == uid))
                .and_then(|a| self.valid_account_session_path(a))
                .is_some()
                || (!idx.legacy_migrated
                    && idx.accounts.is_empty()
                    && is_regular_non_symlink_file(&self.session_path()))
        };
        if !has_saved {
            return None;
        }
        self.connect_with_config(cfg).await.ok()
    }

    /// 配置 API ID / API Hash / SOCKS5 代理并建立真实 Telegram MTProto 连接
    pub async fn connect_with_config(
        &self,
        mut cfg: SavedConnectionConfig,
    ) -> Result<AuthState, String> {
        if cfg.api_id == FORBIDDEN_BUILTIN_API_ID {
            return Err("API_CREDENTIALS_REQUIRED::已停用内置公共 API ID (2040)，请前往 https://my.telegram.org/apps 申请并填写个人 API ID 与 API Hash".into());
        }
        if cfg.api_id <= 0 || cfg.api_hash.trim().len() < 16 {
            return Err("请填写从 https://my.telegram.org 获取的有效 API ID 与 API Hash".into());
        }
        cfg.api_hash = cfg.api_hash.trim().to_string();
        cfg.proxy_url = SavedConnectionConfig::normalize_proxy(cfg.proxy_url.as_deref());
        if cfg.download_dir.trim().is_empty() {
            cfg.download_dir = SavedConnectionConfig::default_download_dir();
        }
        let _op_guard = self.auth_op_lock.lock().await;
        let req_seq = self
            .connect_req_seq
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);

        let prev_snap = {
            let guard = self.conn.lock().await;
            guard
                .as_ref()
                .and_then(|c| c.session.snapshot_for_persist().map(|s| (c.session.clone(), s)))
        };
        if let Some((prev_sess, (seq, bytes))) = prev_snap {
            let _ = tokio::task::spawn_blocking(move || prev_sess.flush_snapshot_bytes(seq, &bytes)).await;
        }

        let (target_session_path, loaded_active_uid, is_fresh_staging) =
            self.resolve_startup_session_path()?;
        let session = if is_fresh_staging {
            Arc::new(PersistentFileSession::new_empty(target_session_path))
        } else if loaded_active_uid.is_some() {
            Arc::new(PersistentFileSession::try_load_existing(target_session_path)?)
        } else {
            Arc::new(PersistentFileSession::load_or_create(target_session_path)?)
        };
        let loaded_had_auth_keys = session.has_dc_auth_keys();
        session.attach_slot_io_lock(self.slot_io_lock.clone());
        let (client, runner_abort) = spawn_mtproto_pool(session.clone(), &cfg);

        // 校验连通性与当前会话是否已登录（12 秒超时保护，防止无代理卡死）
        let auth_check = tokio::time::timeout(
            std::time::Duration::from_secs(12),
            client.is_authorized(),
        )
        .await
        .map_err(|_| {
            runner_abort.abort();
            "连接 Telegram 服务器超时！国内网络请填写本地 SOCKS5 代理（如 Clash: 127.0.0.1:7890 或 v2rayN: 127.0.0.1:10808）".to_string()
        })?
        .map_err(|e| {
            runner_abort.abort();
            format!("连接 Telegram 失败: {e}（请检查 SOCKS5 代理端口是否开启）")
        })?;

        let mut authorized_me: Option<(i64, String, Option<String>)> = None;
        let state = if auth_check {
            match client.get_me().await {
                Ok(me) => {
                    let uid = me.id().bare_id_unchecked();
                    let dname = me.full_name();
                    let uname = me.username().map(|s| s.to_string());
                    if let Some(expected_uid) = loaded_active_uid {
                        if uid != expected_uid {
                            runner_abort.abort();
                            return Err("账号槽位 UID 校验不一致，已中止连接以保护本地会话".into());
                        }
                    }
                    authorized_me = Some((uid, dname.clone(), uname.clone()));
                    AuthState::Authorized {
                        user_id: uid,
                        display_name: dname,
                        username: uname,
                    }
                }
                Err(err) if is_auth_revoked_rpc_error(&err) => AuthState::LoggedOut,
                Err(err) => {
                    runner_abort.abort();
                    return Err(format!(
                        "读取账号信息失败（网络或代理异常，本地会话已保留）: {err}"
                    ));
                }
            }
        } else {
            AuthState::LoggedOut
        };

        let acct_uid_slot = Arc::new(std::sync::atomic::AtomicI64::new(0));
        if let Some((uid, dname, uname)) = authorized_me {
            if let Err(e) = self
                .record_authorized_session(&session, &acct_uid_slot, uid, dname, uname)
                .await
            {
                runner_abort.abort();
                return Err(e);
            }
        } else if let Some(revoked_uid) = loaded_active_uid {
            let staging_path = self.staging_session_path();
            let sess_clone = session.clone();
            let rebind_res = tokio::task::spawn_blocking(move || {
                sess_clone.rebind_path_and_flush(staging_path)
            })
            .await
            .map_err(|e| {
                runner_abort.abort();
                format!("隔离失效账号槽位线程异常: {e}")
            })?;
            if let Err(e) = rebind_res {
                runner_abort.abort();
                return Err(format!("未能将失效账号槽位隔离至独立会话，已中止连接: {e}"));
            }
            if loaded_had_auth_keys {
                let _ = self.remove_account_from_index(revoked_uid, false);
                if let Err(e) = self.remove_account_slot_file(revoked_uid) {
                    tracing::warn!("清理失效账号槽位文件失败: {e}");
                }
            }
        }

        if let Err(e) = self.save_config(&cfg) {
            runner_abort.abort();
            return Err(e);
        }

        let prev_uid = {
            let mut guard = self.conn.lock().await;
            let prev = guard
                .as_ref()
                .map(|c| c.account_user_id.load(Ordering::SeqCst))
                .unwrap_or(0);
            self.committed_req_seq.fetch_max(req_seq, Ordering::SeqCst);
            let gen = self.next_conn_gen.fetch_add(1, Ordering::Relaxed);
            if prev != acct_uid_slot.load(Ordering::SeqCst)
                || !matches!(state, AuthState::Authorized { .. })
            {
                self.min_valid_conn_gen.store(gen, Ordering::SeqCst);
            }
            *guard = Some(ConnectedClient {
                config: cfg.clone(),
                session,
                client,
                runner_abort,
                generation: gen,
                account_user_id: acct_uid_slot.clone(),
            });
            prev
        };
        let new_uid = acct_uid_slot.load(Ordering::SeqCst);
        if prev_uid != new_uid || !matches!(state, AuthState::Authorized { .. }) {
            self.clear_auth_tokens_and_caches().await;
        }
        Ok(state)
    }

    pub async fn begin_add_account(&self) -> Result<AuthState, String> {
        let cfg = self
            .load_saved_config()
            .ok_or_else(|| "请先填写 API ID / API Hash 并连接配置".to_string())?;
        if cfg.api_id == FORBIDDEN_BUILTIN_API_ID {
            return Err("API_CREDENTIALS_REQUIRED::已停用内置 API ID (2040)，请在连接向导中填写个人 API 凭据".to_string());
        }
        let _op_guard = self.auth_op_lock.lock().await;
        let req_seq = self
            .connect_req_seq
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);

        let prev_snap = {
            let guard = self.conn.lock().await;
            guard
                .as_ref()
                .and_then(|c| c.session.snapshot_for_persist().map(|s| (c.session.clone(), s)))
        };
        if let Some((prev_sess, (seq, bytes))) = prev_snap {
            let _ = tokio::task::spawn_blocking(move || prev_sess.flush_snapshot_bytes(seq, &bytes))
                .await;
        }

        let staging_path = self.staging_session_path();
        if let Err(e) = remove_non_symlink_file(&staging_path) {
            tracing::warn!("清理旧 staging 会话文件失败: {e}");
        }
        let session = Arc::new(PersistentFileSession::new_empty(staging_path));
        session.attach_slot_io_lock(self.slot_io_lock.clone());
        let (client, runner_abort) = spawn_mtproto_pool(session.clone(), &cfg);
        let acct_uid_slot = Arc::new(std::sync::atomic::AtomicI64::new(0));

        if let Err(e) = self.set_active_account_index(None) {
            runner_abort.abort();
            return Err(e);
        }
        {
            let mut guard = self.conn.lock().await;
            self.committed_req_seq.fetch_max(req_seq, Ordering::SeqCst);
            let gen = self.next_conn_gen.fetch_add(1, Ordering::Relaxed);
            self.min_valid_conn_gen.store(gen, Ordering::SeqCst);
            *guard = Some(ConnectedClient {
                config: cfg,
                session,
                client,
                runner_abort,
                generation: gen,
                account_user_id: acct_uid_slot,
            });
        }
        self.clear_auth_tokens_and_caches().await;
        Ok(AuthState::LoggedOut)
    }

    pub async fn switch_account(&self, target_user_id: i64) -> Result<AuthState, String> {
        let leaf = account_session_leaf_name(target_user_id)?;
        let _op_guard = self.auth_op_lock.lock().await;
        let target_path = self.data_dir.join(&leaf);
        {
            let _g = lock_unpoisoned(&self.accounts_lock);
            let idx = self.try_load_accounts_index_locked()?;
            let exists = idx
                .accounts
                .iter()
                .any(|a| a.user_id == target_user_id && a.session_file == leaf);
            if !exists || !is_regular_non_symlink_file(&target_path) {
                return Err("未找到该 Telegram 账号的本地会话文件，请重新登录添加".into());
            }
        }

        let already_same = {
            let guard = self.conn.lock().await;
            guard.as_ref().and_then(|c| {
                (!c.runner_abort.is_finished()
                    && c.account_user_id.load(Ordering::SeqCst) == target_user_id)
                    .then(|| c.client.clone())
            })
        };
        if let Some(cli) = already_same {
            if let Ok(me) = cli.get_me().await {
                let actual_uid = me.id().bare_id_unchecked();
                if actual_uid == target_user_id {
                    return Ok(AuthState::Authorized {
                        user_id: actual_uid,
                        display_name: me.full_name(),
                        username: me.username().map(|s| s.to_string()),
                    });
                }
            }
        }

        let cfg = self
            .load_saved_config()
            .ok_or_else(|| "缺少 API ID / API Hash 配置，请先完成连接配置".to_string())?;
        if cfg.api_id == FORBIDDEN_BUILTIN_API_ID {
            return Err("API_CREDENTIALS_REQUIRED::已停用内置 API ID (2040)，请在连接向导中填写个人 API 凭据".to_string());
        }
        let req_seq = self
            .connect_req_seq
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);

        let prev_snap = {
            let guard = self.conn.lock().await;
            guard
                .as_ref()
                .and_then(|c| c.session.snapshot_for_persist().map(|s| (c.session.clone(), s)))
        };
        if let Some((prev_sess, (seq, bytes))) = prev_snap {
            let _ = tokio::task::spawn_blocking(move || prev_sess.flush_snapshot_bytes(seq, &bytes))
                .await;
        }

        let session = Arc::new(PersistentFileSession::try_load_existing(&target_path)?);
        let loaded_had_auth_keys = session.has_dc_auth_keys();
        session.attach_slot_io_lock(self.slot_io_lock.clone());
        let (client, runner_abort) = spawn_mtproto_pool(session.clone(), &cfg);

        let auth_check = tokio::time::timeout(
            std::time::Duration::from_secs(12),
            client.is_authorized(),
        )
        .await
        .map_err(|_| {
            runner_abort.abort();
            "切换账号超时，请检查本机 SOCKS5 代理连接".to_string()
        })?
        .map_err(|e| {
            runner_abort.abort();
            format!("切换 Telegram 账号失败: {e}")
        })?;

        if !auth_check {
            runner_abort.abort();
            if loaded_had_auth_keys {
                let _ = self.remove_account_from_index(target_user_id, false);
                if let Err(e) = self.remove_account_slot_file(target_user_id) {
                    tracing::warn!("清理过期账号槽位文件失败: {e}");
                }
            }
            return Err("该 Telegram 账号会话已在手机端注销或过期，请重新扫码登录".into());
        }

        let me = match client.get_me().await {
            Ok(m) => m,
            Err(err) if is_auth_revoked_rpc_error(&err) => {
                runner_abort.abort();
                if loaded_had_auth_keys {
                    let _ = self.remove_account_from_index(target_user_id, false);
                    if let Err(e) = self.remove_account_slot_file(target_user_id) {
                        tracing::warn!("清理被撤销账号槽位文件失败: {e}");
                    }
                }
                return Err("该 Telegram 账号会话已被官方撤销或失效，请重新登录".into());
            }
            Err(e) => {
                runner_abort.abort();
                return Err(format!("读取切换目标账号信息失败（本地会话已保留）: {e}"));
            }
        };
        let actual_uid = me.id().bare_id_unchecked();
        if actual_uid != target_user_id {
            runner_abort.abort();
            return Err("目标槽位 UID 与账号索引不一致，已中止切换以保护本地会话".into());
        }
        let dname = me.full_name();
        let uname = me.username().map(|s| s.to_string());
        let acct_uid_slot = Arc::new(std::sync::atomic::AtomicI64::new(0));

        if let Err(e) = self
            .record_authorized_session(&session, &acct_uid_slot, actual_uid, dname.clone(), uname.clone())
            .await
        {
            runner_abort.abort();
            return Err(e);
        }

        {
            let mut guard = self.conn.lock().await;
            self.committed_req_seq.fetch_max(req_seq, Ordering::SeqCst);
            let gen = self.next_conn_gen.fetch_add(1, Ordering::Relaxed);
            self.min_valid_conn_gen.store(gen, Ordering::SeqCst);
            *guard = Some(ConnectedClient {
                config: cfg,
                session,
                client,
                runner_abort,
                generation: gen,
                account_user_id: acct_uid_slot,
            });
        }
        self.clear_auth_tokens_and_caches().await;
        Ok(AuthState::Authorized {
            user_id: actual_uid,
            display_name: dname,
            username: uname,
        })
    }

    pub async fn remove_saved_account(
        &self,
        target_user_id: i64,
    ) -> Result<(Option<AuthState>, bool), String> {
        if target_user_id <= 0 {
            return Err("无效的 Telegram 用户 ID".into());
        }
        let _op_guard = self.auth_op_lock.lock().await;
        let is_active = {
            let guard = self.conn.lock().await;
            guard
                .as_ref()
                .is_some_and(|c| c.account_user_id.load(Ordering::SeqCst) == target_user_id)
        };
        if is_active {
            return Ok((Some(self.logout_locked(Some(target_user_id)).await), true));
        }
        let is_empty = self.remove_account_from_index(target_user_id, true)?;
        self.remove_account_slot_file(target_user_id)?;
        if is_empty {
            remove_non_symlink_file(&self.session_path())?;
        }
        Ok((None, false))
    }

    pub async fn is_connected(&self) -> bool {
        self.conn.lock().await.is_some()
    }

    async fn acquire_live_connection(
        &self,
        failed_gen: Option<u64>,
        missing_err: &str,
    ) -> Result<(Client, Arc<PersistentFileSession>, SavedConnectionConfig, u64), String> {
        let (new_client, session, cfg, new_gen, bg_flush) = {
            let mut guard = self.conn.lock().await;
            let Some(existing) = guard.as_ref() else {
                return Err(missing_err.to_string());
            };
            if let Some(fg) = failed_gen {
                if fg < self.min_valid_conn_gen.load(Ordering::SeqCst) {
                    return Err("账号会话已切换或退出，已拒绝跨账号连接复用".into());
                }
            }
            let dead = existing.runner_abort.is_finished();
            let stale_gen = failed_gen.is_some_and(|fg| fg == existing.generation);
            if !dead && !stale_gen {
                return Ok((
                    existing.client.clone(),
                    existing.session.clone(),
                    existing.config.clone(),
                    existing.generation,
                ));
            }

            let old = guard.take().expect("checked as_ref above");
            let old_gen = old.generation;
            tracing::warn!(
                old_gen,
                dead,
                stale_gen,
                "检测到 MTProto SenderPoolRunner 已退出或请求通道断开，正在自动重建连接池"
            );
            let flush_snap = old.session.snapshot_for_persist();
            let session = old.session.clone();
            let cfg = old.config.clone();
            let account_user_id = old.account_user_id.clone();
            drop(old);

            let (new_client, new_abort) = spawn_mtproto_pool(session.clone(), &cfg);
            let new_gen = self.next_conn_gen.fetch_add(1, Ordering::Relaxed);
            *guard = Some(ConnectedClient {
                config: cfg.clone(),
                session: session.clone(),
                client: new_client.clone(),
                runner_abort: new_abort,
                generation: new_gen,
                account_user_id,
            });
            (new_client, session, cfg, new_gen, flush_snap)
        };

        if let Some((seq, bytes)) = bg_flush {
            let s_clone = session.clone();
            tokio::task::spawn_blocking(move || {
                s_clone.flush_snapshot_bytes(seq, &bytes);
            });
        }
        Ok((new_client, session, cfg, new_gen))
    }

    /// 请求或轮询官方二维码登录状态 (`auth.exportLoginToken`)
    pub async fn export_or_poll_qr_login(&self) -> Result<AuthState, String> {
        let (client, session, cfg, conn_gen) = self
            .acquire_live_connection(None, "请先填写 API ID / API Hash 并点击连接")
            .await?;
        let api_id = cfg.api_id;
        let api_hash = cfg.api_hash;

        let req = tl::functions::auth::ExportLoginToken {
            api_id,
            api_hash,
            except_ids: Vec::new(),
        };

        let resp = tokio::time::timeout(std::time::Duration::from_secs(10), client.invoke(&req))
            .await
            .map_err(|_| "请求二维码超时，请检查代理连接".to_string())?;

        match resp {
            Ok(tl::enums::auth::LoginToken::Token(tok)) => {
                let encoded = URL_SAFE_NO_PAD.encode(&tok.token);
                let qr_link = format!("tg://login?token={encoded}");
                let qr_svg = render_qr_svg(&qr_link)?;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i32)
                    .unwrap_or(0);
                let state = AuthState::WaitingQrConfirmation {
                    qr_link,
                    qr_svg,
                    expires_in_secs: (tok.expires - now).max(5),
                };
                Ok(state)
            }
            Ok(tl::enums::auth::LoginToken::MigrateTo(mig)) => {
                // 关键跨数据中心迁移处理（+86 等亚洲账号通常在 DC5，默认连接在 DC2）
                let _ = session.set_home_dc_id(mig.dc_id).await;
                let import_res = client
                    .invoke_in_dc(
                        mig.dc_id,
                        &tl::functions::auth::ImportLoginToken { token: mig.token },
                    )
                    .await;
                self.handle_post_qr_import(client, session, conn_gen, import_res).await
            }
            Ok(tl::enums::auth::LoginToken::Success(succ)) => {
                self.finalize_authorization_enum(&client, &session, conn_gen, succ.authorization)
                    .await
            }
            Err(err) if err.is("SESSION_PASSWORD_NEEDED") => {
                self.transition_to_2fa(&client, conn_gen).await
            }
            Err(err) => Err(format!("获取二维码失败: {err}")),
        }
    }

    async fn handle_post_qr_import(
        &self,
        client: Client,
        session: Arc<PersistentFileSession>,
        conn_gen: u64,
        res: Result<tl::enums::auth::LoginToken, grammers_mtsender::InvocationError>,
    ) -> Result<AuthState, String> {
        match res {
            Ok(tl::enums::auth::LoginToken::Success(succ)) => {
                self.finalize_authorization_enum(&client, &session, conn_gen, succ.authorization)
                    .await
            }
            Err(err) if err.is("SESSION_PASSWORD_NEEDED") => {
                self.transition_to_2fa(&client, conn_gen).await
            }
            Ok(_) => Err("二维码状态仍在同步，请稍候重试".into()),
            Err(e) => Err(format!("跨数据中心导入扫码登录失败: {e}")),
        }
    }

    async fn current_account_uid_slot(
        &self,
        session: &Arc<PersistentFileSession>,
        expected_gen: u64,
    ) -> Option<Arc<std::sync::atomic::AtomicI64>> {
        let guard = self.conn.lock().await;
        guard
            .as_ref()
            .filter(|c| c.generation == expected_gen && Arc::ptr_eq(&c.session, session))
            .map(|c| c.account_user_id.clone())
    }

    async fn is_generation_current(&self, expected_gen: u64) -> bool {
        let guard = self.conn.lock().await;
        guard.as_ref().is_some_and(|c| c.generation == expected_gen)
    }

    async fn finalize_authorization_enum(
        &self,
        client: &Client,
        session: &Arc<PersistentFileSession>,
        conn_gen: u64,
        auth_enum: tl::enums::auth::Authorization,
    ) -> Result<AuthState, String> {
        match auth_enum {
            tl::enums::auth::Authorization::Authorization(_auth) => {
                let me = client
                    .get_me()
                    .await
                    .map_err(|e| format!("读取用户信息失败: {e}"))?;
                let uid = me.id().bare_id_unchecked();
                let dname = me.full_name();
                let uname = me.username().map(|s| s.to_string());
                if let Ok(Some(pref)) = me.to_ref().await {
                    let _ = session
                        .cache_peer(PeerInfo::User {
                            id: uid,
                            auth: Some(pref.auth),
                            bot: Some(me.is_bot()),
                            is_self: Some(true),
                        })
                        .await;
                }
                let _op_guard = self.auth_op_lock.lock().await;
                let Some(slot) = self.current_account_uid_slot(session, conn_gen).await else {
                    return Err("登录会话已被切换或注销，请重试".into());
                };
                self.record_authorized_session(session, &slot, uid, dname.clone(), uname.clone())
                    .await?;
                Ok(AuthState::Authorized {
                    user_id: uid,
                    display_name: dname,
                    username: uname,
                })
            }
            tl::enums::auth::Authorization::SignUpRequired(_) => {
                Err("该账号尚未注册，请先在官方手机端注册 Telegram".into())
            }
        }
    }

    async fn transition_to_2fa(&self, client: &Client, conn_gen: u64) -> Result<AuthState, String> {
        let pw_raw: tl::types::account::Password = client
            .invoke(&tl::functions::account::GetPassword {})
            .await
            .map_err(|e| format!("读取两步验证参数失败: {e}"))?
            .into();
        let hint = pw_raw.hint.clone().unwrap_or_default();
        let token = PasswordToken::new(pw_raw);
        let _op_guard = self.auth_op_lock.lock().await;
        if !self.is_generation_current(conn_gen).await {
            return Err("登录会话已被切换或注销，请重试".into());
        }
        *self.pending_2fa_token.lock().await = Some((conn_gen, token));
        Ok(AuthState::WaitingTwoFactorPassword { hint })
    }

    /// 发送手机号登录验证码
    pub async fn send_phone_code(&self, phone: &str) -> Result<AuthState, String> {
        let (client, _session, cfg, conn_gen) = self
            .acquire_live_connection(None, "请先配置 API ID / API Hash 并连接")
            .await?;
        let api_hash = cfg.api_hash;

        let clean_phone = phone.trim();
        let token = tokio::time::timeout(
            std::time::Duration::from_secs(12),
            client.request_login_code(clean_phone, &api_hash),
        )
        .await
        .map_err(|_| "发送验证码超时，请检查代理设置".to_string())?
        .map_err(|e| format!("发送验证码失败: {e}"))?;

        let _op_guard = self.auth_op_lock.lock().await;
        if !self.is_generation_current(conn_gen).await {
            return Err("登录会话已被切换或注销，请重试".into());
        }
        *self.pending_phone_token.lock().await = Some((conn_gen, token));
        Ok(AuthState::WaitingVerificationCode {
            phone_masked: clean_phone.to_string(),
        })
    }

    /// 提交手机号收到的 5 位验证码
    pub async fn verify_phone_code(&self, code: &str) -> Result<AuthState, String> {
        let (client, session, _cfg, conn_gen) = self
            .acquire_live_connection(None, "未建立连接")
            .await?;

        let token_guard = self.pending_phone_token.lock().await;
        let (tok_gen, login_token) = token_guard
            .as_ref()
            .ok_or_else(|| "请先点击发送验证码".to_string())?;
        if *tok_gen != conn_gen {
            return Err("登录会话已切换，请重新发送验证码".into());
        }

        match client.sign_in(login_token, code.trim()).await {
            Ok(user) => {
                drop(token_guard);
                let uid = user.id().bare_id_unchecked();
                let dname = user.full_name();
                let uname = user.username().map(|s| s.to_string());
                let _op_guard = self.auth_op_lock.lock().await;
                let Some(slot) = self.current_account_uid_slot(&session, conn_gen).await else {
                    return Err("登录会话已被切换或注销，请重试".into());
                };
                *self.pending_phone_token.lock().await = None;
                self.record_authorized_session(&session, &slot, uid, dname.clone(), uname.clone())
                    .await?;
                Ok(AuthState::Authorized {
                    user_id: uid,
                    display_name: dname,
                    username: uname,
                })
            }
            Err(SignInError::PasswordRequired(pw_tok)) => {
                let hint = pw_tok.hint().unwrap_or("").to_string();
                drop(token_guard);
                let _op_guard = self.auth_op_lock.lock().await;
                if !self.is_generation_current(conn_gen).await {
                    return Err("登录会话已被切换或注销，请重试".into());
                }
                *self.pending_phone_token.lock().await = None;
                *self.pending_2fa_token.lock().await = Some((conn_gen, pw_tok));
                Ok(AuthState::WaitingTwoFactorPassword { hint })
            }
            Err(SignInError::InvalidCode) => Err("验证码错误或已失效，请核对后重试".into()),
            Err(other) => Err(format!("验证码登录失败: {other}")),
        }
    }

    /// 提交两步验证密码 (SRP 2FA)
    pub async fn verify_2fa_password(&self, password: &str) -> Result<AuthState, String> {
        let (client, session, _cfg, conn_gen) = self
            .acquire_live_connection(None, "未建立连接")
            .await?;

        let pw_tok = {
            let mut guard = self.pending_2fa_token.lock().await;
            let (tok_gen, tok) = guard
                .take()
                .ok_or_else(|| "当前没有待验证的 2FA 会话".to_string())?;
            if tok_gen != conn_gen {
                return Err("登录会话已切换，请重新登录".into());
            }
            tok
        };

        match client.check_password(pw_tok, password.as_bytes()).await {
            Ok(user) => {
                let uid = user.id().bare_id_unchecked();
                let dname = user.full_name();
                let uname = user.username().map(|s| s.to_string());
                let _op_guard = self.auth_op_lock.lock().await;
                let Some(slot) = self.current_account_uid_slot(&session, conn_gen).await else {
                    return Err("登录会话已被切换或注销，请重试".into());
                };
                self.record_authorized_session(&session, &slot, uid, dname.clone(), uname.clone())
                    .await?;
                Ok(AuthState::Authorized {
                    user_id: uid,
                    display_name: dname,
                    username: uname,
                })
            }
            Err(SignInError::InvalidPassword(returned_tok)) => {
                let _op_guard = self.auth_op_lock.lock().await;
                if self.is_generation_current(conn_gen).await {
                    *self.pending_2fa_token.lock().await = Some((conn_gen, returned_tok));
                }
                Err("两步验证密码不正确，请重新输入".into())
            }
            Err(other) => Err(format!("两步验证失败: {other}")),
        }
    }

    async fn logout_locked(&self, expect_uid: Option<i64>) -> AuthState {
        let req_seq = self
            .connect_req_seq
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
        let taken = {
            let mut guard = self.conn.lock().await;
            self.committed_req_seq.fetch_max(req_seq, Ordering::SeqCst);
            let taken_inner = if let Some(expected) = expect_uid {
                if !guard
                    .as_ref()
                    .is_some_and(|c| c.account_user_id.load(Ordering::SeqCst) == expected)
                {
                    None
                } else {
                    guard.take()
                }
            } else {
                guard.take()
            };
            if taken_inner.is_some() {
                let floor = self.next_conn_gen.load(Ordering::Relaxed);
                self.min_valid_conn_gen.fetch_max(floor, Ordering::SeqCst);
            }
            taken_inner
        };
        if let Some(conn) = taken {
            let uid = conn.account_user_id.load(Ordering::SeqCst);
            if let Err(e) = conn.client.sign_out().await {
                tracing::warn!("Telegram 服务端 sign_out 失败（仍将继续清理本地会话）: {e}");
            }
            if let Err(e) = conn.session.clear_disk() {
                tracing::warn!("清理活跃会话磁盘文件失败: {e}");
            }
            if uid > 0 {
                match self.remove_account_from_index(uid, true) {
                    Ok(true) => {
                        if let Err(e) = remove_non_symlink_file(&self.session_path()) {
                            tracing::warn!("清理遗留 legacy 会话文件失败: {e}");
                        }
                    }
                    Ok(false) => {}
                    Err(e) => tracing::warn!("更新多账号索引失败: {e}"),
                }
                if let Err(e) = self.remove_account_slot_file(uid) {
                    tracing::warn!("删除账号槽位文件失败: {e}");
                }
            } else if let Err(e) = self.set_active_account_index(None) {
                tracing::warn!("清空活跃账号索引失败: {e}");
            }
        } else if expect_uid.is_none() {
            if let Err(e) = self.set_active_account_index(None) {
                tracing::warn!("清空活跃账号索引失败: {e}");
            }
        }
        if let Err(e) = remove_non_symlink_file(&self.staging_session_path()) {
            tracing::warn!("清理 staging 会话文件失败: {e}");
        }
        self.clear_auth_tokens_and_caches().await;
        AuthState::LoggedOut
    }

    pub async fn logout(&self) -> AuthState {
        let _op_guard = self.auth_op_lock.lock().await;
        self.logout_locked(None).await
    }

    /// 解析真实 Telegram 公开链接、私密群链接 (`t.me/c/...`) 或 `Saved Messages`
    pub async fn resolve_link(
        &self,
        link: &TelegramLink,
        raw_url: &str,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        let start_epoch = self.account_epoch();
        let (client, session, _cfg, conn_gen) = self
            .acquire_live_connection(None, "请先打开账号窗口配置 API ID 并登录 Telegram")
            .await
            .map_err(PortError::AuthRequired)?;

        match self.resolve_link_once(&client, &session, link, raw_url, start_epoch).await {
            Ok(items) => {
                if self.account_epoch() != start_epoch {
                    return Err(PortError::Engine("账号已切换或退出，已取消过期解析结果".into()));
                }
                Ok(items)
            }
            Err(err) if is_dropped_runner_error(&err.to_string()) => {
                if self.account_epoch() != start_epoch {
                    return Err(PortError::Engine("账号已切换或退出，已中止旧会话重试".into()));
                }
                let (retry_client, retry_session, _cfg, _new_gen) = self
                    .acquire_live_connection(
                        Some(conn_gen),
                        "请先打开账号窗口配置 API ID 并登录 Telegram",
                    )
                    .await
                    .map_err(PortError::AuthRequired)?;
                if self.account_epoch() != start_epoch {
                    return Err(PortError::Engine("账号已切换或退出，已中止旧会话重试".into()));
                }
                let items = self
                    .resolve_link_once(&retry_client, &retry_session, link, raw_url, start_epoch)
                    .await?;
                if self.account_epoch() != start_epoch {
                    return Err(PortError::Engine("账号已切换或退出，已取消过期解析结果".into()));
                }
                Ok(items)
            }
            Err(err) => Err(err),
        }
    }

    async fn resolve_link_once(
        &self,
        client: &Client,
        session: &Arc<PersistentFileSession>,
        link: &TelegramLink,
        raw_url: &str,
        expected_epoch: u64,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        let is_single = TelegramLink::is_single_query(raw_url);
        let mut results = Vec::new();
        match link {
            TelegramLink::SavedMessages { limit } => {
                let me = client
                    .get_me()
                    .await
                    .map_err(|e| PortError::Engine(format!("获取本人信息失败: {e}")))?;
                let me_ref = me
                    .to_ref()
                    .await
                    .map_err(|e| PortError::Engine(format!("构造本人引用失败: {e}")))?
                    .ok_or_else(|| PortError::Engine("无法获取当前用户会话引用".into()))?;
                let mut iter = client.iter_messages(me_ref);
                let mut scanned = 0usize;
                while let Some(msg) = iter
                    .next()
                    .await
                    .map_err(|e| PortError::Engine(format!("读取收藏夹失败: {e}")))?
                {
                    scanned += 1;
                    if let Some(desc) =
                        self.extract_video_from_message(&msg, "我的收藏夹 (Saved Messages)", false, "tg://saved", expected_epoch)
                    {
                        results.push(desc);
                        if results.len() >= *limit {
                            break;
                        }
                    }
                    if scanned >= 120 {
                        break;
                    }
                }
            }
            TelegramLink::PublicPost {
                username,
                message_id,
                comment_id,
            } => {
                let peer = client
                    .resolve_username(username)
                    .await
                    .map_err(|e| guest_or_engine(&format!("解析公开频道 @{username} 失败"), &e))?
                    .ok_or_else(|| PortError::NotFound(format!("找不到频道 @{username}")))?;
                session.flush_to_disk();

                let peer_ref = peer
                    .to_ref()
                    .await
                    .map_err(|e| PortError::Engine(format!("构造频道引用失败: {e}")))?
                    .ok_or_else(|| PortError::NotFound(format!("无法访问频道 @{username}")))?;

                if let Some(cid) = comment_id {
                    let (mut disc_peer, mut disc_ref, root_cap) = self
                        .resolve_discussion_peer(client, session, &peer, peer_ref, *message_id as i32, *cid)
                        .await?;
                    let disc_noforwards = peer_has_noforwards(&disc_peer);
                    let label = format!("公开频道 @{username} · 评论 #{cid}");
                    let err_ctx = format!("拉取频道 @{username} 评论 #{cid} 失败");
                    results = match self
                        .fetch_videos_for_target(
                            client,
                            disc_ref,
                            *cid as i32,
                            is_single,
                            root_cap.as_deref(),
                            &label,
                            disc_noforwards,
                            raw_url,
                            &err_ctx,
                            expected_epoch,
                        )
                        .await
                    {
                        Ok(items) => items,
                        Err(PortError::Engine(ref msg))
                            if (msg.contains("CHANNEL_PRIVATE") || msg.contains("CHANNEL_INVALID"))
                                && disc_ref.id.kind() == PeerKind::Channel =>
                        {
                            if let Ok(joined) = self
                                .find_joined_private_peer_in_dialogs(
                                    client,
                                    session,
                                    disc_ref.id.bare_id_unchecked(),
                                )
                                .await
                            {
                                if let Ok(Some(fresh_ref)) = joined.to_ref().await {
                                    disc_peer = joined;
                                    disc_ref = fresh_ref;
                                    let fresh_noforwards = peer_has_noforwards(&disc_peer);
                                    self.fetch_videos_for_target(
                                        client,
                                        disc_ref,
                                        *cid as i32,
                                        is_single,
                                        root_cap.as_deref(),
                                        &label,
                                        fresh_noforwards,
                                        raw_url,
                                        &err_ctx,
                                        expected_epoch,
                                    )
                                    .await?
                                } else {
                                    return Err(PortError::Engine(msg.clone()));
                                }
                            } else {
                                return Err(PortError::Engine(msg.clone()));
                            }
                        }
                        Err(e) => return Err(e),
                    };
                } else {
                    let chat_noforwards = peer_has_noforwards(&peer);
                    let label = format!("公开频道 @{username}");
                    results = self
                        .fetch_videos_for_target(
                            client,
                            peer_ref,
                            *message_id as i32,
                            is_single,
                            None,
                            &label,
                            chat_noforwards,
                            raw_url,
                            &format!("拉取消息 #{message_id} 失败"),
                            expected_epoch,
                        )
                        .await?;
                }
            }
            TelegramLink::PrivatePost {
                internal_chat_id,
                message_id,
                comment_id,
                ..
            } => {
                let target_peer = self
                    .find_joined_private_peer(client, session, *internal_chat_id)
                    .await?;
                let target_ref = target_peer
                    .to_ref()
                    .await
                    .map_err(|e| PortError::Engine(format!("构造私密群引用失败: {e}")))?
                    .ok_or_else(|| PortError::NotFound("无权访问该私密群".into()))?;
                let base_name = target_peer.name().unwrap_or("已加入群聊").to_string();

                if let Some(cid) = comment_id {
                    let (mut disc_peer, mut disc_ref, root_cap) = self
                        .resolve_discussion_peer(
                            client,
                            session,
                            &target_peer,
                            target_ref,
                            *message_id as i32,
                            *cid,
                        )
                        .await?;
                    let disc_noforwards = peer_has_noforwards(&disc_peer);
                    let label = format!("私密群组 {base_name} · 评论 #{cid}");
                    let err_ctx = format!("拉取私密群评论 #{cid} 失败");
                    results = match self
                        .fetch_videos_for_target(
                            client,
                            disc_ref,
                            *cid as i32,
                            is_single,
                            root_cap.as_deref(),
                            &label,
                            disc_noforwards,
                            raw_url,
                            &err_ctx,
                            expected_epoch,
                        )
                        .await
                    {
                        Ok(items) => items,
                        Err(PortError::Engine(ref msg))
                            if (msg.contains("CHANNEL_PRIVATE") || msg.contains("CHANNEL_INVALID"))
                                && disc_ref.id.kind() == PeerKind::Channel =>
                        {
                            if let Ok(joined) = self
                                .find_joined_private_peer_in_dialogs(
                                    client,
                                    session,
                                    disc_ref.id.bare_id_unchecked(),
                                )
                                .await
                            {
                                if let Ok(Some(fresh_ref)) = joined.to_ref().await {
                                    disc_peer = joined;
                                    disc_ref = fresh_ref;
                                    let fresh_noforwards = peer_has_noforwards(&disc_peer);
                                    self.fetch_videos_for_target(
                                        client,
                                        disc_ref,
                                        *cid as i32,
                                        is_single,
                                        root_cap.as_deref(),
                                        &label,
                                        fresh_noforwards,
                                        raw_url,
                                        &err_ctx,
                                        expected_epoch,
                                    )
                                    .await?
                                } else {
                                    return Err(PortError::Engine(msg.clone()));
                                }
                            } else {
                                return Err(PortError::Engine(msg.clone()));
                            }
                        }
                        Err(e) => return Err(e),
                    };
                } else {
                    let chat_noforwards = peer_has_noforwards(&target_peer);
                    let label = format!("私密群组 {base_name}");
                    results = self
                        .fetch_videos_for_target(
                            client,
                            target_ref,
                            *message_id as i32,
                            is_single,
                            None,
                            &label,
                            chat_noforwards,
                            raw_url,
                            "拉取私密群消息失败",
                            expected_epoch,
                        )
                        .await?;
                }
            }
        }

        if results.is_empty() {
            return Err(PortError::NotFound(
                "该消息中未找到视频文件（请确认链接指向具体的视频消息，而非纯文本消息）".into(),
            ));
        }

        Ok(results)
    }

    async fn find_joined_private_peer(
        &self,
        client: &Client,
        session: &Arc<PersistentFileSession>,
        internal_chat_id: i64,
    ) -> Result<Peer, PortError> {
        let target_id = PeerId::channel_unchecked(internal_chat_id);
        if let Ok(Some(cached)) = session.peer(target_id).await {
            if let Some(auth) = cached.auth() {
                let pref = grammers_session::types::PeerRef {
                    id: target_id,
                    auth,
                };
                if let Ok(peer) = client.resolve_peer(pref).await {
                    return Ok(peer);
                }
            }
        }

        self.find_joined_private_peer_in_dialogs(client, session, internal_chat_id)
            .await
    }

    async fn find_joined_private_peer_in_dialogs(
        &self,
        client: &Client,
        session: &Arc<PersistentFileSession>,
        internal_chat_id: i64,
    ) -> Result<Peer, PortError> {
        let target_id = PeerId::channel_unchecked(internal_chat_id);
        // 若本地尚未缓存或 cached auth 失效，自动遍历本人已加入会话列表完成定位与缓存
        let mut dialogs = client.iter_dialogs();
        let mut checked = 0usize;
        while let Some(dialog) = dialogs
            .next()
            .await
            .map_err(|e| PortError::Engine(format!("扫描已加入群组列表失败: {e}")))?
        {
            checked += 1;
            let p = dialog.peer().clone();
            if p.id() == target_id || p.id().bare_id_unchecked() == internal_chat_id {
                if let Ok(Some(pref)) = p.to_ref().await {
                    let kind = match &p {
                        Peer::Channel(c) => <grammers_session::types::ChannelKind as TryFrom<
                            &tl::types::Channel,
                        >>::try_from(&c.raw)
                        .ok(),
                        Peer::Group(g) => match &g.raw {
                            tl::enums::Chat::Channel(ch) => {
                                <grammers_session::types::ChannelKind as TryFrom<
                                    &tl::types::Channel,
                                >>::try_from(ch)
                                .ok()
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(bare) = p.id().bare_id() {
                        if matches!(p, Peer::Channel(_) | Peer::Group(_)) {
                            let _ = session
                                .cache_peer(PeerInfo::Channel {
                                    id: bare,
                                    auth: Some(pref.auth),
                                    kind,
                                })
                                .await;
                        }
                    }
                }
                session.flush_to_disk();
                return Ok(p);
            }
            if checked >= 1500 {
                break;
            }
        }

        Err(PortError::NotFound(format!(
            "在当前登录账号的会话列表中未找到私密群 {internal_chat_id}（请确保当前账号已加入该群）"
        )))
    }

    async fn materialize_discussion_chat(
        &self,
        client: &Client,
        session: &Arc<PersistentFileSession>,
        chat: tl::enums::Chat,
    ) -> Option<(Peer, PeerRef)> {
        let bare_id = chat.id();
        let is_inaccessible_or_min = matches!(
            &chat,
            tl::enums::Chat::Empty(_)
                | tl::enums::Chat::Forbidden(_)
                | tl::enums::Chat::ChannelForbidden(_)
                | tl::enums::Chat::CommunityForbidden(_)
        ) || matches!(&chat, tl::enums::Chat::Channel(c) if c.min);

        if !is_inaccessible_or_min {
            let disc_peer = Peer::from_raw(client, chat);
            let _ = session.cache_peer(PeerInfo::from(&disc_peer)).await;
            if let Ok(Some(valid_ref)) = disc_peer.to_ref().await {
                session.flush_to_disk();
                return Some((disc_peer, valid_ref));
            }
        }

        if let Ok(joined) = self.find_joined_private_peer(client, session, bare_id).await {
            if let Ok(Some(valid_ref)) = joined.to_ref().await {
                return Some((joined, valid_ref));
            }
        }
        None
    }

    async fn resolve_discussion_peer(
        &self,
        client: &Client,
        session: &Arc<PersistentFileSession>,
        source_peer: &Peer,
        channel_ref: PeerRef,
        post_msg_id: i32,
        comment_id: i64,
    ) -> Result<(Peer, PeerRef, Option<String>), PortError> {
        match client
            .invoke(&tl::functions::messages::GetDiscussionMessage {
                peer: tl::enums::InputPeer::from(channel_ref),
                msg_id: post_msg_id,
            })
            .await
        {
            Ok(tl::enums::messages::DiscussionMessage::Message(dm)) => {
                let root_caption = dm.messages.iter().find_map(|m| match m {
                    tl::enums::Message::Message(msg) if !msg.message.trim().is_empty() => {
                        Some(msg.message.clone())
                    }
                    _ => None,
                });
                let msg_peer_id = dm.messages.iter().find_map(|m| match m {
                    tl::enums::Message::Message(msg) => Some(PeerId::from(&msg.peer_id)),
                    _ => None,
                });
                let disc_chat = dm
                    .chats
                    .iter()
                    .find(|c| Some(PeerRef::from(*c).id) == msg_peer_id)
                    .cloned()
                    .or_else(|| {
                        dm.chats
                            .into_iter()
                            .find(|c| PeerRef::from(c).id != channel_ref.id)
                    });
                if let Some(chat) = disc_chat {
                    if let Some((disc_peer, disc_ref)) =
                        self.materialize_discussion_chat(client, session, chat).await
                    {
                        return Ok((disc_peer, disc_ref, root_caption));
                    }
                }
            }
            Err(e) if is_fatal_or_dropped_rpc(&e) => {
                return Err(guest_or_engine("查询关联评论群失败", &e));
            }
            Err(_) => {}
        }

        let mut post_caption: Option<String> = None;
        let mut replies_linked_id: Option<i64> = None;
        let start_id = (post_msg_id - 10).max(1);
        let end_id = post_msg_id.saturating_add(10);
        let probe_ids: Vec<i32> = (start_id..=end_id).collect();
        if let Ok(batch) = client.get_messages_by_id(channel_ref, &probe_ids).await {
            let msgs: Vec<Message> = batch.into_iter().flatten().collect();
            let target_gid = msgs
                .iter()
                .find(|m| m.id() == post_msg_id)
                .and_then(|m| m.grouped_id());

            let relevant: Vec<&Message> = if let Some(gid) = target_gid {
                msgs.iter()
                    .filter(|m| m.grouped_id() == Some(gid))
                    .collect()
            } else {
                msgs.iter().filter(|m| m.id() == post_msg_id).collect()
            };

            post_caption = relevant.iter().find_map(|m| {
                let txt = m.text().trim();
                (!txt.is_empty()).then(|| m.text().to_string())
            });

            for m in &relevant {
                if let tl::enums::Message::Message(raw_m) = &m.raw {
                    if let Some(tl::enums::MessageReplies::Replies(r)) = &raw_m.replies {
                        if let Some(cid) = r.channel_id {
                            replies_linked_id = Some(cid);
                        }
                        if raw_m.id != post_msg_id {
                            if let Ok(tl::enums::messages::DiscussionMessage::Message(dm)) = client
                                .invoke(&tl::functions::messages::GetDiscussionMessage {
                                    peer: tl::enums::InputPeer::from(channel_ref),
                                    msg_id: raw_m.id,
                                })
                                .await
                            {
                                let sibling_cap = dm
                                    .messages
                                    .iter()
                                    .find_map(|mm| match mm {
                                        tl::enums::Message::Message(msg)
                                            if !msg.message.trim().is_empty() =>
                                        {
                                            Some(msg.message.clone())
                                        }
                                        _ => None,
                                    })
                                    .or_else(|| post_caption.clone());
                                let msg_peer_id = dm.messages.iter().find_map(|mm| match mm {
                                    tl::enums::Message::Message(msg) => {
                                        Some(PeerId::from(&msg.peer_id))
                                    }
                                    _ => None,
                                });
                                let disc_chat = dm
                                    .chats
                                    .iter()
                                    .find(|c| Some(PeerRef::from(*c).id) == msg_peer_id)
                                    .cloned()
                                    .or_else(|| {
                                        dm.chats
                                            .into_iter()
                                            .find(|c| PeerRef::from(c).id != channel_ref.id)
                                    });
                                if let Some(chat) = disc_chat {
                                    if let Some((disc_peer, disc_ref)) = self
                                        .materialize_discussion_chat(client, session, chat)
                                        .await
                                    {
                                        return Ok((disc_peer, disc_ref, sibling_cap));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut discovered_linked_id = replies_linked_id;
        let input_ch = tl::enums::InputChannel::from(channel_ref);
        if !matches!(input_ch, tl::enums::InputChannel::Empty) {
            match client
                .invoke(&tl::functions::channels::GetFullChannel { channel: input_ch })
                .await
            {
                Ok(tl::enums::messages::ChatFull::Full(full)) => {
                    if let tl::enums::ChatFull::ChannelFull(cf) = full.full_chat {
                        if let Some(linked_id) = cf.linked_chat_id {
                            discovered_linked_id = Some(linked_id);
                            if let Some(chat) = full.chats.into_iter().find(|c| c.id() == linked_id)
                            {
                                if let Some((disc_peer, disc_ref)) =
                                    self.materialize_discussion_chat(client, session, chat).await
                                {
                                    return Ok((disc_peer, disc_ref, post_caption));
                                }
                            }
                        }
                    }
                }
                Err(e) if is_fatal_or_dropped_rpc(&e) => {
                    return Err(guest_or_engine("获取频道关联讨论群失败", &e));
                }
                Err(_) => {}
            }
        }

        if let Some(linked_id) = discovered_linked_id {
            if let Ok(joined) = self.find_joined_private_peer(client, session, linked_id).await {
                if let Ok(Some(disc_ref)) = joined.to_ref().await {
                    return Ok((joined, disc_ref, post_caption));
                }
            }
            return Err(PortError::NotFound(format!(
                "该频道的关联评论群 (c/{linked_id}) 为私密群组，当前登录账号尚未加入该评论群，无法读取评论 #{comment_id}"
            )));
        }

        if matches!(source_peer, Peer::Group(_)) {
            return Ok((source_peer.clone(), channel_ref, post_caption));
        }

        Err(PortError::NotFound(format!(
            "该频道未开启或无法访问关联评论群，无法定位评论 #{comment_id}"
        )))
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_videos_for_target(
        &self,
        client: &Client,
        target_ref: PeerRef,
        target_msg_id: i32,
        is_single: bool,
        root_fallback_caption: Option<&str>,
        source_label: &str,
        chat_noforwards: bool,
        raw_url: &str,
        err_context: &str,
        expected_epoch: u64,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        let primary_msgs = client
            .get_messages_by_id(target_ref, &[target_msg_id])
            .await
            .map_err(|e| guest_or_engine(err_context, &e))?;

        let Some(primary) = primary_msgs.into_iter().flatten().next() else {
            return Ok(Vec::new());
        };

        let Some(gid) = primary.grouped_id() else {
            return Ok(self
                .extract_video_from_message_with_caption(
                    &primary,
                    root_fallback_caption,
                    source_label,
                    chat_noforwards,
                    raw_url,
                    expected_epoch,
                )
                .into_iter()
                .collect());
        };

        let start_id = (target_msg_id - 10).max(1);
        let end_id = target_msg_id.saturating_add(10);
        let ids: Vec<i32> = (start_id..=end_id).collect();
        let group_msgs: Vec<Message> = match client.get_messages_by_id(target_ref, &ids).await {
            Ok(batch) => {
                let mut filtered: Vec<Message> = batch
                    .into_iter()
                    .flatten()
                    .filter(|m| m.grouped_id() == Some(gid))
                    .collect();
                filtered.sort_by_key(|m| m.id());
                if filtered.is_empty() {
                    vec![primary]
                } else {
                    filtered
                }
            }
            Err(e) if is_fatal_or_dropped_rpc(&e) => {
                return Err(guest_or_engine(err_context, &e));
            }
            Err(_) => vec![primary],
        };

        let album_caption: Option<String> = group_msgs
            .iter()
            .find_map(|m| (!m.text().trim().is_empty()).then(|| m.text().to_string()))
            .or_else(|| root_fallback_caption.map(str::to_string));

        if is_single {
            let single_desc = group_msgs
                .iter()
                .find(|m| m.id() == target_msg_id)
                .and_then(|exact_msg| {
                    self.extract_video_from_message_with_caption(
                        exact_msg,
                        album_caption.as_deref(),
                        source_label,
                        chat_noforwards,
                        raw_url,
                        expected_epoch,
                    )
                });
            return Ok(single_desc.into_iter().collect());
        }

        let video_candidates: Vec<&Message> = group_msgs
            .iter()
            .filter(|m| is_supported_media_message(m))
            .collect();
        let multi = video_candidates.len() > 1;
        let mut out = Vec::with_capacity(video_candidates.len());
        for (idx, m) in video_candidates.into_iter().enumerate() {
            let part_cap = if multi && m.text().trim().is_empty() {
                album_caption
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!("{s} (P{})", idx + 1))
            } else {
                None
            };
            let fallback_cap = part_cap.as_deref().or(album_caption.as_deref());
            if let Some(desc) = self.extract_video_from_message_with_caption(
                m,
                fallback_cap,
                source_label,
                chat_noforwards,
                raw_url,
                expected_epoch,
            ) {
                out.push(desc);
            }
        }
        Ok(out)
    }

    fn touch_and_evict_media_lru(&self, media_id: &MediaId) {
        let busy_ids: HashSet<MediaId> = lock_unpoisoned(&self.in_flight_paths)
            .values()
            .map(|(mid, _)| mid.clone())
            .collect();
        let mut order = lock_unpoisoned(&self.live_doc_order);
        order.retain(|id| id != media_id);
        order.push_back(media_id.clone());
        let max_tries = order.len();
        let mut tries = 0usize;
        while order.len() > MAX_CACHED_LIVE_DOCS && tries < max_tries {
            tries += 1;
            let Some(oldest) = order.pop_front() else {
                break;
            };
            if busy_ids.contains(&oldest) {
                order.push_back(oldest);
                continue;
            }
            lock_unpoisoned(&self.live_docs).remove(&oldest);
            lock_unpoisoned(&self.live_photos).remove(&oldest);
            lock_unpoisoned(&self.desc_meta).remove(&oldest);
            lock_unpoisoned(&self.photo_bytes_cache).remove(&oldest);
            lock_unpoisoned(&self.photo_cache_order).retain(|id| id != &oldest);
        }
    }

    fn commit_extracted_live_media(
        &self,
        expected_epoch: u64,
        media_id: &MediaId,
        payload: ExtractedLiveMedia,
        meta: (String, i64, u64),
    ) -> bool {
        let _epoch_guard = lock_unpoisoned(&self.cache_epoch_lock);
        if self.account_epoch() != expected_epoch {
            return false;
        }
        match payload {
            ExtractedLiveMedia::Document(doc) => {
                lock_unpoisoned(&self.live_docs).insert(media_id.clone(), doc);
            }
            ExtractedLiveMedia::Photo(photo) => {
                lock_unpoisoned(&self.live_photos).insert(media_id.clone(), photo);
            }
        }
        lock_unpoisoned(&self.desc_meta).insert(media_id.clone(), meta);
        self.touch_and_evict_media_lru(media_id);
        true
    }

    fn extract_video_from_message(
        &self,
        msg: &Message,
        source_label: &str,
        chat_noforwards: bool,
        raw_url: &str,
        expected_epoch: u64,
    ) -> Option<MediaDescriptor> {
        self.extract_video_from_message_with_caption(
            msg,
            None,
            source_label,
            chat_noforwards,
            raw_url,
            expected_epoch,
        )
    }

    fn extract_video_from_message_with_caption(
        &self,
        msg: &Message,
        fallback_caption: Option<&str>,
        source_label: &str,
        chat_noforwards: bool,
        raw_url: &str,
        expected_epoch: u64,
    ) -> Option<MediaDescriptor> {
        let (desc, payload, meta) = self.build_media_descriptor_without_cache(
            msg,
            fallback_caption,
            source_label,
            chat_noforwards,
            raw_url,
        )?;
        if !self.commit_extracted_live_media(expected_epoch, &desc.media_id, payload, meta) {
            return None;
        }
        Some(desc)
    }

    fn build_media_descriptor_without_cache(
        &self,
        msg: &Message,
        fallback_caption: Option<&str>,
        source_label: &str,
        chat_noforwards: bool,
        raw_url: &str,
    ) -> Option<(MediaDescriptor, ExtractedLiveMedia, (String, i64, u64))> {
        match msg.media() {
            Some(Media::Document(doc)) => {
                let mime = doc.mime_type().unwrap_or("").to_string();
                let fname = doc.name().unwrap_or("").to_string();
                let is_vid = is_video_document(&doc);
                let is_img = !is_vid && is_image_document(&doc);
                if !is_vid && !is_img {
                    return None;
                }

                let msg_noforwards = matches!(&msg.raw, tl::enums::Message::Message(m) if m.noforwards);
                let is_self_destructing = doc.raw.ttl_seconds.is_some();
                let can_be_saved = !chat_noforwards && !msg_noforwards && !is_self_destructing;

                let (w, h) = doc
                    .resolution()
                    .unwrap_or(if is_img { (0, 0) } else { (1920, 1080) });
                let dur = if is_img { 0 } else { doc.duration().unwrap_or(0.0) as u32 };
                let size = doc.size().unwrap_or(0) as u64;
                let dc_id = doc.dc_id().unwrap_or(5) as u8;

                let media_id = MediaId(format!(
                    "tg:live_{}_{}_{}",
                    msg.peer_id().bare_id_unchecked(),
                    msg.id(),
                    doc.id()
                ));

                let caption = if !msg.text().trim().is_empty() {
                    msg.text()
                } else {
                    fallback_caption.unwrap_or("")
                };
                let effective_mime = if is_img {
                    infer_image_mime(&mime, &fname)
                } else if mime.is_empty() {
                    "video/mp4"
                } else {
                    mime.as_str()
                };
                let (title, safe_name) =
                    build_video_title_and_filename(caption, &fname, effective_mime, msg.id() as i64);

                let meta = (safe_name.clone(), msg.id() as i64, size);
                let desc = MediaDescriptor {
                    media_id,
                    tdlib_file_id: msg.id(),
                    chat_id: msg.peer_id().bare_id_unchecked(),
                    message_id: msg.id() as i64,
                    title,
                    source_label: source_label.to_string(),
                    original_link: raw_url.to_string(),
                    video: VideoStreamMeta {
                        file_name: safe_name,
                        mime_type: effective_mime.to_string(),
                        file_size_bytes: size,
                        duration_secs: dur,
                        width: w.max(0) as u32,
                        height: h.max(0) as u32,
                        video_codec: if is_img {
                            image_codec_label(effective_mime).into()
                        } else {
                            "Telegram Stream".into()
                        },
                        audio_codec: if is_img {
                            String::new()
                        } else {
                            "AAC/Opus".into()
                        },
                        supports_streaming: !is_img,
                        dc_id,
                    },
                    protection: ProtectionPolicy {
                        user_has_view_permission: true,
                        can_be_saved,
                        chat_has_protected_content: chat_noforwards || msg_noforwards,
                        is_self_destructing,
                    },
                    media_album_id: msg.grouped_id(),
                    loopback_stream_url: None,
                };
                Some((desc, ExtractedLiveMedia::Document(doc), meta))
            }
            Some(Media::Photo(photo)) => {
                let msg_noforwards = matches!(&msg.raw, tl::enums::Message::Message(m) if m.noforwards);
                let is_self_destructing = matches!(
                    &msg.raw,
                    tl::enums::Message::Message(m)
                        if matches!(
                            &m.media,
                            Some(tl::enums::MessageMedia::Photo(pm)) if pm.ttl_seconds.is_some()
                        )
                );
                let can_be_saved = !chat_noforwards && !msg_noforwards && !is_self_destructing;
                let (w, h, est_size) = extract_photo_dimensions_and_size(&photo);
                let dc_id = Downloadable::dc_id(&photo).unwrap_or(5) as u8;
                let media_id = MediaId(format!(
                    "tg:live_{}_{}_p{}",
                    msg.peer_id().bare_id_unchecked(),
                    msg.id(),
                    photo.id()
                ));
                let caption = if !msg.text().trim().is_empty() {
                    msg.text()
                } else {
                    fallback_caption.unwrap_or("")
                };
                let (title, safe_name) =
                    build_video_title_and_filename(caption, "", "image/jpeg", msg.id() as i64);

                let meta = (safe_name.clone(), msg.id() as i64, est_size);
                let desc = MediaDescriptor {
                    media_id,
                    tdlib_file_id: msg.id(),
                    chat_id: msg.peer_id().bare_id_unchecked(),
                    message_id: msg.id() as i64,
                    title,
                    source_label: source_label.to_string(),
                    original_link: raw_url.to_string(),
                    video: VideoStreamMeta {
                        file_name: safe_name,
                        mime_type: "image/jpeg".into(),
                        file_size_bytes: est_size,
                        duration_secs: 0,
                        width: w,
                        height: h,
                        video_codec: "JPEG".into(),
                        audio_codec: String::new(),
                        supports_streaming: false,
                        dc_id,
                    },
                    protection: ProtectionPolicy {
                        user_has_view_permission: true,
                        can_be_saved,
                        chat_has_protected_content: chat_noforwards || msg_noforwards,
                        is_self_destructing,
                    },
                    media_album_id: msg.grouped_id(),
                    loopback_stream_url: None,
                };
                Some((desc, ExtractedLiveMedia::Photo(photo), meta))
            }
            _ => None,
        }
    }

    /// 列出当前已登录账号加入的频道/群组（首条固定为个人收藏夹，借鉴 tdl/tangyoha 群组扫描体验）
    pub async fn list_joined_chats(&self, limit: usize) -> Result<Vec<JoinedChatSummary>, PortError> {
        let (client, session, _cfg, conn_gen) = self
            .acquire_live_connection(None, "查看已加入群组需先扫码登录 Telegram")
            .await
            .map_err(PortError::AuthRequired)?;

        match self.list_joined_chats_once(&client, &session, limit).await {
            Ok(out) => Ok(out),
            Err(err) if is_dropped_runner_error(&err.to_string()) => {
                let (retry_client, retry_session, _cfg, _new_gen) = self
                    .acquire_live_connection(Some(conn_gen), "查看已加入群组需先扫码登录 Telegram")
                    .await
                    .map_err(PortError::AuthRequired)?;
                self.list_joined_chats_once(&retry_client, &retry_session, limit)
                    .await
            }
            Err(err) => Err(err),
        }
    }

    async fn list_joined_chats_once(
        &self,
        client: &Client,
        session: &Arc<PersistentFileSession>,
        limit: usize,
    ) -> Result<Vec<JoinedChatSummary>, PortError> {

        let mut out = vec![JoinedChatSummary {
            chat_id: 0,
            title: "我的收藏夹 (Saved Messages)".into(),
            kind: "saved".into(),
            username: None,
            is_protected: false,
        }];
        let mut seen = HashSet::new();
        let cap = limit.clamp(20, 300);
        let mut dialogs = client.iter_dialogs();
        let mut scanned = 0usize;
        while let Some(dialog) = dialogs
            .next()
            .await
            .map_err(|e| PortError::Engine(format!("获取会话列表失败: {e}")))?
        {
            scanned += 1;
            let p = dialog.peer().clone();
            let (kind, username, is_protected) = match &p {
                Peer::Channel(c) => (
                    "channel",
                    c.username().map(|s| s.to_string()),
                    c.raw.noforwards,
                ),
                Peer::Group(g) => (
                    "group",
                    g.username().map(|s| s.to_string()),
                    peer_has_noforwards(&p),
                ),
                _ => {
                    if scanned >= cap {
                        break;
                    }
                    continue;
                }
            };
            let cid = p.id().bare_id_unchecked();
            if seen.insert(cid) {
                let title = p
                    .name()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("群组 {cid}"));
                out.push(JoinedChatSummary {
                    chat_id: cid,
                    title,
                    kind: kind.to_string(),
                    username,
                    is_protected,
                });
            }
            if scanned >= cap {
                break;
            }
        }
        session.flush_to_disk();
        Ok(out)
    }

    #[allow(dead_code)]
    pub async fn scan_chat_videos(
        &self,
        chat_id: i64,
        limit: usize,
        min_size_bytes: u64,
        keyword: &str,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        self.scan_chat_media(chat_id, limit, min_size_bytes, keyword, None)
            .await
    }

    /// 扫描指定群组/频道或收藏夹中的近期媒体列表（支持按全部/视频/图片、最小体积与关键词过滤）
    pub async fn scan_chat_media(
        &self,
        chat_id: i64,
        limit: usize,
        min_size_bytes: u64,
        keyword: &str,
        media_kind: Option<&str>,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        let start_epoch = self.account_epoch();
        let (client, session, _cfg, conn_gen) = self
            .acquire_live_connection(None, "浏览群组媒体需先扫码登录 Telegram")
            .await
            .map_err(PortError::AuthRequired)?;

        match self
            .scan_chat_media_once(
                &client,
                &session,
                chat_id,
                limit,
                min_size_bytes,
                keyword,
                media_kind,
                start_epoch,
            )
            .await
        {
            Ok(items) => {
                if self.account_epoch() != start_epoch {
                    return Err(PortError::Engine("账号已切换或退出，已取消过期群组扫描结果".into()));
                }
                Ok(items)
            }
            Err(err) if is_dropped_runner_error(&err.to_string()) => {
                if self.account_epoch() != start_epoch {
                    return Err(PortError::Engine("账号已切换或退出，已中止旧会话重试".into()));
                }
                let (retry_client, retry_session, _cfg, _new_gen) = self
                    .acquire_live_connection(Some(conn_gen), "浏览群组媒体需先扫码登录 Telegram")
                    .await
                    .map_err(PortError::AuthRequired)?;
                if self.account_epoch() != start_epoch {
                    return Err(PortError::Engine("账号已切换或退出，已中止旧会话重试".into()));
                }
                let items = self
                    .scan_chat_media_once(
                        &retry_client,
                        &retry_session,
                        chat_id,
                        limit,
                        min_size_bytes,
                        keyword,
                        media_kind,
                        start_epoch,
                    )
                    .await?;
                if self.account_epoch() != start_epoch {
                    return Err(PortError::Engine("账号已切换或退出，已取消过期群组扫描结果".into()));
                }
                Ok(items)
            }
            Err(err) => Err(err),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn scan_chat_media_once(
        &self,
        client: &Client,
        session: &Arc<PersistentFileSession>,
        chat_id: i64,
        limit: usize,
        min_size_bytes: u64,
        keyword: &str,
        media_kind: Option<&str>,
        expected_epoch: u64,
    ) -> Result<Vec<MediaDescriptor>, PortError> {
        let cap = limit.clamp(1, 200);
        let max_scan = (cap * 6).clamp(80, 600);
        let kw = keyword.trim().to_lowercase();
        let mut results = Vec::new();

        if chat_id == 0 {
            let me = client
                .get_me()
                .await
                .map_err(|e| PortError::Engine(format!("获取本人信息失败: {e}")))?;
            let me_ref = me
                .to_ref()
                .await
                .map_err(|e| PortError::Engine(format!("构造本人引用失败: {e}")))?
                .ok_or_else(|| PortError::Engine("无法获取当前用户会话引用".into()))?;
            let mut iter = client.iter_messages(me_ref);
            let mut scanned = 0usize;
            while let Some(msg) = iter
                .next()
                .await
                .map_err(|e| PortError::Engine(format!("扫描收藏夹媒体失败: {e}")))?
            {
                scanned += 1;
                if let Some((desc, payload, meta)) = self.build_media_descriptor_without_cache(
                    &msg,
                    None,
                    "我的收藏夹 (Saved Messages)",
                    false,
                    "tg://saved",
                ) {
                    if matches_media_kind(&desc, media_kind)
                        && (media_kind == Some("image") || desc.video.file_size_bytes >= min_size_bytes)
                        && (kw.is_empty()
                            || desc.title.to_lowercase().contains(&kw)
                            || desc.video.file_name.to_lowercase().contains(&kw))
                    {
                        if !self.commit_extracted_live_media(expected_epoch, &desc.media_id, payload, meta) {
                            return Err(PortError::Engine("账号已切换或退出，已取消过期群组扫描结果".into()));
                        }
                        results.push(desc);
                        if results.len() >= cap {
                            break;
                        }
                    }
                }
                if scanned >= max_scan {
                    break;
                }
            }
            return Ok(results);
        }

        let target_peer = self
            .find_joined_private_peer(client, session, chat_id)
            .await?;
        let chat_noforwards = peer_has_noforwards(&target_peer);
        let username = target_peer.username().map(|s| s.to_string());
        let source_label = if let Some(ref uname) = username {
            format!("公开频道 @{uname}")
        } else {
            format!(
                "私密群组 {}",
                target_peer.name().unwrap_or("已加入群聊")
            )
        };
        let target_ref = target_peer
            .to_ref()
            .await
            .map_err(|e| PortError::Engine(format!("构造群组引用失败: {e}")))?
            .ok_or_else(|| PortError::NotFound("无权访问该群组".into()))?;

        let mut iter = client.iter_messages(target_ref);
        let mut scanned = 0usize;
        while let Some(msg) = iter
            .next()
            .await
            .map_err(|e| PortError::Engine(format!("扫描群组历史媒体失败: {e}")))?
        {
            scanned += 1;
            let msg_link = if let Some(ref uname) = username {
                format!("https://t.me/{uname}/{}", msg.id())
            } else {
                format!("https://t.me/c/{chat_id}/{}", msg.id())
            };
            if let Some((desc, payload, meta)) = self.build_media_descriptor_without_cache(
                &msg,
                None,
                &source_label,
                chat_noforwards,
                &msg_link,
            ) {
                if matches_media_kind(&desc, media_kind)
                    && (media_kind == Some("image") || desc.video.file_size_bytes >= min_size_bytes)
                    && (kw.is_empty()
                        || desc.title.to_lowercase().contains(&kw)
                        || desc.video.file_name.to_lowercase().contains(&kw))
                {
                    if !self.commit_extracted_live_media(expected_epoch, &desc.media_id, payload, meta) {
                        return Err(PortError::Engine("账号已切换或退出，已取消过期群组扫描结果".into()));
                    }
                    results.push(desc);
                    if results.len() >= cap {
                        break;
                    }
                }
            }
            if scanned >= max_scan {
                break;
            }
        }
        Ok(results)
    }

    pub fn has_live_document(&self, media_id: &MediaId) -> bool {
        lock_unpoisoned(&self.live_docs).contains_key(media_id)
            || lock_unpoisoned(&self.live_photos).contains_key(media_id)
    }

    pub fn is_live_photo(&self, media_id: &MediaId) -> bool {
        lock_unpoisoned(&self.live_photos).contains_key(media_id)
    }

    fn cache_photo_bytes(&self, media_id: &MediaId, bytes: Bytes) {
        if bytes.is_empty() || bytes.len() > MAX_PHOTO_CACHE_BYTES {
            return;
        }
        let mut cache = lock_unpoisoned(&self.photo_bytes_cache);
        let mut order = lock_unpoisoned(&self.photo_cache_order);
        order.retain(|id| id != media_id);
        order.push_back(media_id.clone());
        cache.insert(media_id.clone(), bytes);

        let mut total_bytes: usize = cache.values().map(|b| b.len()).sum();
        while cache.len() > MAX_CACHED_PHOTOS || total_bytes > MAX_PHOTO_CACHE_BYTES {
            let Some(oldest) = order.pop_front() else {
                break;
            };
            if &oldest == media_id && cache.len() == 1 {
                order.push_back(oldest);
                break;
            }
            if let Some(removed) = cache.remove(&oldest) {
                total_bytes = total_bytes.saturating_sub(removed.len());
            }
        }
    }

    fn cache_photo_bytes_if_epoch(&self, expected_epoch: u64, media_id: &MediaId, bytes: Bytes) {
        let _epoch_guard = lock_unpoisoned(&self.cache_epoch_lock);
        if self.account_epoch() != expected_epoch {
            return;
        }
        self.cache_photo_bytes(media_id, bytes);
    }

    pub async fn fetch_photo_full_bytes(&self, media_id: &MediaId) -> Result<Bytes, PortError> {
        let start_epoch = {
            let _epoch_guard = lock_unpoisoned(&self.cache_epoch_lock);
            let ep = self.account_epoch();
            let hit = lock_unpoisoned(&self.photo_bytes_cache)
                .get(media_id)
                .cloned();
            if let Some(bytes) = hit {
                let mut order = lock_unpoisoned(&self.photo_cache_order);
                order.retain(|id| id != media_id);
                order.push_back(media_id.clone());
                return Ok(bytes);
            }
            ep
        };

        struct PhotoLockPruneGuard<'a> {
            map: &'a Mutex<HashMap<MediaId, Arc<AsyncMutex<()>>>>,
            media_id: MediaId,
            arc: Arc<AsyncMutex<()>>,
        }
        impl Drop for PhotoLockPruneGuard<'_> {
            fn drop(&mut self) {
                if let Ok(mut g) = self.map.lock() {
                    let is_same = g
                        .get(&self.media_id)
                        .is_some_and(|existing| Arc::ptr_eq(existing, &self.arc));
                    if is_same && Arc::strong_count(&self.arc) == 2 && self.arc.try_lock().is_ok() {
                        g.remove(&self.media_id);
                    }
                }
            }
        }
        let lock_prune = PhotoLockPruneGuard {
            map: &self.photo_fetch_locks,
            media_id: media_id.clone(),
            arc: {
                let mut locks = lock_unpoisoned(&self.photo_fetch_locks);
                locks
                    .entry(media_id.clone())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                    .clone()
            },
        };
        let _flight_guard = lock_prune.arc.lock().await;

        let photo = {
            let _epoch_guard = lock_unpoisoned(&self.cache_epoch_lock);
            if self.account_epoch() != start_epoch {
                return Err(PortError::Engine("账号已切换，已取消过期图片读取".into()));
            }
            let hit = lock_unpoisoned(&self.photo_bytes_cache)
                .get(media_id)
                .cloned();
            if let Some(bytes) = hit {
                let mut order = lock_unpoisoned(&self.photo_cache_order);
                order.retain(|id| id != media_id);
                order.push_back(media_id.clone());
                return Ok(bytes);
            }
            lock_unpoisoned(&self.live_photos)
                .get(media_id)
                .cloned()
                .ok_or_else(|| {
                    PortError::NotFound(format!("媒体 {} 缓存已释放，请重新解析链接后再试", media_id.0))
                })?
        };
        let (client, _session, _cfg, conn_gen) = self
            .acquire_live_connection(None, "MTProto 未连接")
            .await
            .map_err(PortError::AuthRequired)?;
        let full = match download_whole_downloadable(&client, &photo, 32 * 1024 * 1024).await {
            Ok(v) => v,
            Err(e) if is_dropped_runner_error(&e) => {
                let (retry_client, _, _, _) = self
                    .acquire_live_connection(Some(conn_gen), "MTProto 未连接")
                    .await
                    .map_err(PortError::AuthRequired)?;
                download_whole_downloadable(&retry_client, &photo, 32 * 1024 * 1024)
                    .await
                    .map_err(|re| PortError::Engine(format!("MTProto 图片读取失败: {re}")))?
            }
            Err(e) => return Err(PortError::Engine(format!("MTProto 图片读取失败: {e}"))),
        };
        if full.is_empty() {
            return Err(PortError::Engine("MTProto 返回空图片数据".into()));
        }
        let bytes = Bytes::from(full);
        self.cache_photo_bytes_if_epoch(start_epoch, media_id, bytes.clone());
        Ok(bytes)
    }

    pub fn get_media_total_size(&self, media_id: &MediaId) -> Option<u64> {
        lock_unpoisoned(&self.desc_meta)
            .get(media_id)
            .map(|(_, _, sz)| *sz)
    }

    /// 优先拉取 Telegram MTProto 视频/图片缩略图与高清原图回退。
    pub async fn fetch_document_thumbnail(
        &self,
        media_id: &MediaId,
    ) -> Result<Option<Vec<u8>>, PortError> {
        let doc_opt = lock_unpoisoned(&self.live_docs).get(media_id).cloned();
        let photo_opt = if doc_opt.is_none() {
            lock_unpoisoned(&self.live_photos).get(media_id).cloned()
        } else {
            None
        };
        if doc_opt.is_none() && photo_opt.is_none() {
            return Ok(None);
        }

        let client = self
            .acquire_live_connection(None, "")
            .await
            .ok()
            .map(|(cli, _, _, _)| cli);

        if let Some(photo) = photo_opt {
            let thumbs = photo.thumbs();
            if let (Some(cli), Some(remote)) = (client.as_ref(), pick_best_remote_thumb(&thumbs)) {
                if let Some(bytes) =
                    download_photo_size(cli, remote, Downloadable::dc_id(&photo)).await
                {
                    return Ok(Some(bytes));
                }
            }
            if let Some(bytes) = extract_inline_thumb(&thumbs) {
                return Ok(Some(bytes));
            }
            if let Some(cli) = client.as_ref() {
                if let Ok(bytes) = download_whole_downloadable(cli, &photo, 8 * 1024 * 1024).await {
                    if is_valid_image_bytes(&bytes) {
                        return Ok(Some(bytes));
                    }
                }
            }
            return Ok(None);
        }

        let doc = doc_opt.expect("checked above");
        let mut inline_fallback: Option<Vec<u8>> = None;

        // 优先级 1：Telegram 视频自定义高清封面 (`MessageMediaDocument.video_cover`)
        if let Some(ref raw_photo) = doc.raw.video_cover {
            let cover = Photo::from_raw(raw_photo.clone());
            let cover_thumbs = cover.thumbs();
            if let (Some(cli), Some(remote)) = (client.as_ref(), pick_best_remote_thumb(&cover_thumbs))
            {
                if let Some(bytes) =
                    download_photo_size(cli, remote, Downloadable::dc_id(&cover)).await
                {
                    return Ok(Some(bytes));
                }
            }
            inline_fallback = extract_inline_thumb(&cover_thumbs);
        }

        // 优先级 2：文档自身携带的 `Document.thumbs`（优先拉取远端清晰缩略图）
        let doc_thumbs = doc.thumbs();
        if let (Some(cli), Some(remote)) = (client.as_ref(), pick_best_remote_thumb(&doc_thumbs))
        {
            if let Some(bytes) =
                download_photo_size(cli, remote, Downloadable::dc_id(&doc)).await
            {
                return Ok(Some(bytes));
            }
        }

        if let Some(bytes) = extract_inline_thumb(&doc_thumbs) {
            return Ok(Some(bytes));
        }

        if is_image_document(&doc) {
            if let Some(cli) = client.as_ref() {
                if doc.size().unwrap_or(0) <= 6 * 1024 * 1024 {
                    if let Ok(bytes) = download_whole_downloadable(cli, &doc, 6 * 1024 * 1024).await {
                        if is_valid_image_bytes(&bytes) {
                            return Ok(Some(bytes));
                        }
                    }
                }
            }
        }

        Ok(inline_fallback)
    }

    /// 按 512KB 对齐分片索引优先零拷贝直读本地已完成/.part已落盘分片，未落盘部分再走 MTProto 流式拉取
    pub async fn fetch_slab_512k(&self, media_id: &MediaId, slab_index: u64) -> Result<Bytes, PortError> {
        let meta_entry = lock_unpoisoned(&self.desc_meta).get(media_id).cloned();
        let custom_entry = lock_unpoisoned(&self.custom_paths).get(media_id).cloned();
        let doc_opt = lock_unpoisoned(&self.live_docs).get(media_id).cloned();
        let expected_doc_id = doc_opt.as_ref().map(|d| d.id());

        let local_dl_dir = self
            .conn
            .try_lock()
            .ok()
            .and_then(|g| g.as_ref().map(|c| PathBuf::from(&c.config.download_dir)))
            .or_else(|| self.load_saved_config().map(|c| PathBuf::from(c.download_dir)))
            .unwrap_or_else(|| PathBuf::from(SavedConnectionConfig::default_download_dir()));

        if let Some((orig_name, message_id, total)) = meta_entry {
            if total > 0 {
                if let Some((c_dir, c_name)) = custom_entry {
                    if let Some(local_bytes) = try_read_local_slab(
                        &c_dir,
                        &c_name,
                        message_id,
                        total,
                        slab_index,
                        Some(&media_id.0),
                        expected_doc_id,
                        &self.completed_registry,
                    )
                    .await
                    {
                        return Ok(local_bytes);
                    }
                }
                if let Some(local_bytes) = try_read_local_slab(
                    &local_dl_dir,
                    &orig_name,
                    message_id,
                    total,
                    slab_index,
                    Some(&media_id.0),
                    expected_doc_id,
                    &self.completed_registry,
                )
                .await
                {
                    return Ok(local_bytes);
                }
            }
        }

        let has_photo = lock_unpoisoned(&self.live_photos).contains_key(media_id);
        if doc_opt.is_none() && has_photo {
            let full = self.fetch_photo_full_bytes(media_id).await?;
            let start = (slab_index as usize).saturating_mul(512 * 1024);
            if start >= full.len() {
                return Ok(Bytes::new());
            }
            let end = (start + 512 * 1024).min(full.len());
            return Ok(full.slice(start..end));
        }

        let doc = doc_opt.ok_or_else(|| {
            PortError::NotFound(format!("媒体 {} 缓存已释放，请重新解析链接后再试", media_id.0))
        })?;
        let (client, _session, _cfg, conn_gen) = self
            .acquire_live_connection(None, "MTProto 未连接")
            .await
            .map_err(PortError::AuthRequired)?;

        let mut iter = client
            .iter_download(&doc)
            .chunk_size(512 * 1024)
            .skip_chunks(slab_index as i32);

        match iter.next().await {
            Ok(Some(vec)) => Ok(Bytes::from(vec)),
            Ok(None) => Ok(Bytes::new()),
            Err(e) if is_dropped_runner_error(&e.to_string()) => {
                let (retry_client, _, _, _) = self
                    .acquire_live_connection(Some(conn_gen), "MTProto 未连接")
                    .await
                    .map_err(PortError::AuthRequired)?;
                let mut retry_iter = retry_client
                    .iter_download(&doc)
                    .chunk_size(512 * 1024)
                    .skip_chunks(slab_index as i32);
                match retry_iter
                    .next()
                    .await
                    .map_err(|re| PortError::Engine(format!("MTProto 分片下载失败: {re}")))?
                {
                    Some(vec) => Ok(Bytes::from(vec)),
                    None => Ok(Bytes::new()),
                }
            }
            Err(e) => Err(PortError::Engine(format!("MTProto 分片下载失败: {e}"))),
        }
    }

    /// 多任务排队 + 多线程并发分片 + `.resume.json` 持久化断点续传下载器（默认目录与文件名）
    pub async fn download_video_to_disk(
        &self,
        desc: &MediaDescriptor,
        cancel_token: CancellationToken,
        delete_partial_on_cancel: Arc<AtomicBool>,
    ) -> Result<PathBuf, PortError> {
        self.download_video_to_disk_custom(desc, None, None, cancel_token, delete_partial_on_cancel)
            .await
    }

    /// 多任务排队 + 支持自定义子目录归档/文件命名规则的断点续传下载器
    pub async fn download_video_to_disk_custom(
        &self,
        desc: &MediaDescriptor,
        custom_out_dir: Option<PathBuf>,
        custom_file_name: Option<String>,
        cancel_token: CancellationToken,
        delete_partial_on_cancel: Arc<AtomicBool>,
    ) -> Result<PathBuf, PortError> {
        const CHUNK_SIZE: usize = 512 * 1024;
        ComplianceGuard::verify_with_mode(
            &desc.protection,
            ActionIntent::DownloadToDisk,
            self.compliance_mode,
        )?;

        let (mut client, mut session, mut conn_cfg, mut active_gen) = self
            .acquire_live_connection(None, "请先连接并登录 Telegram")
            .await
            .map_err(PortError::AuthRequired)?;
        let default_out_dir = PathBuf::from(&conn_cfg.download_dir);
        let out_dir = custom_out_dir.unwrap_or(default_out_dir);
        let raw_effective_file_name = custom_file_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| desc.video.file_name.clone());
        let effective_file_name = sanitize_download_leaf_name(&raw_effective_file_name)?;

        let doc_opt = lock_unpoisoned(&self.live_docs).get(&desc.media_id).cloned();
        let photo_opt = if doc_opt.is_none() {
            lock_unpoisoned(&self.live_photos).get(&desc.media_id).cloned()
        } else {
            None
        };
        if doc_opt.is_none() && photo_opt.is_none() {
            return Err(PortError::NotFound("请先解析真实 Telegram 媒体链接后再下载".into()));
        }

        // 同一 media_id 串行化运行所有权 + 消除多余局部变量强引用确保空闲锁可靠回收（修复 P1-09 & 新 P2 & P1-4 图片）
        struct MediaLockPruneGuard<'a> {
            map: &'a Mutex<HashMap<MediaId, Arc<AsyncMutex<()>>>>,
            media_id: MediaId,
            arc: Arc<AsyncMutex<()>>,
        }
        impl Drop for MediaLockPruneGuard<'_> {
            fn drop(&mut self) {
                if let Ok(mut g) = self.map.lock() {
                    let is_same = g
                        .get(&self.media_id)
                        .is_some_and(|existing| Arc::ptr_eq(existing, &self.arc));
                    if is_same && Arc::strong_count(&self.arc) == 2 && self.arc.try_lock().is_ok() {
                        g.remove(&self.media_id);
                    }
                }
            }
        }
        let media_lock_prune = MediaLockPruneGuard {
            map: &self.media_locks,
            media_id: desc.media_id.clone(),
            arc: {
                let mut locks = lock_unpoisoned(&self.media_locks);
                locks
                    .entry(desc.media_id.clone())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                    .clone()
            },
        };
        let _per_media_guard = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => {
                return Err(PortError::Engine(if delete_partial_on_cancel.load(Ordering::Relaxed) {
                    "已取消排队".into()
                } else {
                    "任务已暂停".into()
                }));
            }
            g = media_lock_prune.arc.lock() => g,
        };

        if let Some(photo) = photo_opt {
            return self
                .download_photo_to_disk(
                    desc,
                    photo,
                    &out_dir,
                    &effective_file_name,
                    &mut client,
                    &mut active_gen,
                    cancel_token,
                    delete_partial_on_cancel,
                )
                .await;
        }
        let doc = doc_opt
            .ok_or_else(|| PortError::NotFound("请先解析真实 Telegram 媒体链接后再下载".into()))?;

        std::fs::create_dir_all(&out_dir)
            .map_err(|e| PortError::Engine(format!("无法创建下载目录: {e}")))?;
        let total = desc.video.file_size_bytes.max(1);
        let doc_id = doc.id();
        let run_id = self.next_run_id.fetch_add(1, Ordering::Relaxed);

        let legacy_name = lock_unpoisoned(&self.desc_meta)
            .get(&desc.media_id)
            .map(|m| m.0.clone());

        let (target_path, part_path, resume_path, already_complete) = {
            let mut busy = lock_unpoisoned(&self.in_flight_paths);
            let completed_reg = lock_unpoisoned(&self.completed_registry);
            if !effective_file_name.eq_ignore_ascii_case(&desc.video.file_name) {
                migrate_legacy_partial_if_needed(
                    &out_dir,
                    &desc.video.file_name,
                    &effective_file_name,
                    &desc.media_id.0,
                    doc_id,
                    total,
                    &busy,
                );
            }
            if let Some(ref orig_name) = legacy_name {
                if !orig_name.eq_ignore_ascii_case(&effective_file_name)
                    && !orig_name.eq_ignore_ascii_case(&desc.video.file_name)
                {
                    migrate_legacy_partial_if_needed(
                        &out_dir,
                        orig_name,
                        &effective_file_name,
                        &desc.media_id.0,
                        doc_id,
                        total,
                        &busy,
                    );
                }
            }

            let resolved = resolve_safe_download_paths_for_identity(
                &out_dir,
                &effective_file_name,
                desc.message_id,
                total,
                Some(&desc.media_id.0),
                Some(doc_id),
                &completed_reg,
                |cand_target| matches!(busy.get(cand_target), Some((owner, _)) if owner != &desc.media_id),
            )?;
            if !resolved.3 {
                busy.insert(resolved.0.clone(), (desc.media_id.clone(), run_id));
            }
            resolved
        };

        lock_unpoisoned(&self.known_partials).insert(
            desc.media_id.clone(),
            (part_path.clone(), resume_path.clone()),
        );

        struct InFlightPathGuard<'a> {
            map: &'a Mutex<HashMap<PathBuf, (MediaId, u64)>>,
            path: PathBuf,
            run_id: u64,
        }
        impl Drop for InFlightPathGuard<'_> {
            fn drop(&mut self) {
                if let Ok(mut g) = self.map.lock() {
                    if matches!(g.get(&self.path), Some((_, rid)) if *rid == self.run_id) {
                        g.remove(&self.path);
                    }
                }
            }
        }
        let _flight_guard = if already_complete {
            None
        } else {
            Some(InFlightPathGuard {
                map: &self.in_flight_paths,
                path: target_path.clone(),
                run_id,
            })
        };

        let resolved_file_name = target_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&effective_file_name)
            .to_string();
        lock_unpoisoned(&self.custom_paths).insert(
            desc.media_id.clone(),
            (out_dir.clone(), resolved_file_name),
        );

        // 若目标完整文件已由当前 (media_id, doc_id, total) 验证完成，直接秒完成（同名异源视频已自动避让）
        if already_complete {
            self.event_hub.record_progress(TransferProgress {
                media_id: desc.media_id.clone(),
                downloaded_bytes: total,
                total_bytes: total,
                speed_bps: 0,
                phase: DownloadPhase::Completed,
                active_workers: 0,
            });
            return Ok(target_path);
        }

        let total_chunks = (total as usize).div_ceil(CHUNK_SIZE);
        let identity = ManifestIdentity {
            media_id: &desc.media_id.0,
            chat_id: desc.chat_id,
            message_id: desc.message_id,
            document_id: doc_id,
        };

        // 读取既有断点位图，使排队等待时也能展示已保存进度
        let mut manifest = load_or_init_resume_manifest(
            &resume_path,
            &part_path,
            identity,
            total,
            CHUNK_SIZE,
            total_chunks,
        );
        let initial_bytes = count_completed_bytes(&manifest, total);

        // 1. 进入单一持久化信号量排队池（平滑动态并发，修复新 P2）
        self.event_hub.record_progress(TransferProgress {
            media_id: desc.media_id.clone(),
            downloaded_bytes: initial_bytes,
            total_bytes: total,
            speed_bps: 0,
            phase: DownloadPhase::Queued,
            active_workers: 0,
        });

        let _permit = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => {
                if delete_partial_on_cancel.load(Ordering::Relaxed) {
                    let _ = tokio::fs::remove_file(&part_path).await;
                    let _ = tokio::fs::remove_file(&resume_path).await;
                    return Err(PortError::Engine("已取消排队并清理临时文件".into()));
                }
                self.event_hub.record_progress(TransferProgress {
                    media_id: desc.media_id.clone(),
                    downloaded_bytes: initial_bytes,
                    total_bytes: total,
                    speed_bps: 0,
                    phase: DownloadPhase::Paused,
                    active_workers: 0,
                });
                return Err(PortError::Engine("任务已暂停".into()));
            }
            p = self.permit_pool.acquire() => p,
        };

        // 重新刷新一次断点清单（含 .part 存在性与文件身份核验）
        manifest = load_or_init_resume_manifest(
            &resume_path,
            &part_path,
            identity,
            total,
            CHUNK_SIZE,
            total_chunks,
        );

        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&part_path)
            .await
            .map_err(|e| PortError::Engine(format!("无法打开本地分片文件: {e}")))?;

        if file.metadata().await.map(|m| m.len()).unwrap_or(0) != total {
            file.set_len(total)
                .await
                .map_err(|e| PortError::Engine(format!("无法预分配磁盘空间: {e}")))?;
        }

        let mut missing_indices: VecDeque<usize> = (0..total_chunks)
            .filter(|&idx| !manifest.done.get(idx).copied().unwrap_or(false))
            .collect();

        let workers = self.workers_per_task.load(Ordering::Relaxed).clamp(1, 16);
        let mut completed_bytes = count_completed_bytes(&manifest, total);
        let mut session_bytes = 0u64;
        let started = std::time::Instant::now();

        self.event_hub.record_progress(TransferProgress {
            media_id: desc.media_id.clone(),
            downloaded_bytes: completed_bytes,
            total_bytes: total,
            speed_bps: 0,
            phase: DownloadPhase::Downloading,
            active_workers: workers as u8,
        });

        // 2. 预热拉取首个缺失块（严格校验分片字节长度 == expected_chunk_len，修复 P1-08 空块/短块写盘漏洞）
        if let Some(first_idx) = missing_indices.pop_front() {
            if cancel_token.is_cancelled() {
                let mut empty_pending = Vec::new();
                return finish_cancelled(
                    file,
                    &part_path,
                    &resume_path,
                    &mut manifest,
                    &mut empty_pending,
                    &delete_partial_on_cancel,
                    &self.event_hub,
                    &desc.media_id,
                    completed_bytes,
                    total,
                )
                .await;
            }
            let expect_len = expected_chunk_len(first_idx, CHUNK_SIZE, total);
            let chunk =
                fetch_chunk_with_retry(&client, &doc, first_idx, CHUNK_SIZE, expect_len, &cancel_token)
                    .await;
            let chunk = match chunk {
                Ok(c) => c,
                Err(_) if cancel_token.is_cancelled() => {
                    let mut empty_pending = Vec::new();
                    return finish_cancelled(
                        file,
                        &part_path,
                        &resume_path,
                        &mut manifest,
                        &mut empty_pending,
                        &delete_partial_on_cancel,
                        &self.event_hub,
                        &desc.media_id,
                        completed_bytes,
                        total,
                    )
                    .await;
                }
                Err(e) if is_dropped_runner_error(&e.to_string()) => {
                    let (new_cli, new_sess, new_cfg, new_gen) = self
                        .acquire_live_connection(Some(active_gen), "请先连接并登录 Telegram")
                        .await
                        .map_err(PortError::AuthRequired)?;
                    client = new_cli;
                    session = new_sess;
                    conn_cfg = new_cfg;
                    active_gen = new_gen;
                    fetch_chunk_with_retry(
                        &client,
                        &doc,
                        first_idx,
                        CHUNK_SIZE,
                        expect_len,
                        &cancel_token,
                    )
                    .await?
                }
                Err(e) => return Err(e),
            };
            let offset = (first_idx * CHUNK_SIZE) as u64;
            file.seek(SeekFrom::Start(offset))
                .await
                .map_err(|e| PortError::Engine(format!("磁盘定位失败: {e}")))?;
            file.write_all(&chunk)
                .await
                .map_err(|e| PortError::Engine(format!("写入磁盘失败: {e}")))?;
            file.sync_data()
                .await
                .map_err(|e| PortError::Engine(format!("刷盘同步失败: {e}")))?;
            manifest.done[first_idx] = true;
            save_resume_manifest(&resume_path, &manifest)?;

            completed_bytes += chunk.len() as u64;
            session_bytes += chunk.len() as u64;
            let elapsed = started.elapsed().as_secs_f64().max(0.05);
            self.event_hub.record_progress(TransferProgress {
                media_id: desc.media_id.clone(),
                downloaded_bytes: completed_bytes.min(total),
                total_bytes: total,
                speed_bps: (session_bytes as f64 / elapsed) as u64,
                phase: DownloadPhase::Downloading,
                active_workers: workers as u8,
            });
        }

        // 3. 多独立 TCP 连接池并发拉取（所有独立 runner 句柄均集中登记，遇断连支持协调层自愈重派，修复 P2-03 / P1-08 / P1-03）
        let mut pending_unsynced: Vec<usize> = Vec::new();
        for heal_attempt in 0..=2usize {
            let round_missing: VecDeque<usize> = (0..total_chunks)
                .filter(|&idx| !manifest.done.get(idx).copied().unwrap_or(false))
                .collect();
            if round_missing.is_empty() {
                break;
            }
            let work_queue = Arc::new(Mutex::new(round_missing));
            let worker_group_cancel = cancel_token.child_token();
            let (tx, mut rx) = mpsc::channel::<Result<(usize, Vec<u8>), PortError>>(workers * 3);
            let mut handles = Vec::with_capacity(workers);
            let runner_handles: RunnerHandleList = Arc::new(Mutex::new(Vec::new()));

            for worker_no in 0..workers {
                let q = work_queue.clone();
                let fallback_client = client.clone();
                let snap_opt = session.snapshot_session_data();
                let cfg_clone = conn_cfg.clone();
                let d = doc.clone();
                let tok = worker_group_cancel.clone();
                let sender = tx.clone();
                let runners_ref = Arc::clone(&runner_handles);

                let h = tokio::spawn(async move {
                    let worker_client = if worker_no > 0 {
                        if let Some(snap) = snap_opt {
                            let mem_sess = Arc::new(MemorySession::from(snap));
                            let params = ConnectionParams {
                                device_model: format!("TelePulse Stream #{}", worker_no + 1),
                                app_version: "0.2.0".into(),
                                proxy_url: cfg_clone.proxy_url.clone(),
                                ..Default::default()
                            };
                            let pool =
                                SenderPool::with_configuration(mem_sess, cfg_clone.api_id, params);
                            let wc = Client::new(pool.handle);
                            let runner = pool.runner;
                            let r_jh = tokio::spawn(async move {
                                runner.run().await;
                            });
                            if let Ok(mut rh) = runners_ref.lock() {
                                rh.push((wc.clone(), r_jh));
                            }
                            wc
                        } else {
                            fallback_client.clone()
                        }
                    } else {
                        fallback_client.clone()
                    };

                    loop {
                        if tok.is_cancelled() {
                            break;
                        }
                        let next_idx = {
                            let mut guard = lock_unpoisoned(&q);
                            guard.pop_front()
                        };
                        let Some(idx) = next_idx else {
                            break;
                        };
                        let expect_len = expected_chunk_len(idx, CHUNK_SIZE, total);
                        let res = fetch_chunk_with_retry(
                            &worker_client,
                            &d,
                            idx,
                            CHUNK_SIZE,
                            expect_len,
                            &tok,
                        )
                        .await;
                        match res {
                            Ok(bytes) => {
                                tokio::select! {
                                    biased;
                                    _ = tok.cancelled() => break,
                                    sent = sender.send(Ok((idx, bytes))) => {
                                        if sent.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                            Err(_) if tok.is_cancelled() => break,
                            Err(err) => {
                                if is_file_reference_error(&err.to_string())
                                    || is_dropped_runner_error(&err.to_string())
                                {
                                    let _ = sender.send(Err(err)).await;
                                    break;
                                }
                                match fetch_chunk_with_retry(
                                    &fallback_client,
                                    &d,
                                    idx,
                                    CHUNK_SIZE,
                                    expect_len,
                                    &tok,
                                )
                                .await
                                {
                                    Ok(bytes) => {
                                        if sender.send(Ok((idx, bytes))).await.is_err() {
                                            break;
                                        }
                                    }
                                    Err(_) if tok.is_cancelled() => break,
                                    Err(fb_err) => {
                                        let _ = sender.send(Err(fb_err)).await;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                });
                handles.push(h);
            }
            drop(tx);

            let mut dropped_err: Option<PortError> = None;
            loop {
                let next_msg = tokio::select! {
                    biased;
                    _ = cancel_token.cancelled() => {
                        abort_and_join_workers(&worker_group_cancel, &mut handles, &runner_handles).await;
                        return finish_cancelled(
                            file,
                            &part_path,
                            &resume_path,
                            &mut manifest,
                            &mut pending_unsynced,
                            &delete_partial_on_cancel,
                            &self.event_hub,
                            &desc.media_id,
                            completed_bytes,
                            total,
                        )
                        .await;
                    }
                    m = rx.recv() => m,
                };

                let Some(msg) = next_msg else {
                    break;
                };

                match msg {
                    Ok((idx, chunk)) => {
                        let expect_len = expected_chunk_len(idx, CHUNK_SIZE, total);
                        if chunk.len() != expect_len {
                            abort_and_join_workers(
                                &worker_group_cancel,
                                &mut handles,
                                &runner_handles,
                            )
                            .await;
                            if file.flush().await.is_ok() && file.sync_data().await.is_ok() {
                                for pidx in pending_unsynced.drain(..) {
                                    manifest.done[pidx] = true;
                                }
                                let _ = save_resume_manifest(&resume_path, &manifest);
                            }
                            return Err(PortError::Engine(format!(
                                "分片 #{idx} 长度校验不通过（实收 {} / 预期 {expect_len}），已拒绝污染断点文件",
                                chunk.len()
                            )));
                        }
                        let offset = (idx * CHUNK_SIZE) as u64;
                        let write_step: Result<(), PortError> = async {
                            file.seek(SeekFrom::Start(offset))
                                .await
                                .map_err(|e| PortError::Engine(format!("磁盘定位失败: {e}")))?;
                            file.write_all(&chunk)
                                .await
                                .map_err(|e| PortError::Engine(format!("写入磁盘失败: {e}")))?;

                            if !manifest.done[idx] && !pending_unsynced.contains(&idx) {
                                pending_unsynced.push(idx);
                                completed_bytes += chunk.len() as u64;
                                session_bytes += chunk.len() as u64;
                            }
                            if pending_unsynced.len() >= 4 {
                                file.flush()
                                    .await
                                    .map_err(|e| PortError::Engine(format!("刷写缓冲失败: {e}")))?;
                                file.sync_data()
                                    .await
                                    .map_err(|e| PortError::Engine(format!("刷盘同步失败: {e}")))?;
                                for pidx in pending_unsynced.drain(..) {
                                    manifest.done[pidx] = true;
                                }
                                save_resume_manifest(&resume_path, &manifest)?;
                            }
                            Ok(())
                        }
                        .await;

                        if let Err(io_err) = write_step {
                            abort_and_join_workers(
                                &worker_group_cancel,
                                &mut handles,
                                &runner_handles,
                            )
                            .await;
                            pending_unsynced.clear();
                            return Err(io_err);
                        }

                        let elapsed = started.elapsed().as_secs_f64().max(0.05);
                        self.event_hub.record_progress(TransferProgress {
                            media_id: desc.media_id.clone(),
                            downloaded_bytes: completed_bytes.min(total),
                            total_bytes: total,
                            speed_bps: (session_bytes as f64 / elapsed) as u64,
                            phase: DownloadPhase::Downloading,
                            active_workers: workers as u8,
                        });
                    }
                    Err(e) => {
                        abort_and_join_workers(
                            &worker_group_cancel,
                            &mut handles,
                            &runner_handles,
                        )
                        .await;
                        if file.flush().await.is_ok() && file.sync_data().await.is_ok() {
                            for pidx in pending_unsynced.drain(..) {
                                manifest.done[pidx] = true;
                            }
                            let _ = save_resume_manifest(&resume_path, &manifest);
                        }
                        if is_dropped_runner_error(&e.to_string()) && heal_attempt < 2 {
                            dropped_err = Some(e);
                            break;
                        }
                        return Err(e);
                    }
                }
            }

            abort_and_join_workers(&worker_group_cancel, &mut handles, &runner_handles).await;

            if cancel_token.is_cancelled() {
                return finish_cancelled(
                    file,
                    &part_path,
                    &resume_path,
                    &mut manifest,
                    &mut pending_unsynced,
                    &delete_partial_on_cancel,
                    &self.event_hub,
                    &desc.media_id,
                    completed_bytes,
                    total,
                )
                .await;
            }

            if let Some(err) = dropped_err {
                let (new_cli, new_sess, new_cfg, new_gen) = self
                    .acquire_live_connection(Some(active_gen), "请先连接并登录 Telegram")
                    .await
                    .map_err(|_| err)?;
                client = new_cli;
                session = new_sess;
                conn_cfg = new_cfg;
                active_gen = new_gen;
                continue;
            }
            break;
        }

        // 将尾批尚未落盘的分片刷盘同步后再推进位图，避免未同步数据被误认为已完成（修复 P1-08）
        if !pending_unsynced.is_empty() {
            file.flush()
                .await
                .map_err(|e| PortError::Engine(format!("刷盘失败: {e}")))?;
            file.sync_data()
                .await
                .map_err(|e| PortError::Engine(format!("数据同步失败: {e}")))?;
            for pidx in pending_unsynced.drain(..) {
                manifest.done[pidx] = true;
            }
            save_resume_manifest(&resume_path, &manifest)?;
        }

        // 终态发布前必须确认全部分片位图均为 true、刷盘成功且磁盘文件大小完全吻合（修复 P1-08）
        if manifest.done.len() != total_chunks || !manifest.done.iter().all(|&b| b) {
            if file.flush().await.is_ok() && file.sync_data().await.is_ok() {
                let _ = save_resume_manifest(&resume_path, &manifest);
            }
            return Err(PortError::Engine(
                "部分分片尚未接收完毕，已自动保存断点供继续传输".into(),
            ));
        }

        file.flush()
            .await
            .map_err(|e| PortError::Engine(format!("刷盘失败: {e}")))?;
        file.sync_all()
            .await
            .map_err(|e| PortError::Engine(format!("最终文件落盘同步失败: {e}")))?;
        let written_len = file
            .metadata()
            .await
            .map_err(|e| PortError::Engine(format!("读取分片文件元数据失败: {e}")))?
            .len();
        drop(file);
        if written_len != total {
            return Err(PortError::Engine(format!(
                "分片文件长度异常 ({written_len} != {total})，已拒绝发布损坏文件"
            )));
        }

        let desired_path = match tokio::fs::metadata(&target_path).await {
            Ok(_) => pick_unused_target_path(&out_dir, &effective_file_name, desc.message_id),
            Err(_) => target_path,
        };
        let final_path =
            core_ports::fs_persist::atomic_publish_disambiguated(&part_path, &desired_path)
                .map_err(|e| PortError::Engine(format!("重命名完成文件失败: {e}")))?;
        let _ = tokio::fs::remove_file(&resume_path).await;

        {
            let _persist_guard = lock_unpoisoned(&self.completed_registry_persist_lock);
            let snapshot = {
                let mut reg = lock_unpoisoned(&self.completed_registry);
                reg.insert(final_path.clone(), (desc.media_id.0.clone(), doc_id));
                reg.clone()
            };
            save_completed_registry_to_disk(
                &self.data_dir.join("mtproto_completed_index.json"),
                &snapshot,
            );
        }
        lock_unpoisoned(&self.known_partials).remove(&desc.media_id);

        self.event_hub.record_progress(TransferProgress {
            media_id: desc.media_id.clone(),
            downloaded_bytes: total,
            total_bytes: total,
            speed_bps: 0,
            phase: DownloadPhase::Completed,
            active_workers: 0,
        });

        Ok(final_path)
    }

    /// 精确删除属于指定 `media_id` 的 `.part` 与 `.resume.json` 临时分片（绝不按猜测文件名或无身份清单盲删其它任务分片，修复 P1-09 & P1-08）。
    pub fn purge_partial_files_for(&self, media_id: &MediaId) {
        let recorded = lock_unpoisoned(&self.known_partials).remove(media_id);
        if let Some((part_path, resume_path)) = recorded {
            let owned = std::fs::read_to_string(&resume_path)
                .ok()
                .and_then(|txt| serde_json::from_str::<ResumeManifest>(&txt).ok())
                .map(|m| m.app == "telepulse" && !m.media_id.is_empty() && m.media_id == media_id.0)
                .unwrap_or(false);
            if owned {
                let _ = std::fs::remove_file(&part_path);
                let _ = std::fs::remove_file(&resume_path);
            }
        }
    }
}

fn is_file_reference_error(msg: &str) -> bool {
    msg.contains("FILE_REFERENCE_EXPIRED")
        || msg.contains("FILE_REFERENCE_INVALID")
        || msg.contains("FILE_REFERENCE_EMPTY")
}

/// 识别 Telegram `FLOOD_WAIT_<N>` / `FLOOD_PREMIUM_WAIT_<N>` 限流等待秒数（借鉴 tdl 退避机制）
pub(crate) fn parse_flood_wait_secs(msg: &str) -> Option<u64> {
    for prefix in ["FLOOD_WAIT_", "FLOOD_PREMIUM_WAIT_"] {
        if let Some(pos) = msg.find(prefix) {
            let digits: String = msg[pos + prefix.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(secs) = digits.parse::<u64>() {
                return Some(secs);
            }
        }
    }
    None
}

/// 独立 MTProto 连接池 worker 持有的 `(Client, Runner JoinHandle)` 登记表（退出前统一断开、abort 并等待收敛）。
type RunnerHandleList = Arc<Mutex<Vec<(Client, tokio::task::JoinHandle<()>)>>>;

/// 完整终止 worker 任务并逐一断开、abort 且 `.await` 等待所有独立 MTProto 连接 runner 彻底退出（修复 P2-03）。
async fn abort_and_join_workers(
    worker_group_cancel: &CancellationToken,
    handles: &mut Vec<tokio::task::JoinHandle<()>>,
    runner_handles: &RunnerHandleList,
) {
    worker_group_cancel.cancel();
    for h in handles.drain(..) {
        h.abort();
        let _ = h.await;
    }
    let runners: Vec<(Client, tokio::task::JoinHandle<()>)> = runner_handles
        .lock()
        .map(|mut g| g.drain(..).collect())
        .unwrap_or_default();
    for (wc, r_jh) in runners {
        wc.disconnect();
        r_jh.abort();
        let _ = r_jh.await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn try_read_local_slab(
    dir: &Path,
    file_name: &str,
    message_id: i64,
    total: u64,
    slab_index: u64,
    expected_media_id: Option<&str>,
    expected_doc_id: Option<i64>,
    completed_registry: &Mutex<HashMap<PathBuf, (String, i64)>>,
) -> Option<Bytes> {
    const CHUNK_SIZE: usize = 512 * 1024;
    let offset = slab_index.checked_mul(CHUNK_SIZE as u64)?;
    if offset >= total {
        return Some(Bytes::new());
    }
    let expect_len = (total - offset).min(CHUNK_SIZE as u64) as usize;
    let (stem, ext) = split_stem_ext(file_name);
    let mut candidate_names = vec![file_name.to_string()];
    if message_id > 0 {
        candidate_names.push(format!("{stem}_msg{message_id}{ext}"));
    }

    for name in candidate_names {
        let completed_path = dir.join(&name);
        if let Ok(meta) = tokio::fs::metadata(&completed_path).await {
            let identity_ok = if meta.len() == total {
                let reg = completed_registry.lock().ok()?;
                completed_file_matches_identity(
                    &completed_path,
                    expected_media_id,
                    expected_doc_id,
                    &reg,
                )
            } else {
                false
            };
            if identity_ok {
                if let Ok(mut f) = tokio::fs::File::open(&completed_path).await {
                    if f.seek(SeekFrom::Start(offset)).await.is_ok() {
                        let mut buf = vec![0u8; expect_len];
                        if f.read_exact(&mut buf).await.is_ok() {
                            return Some(Bytes::from(buf));
                        }
                    }
                }
            }
        }

        let resume_path = dir.join(format!("{name}.resume.json"));
        let part_path = dir.join(format!("{name}.part"));
        let part_len_ok = tokio::fs::metadata(&part_path)
            .await
            .map(|m| m.len() == total)
            .unwrap_or(false);
        if part_len_ok {
            if let Ok(txt) = tokio::fs::read_to_string(&resume_path).await {
                if let Ok(m) = serde_json::from_str::<ResumeManifest>(&txt) {
                    if manifest_matches_identity(&m, expected_media_id, expected_doc_id, total)
                        && m.chunk_size == CHUNK_SIZE
                        && m.done.get(slab_index as usize).copied().unwrap_or(false)
                    {
                        if let Ok(mut f) = tokio::fs::File::open(&part_path).await {
                            if f.seek(SeekFrom::Start(offset)).await.is_ok() {
                                let mut buf = vec![0u8; expect_len];
                                if f.read_exact(&mut buf).await.is_ok() {
                                    return Some(Bytes::from(buf));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

fn split_stem_ext(file_name: &str) -> (&str, &str) {
    match file_name.rfind('.') {
        Some(idx) if idx > 0 => (&file_name[..idx], &file_name[idx..]),
        _ => (file_name, ""),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateState {
    AlreadyComplete,
    Available,
    Occupied,
}

#[derive(Debug, Clone, Copy)]
struct ManifestIdentity<'a> {
    media_id: &'a str,
    chat_id: i64,
    message_id: i64,
    document_id: i64,
}

fn completed_file_matches_identity(
    target_path: &Path,
    expected_media_id: Option<&str>,
    expected_doc_id: Option<i64>,
    completed_registry: &HashMap<PathBuf, (String, i64)>,
) -> bool {
    let has_expected_identity = expected_media_id.is_some_and(|s| !s.is_empty())
        || expected_doc_id.is_some_and(|d| d != 0);
    if !has_expected_identity {
        return true;
    }
    let Some((reg_mid, reg_doc)) = completed_registry.get(target_path) else {
        return false;
    };
    if let Some(mid) = expected_media_id.filter(|s| !s.is_empty()) {
        if reg_mid != mid {
            return false;
        }
    }
    if let Some(did) = expected_doc_id.filter(|&d| d != 0) {
        if *reg_doc != did {
            return false;
        }
    }
    true
}

fn manifest_matches_identity(
    m: &ResumeManifest,
    expected_media_id: Option<&str>,
    expected_doc_id: Option<i64>,
    total: u64,
) -> bool {
    if m.app != "telepulse" || m.total_bytes != total {
        return false;
    }
    if let Some(mid) = expected_media_id.filter(|s| !s.is_empty()) {
        if m.media_id != mid {
            return false;
        }
    }
    if let Some(did) = expected_doc_id.filter(|&d| d != 0) {
        if m.document_id != did {
            return false;
        }
    }
    true
}

fn load_completed_registry_from_disk(path: &Path) -> HashMap<PathBuf, (String, i64)> {
    let Ok(txt) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_str::<HashMap<String, (String, i64)>>(&txt) else {
        return HashMap::new();
    };
    raw.into_iter().map(|(k, v)| (PathBuf::from(k), v)).collect()
}

fn save_completed_registry_to_disk(path: &Path, reg: &HashMap<PathBuf, (String, i64)>) {
    let raw: HashMap<String, &(String, i64)> = reg
        .iter()
        .map(|(k, v)| (k.to_string_lossy().to_string(), v))
        .collect();
    let _ = core_ports::fs_persist::atomic_write_replaceable_json(path, &raw);
}

fn probe_download_candidate_for_identity(
    out_dir: &Path,
    candidate_name: &str,
    total: u64,
    expected_media_id: Option<&str>,
    expected_doc_id: Option<i64>,
    completed_registry: &HashMap<PathBuf, (String, i64)>,
) -> CandidateState {
    let target_path = out_dir.join(candidate_name);
    let resume_path = out_dir.join(format!("{candidate_name}.resume.json"));
    let part_path = out_dir.join(format!("{candidate_name}.part"));

    if let Ok(meta) = std::fs::metadata(&target_path) {
        if meta.len() != total || part_path.exists() || resume_path.exists() {
            return CandidateState::Occupied;
        }
        if !completed_file_matches_identity(
            &target_path,
            expected_media_id,
            expected_doc_id,
            completed_registry,
        ) {
            return CandidateState::Occupied;
        }
        return CandidateState::AlreadyComplete;
    }

    if let Ok(txt) = std::fs::read_to_string(&resume_path) {
        if let Ok(m) = serde_json::from_str::<ResumeManifest>(&txt) {
            return if manifest_matches_identity(&m, expected_media_id, expected_doc_id, total) {
                CandidateState::Available
            } else {
                CandidateState::Occupied
            };
        }
    }

    // 任何缺少有效匹配 `.resume.json` 的既有裸 `.part`（即便大小恰好等于 total 或为 0）一律视作已被占用，
    // 强制另起消歧文件名，绝不误认领第三方或异源裸分片（修复 P1-08）。
    if part_path.exists() || resume_path.exists() {
        return CandidateState::Occupied;
    }

    CandidateState::Available
}

fn migrate_legacy_partial_if_needed(
    out_dir: &Path,
    legacy_file_name: &str,
    new_file_name: &str,
    media_id: &str,
    doc_id: i64,
    total: u64,
    busy: &HashMap<PathBuf, (MediaId, u64)>,
) {
    let new_target = out_dir.join(new_file_name);
    let new_part = out_dir.join(format!("{new_file_name}.part"));
    let new_resume = out_dir.join(format!("{new_file_name}.resume.json"));
    if new_target.exists() || new_part.exists() || new_resume.exists() {
        return;
    }

    let legacy_target = out_dir.join(legacy_file_name);
    if legacy_target.exists() || busy.contains_key(&legacy_target) {
        return;
    }

    let legacy_part = out_dir.join(format!("{legacy_file_name}.part"));
    let legacy_resume = out_dir.join(format!("{legacy_file_name}.resume.json"));
    if !legacy_part.is_file() || !legacy_resume.is_file() {
        return;
    }

    let Ok(txt) = std::fs::read_to_string(&legacy_resume) else {
        return;
    };
    let Ok(m) = serde_json::from_str::<ResumeManifest>(&txt) else {
        return;
    };
    if !manifest_matches_identity(&m, Some(media_id), Some(doc_id), total) {
        return;
    }

    if let Err(e) = std::fs::rename(&legacy_part, &new_part) {
        tracing::warn!("迁移 .part 文件失败: {e}");
        return;
    }
    if let Err(e) = std::fs::rename(&legacy_resume, &new_resume) {
        tracing::warn!("迁移 .resume.json 失败，已自动回滚 .part: {e}");
        let _ = std::fs::rename(&new_part, &legacy_part);
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_safe_download_paths_for_identity<F>(
    out_dir: &Path,
    file_name: &str,
    message_id: i64,
    total: u64,
    expected_media_id: Option<&str>,
    expected_doc_id: Option<i64>,
    completed_registry: &HashMap<PathBuf, (String, i64)>,
    mut is_busy: F,
) -> Result<(PathBuf, PathBuf, PathBuf, bool), PortError>
where
    F: FnMut(&Path) -> bool,
{
    let clean_leaf = sanitize_download_leaf_name(file_name)?;
    let (stem, ext) = split_stem_ext(&clean_leaf);
    // 延迟按需生成候选文件名：常见无冲突情形仅构造 1 个字符串，不再预先分配 1000 个候选（修复 Opt #4）
    let mut try_candidate = |name: String| -> Option<(String, bool)> {
        let cand_target = out_dir.join(&name);
        if cand_target.parent() != Some(out_dir) || is_busy(&cand_target) {
            return None;
        }
        match probe_download_candidate_for_identity(
            out_dir,
            &name,
            total,
            expected_media_id,
            expected_doc_id,
            completed_registry,
        ) {
            CandidateState::AlreadyComplete => Some((name, true)),
            CandidateState::Available => Some((name, false)),
            CandidateState::Occupied => None,
        }
    };

    let chosen = try_candidate(clean_leaf.clone())
        .or_else(|| {
            if message_id > 0 {
                try_candidate(format!("{stem}_msg{message_id}{ext}")).or_else(|| {
                    (2..=999).find_map(|n| try_candidate(format!("{stem}_msg{message_id}_{n}{ext}")))
                })
            } else {
                (2..=999).find_map(|n| try_candidate(format!("{stem}_{n}{ext}")))
            }
        })
        .or_else(|| {
            // 编号候选耗尽时绝不回退到可能冲突的既有路径：按进程 ID + 纳秒时间戳生成唯一后缀并再次核验无碰撞（修复 P1-08）
            let pid = std::process::id();
            let base_ns = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (0..64u128).find_map(|salt| {
                let tag = format!("{pid:x}_{:x}", base_ns.wrapping_add(salt));
                let cand = if message_id > 0 {
                    format!("{stem}_msg{message_id}_{tag}{ext}")
                } else {
                    format!("{stem}_{tag}{ext}")
                };
                try_candidate(cand)
            })
        })
        .ok_or_else(|| {
            PortError::Engine("下载目录同名文件与未完成分片冲突过多，无法分配无冲突目标文件名".into())
        })?;

    let name = chosen.0;
    Ok((
        out_dir.join(&name),
        out_dir.join(format!("{name}.part")),
        out_dir.join(format!("{name}.resume.json")),
        chosen.1,
    ))
}

/// 为目标视频解析安全落盘路径：若目录内已存在同名但总大小/身份不同的视频，自动追加 `_msg{message_id}` 去重。
#[allow(dead_code)]
fn resolve_safe_download_paths(
    out_dir: &Path,
    file_name: &str,
    message_id: i64,
    total: u64,
) -> (PathBuf, PathBuf, PathBuf, bool) {
    let empty_reg = HashMap::new();
    resolve_safe_download_paths_for_identity(
        out_dir,
        file_name,
        message_id,
        total,
        None,
        None,
        &empty_reg,
        |_| false,
    )
    .expect("resolve_safe_download_paths candidate allocation")
}

fn pick_unused_target_path(out_dir: &Path, file_name: &str, message_id: i64) -> PathBuf {
    let (stem, ext) = split_stem_ext(file_name);
    let first = if message_id > 0 {
        format!("{stem}_msg{message_id}{ext}")
    } else {
        format!("{stem}_2{ext}")
    };
    let first_path = out_dir.join(&first);
    if !first_path.exists() {
        return first_path;
    }
    for n in 2..=999 {
        let name = if message_id > 0 {
            format!("{stem}_msg{message_id}_{n}{ext}")
        } else {
            format!("{stem}_{n}{ext}")
        };
        let p = out_dir.join(&name);
        if !p.exists() {
            return p;
        }
    }
    first_path
}

fn expected_chunk_len(chunk_idx: usize, chunk_size: usize, total_bytes: u64) -> usize {
    let offset = (chunk_idx as u64).saturating_mul(chunk_size as u64);
    if offset >= total_bytes {
        0
    } else {
        (total_bytes - offset).min(chunk_size as u64) as usize
    }
}

async fn fetch_chunk_with_retry(
    client: &Client,
    doc: &Document,
    chunk_idx: usize,
    chunk_size: usize,
    expect_len: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, PortError> {
    let mut last_err = String::new();
    let mut normal_failures = 0usize;
    for attempt in 0..5 {
        if cancel.is_cancelled() {
            return Err(PortError::Engine("任务已暂停".into()));
        }
        let mut dl = client
            .iter_download(doc)
            .chunk_size(chunk_size as i32)
            .skip_chunks(chunk_idx as i32);

        let next_res = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(PortError::Engine("任务已暂停".into())),
            r = tokio::time::timeout(std::time::Duration::from_secs(28), dl.next()) => r,
        };

        match next_res {
            Ok(Ok(Some(bytes))) if bytes.len() == expect_len => return Ok(bytes),
            Ok(Ok(Some(bytes))) => {
                last_err = format!(
                    "分片长度不完整 (实收 {} / 预期 {expect_len} 字节)",
                    bytes.len()
                );
                normal_failures += 1;
                if normal_failures >= 3 {
                    break;
                }
            }
            Ok(Ok(None)) => {
                last_err = format!("服务端提前返回空分片 (预期 {expect_len} 字节)");
                normal_failures += 1;
                if normal_failures >= 3 {
                    break;
                }
            }
            Err(_) => {
                last_err = "单分片网络读取超时 (>28s)".into();
                normal_failures += 1;
                if normal_failures >= 3 {
                    break;
                }
            }
            Ok(Err(e)) => {
                last_err = e.to_string();
                if is_file_reference_error(&last_err) || is_dropped_runner_error(&last_err) {
                    break;
                }
                if let Some(wait_secs) = parse_flood_wait_secs(&last_err) {
                    if wait_secs <= 65 && attempt < 4 {
                        tracing::warn!(chunk_idx, wait_secs, "触发 Telegram FLOOD_WAIT，智能休眠后自动继续");
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return Err(PortError::Engine("任务已暂停".into())),
                            _ = tokio::time::sleep(std::time::Duration::from_secs(wait_secs + 1)) => {}
                        }
                        continue;
                    }
                    break;
                }
                normal_failures += 1;
                if normal_failures >= 3 {
                    break;
                }
            }
        }

        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(PortError::Engine("任务已暂停".into())),
            _ = tokio::time::sleep(std::time::Duration::from_millis(250 * (attempt as u64 + 1))) => {}
        }
    }
    Err(PortError::Engine(format!(
        "分片 #{chunk_idx} 重试后仍失败 (断点已保存，可点击继续): {last_err}"
    )))
}

fn load_or_init_resume_manifest(
    resume_path: &Path,
    part_path: &Path,
    identity: ManifestIdentity<'_>,
    total_bytes: u64,
    chunk_size: usize,
    total_chunks: usize,
) -> ResumeManifest {
    let part_meta_len = std::fs::metadata(part_path).map(|m| m.len()).ok();
    // 只有当磁盘上对应的 .part 文件真实存在且体积等于预分配大小时，才信任 .resume.json 位图（修复 P1-08 孤立位图全零文件漏洞）
    if part_meta_len == Some(total_bytes) {
        if let Ok(txt) = std::fs::read_to_string(resume_path) {
            if let Ok(mut m) = serde_json::from_str::<ResumeManifest>(&txt) {
                if manifest_matches_identity(
                    &m,
                    Some(identity.media_id),
                    Some(identity.document_id),
                    total_bytes,
                ) && m.chunk_size == chunk_size
                    && m.done.len() == total_chunks
                {
                    m.app = "telepulse".into();
                    m.media_id = identity.media_id.to_string();
                    m.chat_id = identity.chat_id;
                    m.message_id = identity.message_id;
                    m.document_id = identity.document_id;
                    return m;
                }
            }
        }
    }

    // 无有效身份校验清单时，严禁盲信裸 .part 文件前缀字节为已完成分片（修复 P1-08）
    ResumeManifest {
        app: "telepulse".into(),
        media_id: identity.media_id.to_string(),
        chat_id: identity.chat_id,
        message_id: identity.message_id,
        document_id: identity.document_id,
        total_bytes,
        chunk_size,
        done: vec![false; total_chunks],
    }
}

fn save_resume_manifest(resume_path: &Path, manifest: &ResumeManifest) -> Result<(), PortError> {
    core_ports::fs_persist::atomic_write_replaceable_json(resume_path, manifest)
        .map_err(|e| PortError::Engine(format!("保存断点清单失败: {e}")))
}

fn count_completed_bytes(manifest: &ResumeManifest, total_bytes: u64) -> u64 {
    let mut sum = 0u64;
    let last_idx = manifest.done.len().saturating_sub(1);
    for (idx, &is_done) in manifest.done.iter().enumerate() {
        if is_done {
            if idx == last_idx {
                let prev = (idx * manifest.chunk_size) as u64;
                sum += total_bytes.saturating_sub(prev);
            } else {
                sum += manifest.chunk_size as u64;
            }
        }
    }
    sum.min(total_bytes)
}

#[allow(clippy::too_many_arguments)]
async fn finish_cancelled(
    mut file: tokio::fs::File,
    part_path: &Path,
    resume_path: &Path,
    manifest: &mut ResumeManifest,
    pending_unsynced: &mut Vec<usize>,
    delete_partial: &Arc<AtomicBool>,
    event_hub: &CoalescingEventHub,
    media_id: &MediaId,
    completed_bytes: u64,
    total_bytes: u64,
) -> Result<PathBuf, PortError> {
    if delete_partial.load(Ordering::Relaxed) {
        drop(file);
        pending_unsynced.clear();
        let _ = tokio::fs::remove_file(part_path).await;
        let _ = tokio::fs::remove_file(resume_path).await;
        Err(PortError::Engine("已取消下载并清理临时文件".into()))
    } else {
        // 暂停时必须先等待 `flush + sync_data` 真正落盘成功后再推进位图并写 `.resume.json`（修复 P1-08）
        if file.flush().await.is_ok() && file.sync_data().await.is_ok() {
            for pidx in pending_unsynced.drain(..) {
                manifest.done[pidx] = true;
            }
            drop(file);
            save_resume_manifest(resume_path, manifest)?;
        } else {
            pending_unsynced.clear();
            drop(file);
            return Err(PortError::Engine(
                "暂停刷盘同步失败，已保留上一次已落盘的可靠检查点".into(),
            ));
        }
        let synced_bytes = count_completed_bytes(manifest, total_bytes).min(completed_bytes.max(count_completed_bytes(manifest, total_bytes)));
        event_hub.record_progress(TransferProgress {
            media_id: media_id.clone(),
            downloaded_bytes: synced_bytes,
            total_bytes,
            speed_bps: 0,
            phase: DownloadPhase::Paused,
            active_workers: 0,
        });
        Err(PortError::Engine("已暂停（断点进度已保存，点击继续即可续传）".into()))
    }
}

/// 游客（未注册）会话调用受保护方法时，服务器返回 401 AUTH_KEY_UNREGISTERED；
/// 映射为 AuthRequired，让界面弹出登录窗口而不是报错。
fn guest_or_engine(context: &str, e: &grammers_mtsender::InvocationError) -> PortError {
    if let grammers_mtsender::InvocationError::Rpc(rpc) = e {
        if rpc.is("AUTH_KEY_UNREGISTERED") || rpc.is("AUTH_KEY_INVALID") {
            return PortError::AuthRequired(
                "当前为未登录游客会话，Telegram 服务器要求先登录一次账号（登录态会保存，之后自动恢复）".into(),
            );
        }
    }
    PortError::Engine(format!("{context}: {e}"))
}

fn is_video_doc_meta(mime: &str, fname: &str) -> bool {
    let lower_mime = mime.to_ascii_lowercase();
    let lower_name = fname.to_ascii_lowercase();
    lower_mime.starts_with("video/")
        || lower_name.ends_with(".mp4")
        || lower_name.ends_with(".mkv")
        || lower_name.ends_with(".mov")
        || lower_name.ends_with(".webm")
        || lower_name.ends_with(".avi")
        || lower_name.ends_with(".flv")
        || lower_name.ends_with(".m4v")
        || lower_name.ends_with(".ts")
        || lower_name.ends_with(".mpg")
        || lower_name.ends_with(".mpeg")
        || lower_name.ends_with(".3gp")
        || lower_name.ends_with(".wmv")
}

fn is_image_doc_meta(mime: &str, fname: &str) -> bool {
    let lower_mime = mime.trim().to_ascii_lowercase();
    let lower_name = fname.trim().to_ascii_lowercase();
    lower_mime.starts_with("image/")
        || lower_name.ends_with(".jpg")
        || lower_name.ends_with(".jpeg")
        || lower_name.ends_with(".png")
        || lower_name.ends_with(".webp")
        || lower_name.ends_with(".bmp")
        || lower_name.ends_with(".avif")
        || lower_name.ends_with(".heic")
        || lower_name.ends_with(".heif")
}

fn is_sticker_document(doc: &Document) -> bool {
    matches!(
        doc.raw.document.as_ref(),
        Some(tl::enums::Document::Document(d))
            if d.attributes
                .iter()
                .any(|attr| matches!(attr, tl::enums::DocumentAttribute::Sticker(_)))
    )
}

fn is_image_document(doc: &Document) -> bool {
    let mime = doc.mime_type().unwrap_or("");
    let fname = doc.name().unwrap_or("");
    if mime.eq_ignore_ascii_case("image/webp") && is_sticker_document(doc) {
        return false;
    }
    if is_image_doc_meta(mime, fname) {
        return true;
    }
    matches!(
        doc.raw.document.as_ref(),
        Some(tl::enums::Document::Document(d))
            if d.attributes
                .iter()
                .any(|attr| matches!(attr, tl::enums::DocumentAttribute::ImageSize(_)))
                && !d.attributes.iter().any(|attr| matches!(
                    attr,
                    tl::enums::DocumentAttribute::Video(_) | tl::enums::DocumentAttribute::Sticker(_)
                ))
    )
}

fn infer_image_mime(mime: &str, fname: &str) -> &'static str {
    let lower_mime = mime.trim().to_ascii_lowercase();
    match lower_mime.as_str() {
        "image/png" => return "image/png",
        "image/webp" => return "image/webp",
        "image/gif" => return "image/gif",
        "image/bmp" => return "image/bmp",
        "image/avif" => return "image/avif",
        "image/heic" | "image/heif" => return "image/heic",
        "image/jpeg" | "image/jpg" => return "image/jpeg",
        _ => {}
    }
    let lower_name = fname.trim().to_ascii_lowercase();
    if lower_name.ends_with(".png") {
        "image/png"
    } else if lower_name.ends_with(".webp") {
        "image/webp"
    } else if lower_name.ends_with(".gif") {
        "image/gif"
    } else if lower_name.ends_with(".bmp") {
        "image/bmp"
    } else if lower_name.ends_with(".avif") {
        "image/avif"
    } else if lower_name.ends_with(".heic") || lower_name.ends_with(".heif") {
        "image/heic"
    } else {
        "image/jpeg"
    }
}

fn image_codec_label(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => "PNG",
        "image/webp" => "WEBP",
        "image/gif" => "GIF",
        "image/bmp" => "BMP",
        "image/avif" => "AVIF",
        "image/heic" | "image/heif" => "HEIC",
        _ => "JPEG",
    }
}

fn matches_media_kind(desc: &MediaDescriptor, media_kind: Option<&str>) -> bool {
    let is_img = desc.video.mime_type.to_ascii_lowercase().starts_with("image/");
    match media_kind.map(str::trim) {
        Some("video") => !is_img,
        Some("image") => is_img,
        _ => true,
    }
}

fn extract_photo_dimensions_and_size(photo: &Photo) -> (u32, u32, u64) {
    let mut best_w = 0u32;
    let mut best_h = 0u32;
    let mut best_size = 0u64;
    for ps in photo.thumbs() {
        match ps {
            PhotoSize::Size(s) => {
                let sz = s.size.max(0) as u64;
                if sz >= best_size {
                    best_size = sz;
                    best_w = s.width.max(0) as u32;
                    best_h = s.height.max(0) as u32;
                }
            }
            PhotoSize::Progressive(p) => {
                let sz = p.sizes.iter().copied().max().unwrap_or(0).max(0) as u64;
                if sz >= best_size {
                    best_size = sz;
                    best_w = p.width.max(0) as u32;
                    best_h = p.height.max(0) as u32;
                }
            }
            PhotoSize::Cached(c) if best_w == 0 => {
                best_w = c.width.max(0) as u32;
                best_h = c.height.max(0) as u32;
                best_size = c.bytes.len() as u64;
            }
            _ => {}
        }
    }
    (best_w, best_h, best_size)
}

fn is_supported_media_message(msg: &Message) -> bool {
    match msg.media() {
        Some(Media::Document(doc)) => is_video_document(&doc) || is_image_document(&doc),
        Some(Media::Photo(_)) => true,
        _ => false,
    }
}

async fn download_whole_downloadable<D: Downloadable>(
    client: &Client,
    target: &D,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut iter = client.iter_download(target).chunk_size(512 * 1024);
    let mut out = Vec::new();
    while let Some(chunk) = iter
        .next()
        .await
        .map_err(|e| format!("拉取媒体字节失败: {e}"))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err("图片体积超出直接拉取限制".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

impl LiveMtProtoManager {
    #[allow(clippy::too_many_arguments)]
    async fn download_photo_to_disk(
        &self,
        desc: &MediaDescriptor,
        photo: Photo,
        out_dir: &Path,
        effective_file_name: &str,
        client: &mut Client,
        active_gen: &mut u64,
        cancel_token: CancellationToken,
        delete_partial_on_cancel: Arc<AtomicBool>,
    ) -> Result<PathBuf, PortError> {
        std::fs::create_dir_all(out_dir)
            .map_err(|e| PortError::Engine(format!("无法创建下载目录: {e}")))?;

        let cancel_err = || {
            PortError::Engine(if delete_partial_on_cancel.load(Ordering::Relaxed) {
                "已取消排队".into()
            } else {
                "任务已暂停".into()
            })
        };

        let _dl_permit = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => return Err(cancel_err()),
            p = self.permit_pool.acquire() => p,
        };
        self.event_hub.record_progress(TransferProgress {
            media_id: desc.media_id.clone(),
            downloaded_bytes: 0,
            total_bytes: desc.video.file_size_bytes,
            speed_bps: 0,
            phase: DownloadPhase::Downloading,
            active_workers: 1,
        });

        let photo_id = photo.id();
        let fut = download_whole_downloadable(client, &photo, 64 * 1024 * 1024);
        let bytes = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => return Err(cancel_err()),
            res = fut => match res {
                Ok(b) => b,
                Err(e) if is_dropped_runner_error(&e) => {
                    let retry_conn = tokio::select! {
                        biased;
                        _ = cancel_token.cancelled() => return Err(cancel_err()),
                        c = self.acquire_live_connection(Some(*active_gen), "请先连接并登录 Telegram") => {
                            c.map_err(PortError::AuthRequired)?
                        }
                    };
                    *client = retry_conn.0;
                    *active_gen = retry_conn.3;
                    let retry_fut = download_whole_downloadable(client, &photo, 64 * 1024 * 1024);
                    tokio::select! {
                        biased;
                        _ = cancel_token.cancelled() => return Err(cancel_err()),
                        r = retry_fut => r.map_err(PortError::Engine)?,
                    }
                }
                Err(e) => return Err(PortError::Engine(e)),
            },
        };
        if bytes.is_empty() {
            return Err(PortError::Engine("MTProto 返回空图片数据".into()));
        }

        let target_path = out_dir.join(effective_file_name);
        let stage_tmp = core_ports::fs_persist::next_unique_tmp_path(
            &target_path,
            &format!("tp_tgphoto_{}", desc.message_id.unsigned_abs()),
        );
        {
            let write_res: Result<(), String> = async {
                let mut file = tokio::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&stage_tmp)
                    .await
                    .map_err(|e| format!("无法创建图片临时文件: {e}"))?;
                file.write_all(&bytes)
                    .await
                    .map_err(|e| format!("写入图片临时文件失败: {e}"))?;
                file.flush()
                    .await
                    .map_err(|e| format!("图片刷盘失败: {e}"))?;
                file.sync_all()
                    .await
                    .map_err(|e| format!("图片落盘同步失败: {e}"))?;
                Ok(())
            }
            .await;
            if let Err(err) = write_res {
                let _ = tokio::fs::remove_file(&stage_tmp).await;
                return Err(PortError::Engine(err));
            }
        }
        let final_path =
            match core_ports::fs_persist::atomic_publish_disambiguated(&stage_tmp, &target_path) {
                Ok(p) => p,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&stage_tmp).await;
                    return Err(PortError::Engine(format!("保存图片失败: {e}")));
                }
            };
        {
            let _persist_guard = lock_unpoisoned(&self.completed_registry_persist_lock);
            let snapshot = {
                let mut reg = lock_unpoisoned(&self.completed_registry);
                reg.insert(final_path.clone(), (desc.media_id.0.clone(), photo_id));
                reg.clone()
            };
            save_completed_registry_to_disk(
                &self.data_dir.join("mtproto_completed_index.json"),
                &snapshot,
            );
        }

        let total = bytes.len() as u64;
        self.event_hub.record_progress(TransferProgress {
            media_id: desc.media_id.clone(),
            downloaded_bytes: total,
            total_bytes: total,
            speed_bps: 0,
            phase: DownloadPhase::Completed,
            active_workers: 0,
        });
        Ok(final_path)
    }
}

fn is_video_document(doc: &Document) -> bool {
    let mime = doc.mime_type().unwrap_or("");
    let fname = doc.name().unwrap_or("");
    if is_video_doc_meta(mime, fname) || doc.raw.video {
        return true;
    }
    matches!(
        doc.raw.document.as_ref(),
        Some(tl::enums::Document::Document(d))
            if d.attributes
                .iter()
                .any(|attr| matches!(attr, tl::enums::DocumentAttribute::Video(_)))
    )
}

#[allow(dead_code)]
fn is_video_message(msg: &Message) -> bool {
    let Some(Media::Document(doc)) = msg.media() else {
        return false;
    };
    is_video_document(&doc)
}

fn peer_has_noforwards(peer: &Peer) -> bool {
    match peer {
        Peer::Channel(c) => c.raw.noforwards,
        Peer::Group(g) => match &g.raw {
            tl::enums::Chat::Chat(ch) => ch.noforwards,
            tl::enums::Chat::Channel(ch) => ch.noforwards,
            _ => false,
        },
        _ => false,
    }
}

pub const MAX_TITLE_STEM_CHARS: usize = 36;
pub const MAX_DISPLAY_TITLE_CHARS: usize = 72;

pub fn split_known_video_ext<'a>(file_name: &'a str, default_ext: &str) -> (&'a str, String) {
    if let Some(idx) = file_name.rfind('.') {
        if idx > 0 {
            let ext_part = &file_name[idx + 1..];
            let lower = ext_part.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "mp4"
                    | "mkv"
                    | "mov"
                    | "webm"
                    | "avi"
                    | "flv"
                    | "m4v"
                    | "ts"
                    | "mpg"
                    | "mpeg"
                    | "3gp"
                    | "m3u8"
                    | "m4a"
                    | "mp3"
                    | "aac"
                    | "ogg"
                    | "opus"
                    | "gif"
                    | "jpg"
                    | "jpeg"
                    | "png"
                    | "webp"
                    | "bmp"
                    | "avif"
                    | "heic"
                    | "heif"
            ) {
                return (&file_name[..idx], format!(".{lower}"));
            }
        }
    }
    (file_name, default_ext.to_string())
}

/// 将视频标题规整为合法且简短的 Windows 文件名主干：超长按 Unicode 字符截断并附加单字符省略号 `…` (`\u{2026}`)，避免多连点被系统吞掉。
pub fn format_title_stem_with_ellipsis(raw: &str, max_chars: usize) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let sanitized: String = first_line
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => ' ',
            _ => c,
        })
        .collect();
    let mut collapsed = String::with_capacity(sanitized.len());
    let mut prev_space = false;
    for ch in sanitized.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    let trimmed = collapsed
        .trim_matches(' ')
        .trim_start_matches('.')
        .trim_matches(' ');
    let pre_ellipsized = trimmed.ends_with('…') || trimmed.ends_with("..");
    let body = trimmed.trim_end_matches([' ', '.', '…']);
    if body.is_empty() {
        return "video".into();
    }
    let limit = max_chars.max(1);
    let total_chars = body.chars().count();
    let mut stem = if total_chars > limit {
        let cut: String = body.chars().take(limit).collect();
        let clean_cut = cut.trim_end_matches([' ', '.', '_', '-', '…']);
        let prefix = if clean_cut.is_empty() {
            cut.as_str()
        } else {
            clean_cut
        };
        format!("{prefix}…")
    } else if pre_ellipsized {
        format!("{body}…")
    } else {
        body.to_string()
    };

    let upper = stem.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    ) {
        stem.insert(0, '_');
    }
    stem
}

pub fn build_video_title_and_filename(
    caption_text: &str,
    raw_doc_name: &str,
    mime: &str,
    msg_id: i64,
) -> (String, String) {
    let default_ext = match mime.to_ascii_lowercase().as_str() {
        "video/x-matroska" => ".mkv",
        "video/quicktime" => ".mov",
        "video/webm" => ".webm",
        "image/jpeg" | "image/jpg" => ".jpg",
        "image/png" => ".png",
        "image/webp" => ".webp",
        "image/gif" => ".gif",
        "image/bmp" => ".bmp",
        "image/avif" => ".avif",
        "image/heic" | "image/heif" => ".heic",
        _ => ".mp4",
    };
    let is_image_default = default_ext != ".mp4"
        && default_ext != ".mkv"
        && default_ext != ".mov"
        && default_ext != ".webm";
    let (raw_stem, ext) = split_known_video_ext(raw_doc_name.trim(), default_ext);
    let caption_line = caption_text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let fallback_tag = if is_image_default {
        format!("tg_photo_{msg_id}")
    } else {
        format!("tg_video_{msg_id}")
    };

    let title = if !caption_line.is_empty() {
        if caption_line.chars().count() > MAX_DISPLAY_TITLE_CHARS {
            let cut: String = caption_line.chars().take(MAX_DISPLAY_TITLE_CHARS).collect();
            format!("{}…", cut.trim_end_matches(|c: char| c.is_whitespace() || c == '.' || c == '…'))
        } else {
            caption_line.to_string()
        }
    } else if !raw_stem.trim().is_empty() {
        format_title_stem_with_ellipsis(raw_stem, MAX_DISPLAY_TITLE_CHARS)
    } else {
        fallback_tag.clone()
    };

    let stem_source = if !caption_line.is_empty() {
        caption_line.to_string()
    } else if !raw_stem.trim().is_empty() {
        raw_stem.to_string()
    } else {
        fallback_tag
    };
    let safe_stem = format_title_stem_with_ellipsis(&stem_source, MAX_TITLE_STEM_CHARS);
    (title, format!("{safe_stem}{ext}"))
}

#[allow(dead_code)]
fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect()
}

pub fn render_qr_svg(content: &str) -> Result<String, String> {
    let code = QrCode::new(content.as_bytes()).map_err(|e| e.to_string())?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(svg::Color("#111827"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

struct ThumbDownloadable {
    location: tl::enums::InputFileLocation,
    dc_id: Option<i32>,
    size: Option<usize>,
}

impl Downloadable for ThumbDownloadable {
    fn to_raw_input_location(&self) -> Option<tl::enums::InputFileLocation> {
        Some(self.location.clone())
    }

    fn size(&self) -> Option<usize> {
        self.size
    }

    fn dc_id(&self) -> Option<i32> {
        self.dc_id
    }
}

fn is_valid_image_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8])
        || bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47])
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || bytes.starts_with(b"BM")
        || (bytes.len() >= 12
            && &bytes[4..8] == b"ftyp"
            && matches!(&bytes[8..12], b"avif" | b"avis" | b"mif1" | b"heic"))
}

fn pick_best_remote_thumb(thumbs: &[PhotoSize]) -> Option<&PhotoSize> {
    const MAX_PREFERRED_BYTES: usize = 300 * 1024;
    let mut remote: Vec<&PhotoSize> = thumbs
        .iter()
        .filter(|t| matches!(t, PhotoSize::Size(_) | PhotoSize::Progressive(_)))
        .collect();
    if remote.is_empty() {
        return None;
    }
    remote.sort_by_key(|t| t.size());
    remote
        .iter()
        .copied()
        .rev()
        .find(|t| t.size() > 0 && t.size() <= MAX_PREFERRED_BYTES)
        .or_else(|| remote.iter().copied().find(|t| t.size() > MAX_PREFERRED_BYTES))
        .or_else(|| remote.last().copied())
}

fn extract_inline_thumb(thumbs: &[PhotoSize]) -> Option<Vec<u8>> {
    for t in thumbs {
        if matches!(t, PhotoSize::Cached(_)) {
            if let Some(data) = t.to_data() {
                if is_valid_image_bytes(&data) {
                    return Some(data);
                }
            }
        }
    }
    for t in thumbs {
        if matches!(t, PhotoSize::Stripped(_)) {
            if let Some(data) = t.to_data() {
                if is_valid_image_bytes(&data) {
                    return Some(data);
                }
            }
        }
    }
    None
}

async fn download_photo_size(
    client: &Client,
    thumb: &PhotoSize,
    dc_id: Option<i32>,
) -> Option<Vec<u8>> {
    const MAX_THUMB_BYTES: usize = 2 * 1024 * 1024;
    let location = thumb.to_raw_input_location()?;
    let dl = ThumbDownloadable {
        location,
        dc_id,
        size: Some(thumb.size()).filter(|&n| n > 0),
    };
    let res = tokio::time::timeout(std::time::Duration::from_secs(10), async move {
        let mut iter = client.iter_download(&dl).chunk_size(64 * 1024);
        let mut buf = Vec::with_capacity(thumb.size().clamp(8192, 128 * 1024));
        while let Some(chunk) = iter.next().await.ok().flatten() {
            if buf.len() + chunk.len() > MAX_THUMB_BYTES {
                return None;
            }
            buf.extend_from_slice(&chunk);
        }
        if is_valid_image_bytes(&buf) {
            Some(buf)
        } else {
            None
        }
    })
    .await;
    res.ok().flatten()
}

/// 生成供原生 GPU GUI (`egui::ColorImage`) 直接贴图渲染的二维码位图矩阵 `(width, rgba_pixels)`
pub fn render_qr_rgba(content: &str, scale: usize) -> Result<(usize, Vec<u8>), String> {
    let code = QrCode::new(content.as_bytes()).map_err(|e| e.to_string())?;
    let width = code.width();
    let quiet = 3usize;
    let total_modules = width + quiet * 2;
    let px_size = total_modules * scale.max(4);
    let mut rgba = vec![255u8; px_size * px_size * 4];
    let colors = code.to_colors();

    for my in 0..width {
        for mx in 0..width {
            if colors[my * width + mx] == qrcode::Color::Dark {
                let start_y = (my + quiet) * scale;
                let start_x = (mx + quiet) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        let idx = ((start_y + dy) * px_size + (start_x + dx)) * 4;
                        rgba[idx] = 15;
                        rgba[idx + 1] = 23;
                        rgba[idx + 2] = 42;
                        rgba[idx + 3] = 255;
                    }
                }
            }
        }
    }
    Ok((px_size, rgba))
}

#[cfg(test)]
mod live_network_tests {
    use super::*;
    use std::time::Duration;

    /// 真实联网冒烟测试：用本地 `.telepulse_data/credentials.json` 里的凭证连接 Telegram，
    /// 解析并真实下载一条公开频道视频。需手动运行：
    /// `cargo test -p core-telegram -- --ignored --nocapture`
    /// 可用环境变量覆盖：`TELPULSE_TEST_LINK`、`TELPULSE_TEST_PROXY`。
    #[tokio::test]
    #[ignore]
    async fn guest_connection_resolves_and_downloads_public_video() {
        let repo_data = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .map(|root| root.join(".telepulse_data"))
            .unwrap_or_default();

        let tmp = std::env::temp_dir().join("telepulse_guest_smoke");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("dl")).unwrap();

        let hub = CoalescingEventHub::new(32, Duration::from_millis(50));
        let mgr = LiveMtProtoManager::new(&tmp, hub);

        let mut cfg: SavedConnectionConfig = {
            let txt = std::fs::read_to_string(repo_data.join("credentials.json")).ok();
            match txt.and_then(|t| serde_json::from_str(&t).ok()) {
                Some(c) => c,
                None => {
                    eprintln!("[skip] 未找到 .telepulse_data/credentials.json，跳过联网测试");
                    return;
                }
            }
        };
        if let Ok(p) = std::env::var("TELPULSE_TEST_PROXY") {
            cfg.proxy_url = Some(p);
        }
        cfg.download_dir = tmp.join("dl").to_string_lossy().to_string();
        let link_url =
            std::env::var("TELPULSE_TEST_LINK").unwrap_or_else(|_| "https://t.me/Telegram/441".into());

        match mgr.connect_with_config(cfg).await {
            Ok(state) => println!("[1] 连接成功，AuthState = {state:?}"),
            Err(e) => {
                eprintln!("[skip] 连接失败（可能未开代理或网络不可达）: {e}");
                return;
            }
        }

        let link = TelegramLink::parse(&link_url).unwrap();
        let descs = match mgr.resolve_link(&link, &link_url).await {
            Ok(d) => d,
            Err(PortError::AuthRequired(msg)) => {
                println!("[guest] 游客会话被服务器拒绝（预期行为，账号登录一次后即可）: {msg}");
                return;
            }
            Err(e) => panic!("解析 {link_url} 失败: {e}"),
        };
        println!("[2] 解析到 {} 条媒体", descs.len());
        for d in &descs {
            println!(
                "    · {} · {}x{} · {:.2} MB · can_be_saved={}",
                d.video.file_name,
                d.video.width,
                d.video.height,
                d.video.file_size_bytes as f64 / 1_048_576.0,
                d.protection.can_be_saved
            );
        }
        assert!(!descs.is_empty(), "未解析到任何视频");

        let desc = descs.into_iter().next().unwrap();
        let path = mgr
            .download_video_to_disk(
                &desc,
                CancellationToken::new(),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("下载失败");
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        println!("[3] 下载落盘成功: {} ({} bytes)", path.display(), size);
        assert!(size > 0, "下载文件为空");
    }
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;

    fn mk_tl_size(photo_type: &str, w: i32, h: i32, size: i32) -> tl::enums::PhotoSize {
        tl::enums::PhotoSize::Size(tl::types::PhotoSize {
            r#type: photo_type.into(),
            w,
            h,
            size,
        })
    }

    #[test]
    fn validates_jpeg_png_webp_headers() {
        assert!(is_valid_image_bytes(&[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(is_valid_image_bytes(&[0x89, 0x50, 0x4E, 0x47, 0x0D]));
        assert!(is_valid_image_bytes(b"RIFF\x00\x00\x00\x00WEBPVP8 "));
        assert!(!is_valid_image_bytes(b"<svg></svg>"));
        assert!(!is_valid_image_bytes(&[]));
    }

    #[test]
    fn picks_best_remote_thumb_and_extracts_stripped_jpeg() {
        let doc = tl::types::Document {
            id: 1001,
            access_hash: 2002,
            file_reference: vec![1, 2, 3],
            date: 1_700_000_000,
            mime_type: "video/mp4".into(),
            size: 10_000_000,
            thumbs: Some(vec![
                tl::enums::PhotoSize::Empty(tl::types::PhotoSizeEmpty {
                    r#type: "".into(),
                }),
                tl::enums::PhotoSize::PhotoStrippedSize(tl::types::PhotoStrippedSize {
                    r#type: "i".into(),
                    bytes: vec![0x01, 0x10, 0x10, 0xAA, 0xBB],
                }),
                mk_tl_size("m", 320, 180, 24_000),
                mk_tl_size("x", 1280, 720, 420_000),
            ]),
            video_thumbs: None,
            dc_id: 5,
            attributes: vec![],
        };
        let media = Document::from_raw_media(tl::types::MessageMediaDocument {
            nopremium: false,
            spoiler: false,
            video: true,
            round: false,
            voice: false,
            document: Some(tl::enums::Document::Document(doc)),
            alt_documents: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        });
        let thumbs = media.thumbs();
        let best = pick_best_remote_thumb(&thumbs).expect("should find remote thumb");
        assert_eq!(best.photo_type(), "m");

        let stripped = extract_inline_thumb(&thumbs).expect("should reconstruct stripped JPEG");
        assert!(is_valid_image_bytes(&stripped));
        assert!(stripped.starts_with(&[0xFF, 0xD8, 0xFF, 0xE0]));
    }

    #[test]
    fn parses_telegram_flood_wait_seconds() {
        assert_eq!(parse_flood_wait_secs("rpc error 420: FLOOD_WAIT_18 caused by upload.getFile"), Some(18));
        assert_eq!(parse_flood_wait_secs("rpc error 420: FLOOD_PREMIUM_WAIT_5"), Some(5));
        assert_eq!(parse_flood_wait_secs("connection reset by peer"), None);
    }

    #[test]
    fn detects_file_reference_expiration_errors() {
        assert!(is_file_reference_error(
            "request error: rpc error 400: FILE_REFERENCE_EXPIRED caused by upload.getFile"
        ));
        assert!(is_file_reference_error("rpc error 400: FILE_REFERENCE_INVALID"));
        assert!(is_file_reference_error("rpc error 400: FILE_REFERENCE_EMPTY"));
        assert!(!is_file_reference_error("connection reset by peer"));
    }

    #[test]
    fn disambiguates_duplicate_filename_without_overwriting_existing_video() {
        let tmp = std::env::temp_dir().join(format!(
            "telepulse_dedup_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&tmp).expect("create temp dir");
        std::fs::write(tmp.join("3-会员.mp4"), vec![0xAAu8; 100]).expect("write first video");

        // 1. 目录下已存在 100 字节同名视频时，200 字节且 msg_id=7643 的视频应安全落到 3-会员_msg7643.mp4
        let (t2, p2, r2, done2) = resolve_safe_download_paths(&tmp, "3-会员.mp4", 7643, 200);
        assert!(!done2);
        assert_eq!(t2.file_name().and_then(|s| s.to_str()), Some("3-会员_msg7643.mp4"));
        assert_eq!(
            p2.file_name().and_then(|s| s.to_str()),
            Some("3-会员_msg7643.mp4.part")
        );
        assert_eq!(
            r2.file_name().and_then(|s| s.to_str()),
            Some("3-会员_msg7643.mp4.resume.json")
        );

        // 2. 若已存在相同大小的 100 字节视频，识别为已完成且不重复下载
        let (t1, _p1, _r1, done1) = resolve_safe_download_paths(&tmp, "3-会员.mp4", 7667, 100);
        assert!(done1);
        assert_eq!(t1.file_name().and_then(|s| s.to_str()), Some("3-会员.mp4"));

        // 3. 若 3-会员_msg7643.mp4.resume.json（total=200）已存在，再次解析仍命中同一路径以保证续传
        let manifest = ResumeManifest {
            app: "telepulse".into(),
            media_id: "tg:live_1_7643".into(),
            chat_id: 1,
            message_id: 7643,
            document_id: 9001,
            total_bytes: 200,
            chunk_size: 512 * 1024,
            done: vec![true],
        };
        save_resume_manifest(&r2, &manifest).unwrap();
        let (t2_resume, _, _, done2_resume) =
            resolve_safe_download_paths(&tmp, "3-会员.mp4", 7643, 200);
        assert!(!done2_resume);
        assert_eq!(
            t2_resume.file_name().and_then(|s| s.to_str()),
            Some("3-会员_msg7643.mp4")
        );

        // 4. 若另一个不同 document_id (9002) 但同为 200 字节的视频请求同一路径，必须避让而非误用 9001 的断点清单（P1-08）
        let empty_reg = HashMap::new();
        let (t_other, _, _, _) = resolve_safe_download_paths_for_identity(
            &tmp,
            "3-会员.mp4",
            7699,
            200,
            Some("tg:live_1_7699"),
            Some(9002),
            &empty_reg,
            |_| false,
        )
        .unwrap();
        assert_eq!(
            t_other.file_name().and_then(|s| s.to_str()),
            Some("3-会员_msg7699.mp4")
        );

        // 5. 若 .resume.json 标记完成但磁盘上的 .part 文件丢失，load_or_init_resume_manifest 必须重置位图为 false 而非假装存在（P1-08）
        let reset_m = load_or_init_resume_manifest(
            &r2,
            &p2,
            ManifestIdentity {
                media_id: "tg:live_1_7643",
                chat_id: 1,
                message_id: 7643,
                document_id: 9001,
            },
            200,
            512 * 1024,
            1,
        );
        assert_eq!(reset_m.done, vec![false]);

        // 6. 同名同字节数（100 字节）的外来或异源视频，在携带真实消息/文档身份时严禁直接视作已完成，而必须消歧落盘；
        //    只有已登记为同一 (media_id, document_id) 的成品才允许秒返 AlreadyComplete（P1-08）。
        let (t_foreign_same_size, _, _, done_foreign) = resolve_safe_download_paths_for_identity(
            &tmp,
            "3-会员.mp4",
            7668,
            100,
            Some("tg:live_2_7668"),
            Some(9999),
            &empty_reg,
            |_| false,
        )
        .unwrap();
        assert!(!done_foreign);
        assert_eq!(
            t_foreign_same_size.file_name().and_then(|s| s.to_str()),
            Some("3-会员_msg7668.mp4")
        );

        let mut indexed_reg = HashMap::new();
        indexed_reg.insert(tmp.join("3-会员.mp4"), ("tg:live_1_7600".to_string(), 8888));
        let (t_same_identity, _, _, done_same_identity) = resolve_safe_download_paths_for_identity(
            &tmp,
            "3-会员.mp4",
            7600,
            100,
            Some("tg:live_1_7600"),
            Some(8888),
            &indexed_reg,
            |_| false,
        )
        .unwrap();
        assert!(done_same_identity);
        assert_eq!(
            t_same_identity.file_name().and_then(|s| s.to_str()),
            Some("3-会员.mp4")
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn splits_m3u8_and_audio_extensions_cleanly() {
        assert_eq!(
            split_known_video_ext("playlist.m3u8", ".mp4"),
            ("playlist", ".m3u8".to_string())
        );
        assert_eq!(
            split_known_video_ext("podcast.m4a", ".mp4"),
            ("podcast", ".m4a".to_string())
        );
    }

    #[test]
    fn builds_title_based_filenames_with_safe_ellipsis_and_collision_guard() {
        // 1. 短中文标题保留完整标题与原始扩展名
        let (t1, f1) = build_video_title_and_filename(
            "反差女神合集第一弹",
            "3-会员.mkv",
            "video/x-matroska",
            101,
        );
        assert_eq!(t1, "反差女神合集第一弹");
        assert_eq!(f1, "反差女神合集第一弹.mkv");

        // 2. 超过 36 字符（含 Emoji 与非法字符）按 Unicode 字符截断并加单字符省略号 …
        let long_caption = "大学城最骚的反差女友真实续集完整版超清无水印珍藏合集第一部精彩回顾🔥片段: 结尾*测试\n第二行";
        let (t2, f2) = build_video_title_and_filename(long_caption, "5-会员.mp4", "video/mp4", 102);
        assert!(t2.starts_with("大学城最骚的反差女友真实续集完整版"));
        assert!(f2.ends_with("….mp4"), "expected ellipsis before ext: {f2}");
        let stem2 = f2.strip_suffix(".mp4").unwrap();
        assert_eq!(stem2.chars().count(), MAX_TITLE_STEM_CHARS + 1);
        assert!(!f2.contains("...."));

        // 3. 原本末尾自带 ASCII "..." 的标题规整为单字符 "…"，绝不产生 "....mp4"
        let (_t3, f3) = build_video_title_and_filename(
            "大学城最骚的反差女友真实续...",
            "raw.mp4",
            "video/mp4",
            103,
        );
        assert_eq!(f3, "大学城最骚的反差女友真实续….mp4");

        // 4. 无文案标题时回退原文件名；连原文件名都为空则使用 tg_video_{id}.mp4
        let (t4, f4) = build_video_title_and_filename("", "demo_clip.mov", "video/quicktime", 104);
        assert_eq!(t4, "demo_clip");
        assert_eq!(f4, "demo_clip.mov");
        let (t5, f5) = build_video_title_and_filename("", "", "video/mp4", 105);
        assert_eq!(t5, "tg_video_105");
        assert_eq!(f5, "tg_video_105.mp4");

        let (ti, fi) = build_video_title_and_filename("好看的壁纸", "", "image/jpeg", 106);
        assert_eq!(ti, "好看的壁纸");
        assert_eq!(fi, "好看的壁纸.jpg");
        let (ti2, fi2) = build_video_title_and_filename("", "", "image/png", 107);
        assert_eq!(ti2, "tg_photo_107");
        assert_eq!(fi2, "tg_photo_107.png");

        // 5. 两个长标题前 36 字完全一致时，磁盘与并发冲突均可自动 _msg{id} 避让重名
        let tmp = std::env::temp_dir().join(format!(
            "telepulse_title_dedup_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let (_p1, _, _, _) = resolve_safe_download_paths(&tmp, &f2, 7643, 1000);
        std::fs::write(tmp.join(&f2), vec![1u8; 1000]).unwrap();
        let (p2, _, _, done2) = resolve_safe_download_paths(&tmp, &f2, 7644, 2000);
        assert!(!done2);
        let name2 = p2.file_name().unwrap().to_str().unwrap();
        assert!(name2.ends_with("…_msg7644.mp4"), "got {name2}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn playback_slab_cache_enforces_identity_and_rejects_legacy_unowned_manifests() {
        let tmp = std::env::temp_dir().join(format!(
            "telepulse_slab_identity_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        let completed_file = tmp.join("same_name.mp4");
        std::fs::write(&completed_file, vec![0x11u8; 256]).unwrap();
        let reg = Mutex::new(HashMap::new());

        // 1) 未在 completed_registry 中登记身份的同名同大小文件，流式播放不得误读
        assert!(
            try_read_local_slab(
                &tmp,
                "same_name.mp4",
                500,
                256,
                0,
                Some("tg:live_1_500"),
                Some(7777),
                &reg,
            )
            .await
            .is_none()
        );

        // 2) 登记为相同 (media_id, doc_id) 后允许命中，而异源 doc_id 仍拒绝
        reg.lock()
            .unwrap()
            .insert(completed_file.clone(), ("tg:live_1_500".into(), 7777));
        assert_eq!(
            try_read_local_slab(
                &tmp,
                "same_name.mp4",
                500,
                256,
                0,
                Some("tg:live_1_500"),
                Some(7777),
                &reg,
            )
            .await
            .unwrap()
            .len(),
            256
        );
        assert!(
            try_read_local_slab(
                &tmp,
                "same_name.mp4",
                500,
                256,
                0,
                Some("tg:live_1_500"),
                Some(8888),
                &reg,
            )
            .await
            .is_none()
        );
        std::fs::remove_file(&completed_file).unwrap();

        // 3) 缺少 media_id 或 app 标记的旧版 .resume.json 一律拒绝，防止断点串片
        let part_file = tmp.join("same_name.mp4.part");
        let resume_file = tmp.join("same_name.mp4.resume.json");
        std::fs::write(&part_file, vec![0x22u8; 256]).unwrap();
        std::fs::write(
            &resume_file,
            r#"{"total_bytes":256,"chunk_size":524288,"done":[true]}"#,
        )
        .unwrap();
        assert!(!manifest_matches_identity(
            &serde_json::from_str::<ResumeManifest>(
                &std::fs::read_to_string(&resume_file).unwrap()
            )
            .unwrap(),
            Some("tg:live_1_500"),
            Some(7777),
            256,
        ));
        assert!(
            try_read_local_slab(
                &tmp,
                "same_name.mp4",
                500,
                256,
                0,
                Some("tg:live_1_500"),
                Some(7777),
                &reg,
            )
            .await
            .is_none()
        );

        // 4) 同尺寸、无身份清单的裸 `.part` 必须被判为 Occupied 并另起消歧文件名，绝不可被误认领（修复 P1-08）
        let _ = std::fs::remove_file(&resume_file);
        let bare_part = tmp.join("bare_same_size.mp4.part");
        std::fs::write(&bare_part, vec![0x33u8; 512]).unwrap();
        let (safe_target, safe_part, _, _) = resolve_safe_download_paths_for_identity(
            &tmp,
            "bare_same_size.mp4",
            901,
            512,
            Some("tg:live_1_901"),
            Some(9999),
            &HashMap::new(),
            |_| false,
        )
        .unwrap();
        assert_ne!(safe_part, bare_part);
        assert!(safe_target
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("_msg901"));

        // 5) 验证共享原子动态并发池下调时不会出现新旧许可并存（修复新 P2 / P2 #3）
        let pool = DynamicPermitPool::new(2, 1, 5);
        let p1 = pool.acquire().await;
        let p2 = pool.acquire().await;
        pool.set_limit(1);
        drop(p1);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(40), pool.acquire())
                .await
                .is_err()
        );
        drop(p2);
        let p3 = tokio::time::timeout(std::time::Duration::from_millis(200), pool.acquire())
            .await
            .unwrap();
        drop(p3);

        // 6) 底层下载路径穿越拦截与 unpoisoned 锁恢复（Qwen4 #2 / #5）
        for bad_name in [
            "../../evil.exe",
            "..\\..\\evil.exe",
            "/etc/passwd",
            "sub/clip.mp4",
            "C:\\temp\\x.mp4",
            "..",
            ".",
            "",
        ] {
            assert!(
                resolve_safe_download_paths_for_identity(
                    &tmp,
                    bad_name,
                    1,
                    1024,
                    None,
                    None,
                    &HashMap::new(),
                    |_| false,
                )
                .is_err(),
                "expected path traversal rejection for {bad_name:?}"
            );
        }
        let ok_paths = resolve_safe_download_paths_for_identity(
            &tmp,
            "normal_video.mp4",
            1,
            1024,
            None,
            None,
            &HashMap::new(),
            |_| false,
        )
        .unwrap();
        assert_eq!(ok_paths.0.parent(), Some(tmp.as_path()));

        let poison_m = std::sync::Arc::new(Mutex::new(42u32));
        let pm2 = poison_m.clone();
        let _ = std::thread::spawn(move || {
            let _g = pm2.lock().unwrap();
            panic!("intentional poison test");
        })
        .join();
        assert_eq!(*lock_unpoisoned(&poison_m), 42u32);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_dropped_sender_pool_runner_errors() {
        assert!(is_dropped_runner_error(
            "解析公开频道 @demo_channel 失败: request error: dropped: SenderPoolRunner was dropped during retry at send"
        ));
        assert!(is_dropped_runner_error(
            "request error: dropped: SenderPoolRunner was dropped during receive"
        ));
        assert!(!is_dropped_runner_error("rpc error 400: USERNAME_NOT_OCCUPIED"));
    }

    #[test]
    fn recognizes_video_documents_by_attribute_when_mime_is_generic() {
        let doc_raw = tl::types::Document {
            id: 42,
            access_hash: 99,
            file_reference: vec![],
            date: 1_700_000_000,
            mime_type: "application/octet-stream".into(),
            size: 12_345_678,
            thumbs: None,
            video_thumbs: None,
            dc_id: 5,
            attributes: vec![tl::enums::DocumentAttribute::Video(
                tl::types::DocumentAttributeVideo {
                    round_message: false,
                    supports_streaming: true,
                    nosound: false,
                    duration: 120.0,
                    w: 1920,
                    h: 1080,
                    preload_prefix_size: None,
                    video_start_ts: None,
                    video_codec: None,
                },
            )],
        };
        let doc = Document::from_raw_media(tl::types::MessageMediaDocument {
            nopremium: false,
            spoiler: false,
            video: true,
            round: false,
            voice: false,
            document: Some(tl::enums::Document::Document(doc_raw)),
            alt_documents: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        });
        assert!(is_video_document(&doc));
    }

    #[tokio::test]
    async fn auto_reconnects_aborted_sender_pool_runner_with_generation_guard() {
        use grammers_session::types::{ChannelKind, PeerAuth};

        let tmp = std::env::temp_dir().join(format!(
            "telepulse_reconnect_unit_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let hub = CoalescingEventHub::new(16, std::time::Duration::from_millis(20));
        let mgr = LiveMtProtoManager::new(&tmp, hub);

        let sess = Arc::new(PersistentFileSession::load_or_create(mgr.session_path()).unwrap());
        let real_auth = PeerAuth::from_hash(4127865713888575585);
        sess.cache_peer(PeerInfo::Channel {
            id: 3926848551,
            auth: Some(real_auth),
            kind: Some(ChannelKind::Megagroup),
        })
        .await
        .unwrap();

        let min_channel = tl::enums::Chat::Channel(tl::types::Channel {
            creator: false,
            left: false,
            broadcast: false,
            verified: false,
            megagroup: true,
            restricted: false,
            signatures: false,
            min: true,
            scam: false,
            has_link: false,
            has_geo: false,
            slowmode_enabled: false,
            call_active: false,
            call_not_empty: false,
            fake: false,
            gigagroup: false,
            noforwards: false,
            join_to_send: false,
            join_request: false,
            forum: false,
            stories_hidden: false,
            stories_hidden_min: false,
            stories_unavailable: false,
            signature_profiles: false,
            autotranslation: false,
            broadcast_messages_allowed: false,
            monoforum: false,
            forum_tabs: false,
            in_news: false,
            forum_sidebar: false,
            id: 3926848551,
            access_hash: Some(999999999),
            title: "涩涩合集".into(),
            username: None,
            photo: tl::enums::ChatPhoto::Empty,
            date: 1_700_000_000,
            restriction_reason: None,
            admin_rights: None,
            banned_rights: None,
            default_banned_rights: None,
            participants_count: None,
            usernames: None,
            stories_max_id: None,
            color: None,
            profile_color: None,
            emoji_status: None,
            level: None,
            subscription_until_date: None,
            bot_verification_icon: None,
            send_paid_messages_stars: None,
            linked_monoforum_id: None,
            linked_community_id: None,
            pinned_msg_id: None,
        });
        sess.cache_peer(PeerInfo::from(&min_channel)).await.unwrap();
        let cached = sess
            .peer(PeerId::channel_unchecked(3926848551))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cached.auth(), Some(real_auth));

        let cfg = SavedConnectionConfig {
            api_id: 12345,
            api_hash: "0123456789abcdef0123456789abcdef".into(),
            proxy_url: Some("socks5://127.0.0.1:7890".into()),
            download_dir: tmp.to_string_lossy().to_string(),
        };
        let (cli1, abort1) = spawn_mtproto_pool(sess.clone(), &cfg);
        let gen1 = mgr.next_conn_gen.fetch_add(1, Ordering::Relaxed);
        *mgr.conn.lock().await = Some(ConnectedClient {
            config: cfg,
            session: sess,
            client: cli1,
            runner_abort: abort1.clone(),
            generation: gen1,
            account_user_id: Arc::new(std::sync::atomic::AtomicI64::new(0)),
        });

        abort1.abort();
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert!(abort1.is_finished());

        let (_, _, _, gen2) = mgr
            .acquire_live_connection(None, "missing")
            .await
            .expect("should auto-recreate pool when runner finished");
        assert!(gen2 > gen1);

        let (_, _, _, gen3) = mgr
            .acquire_live_connection(Some(gen1), "missing")
            .await
            .expect("old failed generation should not trigger redundant rebuild");
        assert_eq!(gen3, gen2);

        let (_, _, _, gen4) = mgr
            .acquire_live_connection(Some(gen2), "missing")
            .await
            .expect("matching failed_gen should trigger forced rebuild");
        assert!(gen4 > gen2);

        mgr.conn.lock().await.take();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sanitize_download_leaf_name_rejects_windows_reserved_stems() {
        for bad in ["CON", "CON.mp4", "nul.txt", "LPT1.mkv", "com9.webm", "aux"] {
            assert!(
                sanitize_download_leaf_name(bad).is_err(),
                "expected reserved Windows stem {bad:?} to be rejected"
            );
        }
        assert_eq!(sanitize_download_leaf_name("control.mp4").unwrap(), "control.mp4");
        assert_eq!(sanitize_download_leaf_name("video_con1.mp4").unwrap(), "video_con1.mp4");
    }

    #[tokio::test]
    async fn fetch_slab_512k_reads_verified_local_file_offline() {
        let tmp = std::env::temp_dir().join(format!(
            "telepulse_offline_slab_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let hub = CoalescingEventHub::new(8, std::time::Duration::from_millis(20));
        let mgr = LiveMtProtoManager::new(&tmp, hub);

        let mid = MediaId("tg:offline_channel_77".into());
        let file_name = "offline_verified.mp4";
        let file_path = tmp.join(file_name);
        let payload = vec![0x5A_u8; 640 * 1024];
        std::fs::write(&file_path, &payload).unwrap();

        {
            let mut meta = lock_unpoisoned(&mgr.desc_meta);
            meta.insert(mid.clone(), (file_name.to_string(), 77, payload.len() as u64));
        }
        {
            let mut custom = lock_unpoisoned(&mgr.custom_paths);
            custom.insert(mid.clone(), (tmp.clone(), file_name.to_string()));
        }
        {
            let mut reg = lock_unpoisoned(&mgr.completed_registry);
            reg.insert(file_path.clone(), (mid.0.clone(), 880077));
        }

        assert!(!mgr.is_connected().await);
        let slab0 = mgr
            .fetch_slab_512k(&mid, 0)
            .await
            .expect("offline fetch_slab_512k must read local verified file before requiring connection");
        assert_eq!(slab0.len(), 512 * 1024);
        assert!(slab0.iter().all(|&b| b == 0x5A));

        let slab1 = mgr.fetch_slab_512k(&mid, 1).await.unwrap();
        assert_eq!(slab1.len(), 128 * 1024);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn migrate_legacy_partial_rolls_back_part_if_resume_rename_fails() {
        let tmp = std::env::temp_dir().join(format!(
            "telepulse_migrate_rollback_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let legacy_name = "legacy.mp4";
        let new_name = "new_name.mp4";
        let legacy_part = tmp.join(format!("{legacy_name}.part"));
        let legacy_resume = tmp.join(format!("{legacy_name}.resume.json"));
        let new_part = tmp.join(format!("{new_name}.part"));
        let new_resume = tmp.join(format!("{new_name}.resume.json"));

        std::fs::write(&legacy_part, b"partial-bytes").unwrap();
        let manifest = ResumeManifest {
            app: "telepulse".into(),
            media_id: "tg:test_1".into(),
            chat_id: 1,
            message_id: 2,
            document_id: 12345,
            total_bytes: 1024,
            chunk_size: 512,
            done: vec![true, false],
        };
        std::fs::write(&legacy_resume, serde_json::to_string(&manifest).unwrap()).unwrap();

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _lock_handle = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&legacy_resume)
                .unwrap();

            let busy = HashMap::new();
            migrate_legacy_partial_if_needed(
                &tmp,
                legacy_name,
                new_name,
                "tg:test_1",
                12345,
                1024,
                &busy,
            );
            assert!(
                legacy_part.exists(),
                "legacy .part must be rolled back when .resume.json rename fails"
            );
            assert!(
                !new_part.exists() && !new_resume.exists(),
                "neither new .part nor new .resume.json should remain after rollback"
            );
            drop(_lock_handle);
        }

        let busy = HashMap::new();
        migrate_legacy_partial_if_needed(&tmp, legacy_name, new_name, "tg:test_1", 12345, 1024, &busy);
        assert!(new_part.exists() && new_resume.exists());
        assert!(!legacy_part.exists() && !legacy_resume.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn caches_photo_bytes_with_eviction_and_unique_temp_paths() {
        let dir = std::env::temp_dir().join(format!("tp_oss_photo_cache_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hub = CoalescingEventHub::new(16, std::time::Duration::from_millis(50));
        let mgr = LiveMtProtoManager::new(&dir, hub);

        for i in 0..30 {
            let mid = MediaId(format!("tg:live_1_{i}_p{i}"));
            mgr.cache_photo_bytes(&mid, Bytes::from(vec![b'a'; 128]));
        }
        assert!(lock_unpoisoned(&mgr.photo_bytes_cache).len() <= MAX_CACHED_PHOTOS);
        assert!(is_image_doc_meta("image/heif", "shot.heif"));
        assert_eq!(split_known_video_ext("apple.HEIF", ".mp4"), ("apple", ".heif".to_string()));

        let p1 = core_ports::fs_persist::next_unique_tmp_path(&dir.join("a.jpg"), "tp_tgphoto_1");
        let p2 = core_ports::fs_persist::next_unique_tmp_path(&dir.join("a.jpg"), "tp_tgphoto_1");
        assert_ne!(p1, p2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn multi_account_session_vault_isolates_slots_and_preserves_other_accounts() {
        let dir = std::env::temp_dir().join(format!(
            "tp-oss-multi-acct-{}-{}",
            std::process::id(),
            unix_secs_now()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let hub = CoalescingEventHub::new(8, std::time::Duration::from_millis(20));
        let mgr = LiveMtProtoManager::new(&dir, hub);

        let legacy = mgr.session_path();
        let sess1 = Arc::new(PersistentFileSession::load_or_create(&legacy).unwrap());
        sess1.set_home_dc_id(5).await.unwrap();
        let uid1_slot = Arc::new(std::sync::atomic::AtomicI64::new(0));
        mgr.record_authorized_session(&sess1, &uid1_slot, 111, "Alice".into(), Some("alice_tg".into()))
            .await
            .unwrap();
        assert!(!legacy.exists(), "legacy session must be retired after migration");
        assert!(dir.join("mtproto_session_u111.json").is_file());

        let staging = mgr.staging_session_path();
        let sess2 = Arc::new(PersistentFileSession::new_empty(&staging));
        sess2.set_home_dc_id(2).await.unwrap();
        let uid2_slot = Arc::new(std::sync::atomic::AtomicI64::new(0));
        mgr.record_authorized_session(&sess2, &uid2_slot, 222, "Bob".into(), None)
            .await
            .unwrap();
        assert!(!staging.exists());
        assert_eq!(mgr.list_saved_accounts().len(), 2);
        assert_eq!(mgr.active_home_dc(), 2);

        let (maybe_next, logged_out) = mgr.remove_saved_account(111).await.unwrap();
        assert!(maybe_next.is_none());
        assert!(!logged_out);
        assert!(!dir.join("mtproto_session_u111.json").exists());
        assert!(dir.join("mtproto_session_u222.json").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
