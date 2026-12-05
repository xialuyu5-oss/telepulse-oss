//! `cache_ops`: 归属感知的跨进程文件锁、内核文件身份核验与磁盘缓存安全清理工具。

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileKernelId {
    pub dev: u64,
    pub ino_hi: u64,
    pub ino_lo: u64,
}

pub fn read_file_kernel_id(path: &Path) -> Option<FileKernelId> {
    let f = std::fs::File::open(path).ok()?;
    file_kernel_id(&f)
}

/// 通过内核文件标识 `(dev, ino)` 判定两个路径是否指向同一物理文件（兼容大小写不敏感与大小写敏感卷，修复 R7 P1 #4）。
pub fn same_authorized_file(a: &Path, b: &Path) -> bool {
    if let (Some(ka), Some(kb)) = (read_file_kernel_id(a), read_file_kernel_id(b)) {
        return ka == kb;
    }
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => normalize_path_key(&ca) == normalize_path_key(&cb),
        _ => false,
    }
}

/// 获取应用级文件生命周期跨进程独占锁（协调多桌面实例的导入发布与缓存清理，修复 R7 P1 #3）。
pub fn acquire_file_lifecycle_lock(
    data_dir: &Path,
) -> Result<core_ports::fs_persist::FileLockGuard, String> {
    let _ = std::fs::create_dir_all(data_dir);
    let lock_path = data_dir.join("file_lifecycle.lock");
    core_ports::fs_persist::lock_file_exclusive(&lock_path, Duration::from_secs(10))
}

#[cfg(windows)]
fn file_kernel_id(file: &std::fs::File) -> Option<FileKernelId> {
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[repr(C)]
    struct ByHandleFileInformation {
        file_attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }

    #[link(name = "Kernel32")]
    extern "system" {
        fn GetFileInformationByHandle(
            file: *mut std::ffi::c_void,
            info: *mut ByHandleFileInformation,
        ) -> i32;
    }

    let mut info = unsafe { std::mem::zeroed::<ByHandleFileInformation>() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok != 0 {
        Some(FileKernelId {
            dev: u64::from(info.volume_serial_number),
            ino_hi: u64::from(info.file_index_high),
            ino_lo: u64::from(info.file_index_low),
        })
    } else {
        None
    }
}

#[cfg(unix)]
fn file_kernel_id(file: &std::fs::File) -> Option<FileKernelId> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().ok()?;
    Some(FileKernelId {
        dev: meta.dev(),
        ino_hi: 0,
        ino_lo: meta.ino(),
    })
}

#[cfg(not(any(windows, unix)))]
fn file_kernel_id(_file: &std::fs::File) -> Option<FileKernelId> {
    None
}

/// 与前端 `frontend/src/types.ts` 中 `CacheStatsPayload` 字段 1:1 严格对齐（P2-06）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStatsPayload {
    pub cache_dir: String,
    pub download_dir: String,
    pub thumb_bytes: u64,
    pub thumb_files: usize,
    pub temp_import_bytes: u64,
    pub temp_import_files: usize,
    pub incomplete_part_bytes: u64,
    pub incomplete_part_files: usize,
    pub completed_video_bytes: u64,
    pub completed_video_files: usize,
    pub reclaimable_bytes: u64,
}

/// 与前端 `frontend/src/types.ts` 中 `CacheClearResult` 字段 1:1 严格对齐（P2-06）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheClearResult {
    pub freed_bytes: u64,
    pub removed_files: usize,
    pub stats: CacheStatsPayload,
}

/* ——— 磁盘缓存扫描与安全清理（严格验证应用归属标识 + 完整引用保护集，修复 P1-12 / P2-07 / N01） ——— */

#[derive(Debug, Clone, Default)]
pub struct CacheProtectionSet {
    /// 当前仍在引用的本地导入视频路径（统一归一化小写）
    pub referenced_local_paths: HashSet<String>,
    /// 当前任务列表中仍保留的任务 `media_id`（含 downloading / queued / paused / failed）
    pub active_or_paused_media_ids: HashSet<String>,
    /// 当前未完成任务期望使用的目标文件名（小写）
    pub active_or_paused_file_names: HashSet<String>,
    /// 若 UI 状态文件或归属索引读取失败（true），禁止对分片与导入目录做任何破坏性删除，统计仅返回缩略图空间
    pub protection_incomplete: bool,
}

pub fn normalize_path_key(p: &Path) -> String {
    let raw = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    #[cfg(windows)]
    {
        raw.to_string_lossy().replace('/', "\\").to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.to_string_lossy().replace('\\', "/")
    }
}

/// 组件级严格父目录包含判定：仅当 `candidate` 是普通文件且其规范化父目录精确等于 `expected_dir` 时返回 `true`。
/// 彻底封堵 `imports_backup` 等同前缀兄弟目录误命中漏洞（修复 N01）。
pub fn is_direct_file_in_dir(candidate: &Path, expected_dir: &Path) -> bool {
    let Ok(canon_dir) = std::fs::canonicalize(expected_dir) else {
        return false;
    };
    let Ok(meta) = std::fs::symlink_metadata(candidate) else {
        return false;
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return false;
    }
    let Ok(canon_file) = std::fs::canonicalize(candidate) else {
        return false;
    };
    canon_file.parent() == Some(canon_dir.as_path())
}

fn dir_size_and_count(root: &Path) -> (u64, usize) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return (0, 0);
    };
    let mut bytes = 0u64;
    let mut count = 0usize;
    for entry in rd.flatten() {
        let p = entry.path();
        if let Ok(ft) = entry.file_type() {
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let (b, c) = dir_size_and_count(&p);
                bytes = bytes.saturating_add(b);
                count += c;
            } else if let Ok(meta) = entry.metadata() {
                bytes = bytes.saturating_add(meta.len());
                count += 1;
            }
        }
    }
    (bytes, count)
}

pub fn cleanup_orphaned_staging_files(
    data_dir: &Path,
    min_age_secs: u64,
    active_staged_keys: &HashSet<String>,
) -> usize {
    let staging_dir = data_dir.join("imports_staging");
    let Ok(rd) = std::fs::read_dir(&staging_dir) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut removed = 0usize;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() || ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if active_staged_keys.contains(&normalize_path_key(&p)) {
            continue;
        }
        if min_age_secs > 0 {
            let expired = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mtime| now.duration_since(mtime).ok())
                .is_some_and(|age| age.as_secs() >= min_age_secs);
            if !expired {
                continue;
            }
        }
        if std::fs::remove_file(&p).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn collect_unreferenced_imports(
    data_dir: &Path,
    protection: &CacheProtectionSet,
) -> Vec<(PathBuf, u64)> {
    if protection.protection_incomplete {
        return Vec::new();
    }
    let mut out = Vec::new();
    for folder in ["imports", "imported"] {
        let dir = data_dir.join(folder);
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_file() || ft.is_symlink() {
                continue;
            }
            let p = entry.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if name.starts_with('.') || name.ends_with(".part") {
                    continue;
                }
            }
            let key = normalize_path_key(&p);
            if protection.referenced_local_paths.contains(&key) {
                continue;
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push((p, len));
        }
    }
    out
}

fn count_completed_videos(download_dir: &Path) -> (u64, usize) {
    let Ok(rd) = std::fs::read_dir(download_dir) else {
        return (0, 0);
    };
    let mut bytes = 0u64;
    let mut files = 0usize;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ft.is_dir() {
            let (b, c) = count_completed_videos(&p);
            bytes = bytes.saturating_add(b);
            files += c;
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            ext.as_str(),
            "mp4" | "mkv" | "mov" | "webm" | "m4v" | "avi" | "m4a" | "mp3" | "gif"
        ) {
            let name_lower = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !name_lower.ends_with(".temp.mp4")
                && !name_lower.contains(".part.")
                && !name_lower.contains(".tmp.")
            {
                if let Ok(meta) = entry.metadata() {
                    bytes = bytes.saturating_add(meta.len());
                    files += 1;
                }
            }
        }
    }
    (bytes, files)
}

#[derive(Deserialize)]
struct SidecarProbe {
    #[serde(default)]
    app: Option<String>,
    #[serde(default)]
    media_id: Option<String>,
}

/// 仅识别具备显式 `"app": "telepulse"` / `"telepulse-direct"` 归属标记且不在保护集内的废弃分片（彻底移除通用位图猜测分支，修复 P1-12）。
fn collect_abandoned_telepulse_parts(
    download_dir: &Path,
    protection: &CacheProtectionSet,
) -> Vec<(PathBuf, u64)> {
    if protection.protection_incomplete {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(download_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let now = SystemTime::now();

    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ft.is_dir() {
            out.extend(collect_abandoned_telepulse_parts(&p, protection));
            continue;
        }

        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        let (sidecar_path, part_path, target_video_name, expected_app) =
            if let Some(video_name) = fname.strip_suffix(".resume.json") {
                (
                    p.clone(),
                    p.with_file_name(format!("{video_name}.part")),
                    video_name.to_ascii_lowercase(),
                    "telepulse",
                )
            } else if let Some(part_name) = fname.strip_suffix(".tp-part.json") {
                let video_name = part_name.strip_suffix(".part").unwrap_or(part_name);
                (
                    p.clone(),
                    p.with_file_name(part_name),
                    video_name.to_ascii_lowercase(),
                    "telepulse-direct",
                )
            } else {
                continue;
            };

        let Ok(txt) = std::fs::read_to_string(&sidecar_path) else {
            continue;
        };
        let Ok(probe) = serde_json::from_str::<SidecarProbe>(&txt) else {
            continue;
        };

        // 严格核验显式 app 标识与非空 media_id，绝不按通用 chunk_size 猜测认领外部文件
        if probe.app.as_deref() != Some(expected_app)
            && probe.app.as_deref() != Some("telepulse")
        {
            continue;
        }
        let Some(mid) = probe.media_id.as_deref().filter(|s| !s.trim().is_empty()) else {
            continue;
        };

        if protection
            .active_or_paused_file_names
            .contains(&target_video_name)
            || protection.active_or_paused_media_ids.contains(mid)
        {
            continue;
        }

        let is_recent = [&sidecar_path, &part_path].into_iter().any(|cand| {
            std::fs::metadata(cand)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|m| now.duration_since(m).ok())
                .map(|age| age < Duration::from_secs(300))
                .unwrap_or(false)
        });
        if is_recent {
            continue;
        }

        if let Ok(sc_meta) = std::fs::metadata(&sidecar_path) {
            out.push((sidecar_path, sc_meta.len()));
        }
        if let Ok(part_meta) = std::fs::metadata(&part_path) {
            if part_meta.is_file() {
                out.push((part_path, part_meta.len()));
            }
        }
    }

    out
}

pub fn scan_cache_stats(
    thumb_root: &Path,
    data_dir: &Path,
    download_dir: &Path,
    protection: &CacheProtectionSet,
) -> CacheStatsPayload {
    let (thumb_bytes, thumb_files) = dir_size_and_count(thumb_root);
    let orphan_imports = collect_unreferenced_imports(data_dir, protection);
    let temp_import_bytes: u64 = orphan_imports.iter().map(|(_, len)| *len).sum();
    let temp_import_files = orphan_imports.len();

    let abandoned_parts = collect_abandoned_telepulse_parts(download_dir, protection);
    let incomplete_part_bytes: u64 = abandoned_parts.iter().map(|(_, len)| *len).sum();
    let incomplete_part_files = abandoned_parts.len();

    let (completed_video_bytes, completed_video_files) = count_completed_videos(download_dir);

    CacheStatsPayload {
        cache_dir: data_dir.to_string_lossy().to_string(),
        download_dir: download_dir.to_string_lossy().to_string(),
        thumb_bytes,
        thumb_files,
        temp_import_bytes,
        temp_import_files,
        incomplete_part_bytes,
        incomplete_part_files,
        completed_video_bytes,
        completed_video_files,
        reclaimable_bytes: thumb_bytes
            .saturating_add(temp_import_bytes)
            .saturating_add(incomplete_part_bytes),
    }
}

#[allow(dead_code)]
pub fn clear_app_cache(
    thumb_root: &Path,
    data_dir: &Path,
    download_dir: &Path,
    include_incomplete_parts: bool,
    protection: &CacheProtectionSet,
) -> Result<CacheClearResult, String> {
    clear_app_cache_with_live_check(
        thumb_root,
        data_dir,
        download_dir,
        include_incomplete_parts,
        protection,
        |_| false,
    )
}

/// 带“原子认领并删除”回调的缓存清理（修复 P1 #6 / P2-07）：
/// `try_remove_import` 须在与导入交接共享的同一互斥锁内完成“检查实时保护 + `remove_file`”，
/// 彻底封堵双表读取之间发生交接导致误删刚导入成品的竞态窗口。
pub fn clear_app_cache_with_live_check<F>(
    thumb_root: &Path,
    data_dir: &Path,
    download_dir: &Path,
    include_incomplete_parts: bool,
    protection: &CacheProtectionSet,
    live_is_protected: F,
) -> Result<CacheClearResult, String>
where
    F: Fn(&Path) -> bool,
{
    clear_app_cache_with_atomic_claim(
        thumb_root,
        data_dir,
        download_dir,
        include_incomplete_parts,
        protection,
        |p| !live_is_protected(p) && std::fs::remove_file(p).is_ok(),
    )
}

pub fn clear_app_cache_with_atomic_claim<F>(
    thumb_root: &Path,
    data_dir: &Path,
    download_dir: &Path,
    include_incomplete_parts: bool,
    protection: &CacheProtectionSet,
    try_claim_and_remove_import: F,
) -> Result<CacheClearResult, String>
where
    F: Fn(&Path) -> bool,
{
    if protection.protection_incomplete {
        return Err(
            "界面历史或文件归属记录当前不可读，已中止破坏性缓存清理以保护未完成分片与本地导入素材"
                .into(),
        );
    }

    let mut freed_bytes = 0u64;
    let mut removed_files = 0usize;

    if let Ok(rd) = std::fs::read_dir(thumb_root) {
        for entry in rd.flatten() {
            let p = entry.path();
            let (b, c) = dir_size_and_count(&p);
            if p.is_dir() && std::fs::remove_dir_all(&p).is_ok() {
                freed_bytes = freed_bytes.saturating_add(b);
                removed_files += c.max(1);
            } else if p.is_file() {
                let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if std::fs::remove_file(&p).is_ok() {
                    freed_bytes = freed_bytes.saturating_add(len);
                    removed_files += 1;
                }
            }
        }
    }

    let imports_dir = data_dir.join("imports");
    let imported_legacy = data_dir.join("imported");
    for (p, len) in collect_unreferenced_imports(data_dir, protection) {
        if (is_direct_file_in_dir(&p, &imports_dir) || is_direct_file_in_dir(&p, &imported_legacy))
            && try_claim_and_remove_import(&p)
        {
            freed_bytes = freed_bytes.saturating_add(len);
            removed_files += 1;
        }
    }

    if include_incomplete_parts {
        for (p, len) in collect_abandoned_telepulse_parts(download_dir, protection) {
            if std::fs::remove_file(&p).is_ok() {
                freed_bytes = freed_bytes.saturating_add(len);
                removed_files += 1;
            }
        }
    }

    let stats = scan_cache_stats(thumb_root, data_dir, download_dir, protection);
    Ok(CacheClearResult {
        freed_bytes,
        removed_files,
        stats,
    })
}

/// 移动端沙盒文件一键导出至系统公共相册/下载目录（使用原子不覆盖发布消歧，修复 P1-10）
pub fn export_file_to_public_media(src_path: &Path) -> Result<String, String> {
    if !src_path.is_file() {
        return Err(format!("源文件不存在: {}", src_path.display()));
    }
    let file_name = src_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("telepulse_video.mp4");

    #[cfg(target_os = "android")]
    let target_dir = {
        let movies = PathBuf::from("/storage/emulated/0/Movies/TelePulse");
        let downloads = PathBuf::from("/storage/emulated/0/Download/TelePulse");
        if std::fs::create_dir_all(&movies).is_ok() {
            movies
        } else {
            let _ = std::fs::create_dir_all(&downloads);
            downloads
        }
    };

    #[cfg(not(target_os = "android"))]
    let target_dir = {
        let base = ffi_bridge::SavedConnectionConfig::default_download_dir();
        let d = PathBuf::from(base);
        let _ = std::fs::create_dir_all(&d);
        d
    };

    let preferred = target_dir.join(file_name);
    if std::fs::canonicalize(&preferred).ok() == std::fs::canonicalize(src_path).ok() {
        return Ok(preferred.to_string_lossy().to_string());
    }

    static EXPORT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = EXPORT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_copy = target_dir.join(format!(
        ".tp_pub_export_{}_{seq}.tmp",
        std::process::id(),
    ));
    std::fs::copy(src_path, &tmp_copy).map_err(|e| format!("复制导出媒体失败: {e}"))?;
    let published = core_ports::fs_persist::atomic_publish_disambiguated(&tmp_copy, &preferred)
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp_copy);
            format!("发布到公共媒体目录失败: {e}")
        })?;
    Ok(published.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_cleaner_preserves_third_party_parts_sibling_dirs_and_aborts_on_incomplete_protection()
    {
        let dir = std::env::temp_dir().join(format!("tp_cache_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let thumb_root = dir.join("thumbs");
        let data_dir = dir.join("data");
        let imports_dir = data_dir.join("imports");
        let sibling_imports_dir = data_dir.join("imports_user_originals");
        let dl_dir = dir.join("downloads");
        std::fs::create_dir_all(&thumb_root).unwrap();
        std::fs::create_dir_all(&imports_dir).unwrap();
        std::fs::create_dir_all(&sibling_imports_dir).unwrap();
        std::fs::create_dir_all(&dl_dir).unwrap();

        // Sibling directory with same string prefix `imports` MUST NEVER match `is_direct_file_in_dir` (N01)!
        let sibling_original = sibling_imports_dir.join("family_home_video.mp4");
        std::fs::write(&sibling_original, b"USER_ORIGINAL_DO_NOT_DELETE").unwrap();
        assert!(!is_direct_file_in_dir(&sibling_original, &imports_dir));
        assert!(is_direct_file_in_dir(
            &{
                let p = imports_dir.join("real_copy.mp4");
                std::fs::write(&p, b"COPY").unwrap();
                p
            },
            &imports_dir
        ));
        let _ = std::fs::remove_file(imports_dir.join("real_copy.mp4"));

        // 1) Third-party .part AND fake legacy sidecar without `"app": "telepulse"` -> MUST BE PRESERVED (P1-12)!
        let firefox_part = dl_dir.join("ubuntu-24.04.iso.part");
        std::fs::write(&firefox_part, vec![1u8; 4096]).unwrap();
        let foreign_resume_part = dl_dir.join("other_tool.mp4.part");
        let foreign_resume_json = dl_dir.join("other_tool.mp4.resume.json");
        std::fs::write(&foreign_resume_part, vec![9u8; 1024]).unwrap();
        std::fs::write(&foreign_resume_json, r#"{"chunk_size":524288,"done":[true]}"#).unwrap();

        // 2) Paused TelePulse task -> MUST BE PRESERVED!
        let paused_part = dl_dir.join("paused_movie.mp4.part");
        let paused_resume = dl_dir.join("paused_movie.mp4.resume.json");
        std::fs::write(&paused_part, vec![2u8; 2048]).unwrap();
        std::fs::write(
            &paused_resume,
            r#"{"app":"telepulse","media_id":"tg:live_1_99","chunk_size":524288,"done":[true,false]}"#,
        )
        .unwrap();

        // 3) Referenced vs orphan import in `data_dir/imports`
        let active_import = imports_dir.join("referenced_clip.mp4");
        let orphan_import = imports_dir.join("orphan_clip.mp4");
        std::fs::write(&active_import, vec![3u8; 1024]).unwrap();
        std::fs::write(&orphan_import, vec![4u8; 3072]).unwrap();

        // 4) If protection_incomplete == true (e.g. corrupt ui_state.json), clear_app_cache MUST abort with Err!
        let incomplete_prot = CacheProtectionSet {
            protection_incomplete: true,
            ..Default::default()
        };
        assert!(clear_app_cache(&thumb_root, &data_dir, &dl_dir, true, &incomplete_prot).is_err());
        assert!(orphan_import.exists());

        // 5) With valid protection set, ONLY orphan_import is deleted; sibling_original, firefox_part, foreign_resume_part, paused_part & active_import all survive!
        let mut protection = CacheProtectionSet::default();
        protection
            .referenced_local_paths
            .insert(normalize_path_key(&active_import));
        protection
            .active_or_paused_media_ids
            .insert("tg:live_1_99".into());
        protection
            .active_or_paused_file_names
            .insert("paused_movie.mp4".into());

        let cleared = clear_app_cache(&thumb_root, &data_dir, &dl_dir, true, &protection).unwrap();
        assert_eq!(cleared.freed_bytes, 3072);
        assert!(sibling_original.exists());
        assert!(firefox_part.exists());
        assert!(foreign_resume_part.exists());
        assert!(paused_part.exists());
        assert!(active_import.exists());
        assert!(!orphan_import.exists());

        // 6) Live-check guard protects a file that transitions from staged to registered right before remove_file (P2-07)!
        let live_handoff = imports_dir.join("handoff_clip.mp4");
        std::fs::write(&live_handoff, vec![7u8; 2048]).unwrap();
        let handoff_key = normalize_path_key(&live_handoff);
        let res_live = clear_app_cache_with_live_check(
            &thumb_root,
            &data_dir,
            &dl_dir,
            false,
            &protection,
            |p| normalize_path_key(p) == handoff_key,
        )
        .unwrap();
        assert_eq!(res_live.removed_files, 0);
        assert!(live_handoff.exists());
        assert!(active_import.exists());

        // 7) OS file identity & staging orphan cleanup & cross-process file_lifecycle.lock (R6 #6 / R7 P1 #3/#4)
        let _lock = acquire_file_lifecycle_lock(&data_dir).unwrap();
        assert!(data_dir.join("file_lifecycle.lock").is_file());
        assert!(same_authorized_file(&active_import, &active_import));
        assert!(!same_authorized_file(&active_import, &sibling_original));

        let staging_dir = data_dir.join("imports_staging");
        std::fs::create_dir_all(&staging_dir).unwrap();
        let active_stage = staging_dir.join("active_upload.mp4");
        let orphan_stage = staging_dir.join("crashed_orphan.mp4");
        std::fs::write(&active_stage, b"ACTIVE_STAGE").unwrap();
        std::fs::write(&orphan_stage, b"ORPHAN_STAGE").unwrap();
        let mut active_keys = HashSet::new();
        active_keys.insert(normalize_path_key(&active_stage));

        // Non-zero age (600s) keeps fresh files; startup (0s) deletes unreferenced orphan but keeps active_stage
        assert_eq!(cleanup_orphaned_staging_files(&data_dir, 600, &active_keys), 0);
        assert!(orphan_stage.exists());
        assert_eq!(cleanup_orphaned_staging_files(&data_dir, 0, &active_keys), 1);
        assert!(!orphan_stage.exists());
        assert!(active_stage.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
