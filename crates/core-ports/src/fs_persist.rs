//! 统一本地文件原子替换、不覆盖成品发布与可恢复双份 JSON 账本持久化策略。
//!
//! 将原本散落在授权、设置、剪辑导出、MTProto 与 HTTP 下载模块的平台底层替换原语收敛为三类明确语义：
//! 1. **可替换设置 (`atomic_write_replaceable_json`)**：写入唯一临时文件并 `sync_all` 后原子替换目标。
//! 2. **禁止覆盖成品 (`atomic_publish_no_clobber` / `atomic_publish_disambiguated`)**：绝不覆盖已存在的同名文件，并发冲突时自动追加序号消歧。
//! 3. **需保留有效备份 (`atomic_write_ledger_json` / `load_ledger_json`)**：仅将已验证可读的上一版轮转为 `.bak`，损坏的主文件绝不污染有效备份；仅剩损坏备份时明确报错而非回退为首次启动 `None`。

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(1);

/// 操作系统句柄级独占文件锁（Windows `LockFileEx` / Unix `flock`）。
///
/// 锁生命周期严格绑定到打开的文件句柄，进程异常崩溃或被强杀时由内核自动释放，
/// 绝不删除 `.lock` 路径、绝不凭陈旧超时强抢慢写进程的锁（修复 P2-01 / P1-05）。
pub struct FileLockGuard {
    file: std::fs::File,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            #[repr(C)]
            struct Overlapped {
                internal: usize,
                internal_high: usize,
                offset: u32,
                offset_high: u32,
                h_event: *mut std::ffi::c_void,
            }
            #[link(name = "Kernel32")]
            extern "system" {
                fn UnlockFileEx(
                    h_file: *mut std::ffi::c_void,
                    reserved: u32,
                    len_low: u32,
                    len_high: u32,
                    overlapped: *mut Overlapped,
                ) -> i32;
            }
            let mut ov = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: std::ptr::null_mut(),
            };
            unsafe {
                let _ = UnlockFileEx(self.file.as_raw_handle(), 0, u32::MAX, u32::MAX, &mut ov);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            const LOCK_UN: i32 = 8;
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            unsafe {
                let _ = flock(self.file.as_raw_fd(), LOCK_UN);
            }
        }
    }
}

/// 获取指定锁文件的跨进程/跨实例独占 OS 文件锁，在 `timeout` 内自旋退避等待。
pub fn lock_file_exclusive(lock_path: &Path, timeout: Duration) -> Result<FileLockGuard, String> {
    if let Some(parent) = lock_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建锁目录失败: {e}"))?;
        }
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|e| format!("打开锁文件 {} 失败: {e}", lock_path.display()))?;

    let deadline = Instant::now() + timeout;
    loop {
        match try_flock_file(&file) {
            Ok(true) => return Ok(FileLockGuard { file }),
            Ok(false) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "等待 OS 文件锁 {} 超时（{:?}）",
                        lock_path.display(),
                        timeout
                    ));
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            Err(e) => {
                return Err(format!("获取 OS 文件锁 {} 失败: {e}", lock_path.display()));
            }
        }
    }
}

/// 非阻塞尝试获取 OS 独占文件锁：若当前正被其他活跃进程/任务持有则返回 `Ok(None)`，绝不阻塞等待。
pub fn try_lock_file_exclusive(lock_path: &Path) -> Result<Option<FileLockGuard>, String> {
    if let Some(parent) = lock_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建锁目录失败: {e}"))?;
        }
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|e| format!("打开锁文件 {} 失败: {e}", lock_path.display()))?;

    match try_flock_file(&file) {
        Ok(true) => Ok(Some(FileLockGuard { file })),
        Ok(false) => Ok(None),
        Err(e) => Err(format!("尝试获取 OS 文件锁 {} 失败: {e}", lock_path.display())),
    }
}

fn try_flock_file(file: &std::fs::File) -> std::io::Result<bool> {
    #[cfg(windows)]
    let lock_res: std::io::Result<()> = {
        use std::os::windows::io::AsRawHandle;
        const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
        const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
        #[repr(C)]
        struct Overlapped {
            internal: usize,
            internal_high: usize,
            offset: u32,
            offset_high: u32,
            h_event: *mut std::ffi::c_void,
        }
        #[link(name = "Kernel32")]
        extern "system" {
            fn LockFileEx(
                h_file: *mut std::ffi::c_void,
                flags: u32,
                reserved: u32,
                len_low: u32,
                len_high: u32,
                overlapped: *mut Overlapped,
            ) -> i32;
        }
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: std::ptr::null_mut(),
        };
        let ok = unsafe {
            LockFileEx(
                file.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                u32::MAX,
                u32::MAX,
                &mut ov,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    };

    #[cfg(unix)]
    let lock_res: std::io::Result<()> = {
        use std::os::unix::io::AsRawFd;
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    };

    match lock_res {
        Ok(()) => Ok(true),
        Err(e) => {
            let busy = {
                #[cfg(windows)]
                {
                    matches!(e.raw_os_error(), Some(33 | 32))
                        || e.kind() == std::io::ErrorKind::WouldBlock
                }
                #[cfg(unix)]
                {
                    e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::Interrupted
                }
            };
            if busy {
                Ok(false)
            } else {
                Err(e)
            }
        }
    }
}

#[cfg(not(windows))]
fn sync_parent_dir(path: &Path) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    let dir = std::fs::File::open(parent)?;
    match dir.sync_all() {
        Ok(()) => Ok(()),
        // 仅在少数不支持目录 fsync 的虚拟文件系统（EINVAL / Unsupported）放行，真实 I/O 错误必须向上传播（修复 P1-05）
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported || e.raw_os_error() == Some(22) => {
            Ok(())
        }
        Err(e) => Err(e),
    }
}

fn next_unique_tmp_path(target: &Path, tag: &str) -> PathBuf {
    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.bin");
    target.with_file_name(format!(".{name}.{tag}.{pid}.{seq}"))
}

fn backup_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("store.json");
    path.with_file_name(format!("{name}.bak"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerWriteError {
    /// 主文件尚未被新内容替换前的失败（磁盘与下一笔事务看到的仍是旧状态，可安全清除未决操作键）
    FailedBeforeCommit(String),
    /// 主文件已被新内容原子替换并对外可见，但随后的父目录 fsync 报错（耐久性不确定，必须保留操作键按原键对账）
    CommittedDurabilityUncertain(String),
}

impl std::fmt::Display for LedgerWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FailedBeforeCommit(m) | Self::CommittedDurabilityUncertain(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for LedgerWriteError {}

#[cfg(windows)]
pub fn atomic_replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "Kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new_path: *const u16, flags: u32) -> i32;
    }
    let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            src_w.as_ptr(),
            dst_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn atomic_replace_file_phases(src: &Path, dst: &Path) -> Result<(), LedgerWriteError> {
    atomic_replace_file(src, dst)
        .map_err(|e| LedgerWriteError::FailedBeforeCommit(format!("原子替换文件失败: {e}")))
}

#[cfg(not(windows))]
pub fn atomic_replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::rename(src, dst)?;
    sync_parent_dir(dst)?;
    Ok(())
}

#[cfg(not(windows))]
fn atomic_replace_file_phases(src: &Path, dst: &Path) -> Result<(), LedgerWriteError> {
    std::fs::rename(src, dst)
        .map_err(|e| LedgerWriteError::FailedBeforeCommit(format!("原子重命名账本失败: {e}")))?;
    sync_parent_dir(dst).map_err(|e| {
        LedgerWriteError::CommittedDurabilityUncertain(format!(
            "主账本已替换并生效，但父目录 fsync 报错: {e}"
        ))
    })
}

/// 原子移动文件到 `dst`，若 `dst` 已存在则返回 `ErrorKind::AlreadyExists`（绝不覆盖已有成品）。
#[cfg(windows)]
pub fn atomic_publish_no_clobber(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "Kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new_path: *const u16, flags: u32) -> i32;
    }
    let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // 不传 MOVEFILE_REPLACE_EXISTING：当 dst 已存在时内核原子失败并返回 ERROR_ALREADY_EXISTS (183)
    let ok = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn default_copy_state_copying() -> String {
    "copying".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InflightCopyMarker {
    app: String,
    target_name: String,
    expected_bytes: u64,
    #[serde(default = "default_copy_state_copying")]
    state: String,
    #[serde(default)]
    src_path: Option<String>,
}

#[cfg(any(not(windows), test))]
fn inflight_copy_marker_path(dst: &Path) -> PathBuf {
    let name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output.bin");
    dst.with_file_name(format!(".tp-inflight-copy.{name}.json"))
}

fn inflight_copy_lock_path(dst: &Path) -> PathBuf {
    let name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output.bin");
    dst.with_file_name(format!(".tp-inflight-copy.{name}.lock"))
}

/// 两阶段可恢复地扫描并清理无硬链接卷拷贝发布遗留标记（修复 R6/R7 P1 #3）：
/// - 对任何当前仍被活跃发布锁（`.tp-inflight-copy.<name>.lock`）持有的任务一律跳过；
/// - 若 `state == "committed"`：**绝不删除已刷盘完整成品 `target`**（此时它可能是唯一完整副本！），仅安全核对大小后补删残余 `src_path` 与清理标记；
/// - 若 `state == "copying"`：说明拷贝尚未完成且 `src` 仍完整留在暂存侧，安全清理半成品 `target` 与未完成标记；
/// - 对无标记的既有成品文件永不触碰。
pub fn cleanup_incomplete_copy_markers(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut cleaned = 0usize;
    for entry in rd.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !fname.starts_with(".tp-inflight-copy.") || !fname.ends_with(".json") {
            continue;
        }
        let Ok(raw) = std::fs::read(&path) else {
            continue;
        };
        let Ok(marker) = serde_json::from_slice::<InflightCopyMarker>(&raw) else {
            continue;
        };
        if marker.app != "telepulse-copy-publish" || marker.target_name.is_empty() {
            continue;
        }
        // 安全校验：target_name 必须是单文件名，禁止路径穿越
        if marker.target_name.contains('/') || marker.target_name.contains('\\') {
            continue;
        }
        let target = dir.join(&marker.target_name);
        let lock_path = inflight_copy_lock_path(&target);
        let Ok(Some(lock_guard)) = try_lock_file_exclusive(&lock_path) else {
            // 有活跃发布任务正在持有该目标的锁，跳过绝不误删！
            continue;
        };

        if marker.state == "committed" {
            let target_len_ok = std::fs::metadata(&target)
                .map(|m| m.is_file() && m.len() == marker.expected_bytes)
                .unwrap_or(false);
            if target_len_ok {
                if let Some(ref src_raw) = marker.src_path {
                    let src_p = PathBuf::from(src_raw);
                    if src_p != target && src_p.is_file() {
                        let _ = std::fs::remove_file(&src_p);
                    }
                }
                let _ = std::fs::remove_file(&path);
            }
            drop(lock_guard);
            let _ = std::fs::remove_file(&lock_path);
            continue;
        }

        // 未提交的 "copying" 状态：安全删掉半成品目标与标记（源暂存文件仍在）
        if target.exists() {
            let _ = std::fs::remove_file(&target);
            cleaned += 1;
        }
        let _ = std::fs::remove_file(&path);
        drop(lock_guard);
        let _ = std::fs::remove_file(&lock_path);
    }
    cleaned
}

/// 无硬链接能力卷的两阶段无覆盖发布回退（修复 R6/R7 P1 #3）：
/// 1. 持有 `.tp-inflight-copy.<name>.lock` 防止并发启动恢复误触正在拷贝的文件；
/// 2. 排他 `create_new(true)` 创建目标文件（若已存在立刻返回 `AlreadyExists` 绝不覆盖）；
/// 3. 写入 `state = "copying"` 标记并同步；
/// 4. 流式拷贝并 `sync_all` 目标及父目录；
/// 5. **在删除 `src` 之前**先原子将标记切换为 `state = "committed"` 并同步；
/// 6. 删除 `src`（若删源失败绝不删除已提交成品 `dst`，只保留供恢复补清）；
/// 7. 移除标记与锁文件（即使第 6/7 步中断，重启恢复看到 `"committed"` 恒保留完整 `dst`）。
#[cfg(any(not(windows), test))]
fn publish_no_clobber_copy_fallback(src: &Path, dst: &Path) -> std::io::Result<()> {
    let expected_bytes = std::fs::metadata(src)?.len();
    let target_name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output.bin")
        .to_string();
    let marker_path = inflight_copy_marker_path(dst);
    let lock_path = inflight_copy_lock_path(dst);

    let lock_guard = lock_file_exclusive(&lock_path, Duration::from_secs(10))
        .map_err(std::io::Error::other)?;

    // 1. 先排他创建目标文件（确保 dst 已存在时立刻返回 AlreadyExists，绝不写标记或触碰既有成品）
    let mut dst_file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)
    {
        Ok(f) => f,
        Err(e) => {
            drop(lock_guard);
            return Err(e);
        }
    };

    let src_canon_str = std::fs::canonicalize(src)
        .unwrap_or_else(|_| src.to_path_buf())
        .to_string_lossy()
        .to_string();

    // 2. 写入并 sync `state: "copying"` 未完成拷贝标记
    let marker_copying = InflightCopyMarker {
        app: "telepulse-copy-publish".into(),
        target_name: target_name.clone(),
        expected_bytes,
        state: "copying".into(),
        src_path: Some(src_canon_str.clone()),
    };
    let marker_bytes = serde_json::to_vec(&marker_copying)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if let Err(e) = (|| -> std::io::Result<()> {
        let mut mf = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&marker_path)?;
        mf.write_all(&marker_bytes)?;
        mf.sync_all()?;
        #[cfg(not(windows))]
        sync_parent_dir(&marker_path)?;
        Ok(())
    })() {
        drop(dst_file);
        let _ = std::fs::remove_file(dst);
        let _ = std::fs::remove_file(&marker_path);
        drop(lock_guard);
        let _ = std::fs::remove_file(&lock_path);
        return Err(e);
    }

    // 3. 流式拷贝并 sync 目标与父目录（此时 src 仍完整）
    let copy_res = (|| -> std::io::Result<()> {
        let mut src_file = std::fs::File::open(src)?;
        let copied = std::io::copy(&mut src_file, &mut dst_file)?;
        if copied != expected_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                format!("拷贝字节数不完整 ({copied} != {expected_bytes})"),
            ));
        }
        dst_file.sync_all()?;
        Ok(())
    })();
    drop(dst_file);
    if let Err(e) = copy_res {
        let _ = std::fs::remove_file(dst);
        let _ = std::fs::remove_file(&marker_path);
        drop(lock_guard);
        let _ = std::fs::remove_file(&lock_path);
        return Err(e);
    }
    #[cfg(not(windows))]
    if let Err(e) = sync_parent_dir(dst) {
        let _ = std::fs::remove_file(dst);
        let _ = std::fs::remove_file(&marker_path);
        drop(lock_guard);
        let _ = std::fs::remove_file(&lock_path);
        return Err(e);
    }

    // 4. 在删除源文件之前，先持久化 `state = "committed"`；若切换失败则回滚 `dst` 并保留完好 `src`
    let marker_committed = InflightCopyMarker {
        app: "telepulse-copy-publish".into(),
        target_name,
        expected_bytes,
        state: "committed".into(),
        src_path: Some(src_canon_str),
    };
    if let Err(e) = atomic_write_replaceable_json(&marker_path, &marker_committed) {
        let _ = std::fs::remove_file(dst);
        let _ = std::fs::remove_file(&marker_path);
        drop(lock_guard);
        let _ = std::fs::remove_file(&lock_path);
        return Err(std::io::Error::other(e));
    }

    // 5. 此时 `dst` 已完成刷盘且已提交：移除 `src` 与清理标记；即使删源/删标记失败也绝不删除唯一成品 `dst`！
    let _ = std::fs::remove_file(src);
    let _ = std::fs::remove_file(&marker_path);
    drop(lock_guard);
    let _ = std::fs::remove_file(&lock_path);
    Ok(())
}

#[cfg(not(windows))]
pub fn atomic_publish_no_clobber(src: &Path, dst: &Path) -> std::io::Result<()> {
    // 优先使用 POSIX hard_link（目标存在时原子返回 AlreadyExists）；不支持硬链接的卷回退到带崩溃恢复标记的 create_new 排他拷贝
    match std::fs::hard_link(src, dst) {
        Ok(()) => {
            sync_parent_dir(dst)?;
            if let Err(e) = std::fs::remove_file(src) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    let _ = std::fs::remove_file(dst);
                    return Err(e);
                }
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::Unsupported | std::io::ErrorKind::PermissionDenied
            ) || matches!(e.raw_os_error(), Some(1 | 18 | 38 | 95)) =>
        {
            publish_no_clobber_copy_fallback(src, dst)
        }
        Err(e) => Err(e),
    }
}

/// 将已完成暂存文件发布到首选路径；若首选路径已被占用（例如并发同名导出或既有原片），自动追加 `_2`、`_<n>` 无损消歧落盘。
pub fn atomic_publish_disambiguated(src: &Path, preferred_dst: &Path) -> std::io::Result<PathBuf> {
    if let Some(parent) = preferred_dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match atomic_publish_no_clobber(src, preferred_dst) {
        Ok(()) => return Ok(preferred_dst.to_path_buf()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }

    let parent = preferred_dst.parent().unwrap_or_else(|| Path::new("."));
    let stem = preferred_dst
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let ext = preferred_dst
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();

    for idx in 2..=9999u32 {
        let cand = parent.join(format!("{stem}_{idx}{ext}"));
        match atomic_publish_no_clobber(src, &cand) {
            Ok(()) => return Ok(cand),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let fallback = parent.join(format!(
        "{stem}_{}{ext}",
        ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    atomic_publish_no_clobber(src, &fallback)?;
    Ok(fallback)
}

fn write_synced_temp_bytes(target: &Path, tag: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
        }
    }
    let tmp_path = next_unique_tmp_path(target, tag);
    let mut f =
        std::fs::File::create(&tmp_path).map_err(|e| format!("创建临时文件失败: {e}"))?;
    f.write_all(bytes).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("写入临时文件失败: {e}")
    })?;
    f.sync_all().map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("刷盘 sync_all 失败: {e}")
    })?;
    Ok(tmp_path)
}

/// 策略 1：可替换设置文件原子写盘（不维护 `.bak` 副本，适用于用户偏好设置与缓存索引）。
pub fn atomic_write_replaceable_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| format!("JSON 序列化失败: {e}"))?;
    let tmp_path = write_synced_temp_bytes(path, "tmp", &bytes)?;
    atomic_replace_file(&tmp_path, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("原子替换文件失败: {e}")
    })
}

/// 策略 3（带阶段语义错误）：明确区分“替换前已失败 (`FailedBeforeCommit`)”与“主文件已替换生效但父目录 fsync 报错 (`CommittedDurabilityUncertain`)”（修复 R7 P1 #2）。
pub fn atomic_write_ledger_json_typed<T: Serialize + DeserializeOwned>(
    path: &Path,
    value: &T,
) -> Result<(), LedgerWriteError> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| LedgerWriteError::FailedBeforeCommit(format!("JSON 序列化失败: {e}")))?;
    let bak_path = backup_path_for(path);

    // 仅当现存主文件本身经验证是合法 T 时，才允许轮转更新 .bak
    let prev_valid_bytes = std::fs::read(path)
        .ok()
        .filter(|raw| serde_json::from_slice::<T>(raw).is_ok());

    if let Some(ref valid_prev) = prev_valid_bytes {
        let bak_tmp = write_synced_temp_bytes(&bak_path, "baktmp", valid_prev)
            .map_err(LedgerWriteError::FailedBeforeCommit)?;
        if let Err(e) = atomic_replace_file(&bak_tmp, &bak_path) {
            let _ = std::fs::remove_file(&bak_tmp);
            return Err(LedgerWriteError::FailedBeforeCommit(format!(
                "轮转有效备份文件失败: {e}"
            )));
        }
    }

    let tmp_path = write_synced_temp_bytes(path, "tmp", &bytes)
        .map_err(LedgerWriteError::FailedBeforeCommit)?;
    if let Err(replace_err) = atomic_replace_file_phases(&tmp_path, path) {
        match replace_err {
            LedgerWriteError::FailedBeforeCommit(msg) => {
                // 严禁把未提交的本次数据写入 .bak，保证“写失败 -> 重启后不会凭空出现新值”
                let _ = std::fs::remove_file(&tmp_path);
                return Err(LedgerWriteError::FailedBeforeCommit(msg));
            }
            LedgerWriteError::CommittedDurabilityUncertain(msg) => {
                let bak_valid_now = std::fs::read(&bak_path)
                    .ok()
                    .is_some_and(|raw| serde_json::from_slice::<T>(&raw).is_ok());
                if !bak_valid_now {
                    if let Ok(bak_tmp) = write_synced_temp_bytes(&bak_path, "bakinit", &bytes) {
                        if atomic_replace_file(&bak_tmp, &bak_path).is_err() {
                            let _ = std::fs::remove_file(&bak_tmp);
                        }
                    }
                }
                return Err(LedgerWriteError::CommittedDurabilityUncertain(msg));
            }
        }
    }

    // 主文件已成功提交：若此时尚无合法 .bak（例如首次创建，或此前 .bak 损坏），用本次已提交数据补齐合法 .bak
    let bak_valid_now = std::fs::read(&bak_path)
        .ok()
        .is_some_and(|raw| serde_json::from_slice::<T>(&raw).is_ok());
    if !bak_valid_now {
        if let Ok(bak_tmp) = write_synced_temp_bytes(&bak_path, "bakinit", &bytes) {
            if atomic_replace_file(&bak_tmp, &bak_path).is_err() {
                let _ = std::fs::remove_file(&bak_tmp);
            }
        }
    }

    Ok(())
}

/// 策略 3：需保留已验证有效备份的账本/状态写盘（修复 P1-05 与首次写失败恢复分歧）。
///
/// 不变量：
/// 1. 仅当当前主文件 `path` 已存在且经反序列化验证为合法 `T` 时，才将其原子轮转为 `.bak`；损坏的主文件绝不会覆盖已有的好备份。
/// 2. `.bak` 仅保存**已成功提交过**的账本版本：若主文件替换失败（含首次写入被障碍阻断），绝不将本次未提交数据写入 `.bak`，确保失败响应与重启后读取结果严格一致。
/// 3. 主文件原子替换成功后，若 `.bak` 尚不存在或已损坏，才用本次已提交数据同步补齐 `.bak`。
pub fn atomic_write_ledger_json<T: Serialize + DeserializeOwned>(
    path: &Path,
    value: &T,
) -> Result<(), String> {
    atomic_write_ledger_json_typed(path, value).map_err(|e| e.to_string())
}

/// 安全加载带备份的 JSON 账本：
/// - 主文件与 `.bak` 均不存在 -> `Ok(None)`（真正的首次启动）。
/// - 主文件可读且合法 -> `Ok(Some(val))`。
/// - 主文件损坏或缺失，但 `.bak` 合法 -> 自愈写回主文件并返回 `Ok(Some(val))`。
/// - 主文件损坏且无合法 `.bak`，或主文件缺失但存在损坏的 `.bak` -> `Err(...)`（严禁静默当成首次启动 `None`）。
pub fn load_ledger_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let bak_path = backup_path_for(path);

    match std::fs::read(path) {
        Ok(primary_bytes) => match serde_json::from_slice::<T>(&primary_bytes) {
            Ok(val) => Ok(Some(val)),
            Err(primary_err) => match std::fs::read(&bak_path) {
                Ok(bak_bytes) => match serde_json::from_slice::<T>(&bak_bytes) {
                    Ok(recovered) => {
                        // 用已验证的好备份立即自愈修复损坏的主文件
                        if let Ok(heal_tmp) = write_synced_temp_bytes(path, "heal", &bak_bytes) {
                            if atomic_replace_file(&heal_tmp, path).is_err() {
                                let _ = std::fs::remove_file(&heal_tmp);
                            }
                        }
                        Ok(Some(recovered))
                    }
                    Err(bak_err) => Err(format!(
                        "账本文件 {} 与备份均已损坏（主文件: {primary_err}; 备份: {bak_err}）",
                        path.display()
                    )),
                },
                Err(bak_io) => Err(format!(
                    "账本文件 {} 解析失败且无可用备份（主文件: {primary_err}; 备份: {bak_io}）",
                    path.display()
                )),
            },
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match std::fs::read(&bak_path) {
            Ok(bak_bytes) => match serde_json::from_slice::<T>(&bak_bytes) {
                Ok(recovered) => {
                    if let Ok(heal_tmp) = write_synced_temp_bytes(path, "heal", &bak_bytes) {
                        if atomic_replace_file(&heal_tmp, path).is_err() {
                            let _ = std::fs::remove_file(&heal_tmp);
                        }
                    }
                    Ok(Some(recovered))
                }
                Err(bak_err) => Err(format!(
                    "主账本缺失且仅存的备份 {} 已损坏，拒绝回退为空账本: {bak_err}",
                    bak_path.display()
                )),
            },
            Err(be) if be.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(be) => Err(format!("读取备份账本 {} 失败: {be}", bak_path.display())),
        },
        Err(e) => Err(format!("读取账本文件 {} 失败: {e}", path.display())),
    }
}

const DPAPI_MAGIC: &[u8] = b"TPDPAPI1:";

#[cfg(windows)]
#[repr(C)]
struct CryptIntegerBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[cfg(windows)]
fn dpapi_protect_bytes(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    #[link(name = "Crypt32")]
    extern "system" {
        fn CryptProtectData(
            p_data_in: *const CryptIntegerBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const CryptIntegerBlob,
            pv_reserved: *mut std::ffi::c_void,
            p_prompt_struct: *mut std::ffi::c_void,
            dw_flags: u32,
            p_data_out: *mut CryptIntegerBlob,
        ) -> i32;
    }
    #[link(name = "Kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    }
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    let mut data_buf = plaintext.to_vec();
    let in_blob = CryptIntegerBlob {
        cb_data: u32::try_from(data_buf.len())
            .map_err(|_| "敏感数据过长，超出 DPAPI 限制".to_string())?,
        pb_data: if data_buf.is_empty() {
            std::ptr::null_mut()
        } else {
            data_buf.as_mut_ptr()
        },
    };
    let mut out_blob = CryptIntegerBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pb_data.is_null() {
        return Err(format!(
            "Windows DPAPI 加密失败: {}",
            std::io::Error::last_os_error()
        ));
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) };
    let mut wrapped = Vec::with_capacity(DPAPI_MAGIC.len() + slice.len());
    wrapped.extend_from_slice(DPAPI_MAGIC);
    wrapped.extend_from_slice(slice);
    unsafe {
        LocalFree(out_blob.pb_data.cast());
    }
    Ok(wrapped)
}

#[cfg(windows)]
fn dpapi_unprotect_bytes(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    #[link(name = "Crypt32")]
    extern "system" {
        fn CryptUnprotectData(
            p_data_in: *const CryptIntegerBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const CryptIntegerBlob,
            pv_reserved: *mut std::ffi::c_void,
            p_prompt_struct: *mut std::ffi::c_void,
            dw_flags: u32,
            p_data_out: *mut CryptIntegerBlob,
        ) -> i32;
    }
    #[link(name = "Kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    }
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    let mut cipher_buf = ciphertext.to_vec();
    let in_blob = CryptIntegerBlob {
        cb_data: u32::try_from(cipher_buf.len())
            .map_err(|_| "DPAPI 密文长度异常".to_string())?,
        pb_data: if cipher_buf.is_empty() {
            std::ptr::null_mut()
        } else {
            cipher_buf.as_mut_ptr()
        },
    };
    let mut out_blob = CryptIntegerBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pb_data.is_null() {
        return Err(format!(
            "Windows DPAPI 解密失败: {}",
            std::io::Error::last_os_error()
        ));
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) };
    let plain = slice.to_vec();
    unsafe {
        LocalFree(out_blob.pb_data.cast());
    }
    Ok(plain)
}

/// 保护敏感凭证/会话字节流：
/// - Windows：通过当前用户 Win32 DPAPI (`CryptProtectData`) 加密后附 `TPDPAPI1:` 头原子写入磁盘；
/// - Unix：原子写入权限严格受限（`0o600`）的临时文件并重命名提交 + 同步父目录。
pub fn write_protected_secret_bytes(path: &Path, plaintext: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建敏感配置目录 {} 失败: {e}", parent.display()))?;
    }

    #[cfg(windows)]
    {
        let payload = dpapi_protect_bytes(plaintext)?;
        let tmp = write_synced_temp_bytes(path, "sec", &payload)?;
        if let Err(e) = atomic_replace_file(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("替换敏感文件 {} 失败: {e}", path.display()));
        }
        Ok(())
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        let base_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("secret.bin");
        let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_path = dir.join(format!(".{base_name}.sec.{pid}.{seq}.tmp"));
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp_path)
            .map_err(|e| format!("创建受限敏感文件失败 ({}): {e}", tmp_path.display()))?;
        if let Err(e) = f.write_all(plaintext).and_then(|_| f.sync_all()) {
            drop(f);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("写入敏感文件失败 ({}): {e}", tmp_path.display()));
        }
        drop(f);
        if let Err(e) = atomic_replace_file(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("替换敏感文件 {} 失败: {e}", path.display()));
        }
        sync_parent_dir(path)
    }
}

/// 读取敏感凭证/会话字节流：
/// - 若存在 `TPDPAPI1:` 头（Windows DPAPI），解密后返回明文；
/// - 否则兼容读取历史未加密明文内容，实现零中断平滑升级。
pub fn read_protected_secret_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("读取敏感文件 {} 失败: {e}", path.display()))?;
    if let Some(cipher) = raw.strip_prefix(DPAPI_MAGIC) {
        #[cfg(windows)]
        {
            return dpapi_unprotect_bytes(cipher);
        }
        #[cfg(not(windows))]
        {
            let _ = cipher;
            return Err(format!(
                "敏感文件 {} 使用了 Windows DPAPI 加密，当前非 Windows 系统无法解密",
                path.display()
            ));
        }
    }
    Ok(raw)
}

/// 读取敏感凭证/会话字节流；若磁盘当前仍是明文（无 `TPDPAPI1:` 头或 Unix 权限宽松），读取后立即升级回受保护格式。
pub fn read_and_upgrade_protected_secret_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("读取敏感文件 {} 失败: {e}", path.display()))?;
    if let Some(cipher) = raw.strip_prefix(DPAPI_MAGIC) {
        #[cfg(windows)]
        {
            return dpapi_unprotect_bytes(cipher);
        }
        #[cfg(not(windows))]
        {
            let _ = cipher;
            return Err(format!(
                "敏感文件 {} 使用了 Windows DPAPI 加密，当前非 Windows 系统无法解密",
                path.display()
            ));
        }
    }

    let needs_upgrade = {
        #[cfg(windows)]
        {
            true
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path)
                .map(|m| (m.permissions().mode() & 0o777) != 0o600)
                .unwrap_or(true)
        }
        #[cfg(not(any(windows, unix)))]
        {
            false
        }
    };
    if needs_upgrade && !raw.is_empty() {
        let _ = write_protected_secret_bytes(path, &raw);
    }
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct NumBox {
        v: u32,
    }

    #[test]
    fn ledger_preserves_last_verified_backup_after_corrupt_primary_recovery() {
        let dir = std::env::temp_dir().join(format!("tp_fs_persist_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ledger.json");
        let bak = dir.join("ledger.json.bak");

        // 1. 真正的首次启动 -> None
        assert_eq!(load_ledger_json::<NumBox>(&path).unwrap(), None);

        // 2. 写入 7，再破坏主文件（此时 .bak 持有已验证的 7）
        atomic_write_ledger_json(&path, &NumBox { v: 7 }).unwrap();
        std::fs::write(&path, "{corrupt-primary").unwrap();

        // 3. 即使不先调 load 直接调 atomic_write_ledger_json 保存 8，损坏的主文件也绝不能覆盖 .bak 中的 7！
        atomic_write_ledger_json(&path, &NumBox { v: 8 }).unwrap();
        assert_eq!(load_ledger_json::<NumBox>(&path).unwrap(), Some(NumBox { v: 8 }));
        let bak_val: NumBox = serde_json::from_slice(&std::fs::read(&bak).unwrap()).unwrap();
        assert_eq!(bak_val, NumBox { v: 7 });

        // 4. 移除主文件后，仍能从保留的好备份恢复出 7（而非回退为首次启动的 None！）
        std::fs::remove_file(&path).unwrap();
        assert_eq!(load_ledger_json::<NumBox>(&path).unwrap(), Some(NumBox { v: 7 }));

        // 5. 若主文件缺失且仅剩损坏的备份，必须明确返回 Err，绝不伪装成首次启动 Ok(None)
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&bak, "{corrupt-backup-only").unwrap();
        assert!(load_ledger_json::<NumBox>(&path).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_initial_ledger_write_never_materializes_on_subsequent_restart() {
        let dir = std::env::temp_dir().join(format!("tp_fs_first_fail_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ledger.json");

        // 用同名目录制造首次替换障碍：写入 42 必须失败且不得写进 .bak
        std::fs::create_dir_all(&path).unwrap();
        assert!(atomic_write_ledger_json(&path, &NumBox { v: 42 }).is_err());

        // 障碍移除后重启读取，必须返回 None（与调用方收到的失败结果严格一致）
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(load_ledger_json::<NumBox>(&path).unwrap(), None);

        // 验证无硬链接卷拷贝回退路径同样禁止覆盖既有成品且清理源暂存文件
        let existing = dir.join("clip.mp4");
        let staged = dir.join("clip.stage.mp4");
        std::fs::write(&existing, b"EXISTING").unwrap();
        std::fs::write(&staged, b"NEW_DATA").unwrap();
        let err = publish_no_clobber_copy_fallback(&staged, &existing).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&existing).unwrap(), b"EXISTING");

        let fresh = dir.join("clip_2.mp4");
        publish_no_clobber_copy_fallback(&staged, &fresh).unwrap();
        assert_eq!(std::fs::read(&fresh).unwrap(), b"NEW_DATA");
        assert!(!staged.exists());
        assert!(!inflight_copy_marker_path(&fresh).exists());

        // 1) 模拟无硬链接卷拷贝中途断电：marker 仍为 "copying" -> 清理半成品与标记，既有成品不动
        let partial = dir.join("half.mp4");
        std::fs::write(&partial, b"PART").unwrap();
        let marker = InflightCopyMarker {
            app: "telepulse-copy-publish".into(),
            target_name: "half.mp4".into(),
            expected_bytes: 9999,
            state: "copying".into(),
            src_path: None,
        };
        std::fs::write(
            inflight_copy_marker_path(&partial),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        assert_eq!(cleanup_incomplete_copy_markers(&dir), 1);
        assert!(!partial.exists());
        assert!(!inflight_copy_marker_path(&partial).exists());
        assert!(fresh.exists());
        assert!(existing.exists());

        // 2) 若活跃发布正持有 .lock，恢复扫描即使看到 "copying" 也必须跳过，绝不误删在传目标
        let busy_target = dir.join("busy.mp4");
        let busy_lock = inflight_copy_lock_path(&busy_target);
        std::fs::write(&busy_target, b"IN_PROGRESS").unwrap();
        std::fs::write(
            inflight_copy_marker_path(&busy_target),
            serde_json::to_vec(&InflightCopyMarker {
                app: "telepulse-copy-publish".into(),
                target_name: "busy.mp4".into(),
                expected_bytes: 9999,
                state: "copying".into(),
                src_path: None,
            })
            .unwrap(),
        )
        .unwrap();
        let active_guard = lock_file_exclusive(&busy_lock, Duration::from_secs(1)).unwrap();
        assert_eq!(cleanup_incomplete_copy_markers(&dir), 0);
        assert!(busy_target.exists(), "in-flight locked target must NOT be removed");
        drop(active_guard);
        assert_eq!(cleanup_incomplete_copy_markers(&dir), 1);
        assert!(!busy_target.exists());

        // 3) 模拟已切换 "committed" 但尚未来得及删源：重启必须保留完整目标，只补删残余源与标记
        let committed1 = dir.join("committed_with_src.mp4");
        let leftover_src = dir.join("leftover.stage.mp4");
        std::fs::write(&committed1, b"FULL_PAYLOAD").unwrap();
        std::fs::write(&leftover_src, b"FULL_PAYLOAD").unwrap();
        std::fs::write(
            inflight_copy_marker_path(&committed1),
            serde_json::to_vec(&InflightCopyMarker {
                app: "telepulse-copy-publish".into(),
                target_name: "committed_with_src.mp4".into(),
                expected_bytes: 12,
                state: "committed".into(),
                src_path: Some(leftover_src.to_string_lossy().to_string()),
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(cleanup_incomplete_copy_markers(&dir), 0);
        assert_eq!(std::fs::read(&committed1).unwrap(), b"FULL_PAYLOAD");
        assert!(!leftover_src.exists(), "committed recovery should clean leftover source");
        assert!(!inflight_copy_marker_path(&committed1).exists());

        // 4) 模拟已删源但清标记前崩溃（target 是磁盘上唯一完整副本）：恢复绝不可删唯一成品！
        let only_copy = dir.join("only_copy.mp4");
        std::fs::write(&only_copy, b"SOLE_COMPLETE_VIDEO").unwrap();
        std::fs::write(
            inflight_copy_marker_path(&only_copy),
            serde_json::to_vec(&InflightCopyMarker {
                app: "telepulse-copy-publish".into(),
                target_name: "only_copy.mp4".into(),
                expected_bytes: 19,
                state: "committed".into(),
                src_path: Some(dir.join("gone_src.mp4").to_string_lossy().to_string()),
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(cleanup_incomplete_copy_markers(&dir), 0);
        assert_eq!(
            std::fs::read(&only_copy).unwrap(),
            b"SOLE_COMPLETE_VIDEO",
            "committed marker MUST NEVER delete the sole surviving complete file!"
        );
        assert!(!inflight_copy_marker_path(&only_copy).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn os_file_lock_serializes_exclusively_and_releases_on_drop() {
        let dir = std::env::temp_dir().join(format!("tp_os_flock_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("ledger.lock");

        let guard1 = lock_file_exclusive(&lock_path, Duration::from_secs(1)).unwrap();
        // 第二把锁在短超时内必须失败（绝不强抢存活句柄的锁）
        assert!(lock_file_exclusive(&lock_path, Duration::from_millis(40)).is_err());

        drop(guard1);
        // 释放后应立即重新获取成功，且锁文件本身无需删除
        let guard2 = lock_file_exclusive(&lock_path, Duration::from_secs(1)).unwrap();
        assert!(lock_path.exists());
        drop(guard2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_disambiguated_never_clobbers_existing_finished_target() {
        let dir = std::env::temp_dir().join(format!("tp_no_clobber_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let target = dir.join("clip.mp4");
        let src1 = dir.join("stage1.tmp");
        let src2 = dir.join("stage2.tmp");
        std::fs::write(&src1, b"FIRST_EXPORT").unwrap();
        std::fs::write(&src2, b"SECOND_EXPORT").unwrap();

        let out1 = atomic_publish_disambiguated(&src1, &target).unwrap();
        let out2 = atomic_publish_disambiguated(&src2, &target).unwrap();
        assert_eq!(out1, target);
        assert_eq!(out2, dir.join("clip_2.mp4"));
        assert_eq!(std::fs::read(&out1).unwrap(), b"FIRST_EXPORT");
        assert_eq!(std::fs::read(&out2).unwrap(), b"SECOND_EXPORT");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn protected_secret_bytes_encrypt_on_windows_and_read_legacy_plaintext() {
        let dir = std::env::temp_dir().join(format!("tp_dpapi_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let sec_path = dir.join("secret.json");
        let plaintext = br#"{"api_hash":"0123456789abcdef0123456789abcdef"}"#;
        write_protected_secret_bytes(&sec_path, plaintext).unwrap();

        let disk_raw = std::fs::read(&sec_path).unwrap();
        #[cfg(windows)]
        {
            assert!(disk_raw.starts_with(DPAPI_MAGIC));
            assert!(
                !disk_raw
                    .windows(16)
                    .any(|w| w == b"0123456789abcdef"),
                "ciphertext on Windows MUST NOT expose plaintext secret substrings"
            );
        }

        let decoded = read_protected_secret_bytes(&sec_path).unwrap();
        assert_eq!(decoded, plaintext);

        // Legacy plaintext backward-compatible read
        let legacy_path = dir.join("legacy.json");
        std::fs::write(&legacy_path, plaintext).unwrap();
        assert_eq!(read_protected_secret_bytes(&legacy_path).unwrap(), plaintext);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
