//! `multi_platform`: 开源精简版国内与海外主流视频平台解析（最高 1080P）、缩略图拉取及多任务断点续传下载器。
//!
//! 严格以独立外部 CLI 子进程方式调度 `yt-dlp`（Unlicense）与系统 `ffmpeg` / `curl`，与核心 Telegram MTProto 引擎解耦。

use crate::diag_log::{self, DiagLogEntry};
use crate::state::{clamp_oss_quality, AppSettings};
use core_bus::{DownloadPhase, DynamicPermitPool, TransferProgress};
use core_ports::proc_guard::{self, ChildTreeGuard};
use core_ports::{MediaDescriptor, MediaId, ProtectionPolicy, VideoStreamMeta};
use ffi_bridge::{
    format_title_stem_with_ellipsis, split_known_video_ext, MAX_DISPLAY_TITLE_CHARS,
    MAX_TITLE_STEM_CHARS,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

#[inline]
const fn is_mobile_os() -> bool {
    cfg!(any(target_os = "android", target_os = "ios"))
}

pub fn is_direct_http_media_url(raw: &str) -> bool {
    let trimmed = raw.trim().to_ascii_lowercase();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return false;
    }
    let path_only = trimmed.split(['?', '#']).next().unwrap_or(&trimmed);
    [".mp4", ".mov", ".webm", ".mkv", ".m4v", ".ts", ".m3u8"]
        .iter()
        .any(|ext| path_only.ends_with(ext))
}

/// 供调用方在 `tokio::spawn` 前同步预登记外部下载代次与取消令牌，消除“立即取消早于令牌登记”的窗口（修复 P1-09）。
pub struct PreRegisteredRun {
    pub run_id: u64,
    pub cancel: CancellationToken,
    pub delete_on_cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub is_domestic: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultiPlatformStatus {
    pub available: bool,
    pub yt_dlp_path: Option<String>,
    pub yt_dlp_version: Option<String>,
    pub ffmpeg_available: bool,
    pub node_available: bool,
    pub detected_browsers: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedExternalItem {
    pub descriptor: MediaDescriptor,
    pub thumbnail_url: Option<String>,
    pub referer: String,
    pub is_domestic: bool,
}

type CancelRegistry = HashMap<String, (u64, CancellationToken, Arc<AtomicBool>)>;
type ThumbMetaRegistry = HashMap<String, (String, String, bool)>;

fn is_direct_audio_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        ".m4a" | ".mp3" | ".aac" | ".flac" | ".wav" | ".ogg" | ".opus"
    )
}

#[derive(Clone)]
pub struct ExternalDownloadManager {
    permit_pool: Arc<DynamicPermitPool>,
    max_tasks: Arc<AtomicUsize>,
    workers_per_task: Arc<AtomicUsize>,
    next_run_id: Arc<std::sync::atomic::AtomicU64>,
    cancels: Arc<Mutex<CancelRegistry>>,
    thumb_meta: Arc<Mutex<ThumbMetaRegistry>>,
    audio_only_media: Arc<Mutex<HashMap<String, bool>>>,
    active_stems: Arc<Mutex<HashMap<PathBuf, (String, u64)>>>,
    media_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

impl Default for ExternalDownloadManager {
    fn default() -> Self {
        Self {
            permit_pool: Arc::new(DynamicPermitPool::new(2, 1, 5)),
            max_tasks: Arc::new(AtomicUsize::new(2)),
            workers_per_task: Arc::new(AtomicUsize::new(8)),
            next_run_id: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            thumb_meta: Arc::new(Mutex::new(HashMap::new())),
            audio_only_media: Arc::new(Mutex::new(HashMap::new())),
            active_stems: Arc::new(Mutex::new(HashMap::new())),
            media_locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl ExternalDownloadManager {
    pub fn set_concurrency(&self, max_tasks: usize, workers_per_task: usize) {
        let clamped_tasks = max_tasks.clamp(1, 5);
        let clamped_workers = workers_per_task.clamp(1, 16);
        self.workers_per_task.store(clamped_workers, Ordering::Relaxed);
        let prev = self.max_tasks.swap(clamped_tasks, Ordering::Relaxed);
        if prev != clamped_tasks {
            self.permit_pool.set_limit(clamped_tasks);
        }
    }

    /// 在派发异步任务之前同步预登记外部下载代次与取消令牌（修复 P1-09）。
    pub fn pre_register_run(&self, media_id: &str) -> PreRegisteredRun {
        let run_id = self.next_run_id.fetch_add(1, Ordering::Relaxed);
        let cancel = CancellationToken::new();
        let delete_on_cancel = Arc::new(AtomicBool::new(false));
        let mut g = self.cancels.lock().expect("cancels lock");
        if let Some((_, prev_tok, prev_del)) = g.insert(
            media_id.to_string(),
            (run_id, cancel.clone(), delete_on_cancel.clone()),
        ) {
            prev_del.store(false, Ordering::Relaxed);
            prev_tok.cancel();
        }
        PreRegisteredRun {
            run_id,
            cancel,
            delete_on_cancel,
        }
    }

    pub fn cache_resolved_thumbs(&self, items: &[ResolvedExternalItem]) {
        if let Ok(mut g) = self.thumb_meta.lock() {
            for it in items {
                if let Some(ref url) = it.thumbnail_url {
                    g.insert(
                        it.descriptor.media_id.0.clone(),
                        (url.clone(), it.referer.clone(), it.is_domestic),
                    );
                }
            }
        }
        if let Ok(mut a) = self.audio_only_media.lock() {
            for it in items {
                let is_audio = it.descriptor.video.mime_type.starts_with("audio/")
                    || it.descriptor.video.video_codec.eq_ignore_ascii_case("none");
                if is_audio {
                    a.insert(it.descriptor.media_id.0.clone(), true);
                }
            }
        }
    }

    pub fn warm_descriptor_hints(&self, items: &[MediaDescriptor]) {
        if let Ok(mut a) = self.audio_only_media.lock() {
            for desc in items {
                if desc.video.mime_type.starts_with("audio/")
                    || desc.video.video_codec.eq_ignore_ascii_case("none")
                {
                    a.insert(desc.media_id.0.clone(), true);
                }
            }
        }
    }

    pub fn get_thumb_meta(&self, media_id: &str) -> Option<(String, String, bool)> {
        self.thumb_meta
            .lock()
            .ok()
            .and_then(|g| g.get(media_id).cloned())
    }

    pub fn pause(&self, media_id: &str) {
        if let Ok(g) = self.cancels.lock() {
            if let Some((_, tok, del)) = g.get(media_id) {
                del.store(false, Ordering::Relaxed);
                tok.cancel();
            }
        }
    }

    pub fn cancel(&self, media_id: &str) {
        if let Ok(g) = self.cancels.lock() {
            if let Some((_, tok, del)) = g.get(media_id) {
                del.store(true, Ordering::Relaxed);
                tok.cancel();
            }
        }
    }

    fn clear_run_cancel(&self, media_id: &str, run_id: u64) {
        if let Ok(mut g) = self.cancels.lock() {
            if matches!(g.get(media_id), Some((rid, _, _)) if *rid == run_id) {
                g.remove(media_id);
            }
        }
    }

    pub async fn download_cached_thumbnail(
        &self,
        media_id: &str,
        proxy_policy: &str,
        saved_proxy: Option<&str>,
    ) -> Option<Vec<u8>> {
        let (thumb_url, referer, is_domestic) = self.get_thumb_meta(media_id)?;
        download_remote_thumbnail(&thumb_url, &referer, is_domestic, proxy_policy, saved_proxy).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn download_external_video<F>(
        &self,
        media_id: &str,
        url: &str,
        download_dir: &str,
        file_name: &str,
        data_dir: &Path,
        settings: &AppSettings,
        quality_override: Option<&str>,
        saved_proxy: Option<&str>,
        pre_registered: Option<PreRegisteredRun>,
        on_progress: F,
    ) -> Result<PathBuf, String>
    where
        F: Fn(TransferProgress) + Send + Sync + 'static,
    {
        let PreRegisteredRun {
            run_id,
            cancel,
            delete_on_cancel,
        } = pre_registered.unwrap_or_else(|| self.pre_register_run(media_id));

        if cancel.is_cancelled() {
            let del = delete_on_cancel.load(Ordering::Relaxed);
            self.clear_run_cancel(media_id, run_id);
            if del {
                purge_owned_partials(download_dir, media_id).await;
                return Err("已取消排队".into());
            }
            return Err("任务已暂停".into());
        }

        let clean_url = match extract_primary_url(url) {
            Some(u) => u,
            None => {
                self.clear_run_cancel(media_id, run_id);
                return Err("无效的视频链接，无法启动下载".to_string());
            }
        };
        let dl_started = Instant::now();
        let is_hls = media_id.starts_with("hls:") || is_hls_playlist_url(&clean_url);
        let yt_dlp_candidate = find_yt_dlp(data_dir, &settings.custom_yt_dlp_path);
        // 若检测到本地 yt-dlp，即便是 fxtwitter 等外站解析出的 `.mp4` 直链（如 `video.twimg.com`），
        // 也交由 yt-dlp 执行下载，以便自动带上 `--proxy` 与 `--referer`（reqwest 未启用 socks 特性）
        let is_single_direct = !is_hls
            && (media_id.starts_with("direct:")
                || (is_direct_http_media_url(&clean_url)
                    && !(media_id.starts_with("ext:") && yt_dlp_candidate.is_some())));

        let platform = classify_platform(&clean_url);
        let (target_url, target_referer) = normalize_platform_target(&clean_url, platform.id);
        let proxy_opt = effective_proxy_arg(&platform, &settings.web_proxy_policy, saved_proxy);
        let proxy_desc = proxy_label(proxy_opt.as_deref());

        if is_direct_image_media_id(media_id)
            || detect_direct_image_ext(&clean_url).is_some()
            || detect_direct_image_ext(file_name).is_some()
        {
            if let Err(e) = tokio::fs::create_dir_all(download_dir).await {
                self.clear_run_cancel(media_id, run_id);
                return Err(format!("无法创建下载目录: {e}"));
            }
            let _permit = tokio::select! {
                _ = cancel.cancelled() => {
                    let del = delete_on_cancel.load(Ordering::Relaxed);
                    self.clear_run_cancel(media_id, run_id);
                    return Err(if del { "已取消排队".into() } else { "任务已暂停".into() });
                }
                res = self.permit_pool.acquire() => res,
            };
            let ref_hint = self
                .thumb_meta
                .lock()
                .ok()
                .and_then(|m| m.get(media_id).map(|v| v.1.clone()))
                .filter(|s| !s.is_empty())
                .or_else(|| target_referer.map(|s| s.to_string()));
            let res = download_direct_image_to_disk(
                &clean_url,
                download_dir,
                file_name,
                media_id,
                ref_hint.as_deref(),
                proxy_opt.as_deref(),
                cancel.clone(),
                on_progress,
            )
            .await;
            self.clear_run_cancel(media_id, run_id);
            match res {
                Ok(resolved_path) => {
                    let size_bytes = tokio::fs::metadata(&resolved_path)
                        .await
                        .map(|m| m.len())
                        .unwrap_or(0);
                    diag_log::append_diag_log(
                        data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "download".into(),
                            engine: "direct-img".into(),
                            platform: platform.name.into(),
                            url: clean_url,
                            ok: true,
                            elapsed_ms: dl_started.elapsed().as_millis() as u64,
                            proxy_used: proxy_desc,
                            summary: format!("图片下载完成 ({size_bytes} bytes)"),
                            detail: format!("path={}", resolved_path.display()),
                        },
                    );
                    return Ok(resolved_path);
                }
                Err(err) => {
                    diag_log::append_diag_log(
                        data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "download".into(),
                            engine: "direct-img".into(),
                            platform: platform.name.into(),
                            url: clean_url,
                            ok: false,
                            elapsed_ms: dl_started.elapsed().as_millis() as u64,
                            proxy_used: proxy_desc,
                            summary: redact_ytdlp_diag(&err, settings),
                            detail: String::new(),
                        },
                    );
                    return Err(err);
                }
            }
        }

        let yt_dlp_opt = if is_single_direct {
            None
        } else {
            yt_dlp_candidate
        };
        if !is_single_direct && !is_hls && yt_dlp_opt.is_none() {
            self.clear_run_cancel(media_id, run_id);
            let err = if is_mobile_os() {
                "移动端暂不支持本地运行 yt-dlp 下载外站链接；请直连标准 .mp4/.mov 直链或先用电脑端下载".to_string()
            } else {
                "未检测到 yt-dlp 解析核心，请在「设置 → 账号与多平台」指定 yt-dlp.exe 路径或安装 yt-dlp".to_string()
            };
            diag_log::append_diag_log(
                data_dir,
                DiagLogEntry {
                    id: 0,
                    timestamp_ms: 0,
                    action: "download".into(),
                    engine: "yt-dlp".into(),
                    platform: platform.name.into(),
                    url: clean_url,
                    ok: false,
                    elapsed_ms: dl_started.elapsed().as_millis() as u64,
                    proxy_used: proxy_desc,
                    summary: redact_ytdlp_diag(&err, settings),
                    detail: "yt-dlp binary not found".into(),
                },
            );
            return Err(err);
        }

        if let Err(e) = tokio::fs::create_dir_all(download_dir).await {
            self.clear_run_cancel(media_id, run_id);
            return Err(format!("无法创建下载目录: {e}"));
        }

        let mid = MediaId(media_id.to_string());
        on_progress(TransferProgress {
            media_id: mid.clone(),
            downloaded_bytes: 0,
            total_bytes: 0,
            speed_bps: 0,
            phase: DownloadPhase::Queued,
            active_workers: 0,
        });

        let (base_stem_raw, raw_ext) = split_known_video_ext(file_name.trim(), ".mp4");
        let orig_ext = if is_hls || raw_ext.eq_ignore_ascii_case(".m3u8") {
            ".mp4".to_string()
        } else {
            raw_ext
        };
        let base_stem = if base_stem_raw.trim().is_empty() {
            "video"
        } else {
            base_stem_raw.trim()
        };
        let short_tag = &stable_hash_hex(media_id)[..6];

        let _permit = tokio::select! {
            _ = cancel.cancelled() => {
                let del = delete_on_cancel.load(Ordering::Relaxed);
                self.clear_run_cancel(media_id, run_id);
                if del {
                    purge_owned_partials(download_dir, media_id).await;
                    return Err("已取消排队".into());
                }
                return Err("任务已暂停".into());
            }
            res = self.permit_pool.acquire() => res,
        };

        // 同一 media_id 串行化交接：直接把 `Arc` 移入 `MediaLockPruneGuard`（消除多余局部变量强引用，确保析构时 strong_count == 2 可可靠回收，修复新 P2）
        struct MediaLockPruneGuard {
            map: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
            media_id: String,
            arc: Arc<tokio::sync::Mutex<()>>,
        }
        impl Drop for MediaLockPruneGuard {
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
            map: Arc::clone(&self.media_locks),
            media_id: media_id.to_string(),
            arc: {
                let mut locks = self.media_locks.lock().expect("media_locks lock");
                locks
                    .entry(media_id.to_string())
                    .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                    .clone()
            },
        };
        let _per_media_guard = tokio::select! {
            _ = cancel.cancelled() => {
                let del = delete_on_cancel.load(Ordering::Relaxed);
                self.clear_run_cancel(media_id, run_id);
                if del {
                    purge_owned_partials(download_dir, media_id).await;
                    return Err("已取消排队".into());
                }
                return Err("任务已暂停".into());
            }
            g = media_lock_prune.arc.lock() => g,
        };

        let stem = {
            let mut active = self.active_stems.lock().expect("active_stems lock");
            let primary_key = Path::new(download_dir).join(format!("{base_stem}{orig_ext}"));
            let held_by_other =
                matches!(active.get(&primary_key), Some((owner, _)) if owner != media_id);
            let completed_on_disk = ["mp4", "mkv", "webm", "mov", "m4a", "mp3"]
                .iter()
                .any(|ext| Path::new(download_dir).join(format!("{base_stem}.{ext}")).is_file());
            let foreign_part_on_disk = {
                let p_part = Path::new(download_dir).join(format!("{base_stem}{orig_ext}.part"));
                let sc_path =
                    PathBuf::from(format!("{}.tp-part.json", p_part.display()));
                if sc_path.is_file() {
                    std::fs::read_to_string(&sc_path)
                        .ok()
                        .and_then(|s| serde_json::from_str::<DirectPartSidecar>(&s).ok())
                        .map(|sc| sc.media_id != media_id || sc.url != clean_url)
                        .unwrap_or(true)
                } else {
                    p_part.is_file() && is_single_direct
                }
            };
            let has_own_part_on_disk = has_owned_ytdlp_stage_dir(Path::new(download_dir), media_id, short_tag)
                || ["mp4", "mkv", "webm", "mov", "m4a", "mp3"].iter().any(|ext| {
                    let p1 = Path::new(download_dir).join(format!("{base_stem}.{ext}.part"));
                    let p2 = Path::new(download_dir).join(format!("{base_stem}.{ext}.ytdl"));
                    (p1.exists() || p2.exists()) && !foreign_part_on_disk
                });
            let chosen_stem =
                if held_by_other || foreign_part_on_disk || (completed_on_disk && !has_own_part_on_disk) {
                    format!("{base_stem}_{short_tag}")
                } else {
                    base_stem.to_string()
                };
            active.insert(
                Path::new(download_dir).join(format!("{chosen_stem}{orig_ext}")),
                (media_id.to_string(), run_id),
            );
            chosen_stem
        };
        struct ActiveStemGuard {
            map: Arc<Mutex<HashMap<PathBuf, (String, u64)>>>,
            key: PathBuf,
            run_id: u64,
        }
        impl Drop for ActiveStemGuard {
            fn drop(&mut self) {
                if let Ok(mut g) = self.map.lock() {
                    if matches!(g.get(&self.key), Some((_, rid)) if *rid == self.run_id) {
                        g.remove(&self.key);
                    }
                }
            }
        }
        let _stem_guard = ActiveStemGuard {
            map: Arc::clone(&self.active_stems),
            key: Path::new(download_dir).join(format!("{stem}{orig_ext}")),
            run_id,
        };

        let effective_quality = clamp_oss_quality(
            quality_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&settings.web_video_quality),
        );

        if is_single_direct {
            let out_path = Path::new(download_dir).join(format!("{stem}{orig_ext}"));
            let res = download_direct_http_video(
                &mid,
                run_id,
                &clean_url,
                &out_path,
                &cancel,
                &delete_on_cancel,
                on_progress,
            )
            .await;
            self.clear_run_cancel(media_id, run_id);
            match &res {
                Ok(p) => {
                    let bytes = tokio::fs::metadata(p).await.map(|m| m.len()).unwrap_or(0);
                    diag_log::append_diag_log(
                        data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "download".into(),
                            engine: "direct".into(),
                            platform: platform.name.into(),
                            url: clean_url,
                            ok: true,
                            elapsed_ms: dl_started.elapsed().as_millis() as u64,
                            proxy_used: "direct".into(),
                            summary: format!("直链下载完成 ({bytes} bytes)"),
                            detail: format!("path={}", p.display()),
                        },
                    );
                }
                Err(e) if !e.contains("已暂停") && !e.contains("已取消") => {
                    diag_log::append_diag_log(
                        data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "download".into(),
                            engine: "direct".into(),
                            platform: platform.name.into(),
                            url: clean_url,
                            ok: false,
                            elapsed_ms: dl_started.elapsed().as_millis() as u64,
                            proxy_used: "direct".into(),
                            summary: e.clone(),
                            detail: format!("out={}", out_path.display()),
                        },
                    );
                }
                Err(_) => {}
            }
            return res;
        }

        if is_hls && yt_dlp_opt.is_none() {
            let out_path = Path::new(download_dir).join(format!("{stem}.mp4"));
            let res = download_hls_via_ffmpeg(
                &mid,
                run_id,
                &clean_url,
                &out_path,
                &cancel,
                &delete_on_cancel,
                on_progress,
            )
            .await;
            self.clear_run_cancel(media_id, run_id);
            match &res {
                Ok(p) => {
                    let bytes = tokio::fs::metadata(p).await.map(|m| m.len()).unwrap_or(0);
                    diag_log::append_diag_log(
                        data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "download".into(),
                            engine: "ffmpeg-hls".into(),
                            platform: platform.name.into(),
                            url: clean_url,
                            ok: true,
                            elapsed_ms: dl_started.elapsed().as_millis() as u64,
                            proxy_used: "direct".into(),
                            summary: format!("HLS 混流下载完成 ({bytes} bytes)"),
                            detail: format!("path={}", p.display()),
                        },
                    );
                }
                Err(e) if !e.contains("已暂停") && !e.contains("已取消") => {
                    diag_log::append_diag_log(
                        data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "download".into(),
                            engine: "ffmpeg-hls".into(),
                            platform: platform.name.into(),
                            url: clean_url,
                            ok: false,
                            elapsed_ms: dl_started.elapsed().as_millis() as u64,
                            proxy_used: "direct".into(),
                            summary: e.clone(),
                            detail: format!("out={}", out_path.display()),
                        },
                    );
                }
                Err(_) => {}
            }
            return res;
        }

        let yt_dlp = yt_dlp_opt.ok_or_else(|| "缺少 yt-dlp 核心".to_string())?;
        // 排他创建（或接管已验证归属令牌的暂停目录）专属 yt-dlp 隔离工作目录（修复 P1 #4 / P1-12）：
        // 1. 通过 `-P home:<stage> -P temp:<stage>` 配合相对 `-o <stem>.%(ext)s`，确保全部 `.part`/`.ytdl`/混流中间文件严格留在己方隔离目录内，绝不散落到下载目录；
        // 2. 创建使用排他 `create_dir` + 强制校验写盘 `.tp-stage-owner.json`（含唯一 `owner_token`），既有同名目录绝不复用也不删除；
        // 3. 完成后再从隔离目录经 `atomic_publish_disambiguated` 不覆盖原子发布至 `download_dir`。
        let owned_stage = acquire_owned_ytdlp_stage_dir(
            Path::new(download_dir),
            media_id,
            short_tag,
            run_id,
        )
        .inspect_err(|_| {
            self.clear_run_cancel(media_id, run_id);
        })?;
        let rel_out_template = format!("{stem}.%(ext)s");

        let workers = if platform.id == "youtube" {
            self.workers_per_task.load(Ordering::Relaxed).clamp(1, 16).max(12)
        } else {
            self.workers_per_task.load(Ordering::Relaxed).clamp(1, 8)
        };
        let mut final_path: Option<PathBuf> = None;
        let mut high_water_dl: u64 = 0;
        let had_existing_part = stage_dir_has_partials(&owned_stage.dir);
        let mut attempt_err: Option<String> = None;
        let mut attempts_used: usize = 0;
        let mut last_stderr = String::new();
        let mut last_cookies_tag: &'static str = "none";

        for attempt in 0..2 {
            attempts_used = attempt + 1;
            let mut cmd = new_hidden_cmd(&yt_dlp);
            cmd.env("PYTHONUTF8", "1")
                .env("PYTHONIOENCODING", "utf-8")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .args([
                    "--newline",
                    "--progress",
                    "--continue",
                    "--no-warnings",
                    "--no-playlist",
                    "--socket-timeout",
                    "20",
                    "--retries",
                    "5",
                    "--fragment-retries",
                    "8",
                    "-P",
                    &format!("home:{}", owned_stage.dir.display()),
                    "-P",
                    &format!("temp:{}", owned_stage.dir.display()),
                    "--progress-template",
                    "download:TELEPULSE|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.status)s",
                    "--print",
                    "after_move:TELEPULSE_DONE|%(filepath)s",
                    "-f",
                    build_platform_format_selector(platform.id, effective_quality),
                    "-N",
                    &workers.to_string(),
                    "--merge-output-format",
                    "mp4",
                ]);
            if platform.id == "youtube" {
                cmd.args(["-S", "proto:m3u8,ext:mp4:m4a"]);
            }

            if let Some(ffmpeg_dir) = find_ffmpeg_dir() {
                cmd.arg("--ffmpeg-location").arg(ffmpeg_dir);
            }
            apply_ytdlp_node_runtime_args(&mut cmd, settings);
            if let Some(ref proxy_val) = proxy_opt {
                cmd.arg("--proxy").arg(proxy_val);
            }
            if let Some(referer) = target_referer {
                cmd.args(["--referer", referer]);
            }
            match apply_cookies_args(&mut cmd, settings, Some(platform.id), &target_url) {
                Ok(tag) => last_cookies_tag = tag,
                Err(e) => {
                    self.clear_run_cancel(media_id, run_id);
                    return Err(e);
                }
            }

            cmd.arg("-o").arg(&rel_out_template).arg("--").arg(&target_url);

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    self.clear_run_cancel(media_id, run_id);
                    return Err(format!("无法启动 yt-dlp 下载进程: {e}"));
                }
            };
            let child_pid = child.id();
            let mut tree_guard = ChildTreeGuard::from_suspended_pid(child_pid);

            let stdout = child.stdout.take().ok_or_else(|| "无法读取 yt-dlp 输出流".to_string())?;
            let stderr = child.stderr.take().ok_or_else(|| "无法读取 yt-dlp 错误流".to_string())?;

            let stderr_task = tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut limited = stderr.take(256 * 1024);
                let mut buf = Vec::new();
                let _ = limited.read_to_end(&mut buf).await;
                String::from_utf8_lossy(&buf)
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            });

            let mut out_reader = BufReader::new(stdout).lines();
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let mut prev_stream_total: u64 = 0;
            let mut acc_offset: u64 = 0;
            final_path = None;
            high_water_dl = 0;

            let loop_res: Result<(), String> = loop {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        if let Some(pid) = child_pid {
                            proc_guard::kill_process_tree(pid);
                        }
                        tree_guard.disarm();
                        let _ = child.start_kill();
                        let _ = child.wait().await;
                        let del = delete_on_cancel.load(Ordering::Relaxed);
                        if del {
                            purge_owned_partials(download_dir, media_id).await;
                            break Err("已取消排队".into());
                        }
                        break Err("任务已暂停（.part 断点进度已保留）".into());
                    }
                    line_res = out_reader.next_line() => {
                        match line_res {
                            Ok(Some(line)) => {
                                if let Some(done_path) = line.strip_prefix("TELEPULSE_DONE|") {
                                    let trimmed = done_path.trim();
                                    if !trimmed.is_empty() {
                                        final_path = Some(PathBuf::from(trimmed));
                                    }
                                    continue;
                                }
                                if let Some((dl, tot, spd)) = parse_ytdlp_progress_line(&line) {
                                    if prev_stream_total > 0 && dl + 256 * 1024 < high_water_dl.saturating_sub(acc_offset) {
                                        acc_offset += prev_stream_total;
                                    }
                                    if tot > 0 {
                                        prev_stream_total = tot;
                                    }
                                    let reported_dl = acc_offset + dl;
                                    if reported_dl > high_water_dl {
                                        high_water_dl = reported_dl;
                                    }
                                    let reported_tot = if acc_offset > 0 && tot > 0 {
                                        acc_offset + tot
                                    } else {
                                        tot
                                    };
                                    if last_emit.elapsed() >= Duration::from_millis(250) {
                                        last_emit = Instant::now();
                                        on_progress(TransferProgress {
                                            media_id: mid.clone(),
                                            downloaded_bytes: reported_dl,
                                            total_bytes: reported_tot,
                                            speed_bps: spd,
                                            phase: DownloadPhase::Downloading,
                                            active_workers: workers as u8,
                                        });
                                    }
                                }
                            }
                            Ok(None) => break Ok(()),
                            Err(e) => break Err(format!("读取下载进度失败: {e}")),
                        }
                    }
                }
            };

            if let Err(err_msg) = loop_res {
                self.clear_run_cancel(media_id, run_id);
                return Err(err_msg);
            }

            let (status, stderr_txt) = {
                enum PostLoopWait {
                    Exited(Result<std::process::ExitStatus, std::io::Error>),
                    Cancelled,
                }
                let exit_res = tokio::select! {
                    _ = cancel.cancelled() => PostLoopWait::Cancelled,
                    res = child.wait() => PostLoopWait::Exited(res),
                };
                match exit_res {
                    PostLoopWait::Cancelled => {
                        if let Some(pid) = child_pid {
                            proc_guard::kill_process_tree(pid);
                        }
                        tree_guard.disarm();
                        stderr_task.abort();
                        let _ = child.start_kill();
                        let _ = child.wait().await;
                        self.clear_run_cancel(media_id, run_id);
                        if delete_on_cancel.load(Ordering::Relaxed) {
                            purge_owned_partials(download_dir, media_id).await;
                            return Err("已取消排队".into());
                        }
                        return Err("任务已暂停（.part 断点进度已保留）".into());
                    }
                    PostLoopWait::Exited(res) => {
                        let status = res.map_err(|e| format!("等待 yt-dlp 进程结束失败: {e}"))?;
                        tree_guard.disarm();
                        let mut stderr_handle = stderr_task;
                        let stderr_txt = tokio::select! {
                            _ = cancel.cancelled() => {
                                stderr_handle.abort();
                                self.clear_run_cancel(media_id, run_id);
                                if delete_on_cancel.load(Ordering::Relaxed) {
                                    purge_owned_partials(download_dir, media_id).await;
                                    return Err("已取消排队".into());
                                }
                                return Err("任务已暂停（.part 断点进度已保留）".into());
                            }
                            r = &mut stderr_handle => r.unwrap_or_default(),
                        };
                        (status, stderr_txt)
                    }
                }
            };
            last_stderr = stderr_txt.clone();

            if status.success() {
                attempt_err = None;
                break;
            }

            if attempt == 0 && had_existing_part && is_stale_partial_http_error(&stderr_txt) {
                purge_stage_partials_only(&owned_stage.dir).await;
                continue;
            }
            attempt_err = Some(format_ytdlp_error(platform.name, &stderr_txt));
            break;
        }

        self.clear_run_cancel(media_id, run_id);
        if let Some(err) = attempt_err {
            diag_log::append_diag_log(
                data_dir,
                DiagLogEntry {
                    id: 0,
                    timestamp_ms: 0,
                    action: "download".into(),
                    engine: "yt-dlp".into(),
                    platform: platform.name.into(),
                    url: clean_url,
                    ok: false,
                    elapsed_ms: dl_started.elapsed().as_millis() as u64,
                    proxy_used: proxy_desc,
                    summary: redact_ytdlp_diag(&err, settings),
                    detail: format!(
                        "attempts={attempts_used} platform={} cookies={last_cookies_tag}\n{}",
                        platform.id,
                        redact_ytdlp_diag(&last_stderr, settings)
                    ),
                },
            );
            return Err(err);
        }

        // 从己方专属隔离目录定位成品并原子不覆盖发布到 `download_dir`，发布成功后再核验归属令牌清理隔离目录（修复 P1 #4 / P1-12）
        let staged_file = resolve_staged_ytdlp_output(&owned_stage.dir, final_path, &stem)?;
        let out_name = staged_file
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_else(|| std::ffi::OsString::from(file_name));
        let preferred_dst = Path::new(download_dir).join(&out_name);
        let resolved_path =
            core_ports::fs_persist::atomic_publish_disambiguated(&staged_file, &preferred_dst)
                .map_err(|e| format!("原子发布下载成品失败: {e}"))?;
        owned_stage.remove_if_owned().await;

        let size_bytes = tokio::fs::metadata(&resolved_path)
            .await
            .map(|m| m.len())
            .unwrap_or(high_water_dl);
        diag_log::append_diag_log(
            data_dir,
            DiagLogEntry {
                id: 0,
                timestamp_ms: 0,
                action: "download".into(),
                engine: "yt-dlp".into(),
                platform: platform.name.into(),
                url: clean_url,
                ok: true,
                elapsed_ms: dl_started.elapsed().as_millis() as u64,
                proxy_used: proxy_desc,
                summary: format!("下载完成 ({size_bytes} bytes)"),
                detail: format!(
                    "path={} attempts={attempts_used} workers={workers}",
                    resolved_path.display()
                ),
            },
        );
        on_progress(TransferProgress {
            media_id: mid,
            downloaded_bytes: size_bytes,
            total_bytes: size_bytes,
            speed_bps: 0,
            phase: DownloadPhase::Completed,
            active_workers: 0,
        });

        Ok(resolved_path)
    }
}

fn apply_ytdlp_node_runtime_args(cmd: &mut Command, settings: &AppSettings) {
    if let Some(node_exe) = find_node_exe() {
        cmd.arg("--js-runtimes")
            .arg(format!("node:{}", node_exe.display()));
        if settings.allow_ytdlp_remote_ejs {
            cmd.args(["--remote-components", "ejs:github"]);
        }
    }
}

fn new_hidden_cmd(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(proc_guard::CREATE_NO_WINDOW | proc_guard::CREATE_SUSPENDED);
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(proc_guard::pre_exec_setpgid);
    }
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    cmd
}

fn probe_std_cmd_bounded(
    program: &Path,
    args: &[&str],
    timeout_dur: Duration,
    max_stdout: usize,
) -> Option<String> {
    proc_guard::probe_cmd_stdout_bounded(program, args, timeout_dur, max_stdout)
}

async fn run_hidden_cmd_bounded(
    mut cmd: Command,
    timeout_dur: Duration,
    max_stdout: u64,
    max_stderr: u64,
    timeout_err_msg: String,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    use tokio::io::AsyncReadExt;

    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动外部解析子进程失败: {e}"))?;
    let child_pid = child.id();
    let mut tree_guard = ChildTreeGuard::from_suspended_pid(child_pid);
    let mut stdout_pipe = child.stdout.take().expect("stdout piped");
    let mut stderr_pipe = child.stderr.take().expect("stderr piped");

    let read_out = async move {
        let mut buf = Vec::new();
        let mut limited = (&mut stdout_pipe).take(max_stdout);
        limited.read_to_end(&mut buf).await?;
        Ok::<Vec<u8>, std::io::Error>(buf)
    };
    let read_err = async move {
        let mut buf = Vec::new();
        let mut limited = (&mut stderr_pipe).take(max_stderr);
        limited.read_to_end(&mut buf).await?;
        Ok::<Vec<u8>, std::io::Error>(buf)
    };

    match tokio::time::timeout(timeout_dur, async {
        tokio::join!(child.wait(), read_out, read_err)
    })
    .await
    {
        Ok((status_res, out_res, err_res)) => {
            tree_guard.disarm();
            let status = status_res.map_err(|e| format!("等待解析进程退出异常: {e}"))?;
            Ok((
                status,
                out_res.unwrap_or_default(),
                err_res.unwrap_or_default(),
            ))
        }
        Err(_) => {
            if let Some(pid) = child_pid {
                proc_guard::kill_process_tree(pid);
            }
            tree_guard.disarm();
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(timeout_err_msg)
        }
    }
}

fn is_safe_http_url(raw: &str) -> bool {
    let t = raw.trim();
    (t.starts_with("http://") || t.starts_with("https://"))
        && !t.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn is_hls_playlist_url(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase()
        .ends_with(".m3u8")
}

#[allow(dead_code)]
fn new_hidden_std_cmd(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    proc_guard::configure_std_cmd_isolated(&mut cmd);
    cmd
}

pub fn is_telegram_input(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("saved") || trimmed.to_ascii_lowercase().starts_with("tg://") {
        return true;
    }
    if let Some(url) = extract_primary_url(trimmed) {
        let lower = url.to_ascii_lowercase();
        let host = extract_host(&lower);
        return matches!(host, "t.me" | "telegram.me" | "telegram.dog");
    }
    false
}

/// 从粘贴的分享口令/文本中提取首条有效视频链接，自动剥离末尾中文或标点
pub fn extract_primary_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(start) = trimmed
        .find("https://")
        .or_else(|| trimmed.find("http://"))
    {
        let slice = &trimmed[start..];
        let mut end = 0usize;
        for (idx, ch) in slice.char_indices() {
            if ch.is_whitespace() || !ch.is_ascii() {
                break;
            }
            if matches!(ch, '"' | '\'' | '<' | '>' | '[' | ']' | '`' | '^') {
                break;
            }
            end = idx + ch.len_utf8();
        }
        let cleaned = slice[..end].trim_end_matches(|c: char| {
            matches!(c, ',' | '.' | ';' | '!' | '?' | ')' | '}')
        });
        if cleaned.len() > "http://a.b".len() {
            return Some(cleaned.to_string());
        }
    }

    // 兼容无协议头的常见域名写法（如 bilibili.com/video/BV... 或 youtu.be/xxx）
    let first_tok = trimmed.split_whitespace().next()?;
    let lower = first_tok.to_ascii_lowercase();
    let known_prefix = [
        "t.me/",
        "telegram.me/",
        "youtube.com/",
        "www.youtube.com/",
        "youtu.be/",
        "bilibili.com/",
        "www.bilibili.com/",
        "live.bilibili.com/",
        "b23.tv/",
        "bili2233.cn/",
        "douyin.com/",
        "www.douyin.com/",
        "v.douyin.com/",
        "iesdouyin.com/",
        "xiaohongshu.com/",
        "www.xiaohongshu.com/",
        "xhslink.com/",
        "kuaishou.com/",
        "v.kuaishou.com/",
        "weibo.com/",
        "weibo.cn/",
        "video.weibo.com/",
        "m.weibo.cn/",
        "ixigua.com/",
        "www.ixigua.com/",
        "toutiao.com/",
        "www.toutiao.com/",
        "acfun.cn/",
        "www.acfun.cn/",
        "x.com/",
        "twitter.com/",
        "fxtwitter.com/",
        "vxtwitter.com/",
        "video.twimg.com/",
        "tiktok.com/",
        "www.tiktok.com/",
        "vt.tiktok.com/",
        "vm.tiktok.com/",
        "instagram.com/",
        "www.instagram.com/",
        "instagr.am/",
        "reddit.com/",
        "www.reddit.com/",
        "old.reddit.com/",
        "redd.it/",
        "v.redd.it/",
        "twitch.tv/",
        "www.twitch.tv/",
        "clips.twitch.tv/",
        "kick.com/",
        "www.kick.com/",
        "tumblr.com/",
        "www.tumblr.com/",
        "vimeo.com/",
        "player.vimeo.com/",
        "facebook.com/",
        "www.facebook.com/",
        "m.facebook.com/",
        "fb.watch/",
        "zhihu.com/",
        "www.zhihu.com/",
        "douyu.com/",
        "www.douyu.com/",
        "v.douyu.com/",
        "huya.com/",
        "www.huya.com/",
        "v.huya.com/",
        "xiaoyuzhoufm.com/",
        "www.xiaoyuzhoufm.com/",
        "music.163.com/",
        "163cn.tv/",
        "pinterest.com/",
        "pin.it/",
        "threads.net/",
        "threads.com/",
        "bsky.app/",
        "soundcloud.com/",
        "dailymotion.com/",
        "dai.ly/",
        "nicovideo.jp/",
        "nico.ms/",
    ];
    if known_prefix.iter().any(|p| lower.starts_with(p)) {
        return Some(format!("https://{first_tok}"));
    }

    None
}

fn extract_host(url_lower: &str) -> &str {
    let no_scheme = url_lower
        .strip_prefix("https://")
        .or_else(|| url_lower.strip_prefix("http://"))
        .unwrap_or(url_lower);
    let authority = no_scheme.split('/').next().unwrap_or(no_scheme);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next().unwrap_or(host_port);
    host.strip_prefix("www.")
        .or_else(|| host.strip_prefix("m."))
        .unwrap_or(host)
}

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

pub fn classify_platform(url: &str) -> PlatformMeta {
    let lower = url.to_ascii_lowercase();
    let host = extract_host(&lower);

    if host_matches(host, "t.me")
        || host_matches(host, "telegram.me")
        || host_matches(host, "telegram.dog")
    {
        return PlatformMeta {
            id: "telegram",
            name: "Telegram",
            is_domestic: false,
        };
    }
    if host_matches(host, "bilibili.com")
        || host_matches(host, "b23.tv")
        || host_matches(host, "bili2233.cn")
    {
        return PlatformMeta {
            id: "bilibili",
            name: "哔哩哔哩",
            is_domestic: true,
        };
    }
    if host_matches(host, "douyin.com") || host_matches(host, "iesdouyin.com") {
        return PlatformMeta {
            id: "douyin",
            name: "抖音",
            is_domestic: true,
        };
    }
    if host_matches(host, "xiaohongshu.com") || host_matches(host, "xhslink.com") {
        return PlatformMeta {
            id: "xiaohongshu",
            name: "小红书",
            is_domestic: true,
        };
    }
    if host_matches(host, "kuaishou.com") || host_matches(host, "chenzhongtech.com") {
        return PlatformMeta {
            id: "kuaishou",
            name: "快手",
            is_domestic: true,
        };
    }
    if host_matches(host, "weibo.com") || host_matches(host, "weibo.cn") {
        return PlatformMeta {
            id: "weibo",
            name: "微博",
            is_domestic: true,
        };
    }
    if host_matches(host, "ixigua.com") || host_matches(host, "toutiao.com") {
        return PlatformMeta {
            id: "ixigua",
            name: "西瓜视频",
            is_domestic: true,
        };
    }
    if host_matches(host, "acfun.cn") {
        return PlatformMeta {
            id: "acfun",
            name: "AcFun",
            is_domestic: true,
        };
    }
    if host_matches(host, "youtube.com") || host_matches(host, "youtu.be") {
        return PlatformMeta {
            id: "youtube",
            name: "YouTube",
            is_domestic: false,
        };
    }
    if host_matches(host, "x.com")
        || host_matches(host, "twitter.com")
        || host_matches(host, "fxtwitter.com")
        || host_matches(host, "vxtwitter.com")
        || host_matches(host, "twimg.com")
    {
        return PlatformMeta {
            id: "x",
            name: "X",
            is_domestic: false,
        };
    }
    if host_matches(host, "tiktok.com") {
        return PlatformMeta {
            id: "tiktok",
            name: "TikTok",
            is_domestic: false,
        };
    }
    if host_matches(host, "instagram.com") || host_matches(host, "instagr.am") {
        return PlatformMeta {
            id: "instagram",
            name: "Instagram",
            is_domestic: false,
        };
    }
    if host_matches(host, "kick.com") {
        return PlatformMeta {
            id: "kick",
            name: "Kick",
            is_domestic: false,
        };
    }
    if host_matches(host, "tumblr.com") {
        return PlatformMeta {
            id: "tumblr",
            name: "Tumblr",
            is_domestic: false,
        };
    }
    if host_matches(host, "reddit.com")
        || host_matches(host, "redd.it")
        || host_matches(host, "v.redd.it")
    {
        return PlatformMeta {
            id: "reddit",
            name: "Reddit",
            is_domestic: false,
        };
    }
    if host_matches(host, "twitch.tv") {
        return PlatformMeta {
            id: "twitch",
            name: "Twitch",
            is_domestic: false,
        };
    }
    if host_matches(host, "vimeo.com") {
        return PlatformMeta {
            id: "vimeo",
            name: "Vimeo",
            is_domestic: false,
        };
    }
    if host_matches(host, "facebook.com") || host_matches(host, "fb.watch") {
        return PlatformMeta {
            id: "facebook",
            name: "Facebook",
            is_domestic: false,
        };
    }
    if host_matches(host, "zhihu.com") || host_matches(host, "zhimg.com") {
        return PlatformMeta {
            id: "zhihu",
            name: "知乎",
            is_domestic: true,
        };
    }
    if host_matches(host, "douyu.com") {
        return PlatformMeta {
            id: "douyu",
            name: "斗鱼",
            is_domestic: true,
        };
    }
    if host_matches(host, "huya.com") {
        return PlatformMeta {
            id: "huya",
            name: "虎牙",
            is_domestic: true,
        };
    }
    if host_matches(host, "xiaoyuzhoufm.com") {
        return PlatformMeta {
            id: "xiaoyuzhou",
            name: "小宇宙播客",
            is_domestic: true,
        };
    }
    if host_matches(host, "163.com") || host_matches(host, "163cn.tv") {
        return PlatformMeta {
            id: "netease",
            name: "网易云音乐",
            is_domestic: true,
        };
    }
    if host_matches(host, "pinterest.com") || host_matches(host, "pin.it") {
        return PlatformMeta {
            id: "pinterest",
            name: "Pinterest",
            is_domestic: false,
        };
    }
    if host_matches(host, "threads.net") || host_matches(host, "threads.com") {
        return PlatformMeta {
            id: "threads",
            name: "Threads",
            is_domestic: false,
        };
    }
    if host_matches(host, "bsky.app") {
        return PlatformMeta {
            id: "bluesky",
            name: "Bluesky",
            is_domestic: false,
        };
    }
    if host_matches(host, "soundcloud.com") {
        return PlatformMeta {
            id: "soundcloud",
            name: "SoundCloud",
            is_domestic: false,
        };
    }
    if host_matches(host, "dailymotion.com") || host_matches(host, "dai.ly") {
        return PlatformMeta {
            id: "dailymotion",
            name: "Dailymotion",
            is_domestic: false,
        };
    }
    if host_matches(host, "nicovideo.jp") || host_matches(host, "nico.ms") {
        return PlatformMeta {
            id: "niconico",
            name: "Niconico",
            is_domestic: false,
        };
    }

    PlatformMeta {
        id: "web",
        name: "通用网页",
        is_domestic: false,
    }
}

pub fn effective_proxy_arg(
    platform: &PlatformMeta,
    proxy_policy: &str,
    saved_proxy: Option<&str>,
) -> Option<String> {
    let clean_saved = saved_proxy
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    match proxy_policy {
        "direct" => Some(String::new()),
        "always" => clean_saved,
        _ => {
            if platform.is_domestic {
                Some(String::new())
            } else {
                clean_saved
            }
        }
    }
}

fn proxy_label(proxy_opt: Option<&str>) -> String {
    match proxy_opt.map(str::trim) {
        Some("") => "direct".into(),
        Some(p) => p.to_string(),
        None => "system".into(),
    }
}

/// 为特定平台规整目标播放 URL 与所需 `Referer`（如将 `vimeo.com/<id>` 转为免登录 `player.vimeo.com/video/<id>`）
pub fn normalize_platform_target(url: &str, platform_id: &str) -> (String, Option<&'static str>) {
    if platform_id == "vimeo" {
        let lower = url.to_ascii_lowercase();
        let host = extract_host(&lower);
        if host == "player.vimeo.com" {
            return (url.to_string(), Some("https://vimeo.com/"));
        }
        if host == "vimeo.com" {
            let no_frag = url.split('#').next().unwrap_or(url);
            let no_q = no_frag.split('?').next().unwrap_or(no_frag);
            if let Some(pos) = no_q.to_ascii_lowercase().find("vimeo.com/") {
                let path = &no_q[pos + "vimeo.com/".len()..];
                let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
                match segs.as_slice() {
                    [id] if id.chars().all(|c| c.is_ascii_digit()) => {
                        return (
                            format!("https://player.vimeo.com/video/{id}"),
                            Some("https://vimeo.com/"),
                        );
                    }
                    [id, hash]
                        if id.chars().all(|c| c.is_ascii_digit())
                            && hash.chars().all(|c| c.is_ascii_alphanumeric())
                            && !matches!(
                                hash.to_ascii_lowercase().as_str(),
                                "video" | "channels" | "groups" | "ondemand" | "showcase"
                            ) =>
                    {
                        return (
                            format!("https://player.vimeo.com/video/{id}?h={hash}"),
                            Some("https://vimeo.com/"),
                        );
                    }
                    _ => {}
                }
            }
        }
    }
    (url.to_string(), None)
}

pub fn extract_x_status_id(url: &str) -> Option<&str> {
    let no_frag = url.split('#').next().unwrap_or(url);
    let no_q = no_frag.split('?').next().unwrap_or(no_frag);
    let lower = no_q.to_ascii_lowercase();
    let idx = lower
        .find("/status/")
        .map(|i| i + "/status/".len())
        .or_else(|| lower.find("/statuses/").map(|i| i + "/statuses/".len()))?;
    let tail = &no_q[idx..];
    let digits_len = tail.bytes().take_while(|b| b.is_ascii_digit()).count();
    (digits_len > 0).then_some(&tail[..digits_len])
}

pub fn build_format_selector(quality: &str) -> &'static str {
    match clamp_oss_quality(quality) {
        "480" => "bv*[height<=480][ext=mp4]+ba[ext=m4a]/bv*[height<=480]+ba/b[height<=480]/bv*[width<=480][height<=854]+ba/b[width<=480][height<=854]/b[height<=?480][width<=?854]",
        "720" => "bv*[height<=720][ext=mp4]+ba[ext=m4a]/bv*[height<=720]+ba/b[height<=720]/bv*[width<=720][height<=1280]+ba/b[width<=720][height<=1280]/b[height<=?720][width<=?1280]",
        _ => "bv*[height<=1080][ext=mp4]+ba[ext=m4a]/bv*[height<=1080]+ba/b[height<=1080]/bv*[width<=1080][height<=1920]+ba/b[width<=1080][height<=1920]/b[height<=?1080][width<=?1920]",
    }
}

pub fn build_platform_format_selector(platform_id: &str, quality: &str) -> &'static str {
    if platform_id == "youtube" {
        return match clamp_oss_quality(quality) {
            "480" => "bv*[height<=480]+ba/b[height<=480]/bv*[width<=480][height<=854]+ba/b[width<=480][height<=854]/b[height<=?480][width<=?854]",
            "720" => "bv*[height<=720]+ba/b[height<=720]/bv*[width<=720][height<=1280]+ba/b[width<=720][height<=1280]/b[height<=?720][width<=?1280]",
            _ => "bv*[height<=1080]+ba/b[height<=1080]/bv*[width<=1080][height<=1920]+ba/b[width<=1080][height<=1920]/b[height<=?1080][width<=?1920]",
        };
    }
    if platform_id == "vimeo" {
        return match clamp_oss_quality(quality) {
            "480" => "b[protocol=https][height<=480]/b[protocol=http][height<=480]/bv*[height<=480]+ba/b[height<=480]/b[protocol=https][width<=480][height<=854]/bv*[width<=480][height<=854]+ba/b[width<=480][height<=854]/b[height<=?480][width<=?854]",
            "720" => "b[protocol=https][height<=720]/b[protocol=http][height<=720]/bv*[height<=720]+ba/b[height<=720]/b[protocol=https][width<=720][height<=1280]/bv*[width<=720][height<=1280]+ba/b[width<=720][height<=1280]/b[height<=?720][width<=?1280]",
            _ => "b[protocol=https][height<=1080]/b[protocol=http][height<=1080]/bv*[height<=1080]+ba/b[height<=1080]/b[protocol=https][width<=1080][height<=1920]/bv*[width<=1080][height<=1920]+ba/b[width<=1080][height<=1920]/b[height<=?1080][width<=?1920]",
        };
    }
    build_format_selector(quality)
}

pub fn parse_ytdlp_progress_line(line: &str) -> Option<(u64, u64, u64)> {
    let rest = line.strip_prefix("TELEPULSE|")?;
    let mut parts = rest.split('|');
    let dl = parse_opt_num(parts.next()?)?;
    let tot = parse_opt_num(parts.next().unwrap_or("")).unwrap_or(0);
    let est = parse_opt_num(parts.next().unwrap_or("")).unwrap_or(0);
    let speed = parse_opt_num(parts.next().unwrap_or("")).unwrap_or(0);
    let resolved_tot = if tot > 0 { tot } else { est };
    Some((dl, resolved_tot.max(dl), speed))
}

fn parse_opt_num(raw: &str) -> Option<u64> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("NA") || t.eq_ignore_ascii_case("none") {
        return None;
    }
    t.parse::<f64>().ok().map(|v| v.max(0.0) as u64)
}

fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn find_yt_dlp(data_dir: &Path, custom_path: &str) -> Option<PathBuf> {
    let custom = custom_path.trim();
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
    }

    let local_bin = data_dir.join("bin").join("yt-dlp.exe");
    if local_bin.is_file() {
        return Some(local_bin);
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("yt-dlp.exe");
            if beside.is_file() {
                return Some(beside);
            }
        }
    }

    if let Some(p) = find_in_path("yt-dlp.exe").or_else(|| find_in_path("yt-dlp")) {
        return Some(p);
    }

    #[cfg(target_os = "windows")]
    {
        let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let user_prof = std::env::var("USERPROFILE").unwrap_or_default();
        let mut candidates = vec![
            PathBuf::from(&local_app).join(r"Microsoft\WinGet\Links\yt-dlp.exe"),
            PathBuf::from(&user_prof).join(r"scoop\shims\yt-dlp.exe"),
            PathBuf::from(r"C:\ProgramData\chocolatey\bin\yt-dlp.exe"),
        ];
        for ver in ["Python313", "Python312", "Python311", "Python310", "Python39"] {
            candidates.push(
                PathBuf::from(&local_app)
                    .join("Programs")
                    .join("Python")
                    .join(ver)
                    .join("Scripts")
                    .join("yt-dlp.exe"),
            );
        }
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }

    None
}

pub fn find_ffmpeg_dir() -> Option<PathBuf> {
    find_in_path("ffmpeg.exe")
        .or_else(|| find_in_path("ffmpeg"))
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

pub fn has_ffmpeg_available() -> bool {
    find_ffmpeg_dir().is_some()
}

pub fn find_node_exe() -> Option<PathBuf> {
    find_in_path("node.exe").or_else(|| {
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
        let p = PathBuf::from(pf).join(r"nodejs\node.exe");
        p.is_file().then_some(p)
    })
}

fn detect_installed_browsers() -> Vec<String> {
    #[allow(unused_mut)]
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let roaming = std::env::var("APPDATA").unwrap_or_default();
        let checks = [
            ("firefox", PathBuf::from(&roaming).join(r"Mozilla\Firefox\Profiles")),
            ("edge", PathBuf::from(&local_app).join(r"Microsoft\Edge\User Data")),
            ("chrome", PathBuf::from(&local_app).join(r"Google\Chrome\User Data")),
            ("brave", PathBuf::from(&local_app).join(r"BraveSoftware\Brave-Browser\User Data")),
            ("chromium", PathBuf::from(&local_app).join(r"Chromium\User Data")),
            ("vivaldi", PathBuf::from(&local_app).join(r"Vivaldi\User Data")),
            ("opera", PathBuf::from(&roaming).join(r"Opera Software\Opera Stable")),
        ];
        for (id, path) in checks {
            if path.exists() {
                out.push(id.to_string());
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        let app_support = PathBuf::from(&home).join("Library/Application Support");
        let checks = [
            ("safari", PathBuf::from(&home).join("Library/Cookies")),
            ("firefox", app_support.join("Firefox/Profiles")),
            ("chrome", app_support.join("Google/Chrome")),
            ("edge", app_support.join("Microsoft Edge")),
            ("brave", app_support.join("BraveSoftware/Brave-Browser")),
            ("chromium", app_support.join("Chromium")),
            ("vivaldi", app_support.join("Vivaldi")),
            ("opera", app_support.join("com.operasoftware.Opera")),
        ];
        for (id, path) in checks {
            if path.exists() {
                out.push(id.to_string());
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        let config = PathBuf::from(&home).join(".config");
        let checks = [
            ("firefox", PathBuf::from(&home).join(".mozilla/firefox")),
            ("chrome", config.join("google-chrome")),
            ("edge", config.join("microsoft-edge")),
            ("brave", config.join("BraveSoftware/Brave-Browser")),
            ("chromium", config.join("chromium")),
            ("vivaldi", config.join("vivaldi")),
            ("opera", config.join("opera")),
        ];
        for (id, path) in checks {
            if path.exists() {
                out.push(id.to_string());
            }
        }
    }
    out
}

pub fn detect_status(data_dir: &Path, custom_path: &str) -> MultiPlatformStatus {
    let yt_path = find_yt_dlp(data_dir, custom_path);
    let version = yt_path
        .as_ref()
        .and_then(|p| probe_std_cmd_bounded(p, &["--version"], Duration::from_secs(3), 4096));
    MultiPlatformStatus {
        available: yt_path.is_some() && version.is_some(),
        yt_dlp_path: yt_path.map(|p| p.to_string_lossy().to_string()),
        yt_dlp_version: version,
        ffmpeg_available: find_ffmpeg_dir().is_some(),
        node_available: find_node_exe().is_some(),
        detected_browsers: detect_installed_browsers(),
    }
}

pub fn sanitize_browser_profile_name(raw: &str) -> Option<String> {
    if raw.chars().any(|c| c.is_control() || c == '\0') {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || trimmed.starts_with('-')
        || trimmed.starts_with('.')
        || trimmed.contains("..")
    {
        return None;
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn validate_cookie_file_path(raw: &str) -> Result<PathBuf, String> {
    if raw.chars().any(|c| c.is_control() || c == '\0') {
        return Err("Cookies 文件路径包含非法控制字符".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Cookies 文件路径为空".into());
    }
    if trimmed.starts_with('-') {
        return Err("Cookies 文件路径非法（禁止以 '-' 开头）".into());
    }
    let p = Path::new(trimmed);
    if !p.is_absolute() {
        return Err("Cookies 文件必须使用绝对路径".into());
    }
    let meta = std::fs::symlink_metadata(p)
        .map_err(|_| "配置的 Cookies 文件不存在或无法访问（已阻止回退至全局凭据）".to_string())?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err("Cookies 文件路径异常（拒绝目录或符号链接）".into());
    }
    Ok(p.to_path_buf())
}

fn redact_ytdlp_diag(raw: &str, settings: &AppSettings) -> String {
    let mut out = raw.to_string();
    let global_file = settings.web_cookies_file.trim();
    if !global_file.is_empty() {
        out = out.replace(global_file, "[REDACTED_COOKIE_FILE]");
    }
    for v in settings.web_platform_cookies.values() {
        let p = v.trim();
        if !p.is_empty() {
            out = out.replace(p, "[REDACTED_COOKIE_FILE]");
        }
    }
    let custom_exe = settings.custom_yt_dlp_path.trim();
    if !custom_exe.is_empty() {
        out = out.replace(custom_exe, "[yt-dlp]");
    }
    let prof = settings.web_cookies_profile.trim();
    if prof.len() >= 3 && !matches!(prof.to_ascii_lowercase().as_str(), "default" | "profile") {
        out = out.replace(prof, "[REDACTED_PROFILE]");
    }
    let browser = settings.web_cookies_browser.trim().to_ascii_lowercase();
    if !browser.is_empty() && !matches!(browser.as_str(), "none" | "file") && !prof.is_empty() {
        let combined = format!("{browser}:{prof}");
        out = out.replace(&combined, &format!("{browser}:[REDACTED_PROFILE]"));
    }
    diag_log::redact_sensitive(&out)
}

pub fn resolve_cookies_cli_pair(
    settings: &AppSettings,
    platform_id: Option<&str>,
) -> Result<Option<(&'static str, String, &'static str)>, String> {
    let pid_opt = platform_id
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    if let Some(ref pid) = pid_opt {
        if matches!(pid.as_str(), "web" | "direct" | "local") {
            return Ok(None);
        }
        let mut match_count: usize = 0;
        let mut matched_path: Option<&str> = None;
        for (k, v) in &settings.web_platform_cookies {
            if k.trim().eq_ignore_ascii_case(pid) {
                match_count += 1;
                if match_count > 1 {
                    return Err(format!(
                        "平台 {pid} 存在冲突的多条 Cookies 文件配置（大小写重复），已拒绝请求"
                    ));
                }
                if v.trim().is_empty() {
                    return Err(format!(
                        "平台 {pid} 存在空白 Cookies 文件覆盖配置，已拒绝回退至全局凭据"
                    ));
                }
                matched_path = Some(v.as_str());
            }
        }
        if let Some(path) = matched_path {
            let valid = validate_cookie_file_path(path)?;
            return Ok(Some((
                "--cookies",
                valid.to_string_lossy().to_string(),
                "platform-file",
            )));
        }
    } else {
        return Ok(None);
    }

    let browser = settings.web_cookies_browser.trim().to_ascii_lowercase();
    if browser.is_empty() || browser == "none" {
        return Ok(None);
    }
    if browser == "file" {
        if settings.web_cookies_file.trim().is_empty() {
            return Err("已选择全局 cookies.txt 模式但未配置有效文件路径".into());
        }
        let valid = validate_cookie_file_path(&settings.web_cookies_file)?;
        return Ok(Some((
            "--cookies",
            valid.to_string_lossy().to_string(),
            "global-file",
        )));
    }
    if matches!(
        browser.as_str(),
        "firefox" | "edge" | "chrome" | "brave" | "chromium" | "vivaldi" | "opera" | "safari"
    ) {
        if settings
            .web_cookies_profile
            .chars()
            .any(|c| c.is_control() || c == '\0')
        {
            return Err(
                "浏览器配置集 (Profile) 名称包含非法控制字符，已拒绝回退至默认 Profile"
                    .to_string(),
            );
        }
        let prof_raw = settings.web_cookies_profile.trim();
        if prof_raw.is_empty() {
            return Ok(Some(("--cookies-from-browser", browser, "browser")));
        }
        let prof = sanitize_browser_profile_name(prof_raw).ok_or_else(|| {
            "浏览器配置集 (Profile) 名称不合法，已拒绝回退至默认 Profile".to_string()
        })?;
        return Ok(Some((
            "--cookies-from-browser",
            format!("{browser}:{prof}"),
            "browser-profile",
        )));
    }
    Err("不支持的浏览器 Cookies 来源配置".into())
}

fn apply_cookies_args(
    cmd: &mut Command,
    settings: &AppSettings,
    platform_id: Option<&str>,
    target_url: &str,
) -> Result<&'static str, String> {
    if let Some(pid) = platform_id {
        let target_pid = classify_platform(target_url).id;
        if target_pid != pid {
            return Ok("none");
        }
    }
    match resolve_cookies_cli_pair(settings, platform_id)? {
        Some((flag, val, tag)) => {
            cmd.arg(flag).arg(val);
            Ok(tag)
        }
        None => Ok("none"),
    }
}

fn apply_cookies_args_sync_hint(url_lower: &str) -> bool {
    // B站带 ?p=3 的单视频分P链接默认只解析当前所指分P，避免误抓全集
    if url_lower.contains("bilibili.com/video/") {
        return false;
    }
    url_lower.contains("/playlist")
        || url_lower.contains("/collection")
        || url_lower.contains("/favlist")
        || url_lower.contains("/medialist")
        || (url_lower.contains("list=") && !url_lower.contains("watch?v="))
}

async fn probe_http_head_size_reqwest(url: &str) -> Option<u64> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .build()
        .ok()?;
    let resp = client.head(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.content_length().filter(|&n| n > 1)
}

async fn resolve_direct_http_media(
    url: &str,
) -> Result<Vec<ResolvedExternalItem>, String> {
    resolve_direct_http_media_with_caps(url, has_ffmpeg_available()).await
}

async fn resolve_direct_http_media_with_caps(
    url: &str,
    ffmpeg_available: bool,
) -> Result<Vec<ResolvedExternalItem>, String> {
    let host = extract_host(&url.to_ascii_lowercase()).to_string();
    let path_only = url.split(['?', '#']).next().unwrap_or(url).trim_end_matches('/');
    let raw_tail = path_only.rsplit('/').next().unwrap_or("video.mp4");
    let is_hls = is_hls_playlist_url(url);
    let (raw_stem, ext_raw) = split_known_video_ext(raw_tail, ".mp4");

    if is_hls && !ffmpeg_available {
        return Err(
            "当前设备未检测到本机 FFmpeg，无法拉取并无损混流 HLS (.m3u8) 分片串流（已提前拦截，未扣除额度）"
                .into(),
        );
    }

    let target_ext = if is_hls || ext_raw.eq_ignore_ascii_case(".m3u8") {
        ".mp4"
    } else {
        ext_raw.as_str()
    };
    let decoded_stem = percent_decode_lossy(raw_stem);
    let clean_stem = format_title_stem_with_ellipsis(&decoded_stem, MAX_TITLE_STEM_CHARS);
    let display_title = if decoded_stem.trim().is_empty() {
        "直链视频".to_string()
    } else if decoded_stem.chars().count() > MAX_DISPLAY_TITLE_CHARS {
        let cut: String = decoded_stem.chars().take(MAX_DISPLAY_TITLE_CHARS).collect();
        format!("{}…", cut.trim_end())
    } else {
        decoded_stem
    };
    let total = if is_hls {
        0
    } else {
        probe_http_head_size_reqwest(url).await.unwrap_or(0)
    };
    let mime = if is_hls {
        "application/vnd.apple.mpegurl"
    } else {
        match ext_raw.as_str() {
            ".mkv" => "video/x-matroska",
            ".mov" => "video/quicktime",
            ".webm" => "video/webm",
            ".m4a" => "audio/mp4",
            ".mp3" => "audio/mpeg",
            ".aac" => "audio/aac",
            ".flac" => "audio/flac",
            ".wav" => "audio/wav",
            ".ogg" | ".opus" => "audio/ogg",
            _ => "video/mp4",
        }
    };
    let is_audio_ext = is_direct_audio_extension(&ext_raw);
    let prefix = if is_hls { "hls" } else { "direct" };
    let desc = MediaDescriptor {
        media_id: MediaId(format!("{prefix}:{}", &stable_hash_hex(url)[..14])),
        tdlib_file_id: 0,
        chat_id: 0,
        message_id: 0,
        title: display_title,
        source_label: if is_hls {
            format!("HLS 串流 · {host}")
        } else {
            format!("网络直链 · {host}")
        },
        original_link: url.to_string(),
        video: VideoStreamMeta {
            file_name: format!("{clean_stem}{target_ext}"),
            mime_type: mime.to_string(),
            file_size_bytes: total,
            duration_secs: 0,
            width: 0,
            height: 0,
            video_codec: if is_audio_ext {
                "none".into()
            } else {
                String::new()
            },
            audio_codec: String::new(),
            supports_streaming: !is_hls,
            dc_id: 0,
        },
        protection: ProtectionPolicy {
            user_has_view_permission: true,
            can_be_saved: true,
            chat_has_protected_content: false,
            is_self_destructing: false,
        },
        media_album_id: None,
        loopback_stream_url: (!is_hls).then(|| url.to_string()),
    };
    Ok(vec![ResolvedExternalItem {
        descriptor: desc,
        thumbnail_url: None,
        referer: url.to_string(),
        is_domestic: true,
    }])
}

fn percent_decode_lossy(input: &str) -> String {
    let mut bytes = Vec::with_capacity(input.len());
    let raw = input.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Ok(hex_str) = std::str::from_utf8(&raw[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    bytes.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DirectPartSidecar {
    app: String,
    media_id: String,
    url: String,
    etag: Option<String>,
    last_modified: Option<String>,
    total_bytes: Option<u64>,
    /// 经 `flush + sync_data` 确认落盘的安全续传字节偏移；恢复时严格以此偏移（并截断未刷盘尾字节）为准（修复 P1-13）
    #[serde(default)]
    synced_bytes: u64,
}

fn is_strong_etag(tag: Option<&str>) -> Option<&str> {
    let t = tag?.trim();
    if t.is_empty() || t.starts_with("W/") || t.starts_with("w/") {
        None
    } else {
        Some(t)
    }
}

fn sidecar_has_strong_validator(sc: &DirectPartSidecar) -> bool {
    is_strong_etag(sc.etag.as_deref()).is_some()
}

/// 严格校验 HTTP `206 Partial Content` 的 `Content-Range` 起止偏移、文件总长及服务端强 `ETag`。
/// 仅接受强 `ETag`（禁用仅凭 `Last-Modified` 续传，杜绝同秒换版错位拼片）；无强 `ETag` 或不一致时一律返回 `None` 强制全量重拉（修复 P1-13）。
fn validate_http_206_resume(
    status: reqwest::StatusCode,
    content_range_hdr: Option<&str>,
    resp_etag: Option<&str>,
    existing_len: u64,
    sidecar_total: Option<u64>,
    sidecar_etag: Option<&str>,
) -> Option<u64> {
    if status != reqwest::StatusCode::PARTIAL_CONTENT || existing_len == 0 {
        return None;
    }
    let prev_etag = is_strong_etag(sidecar_etag)?;
    let cur_etag = is_strong_etag(resp_etag)?;
    if prev_etag != cur_etag {
        return None;
    }

    let cr = content_range_hdr?.trim();
    let rest = cr
        .strip_prefix("bytes ")
        .or_else(|| cr.strip_prefix("bytes="))?;
    let (range_part, total_part) = rest.split_once('/')?;
    let (start_s, end_s) = range_part.trim().split_once('-')?;
    let start: u64 = start_s.trim().parse().ok()?;
    let end: u64 = end_s.trim().parse().ok()?;
    if start != existing_len || end < start {
        return None;
    }
    let total = if total_part.trim() == "*" {
        return None;
    } else {
        let tot: u64 = total_part.trim().parse().ok()?;
        if end >= tot {
            return None;
        }
        if let Some(expected_tot) = sidecar_total.filter(|&n| n > 0) {
            if expected_tot != tot {
                return None;
            }
        }
        tot
    };
    Some(total)
}

/// 清理指定目标路径下所有归属当前 `(media_id, url)` 的历史分片与旁车，防止换代或无强 ETag 时分片积存（修复 P1-13）。
async fn cleanup_owned_direct_parts_for_out(out_path: &Path, media_id: &str, url: &str) {
    let Some(parent) = out_path.parent() else {
        return;
    };
    let Some(base_name) = out_path.file_name().map(|n| n.to_string_lossy().to_string()) else {
        return;
    };
    let gen_prefix = format!("{base_name}.gen");
    let legacy_sidecar = format!("{base_name}.part.tp-part.json");
    let Ok(mut rd) = tokio::fs::read_dir(parent).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".tp-part.json") {
            continue;
        }
        if name != legacy_sidecar && !name.starts_with(&gen_prefix) {
            continue;
        }
        let sc_path = entry.path();
        let Ok(txt) = tokio::fs::read_to_string(&sc_path).await else {
            continue;
        };
        let Ok(sc) = serde_json::from_str::<DirectPartSidecar>(&txt) else {
            continue;
        };
        if (sc.app == "telepulse" || sc.app == "telepulse-direct")
            && sc.media_id == media_id
            && sc.url == url
        {
            let _ = tokio::fs::remove_file(&sc_path).await;
            if let Some(part_name) = name.strip_suffix(".tp-part.json") {
                let _ = tokio::fs::remove_file(parent.join(part_name)).await;
            }
        }
    }
}

/// 查找与当前 `(out_path, media_id, url)` 归属一致且具备强 `ETag` 与已刷盘 `synced_bytes > 0` 的可续传分片；
/// 顺手回收同任务的不可续传遗留分片（无强 `ETag` 或 `synced_bytes == 0`），彻底避免陈旧 `.part` 积存（修复 P1-13）。
async fn find_owned_direct_part(
    out_path: &Path,
    media_id: &str,
    url: &str,
) -> Option<(PathBuf, PathBuf, DirectPartSidecar, u64)> {
    let parent = out_path.parent()?;
    let base_name = out_path.file_name()?.to_string_lossy().to_string();
    let gen_prefix = format!("{base_name}.gen");
    let legacy_sidecar = format!("{base_name}.part.tp-part.json");

    let mut rd = tokio::fs::read_dir(parent).await.ok()?;
    let mut best: Option<(PathBuf, PathBuf, DirectPartSidecar, u64)> = None;
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".tp-part.json") {
            continue;
        }
        if name != legacy_sidecar && !name.starts_with(&gen_prefix) {
            continue;
        }
        let sc_path = entry.path();
        let Ok(txt) = tokio::fs::read_to_string(&sc_path).await else {
            continue;
        };
        let Ok(sc) = serde_json::from_str::<DirectPartSidecar>(&txt) else {
            continue;
        };
        if !((sc.app == "telepulse" || sc.app == "telepulse-direct")
            && sc.media_id == media_id
            && sc.url == url)
        {
            continue;
        }
        let Some(part_name) = name.strip_suffix(".tp-part.json") else {
            continue;
        };
        let part_path = parent.join(part_name);
        let file_len = tokio::fs::metadata(&part_path)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        let safe_len = sc.synced_bytes.min(file_len);
        if !sidecar_has_strong_validator(&sc) || safe_len == 0 {
            let _ = tokio::fs::remove_file(&sc_path).await;
            let _ = tokio::fs::remove_file(&part_path).await;
            continue;
        }
        if let Some((prev_part, prev_sc, prev_meta, prev_len)) = best.take() {
            if safe_len >= prev_len {
                let _ = tokio::fs::remove_file(&prev_sc).await;
                let _ = tokio::fs::remove_file(&prev_part).await;
                best = Some((part_path, sc_path, sc, safe_len));
            } else {
                let _ = tokio::fs::remove_file(&sc_path).await;
                let _ = tokio::fs::remove_file(&part_path).await;
                best = Some((prev_part, prev_sc, prev_meta, prev_len));
            }
        } else {
            best = Some((part_path, sc_path, sc, safe_len));
        }
    }
    best
}

async fn persist_direct_sidecar_checkpoint(
    file: &mut tokio::fs::File,
    sidecar_path: &Path,
    sidecar_meta: &mut DirectPartSidecar,
    downloaded: u64,
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    file.flush()
        .await
        .map_err(|e| format!("刷新直链缓冲失败: {e}"))?;
    file.sync_data()
        .await
        .map_err(|e| format!("直链数据同步落盘失败: {e}"))?;
    let mut next_meta = sidecar_meta.clone();
    next_meta.synced_bytes = downloaded;
    core_ports::fs_persist::atomic_write_replaceable_json(sidecar_path, &next_meta)
        .map_err(|e| format!("写入直链断点偏移失败: {e}"))?;
    sidecar_meta.synced_bytes = downloaded;
    Ok(())
}

async fn download_direct_http_video<F>(
    mid: &MediaId,
    run_id: u64,
    url: &str,
    out_path: &Path,
    cancel: &CancellationToken,
    delete_on_cancel: &Arc<AtomicBool>,
    on_progress: F,
) -> Result<PathBuf, String>
where
    F: Fn(TransferProgress) + Send + Sync + 'static,
{
    use futures_util::StreamExt;
    use tokio::io::{AsyncSeekExt, AsyncWriteExt};

    const DIRECT_SYNC_CHECKPOINT_BYTES: u64 = 4 * 1024 * 1024;

    let existing_owned = find_owned_direct_part(out_path, &mid.0, url).await;
    let existing_len = existing_owned.as_ref().map(|(_, _, _, l)| *l).unwrap_or(0);

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("初始化 HTTP 下载客户端失败: {e}"))?;

    let mut req = client.get(url);
    if existing_len > 0 {
        req = req.header("Range", format!("bytes={existing_len}-"));
        if let Some((_, _, ref sc, _)) = existing_owned {
            if let Some(etag) = is_strong_etag(sc.etag.as_deref()) {
                req = req.header("If-Range", etag);
            }
        }
    }

    let mut resp = match tokio::select! {
        _ = cancel.cancelled() => {
            if delete_on_cancel.load(Ordering::Relaxed) {
                if let Some((ref p, ref sc, _, _)) = existing_owned {
                    let _ = tokio::fs::remove_file(sc).await;
                    let _ = tokio::fs::remove_file(p).await;
                }
                return Err("已取消排队".into());
            }
            return Err("任务已暂停".into());
        }
        res = req.send() => res,
    } {
        Ok(r) => r,
        Err(e) => return Err(format!("直链请求失败: {e}")),
    };
    let mut status = resp.status();

    // 若服务端返回 416 Range Not Satisfiable，回退从 0 重新拉取完整文件
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && existing_len > 0 {
        resp = match tokio::select! {
            _ = cancel.cancelled() => {
                if delete_on_cancel.load(Ordering::Relaxed) {
                    if let Some((ref p, ref sc, _, _)) = existing_owned {
                        let _ = tokio::fs::remove_file(sc).await;
                        let _ = tokio::fs::remove_file(p).await;
                    }
                    return Err("已取消排队".into());
                }
                return Err("任务已暂停".into());
            }
            res = client.get(url).send() => res,
        } {
            Ok(r) => r,
            Err(e) => return Err(format!("直链重试请求失败: {e}")),
        };
        status = resp.status();
    }

    if !(status == reqwest::StatusCode::OK || status == reqwest::StatusCode::PARTIAL_CONTENT) {
        return Err(format!("直链返回异常状态码: {status}"));
    }

    let resp_etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let resp_last_mod = resp
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let content_range_hdr = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let verified_206_total = existing_owned.as_ref().and_then(|(_, _, sc, len)| {
        validate_http_206_resume(
            status,
            content_range_hdr.as_deref(),
            resp_etag.as_deref(),
            *len,
            sc.total_bytes,
            sc.etag.as_deref(),
        )
    });

    // 若服务端虽返回 206 但缺少强 ETag、起始偏移或总长不匹配，必须放弃该响应并严格以 200 OK 从 0 全量重拉（修复 P1-13）
    let (resumed, total_bytes, final_etag, final_last_mod) = if let Some(tot) = verified_206_total {
        (true, tot, resp_etag, resp_last_mod)
    } else {
        if status != reqwest::StatusCode::OK {
            resp = match tokio::select! {
                _ = cancel.cancelled() => {
                    if delete_on_cancel.load(Ordering::Relaxed) {
                        if let Some((ref p, ref sc, _, _)) = existing_owned {
                            let _ = tokio::fs::remove_file(sc).await;
                            let _ = tokio::fs::remove_file(p).await;
                        }
                        return Err("已取消排队".into());
                    }
                    return Err("任务已暂停".into());
                }
                res = client.get(url).send() => res,
            } {
                Ok(r) => r,
                Err(e) => return Err(format!("直链全量重拉失败: {e}")),
            };
            status = resp.status();
            if status != reqwest::StatusCode::OK {
                return Err(format!("直链全量重拉未返回 200 OK（收到 {status}）"));
            }
        }
        let fresh_etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let fresh_lm = resp
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        (false, resp.content_length().unwrap_or(0), fresh_etag, fresh_lm)
    };

    // 按代次隔离新旧分片（修复 P1-13）：
    // - 续传时先将文件截断到经刷盘确认的 `safe_len` 再 seek，彻底消除未刷盘尾字节；
    // - 换版/全量重拉时清理全部旧分片，排他创建全新 `.gen{run_id}.part` 后写新旁车（`synced_bytes = 0`）。
    let (part_path, sidecar_path, mut sidecar_meta, mut file, mut downloaded) = if resumed {
        let (p_path, s_path, sc, safe_len) =
            existing_owned.expect("verified_206 implies existing_owned");
        let meta = DirectPartSidecar {
            app: "telepulse".into(),
            media_id: mid.0.clone(),
            url: url.to_string(),
            etag: final_etag.or(sc.etag),
            last_modified: final_last_mod.or(sc.last_modified),
            total_bytes: (total_bytes > 0).then_some(total_bytes),
            synced_bytes: safe_len,
        };
        core_ports::fs_persist::atomic_write_replaceable_json(&s_path, &meta)
            .map_err(|e| format!("更新续传断点旁车失败: {e}"))?;
        let mut f = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&p_path)
            .await
            .map_err(|e| format!("无法打开直链续传分片: {e}"))?;
        f.set_len(safe_len)
            .await
            .map_err(|e| format!("截断未刷盘分片尾字节失败: {e}"))?;
        f.seek(std::io::SeekFrom::Start(safe_len))
            .await
            .map_err(|e| e.to_string())?;
        (p_path, s_path, meta, f, safe_len)
    } else {
        cleanup_owned_direct_parts_for_out(out_path, &mid.0, url).await;
        let gen_part = PathBuf::from(format!("{}.gen{run_id}.part", out_path.display()));
        let gen_sidecar = PathBuf::from(format!("{}.tp-part.json", gen_part.display()));
        let f = tokio::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&gen_part)
            .await
            .map_err(|e| format!("无法创建全新代次直链缓存文件: {e}"))?;
        let meta = DirectPartSidecar {
            app: "telepulse".into(),
            media_id: mid.0.clone(),
            url: url.to_string(),
            etag: final_etag,
            last_modified: final_last_mod,
            total_bytes: (total_bytes > 0).then_some(total_bytes),
            synced_bytes: 0,
        };
        if let Err(e) = core_ports::fs_persist::atomic_write_replaceable_json(&gen_sidecar, &meta) {
            drop(f);
            let _ = tokio::fs::remove_file(&gen_part).await;
            return Err(format!("写入直链分片归属旁车失败: {e}"));
        }
        (gen_part, gen_sidecar, meta, f, 0u64)
    };

    let mut stream = resp.bytes_stream();
    let started = Instant::now();
    let mut session_bytes = 0u64;
    let mut last_synced_bytes = downloaded;
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                if delete_on_cancel.load(Ordering::Relaxed) {
                    drop(file);
                    let _ = tokio::fs::remove_file(&sidecar_path).await;
                    let _ = tokio::fs::remove_file(&part_path).await;
                    return Err("已取消排队".into());
                }
                if !sidecar_has_strong_validator(&sidecar_meta) {
                    drop(file);
                    let _ = tokio::fs::remove_file(&sidecar_path).await;
                    let _ = tokio::fs::remove_file(&part_path).await;
                    return Err("任务已暂停（源站未提供强 ETag，已自动清理不可续传的临时分片）".into());
                }
                let cp = persist_direct_sidecar_checkpoint(
                    &mut file,
                    &sidecar_path,
                    &mut sidecar_meta,
                    downloaded,
                )
                .await;
                drop(file);
                if let Err(e) = cp {
                    return Err(format!(
                        "任务暂停刷盘失败（已保留上次安全断点 {last_synced_bytes} 字节）: {e}"
                    ));
                }
                return Err("任务已暂停（直链断点进度已刷盘保存）".into());
            }
            next = stream.next() => {
                match next {
                    Some(Ok(chunk)) => {
                        file.write_all(&chunk).await.map_err(|e| format!("写入失败: {e}"))?;
                        downloaded += chunk.len() as u64;
                        session_bytes += chunk.len() as u64;
                        if sidecar_has_strong_validator(&sidecar_meta)
                            && downloaded.saturating_sub(last_synced_bytes)
                                >= DIRECT_SYNC_CHECKPOINT_BYTES
                        {
                            persist_direct_sidecar_checkpoint(
                                &mut file,
                                &sidecar_path,
                                &mut sidecar_meta,
                                downloaded,
                            )
                            .await?;
                            last_synced_bytes = downloaded;
                        }
                        if last_emit.elapsed() >= Duration::from_millis(250) {
                            last_emit = Instant::now();
                            let secs = started.elapsed().as_secs_f64().max(0.05);
                            on_progress(TransferProgress {
                                media_id: mid.clone(),
                                downloaded_bytes: downloaded,
                                total_bytes: total_bytes.max(downloaded),
                                speed_bps: (session_bytes as f64 / secs) as u64,
                                phase: DownloadPhase::Downloading,
                                active_workers: 1,
                            });
                        }
                    }
                    Some(Err(e)) => {
                        if sidecar_has_strong_validator(&sidecar_meta) {
                            let cp = persist_direct_sidecar_checkpoint(
                                &mut file,
                                &sidecar_path,
                                &mut sidecar_meta,
                                downloaded,
                            )
                            .await;
                            drop(file);
                            return match cp {
                                Ok(()) => Err(format!("直链读取中断（已刷盘保留断点）: {e}")),
                                Err(sync_err) => Err(format!(
                                    "直链读取中断且刷盘失败（回退至上次安全断点 {last_synced_bytes} 字节）: {e} / {sync_err}"
                                )),
                            };
                        }
                        drop(file);
                        let _ = tokio::fs::remove_file(&sidecar_path).await;
                        let _ = tokio::fs::remove_file(&part_path).await;
                        return Err(format!(
                            "直链读取中断（源站未提供强 ETag，已清理不可续传分片）: {e}"
                        ));
                    }
                    None => break,
                }
            }
        }
    }

    file.flush().await.map_err(|e| e.to_string())?;
    file.sync_all().await.map_err(|e| format!("刷盘失败: {e}"))?;
    drop(file);

    if downloaded == 0 {
        let _ = tokio::fs::remove_file(&sidecar_path).await;
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err("直链响应内容为空，未生成成片".into());
    }
    if total_bytes > 0 && downloaded != total_bytes {
        if sidecar_has_strong_validator(&sidecar_meta) {
            sidecar_meta.synced_bytes = downloaded;
            let _ = core_ports::fs_persist::atomic_write_replaceable_json(
                &sidecar_path,
                &sidecar_meta,
            );
            return Err(format!(
                "直链传输提前断开（已安全刷盘 {downloaded} / 预期 {total_bytes} 字节），已保留断点供重试"
            ));
        }
        let _ = tokio::fs::remove_file(&sidecar_path).await;
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(format!(
            "直链传输提前断开（已接收 {downloaded} / 预期 {total_bytes} 字节，源站无强 ETag 已清理分片）"
        ));
    }

    let final_out = core_ports::fs_persist::atomic_publish_disambiguated(&part_path, out_path)
        .map_err(|e| format!("原子发布直链成片失败: {e}"))?;
    let _ = tokio::fs::remove_file(&sidecar_path).await;

    on_progress(TransferProgress {
        media_id: mid.clone(),
        downloaded_bytes: downloaded,
        total_bytes: downloaded,
        speed_bps: 0,
        phase: DownloadPhase::Completed,
        active_workers: 0,
    });
    Ok(final_out)
}

fn hls_audio_bitstream_filter_for_codec(audio_codec: Option<&str>) -> Option<&'static str> {
    match audio_codec.map(|c| c.trim().to_ascii_lowercase()).as_deref() {
        Some("aac") => Some("aac_adtstoasc"),
        _ => None,
    }
}

async fn probe_hls_audio_codec(url: &str) -> Option<String> {
    let ffprobe_bin = find_in_path("ffprobe.exe").or_else(|| find_in_path("ffprobe"))?;
    let mut cmd = new_hidden_cmd(ffprobe_bin);
    cmd.args([
        "-v",
        "error",
        "-protocol_whitelist",
        "file,http,https,tcp,tls,crypto",
        "-select_streams",
        "a:0",
        "-show_entries",
        "stream=codec_name",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
        url,
    ]);
    let (status, stdout, _) = run_hidden_cmd_bounded(
        cmd,
        Duration::from_secs(8),
        4096,
        8192,
        "ffprobe hls timeout".into(),
    )
    .await
    .ok()?;
    if !status.success() {
        return None;
    }
    String::from_utf8_lossy(&stdout)
        .lines()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

/// 通过本机 `ffmpeg` 将 `.m3u8` HLS 分片播放列表拉取并无损重封装为真实可播放的 `.mp4` 文件（修复 P1-17 / P1-09 / N08）。
async fn download_hls_via_ffmpeg<F>(
    mid: &MediaId,
    run_id: u64,
    url: &str,
    out_path: &Path,
    cancel: &CancellationToken,
    delete_on_cancel: &Arc<AtomicBool>,
    on_progress: F,
) -> Result<PathBuf, String>
where
    F: Fn(TransferProgress) + Send + Sync + 'static,
{
    if !is_safe_http_url(url) {
        return Err("无效或不安全的 HLS 流地址".into());
    }
    let ffmpeg_bin = find_in_path("ffmpeg.exe")
        .or_else(|| find_in_path("ffmpeg"))
        .ok_or_else(|| {
            "下载 HLS (.m3u8) 分片串流需要本机安装 FFmpeg 以拉取并无损合并 TS/fMP4 分片（已阻止将播放列表文本假冒保存为 .mp4）".to_string()
        })?;

    let staged_part = PathBuf::from(format!("{}.hls.{run_id}.part.mp4", out_path.display()));
    let staged_sidecar = PathBuf::from(format!("{}.tp-part.json", staged_part.display()));
    let _ = core_ports::fs_persist::atomic_write_replaceable_json(
        &staged_sidecar,
        &DirectPartSidecar {
            app: "telepulse".into(),
            media_id: mid.0.clone(),
            url: url.to_string(),
            etag: None,
            last_modified: None,
            total_bytes: None,
            synced_bytes: 0,
        },
    );
    let probed_audio = probe_hls_audio_codec(url).await;
    let initial_bsf = hls_audio_bitstream_filter_for_codec(probed_audio.as_deref());

    let mut bsf_choice = initial_bsf;
    for attempt in 0..2 {
        let mut cmd = new_hidden_cmd(&ffmpeg_bin);
        // 显式映射 `0:v:0?` 与 `0:a:0?`，确保混流选中的音轨与 `probe_hls_audio_codec` 探测的 `a:0` 完全一致（修复 N08）
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-progress",
            "pipe:1",
            "-y",
            "-protocol_whitelist",
            "file,http,https,tcp,tls,crypto",
            "-i",
            url,
            "-map",
            "0:v:0?",
            "-map",
            "0:a:0?",
            "-c",
            "copy",
        ]);
        if let Some(bsf) = bsf_choice {
            cmd.args(["-bsf:a", bsf]);
        }
        cmd.args(["-movflags", "+faststart"])
            .arg(&staged_part)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 FFmpeg HLS 混流器失败: {e}"))?;
        let child_pid = child.id();
        let mut tree_guard = ChildTreeGuard::from_suspended_pid(child_pid);
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法读取 FFmpeg 进度流".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "无法读取 FFmpeg 错误流".to_string())?;

        let stderr_task = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut buf = Vec::new();
            let mut limited = stderr.take(128 * 1024);
            let _ = limited.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).trim().to_string()
        });

        let mut lines = BufReader::new(stdout).lines();
        let started = Instant::now();
        let mut last_emit = Instant::now() - Duration::from_secs(1);

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    if let Some(pid) = child_pid {
                        proc_guard::kill_process_tree(pid);
                    }
                    tree_guard.disarm();
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    let _ = tokio::fs::remove_file(&staged_sidecar).await;
                    let _ = tokio::fs::remove_file(&staged_part).await;
                    if delete_on_cancel.load(Ordering::Relaxed) {
                        return Err("已取消排队".into());
                    }
                    return Err("任务已暂停（HLS 实时混流不支持半截分片，继续时将重新完整拉流）".into());
                }
                line_res = lines.next_line() => {
                    match line_res {
                        Ok(Some(line)) => {
                            if let Some(sz_str) = line.strip_prefix("total_size=") {
                                if let Ok(sz) = sz_str.trim().parse::<u64>() {
                                    if last_emit.elapsed() >= Duration::from_millis(250) {
                                        last_emit = Instant::now();
                                        let secs = started.elapsed().as_secs_f64().max(0.05);
                                        on_progress(TransferProgress {
                                            media_id: mid.clone(),
                                            downloaded_bytes: sz,
                                            total_bytes: sz,
                                            speed_bps: (sz as f64 / secs) as u64,
                                            phase: DownloadPhase::Downloading,
                                            active_workers: 1,
                                        });
                                    }
                                }
                            }
                        }
                        Ok(None) => break,
                        Err(_) => break,
                    }
                }
            }
        }

        let status = tokio::select! {
            _ = cancel.cancelled() => {
                if let Some(pid) = child_pid {
                    proc_guard::kill_process_tree(pid);
                }
                tree_guard.disarm();
                stderr_task.abort();
                let _ = child.start_kill();
                let _ = child.wait().await;
                let _ = tokio::fs::remove_file(&staged_sidecar).await;
                let _ = tokio::fs::remove_file(&staged_part).await;
                if delete_on_cancel.load(Ordering::Relaxed) {
                    return Err("已取消排队".into());
                }
                return Err("任务已暂停（HLS 实时混流不支持半截分片，继续时将重新完整拉流）".into());
            }
            res = child.wait() => res.map_err(|e| format!("等待 FFmpeg 混流完成失败: {e}"))?,
        };
        tree_guard.disarm();
        let err_txt = stderr_task.await.unwrap_or_default();
        if status.success() {
            break;
        }
        let _ = tokio::fs::remove_file(&staged_part).await;
        // 若首次未挂 aac_adtstoasc 而实际流为裸 ADTS AAC，自动补挂重试一次
        if attempt == 0
            && bsf_choice.is_none()
            && (err_txt.contains("aac_adtstoasc") || err_txt.contains("Malformed AAC bitstream"))
        {
            bsf_choice = Some("aac_adtstoasc");
            continue;
        }
        let _ = tokio::fs::remove_file(&staged_sidecar).await;
        return Err(format!("HLS 分片拉取混流失败: {err_txt}"));
    }

    let final_size = tokio::fs::metadata(&staged_part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if final_size == 0 {
        let _ = tokio::fs::remove_file(&staged_sidecar).await;
        let _ = tokio::fs::remove_file(&staged_part).await;
        return Err("HLS 混流产物为空".into());
    }

    let final_out = core_ports::fs_persist::atomic_publish_disambiguated(&staged_part, out_path)
        .map_err(|e| {
            let _ = std::fs::remove_file(&staged_sidecar);
            let _ = std::fs::remove_file(&staged_part);
            format!("原子发布 HLS 成片失败: {e}")
        })?;
    let _ = tokio::fs::remove_file(&staged_sidecar).await;
    on_progress(TransferProgress {
        media_id: mid.clone(),
        downloaded_bytes: final_size,
        total_bytes: final_size,
        speed_bps: 0,
        phase: DownloadPhase::Completed,
        active_workers: 0,
    });
    Ok(final_out)
}

pub fn detect_direct_image_ext(url_or_name: &str) -> Option<&'static str> {
    let trimmed = url_or_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let no_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let (path_part, query_part) = no_frag
        .split_once('?')
        .map(|(p, q)| (p, Some(q)))
        .unwrap_or((no_frag, None));
    let lower_path = path_part.to_ascii_lowercase();
    for (suffix, canonical) in [
        (".jpeg", "jpg"),
        (".jpg", "jpg"),
        (".png", "png"),
        (".webp", "webp"),
        (".gif", "gif"),
        (".bmp", "bmp"),
        (".avif", "avif"),
        (".heic", "heic"),
        (".heif", "heif"),
    ] {
        if lower_path.ends_with(suffix) {
            return Some(canonical);
        }
    }
    if lower_path.contains("pbs.twimg.com/media/") {
        if let Some(q) = query_part {
            let lower_q = q.to_ascii_lowercase();
            for pair in lower_q.split('&') {
                if let Some(fmt) = pair.strip_prefix("format=") {
                    return match fmt {
                        "jpg" | "jpeg" => Some("jpg"),
                        "png" => Some("png"),
                        "webp" => Some("webp"),
                        _ => None,
                    };
                }
            }
        }
    }
    None
}

pub fn image_mime_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "heic" | "heif" => "image/heic",
        _ => "image/jpeg",
    }
}

fn is_direct_image_media_id(media_id: &str) -> bool {
    media_id.starts_with("ext:img:")
        || media_id.starts_with("ext:tgweb_img:")
        || media_id.starts_with("ext:x:img_")
        || media_id.starts_with("ext:x:img:")
}

fn detect_image_ext_from_bytes(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        Some("jpg")
    } else if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Some("png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && matches!(&bytes[8..12], b"avif" | b"avis" | b"mif1" | b"heic" | b"heix")
    {
        if matches!(&bytes[8..12], b"heic" | b"heix" | b"mif1") {
            Some("heic")
        } else {
            Some("avif")
        }
    } else {
        None
    }
}

fn derive_direct_image_title_and_ext(url: &str, ext: &str) -> (String, String) {
    let no_frag = url.split('#').next().unwrap_or(url);
    let no_q = no_frag.split('?').next().unwrap_or(no_frag);
    let leaf = no_q
        .rsplit('/')
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("image");
    let stem_raw = split_known_video_ext(leaf, ext).0.trim();
    let base_stem = if stem_raw.is_empty() {
        "image"
    } else {
        stem_raw
    };
    let clean_stem = format_title_stem_with_ellipsis(base_stem, MAX_TITLE_STEM_CHARS);
    let title = truncate_display_title(base_stem);
    let dot_ext = format!(".{}", ext.trim_start_matches('.'));
    (title, format!("{clean_stem}{dot_ext}"))
}

async fn fetch_remote_bytes_bounded(
    url: &str,
    referer: Option<&str>,
    proxy_opt: Option<&str>,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if !is_mobile_os() {
        let curl_bin = if cfg!(target_os = "windows") {
            find_in_path("curl.exe").unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\curl.exe"))
        } else {
            find_in_path("curl").unwrap_or_else(|| PathBuf::from("curl"))
        };
        if curl_bin.is_file() || !cfg!(target_os = "windows") {
            let mut cmd = new_hidden_cmd(&curl_bin);
            cmd.args([
                "-fsSL",
                "--max-time",
                "35",
                "-A",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            ]);
            if let Some(ref_url) = referer.map(str::trim).filter(|s| !s.is_empty()) {
                cmd.arg("-e").arg(ref_url);
            }
            match proxy_opt.map(str::trim) {
                Some("") => {
                    cmd.args(["--noproxy", "*"]);
                }
                Some(p) => {
                    let p_arg = p
                        .strip_prefix("socks5://")
                        .map(|r| format!("socks5h://{r}"))
                        .unwrap_or_else(|| p.to_string());
                    cmd.arg("-x").arg(p_arg);
                }
                None => {}
            }
            cmd.arg(url);
            let (status, stdout_bytes, stderr_bytes) = run_hidden_cmd_bounded(
                cmd,
                Duration::from_secs(40),
                max_bytes as u64,
                128 * 1024,
                "下载远程资源超时（40 秒）".to_string(),
            )
            .await?;
            if !status.success() {
                let err = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
                return Err(if err.is_empty() {
                    format!("请求失败 (exit={:?})", status.code())
                } else {
                    format!("请求失败: {err}")
                });
            }
            return Ok(stdout_bytes);
        }
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(40))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .map_err(|e| format!("构造 HTTP 客户端失败: {e}"))?;
    let mut req = client.get(url);
    if let Some(ref_url) = referer.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.header(reqwest::header::REFERER, ref_url);
    }
    let mut resp = req.send().await.map_err(|e| format!("请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP 状态失败: {}", resp.status()));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("读取响应流失败: {e}"))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err("远程资源大小超过限制".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn download_direct_image_to_disk<F>(
    image_url: &str,
    download_dir: &str,
    file_name: &str,
    media_id: &str,
    referer: Option<&str>,
    proxy_opt: Option<&str>,
    cancel: CancellationToken,
    on_progress: F,
) -> Result<PathBuf, String>
where
    F: Fn(TransferProgress) + Send + Sync,
{
    let mid = MediaId(media_id.to_string());
    on_progress(TransferProgress {
        media_id: mid.clone(),
        downloaded_bytes: 0,
        total_bytes: 0,
        speed_bps: 0,
        phase: DownloadPhase::Downloading,
        active_workers: 1,
    });

    let fut = fetch_remote_bytes_bounded(image_url, referer, proxy_opt, 64 * 1024 * 1024);
    let bytes = tokio::select! {
        _ = cancel.cancelled() => return Err("已取消排队".into()),
        res = fut => res?,
    };
    if bytes.is_empty() || !is_valid_image(&bytes) {
        return Err("目标地址返回的不是受支持的图片内容".into());
    }

    let inferred_ext = detect_image_ext_from_bytes(&bytes)
        .or_else(|| detect_direct_image_ext(file_name))
        .or_else(|| detect_direct_image_ext(image_url))
        .unwrap_or("jpg");
    let fallback_dot_ext = format!(".{inferred_ext}");
    let (raw_stem, parsed_ext) = split_known_video_ext(file_name.trim(), &fallback_dot_ext);
    let clean_stem = if raw_stem.trim().is_empty() {
        "image"
    } else {
        raw_stem.trim()
    };
    let dot_ext = if parsed_ext.starts_with('.') {
        parsed_ext
    } else if parsed_ext.is_empty() {
        fallback_dot_ext
    } else {
        format!(".{parsed_ext}")
    };
    let sanitized_name = crate::state::finalize_filename_component(clean_stem, &dot_ext, "image");
    let dst_path = Path::new(download_dir).join(&sanitized_name);
    let stage_tmp = core_ports::fs_persist::next_unique_tmp_path(
        &dst_path,
        &format!("tp_img_{}", &stable_hash_hex(media_id)[..8]),
    );
    {
        use tokio::io::AsyncWriteExt;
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
                .map_err(|e| format!("刷新图片临时文件失败: {e}"))?;
            file.sync_all()
                .await
                .map_err(|e| format!("同步图片临时文件失败: {e}"))?;
            Ok(())
        }
        .await;
        if let Err(err) = write_res {
            let _ = tokio::fs::remove_file(&stage_tmp).await;
            return Err(err);
        }
    }
    let published = match core_ports::fs_persist::atomic_publish_disambiguated(&stage_tmp, &dst_path)
    {
        Ok(p) => p,
        Err(e) => {
            let _ = tokio::fs::remove_file(&stage_tmp).await;
            return Err(format!("保存图片文件失败: {e}"));
        }
    };

    let total = bytes.len() as u64;
    on_progress(TransferProgress {
        media_id: mid,
        downloaded_bytes: total,
        total_bytes: total,
        speed_bps: 0,
        phase: DownloadPhase::Completed,
        active_workers: 0,
    });
    Ok(published)
}

pub async fn resolve_external_url(
    raw_input: &str,
    data_dir: &Path,
    settings: &AppSettings,
    saved_proxy: Option<&str>,
) -> Result<Vec<ResolvedExternalItem>, String> {
    let url = extract_primary_url(raw_input)
        .ok_or_else(|| "无法识别的链接，请确认以 http:// 或 https:// 开头".to_string())?;

    if let Some(ext) = detect_direct_image_ext(&url) {
        let started = Instant::now();
        let platform = classify_platform(&url);
        let (_, target_referer) = normalize_platform_target(&url, platform.id);
        let hash = stable_hash_hex(&url);
        let media_id = format!("ext:img:{}", &hash[..12]);
        let (title, file_name) = derive_direct_image_title_and_ext(&url, ext);
        let mime = image_mime_for_ext(ext);
        let msg_num = (stable_hash_u64(&media_id) & 0x7FFF_FFFF_FFFF_FFFF) as i64;
        let item = ResolvedExternalItem {
            descriptor: MediaDescriptor {
                media_id: MediaId(media_id),
                tdlib_file_id: 0,
                chat_id: 0,
                message_id: msg_num,
                title,
                source_label: format!("{} · 图片直链", platform.name),
                original_link: url.clone(),
                video: VideoStreamMeta {
                    file_name,
                    mime_type: mime.into(),
                    file_size_bytes: 0,
                    duration_secs: 0,
                    width: 0,
                    height: 0,
                    video_codec: ext.to_ascii_uppercase(),
                    audio_codec: String::new(),
                    supports_streaming: false,
                    dc_id: 0,
                },
                protection: ProtectionPolicy {
                    user_has_view_permission: true,
                    can_be_saved: true,
                    chat_has_protected_content: false,
                    is_self_destructing: false,
                },
                media_album_id: None,
                loopback_stream_url: Some(url.clone()),
            },
            thumbnail_url: Some(url.clone()),
            referer: target_referer.unwrap_or(&url).to_string(),
            is_domestic: platform.is_domestic,
        };
        diag_log::append_diag_log(
            data_dir,
            DiagLogEntry {
                id: 0,
                timestamp_ms: 0,
                action: "resolve".into(),
                engine: "direct-img".into(),
                platform: platform.name.into(),
                url,
                ok: true,
                elapsed_ms: started.elapsed().as_millis() as u64,
                proxy_used: proxy_label(
                    effective_proxy_arg(&platform, &settings.web_proxy_policy, saved_proxy)
                        .as_deref(),
                ),
                summary: "图片直链解析成功".into(),
                detail: String::new(),
            },
        );
        return Ok(vec![item]);
    }

    if is_direct_http_media_url(&url) {
        let started = Instant::now();
        let res = resolve_direct_http_media(&url).await;
        match &res {
            Ok(items) => {
                diag_log::append_diag_log(
                    data_dir,
                    DiagLogEntry {
                        id: 0,
                        timestamp_ms: 0,
                        action: "resolve".into(),
                        engine: "direct".into(),
                        platform: "直链".into(),
                        url: url.clone(),
                        ok: true,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        proxy_used: "direct".into(),
                        summary: format!("直链解析成功（{} 个媒体）", items.len()),
                        detail: String::new(),
                    },
                );
            }
            Err(e) => {
                diag_log::append_diag_log(
                    data_dir,
                    DiagLogEntry {
                        id: 0,
                        timestamp_ms: 0,
                        action: "resolve".into(),
                        engine: "direct".into(),
                        platform: "直链".into(),
                        url: url.clone(),
                        ok: false,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        proxy_used: "direct".into(),
                        summary: e.clone(),
                        detail: String::new(),
                    },
                );
            }
        }
        return res;
    }

    let platform = classify_platform(&url);
    if let Some(yt_dlp) = find_yt_dlp(data_dir, &settings.custom_yt_dlp_path) {
        return resolve_with_yt_dlp(&yt_dlp, &url, &platform, data_dir, settings, saved_proxy)
            .await;
    }

    if platform.id == "x" {
        if let Some(status_id) = extract_x_status_id(&url) {
            let proxy_opt = effective_proxy_arg(&platform, &settings.web_proxy_policy, saved_proxy);
            if let Ok(fx_items) =
                resolve_x_via_fxtwitter(status_id, &url, &platform, proxy_opt.as_deref()).await
            {
                if !fx_items.is_empty() {
                    return Ok(fx_items);
                }
            }
        }
    }

    let err = if is_mobile_os() {
        format!(
            "移动端系统沙盒暂不允许直接运行 yt-dlp 解析 {}；请直连 .mp4/.mov 直链或使用桌面端",
            platform.name
        )
    } else {
        "未检测到 yt-dlp 解析核心。请确认本机已安装 yt-dlp，或在「设置 → 账号与站点」中手动指定 yt-dlp.exe 路径。".to_string()
    };
    diag_log::append_diag_log(
        data_dir,
        DiagLogEntry {
            id: 0,
            timestamp_ms: 0,
            action: "resolve".into(),
            engine: "yt-dlp".into(),
            platform: platform.name.into(),
            url,
            ok: false,
            elapsed_ms: 0,
            proxy_used: proxy_label(effective_proxy_arg(&platform, &settings.web_proxy_policy, saved_proxy).as_deref()),
            summary: err.clone(),
            detail: "yt-dlp binary not found".into(),
        },
    );
    Err(err)
}

async fn resolve_with_yt_dlp(
    yt_dlp: &Path,
    url: &str,
    platform: &PlatformMeta,
    data_dir: &Path,
    settings: &AppSettings,
    saved_proxy: Option<&str>,
) -> Result<Vec<ResolvedExternalItem>, String> {
    let started = Instant::now();
    let (target_url, target_referer) = normalize_platform_target(url, platform.id);
    let proxy_opt = effective_proxy_arg(platform, &settings.web_proxy_policy, saved_proxy);
    let proxy_desc = proxy_label(proxy_opt.as_deref());
    let is_playlist = apply_cookies_args_sync_hint(&url.to_ascii_lowercase());
    let mut cmd = new_hidden_cmd(yt_dlp);
    cmd.env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .args([
            "--dump-json",
            "--no-warnings",
            "--skip-download",
            "--socket-timeout",
            "15",
            "-f",
            build_platform_format_selector(platform.id, &settings.web_video_quality),
        ]);

    if is_playlist {
        cmd.args(["--yes-playlist", "--playlist-end", "15", "--ignore-errors"]);
    } else {
        cmd.arg("--no-playlist");
    }

    apply_ytdlp_node_runtime_args(&mut cmd, settings);
    if let Some(ref proxy_val) = proxy_opt {
        cmd.arg("--proxy").arg(proxy_val);
    }
    if let Some(referer) = target_referer {
        cmd.args(["--referer", referer]);
    }
    let cookies_tag = apply_cookies_args(&mut cmd, settings, Some(platform.id), &target_url)?;
    cmd.arg("--").arg(&target_url);

    let (_, stdout_bytes, stderr_bytes) = match run_hidden_cmd_bounded(
        cmd,
        Duration::from_secs(45),
        12 * 1024 * 1024,
        256 * 1024,
        format!(
            "解析 {} 链接超时（45 秒），已终止后台进程，请检查代理网络或稍后重试",
            platform.name
        ),
    )
    .await
    {
        Ok(out) => out,
        Err(err) => {
            diag_log::append_diag_log(
                data_dir,
                DiagLogEntry {
                    id: 0,
                    timestamp_ms: 0,
                    action: "resolve".into(),
                    engine: "yt-dlp".into(),
                    platform: platform.name.into(),
                    url: url.to_string(),
                    ok: false,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    proxy_used: proxy_desc,
                    summary: redact_ytdlp_diag(&err, settings),
                    detail: format!("target={target_url}"),
                },
            );
            return Err(err);
        }
    };

    let stdout_txt = String::from_utf8_lossy(&stdout_bytes);
    let stderr_txt = String::from_utf8_lossy(&stderr_bytes);

    let mut resolved = Vec::new();
    for line in stdout_txt.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(item) = json_to_resolved_item(&val, url, platform) {
                resolved.push(item);
            }
        }
    }

    if resolved.is_empty() {
        if matches!(platform.id, "xiaohongshu" | "douyin") {
            if let Some(fallback_item) = resolve_domestic_html_fallback(url, platform).await {
                diag_log::append_diag_log(
                    data_dir,
                    DiagLogEntry {
                        id: 0,
                        timestamp_ms: 0,
                        action: "resolve".into(),
                        engine: "html-fallback".into(),
                        platform: platform.name.into(),
                        url: url.to_string(),
                        ok: true,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        proxy_used: proxy_desc,
                        summary: format!("{} 网页直连兜底解析成功", platform.name),
                        detail: format!("primary stderr:\n{}", redact_ytdlp_diag(&stderr_txt, settings)),
                    },
                );
                return Ok(vec![fallback_item]);
            }
        }
        if platform.id == "x" {
            if let Some(status_id) = extract_x_status_id(url) {
                if let Ok(fx_items) = resolve_x_via_fxtwitter(
                    status_id,
                    url,
                    platform,
                    proxy_opt.as_deref(),
                )
                .await
                {
                    if !fx_items.is_empty() {
                        diag_log::append_diag_log(
                            data_dir,
                            DiagLogEntry {
                                id: 0,
                                timestamp_ms: 0,
                                action: "resolve".into(),
                                engine: "fxtwitter".into(),
                                platform: platform.name.into(),
                                url: url.to_string(),
                                ok: true,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                                proxy_used: proxy_desc,
                                summary: format!("fxtwitter 兜底解析成功（{} 个视频）", fx_items.len()),
                                detail: format!("primary stderr:\n{}", redact_ytdlp_diag(&stderr_txt, settings)),
                            },
                        );
                        return Ok(fx_items);
                    }
                }
            }
        }
        let err = format_ytdlp_error(platform.name, &stderr_txt);
        diag_log::append_diag_log(
            data_dir,
            DiagLogEntry {
                id: 0,
                timestamp_ms: 0,
                action: "resolve".into(),
                engine: "yt-dlp".into(),
                platform: platform.name.into(),
                url: url.to_string(),
                ok: false,
                elapsed_ms: started.elapsed().as_millis() as u64,
                proxy_used: proxy_desc,
                summary: redact_ytdlp_diag(&err, settings),
                detail: format!(
                    "platform={} cookies={cookies_tag} quality={}\n{}",
                    platform.id,
                    settings.web_video_quality,
                    redact_ytdlp_diag(&stderr_txt, settings)
                ),
            },
        );
        return Err(err);
    }

    let titles: Vec<&str> = resolved
        .iter()
        .take(3)
        .map(|it| it.descriptor.title.as_str())
        .collect();
    diag_log::append_diag_log(
        data_dir,
        DiagLogEntry {
            id: 0,
            timestamp_ms: 0,
            action: "resolve".into(),
            engine: "yt-dlp".into(),
            platform: platform.name.into(),
            url: url.to_string(),
            ok: true,
            elapsed_ms: started.elapsed().as_millis() as u64,
            proxy_used: proxy_desc,
            summary: format!("解析成功（{} 个视频）", resolved.len()),
            detail: format!("target={target_url} titles={}", titles.join(" | ")),
        },
    );

    Ok(resolved)
}

async fn resolve_x_via_fxtwitter(
    status_id: &str,
    original_url: &str,
    platform: &PlatformMeta,
    proxy_opt: Option<&str>,
) -> Result<Vec<ResolvedExternalItem>, String> {
    let curl_bin = if cfg!(target_os = "windows") {
        find_in_path("curl.exe").unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\curl.exe"))
    } else {
        find_in_path("curl").unwrap_or_else(|| PathBuf::from("curl"))
    };
    let api_url = format!("https://api.fxtwitter.com/status/{status_id}");
    let mut cmd = new_hidden_cmd(&curl_bin);
    cmd.args(["-fsSL", "--max-time", "12", "-A", "TelePulse/2.0"]);
    match proxy_opt.map(str::trim) {
        Some("") => {
            cmd.args(["--noproxy", "*"]);
        }
        Some(p) => {
            let p_arg = p
                .strip_prefix("socks5://")
                .map(|r| format!("socks5h://{r}"))
                .unwrap_or_else(|| p.to_string());
            cmd.arg("-x").arg(p_arg);
        }
        None => {}
    }
    cmd.arg(&api_url);

    let (status, stdout_bytes, _) = run_hidden_cmd_bounded(
        cmd,
        Duration::from_secs(15),
        4 * 1024 * 1024,
        128 * 1024,
        "fxtwitter 请求超时".into(),
    )
    .await?;
    if !status.success() {
        return Err(format!("fxtwitter HTTP 状态失败: {:?}", status.code()));
    }
    let root: serde_json::Value =
        serde_json::from_slice(&stdout_bytes).map_err(|e| format!("fxtwitter JSON 失败: {e}"))?;
    let tweet = root
        .get("tweet")
        .ok_or_else(|| "fxtwitter 返回缺少 tweet".to_string())?;
    let videos = tweet
        .pointer("/media/videos")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);
    let photos = tweet
        .pointer("/media/photos")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);
    if videos.is_empty() && photos.is_empty() {
        return Err("该推文未包含视频或图片".to_string());
    }

    let screen_name = tweet
        .pointer("/author/screen_name")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("x_user");
    let raw_text = tweet
        .get("text")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("X Media");
    let base_title = truncate_display_title(raw_text);
    let source_label = format!("{} · @{screen_name}", platform.name);

    let mut items = Vec::new();
    let multi = videos.len() + photos.len() > 1;
    let mut item_index = 0usize;
    for (idx, vid) in videos.iter().enumerate() {
        let Some(mp4_url) = vid
            .get("url")
            .and_then(|x| x.as_str())
            .filter(|s| s.starts_with("https://"))
        else {
            continue;
        };
        item_index += 1;
        let media_id = format!("ext:x:{status_id}_{idx}");
        let width = vid.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let height = vid.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let duration_secs = vid
            .get("duration")
            .and_then(|x| x.as_f64())
            .map(|d| d.max(1.0).round() as u32)
            .unwrap_or(0);
        let thumbnail_url = vid
            .get("thumbnail_url")
            .and_then(|x| x.as_str())
            .filter(|s| s.starts_with("http"))
            .map(str::to_string);
        let title = if multi {
            format!("{base_title} (P{item_index})")
        } else {
            base_title.clone()
        };
        let stem = format_title_stem_with_ellipsis(&title, MAX_TITLE_STEM_CHARS);
        let msg_num = (stable_hash_u64(&media_id) & 0x7FFF_FFFF_FFFF_FFFF) as i64;
        let desc = MediaDescriptor {
            media_id: MediaId(media_id),
            tdlib_file_id: 0,
            chat_id: 0,
            message_id: msg_num,
            title,
            source_label: source_label.clone(),
            original_link: mp4_url.to_string(),
            video: VideoStreamMeta {
                file_name: format!("{stem}.mp4"),
                mime_type: "video/mp4".into(),
                file_size_bytes: 0,
                duration_secs,
                width,
                height,
                video_codec: "H.264".into(),
                audio_codec: "AAC".into(),
                supports_streaming: true,
                dc_id: 0,
            },
            protection: ProtectionPolicy {
                user_has_view_permission: true,
                can_be_saved: true,
                chat_has_protected_content: false,
                is_self_destructing: false,
            },
            media_album_id: None,
            loopback_stream_url: Some(mp4_url.to_string()),
        };
        items.push(ResolvedExternalItem {
            descriptor: desc,
            thumbnail_url,
            referer: original_url.to_string(),
            is_domestic: false,
        });
    }

    for (idx, photo) in photos.iter().enumerate() {
        let Some(img_url) = photo
            .get("url")
            .and_then(|x| x.as_str())
            .filter(|s| s.starts_with("http"))
        else {
            continue;
        };
        item_index += 1;
        let media_id = format!("ext:x:img_{status_id}_{idx}");
        let ext = detect_direct_image_ext(img_url).unwrap_or("jpg");
        let width = photo.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let height = photo.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let title = if multi {
            format!("{base_title} (P{item_index})")
        } else {
            base_title.clone()
        };
        let stem = format_title_stem_with_ellipsis(&title, MAX_TITLE_STEM_CHARS);
        let msg_num = (stable_hash_u64(&media_id) & 0x7FFF_FFFF_FFFF_FFFF) as i64;
        let desc = MediaDescriptor {
            media_id: MediaId(media_id),
            tdlib_file_id: 0,
            chat_id: 0,
            message_id: msg_num,
            title,
            source_label: source_label.clone(),
            original_link: img_url.to_string(),
            video: VideoStreamMeta {
                file_name: format!("{stem}.{ext}"),
                mime_type: image_mime_for_ext(ext).into(),
                file_size_bytes: 0,
                duration_secs: 0,
                width,
                height,
                video_codec: ext.to_ascii_uppercase(),
                audio_codec: String::new(),
                supports_streaming: false,
                dc_id: 0,
            },
            protection: ProtectionPolicy {
                user_has_view_permission: true,
                can_be_saved: true,
                chat_has_protected_content: false,
                is_self_destructing: false,
            },
            media_album_id: None,
            loopback_stream_url: Some(img_url.to_string()),
        };
        items.push(ResolvedExternalItem {
            descriptor: desc,
            thumbnail_url: Some(img_url.to_string()),
            referer: original_url.to_string(),
            is_domestic: false,
        });
    }

    if items.is_empty() {
        return Err("fxtwitter 未返回有效的视频或图片媒体".into());
    }
    Ok(items)
}

pub async fn resolve_telegram_public_web_images(
    raw_url: &str,
    saved_proxy: Option<&str>,
) -> Result<Vec<ResolvedExternalItem>, String> {
    let url = extract_primary_url(raw_url)
        .ok_or_else(|| "无效的 Telegram 公开链接".to_string())?;
    if !is_telegram_input(&url) {
        return Err("非 Telegram 链接".into());
    }
    let no_frag = url.split('#').next().unwrap_or(&url);
    let embed_url = if let Some((base, q)) = no_frag.split_once('?') {
        let filtered: Vec<&str> = q
            .split('&')
            .filter(|p| !p.is_empty() && !p.starts_with("embed="))
            .collect();
        if filtered.is_empty() {
            format!("{base}?embed=1")
        } else {
            format!("{base}?{}&embed=1", filtered.join("&"))
        }
    } else {
        format!("{no_frag}?embed=1")
    };

    let bytes = fetch_remote_bytes_bounded(&embed_url, Some(&url), saved_proxy, 4 * 1024 * 1024).await?;
    let html = String::from_utf8_lossy(&bytes);
    let mut img_urls: Vec<String> = Vec::new();
    let mut rest = html.as_ref();
    while let Some(pos) = rest.find("tgme_widget_message_photo_wrap") {
        let after = &rest[pos..];
        if let Some(bg_pos) = after.find("background-image:url('") {
            let url_start = &after[bg_pos + "background-image:url('".len()..];
            if let Some(end_q) = url_start.find('\'') {
                let candidate = url_start[..end_q].replace("&amp;", "&");
                if candidate.starts_with("http") && !img_urls.contains(&candidate) {
                    img_urls.push(candidate);
                }
            }
        }
        rest = &after["tgme_widget_message_photo_wrap".len()..];
    }
    if img_urls.is_empty() {
        return Err("公开页面未包含可解析图片".into());
    }

    let source_label = "Telegram · 公开预览".to_string();
    let mut items = Vec::with_capacity(img_urls.len());
    let multi = img_urls.len() > 1;
    for (idx, img_url) in img_urls.into_iter().enumerate() {
        let ext = detect_direct_image_ext(&img_url).unwrap_or("jpg");
        let hash = stable_hash_hex(&img_url);
        let media_id = format!("ext:tgweb_img:{}_{idx}", &hash[..10]);
        let title = if multi {
            format!("Telegram 图片 (P{})", idx + 1)
        } else {
            "Telegram 图片".to_string()
        };
        let stem = format_title_stem_with_ellipsis(&title, MAX_TITLE_STEM_CHARS);
        let msg_num = (stable_hash_u64(&media_id) & 0x7FFF_FFFF_FFFF_FFFF) as i64;
        items.push(ResolvedExternalItem {
            descriptor: MediaDescriptor {
                media_id: MediaId(media_id),
                tdlib_file_id: 0,
                chat_id: 0,
                message_id: msg_num,
                title,
                source_label: source_label.clone(),
                original_link: img_url.clone(),
                video: VideoStreamMeta {
                    file_name: format!("{stem}.{ext}"),
                    mime_type: image_mime_for_ext(ext).into(),
                    file_size_bytes: 0,
                    duration_secs: 0,
                    width: 0,
                    height: 0,
                    video_codec: ext.to_ascii_uppercase(),
                    audio_codec: String::new(),
                    supports_streaming: false,
                    dc_id: 0,
                },
                protection: ProtectionPolicy {
                    user_has_view_permission: true,
                    can_be_saved: true,
                    chat_has_protected_content: false,
                    is_self_destructing: false,
                },
                media_album_id: None,
                loopback_stream_url: Some(img_url.clone()),
            },
            thumbnail_url: Some(img_url),
            referer: url.clone(),
            is_domestic: false,
        });
    }
    Ok(items)
}

/// 免 Cookie 场景下针对小红书/抖音短链与公开页的轻量级 HTML OG/直链提取兜底
async fn resolve_domestic_html_fallback(
    url: &str,
    platform: &PlatformMeta,
) -> Option<ResolvedExternalItem> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(14))
        .user_agent("Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Mobile/15E148 Safari/604.1")
        .build()
        .ok()?;
    let resp = client.get(url).send().await.ok()?;
    let final_url = resp.url().to_string();
    let html = resp.text().await.ok()?;

    let video_url = extract_between(&html, r#"name="og:video" content=""#, "\"")
        .or_else(|| extract_between(&html, r#"property="og:video" content=""#, "\""))
        .or_else(|| extract_between(&html, r#""masterUrl":""#, "\""))
        .map(|s| s.replace("\\u002F", "/").replace("&amp;", "&"))
        .filter(|s| s.starts_with("http"))?;

    let raw_title = extract_between(&html, r#"name="og:title" content=""#, "\"")
        .or_else(|| extract_between(&html, r#"property="og:title" content=""#, "\""))
        .or_else(|| extract_between(&html, "<title>", "</title>"))
        .unwrap_or_else(|| format!("{} 视频", platform.name));
    let clean_title = raw_title
        .trim_end_matches(" - 小红书")
        .trim_end_matches(" - 抖音")
        .trim()
        .to_string();
    let thumb_url = extract_between(&html, r#"name="og:image" content=""#, "\"")
        .or_else(|| extract_between(&html, r#"property="og:image" content=""#, "\""))
        .map(|s| s.replace("\\u002F", "/").replace("&amp;", "&"))
        .filter(|s| s.starts_with("http"));

    let short_id = &stable_hash_hex(&final_url)[..12];
    let stem = ffi_bridge::format_title_stem_with_ellipsis(
        if clean_title.is_empty() { "video" } else { &clean_title },
        ffi_bridge::MAX_TITLE_STEM_CHARS,
    );
    Some(ResolvedExternalItem {
        thumbnail_url: thumb_url,
        referer: final_url,
        is_domestic: true,
        descriptor: MediaDescriptor {
            media_id: MediaId(format!("direct:{short_id}")),
            tdlib_file_id: 0,
            chat_id: 0,
            message_id: 0,
            title: if clean_title.is_empty() {
                format!("{} 原画视频", platform.name)
            } else {
                clean_title
            },
            source_label: format!("{} · 免登录直提", platform.name),
            original_link: video_url,
            video: core_ports::VideoStreamMeta {
                file_name: format!("{stem}.mp4"),
                mime_type: "video/mp4".into(),
                file_size_bytes: 0,
                duration_secs: 0,
                width: 0,
                height: 0,
                video_codec: String::new(),
                audio_codec: String::new(),
                supports_streaming: true,
                dc_id: 0,
            },
            protection: core_ports::ProtectionPolicy {
                user_has_view_permission: true,
                can_be_saved: true,
                chat_has_protected_content: false,
                is_self_destructing: false,
            },
            media_album_id: None,
            loopback_stream_url: None,
        },
    })
}

fn extract_between(haystack: &str, prefix: &str, suffix: &str) -> Option<String> {
    let start = haystack.find(prefix)? + prefix.len();
    let rest = &haystack[start..];
    let end = rest.find(suffix)?;
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

/// 提取可用于程序内 HTTP 206 边下边播的外站/公开 Telegram 渐进媒体流元数据
pub async fn extract_playable_stream(
    raw_input: &str,
    data_dir: &Path,
    settings: &AppSettings,
    saved_proxy: Option<&str>,
) -> Result<crate::local_media::RemoteProxyEntry, String> {
    let started = Instant::now();
    let url = extract_primary_url(raw_input)
        .ok_or_else(|| "无法识别的视频链接，无法启动边下边播".to_string())?;
    if let Some(ext) = detect_direct_image_ext(&url) {
        let platform = classify_platform(&url);
        let (_, target_referer) = normalize_platform_target(&url, platform.id);
        let proxy_used = effective_proxy_arg(&platform, &settings.web_proxy_policy, saved_proxy)
            .filter(|s| !s.trim().is_empty());
        return Ok(crate::local_media::RemoteProxyEntry {
            url: url.clone(),
            referer: target_referer.unwrap_or(&url).to_string(),
            user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36".into(),
            proxy_url: proxy_used,
            content_length: None,
            mime_type: image_mime_for_ext(ext).into(),
        });
    }
    if is_direct_http_media_url(&url) {
        let content_length = probe_http_head_size_reqwest(&url).await;
        let path_only = url.split(['?', '#']).next().unwrap_or(&url);
        let (_, ext) = split_known_video_ext(path_only, ".mp4");
        let mime_type = match ext.as_str() {
            ".webm" => "video/webm".into(),
            ".mkv" => "video/x-matroska".into(),
            ".mov" => "video/quicktime".into(),
            _ => "video/mp4".into(),
        };
        return Ok(crate::local_media::RemoteProxyEntry {
            url: url.clone(),
            referer: url,
            user_agent: "Mozilla/5.0".into(),
            proxy_url: None,
            content_length,
            mime_type,
        });
    }
    let platform = classify_platform(&url);
    let (target_url, target_referer) = normalize_platform_target(&url, platform.id);
    let proxy_used = effective_proxy_arg(&platform, &settings.web_proxy_policy, saved_proxy)
        .filter(|s| !s.trim().is_empty());
    let proxy_desc = proxy_label(proxy_used.as_deref());
    let yt_dlp = find_yt_dlp(data_dir, &settings.custom_yt_dlp_path).ok_or_else(|| {
        "未检测到 yt-dlp 解析核心，无法提取在线流地址".to_string()
    })?;

    let mut cmd = new_hidden_cmd(&yt_dlp);
    cmd.env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .args([
            "--dump-single-json",
            "--no-warnings",
            "--no-playlist",
            "--socket-timeout",
            "15",
            "-f",
            "b[protocol^=http][ext=mp4][acodec!=none][vcodec!=none]/b[protocol^=http][acodec!=none][vcodec!=none]/b[ext=mp4]/b",
        ]);

    apply_ytdlp_node_runtime_args(&mut cmd, settings);
    if let Some(ref p) = proxy_used {
        cmd.arg("--proxy").arg(p);
    } else if platform.is_domestic {
        cmd.arg("--proxy").arg("");
    }
    if let Some(referer) = target_referer {
        cmd.args(["--referer", referer]);
    }
    let cookies_tag = apply_cookies_args(&mut cmd, settings, Some(platform.id), &target_url)?;
    cmd.arg("--").arg(&target_url);

    let (status, stdout_bytes, stderr_bytes) = run_hidden_cmd_bounded(
        cmd,
        Duration::from_secs(30),
        8 * 1024 * 1024,
        256 * 1024,
        "提取流地址超时（30秒），已终止解析进程".to_string(),
    )
    .await?;

    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes);
        let err = format_ytdlp_error(platform.name, &stderr);
        diag_log::append_diag_log(
            data_dir,
            DiagLogEntry {
                id: 0,
                timestamp_ms: 0,
                action: "stream_probe".into(),
                engine: "yt-dlp".into(),
                platform: platform.name.into(),
                url: url.clone(),
                ok: false,
                elapsed_ms: started.elapsed().as_millis() as u64,
                proxy_used: proxy_desc,
                summary: redact_ytdlp_diag(&err, settings),
                detail: format!(
                    "platform={} cookies={cookies_tag}\n{}",
                    platform.id,
                    redact_ytdlp_diag(&stderr, settings)
                ),
            },
        );
        return Err(err);
    }

    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let json_line = stdout
        .lines()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or_else(|| "未返回有效的视频流元数据".to_string())?;
    let v: serde_json::Value =
        serde_json::from_str(json_line).map_err(|e| format!("解析流 JSON 失败: {e}"))?;

    let mut chosen_url = v
        .get("url")
        .and_then(|x| x.as_str())
        .filter(|s| s.starts_with("http"))
        .map(str::to_string);
    let mut chosen_headers = v.get("http_headers");
    let mut content_length = v
        .get("filesize")
        .or_else(|| v.get("filesize_approx"))
        .and_then(|x| x.as_u64())
        .filter(|&n| n > 0);
    let mut ext = v
        .get("ext")
        .and_then(|x| x.as_str())
        .unwrap_or("mp4")
        .to_string();

    if chosen_url.is_none() {
        if let Some(fmts) = v.get("formats").and_then(|x| x.as_array()) {
            if let Some(best) = fmts.iter().rev().find(|f| {
                let u = f.get("url").and_then(|x| x.as_str()).unwrap_or("");
                let vc = f.get("vcodec").and_then(|x| x.as_str()).unwrap_or("none");
                let ac = f.get("acodec").and_then(|x| x.as_str()).unwrap_or("none");
                u.starts_with("http") && !u.contains(".m3u8") && vc != "none" && ac != "none"
            }) {
                chosen_url = best.get("url").and_then(|x| x.as_str()).map(str::to_string);
                if best.get("http_headers").is_some() {
                    chosen_headers = best.get("http_headers");
                }
                if let Some(sz) = best.get("filesize").and_then(|x| x.as_u64()) {
                    content_length = Some(sz);
                }
                if let Some(e) = best.get("ext").and_then(|x| x.as_str()) {
                    ext = e.to_string();
                }
            }
        }
    }

    let stream_url = chosen_url.ok_or_else(|| {
        format!(
            "{} 当前仅提供了音视频分离 DASH/HLS 分片流，请点击「下载」合并为本地 MP4 后边下边播/剪辑",
            platform.name
        )
    })?;

    let referer = chosen_headers
        .and_then(|h| h.get("Referer"))
        .and_then(|x| x.as_str())
        .or(target_referer)
        .unwrap_or(&url)
        .to_string();
    let user_agent = chosen_headers
        .and_then(|h| h.get("User-Agent"))
        .and_then(|x| x.as_str())
        .unwrap_or("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .to_string();

    if content_length.is_none() {
        content_length = probe_remote_content_length(
            &stream_url,
            &referer,
            &user_agent,
            proxy_used.as_deref(),
        )
        .await;
    }

    let mime_type = match ext.to_ascii_lowercase().as_str() {
        "webm" => "video/webm".into(),
        "mkv" => "video/x-matroska".into(),
        "mov" => "video/quicktime".into(),
        _ => "video/mp4".into(),
    };

    Ok(crate::local_media::RemoteProxyEntry {
        url: stream_url,
        referer,
        user_agent,
        proxy_url: proxy_used,
        content_length,
        mime_type,
    })
}

async fn probe_remote_content_length(
    stream_url: &str,
    referer: &str,
    user_agent: &str,
    proxy_url: Option<&str>,
) -> Option<u64> {
    if !is_safe_http_url(stream_url) {
        return None;
    }
    let mut cmd = new_hidden_cmd("curl.exe");
    cmd.args(["-sI", "-L", "--max-time", "6", "-r", "0-0", "-A", user_agent]);
    if !referer.trim().is_empty() && is_safe_http_url(referer) {
        cmd.arg("-e").arg(referer.trim());
    }
    if let Some(p) = proxy_url {
        let trimmed = p.trim();
        if !trimmed.is_empty() && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
            let p_arg = trimmed
                .strip_prefix("socks5://")
                .map(|r| format!("socks5h://{r}"))
                .unwrap_or_else(|| trimmed.to_string());
            cmd.arg("-x").arg(p_arg);
        }
    }
    cmd.arg("--").arg(stream_url);
    let (_, stdout, _) = run_hidden_cmd_bounded(
        cmd,
        Duration::from_secs(8),
        64 * 1024,
        16 * 1024,
        "curl probe timeout".into(),
    )
    .await
    .ok()?;
    let hdr = String::from_utf8_lossy(&stdout);
    let mut total_from_len: Option<u64> = None;
    for line in hdr.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("content-range:") {
            if let Some((_, tot_s)) = rest.split_once('/') {
                if let Ok(tot) = tot_s.trim().parse::<u64>() {
                    if tot > 0 {
                        return Some(tot);
                    }
                }
            }
        }
        if let Some(rest) = lower.strip_prefix("content-length:") {
            if let Ok(len) = rest.trim().parse::<u64>() {
                if len > 1 {
                    total_from_len = Some(len);
                }
            }
        }
    }
    total_from_len
}

fn truncate_display_title(raw_title: &str) -> String {
    if raw_title.chars().count() > MAX_DISPLAY_TITLE_CHARS {
        let cut: String = raw_title.chars().take(MAX_DISPLAY_TITLE_CHARS).collect();
        format!(
            "{}…",
            cut.trim_end_matches(|c: char| c.is_whitespace() || c == '.' || c == '…')
        )
    } else {
        raw_title.to_string()
    }
}

fn json_to_resolved_item(
    v: &serde_json::Value,
    fallback_url: &str,
    platform: &PlatformMeta,
) -> Option<ResolvedExternalItem> {
    let raw_id = v
        .get("id")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(sanitize_id_token)
        .unwrap_or_else(|| stable_hash_hex(fallback_url)[..12].to_string());
    let media_id = format!("ext:{}:{raw_id}", platform.id);

    let webpage_url = v
        .get("webpage_url")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("original_url").and_then(|x| x.as_str()))
        .unwrap_or(fallback_url)
        .to_string();

    let raw_title = v
        .get("title")
        .or_else(|| v.get("fulltitle"))
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("未命名视频");
    let title = truncate_display_title(raw_title);

    let uploader = v
        .get("uploader")
        .or_else(|| v.get("channel"))
        .or_else(|| v.get("creator"))
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let source_label = match uploader {
        Some(ref up) => format!("{} · {}", platform.name, up),
        None => platform.name.to_string(),
    };

    let duration_secs = v
        .get("duration")
        .and_then(|x| x.as_f64())
        .map(|d| d.max(1.0).round() as u32)
        .unwrap_or(0);

    let (width, height, vcodec, acodec, size_bytes) = extract_format_metrics(v);

    let stem = format_title_stem_with_ellipsis(&title, MAX_TITLE_STEM_CHARS);
    let file_name = format!("{stem}.mp4");

    let thumbnail_url = v
        .get("thumbnail")
        .and_then(|x| x.as_str())
        .filter(|s| s.starts_with("http"))
        .map(str::to_string)
        .or_else(|| {
            v.get("thumbnails")
                .and_then(|arr| arr.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .rev()
                        .find_map(|item| item.get("url").and_then(|u| u.as_str()))
                })
                .filter(|s| s.starts_with("http"))
                .map(str::to_string)
        });

    let direct_stream = v
        .get("url")
        .and_then(|x| x.as_str())
        .filter(|u| u.starts_with("http") && !u.contains(".m3u8") && !u.contains(".mpd"))
        .map(str::to_string);

    let msg_num = (stable_hash_u64(&media_id) & 0x7FFF_FFFF_FFFF_FFFF) as i64;
    let desc = MediaDescriptor {
        media_id: MediaId(media_id),
        tdlib_file_id: 0,
        chat_id: 0,
        message_id: msg_num,
        title,
        source_label,
        original_link: webpage_url.clone(),
        video: VideoStreamMeta {
            file_name,
            mime_type: "video/mp4".into(),
            file_size_bytes: size_bytes,
            duration_secs,
            width,
            height,
            video_codec: vcodec,
            audio_codec: acodec,
            supports_streaming: direct_stream.is_some(),
            dc_id: 0,
        },
        protection: ProtectionPolicy {
            user_has_view_permission: true,
            can_be_saved: true,
            chat_has_protected_content: false,
            is_self_destructing: false,
        },
        media_album_id: None,
        loopback_stream_url: direct_stream,
    };

    Some(ResolvedExternalItem {
        descriptor: desc,
        thumbnail_url,
        referer: webpage_url,
        is_domestic: platform.is_domestic,
    })
}

fn extract_format_metrics(v: &serde_json::Value) -> (u32, u32, String, String, u64) {
    let mut width = v.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let mut height = v.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let mut vcodec = v
        .get("vcodec")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let mut acodec = v
        .get("acodec")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let mut size_bytes = v
        .get("filesize")
        .or_else(|| v.get("filesize_approx"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);

    if let Some(req) = v.get("requested_formats").and_then(|x| x.as_array()) {
        let mut sum = 0u64;
        for fmt in req {
            if width == 0 {
                width = fmt.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            }
            if height == 0 {
                height = fmt.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            }
            if let Some(vc) = fmt.get("vcodec").and_then(|x| x.as_str()) {
                if vc != "none" && !vc.is_empty() && (vcodec.is_empty() || vcodec == "none") {
                    vcodec = vc.to_string();
                }
            }
            if let Some(ac) = fmt.get("acodec").and_then(|x| x.as_str()) {
                if ac != "none" && !ac.is_empty() && (acodec.is_empty() || acodec == "none") {
                    acodec = ac.to_string();
                }
            }
            sum += fmt
                .get("filesize")
                .or_else(|| fmt.get("filesize_approx"))
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
        }
        if sum > 0 {
            size_bytes = sum;
        }
    }

    if (width == 0 || height == 0) && v.get("formats").and_then(|x| x.as_array()).is_some() {
        if let Some(formats) = v.get("formats").and_then(|x| x.as_array()) {
            for fmt in formats.iter().rev() {
                let fw = fmt.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                let fh = fmt.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                if fw > 0 && fh > 0 {
                    width = fw;
                    height = fh;
                    break;
                }
            }
        }
    }

    let clean_vcodec = clean_codec_label(&vcodec, "H.264");
    let clean_acodec = clean_codec_label(&acodec, "AAC");
    (
        if width > 0 { width } else { 1920 },
        if height > 0 { height } else { 1080 },
        clean_vcodec,
        clean_acodec,
        size_bytes,
    )
}

fn clean_codec_label(raw: &str, fallback: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "none" {
        return fallback.to_string();
    }
    if lower.starts_with("avc1") || lower.contains("h264") {
        "H.264".into()
    } else if lower.starts_with("hev1") || lower.starts_with("hvc1") || lower.contains("hevc") {
        "HEVC".into()
    } else if lower.starts_with("av01") {
        "AV1".into()
    } else if lower.starts_with("vp09") || lower.starts_with("vp9") {
        "VP9".into()
    } else if lower.starts_with("mp4a") {
        "AAC".into()
    } else if lower.contains("opus") {
        "Opus".into()
    } else {
        raw.split('.').next().unwrap_or(raw).to_ascii_uppercase()
    }
}

pub async fn download_remote_thumbnail(
    thumb_url: &str,
    referer: &str,
    is_domestic: bool,
    proxy_policy: &str,
    saved_proxy: Option<&str>,
) -> Option<Vec<u8>> {
    const MAX_THUMB_BYTES: usize = 5 * 1024 * 1024;
    if !is_safe_http_url(thumb_url) {
        return None;
    }
    let curl = find_in_path("curl.exe")
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\curl.exe"));
    let mut cmd = new_hidden_cmd(&curl);
    cmd.args([
        "--silent",
        "--show-error",
        "--location",
        "--max-time",
        "12",
        "--max-filesize",
        "5242880",
        "--user-agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36",
    ]);
    if !referer.trim().is_empty() && is_safe_http_url(referer) {
        cmd.arg("--referer").arg(referer.trim());
    }
    let meta = PlatformMeta {
        id: "thumb",
        name: "thumb",
        is_domestic,
    };
    if let Some(proxy_val) = effective_proxy_arg(&meta, proxy_policy, saved_proxy) {
        if proxy_val.is_empty() {
            cmd.args(["--noproxy", "*"]);
        } else if !proxy_val.chars().any(|c| c.is_control() || c.is_whitespace()) {
            cmd.arg("--proxy").arg(proxy_val);
        }
    }
    cmd.arg("--").arg(thumb_url);

    if let Ok((status, stdout, _)) = run_hidden_cmd_bounded(
        cmd,
        Duration::from_secs(14),
        (MAX_THUMB_BYTES + 1) as u64,
        16 * 1024,
        "thumb curl timeout".into(),
    )
    .await
    {
        if status.success()
            && stdout.len() >= 12
            && stdout.len() <= MAX_THUMB_BYTES
            && is_valid_image(&stdout)
        {
            return Some(stdout);
        }
    }
    // 移动端无 curl.exe 时使用纯 Rust reqwest 流式限制体积拉取缩略图（严禁无界 resp.bytes().await，修复 P2-04）
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .build()
        .ok()?;
    let mut req = client.get(thumb_url);
    if !referer.trim().is_empty() && is_safe_http_url(referer) {
        req = req.header("Referer", referer.trim());
    }
    let mut resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if let Some(cl) = resp.content_length() {
        if cl > MAX_THUMB_BYTES as u64 {
            return None;
        }
    }
    let mut buf = Vec::with_capacity(64 * 1024);
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len().saturating_add(chunk.len()) > MAX_THUMB_BYTES {
                    return None;
                }
                buf.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return None,
        }
    }
    if buf.len() >= 12 && is_valid_image(&buf) {
        Some(buf)
    } else {
        None
    }
}

fn is_valid_image(bytes: &[u8]) -> bool {
    detect_image_ext_from_bytes(bytes).is_some()
}

const STAGE_OWNER_MARKER_FILE: &str = ".tp-stage-owner.json";
const STAGE_OWNER_APP: &str = "telepulse-stage";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct YtdlpStageOwnerMarker {
    app: String,
    media_id: String,
    owner_token: String,
}

struct OwnedYtdlpStageDir {
    dir: PathBuf,
    media_id: String,
    owner_token: String,
}

impl OwnedYtdlpStageDir {
    async fn remove_if_owned(&self) {
        let verified = read_verified_stage_owner(&self.dir, &self.media_id)
            .is_some_and(|m| m.owner_token == self.owner_token);
        if verified {
            let _ = tokio::fs::remove_dir_all(&self.dir).await;
        }
    }
}

fn read_verified_stage_owner(dir: &Path, media_id: &str) -> Option<YtdlpStageOwnerMarker> {
    let dir_meta = std::fs::symlink_metadata(dir).ok()?;
    if !dir_meta.file_type().is_dir() {
        return None;
    }
    let marker_path = dir.join(STAGE_OWNER_MARKER_FILE);
    let file_meta = std::fs::symlink_metadata(&marker_path).ok()?;
    if !file_meta.file_type().is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(&marker_path).ok()?;
    let marker: YtdlpStageOwnerMarker = serde_json::from_str(&raw).ok()?;
    if marker.app == STAGE_OWNER_APP
        && marker.media_id == media_id
        && !marker.owner_token.trim().is_empty()
    {
        Some(marker)
    } else {
        None
    }
}

fn find_verified_owned_stage_dir(
    download_dir: &Path,
    media_id: &str,
    short_tag: &str,
) -> Option<PathBuf> {
    let prefix = format!(".tp-stage-{short_tag}");
    let rd = std::fs::read_dir(download_dir).ok()?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with(&prefix) {
            continue;
        }
        let path = entry.path();
        if read_verified_stage_owner(&path, media_id).is_some() {
            return Some(path);
        }
    }
    None
}

fn has_owned_ytdlp_stage_dir(download_dir: &Path, media_id: &str, short_tag: &str) -> bool {
    find_verified_owned_stage_dir(download_dir, media_id, short_tag).is_some()
}

/// 排他创建（或接管同 `media_id` 已核验归属标记的暂停目录）专属 `yt-dlp` 暂存目录（修复 P1 #4 / P1-12）：
/// - 对未持有有效 `.tp-stage-owner.json` 的同名/同前缀既有目录永不复用、永不写入、永不删除；
/// - 创建采用操作系统排他 `create_dir`，并强制校验 `.tp-stage-owner.json` 原子写盘成功。
fn acquire_owned_ytdlp_stage_dir(
    download_dir: &Path,
    media_id: &str,
    short_tag: &str,
    run_id: u64,
) -> Result<OwnedYtdlpStageDir, String> {
    static STAGE_TOKEN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = STAGE_TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let owner_token = format!("tpstage_{pid}_{run_id}_{seq}_{nanos:x}");
    let marker = YtdlpStageOwnerMarker {
        app: STAGE_OWNER_APP.to_string(),
        media_id: media_id.to_string(),
        owner_token: owner_token.clone(),
    };

    if let Some(existing_dir) = find_verified_owned_stage_dir(download_dir, media_id, short_tag) {
        let marker_path = existing_dir.join(STAGE_OWNER_MARKER_FILE);
        core_ports::fs_persist::atomic_write_replaceable_json(&marker_path, &marker)
            .map_err(|e| format!("更新专属暂存目录归属凭据失败: {e}"))?;
        return Ok(OwnedYtdlpStageDir {
            dir: existing_dir,
            media_id: media_id.to_string(),
            owner_token,
        });
    }

    for attempt in 0..64u32 {
        let dir_name = if attempt == 0 {
            format!(".tp-stage-{short_tag}-{pid}-{run_id}")
        } else {
            format!(".tp-stage-{short_tag}-{pid}-{run_id}-{attempt}-{seq}")
        };
        let candidate = download_dir.join(dir_name);
        match std::fs::create_dir(&candidate) {
            Ok(()) => {
                let marker_path = candidate.join(STAGE_OWNER_MARKER_FILE);
                if let Err(e) =
                    core_ports::fs_persist::atomic_write_replaceable_json(&marker_path, &marker)
                {
                    let _ = std::fs::remove_dir(&candidate);
                    return Err(format!("写入 yt-dlp 专属暂存目录归属标记失败: {e}"));
                }
                return Ok(OwnedYtdlpStageDir {
                    dir: candidate,
                    media_id: media_id.to_string(),
                    owner_token,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!("排他创建 yt-dlp 专属暂存目录失败: {e}"));
            }
        }
    }

    Err("排他创建 yt-dlp 专属暂存目录重试次数耗尽".into())
}

fn resolve_staged_ytdlp_output(
    stage_dir: &Path,
    explicit: Option<PathBuf>,
    stem: &str,
) -> Result<PathBuf, String> {
    let canon_stage = std::fs::canonicalize(stage_dir)
        .map_err(|e| format!("无法访问 yt-dlp 专属暂存目录: {e}"))?;
    let is_valid_staged = |p: &Path| -> Option<PathBuf> {
        if !p.is_file() {
            return None;
        }
        let fname = p.file_name()?.to_string_lossy();
        if fname == STAGE_OWNER_MARKER_FILE {
            return None;
        }
        let canon = std::fs::canonicalize(p).ok()?;
        canon.starts_with(&canon_stage).then_some(canon)
    };

    if let Some(p) = explicit {
        let resolved = if p.is_absolute() {
            p
        } else {
            stage_dir.join(p)
        };
        if let Some(valid) = is_valid_staged(&resolved) {
            return Ok(valid);
        }
    }

    for ext in ["mp4", "m4a", "mp3", "mkv", "webm", "mov", "opus", "ogg", "flac", "wav"] {
        let candidate = stage_dir.join(format!("{stem}.{ext}"));
        if let Some(valid) = is_valid_staged(&candidate) {
            return Ok(valid);
        }
    }

    let mut best: Option<(u64, PathBuf)> = None;
    if let Ok(rd) = std::fs::read_dir(stage_dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            if name == STAGE_OWNER_MARKER_FILE
                || lower.ends_with(".part")
                || lower.ends_with(".ytdl")
                || lower.ends_with(".tmp")
                || lower.ends_with(".temp")
                || lower.contains(".part-")
                || lower.contains(".tp_tmp_")
            {
                continue;
            }
            let p = entry.path();
            if let Some(valid) = is_valid_staged(&p) {
                let len = std::fs::metadata(&valid).map(|m| m.len()).unwrap_or(0);
                if len > 0 && best.as_ref().map(|(l, _)| len > *l).unwrap_or(true) {
                    best = Some((len, valid));
                }
            }
        }
    }

    best.map(|(_, p)| p)
        .ok_or_else(|| "yt-dlp 执行完成，但未在专属隔离目录内找到可发布的成片文件".into())
}

/// 严格按归属旁车清理本任务产生的临时分片与专属 `yt-dlp` 暂存目录（彻底修复 P1 #4 / P1-09 / P1-12）：
/// - 仅删除配有合法 `.tp-part.json` 且 `media_id` 精确匹配的直链/HLS 分片；
/// - 仅删除配有合法 `.tp-stage-owner.json`（真实目录非符号链接）且 `media_id` 精确匹配的专属 `.tp-stage-*` 暂存子目录；
/// - 共享下载目录中任何无归属旁车的第三方 `.part` / `.ytdl` / 同前缀目录永不触碰！
async fn purge_owned_partials(download_dir: &str, media_id: &str) {
    let Ok(mut rd) = tokio::fs::read_dir(download_dir).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();

        if name.ends_with(".tp-part.json") {
            purge_single_part_sidecar(Path::new(download_dir), &path, &name, media_id).await;
            continue;
        }

        if name.starts_with(".tp-stage-") {
            let is_real_dir = tokio::fs::symlink_metadata(&path)
                .await
                .map(|m| m.file_type().is_dir())
                .unwrap_or(false);
            if !is_real_dir {
                continue;
            }
            let owner_file = path.join(STAGE_OWNER_MARKER_FILE);
            let is_real_file = tokio::fs::symlink_metadata(&owner_file)
                .await
                .map(|m| m.file_type().is_file())
                .unwrap_or(false);
            if !is_real_file {
                continue;
            }
            let parsed_owner = tokio::fs::read_to_string(&owner_file)
                .await
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
            if let Some(v) = parsed_owner {
                let app_str = v.get("app").and_then(|a| a.as_str()).unwrap_or("");
                let mid_match = v.get("media_id").and_then(|m| m.as_str()) == Some(media_id);
                let has_token = v
                    .get("owner_token")
                    .and_then(|t| t.as_str())
                    .is_some_and(|t| !t.trim().is_empty());

                if mid_match && app_str == STAGE_OWNER_APP && has_token {
                    let _ = tokio::fs::remove_dir_all(&path).await;
                } else if mid_match && app_str == "telepulse" {
                    // 历史仅含 "telepulse"（无 owner_token）的旧目录：绝不递归 remove_dir_all，
                    // 仅清理精确匹配本 media_id 的 .tp-part.json + 成对分片与旧标记，再用非递归 remove_dir 删除空目录（修复 R6 #4）。
                    if let Ok(mut sub_rd) = tokio::fs::read_dir(&path).await {
                        while let Ok(Some(sub_entry)) = sub_rd.next_entry().await {
                            let sub_name = sub_entry.file_name().to_string_lossy().to_string();
                            if sub_name.ends_with(".tp-part.json") {
                                purge_single_part_sidecar(
                                    &path,
                                    &sub_entry.path(),
                                    &sub_name,
                                    media_id,
                                )
                                .await;
                            }
                        }
                    }
                    let _ = tokio::fs::remove_file(&owner_file).await;
                    let _ = tokio::fs::remove_dir(&path).await;
                }
            }
        }
    }
}

async fn purge_single_part_sidecar(
    parent_dir: &Path,
    sidecar_path: &Path,
    sidecar_name: &str,
    media_id: &str,
) {
    let owned = tokio::fs::read_to_string(sidecar_path)
        .await
        .ok()
        .and_then(|s| serde_json::from_str::<DirectPartSidecar>(&s).ok())
        .map(|sc| (sc.app == "telepulse" || sc.app == "telepulse-direct") && sc.media_id == media_id)
        .unwrap_or(false);
    if owned {
        let _ = tokio::fs::remove_file(sidecar_path).await;
        if let Some(part_name) = sidecar_name.strip_suffix(".tp-part.json") {
            let _ = tokio::fs::remove_file(parent_dir.join(part_name)).await;
        }
    }
}

fn stage_dir_has_partials(stage_dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(stage_dir) else {
        return false;
    };
    rd.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_string();
        name.ends_with(".part") || name.ends_with(".ytdl") || name.contains(".part-")
    })
}

async fn purge_stage_partials_only(stage_dir: &Path) {
    let Ok(mut rd) = tokio::fs::read_dir(stage_dir).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".part") || name.ends_with(".ytdl") || name.contains(".part-") {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

fn is_stale_partial_http_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("http error 403")
        || lower.contains("403: forbidden")
        || lower.contains("http error 416")
        || lower.contains("range not satisfiable")
}

fn format_ytdlp_error(platform_name: &str, stderr: &str) -> String {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("could not copy chrome cookie database")
        || lower.contains("could not decrypt")
        || lower.contains("dpapi")
    {
        return "读取浏览器 Cookies 失败（Chrome / Edge 运行中会锁定 Cookie 库）。请改用「Firefox Cookies」或导出 `cookies.txt` 文件。".into();
    }
    if lower.contains("fresh cookies")
        || lower.contains("login")
        || lower.contains("sign in")
        || lower.contains("requires authentication")
        || lower.contains("cookie")
    {
        return format!(
            "{platform_name} 要求登录后才能解析此视频。请在「设置 → 账号与多平台」配置 Firefox Cookies 或 `cookies.txt` 后重试。"
        );
    }
    if lower.contains("proxy")
        || lower.contains("unable to connect")
        || lower.contains("timed out")
        || lower.contains("ssl")
        || lower.contains("getaddrinfo")
    {
        return format!(
            "连接 {platform_name} 网络失败。海外平台请在「网络与代理」开启本机代理，国内平台请保持「智能分流（国内直连）」。"
        );
    }
    if lower.contains("unsupported url") {
        if platform_name == "快手" {
            return "yt-dlp 官方核心暂未内置快手提取器（快手网页端启用了滑块验证保护），当前暂不支持直接解析快手链接。".into();
        }
        return format!("暂未从该 {platform_name} 链接中识别到视频资源，请确认粘贴的是具体视频页链接。");
    }
    if platform_name == "小红书"
        && (lower.contains("no video formats found") || lower.contains("unable to extract"))
    {
        return "该小红书链接未检测到视频流（可能是纯图文笔记，或分享链接缺少有效的 xsec_token 参数；请从客户端重新复制「视频笔记」分享链接，必要时配置 Cookies）。".into();
    }
    if platform_name == "X" && lower.contains("no video could be found") {
        return "该 X (Twitter) 推文中未包含视频资源（纯文字或纯图片推文）。".into();
    }
    if lower.contains("drm protected") || lower.contains("known to use drm") {
        return format!(
            "{platform_name} 该视频已启用 DRM 数字版权加密保护（仅提供加密流），无法直接解密下载。"
        );
    }
    if lower.contains("http error 403") || lower.contains("403: forbidden") {
        return format!(
            "{platform_name} 媒体流访问被拒绝 (HTTP 403)。请升级 yt-dlp（含 yt-dlp-ejs 组件）或配置浏览器 Cookies / cookies.txt 后重试。"
        );
    }
    let last_line = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("未知解析错误");
    format!("{platform_name} 解析失败: {last_line}")
}

fn sanitize_id_token(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .take(40)
        .collect();
    if s.is_empty() {
        "video".into()
    } else {
        s
    }
}

fn stable_hash_u64(input: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in input.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h & 0x7FFF_FFFF_FFFF_FFFF
}

fn stable_hash_hex(input: &str) -> String {
    format!("{:016x}", stable_hash_u64(input))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_domestic_and_overseas_platforms() {
        let b = classify_platform("https://www.bilibili.com/video/BV1xx411c7mD");
        assert_eq!(b.id, "bilibili");
        assert!(b.is_domestic);

        let d = classify_platform("https://v.douyin.com/iY9xAbC/");
        assert_eq!(d.id, "douyin");
        assert!(d.is_domestic);

        let xhs = classify_platform("https://www.xiaohongshu.com/explore/65a123");
        assert_eq!(xhs.id, "xiaohongshu");
        assert!(xhs.is_domestic);

        let ks = classify_platform("https://v.kuaishou.com/xyz123");
        assert_eq!(ks.id, "kuaishou");
        assert!(ks.is_domestic);

        let wb = classify_platform("https://weibo.com/123456/N12345");
        assert_eq!(wb.id, "weibo");
        assert!(wb.is_domestic);

        let xg = classify_platform("https://www.ixigua.com/7123456789");
        assert_eq!(xg.id, "ixigua");
        assert!(xg.is_domestic);

        let ac = classify_platform("https://www.acfun.cn/v/ac12345");
        assert_eq!(ac.id, "acfun");
        assert!(ac.is_domestic);

        let yt = classify_platform("https://youtu.be/dQw4w9WgXcQ");
        assert_eq!(yt.id, "youtube");
        assert!(!yt.is_domestic);

        let x = classify_platform("https://x.com/elonmusk/status/123456");
        assert_eq!(x.id, "x");
        assert!(!x.is_domestic);

        let tt = classify_platform("https://www.tiktok.com/@user/video/123");
        assert_eq!(tt.id, "tiktok");
        assert!(!tt.is_domestic);

        let ig = classify_platform("https://www.instagram.com/reel/C12345/");
        assert_eq!(ig.id, "instagram");
        assert!(!ig.is_domestic);

        let rd = classify_platform("https://v.redd.it/abcdef");
        assert_eq!(rd.id, "reddit");
        assert!(!rd.is_domestic);

        let tw = classify_platform("https://clips.twitch.tv/FunClip");
        assert_eq!(tw.id, "twitch");
        assert!(!tw.is_domestic);

        let vm = classify_platform("https://vimeo.com/76979871");
        assert_eq!(vm.id, "vimeo");
        assert!(!vm.is_domestic);

        let fb = classify_platform("https://fb.watch/abc123/");
        assert_eq!(fb.id, "facebook");
        assert!(!fb.is_domestic);

        let web = classify_platform("https://example.org/watch/123");
        assert_eq!(web.id, "web");
        assert!(!web.is_domestic);
    }

    #[test]
    fn extracts_urls_from_chinese_share_copy() {
        let dy = "7.15 复制打开抖音，看看【某创作者的作品】 https://v.douyin.com/iY9xAbC/ 复制此链接，打开Dou音搜索！";
        assert_eq!(
            extract_primary_url(dy).as_deref(),
            Some("https://v.douyin.com/iY9xAbC/")
        );

        let xhs = "小红书好看视频分享 http://xhslink.com/a/K9xYz8，快来看看！";
        assert_eq!(
            extract_primary_url(xhs).as_deref(),
            Some("http://xhslink.com/a/K9xYz8")
        );

        let bare = "bilibili.com/video/BV1xx411c7mD";
        assert_eq!(
            extract_primary_url(bare).as_deref(),
            Some("https://bilibili.com/video/BV1xx411c7mD")
        );

        assert!(is_telegram_input("https://t.me/Telegram/441"));
        assert!(!is_telegram_input("https://www.youtube.com/watch?v=dQw4w9WgXcQ"));
    }

    #[test]
    fn routes_proxy_smartly_by_region() {
        let bili = classify_platform("https://www.bilibili.com/video/BV1xx411c7mD");
        let yt = classify_platform("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        let proxy = Some("socks5://127.0.0.1:7897");

        assert_eq!(
            effective_proxy_arg(&bili, "auto", proxy).as_deref(),
            Some("")
        );
        assert_eq!(
            effective_proxy_arg(&yt, "auto", proxy).as_deref(),
            proxy
        );
        assert_eq!(
            effective_proxy_arg(&bili, "always", proxy).as_deref(),
            proxy
        );
        assert_eq!(
            effective_proxy_arg(&yt, "direct", proxy).as_deref(),
            Some("")
        );
    }

    #[test]
    fn parses_ytdlp_progress_template_lines() {
        assert_eq!(
            parse_ytdlp_progress_line("TELEPULSE|1048576|10485760|NA|2097152.5|downloading"),
            Some((1_048_576, 10_485_760, 2_097_152))
        );
        assert_eq!(
            parse_ytdlp_progress_line("TELEPULSE|524288|NA|5242880|102400|downloading"),
            Some((524_288, 5_242_880, 102_400))
        );
        assert_eq!(parse_ytdlp_progress_line("something else"), None);
    }

    #[test]
    fn http_206_resume_validator_requires_strong_etag_and_rejects_wrong_offset_or_size() {
        // 1) Valid 206 resume at exact offset 1024 with matching total & strong ETag -> Some(2048)
        assert_eq!(
            validate_http_206_resume(
                reqwest::StatusCode::PARTIAL_CONTENT,
                Some("bytes 1024-2047/2048"),
                Some("\"v1\""),
                1024,
                Some(2048),
                Some("\"v1\""),
            ),
            Some(2048)
        );

        // 2) No strong ETag (or weak ETag W/"v1") -> MUST reject 206 and re-download (P1-13: no Last-Modified-only resume!)
        assert_eq!(
            validate_http_206_resume(
                reqwest::StatusCode::PARTIAL_CONTENT,
                Some("bytes 1024-2047/2048"),
                None,
                1024,
                Some(2048),
                None,
            ),
            None
        );
        assert_eq!(
            validate_http_206_resume(
                reqwest::StatusCode::PARTIAL_CONTENT,
                Some("bytes 1024-2047/2048"),
                Some("W/\"v1\""),
                1024,
                Some(2048),
                Some("W/\"v1\""),
            ),
            None
        );
        // Sidecar had ETag "v1" but 206 omitted ETag -> MUST reject
        assert_eq!(
            validate_http_206_resume(
                reqwest::StatusCode::PARTIAL_CONTENT,
                Some("bytes 1024-2047/2048"),
                None,
                1024,
                Some(2048),
                Some("\"v1\""),
            ),
            None
        );

        // 3) Server ignores requested start offset and sends bytes 0-2047/2048 -> None
        assert_eq!(
            validate_http_206_resume(
                reqwest::StatusCode::PARTIAL_CONTENT,
                Some("bytes 0-2047/2048"),
                Some("\"v1\""),
                1024,
                Some(2048),
                Some("\"v1\""),
            ),
            None
        );

        // 4) Remote file updated (total changed or ETag changed) -> None
        assert_eq!(
            validate_http_206_resume(
                reqwest::StatusCode::PARTIAL_CONTENT,
                Some("bytes 1024-4095/4096"),
                Some("\"v1\""),
                1024,
                Some(2048),
                Some("\"v1\""),
            ),
            None
        );
        assert_eq!(
            validate_http_206_resume(
                reqwest::StatusCode::PARTIAL_CONTENT,
                Some("bytes 1024-2047/2048"),
                Some("\"v2\""),
                1024,
                Some(2048),
                Some("\"v1\""),
            ),
            None
        );
    }

    #[tokio::test]
    async fn find_owned_direct_part_uses_synced_bytes_and_cleans_unresumable_stale_parts() {
        let dir = std::env::temp_dir().join(format!("tp_mp_direct_part_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out_path = dir.join("clip.mp4");
        let url = "https://cdn.example.com/clip.mp4";
        let mid = "direct:testpart";

        // Stale unresumable part (Last-Modified only, no strong ETag) -> must be cleaned up automatically
        let stale_part = dir.join("clip.mp4.gen1.part");
        let stale_sc = dir.join("clip.mp4.gen1.part.tp-part.json");
        std::fs::write(&stale_part, vec![1u8; 4096]).unwrap();
        std::fs::write(
            &stale_sc,
            serde_json::to_string(&DirectPartSidecar {
                app: "telepulse".into(),
                media_id: mid.into(),
                url: url.into(),
                etag: None,
                last_modified: Some("Wed, 01 Dec 2026 08:00:00 GMT".into()),
                total_bytes: Some(8192),
                synced_bytes: 4096,
            })
            .unwrap(),
        )
        .unwrap();

        // Resumable part with strong ETag where file has 3000 bytes on disk but only 2048 were flushed+synced
        let good_part = dir.join("clip.mp4.gen2.part");
        let good_sc = dir.join("clip.mp4.gen2.part.tp-part.json");
        std::fs::write(&good_part, vec![2u8; 3000]).unwrap();
        std::fs::write(
            &good_sc,
            serde_json::to_string(&DirectPartSidecar {
                app: "telepulse".into(),
                media_id: mid.into(),
                url: url.into(),
                etag: Some("\"strong-v1\"".into()),
                last_modified: None,
                total_bytes: Some(8192),
                synced_bytes: 2048,
            })
            .unwrap(),
        )
        .unwrap();

        let found = find_owned_direct_part(&out_path, mid, url)
            .await
            .expect("should pick strong-ETag synced part");
        assert_eq!(found.0, good_part);
        assert_eq!(found.3, 2048, "resume offset MUST clamp to synced_bytes, not raw 3000 file length");
        assert!(!stale_part.exists(), "unresumable no-ETag part must be auto-cleaned");
        assert!(!stale_sc.exists(), "unresumable sidecar must be auto-cleaned");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hls_bitstream_filter_only_applies_to_aac_and_skips_ac3() {
        assert_eq!(
            hls_audio_bitstream_filter_for_codec(Some("aac")),
            Some("aac_adtstoasc")
        );
        assert_eq!(
            hls_audio_bitstream_filter_for_codec(Some("AAC")),
            Some("aac_adtstoasc")
        );
        assert_eq!(hls_audio_bitstream_filter_for_codec(Some("ac3")), None);
        assert_eq!(hls_audio_bitstream_filter_for_codec(Some("eac3")), None);
        assert_eq!(hls_audio_bitstream_filter_for_codec(Some("mp3")), None);
        assert_eq!(hls_audio_bitstream_filter_for_codec(None), None);
    }

    #[tokio::test]
    async fn direct_resolution_maps_hls_and_clamps_oss_quality_to_1080p() {
        let items = resolve_direct_http_media_with_caps(
            "https://cdn.example.com/live/master_playlist.m3u8?token=abc",
            true,
        )
        .await
        .unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].descriptor.media_id.0.starts_with("hls:"));
        assert_eq!(items[0].descriptor.video.file_name, "master_playlist.mp4");
        assert!(!items[0].descriptor.video.supports_streaming);

        let no_ffmpeg_err = resolve_direct_http_media_with_caps(
            "https://cdn.example.com/live/master_playlist.m3u8",
            false,
        )
        .await
        .unwrap_err();
        assert!(no_ffmpeg_err.contains("FFmpeg"));

        assert_eq!(clamp_oss_quality("2160"), "1080");
        assert_eq!(clamp_oss_quality("audio"), "1080");
        assert_eq!(clamp_oss_quality("best"), "1080");
        assert_eq!(clamp_oss_quality("720"), "720");
        assert!(build_format_selector("2160").contains("height<=1080"));
    }

    #[tokio::test]
    async fn ytdlp_exclusive_stage_dir_never_reuses_or_deletes_preexisting_directory() {
        let dir = std::env::temp_dir().join(format!("tp_mp_stage_excl_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let media_id = "ext:youtube:stage_test_01";
        let short_tag = &stable_hash_hex(media_id)[..6];
        let pid = std::process::id();

        // Pre-existing user directories with matching names (no telepulse-stage owner marker!)
        let preexisting_legacy = dir.join(format!(".tp-stage-{short_tag}"));
        let preexisting_exact = dir.join(format!(".tp-stage-{short_tag}-{pid}-7"));
        std::fs::create_dir_all(&preexisting_legacy).unwrap();
        std::fs::create_dir_all(&preexisting_exact).unwrap();
        let precious_a = preexisting_legacy.join("user_notes.txt");
        let precious_b = preexisting_exact.join("backup.bin");
        std::fs::write(&precious_a, b"KEEP_ME_A").unwrap();
        std::fs::write(&precious_b, b"KEEP_ME_B").unwrap();

        let owned = acquire_owned_ytdlp_stage_dir(&dir, media_id, short_tag, 7)
            .expect("must exclusively allocate fresh stage dir bypassing preexisting ones");
        assert_ne!(owned.dir, preexisting_legacy);
        assert_ne!(owned.dir, preexisting_exact);
        assert!(owned.dir.join(STAGE_OWNER_MARKER_FILE).is_file());

        // Simulate yt-dlp relative output inside owned.dir -> resolve -> atomic publish -> verified cleanup
        let staged_video = owned.dir.join("my_clip.mp4");
        std::fs::write(&staged_video, b"REAL_VIDEO_PAYLOAD").unwrap();
        let located = resolve_staged_ytdlp_output(&owned.dir, None, "my_clip").unwrap();
        assert_eq!(
            std::fs::canonicalize(&located).unwrap(),
            std::fs::canonicalize(&staged_video).unwrap()
        );

        owned.remove_if_owned().await;
        assert!(!owned.dir.exists(), "verified owned stage dir should be removed on completion");
        assert_eq!(std::fs::read(&precious_a).unwrap(), b"KEEP_ME_A");
        assert_eq!(std::fs::read(&precious_b).unwrap(), b"KEEP_ME_B");

        // Verify token mismatch prevents deletion on remove_if_owned
        let owned2 = acquire_owned_ytdlp_stage_dir(&dir, media_id, short_tag, 8).unwrap();
        let tampered_marker = YtdlpStageOwnerMarker {
            app: STAGE_OWNER_APP.into(),
            media_id: media_id.into(),
            owner_token: "other_run_token".into(),
        };
        core_ports::fs_persist::atomic_write_replaceable_json(
            &owned2.dir.join(STAGE_OWNER_MARKER_FILE),
            &tampered_marker,
        )
        .unwrap();
        owned2.remove_if_owned().await;
        assert!(
            owned2.dir.exists(),
            "remove_if_owned MUST NOT delete a dir whose owner_token no longer matches"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn purge_owned_partials_preserves_third_party_files_and_only_cleans_verified_owned() {
        let dir = std::env::temp_dir().join(format!("tp_mp_purge_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 第三方浏览器或独立 yt-dlp 在同目录产生的同名无旁车分片：绝对不可删（P1-12）
        let third_party_part = dir.join("movie.mp4.part");
        let third_party_ytdl = dir.join("movie.mp4.ytdl");
        std::fs::write(&third_party_part, b"THIRD_PARTY_BROWSER_PART").unwrap();
        std::fs::write(&third_party_ytdl, b"THIRD_PARTY_YTDL").unwrap();

        // 另一条 TelePulse 任务的归属分片：不可删
        let other_owned_part = dir.join("movie.mp4.gen1.part");
        let other_owned_sc = dir.join("movie.mp4.gen1.part.tp-part.json");
        std::fs::write(&other_owned_part, b"OTHER_TASK").unwrap();
        std::fs::write(
            &other_owned_sc,
            r#"{"app":"telepulse","media_id":"direct:other","url":"https://a/b.mp4"}"#,
        )
        .unwrap();

        // 本任务自己的归属分片与专属 yt-dlp 暂存目录：应被精确清理
        let my_part = dir.join("movie.mp4.gen2.part");
        let my_sc = dir.join("movie.mp4.gen2.part.tp-part.json");
        std::fs::write(&my_part, b"MY_TASK_PART").unwrap();
        std::fs::write(
            &my_sc,
            r#"{"app":"telepulse","media_id":"direct:mine","url":"https://a/c.mp4"}"#,
        )
        .unwrap();
        let my_stage = dir.join(".tp-stage-abcdef");
        std::fs::create_dir_all(&my_stage).unwrap();
        std::fs::write(
            my_stage.join(".tp-stage-owner.json"),
            r#"{"app":"telepulse-stage","media_id":"direct:mine","owner_token":"tok1"}"#,
        )
        .unwrap();
        std::fs::write(my_stage.join("frag.part"), b"FRAG").unwrap();

        purge_owned_partials(&dir.to_string_lossy(), "direct:mine").await;

        assert!(third_party_part.exists(), "third-party .part MUST survive!");
        assert!(third_party_ytdl.exists(), "third-party .ytdl MUST survive!");
        assert!(other_owned_part.exists(), "other task .part MUST survive!");
        assert!(other_owned_sc.exists(), "other task sidecar MUST survive!");
        assert!(!my_part.exists(), "owned .part should be removed");
        assert!(!my_sc.exists(), "owned sidecar should be removed");
        assert!(!my_stage.exists(), "owned yt-dlp stage dir should be removed");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn dynamic_permit_pool_waits_for_drain_on_shrink_and_media_locks_prune_to_zero() {
        // 1. 验证下调并发上限后在途任务未降至新限额前不会放行新任务（共用 core_bus::DynamicPermitPool，修复 P2 #3）
        let pool = Arc::new(DynamicPermitPool::new(3, 1, 8));
        let p1 = pool.acquire().await;
        let p2 = pool.acquire().await;
        let p3 = pool.acquire().await;

        pool.set_limit(1);
        // 释放 1 个（仍有 2 个在途 > 1），新申请必须继续等待
        drop(p1);
        assert!(
            tokio::time::timeout(Duration::from_millis(40), pool.acquire())
                .await
                .is_err(),
            "new task must stay blocked while 2 > 1 remain active"
        );
        // 再释放 1 个（仍有 1 个在途 == 1），新申请仍须等待
        drop(p2);
        assert!(
            tokio::time::timeout(Duration::from_millis(40), pool.acquire())
                .await
                .is_err(),
            "new task must stay blocked while 1 == 1 remains active"
        );
        // 释放最后一个（0 < 1），新申请立即获批
        drop(p3);
        let p4 = tokio::time::timeout(Duration::from_millis(200), pool.acquire())
            .await
            .unwrap();
        drop(p4);

        // 2. 验证预登记立即取消不会留下残留且大量不同 media_id 的锁表最终归零（P1-09 + 新 P2）
        let mgr = ExternalDownloadManager::default();
        let pre = mgr.pre_register_run("direct:cancel_now");
        mgr.cancel("direct:cancel_now");
        assert!(pre.cancel.is_cancelled());
        assert!(pre.delete_on_cancel.load(Ordering::Relaxed));

        let dir = std::env::temp_dir().join(format!("tp_mp_prune_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let settings = AppSettings::default();
        let err = mgr
            .download_external_video(
                "direct:cancel_now",
                "https://cdn.example.com/a.mp4",
                &dir.to_string_lossy(),
                "a.mp4",
                &dir,
                &settings,
                None,
                None,
                Some(pre),
                |_| {},
            )
            .await;
        assert!(err.is_err());

        // 模拟 30 个不同 media_id 获取并释放每媒体锁（验证无多余强引用泄漏，锁表严格回到 0）
        for i in 0..30 {
            let mid = format!("direct:item_{i}");
            struct TestPrune {
                map: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
                media_id: String,
                arc: Arc<tokio::sync::Mutex<()>>,
            }
            impl Drop for TestPrune {
                fn drop(&mut self) {
                    if let Ok(mut g) = self.map.lock() {
                        let same = g
                            .get(&self.media_id)
                            .is_some_and(|e| Arc::ptr_eq(e, &self.arc));
                        if same && Arc::strong_count(&self.arc) == 2 && self.arc.try_lock().is_ok()
                        {
                            g.remove(&self.media_id);
                        }
                    }
                }
            }
            let guard = TestPrune {
                map: Arc::clone(&mgr.media_locks),
                media_id: mid.clone(),
                arc: {
                    let mut locks = mgr.media_locks.lock().unwrap();
                    locks
                        .entry(mid)
                        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                        .clone()
                },
            };
            let _lk = guard.arc.lock().await;
            drop(_lk);
            drop(guard);
        }
        assert_eq!(mgr.media_locks.lock().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn audio_ext_and_non_recursive_legacy_stage_cleanup() {
        assert!(is_direct_audio_extension(".m4a"));
        assert!(is_direct_audio_extension(".opus"));
        assert!(!is_direct_audio_extension(".mp4"));

        let dir = std::env::temp_dir().join(format!("tp_legacy_stage_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Legacy stage dir (app = "telepulse", NO owner_token) containing both an owned part AND a foreign file:
        // purge_owned_partials MUST remove the owned part + sidecar + marker, yet preserve the foreign file! (R6 #4)
        let legacy_stage = dir.join(".tp-stage-legacydir");
        std::fs::create_dir_all(&legacy_stage).unwrap();
        std::fs::write(
            legacy_stage.join(STAGE_OWNER_MARKER_FILE),
            serde_json::json!({
                "app": "telepulse",
                "media_id": "direct:leg1"
            })
            .to_string(),
        )
        .unwrap();
        let part_file = legacy_stage.join("track.mp4.part");
        let sidecar_file = legacy_stage.join("track.mp4.part.tp-part.json");
        let foreign_file = legacy_stage.join("precious_user_file.txt");
        std::fs::write(&part_file, b"PART").unwrap();
        std::fs::write(
            &sidecar_file,
            serde_json::to_string(&DirectPartSidecar {
                app: "telepulse".into(),
                media_id: "direct:leg1".into(),
                url: "https://cdn.example.com/track.mp4".into(),
                etag: None,
                last_modified: None,
                total_bytes: None,
                synced_bytes: 0,
            })
            .unwrap(),
        )
        .unwrap();
        std::fs::write(&foreign_file, b"KEEP_ME").unwrap();

        purge_owned_partials(&dir.to_string_lossy(), "direct:leg1").await;
        assert!(!part_file.exists());
        assert!(!sidecar_file.exists());
        assert!(!legacy_stage.join(STAGE_OWNER_MARKER_FILE).exists());
        assert!(
            foreign_file.exists(),
            "legacy telepulse stage cleanup MUST NEVER remove foreign files"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn youtube_format_selector_and_403_error_message() {
        assert_eq!(
            build_platform_format_selector("youtube", "2160"),
            "bv*[height<=1080]+ba/b[height<=1080]/bv*[width<=1080][height<=1920]+ba/b[width<=1080][height<=1920]/b[height<=?1080][width<=?1920]"
        );
        assert_eq!(
            build_platform_format_selector("youtube", "720"),
            "bv*[height<=720]+ba/b[height<=720]/bv*[width<=720][height<=1280]+ba/b[width<=720][height<=1280]/b[height<=?720][width<=?1280]"
        );
        assert_eq!(
            build_platform_format_selector("bilibili", "1080"),
            "bv*[height<=1080][ext=mp4]+ba[ext=m4a]/bv*[height<=1080]+ba/b[height<=1080]/bv*[width<=1080][height<=1920]+ba/b[width<=1080][height<=1920]/b[height<=?1080][width<=?1920]"
        );
        for (plat, q) in [("youtube", "2160"), ("bilibili", "1080"), ("vimeo", "1080")] {
            let sel = build_platform_format_selector(plat, q);
            assert!(
                !sel.ends_with("/b") && !sel.contains("/b/") && !sel.contains("[protocol=https]/"),
                "selector for {plat}/{q} must not contain unrestricted fallback: {sel}"
            );
        }
        assert!(is_stale_partial_http_error(
            "ERROR: unable to download video data: HTTP Error 403: Forbidden"
        ));
        let msg = format_ytdlp_error(
            "YouTube",
            "ERROR: unable to download video data: HTTP Error 403: Forbidden",
        );
        assert!(msg.contains("HTTP 403"));
        assert!(msg.contains("yt-dlp-ejs"));

        assert_eq!(
            normalize_platform_target("https://vimeo.com/76979871#at=0", "vimeo"),
            (
                "https://player.vimeo.com/video/76979871".to_string(),
                Some("https://vimeo.com/")
            )
        );
        assert_eq!(
            normalize_platform_target("https://vimeo.com/76979871/abcd1234", "vimeo"),
            (
                "https://player.vimeo.com/video/76979871?h=abcd1234".to_string(),
                Some("https://vimeo.com/")
            )
        );
        assert_eq!(
            extract_x_status_id("https://x.com/RobertKennedyJr/status/1724884212803834154?s=20"),
            Some("1724884212803834154")
        );
        assert_eq!(
            classify_platform("https://video.twimg.com/amplify_video/1724/vid/avc1/1280x720/x.mp4").id,
            "x"
        );
        assert!(format_ytdlp_error("快手", "ERROR: Unsupported URL").contains("滑块验证"));
        assert!(format_ytdlp_error("小红书", "ERROR: No video formats found!").contains("xsec_token"));
        assert!(format_ytdlp_error("X", "ERROR: No video could be found in this tweet").contains("未包含视频资源"));
        assert!(build_platform_format_selector("vimeo", "1080").starts_with("b[protocol=https][height<=1080]"));
        assert!(format_ytdlp_error("Vimeo", "ERROR: This format is DRM protected").contains("DRM"));
    }

    #[test]
    fn detects_direct_image_urls_and_twimg_media() {
        assert_eq!(
            detect_direct_image_ext("https://example.com/assets/photo.png?width=1200#top"),
            Some("png")
        );
        assert_eq!(
            detect_direct_image_ext("https://pbs.twimg.com/media/GhTest?format=webp&name=large"),
            Some("webp")
        );
        assert_eq!(
            detect_direct_image_ext("https://www.youtube.com/watch?v=T5gJPXweuYo"),
            None
        );
        assert!(is_valid_image(b"GIF89a\x01\x00\x01\x00"));
        assert!(is_valid_image(b"\x00\x00\x00\x1cftypavif\x00\x00"));
    }

    #[test]
    fn sanitizes_browser_profile_names_and_isolates_per_platform_cookies() {
        assert_eq!(sanitize_browser_profile_name("Default").as_deref(), Some("Default"));
        assert_eq!(sanitize_browser_profile_name("Profile 1").as_deref(), Some("Profile 1"));
        assert_eq!(sanitize_browser_profile_name("--exec=calc"), None);
        assert_eq!(sanitize_browser_profile_name("Default::container+keyring"), None);
        assert_eq!(sanitize_browser_profile_name("../etc/passwd"), None);

        let dir = std::env::temp_dir().join(format!("tp_oss_mp_cookies_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bili_cookie = dir.join("bilibili.txt");
        std::fs::write(&bili_cookie, "# Netscape HTTP Cookie File\n").unwrap();

        let mut settings = AppSettings {
            web_cookies_browser: "firefox".into(),
            web_cookies_profile: "Profile 2".into(),
            ..AppSettings::default()
        };
        settings
            .web_platform_cookies
            .insert("bilibili".into(), bili_cookie.to_string_lossy().to_string());

        let (fb, vb, tb) = resolve_cookies_cli_pair(&settings, Some("bilibili"))
            .unwrap()
            .unwrap();
        assert_eq!(fb, "--cookies");
        assert_eq!(vb, bili_cookie.to_string_lossy());
        assert_eq!(tb, "platform-file");

        let missing_cookie = dir.join("deleted_douyin.txt");
        settings
            .web_platform_cookies
            .insert("DouYin".into(), missing_cookie.to_string_lossy().to_string());
        assert!(resolve_cookies_cli_pair(&settings, Some("douyin")).is_err());

        settings
            .web_platform_cookies
            .insert("BILIBILI".into(), bili_cookie.with_file_name("other.txt").to_string_lossy().to_string());
        assert!(resolve_cookies_cli_pair(&settings, Some("bilibili")).is_err());
        settings
            .web_platform_cookies
            .insert("BILIBILI".into(), bili_cookie.to_string_lossy().to_string());
        assert!(resolve_cookies_cli_pair(&settings, Some("bilibili")).is_err());
        settings.web_platform_cookies.remove("BILIBILI");

        settings
            .web_platform_cookies
            .insert("web".into(), bili_cookie.to_string_lossy().to_string());
        settings
            .web_platform_cookies
            .insert("direct".into(), bili_cookie.to_string_lossy().to_string());
        settings
            .web_platform_cookies
            .insert("local".into(), bili_cookie.to_string_lossy().to_string());
        assert!(resolve_cookies_cli_pair(&settings, Some("web")).unwrap().is_none());
        assert!(resolve_cookies_cli_pair(&settings, Some("direct")).unwrap().is_none());
        assert!(resolve_cookies_cli_pair(&settings, Some("local")).unwrap().is_none());
        settings.web_platform_cookies.remove("web");
        settings.web_platform_cookies.remove("direct");
        settings.web_platform_cookies.remove("local");

        let leading_nl = format!("\n{}", bili_cookie.to_string_lossy());
        let trailing_tab = format!("{}\t", bili_cookie.to_string_lossy());
        for bad_path in [
            "relative.txt",
            "-cookies.txt",
            "C:\\bad\0cookie.txt",
            "C:\\bad\ncookie.txt",
            leading_nl.as_str(),
            trailing_tab.as_str(),
        ] {
            assert!(validate_cookie_file_path(bad_path).is_err(), "must reject {bad_path:?}");
        }

        settings.web_platform_cookies.remove("DouYin");
        settings.web_platform_cookies.insert("douyin".into(), "   ".into());
        let blank_err = resolve_cookies_cli_pair(&settings, Some("douyin")).unwrap_err();
        assert!(blank_err.contains("空白"), "expected blank-override error, got: {blank_err}");
        settings.web_platform_cookies.remove("douyin");

        for bad_prof in ["\tProfile 1", "Profile 1\n", "Profile\x001"] {
            assert_eq!(sanitize_browser_profile_name(bad_prof), None);
            settings.web_cookies_profile = bad_prof.into();
            assert!(resolve_cookies_cli_pair(&settings, Some("youtube")).is_err());
        }
        settings.web_cookies_profile = "Profile 2".into();

        let raw_diag = format!(
            "cookies={} profile=firefox:Profile 2 token=abc123",
            bili_cookie.to_string_lossy()
        );
        let redacted = redact_ytdlp_diag(&raw_diag, &settings);
        assert!(!redacted.contains(&*bili_cookie.to_string_lossy()));
        assert!(!redacted.contains("Profile 2"));
        assert!(redacted.contains("[REDACTED_COOKIE_FILE]"));
        assert!(redacted.contains("firefox:[REDACTED_PROFILE]"));

        let (fy, vy, ty) = resolve_cookies_cli_pair(&settings, Some("youtube"))
            .unwrap()
            .unwrap();
        assert_eq!(fy, "--cookies-from-browser");
        assert_eq!(vy, "firefox:Profile 2");
        assert_eq!(ty, "browser-profile");

        assert!(resolve_cookies_cli_pair(&settings, Some("web")).unwrap().is_none());
        assert!(resolve_cookies_cli_pair(&settings, Some("direct")).unwrap().is_none());
        assert!(resolve_cookies_cli_pair(&settings, Some("local")).unwrap().is_none());
        assert!(resolve_cookies_cli_pair(&settings, None).unwrap().is_none());

        settings.web_cookies_profile = "Default::container+keyring".into();
        assert!(resolve_cookies_cli_pair(&settings, Some("youtube")).is_err());

        settings.web_cookies_profile = String::new();
        let (fb2, vb2, tb2) = resolve_cookies_cli_pair(&settings, Some("youtube"))
            .unwrap()
            .unwrap();
        assert_eq!(fb2, "--cookies-from-browser");
        assert_eq!(vb2, "firefox");
        assert_eq!(tb2, "browser");

        assert_eq!(classify_platform("https://kick.com/streamer").id, "kick");
        assert_eq!(classify_platform("https://www.tumblr.com/blog/123").id, "tumblr");
        assert_eq!(classify_platform("https://instagr.am/p/Abc123").id, "instagram");
        assert_eq!(
            extract_primary_url("live.bilibili.com/12345").as_deref(),
            Some("https://live.bilibili.com/12345")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
