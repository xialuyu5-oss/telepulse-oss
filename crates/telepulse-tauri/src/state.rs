//! `state`: 持久化用户界面状态（已解析媒体库、任务列表与断点进度）、本地文件归属登记表以及应用设置。
//!
//! 解耦说明（修复 Opt #1 / N01 / N02 / P1-11 / P2-07）：
//! - 直接依赖 `core_ports::fs_persist` 读写持久化设置与归属状态；
//! - 设置文件采用“可替换设置 (`atomic_write_replaceable_json`)”，UI 状态与文件归属登记采用“保留已验证有效备份 (`atomic_write_ledger_json`)”。

use crate::cache_ops::{is_direct_file_in_dir, normalize_path_key, same_authorized_file};
use crate::system_ops::read_resume_bitmap;
use core_ports::fs_persist::{
    atomic_write_ledger_json, atomic_write_replaceable_json, load_ledger_json, lock_file_exclusive,
};
use core_ports::MediaDescriptor;
use ffi_bridge::{
    format_title_stem_with_ellipsis, split_known_video_ext, MAX_TITLE_STEM_CHARS,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static IMPORT_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub player: String,
    pub custom_player_paths: HashMap<String, String>,
    pub notify_on_done: bool,
    pub open_folder_on_done: bool,
    pub close_behavior: String,
    pub clipboard_watch: bool,
    pub auto_resume_list: bool,
    pub filename_pattern: String,
    #[serde(default)]
    pub naming_schema_version: u8,
    pub max_concurrent_tasks: usize,
    pub workers_per_task: usize,
    pub web_video_quality: String,
    pub web_proxy_policy: String,
    pub web_cookies_browser: String,
    #[serde(default)]
    pub web_cookies_profile: String,
    pub web_cookies_file: String,
    #[serde(default)]
    pub web_platform_cookies: HashMap<String, String>,
    pub custom_yt_dlp_path: String,
    #[serde(default)]
    pub allow_ytdlp_remote_ejs: bool,
    pub organize_by_source: bool,
    pub default_play_mode: String,
    pub tg_flood_auto_retry: bool,
    pub language: String,
    pub privacy_mode: bool,
    pub privacy_hover_peek: bool,
    #[serde(default = "default_boss_hotkey")]
    pub boss_hotkey: String,
    #[serde(default = "default_true")]
    pub boss_auto_privacy: bool,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub download_dir: String,
}

fn default_boss_hotkey() -> String {
    "Alt+Q".to_string()
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "dark".to_string()
}

pub fn clamp_oss_quality(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "720" | "720p" => "720",
        "480" | "480p" => "480",
        _ => "1080",
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            player: "potplayer".into(),
            custom_player_paths: HashMap::new(),
            notify_on_done: true,
            open_folder_on_done: false,
            close_behavior: "quit".into(),
            clipboard_watch: true,
            auto_resume_list: true,
            filename_pattern: "{title}".into(),
            naming_schema_version: 2,
            max_concurrent_tasks: 2,
            workers_per_task: 8,
            web_video_quality: "1080".into(),
            web_proxy_policy: "auto".into(),
            web_cookies_browser: "none".into(),
            web_cookies_profile: String::new(),
            web_cookies_file: String::new(),
            web_platform_cookies: HashMap::new(),
            custom_yt_dlp_path: String::new(),
            allow_ytdlp_remote_ejs: false,
            organize_by_source: false,
            default_play_mode: "internal".into(),
            tg_flood_auto_retry: true,
            language: "zh-CN".into(),
            privacy_mode: false,
            privacy_hover_peek: false,
            boss_hotkey: default_boss_hotkey(),
            boss_auto_privacy: true,
            theme: default_theme(),
            download_dir: String::new(),
        }
    }
}

/* ——— 原生侧文件归属与活跃引用登记表（修复 N01 / N02 / P2-07） ——— */

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnedMediaRecord {
    pub media_id: String,
    pub path: String,
    /// `true` 仅代表由本应用通过字节流排他创建于 `data_dir/imports` 内的受管副本；
    /// 用户经文件选择器导入的本机原片恒为 `false`，任何删除路径严禁删除原片！
    pub app_managed_copy: bool,
    /// 当前仍在媒体列表引用（覆盖前端刚导入尚未防抖写回 `ui_state.json` 的窗口）
    pub active_in_library: bool,
    pub created_at: u64,
    /// 原生登记单调序号：防止早于本次登记构造的旧 `ui_state` 快照把刚导入的成品标为非活跃（修复 P2-07）。
    #[serde(default)]
    pub registered_at_seq: u64,
    /// 最近一次状态变更（登记或停用）单调序号：防止旧快照重新激活已停用记录。
    #[serde(default)]
    pub updated_at_seq: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedOwnedMedia {
    #[serde(default)]
    last_seq: u64,
    #[serde(default)]
    entries: HashMap<String, OwnedMediaRecord>,
}

impl PersistedOwnedMedia {
    fn effective_max_seq(&self) -> u64 {
        self.entries
            .values()
            .map(|r| r.registered_at_seq.max(r.updated_at_seq))
            .max()
            .unwrap_or(0)
            .max(self.last_seq)
    }
}

pub struct OwnedMediaRegistry {
    file_path: PathBuf,
    lock_path: PathBuf,
    imports_dir: PathBuf,
    inner: Mutex<PersistedOwnedMedia>,
    seq: AtomicU64,
    load_failed: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RemoveMediaCacheOutcome {
    pub removed_count: usize,
    pub failed_media_ids: Vec<String>,
}

impl OwnedMediaRegistry {
    pub fn load(data_dir: &Path) -> Self {
        let imports_dir = data_dir.join("imports");
        let _ = std::fs::create_dir_all(&imports_dir);
        let file_path = data_dir.join("owned_media.json");
        let lock_path = data_dir.join("owned_media.lock");
        let _flock = match lock_file_exclusive(&lock_path, Duration::from_secs(10)) {
            Ok(guard) => guard,
            Err(e) => {
                tracing::error!(
                    "owned_media.lock 获取失败，已标记引用表不完整以禁止破坏性清理: {e}"
                );
                return Self {
                    file_path,
                    lock_path,
                    imports_dir,
                    inner: Mutex::new(PersistedOwnedMedia::default()),
                    seq: AtomicU64::new(0),
                    load_failed: true,
                };
            }
        };
        match load_ledger_json::<PersistedOwnedMedia>(&file_path) {
            Ok(opt) => {
                let mut persisted = opt.unwrap_or_default();
                let max_seq = persisted.effective_max_seq();
                persisted.last_seq = max_seq;
                Self {
                    file_path,
                    lock_path,
                    imports_dir,
                    inner: Mutex::new(persisted),
                    seq: AtomicU64::new(max_seq),
                    load_failed: false,
                }
            }
            Err(e) => {
                tracing::error!("owned_media.json 读取失败，已标记引用表不完整以禁止破坏性清理: {e}");
                Self {
                    file_path,
                    lock_path,
                    imports_dir,
                    inner: Mutex::new(PersistedOwnedMedia::default()),
                    seq: AtomicU64::new(0),
                    load_failed: true,
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn is_healthy(&self) -> bool {
        !self.load_failed
    }

    pub fn is_load_failed(&self) -> bool {
        self.load_failed
    }

    pub fn current_seq(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }

    /// 注册媒体归属并返回最新原生单调序号（供前端在后续 `saveUiState` 携带，杜绝延迟旧快照反撤销新登记，修复 P2-07 / P1-05）。
    pub fn register_media(
        &self,
        media_id: &str,
        path: &Path,
        app_managed_copy: bool,
    ) -> Result<u64, String> {
        if self.load_failed {
            return Err("owned_media.json 启动加载失败，已拒绝写入未持久化的归属记录".into());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let is_really_app_copy = app_managed_copy && is_direct_file_in_dir(path, &self.imports_dir);
        let path_str = path.to_string_lossy().to_string();
        let mut guard = self.inner.lock().expect("owned_media lock");

        let _flock = lock_file_exclusive(&self.lock_path, Duration::from_secs(10))?;
        let (mut staged, from_disk) = match load_ledger_json::<PersistedOwnedMedia>(&self.file_path)? {
            Some(disk) => (disk, true),
            None if guard.entries.is_empty() && guard.last_seq == 0 => {
                (PersistedOwnedMedia::default(), false)
            }
            None => {
                return Err(
                    "owned_media.json 磁盘账本异常缺失且内存非空，已拒绝覆盖或清理".into(),
                );
            }
        };
        // Another instance may have deactivated the cached entry. Only trust the locked ledger.
        if let Some(existing) = staged.entries.get(media_id) {
            if from_disk
                && existing.path == path_str
                && existing.app_managed_copy == is_really_app_copy
                && existing.active_in_library
            {
                let floor = staged.effective_max_seq();
                self.seq.fetch_max(floor, Ordering::SeqCst);
                *guard = staged;
                return Ok(self.current_seq());
            }
        }

        let created_at = staged
            .entries
            .get(media_id)
            .map(|e| e.created_at)
            .filter(|&ts| ts > 0)
            .unwrap_or(now);
        let disk_max = staged.effective_max_seq();
        let next_seq = (self.seq.fetch_add(1, Ordering::SeqCst) + 1).max(disk_max.saturating_add(1));
        self.seq.fetch_max(next_seq, Ordering::SeqCst);
        staged.last_seq = staged.last_seq.max(next_seq);

        staged.entries.insert(
            media_id.to_string(),
            OwnedMediaRecord {
                media_id: media_id.to_string(),
                path: path_str,
                app_managed_copy: is_really_app_copy,
                active_in_library: true,
                created_at,
                registered_at_seq: next_seq,
                updated_at_seq: next_seq,
            },
        );
        atomic_write_ledger_json(&self.file_path, &staged)?;
        *guard = staged;
        Ok(next_seq)
    }

    /// 仅用于启动时将历史升级前遗留的合法应用私有目录媒体一次性批量补登（最多落盘一次，绝不覆盖既有 `created_at`）。
    pub fn migrate_legacy_entries_batch(
        &self,
        entries: Vec<(String, PathBuf, bool)>,
    ) -> Result<usize, String> {
        if entries.is_empty() {
            return Ok(0);
        }
        if self.load_failed {
            return Err("owned_media.json 启动加载失败，已拒绝写入未持久化的归属记录".into());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut guard = self.inner.lock().expect("owned_media lock");
        let _flock = lock_file_exclusive(&self.lock_path, Duration::from_secs(10))?;
        let mut staged = match load_ledger_json::<PersistedOwnedMedia>(&self.file_path)? {
            Some(disk) => disk,
            None if guard.entries.is_empty() && guard.last_seq == 0 => {
                PersistedOwnedMedia::default()
            }
            None => {
                return Err(
                    "owned_media.json 磁盘账本异常缺失且内存非空，已拒绝覆盖或清理".into(),
                );
            }
        };
        // The file lock spans the batch, so a single floor covers all subsequent increments.
        let disk_max = staged.effective_max_seq();
        self.seq.fetch_max(disk_max, Ordering::SeqCst);
        let mut added = 0usize;
        for (media_id, path, app_managed_copy) in entries {
            if staged.entries.contains_key(&media_id) {
                continue;
            }
            let is_really_app_copy =
                app_managed_copy && is_direct_file_in_dir(&path, &self.imports_dir);
            let next_seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
            staged.last_seq = staged.last_seq.max(next_seq);
            staged.entries.insert(
                media_id.clone(),
                OwnedMediaRecord {
                    media_id,
                    path: path.to_string_lossy().to_string(),
                    app_managed_copy: is_really_app_copy,
                    active_in_library: true,
                    created_at: now,
                    registered_at_seq: next_seq,
                    updated_at_seq: next_seq,
                },
            );
            added += 1;
        }
        if added > 0 {
            atomic_write_ledger_json(&self.file_path, &staged)?;
            *guard = staged;
        }
        Ok(added)
    }

    /// 同步 `ui_state` 保存后的在库活跃标记（仅更新既有登记的展示活跃位，绝不授予新所有权）：
    /// - 严格依据**前端构造该快照时已观测到的 `client_observed_seq`** 保护较新条目（`registered_at_seq > client_observed_seq` 恒受保护，即便请求延迟超过 5 秒也绝不被旧视图反撤销，修复 P2-07）；
    /// - 仅在至少一条活跃位真正变化时在 OS 文件锁内写盘，重复保存相同媒体库时写盘次数严格为 0。
    pub fn sync_active_library_ids(
        &self,
        active_ids: &HashSet<String>,
        client_observed_seq: u64,
    ) -> bool {
        if self.load_failed {
            return false;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut guard = self.inner.lock().expect("owned_media lock");
        let Ok(_flock) = lock_file_exclusive(&self.lock_path, Duration::from_secs(10)) else {
            return false;
        };
        let mut staged = match load_ledger_json::<PersistedOwnedMedia>(&self.file_path) {
            Ok(Some(disk)) => disk,
            Ok(None) => {
                // Fail closed: 已有内存登记或历史序号但磁盘账本消失时，禁止用内存旧快照重建并撤销条目
                if !guard.entries.is_empty() || guard.last_seq > 0 {
                    return false;
                }
                PersistedOwnedMedia::default()
            }
            Err(_) => {
                // Fail closed: 跨进程或磁盘读取失败时严禁用内存旧快照覆盖账本
                return false;
            }
        };
        let disk_max = staged.effective_max_seq();
        self.seq.fetch_max(disk_max, Ordering::SeqCst);
        let mut staged_last_seq = staged.last_seq.max(disk_max);
        let mut changed = false;
        for (id, rec) in staged.entries.iter_mut() {
            let in_ui = active_ids.contains(id);
            if in_ui {
                let latest_entry_seq = rec.registered_at_seq.max(rec.updated_at_seq);
                if !rec.active_in_library
                    && client_observed_seq > 0
                    && client_observed_seq >= latest_entry_seq
                {
                    let react_seq = (self.seq.fetch_add(1, Ordering::SeqCst) + 1)
                        .max(staged_last_seq.saturating_add(1));
                    self.seq.fetch_max(react_seq, Ordering::SeqCst);
                    staged_last_seq = staged_last_seq.max(react_seq);
                    rec.active_in_library = true;
                    rec.updated_at_seq = react_seq;
                    changed = true;
                }
            } else if rec.active_in_library {
                // 任何在前端观测序号之后登记或重新激活的条目，即使 UI 保存延迟超过 5 秒也绝不撤销
                let protected_by_seq =
                    rec.registered_at_seq.max(rec.updated_at_seq) > client_observed_seq;
                let protected_by_grace = now.saturating_sub(rec.created_at) < 5;
                if !protected_by_seq && !protected_by_grace {
                    let deact_seq = (self.seq.fetch_add(1, Ordering::SeqCst) + 1)
                        .max(staged_last_seq.saturating_add(1));
                    self.seq.fetch_max(deact_seq, Ordering::SeqCst);
                    staged_last_seq = staged_last_seq.max(deact_seq);
                    rec.active_in_library = false;
                    rec.updated_at_seq = deact_seq;
                    changed = true;
                }
            }
        }
        staged.last_seq = staged_last_seq;
        if changed {
            if atomic_write_ledger_json(&self.file_path, &staged).is_ok() {
                *guard = staged;
                return true;
            }
            return false;
        }
        *guard = staged;
        false
    }

    pub fn managed_copy_media_ids(&self) -> Vec<String> {
        let guard = self.inner.lock().expect("owned_media lock");
        guard
            .entries
            .iter()
            .filter(|(_, r)| r.app_managed_copy)
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn is_managed_copy(&self, media_id: &str) -> bool {
        let guard = self.inner.lock().expect("owned_media lock");
        guard
            .entries
            .get(media_id)
            .is_some_and(|r| r.app_managed_copy)
    }

    /// 持锁读取账本后，仅在受管副本删除成功或确认已缺失时移除其登记，批量写盘一次。
    pub fn remove_by_media_ids(&self, media_ids: &[String]) -> Result<usize, String> {
        self.remove_by_media_ids_with_policy(media_ids, true)
    }

    pub fn remove_by_media_ids_with_policy(
        &self,
        media_ids: &[String],
        delete_managed_copies: bool,
    ) -> Result<usize, String> {
        self.remove_by_media_ids_detailed(media_ids, delete_managed_copies, false)
            .map(|o| o.removed_count)
    }

    pub fn remove_by_media_ids_detailed(
        &self,
        media_ids: &[String],
        delete_managed_copies: bool,
        forget_missing_managed: bool,
    ) -> Result<RemoveMediaCacheOutcome, String> {
        if self.load_failed {
            return Err("owned_media.json 启动加载失败，已拒绝破坏性删除媒体文件".into());
        }
        let mut guard = self.inner.lock().expect("owned_media lock");
        let _flock = lock_file_exclusive(&self.lock_path, Duration::from_secs(10))?;
        let mut staged = match load_ledger_json::<PersistedOwnedMedia>(&self.file_path)? {
            Some(disk) => disk,
            None if guard.entries.is_empty() && guard.last_seq == 0 => {
                PersistedOwnedMedia::default()
            }
            None => {
                return Err(
                    "owned_media.json 磁盘账本缺失且内存非空，已拒绝破坏性删除受管媒体副本".into(),
                );
            }
        };
        let disk_max = staged.effective_max_seq();
        let mut seen = HashSet::new();
        let mut mutated = false;
        let mut removed_count = 0usize;
        let mut failed_media_ids = Vec::new();

        for id in media_ids {
            if !seen.insert(id) {
                continue;
            }
            let Some(rec) = staged.entries.get(id) else {
                continue;
            };
            if forget_missing_managed && !rec.app_managed_copy {
                // 前端会移除所有未列为失败的记录，刷新时必须保留非受管项。
                failed_media_ids.push(id.clone());
                continue;
            }
            if rec.app_managed_copy {
                if !delete_managed_copies && !forget_missing_managed {
                    continue;
                }
                let p = PathBuf::from(&rec.path);
                // 刷新只复核缺失，即使文件重新出现也不能删除。
                if !forget_missing_managed && is_direct_file_in_dir(&p, &self.imports_dir) {
                    match std::fs::remove_file(&p) {
                        Ok(()) => removed_count += 1,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(_) => {
                            failed_media_ids.push(id.clone());
                            continue;
                        }
                    }
                } else {
                    let missing = p.parent() == Some(self.imports_dir.as_path())
                        && !p.components().any(|c| c == std::path::Component::ParentDir)
                        && matches!(
                            std::fs::symlink_metadata(&p),
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound
                        );
                    if !missing {
                        failed_media_ids.push(id.clone());
                        continue;
                    }
                }
            }
            staged.entries.remove(id);
            mutated = true;
        }

        if mutated {
            let next_seq = self.current_seq().max(disk_max).saturating_add(1);
            staged.last_seq = staged.last_seq.max(next_seq);
            atomic_write_ledger_json(&self.file_path, &staged)?;
            self.seq.fetch_max(next_seq, Ordering::SeqCst);
        }
        *guard = staged;
        drop(_flock);
        drop(guard);

        Ok(RemoveMediaCacheOutcome {
            removed_count,
            failed_media_ids,
        })
    }

    #[allow(dead_code)]
    pub fn collect_active_normalized_paths(&self) -> HashSet<String> {
        let guard = self.inner.lock().expect("owned_media lock");
        guard
            .entries
            .values()
            .filter(|r| r.active_in_library)
            .map(|r| normalize_path_key(Path::new(&r.path)))
            .collect()
    }

    /// 供缓存清理在执行 `remove_file` 前一刻做实时二次核验（修复 P2-07 竞态窗口）。
    /// 持跨进程 `owned_media.lock` 重新从磁盘读取并收集所有活跃本地路径键（锁序 `inner -> owned_media.lock`，供清缓存单次加载 O(C+R)，失败即 fail-closed）。
    pub fn collect_active_normalized_paths_from_disk(&self) -> Result<HashSet<String>, String> {
        if self.load_failed {
            return Err("owned_media.json 启动读取失败，已阻止破坏性缓存清理".into());
        }
        let mut guard = self.inner.lock().expect("owned_media lock");
        let _flock = lock_file_exclusive(&self.lock_path, Duration::from_secs(10))?;
        let staged = match load_ledger_json::<PersistedOwnedMedia>(&self.file_path)? {
            Some(disk) => disk,
            None if guard.entries.is_empty() && guard.last_seq == 0 => {
                PersistedOwnedMedia::default()
            }
            None => {
                return Err(
                    "owned_media.json 磁盘账本异常缺失且内存非空，已拒绝覆盖或清理".into(),
                );
            }
        };
        *guard = staged.clone();
        Ok(staged
            .entries
            .values()
            .filter(|r| r.active_in_library)
            .map(|r| normalize_path_key(Path::new(&r.path)))
            .collect())
    }

    #[allow(dead_code)]
    pub fn is_active_normalized_path(&self, norm_key: &str) -> bool {
        let guard = self.inner.lock().expect("owned_media lock");
        guard
            .entries
            .values()
            .any(|r| r.active_in_library && normalize_path_key(Path::new(&r.path)) == norm_key)
    }

    pub fn contains_canonical_path(&self, canon: &Path) -> bool {
        let key = normalize_path_key(canon);
        let guard = self.inner.lock().expect("owned_media lock");
        guard.entries.values().any(|r| {
            let rec_path = Path::new(&r.path);
            normalize_path_key(rec_path) == key || same_authorized_file(rec_path, canon)
        })
    }

    pub fn resolve_path_for_media_id(&self, media_id: &str) -> Option<PathBuf> {
        let guard = self.inner.lock().expect("owned_media lock");
        guard
            .entries
            .get(media_id)
            .map(|r| PathBuf::from(&r.path))
            .filter(|p| p.is_file())
    }
}

/// 在 `data_dir/imports` 下使用 `create_new(true)` 排他创建唯一导入副本文件，
/// 彻底避免同秒/并发导入同名文件互相截断覆盖（修复 N02）。
pub fn create_exclusive_import_file(
    imports_dir: &Path,
    raw_file_name: &str,
) -> Result<(PathBuf, std::fs::File), String> {
    std::fs::create_dir_all(imports_dir)
        .map_err(|e| format!("无法创建导入缓存目录: {e}"))?;
    let (raw_stem, ext) = split_known_video_ext(raw_file_name.trim(), ".mp4");
    let clean_stem = format_title_stem_with_ellipsis(raw_stem, MAX_TITLE_STEM_CHARS);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);

    for _ in 0..128 {
        let seq = IMPORT_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = imports_dir.join(format!("{clean_stem}_{millis}_{seq}{ext}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("创建排他导入文件失败: {e}")),
        }
    }
    Err("并发导入文件名分配冲突过多，请重试".into())
}

fn is_windows_reserved_stem(raw: &str) -> bool {
    let upper = raw.trim().to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// 统一约束单个路径/文件名组件的字节长度上限（<= 200 UTF-8 字节）并规避 Windows 保留设备名（修复 P2-05）。
pub fn finalize_filename_component(raw_stem: &str, ext: &str, fallback_stem: &str) -> String {
    const MAX_COMPONENT_BYTES: usize = 200;
    let clean_ext = if ext.len() > 24 { ".mp4" } else { ext };
    let budget = MAX_COMPONENT_BYTES.saturating_sub(clean_ext.len()).max(8);
    let mut stem = truncate_utf8_bytes(raw_stem.trim(), budget)
        .trim_matches(|c| c == ' ' || c == '.')
        .to_string();
    if stem.is_empty() {
        stem = fallback_stem.to_string();
    }
    if is_windows_reserved_stem(&stem) {
        stem = format!("_{stem}");
    }
    stem = truncate_utf8_bytes(&stem, budget)
        .trim_matches(|c| c == ' ' || c == '.')
        .to_string();
    if stem.is_empty() {
        stem = fallback_stem.to_string();
    }
    format!("{stem}{clean_ext}")
}

fn clean_path_segment(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\r' | '\n' | '\t' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect::<String>()
        .trim_matches(|c| c == ' ' || c == '.')
        .chars()
        .take(max_chars)
        .collect();
    if cleaned.is_empty() {
        "默认分组".into()
    } else if is_windows_reserved_stem(&cleaned) {
        format!("_{cleaned}")
    } else {
        truncate_utf8_bytes(&cleaned, 180)
            .trim_matches(|c| c == ' ' || c == '.')
            .to_string()
    }
}

fn extract_archive_folder_name(source_label: &str) -> String {
    let s = source_label.trim();
    if s.contains("收藏夹") {
        return "Telegram 收藏夹".into();
    }
    if let Some(rest) = s.strip_prefix("私密群组 ") {
        let base = rest.split(" · ").next().unwrap_or(rest);
        return clean_path_segment(base, 42);
    }
    if let Some(rest) = s.strip_prefix("公开频道 ") {
        let base = rest.split(" · ").next().unwrap_or(rest);
        return clean_path_segment(base, 42);
    }
    if let Some((platform_part, _creator)) = s.split_once(" · ") {
        return clean_path_segment(platform_part, 32);
    }
    clean_path_segment(s, 42)
}

pub fn build_target_dir_and_filename(
    base_dir: &str,
    source_label: &str,
    message_id: i64,
    title: &str,
    orig_file_name: &str,
    settings: &AppSettings,
) -> (String, String) {
    let mut dir = PathBuf::from(base_dir);
    if settings.organize_by_source {
        let folder = extract_archive_folder_name(source_label);
        dir.push(folder);
    }

    let (raw_stem, ext) = split_known_video_ext(orig_file_name.trim(), ".mp4");
    let title_source = if title.trim().is_empty() {
        raw_stem
    } else {
        title
    };
    let title_stem = format_title_stem_with_ellipsis(title_source, MAX_TITLE_STEM_CHARS);
    let orig_stem = format_title_stem_with_ellipsis(raw_stem, 48);
    let source_tag = extract_archive_folder_name(source_label);
    let id_str = if message_id > 0 {
        message_id.to_string()
    } else {
        "media".into()
    };

    let formatted_stem = match settings.filename_pattern.trim() {
        "" | "{title}" => title_stem,
        "[{source}] {title}" => format!("[{source_tag}] {title_stem}"),
        "{id}_{title}" => format!("{id_str}_{title_stem}"),
        "[{source}] {fileName}" => format!("[{source_tag}] {orig_stem}"),
        "{id}_{fileName}" => format!("{id_str}_{orig_stem}"),
        _ => orig_stem,
    };
    let formatted = finalize_filename_component(&formatted_stem, &ext, &id_str);

    (dir.to_string_lossy().to_string(), formatted)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedTask {
    pub id: String,
    pub media_id: String,
    pub status: String,
    pub received: u64,
    pub total: u64,
    pub queued_at: u64,
    pub created_at: u64,
    pub finished_at: Option<u64>,
    pub resume_at: Option<f64>,
    pub interrupted: bool,
    pub error: Option<String>,
    pub local_path: Option<String>,
    #[serde(default)]
    pub requested_quality: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedTgAccountArchive {
    pub media_items: Vec<MediaDescriptor>,
    pub tasks: Vec<PersistedTask>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedUiState {
    pub media_items: Vec<MediaDescriptor>,
    pub tasks: Vec<PersistedTask>,
    pub selected_id: Option<String>,
    #[serde(default)]
    pub owned_media_seq: Option<u64>,
    #[serde(default)]
    pub active_tg_uid: Option<i64>,
    #[serde(default)]
    pub tg_account_archives: HashMap<String, PersistedTgAccountArchive>,
}

fn migrate_loaded_settings(mut settings: AppSettings) -> (AppSettings, bool) {
    let mut changed = false;
    if settings.naming_schema_version < 2 {
        let pat = settings.filename_pattern.trim();
        if pat.is_empty() || pat == "{fileName}" {
            settings.filename_pattern = "{title}".into();
        }
        settings.naming_schema_version = 2;
        changed = true;
    }
    let clamped_q = clamp_oss_quality(&settings.web_video_quality);
    if settings.web_video_quality != clamped_q {
        settings.web_video_quality = clamped_q.to_string();
        changed = true;
    }
    (settings, changed)
}

pub fn try_load_settings(data_dir: &Path) -> Result<AppSettings, String> {
    let p = data_dir.join("app_settings.json");
    let parsed = match std::fs::read(&p) {
        Ok(bytes) => serde_json::from_slice::<AppSettings>(&bytes)
            .map_err(|e| format!("解析 app_settings.json 失败: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(AppSettings::default()),
        Err(e) => return Err(format!("读取 app_settings.json 失败: {e}")),
    };
    let (migrated, changed) = migrate_loaded_settings(parsed);
    if changed {
        let _ = save_settings(data_dir, &migrated);
    }
    Ok(migrated)
}

pub fn load_settings(data_dir: &Path) -> AppSettings {
    try_load_settings(data_dir).unwrap_or_else(|e| {
        tracing::warn!("app_settings.json 读取异常，回退默认配置: {e}");
        AppSettings::default()
    })
}

pub fn save_settings(data_dir: &Path, settings: &AppSettings) -> Result<(), String> {
    let p = data_dir.join("app_settings.json");
    let mut normalized = settings.clone();
    if normalized.naming_schema_version < 2 {
        normalized.naming_schema_version = 2;
    }
    normalized.web_video_quality = clamp_oss_quality(&normalized.web_video_quality).to_string();
    atomic_write_replaceable_json(&p, &normalized)
}

fn try_migrate_partial_file(from_dir: &Path, old_name: &str, to_dir: &Path, new_name: &str) {
    if old_name.eq_ignore_ascii_case(new_name) && from_dir == to_dir {
        return;
    }
    let new_target = to_dir.join(new_name);
    let new_part = to_dir.join(format!("{new_name}.part"));
    let new_resume = to_dir.join(format!("{new_name}.resume.json"));
    if new_target.exists() || new_part.exists() || new_resume.exists() {
        return;
    }
    let old_part = from_dir.join(format!("{old_name}.part"));
    let old_resume = from_dir.join(format!("{old_name}.resume.json"));
    if old_part.is_file() && old_resume.is_file() {
        let _ = std::fs::create_dir_all(to_dir);
        let _ = std::fs::rename(&old_part, &new_part);
        let _ = std::fs::rename(&old_resume, &new_resume);
    }
}

pub fn try_load_ui_state(data_dir: &Path, download_dir: &str) -> Result<PersistedUiState, String> {
    let settings = load_settings(data_dir);
    let p = data_dir.join("ui_state.json");
    let mut state = load_ledger_json::<PersistedUiState>(&p)?.unwrap_or_default();

    let completed_local_names: HashMap<String, String> = state
        .tasks
        .iter()
        .filter_map(|t| {
            let lp = t.local_path.as_ref()?;
            let path = Path::new(lp);
            if path.is_file() {
                let name = path.file_name()?.to_str()?.to_string();
                return Some((t.media_id.clone(), name));
            }
            None
        })
        .collect();

    for media in &mut state.media_items {
        if let Some(done_name) = completed_local_names.get(&media.media_id.0) {
            media.video.file_name = done_name.clone();
            continue;
        }
        let legacy_path = Path::new(download_dir).join(&media.video.file_name);
        if let Ok(meta) = std::fs::metadata(&legacy_path) {
            if meta.len() > 0 && meta.len() == media.video.file_size_bytes {
                continue;
            }
        }
        if !media.title.trim().is_empty() && settings.filename_pattern.trim() != "{fileName}" {
            let (target_dir, expected_fname) = build_target_dir_and_filename(
                download_dir,
                &media.source_label,
                media.message_id,
                &media.title,
                &media.video.file_name,
                &settings,
            );
            if expected_fname != media.video.file_name {
                try_migrate_partial_file(
                    Path::new(download_dir),
                    &media.video.file_name,
                    Path::new(&target_dir),
                    &expected_fname,
                );
                media.video.file_name = expected_fname;
            }
        }
    }

    let by_id: HashMap<String, &MediaDescriptor> = state
        .media_items
        .iter()
        .map(|m| (m.media_id.0.clone(), m))
        .collect();

    for t in &mut state.tasks {
        let Some(media) = by_id.get(&t.media_id) else {
            continue;
        };
        if let Some(lp) = &t.local_path {
            if Path::new(lp).is_file() {
                t.status = "done".into();
                t.received = t.total;
                t.interrupted = false;
                continue;
            }
        }
        let (target_dir, target_fname) = build_target_dir_and_filename(
            download_dir,
            &media.source_label,
            media.message_id,
            &media.title,
            &media.video.file_name,
            &settings,
        );
        let check_dirs = if target_dir == download_dir {
            vec![target_dir.as_str()]
        } else {
            vec![target_dir.as_str(), download_dir]
        };

        if t.status == "downloading" || t.status == "queued" || t.status == "paused" {
            if !t.media_id.starts_with("ext:")
                && !t.media_id.starts_with("direct:")
                && !t.media_id.starts_with("hls:")
            {
                let bm = check_dirs.iter().find_map(|dir| {
                    read_resume_bitmap(dir, &target_fname, 192)
                        .or_else(|| read_resume_bitmap(dir, &media.video.file_name, 192))
                });
                if let Some(bm) = bm {
                    t.received = bm.completed_bytes;
                    if t.total > 0 {
                        t.resume_at = Some((bm.completed_bytes as f64) / (t.total as f64));
                    }
                }
            } else if t.total > 0 && t.received > 0 {
                t.resume_at = Some((t.received as f64) / (t.total as f64));
            }
            if t.status == "downloading" || t.status == "queued" {
                t.status = "paused".into();
                t.interrupted = true;
            }
        }
    }
    Ok(state)
}

pub fn save_ui_state(data_dir: &Path, ui_state: &PersistedUiState) -> Result<(), String> {
    let p = data_dir.join("ui_state.json");
    atomic_write_ledger_json(&p, ui_state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn builds_subfolders_and_filename_patterns_safely() {
        let mut s = AppSettings {
            organize_by_source: true,
            filename_pattern: "[{source}] {fileName}".into(),
            ..Default::default()
        };

        let (dir, name) = build_target_dir_and_filename(
            r"C:\Downloads\TelePulse",
            "私密群组 水蜜桃影视 2.0",
            7643,
            "演示标题",
            "3-会员.mp4",
            &s,
        );
        assert!(dir.ends_with("水蜜桃影视 2.0"), "dir={dir}");
        assert_eq!(name, "[水蜜桃影视 2.0] 3-会员.mp4");

        s.filename_pattern = "{title}".into();
        let (_dir2, name2) = build_target_dir_and_filename(
            r"C:\Downloads\TelePulse",
            "哔哩哔哩 · UP主",
            99,
            "新片: 测试/片段*",
            "raw_123.mp4",
            &s,
        );
        assert_eq!(name2, "新片_ 测试_片段_.mp4");

        let legacy: AppSettings =
            serde_json::from_str(r#"{"filename_pattern":"{fileName}"}"#).unwrap();
        assert_eq!(legacy.naming_schema_version, 0);
        let (migrated, changed) = migrate_loaded_settings(legacy);
        assert!(changed);
        assert_eq!(migrated.filename_pattern, "{title}");
    }

    #[test]
    fn managed_removal_keeps_invalid_paths_and_forgets_only_confirmed_deletions() {
        let dir = std::env::temp_dir().join(format!("tp_owned_remove_{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let imports = dir.join("imports");
        std::fs::create_dir(&imports).unwrap();
        let present = imports.join("present.mp4");
        std::fs::write(&present, b"copy").unwrap();
        std::fs::create_dir(imports.join("directory")).unwrap();

        // 模拟已登记后路径失效或账本中的路径越界。
        let mut ledger = PersistedOwnedMedia::default();
        for (id, path) in [
            ("present", present.clone()),
            ("missing", imports.join("missing.mp4")),
            ("refresh", imports.join("refresh.mp4")),
            ("outside", dir.join("missing.mp4")),
            ("directory", imports.join("directory")),
        ] {
            ledger.entries.insert(
                id.into(),
                OwnedMediaRecord {
                    media_id: id.into(),
                    path: path.to_string_lossy().into_owned(),
                    app_managed_copy: true,
                    active_in_library: true,
                    created_at: 0,
                    registered_at_seq: 1,
                    updated_at_seq: 1,
                },
            );
        }
        atomic_write_ledger_json(&dir.join("owned_media.json"), &ledger).unwrap();
        let reg = OwnedMediaRegistry::load(&dir);
        assert!(reg.is_managed_copy("missing"));
        let refresh = ["present", "outside", "directory", "refresh"].map(String::from);
        let outcome = reg
            .remove_by_media_ids_detailed(&refresh, false, true)
            .unwrap();
        assert_eq!(outcome.removed_count, 0);
        assert_eq!(outcome.failed_media_ids, ["present", "outside", "directory"]);
        assert!(present.exists() && reg.is_managed_copy("present"));
        assert!(!OwnedMediaRegistry::load(&dir).is_managed_copy("refresh"));

        let ids = ["outside", "present", "directory", "outside", "missing"].map(String::from);
        let outcome = reg.remove_by_media_ids_detailed(&ids, true, false).unwrap();
        assert_eq!(outcome.removed_count, 1);
        assert_eq!(outcome.failed_media_ids, ["outside", "directory"]);
        assert!(!present.exists());
        assert_eq!(reg.current_seq(), 3);
        let reloaded = OwnedMediaRegistry::load(&dir);
        assert_eq!(
            reloaded.current_seq(),
            3,
            "persisted last_seq must survive restart even after deleting highest-seq entries"
        );
        for registry in [&reg, &reloaded] {
            assert!(registry.is_managed_copy("outside"));
            assert!(registry.is_managed_copy("directory"));
            assert!(!registry.is_managed_copy("missing"));
            assert!(!registry.is_managed_copy("present"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn exclusive_import_and_owned_registry_protect_user_originals_and_concurrent_copies() {
        let dir = std::env::temp_dir().join(format!("tp_owned_reg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data_dir = dir.join("data");
        let imports_dir = data_dir.join("imports");
        let sibling_dir = data_dir.join("imports_user_originals");
        std::fs::create_dir_all(&imports_dir).unwrap();
        std::fs::create_dir_all(&sibling_dir).unwrap();

        // N02: Two concurrent same-millisecond byte imports of identical name get distinct files & contents
        let (p1, mut f1) = create_exclusive_import_file(&imports_dir, "demo.mp4").unwrap();
        let (p2, mut f2) = create_exclusive_import_file(&imports_dir, "demo.mp4").unwrap();
        assert_ne!(p1, p2);
        f1.write_all(b"VIDEO_CONTENT_A").unwrap();
        f2.write_all(b"VIDEO_CONTENT_B").unwrap();
        drop(f1);
        drop(f2);
        assert_eq!(std::fs::read(&p1).unwrap(), b"VIDEO_CONTENT_A");
        assert_eq!(std::fs::read(&p2).unwrap(), b"VIDEO_CONTENT_B");

        // N01: Path-imported user original inside sibling `imports_user_originals/` MUST NEVER be deleted on remove!
        let user_orig = sibling_dir.join("precious_original.mp4");
        std::fs::write(&user_orig, b"USER_ORIGINAL").unwrap();

        let reg = OwnedMediaRegistry::load(&data_dir);
        reg.register_media("local:copy_a", &p1, true).unwrap();
        reg.register_media("local:orig_u", &user_orig, false).unwrap();

        let preserved_removed = reg
            .remove_by_media_ids_with_policy(
                &["local:copy_a".to_string(), "local:orig_u".to_string()],
                false,
            )
            .unwrap();
        assert_eq!(preserved_removed, 0);
        assert!(p1.exists(), "managed copy MUST survive when delete_managed_copies=false");
        assert!(
            reg.managed_copy_media_ids().contains(&"local:copy_a".to_string()),
            "managed copy entry MUST remain registered when delete_managed_copies=false"
        );
        assert!(user_orig.exists(), "user original MUST survive");

        reg.register_media("local:orig_u", &user_orig, false).unwrap();
        let removed = reg
            .remove_by_media_ids(&["local:copy_a".to_string(), "local:orig_u".to_string()])
            .unwrap();
        assert_eq!(removed, 1);
        assert!(!p1.exists(), "app-managed copy in imports/ should be deleted");
        assert!(
            user_orig.exists(),
            "user original in sibling directory MUST survive!"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn owned_registry_avoids_redundant_writes_and_blocks_stale_ui_snapshot_revocation() {
        let dir = std::env::temp_dir().join(format!("tp_owned_seq_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data_dir = dir.join("data");
        let imports_dir = data_dir.join("imports");
        std::fs::create_dir_all(&imports_dir).unwrap();

        let reg = OwnedMediaRegistry::load(&data_dir);
        let old_snap_seq = reg.current_seq();

        let (p_fresh, mut f) = create_exclusive_import_file(&imports_dir, "fresh.mp4").unwrap();
        f.write_all(b"FRESH_IMPORT").unwrap();
        drop(f);
        reg.register_media("local:fresh1", &p_fresh, true).unwrap();
        let created_at_1 = reg
            .inner
            .lock()
            .unwrap()
            .entries
            .get("local:fresh1")
            .unwrap()
            .created_at;

        // 重复登记完全相同的记录：零重写且保留原始 created_at
        reg.register_media("local:fresh1", &p_fresh, true).unwrap();
        let created_at_2 = reg
            .inner
            .lock()
            .unwrap()
            .entries
            .get("local:fresh1")
            .unwrap()
            .created_at;
        assert_eq!(created_at_1, created_at_2);

        // 重复同步完全相同的活跃媒体 ID 集合：不触发任何归属账本写盘
        let mut active = HashSet::new();
        active.insert("local:fresh1".to_string());
        assert!(!reg.sync_active_library_ids(&active, reg.current_seq()));

        // 模拟 UI 快照在途延迟超过 5 秒（即使回拨 created_at 超过宽限期），只要其观测序号早于新登记序号，绝不撤销活跃标记（修复 P2-07）
        {
            let mut g = reg.inner.lock().unwrap();
            if let Some(rec) = g.entries.get_mut("local:fresh1") {
                rec.created_at = rec.created_at.saturating_sub(60);
            }
            atomic_write_ledger_json(&reg.file_path, &*g).unwrap();
        }
        let empty = HashSet::new();
        assert!(!reg.sync_active_library_ids(&empty, old_snap_seq));
        assert!(reg.is_active_normalized_path(&normalize_path_key(&p_fresh)));

        // Deactivation & reactivation both bump updated_at_seq; stale or zero-seq snapshots cannot flip state.
        let latest_seq = reg.current_seq();
        assert!(reg.sync_active_library_ids(&empty, latest_seq));
        assert!(!reg.is_active_normalized_path(&normalize_path_key(&p_fresh)));
        assert!(!reg.sync_active_library_ids(&active, 0));
        assert!(!reg.sync_active_library_ids(&active, old_snap_seq));
        assert!(!reg.is_active_normalized_path(&normalize_path_key(&p_fresh)));
        let after_deact_seq = reg.current_seq();
        assert!(after_deact_seq > latest_seq);
        assert!(reg.sync_active_library_ids(&active, after_deact_seq));
        assert!(reg.is_active_normalized_path(&normalize_path_key(&p_fresh)));
        let after_react_seq = reg.current_seq();
        assert!(after_react_seq > after_deact_seq);
        assert!(!reg.sync_active_library_ids(&empty, after_deact_seq));
        assert!(reg.is_active_normalized_path(&normalize_path_key(&p_fresh)));

        // Missing ledger on disk while memory is non-empty MUST fail closed on cleanup and registration.
        std::fs::remove_file(&reg.file_path).unwrap();
        let _ = std::fs::remove_file(dir.join("data/owned_media.json.bak"));
        assert!(reg.collect_active_normalized_paths_from_disk().is_err());
        assert!(reg.register_media("local:fresh1", &p_fresh, true).is_err());
        assert!(!reg.sync_active_library_ids(&active, reg.current_seq()));

        // Fail-closed test: corrupted owned_media.json on disk refuses remove_by_media_ids AND preserves file!
        std::fs::write(&reg.file_path, b"{corrupt_json").unwrap();
        let _ = std::fs::remove_file(dir.join("data/owned_media.json.bak"));
        let corrupt_reg = OwnedMediaRegistry::load(&data_dir);
        assert!(!corrupt_reg.is_healthy());
        assert!(corrupt_reg.register_media("local:unpersisted", &p_fresh, true).is_err());
        assert!(corrupt_reg.remove_by_media_ids(&["local:fresh1".to_string()]).is_err());
        assert!(p_fresh.exists(), "fail-closed remove MUST preserve managed file when ledger is unhealthy");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filename_component_caps_utf8_bytes_and_prefixes_reserved_windows_names() {
        let s = AppSettings {
            filename_pattern: "{title}".into(),
            ..Default::default()
        };
        let long_cjk = "中文长标题".repeat(40);
        let (_, name) = super::build_target_dir_and_filename("C:\\dl", "src", 42, &long_cjk, "raw.mp4", &s);
        assert!(name.len() <= 200, "byte len was {}", name.len());
        assert!(name.ends_with(".mp4"));

        let (_, reserved) = super::build_target_dir_and_filename("C:\\dl", "src", 7, "CON", "CON.mp4", &s);
        assert!(reserved.starts_with("_CON"), "got {reserved}");
    }

    #[test]
    fn privacy_and_boss_settings_default_gracefully_from_legacy_json() {
        let legacy: AppSettings = serde_json::from_str(r#"{"notify_on_done":false}"#).unwrap();
        assert!(!legacy.notify_on_done);
        assert!(!legacy.privacy_mode);
        assert!(!legacy.privacy_hover_peek);
        assert_eq!(legacy.boss_hotkey, "Alt+Q");
        assert!(legacy.boss_auto_privacy);
        assert_eq!(legacy.theme, "dark");
    }
}
