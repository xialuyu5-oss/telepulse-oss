//! `daily_quota`: 开源精简版每日 2 个不同视频的本地加密配额保险箱。
//!
//! 安全特性（无注册表、单位置高强度加密）：
//! - 配额上限硬编码为 `DAILY_VIDEO_LIMIT = 2`，不读取环境变量或设置覆盖；
//! - 存储路径位于系统本地隐藏目录 `<LOCALAPPDATA>/.tp_oss_vault/q02.bin`（Windows 附加隐藏属性，Unix `0o700`/`0o600`）；
//! - 内部 JSON 记录附加 `HMAC-SHA256` 校验码，先经 `AES-256-GCM` 认证加密（`aws-lc-rs`），外层再套 `Windows DPAPI`（`core_ports::fs_persist`）并持跨进程独占文件锁读写；
//! - 严格按 `UTC+8` 固定日界切日，内建单调时钟回拨检测与防篡改 fail-closed（损坏/篡改直接锁定为今日不可提取）。

use aws_lc_rs::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM},
    digest::{digest, SHA256},
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use core_ports::fs_persist::{
    lock_file_exclusive, read_protected_secret_bytes, write_protected_secret_bytes,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DAILY_VIDEO_LIMIT: u32 = 2;

const VAULT_DIR_NAME: &str = ".tp_oss_vault";
const VAULT_FILE_NAME: &str = "q02.bin";
const VAULT_KEY_FILE_NAME: &str = "daily_quota.key";
const VAULT_LOCK_NAME: &str = ".q02.lock";
const REPAIR_LOCK_FILE_NAME: &str = "repair_lock.bin";
const LEGACY_BACKUP_FILE_NAME: &str = "q02.bin.legacy.bak";
const SENTINEL_DIR_NAME: &str = ".tp_oss_state";
const SENTINEL_FILE_NAME: &str = "init_v1.bin";
const SENTINEL_MAGIC: &[u8] = b"TPOSS_INIT_V1";
const RECORD_VERSION: u32 = 1;
const INNER_MAGIC: &[u8; 4] = b"TPQ1";
const AAD_LABEL: &[u8] = b"TelePulse-OSS-Quota-v1";
const KEY_DOMAIN_SALT: &[u8] = b"TelePulse-OSS-DailyQuota-Vault-v1::LIMIT=2";
const CLOCK_SKEW_TOLERANCE_SECS: u64 = 300;
const BEIJING_OFFSET_SECS: u64 = 8 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyQuotaSnapshot {
    pub daily_limit: u32,
    pub daily_used: u32,
    pub daily_remaining: u32,
    pub day_label: String,
    pub reset_hint: String,
    pub encrypted_vault_active: bool,
    pub status_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QuotaLedgerRecord {
    version: u32,
    daily_limit: u32,
    day_index: u64,
    max_seen_unix: u64,
    max_seen_day: u64,
    consumed_keys: Vec<String>,
    #[serde(default)]
    url_key_aliases: HashMap<String, Vec<String>>,
    #[serde(default)]
    future_locked_days: BTreeSet<u64>,
    mac_hex: String,
}

struct VaultInner {
    key_bytes: [u8; 32],
    missing_tampered: bool,
    repair_locked_day: Option<u64>,
    degraded_error: Option<String>,
}

pub struct DailyQuotaVault {
    vault_path: PathBuf,
    key_path: PathBuf,
    lock_path: PathBuf,
    repair_lock_path: PathBuf,
    sentinel_path: Option<PathBuf>,
    inner: Mutex<VaultInner>,
    mem_lock: Mutex<()>,
}

impl DailyQuotaVault {
    pub fn open_default() -> Result<Self, String> {
        let local_base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
        let sentinel_base = dirs::config_dir().unwrap_or_else(|| local_base.clone());
        let sentinel_path = sentinel_base.join(SENTINEL_DIR_NAME).join(SENTINEL_FILE_NAME);
        Self::open_with_sentinel_at(
            local_base.join(VAULT_DIR_NAME),
            Some(sentinel_path),
            current_unix_secs(),
        )
    }

    pub fn open_default_or_degraded() -> Self {
        match Self::open_default() {
            Ok(v) => v,
            Err(err) => {
                let local_base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
                let sentinel_base = dirs::config_dir().unwrap_or_else(|| local_base.clone());
                let vault_dir = local_base.join(VAULT_DIR_NAME);
                let sentinel_path = sentinel_base.join(SENTINEL_DIR_NAME).join(SENTINEL_FILE_NAME);
                Self::open_degraded(vault_dir, Some(sentinel_path), err, current_unix_secs())
            }
        }
    }

    pub fn open_degraded(
        vault_dir: PathBuf,
        sentinel_path: Option<PathBuf>,
        err: String,
        now_unix: u64,
    ) -> Self {
        let cur_day = beijing_day_index(now_unix);
        Self {
            vault_path: vault_dir.join(VAULT_FILE_NAME),
            key_path: vault_dir.join(VAULT_KEY_FILE_NAME),
            lock_path: vault_dir.join(VAULT_LOCK_NAME),
            repair_lock_path: vault_dir.join(REPAIR_LOCK_FILE_NAME),
            sentinel_path,
            inner: Mutex::new(VaultInner {
                key_bytes: [0u8; 32],
                missing_tampered: true,
                repair_locked_day: Some(cur_day),
                degraded_error: Some(err),
            }),
            mem_lock: Mutex::new(()),
        }
    }

    #[allow(dead_code)]
    pub fn open_at(vault_dir: PathBuf) -> Result<Self, String> {
        Self::open_at_with_time(vault_dir, current_unix_secs())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn open_at_with_time(vault_dir: PathBuf, now_unix: u64) -> Result<Self, String> {
        Self::open_with_sentinel_at(vault_dir, None, now_unix)
    }

    pub fn open_with_sentinel_at(
        vault_dir: PathBuf,
        sentinel_path: Option<PathBuf>,
        now_unix: u64,
    ) -> Result<Self, String> {
        ensure_hidden_vault_dir(&vault_dir)?;
        let vault_path = vault_dir.join(VAULT_FILE_NAME);
        let key_path = vault_dir.join(VAULT_KEY_FILE_NAME);
        let lock_path = vault_dir.join(VAULT_LOCK_NAME);
        let repair_lock_path = vault_dir.join(REPAIR_LOCK_FILE_NAME);
        let cur_day = beijing_day_index(now_unix);

        let _file_lock = lock_file_exclusive(&lock_path, Duration::from_secs(5))?;
        hide_windows_path(&lock_path);
        let sentinel_seen = sentinel_path.as_deref().is_some_and(Path::exists);
        let prior_init = key_path.exists() || sentinel_seen;

        if prior_init && !vault_path.exists() {
            let locked_day = read_repair_locked_day(&repair_lock_path).unwrap_or(cur_day);
            if cur_day > locked_day {
                let fresh_key =
                    rebuild_fresh_vault_locked(&vault_path, &key_path, sentinel_path.as_deref(), &repair_lock_path, now_unix, false, BTreeSet::new())?;
                return Ok(Self {
                    vault_path,
                    key_path,
                    lock_path,
                    repair_lock_path,
                    sentinel_path,
                    inner: Mutex::new(VaultInner {
                        key_bytes: fresh_key,
                        missing_tampered: false,
                        repair_locked_day: None,
                        degraded_error: None,
                    }),
                    mem_lock: Mutex::new(()),
                });
            }
            let _ = write_repair_locked_day(&repair_lock_path, locked_day);
            let key_bytes = if key_path.exists() {
                read_protected_secret_bytes(&key_path)
                    .ok()
                    .and_then(|raw| raw.try_into().ok())
                    .unwrap_or([0u8; 32])
            } else {
                [0u8; 32]
            };
            return Ok(Self {
                vault_path,
                key_path,
                lock_path,
                repair_lock_path,
                sentinel_path,
                inner: Mutex::new(VaultInner {
                    key_bytes,
                    missing_tampered: true,
                    repair_locked_day: Some(locked_day),
                    degraded_error: None,
                }),
                mem_lock: Mutex::new(()),
            });
        }

        let key_res = load_or_migrate_vault_key_locked(&key_path, &vault_path, now_unix);
        let key_bytes = match key_res {
            Ok(k) => k,
            Err(err) => {
                let locked_day = read_repair_locked_day(&repair_lock_path).unwrap_or(cur_day);
                if cur_day > locked_day {
                    let fresh_key = rebuild_fresh_vault_locked(
                        &vault_path,
                        &key_path,
                        sentinel_path.as_deref(),
                        &repair_lock_path,
                        now_unix,
                        false,
                        BTreeSet::new(),
                    )?;
                    return Ok(Self {
                        vault_path,
                        key_path,
                        lock_path,
                        repair_lock_path,
                        sentinel_path,
                        inner: Mutex::new(VaultInner {
                            key_bytes: fresh_key,
                            missing_tampered: false,
                            repair_locked_day: None,
                            degraded_error: None,
                        }),
                        mem_lock: Mutex::new(()),
                    });
                }
                let _ = write_repair_locked_day(&repair_lock_path, locked_day);
                return Ok(Self {
                    vault_path,
                    key_path,
                    lock_path,
                    repair_lock_path,
                    sentinel_path,
                    inner: Mutex::new(VaultInner {
                        key_bytes: [0u8; 32],
                        missing_tampered: true,
                        repair_locked_day: Some(locked_day),
                        degraded_error: Some(err),
                    }),
                    mem_lock: Mutex::new(()),
                });
            }
        };

        let vault = Self {
            vault_path,
            key_path,
            lock_path,
            repair_lock_path,
            sentinel_path,
            inner: Mutex::new(VaultInner {
                key_bytes,
                missing_tampered: false,
                repair_locked_day: None,
                degraded_error: None,
            }),
            mem_lock: Mutex::new(()),
        };
        vault.ensure_initialized_locked(now_unix)?;
        if let Some(ref sp) = vault.sentinel_path {
            if !sp.exists() {
                if let Some(parent) = sp.parent() {
                    ensure_hidden_vault_dir(parent)?;
                }
                write_protected_secret_bytes(sp, SENTINEL_MAGIC)?;
                hide_windows_path(sp);
            }
        }
        Ok(vault)
    }

    fn ensure_initialized_locked(&self, now_unix: u64) -> Result<(), String> {
        let _mem = self.mem_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.vault_path.exists() {
            let key_bytes = self.inner.lock().unwrap_or_else(|e| e.into_inner()).key_bytes;
            let day = beijing_day_index(now_unix);
            let mut rec = QuotaLedgerRecord {
                version: RECORD_VERSION,
                daily_limit: DAILY_VIDEO_LIMIT,
                day_index: day,
                max_seen_unix: now_unix,
                max_seen_day: day,
                consumed_keys: Vec::new(),
                url_key_aliases: HashMap::new(),
                future_locked_days: BTreeSet::new(),
                mac_hex: String::new(),
            };
            rec.mac_hex = compute_record_mac(&key_bytes, &rec);
            self.write_record_locked(&key_bytes, &rec)?;
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn reset_damaged_ledger(&self) -> Result<DailyQuotaSnapshot, String> {
        self.reset_damaged_ledger_with_trusted_time_at(current_unix_secs(), None)
    }

    pub fn reset_damaged_ledger_with_trusted_time(
        &self,
        trusted_unix: Option<u64>,
    ) -> Result<DailyQuotaSnapshot, String> {
        self.reset_damaged_ledger_with_trusted_time_at(current_unix_secs(), trusted_unix)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reset_damaged_ledger_at(&self, now_unix: u64) -> Result<DailyQuotaSnapshot, String> {
        self.reset_damaged_ledger_with_trusted_time_at(now_unix, None)
    }

    pub fn reset_damaged_ledger_with_trusted_time_at(
        &self,
        now_unix: u64,
        trusted_unix: Option<u64>,
    ) -> Result<DailyQuotaSnapshot, String> {
        let _mem = self.mem_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.vault_path.parent() {
            ensure_hidden_vault_dir(parent)?;
        }
        let _file_lock = lock_file_exclusive(&self.lock_path, Duration::from_secs(5))?;
        hide_windows_path(&self.lock_path);
        let cur_day = beijing_day_index(now_unix);

        // 若磁盘仍存在可正常解密的历史账本，且当前本地时间落后于已记录水位：
        // 在无外部可信时间证明的前提下绝不允许清零水位，防止「回拨时间 -> 修复 -> 恢复时间」绕过每日限额！
        let mut carry_future_days = BTreeSet::new();
        let effective_now = trusted_unix.unwrap_or(now_unix);
        let effective_day = beijing_day_index(effective_now);
        if let (Ok(raw_key), Ok(protected)) = (
            read_protected_secret_bytes(&self.key_path),
            read_protected_secret_bytes(&self.vault_path),
        ) {
            if let Ok(existing_key) = <[u8; 32]>::try_from(raw_key.as_slice()) {
                if let Ok(existing_rec) = unseal_record(&existing_key, &protected) {
                    let watermark_ahead = now_unix.saturating_add(CLOCK_SKEW_TOLERANCE_SECS)
                        < existing_rec.max_seen_unix
                        || cur_day < existing_rec.max_seen_day;
                    if watermark_ahead {
                        let trusted_agrees = trusted_unix.is_some_and(|t| {
                            t.abs_diff(now_unix) <= CLOCK_SKEW_TOLERANCE_SECS
                        });
                        if !trusted_agrees {
                            return Err(
                                "DAILY_LIMIT_CLOCK::检测到有效账本的时间水位高于当前系统时间；为防止时间回拨绕过，请先恢复准确系统时间后再试"
                                    .into(),
                            );
                        }
                    }
                    // R2-P3-03: 保留旧账本中已被消耗的「未来日期」，防止「拨快提取 -> 拨回联网修复 -> 再拨快」循环刷额度
                    for d in existing_rec.future_locked_days {
                        if d > effective_day && carry_future_days.len() < 366 {
                            carry_future_days.insert(d);
                        }
                    }
                    if existing_rec.day_index > effective_day
                        && !existing_rec.consumed_keys.is_empty()
                        && carry_future_days.len() < 366
                    {
                        carry_future_days.insert(existing_rec.day_index);
                    }
                    if existing_rec.max_seen_day > effective_day
                        && !existing_rec.consumed_keys.is_empty()
                        && carry_future_days.len() < 366
                    {
                        carry_future_days.insert(existing_rec.max_seen_day);
                    }
                }
            }
        }

        let fresh_key = rebuild_fresh_vault_locked(
            &self.vault_path,
            &self.key_path,
            self.sentinel_path.as_deref(),
            &self.repair_lock_path,
            effective_now,
            true,
            carry_future_days,
        )?;
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.key_bytes = fresh_key;
        inner.missing_tampered = false;
        inner.repair_locked_day = None;
        inner.degraded_error = None;
        Ok(DailyQuotaSnapshot {
            daily_limit: DAILY_VIDEO_LIMIT,
            daily_used: DAILY_VIDEO_LIMIT,
            daily_remaining: 0,
            day_label: format_beijing_date(effective_day),
            reset_hint: "北京时间 00:00 自动重置".into(),
            encrypted_vault_active: true,
            status_warning: Some(
                "账本已修复：今日额度按已用满锁定，北京时间次日 00:00 自动恢复".into(),
            ),
        })
    }

    pub fn snapshot(&self) -> DailyQuotaSnapshot {
        self.snapshot_at(current_unix_secs())
    }

    pub fn snapshot_at(&self, now_unix: u64) -> DailyQuotaSnapshot {
        let day = beijing_day_index(now_unix);
        let day_label = format_beijing_date(day);
        match self.load_and_roll_at(now_unix, false) {
            Ok(rec) => {
                let used = (rec.consumed_keys.len() as u32).min(DAILY_VIDEO_LIMIT);
                DailyQuotaSnapshot {
                    daily_limit: DAILY_VIDEO_LIMIT,
                    daily_used: used,
                    daily_remaining: DAILY_VIDEO_LIMIT.saturating_sub(used),
                    day_label,
                    reset_hint: "北京时间 00:00 自动重置".into(),
                    encrypted_vault_active: true,
                    status_warning: None,
                }
            }
            Err(err) => {
                let degraded = self
                    .inner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .degraded_error
                    .is_some();
                DailyQuotaSnapshot {
                    daily_limit: DAILY_VIDEO_LIMIT,
                    daily_used: DAILY_VIDEO_LIMIT,
                    daily_remaining: 0,
                    day_label,
                    reset_hint: "北京时间 00:00 自动重置".into(),
                    encrypted_vault_active: !degraded,
                    status_warning: Some(strip_error_prefix(&err)),
                }
            }
        }
    }

    /// 检查给定视频键今日是否已计费 (`Ok(true)`) 或尚有空槽 (`Ok(false)`)；超额则拒绝。
    pub fn check_can_consume_video(&self, video_key: &str) -> Result<bool, String> {
        self.check_can_consume_video_at(video_key, current_unix_secs())
    }

    pub fn check_can_consume_video_at(&self, video_key: &str, now_unix: u64) -> Result<bool, String> {
        let norm_key = normalize_video_key(video_key);
        let rec = self.load_and_roll_at(now_unix, true)?;
        if rec.consumed_keys.iter().any(|k| k == &norm_key) {
            return Ok(true);
        }
        if (rec.consumed_keys.len() as u32) >= DAILY_VIDEO_LIMIT {
            return Err(format!(
                "DAILY_LIMIT_REACHED::开源精简版每日最多提取 {DAILY_VIDEO_LIMIT} 个不同视频，今日额度已用完（北京时间 00:00 自动重置）"
            ));
        }
        Ok(false)
    }

    /// 按独立视频键幂等扣减 1 次今日额度：同视频重复解析/预览/下载不重复扣次，第 3 个不同视频直接拒绝。
    pub fn record_video_consumption(&self, video_key: &str) -> Result<DailyQuotaSnapshot, String> {
        self.record_video_consumption_at(video_key, current_unix_secs())
    }

    pub fn record_video_consumption_at(
        &self,
        video_key: &str,
        now_unix: u64,
    ) -> Result<DailyQuotaSnapshot, String> {
        let norm_key = normalize_video_key(video_key);
        let _mem = self.mem_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _file_lock = lock_file_exclusive(&self.lock_path, Duration::from_secs(5))?;
        hide_windows_path(&self.lock_path);

        let (key_bytes, mut rec) = self.read_and_roll_unlocked(now_unix)?;
        if !rec.consumed_keys.iter().any(|k| k == &norm_key) {
            if (rec.consumed_keys.len() as u32) >= DAILY_VIDEO_LIMIT {
                rec.mac_hex = compute_record_mac(&key_bytes, &rec);
                let _ = self.write_record_locked(&key_bytes, &rec);
                return Err(format!(
                    "DAILY_LIMIT_REACHED::开源精简版每日最多提取 {DAILY_VIDEO_LIMIT} 个不同视频，今日额度已用完（北京时间 00:00 自动重置）"
                ));
            }
            rec.consumed_keys.push(norm_key);
        }
        rec.mac_hex = compute_record_mac(&key_bytes, &rec);
        self.write_record_locked(&key_bytes, &rec)?;

        let used = (rec.consumed_keys.len() as u32).min(DAILY_VIDEO_LIMIT);
        Ok(DailyQuotaSnapshot {
            daily_limit: DAILY_VIDEO_LIMIT,
            daily_used: used,
            daily_remaining: DAILY_VIDEO_LIMIT.saturating_sub(used),
            day_label: format_beijing_date(rec.day_index),
            reset_hint: "北京时间 00:00 自动重置".into(),
            encrypted_vault_active: true,
            status_warning: None,
        })
    }

    fn load_and_roll_at(&self, now_unix: u64, persist_watermark: bool) -> Result<QuotaLedgerRecord, String> {
        let _mem = self.mem_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _file_lock = lock_file_exclusive(&self.lock_path, Duration::from_secs(5))?;
        hide_windows_path(&self.lock_path);

        let (key_bytes, rec) = self.read_and_roll_unlocked(now_unix)?;
        if persist_watermark {
            self.write_record_locked(&key_bytes, &rec)?;
        }
        Ok(rec)
    }

    pub fn check_url_or_aliases_allowed(&self, raw_url: &str, fallback_key: &str) -> Result<(), String> {
        self.check_url_or_aliases_allowed_at(raw_url, fallback_key, current_unix_secs())
    }

    pub fn check_url_or_aliases_allowed_at(
        &self,
        raw_url: &str,
        fallback_key: &str,
        now_unix: u64,
    ) -> Result<(), String> {
        let rec = self.load_and_roll_at(now_unix, true)?;
        let clean_url = normalize_alias_url(raw_url);
        if !clean_url.is_empty() {
            if let Some(aliases) = rec.url_key_aliases.get(&clean_url) {
                if aliases.iter().any(|k| rec.consumed_keys.iter().any(|c| c == k)) {
                    return Ok(());
                }
            }
        }
        let norm_fb = normalize_video_key(fallback_key);
        if rec.consumed_keys.iter().any(|k| k == &norm_fb) {
            return Ok(());
        }
        if rec.consumed_keys.len() as u32 >= DAILY_VIDEO_LIMIT {
            return Err(format!(
                "DAILY_LIMIT_REACHED::开源精简版每日最多提取 {DAILY_VIDEO_LIMIT} 个不同视频，今日额度已用完（北京时间 00:00 自动重置）"
            ));
        }
        Ok(())
    }

    pub fn record_url_aliases(&self, raw_url: &str, keys: &[String]) {
        self.record_url_aliases_at(raw_url, keys, current_unix_secs());
    }

    pub fn record_url_aliases_at(&self, raw_url: &str, keys: &[String], now_unix: u64) {
        let clean_url = normalize_alias_url(raw_url);
        if clean_url.is_empty() || keys.is_empty() {
            return;
        }
        let _mem = self.mem_lock.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(_file_lock) = lock_file_exclusive(&self.lock_path, Duration::from_secs(5)) else {
            return;
        };
        hide_windows_path(&self.lock_path);
        let Ok((key_bytes, mut rec)) = self.read_and_roll_unlocked(now_unix) else {
            return;
        };
        let entry = rec.url_key_aliases.entry(clean_url).or_default();
        let mut changed = false;
        for raw_k in keys {
            let norm = normalize_video_key(raw_k);
            if !entry.iter().any(|existing| existing == &norm) {
                entry.push(norm);
                changed = true;
            }
        }
        if rec.url_key_aliases.len() > 64 {
            let first_drop = rec
                .url_key_aliases
                .keys()
                .find(|k| !rec.url_key_aliases[*k].iter().any(|m| rec.consumed_keys.contains(m)))
                .cloned();
            if let Some(dk) = first_drop {
                rec.url_key_aliases.remove(&dk);
                changed = true;
            }
        }
        if changed {
            rec.mac_hex = compute_record_mac(&key_bytes, &rec);
            let _ = self.write_record_locked(&key_bytes, &rec);
        }
    }

    fn try_recover_next_day_or_lock(
        &self,
        cur_day: u64,
        now_unix: u64,
        err_msg: String,
    ) -> Result<([u8; 32], QuotaLedgerRecord), String> {
        // 先在已持独占文件锁下重新读取磁盘密钥与账本：若另一实例已完成重建，直接采用磁盘权威状态，绝不二次覆盖抹掉已用额度！
        if let (Ok(raw_key), Ok(protected)) = (
            read_protected_secret_bytes(&self.key_path),
            read_protected_secret_bytes(&self.vault_path),
        ) {
            if let Ok(disk_key) = <[u8; 32]>::try_from(raw_key.as_slice()) {
                if let Ok(mut disk_rec) = unseal_record(&disk_key, &protected) {
                    if now_unix.saturating_add(CLOCK_SKEW_TOLERANCE_SECS) >= disk_rec.max_seen_unix
                        && cur_day >= disk_rec.max_seen_day
                    {
                        if cur_day > disk_rec.day_index {
                            let prev_day = disk_rec.day_index;
                            if !disk_rec.consumed_keys.is_empty() {
                                disk_rec.future_locked_days.insert(prev_day);
                                while disk_rec.future_locked_days.len() > 366 {
                                    if let Some(oldest) = disk_rec.future_locked_days.iter().next().copied() {
                                        disk_rec.future_locked_days.remove(&oldest);
                                    } else {
                                        break;
                                    }
                                }
                            }
                            disk_rec.day_index = cur_day;
                            disk_rec.url_key_aliases.clear();
                            if disk_rec.future_locked_days.remove(&cur_day) {
                                disk_rec.consumed_keys = (0..DAILY_VIDEO_LIMIT)
                                    .map(|i| format!("__FUTURE_LOCK_{i}__"))
                                    .collect();
                            } else {
                                disk_rec.consumed_keys.clear();
                            }
                        }
                        disk_rec.max_seen_unix = disk_rec.max_seen_unix.max(now_unix);
                        disk_rec.max_seen_day = disk_rec.max_seen_day.max(cur_day);
                        disk_rec.mac_hex = compute_record_mac(&disk_key, &disk_rec);
                        let _ = std::fs::remove_file(&self.repair_lock_path);
                        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        inner.key_bytes = disk_key;
                        inner.missing_tampered = false;
                        inner.repair_locked_day = None;
                        inner.degraded_error = None;
                        return Ok((disk_key, disk_rec));
                    }
                }
            }
        }
        let locked_day = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .repair_locked_day
                .or_else(|| read_repair_locked_day(&self.repair_lock_path))
                .unwrap_or(cur_day)
        };
        if cur_day > locked_day {
            if let Some(parent) = self.vault_path.parent() {
                let _ = ensure_hidden_vault_dir(parent);
            }
            if let Ok(fresh_key) = rebuild_fresh_vault_locked(
                &self.vault_path,
                &self.key_path,
                self.sentinel_path.as_deref(),
                &self.repair_lock_path,
                now_unix,
                false,
                BTreeSet::new(),
            ) {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.key_bytes = fresh_key;
                inner.missing_tampered = false;
                inner.repair_locked_day = None;
                inner.degraded_error = None;
                let mut rec = QuotaLedgerRecord {
                    version: RECORD_VERSION,
                    daily_limit: DAILY_VIDEO_LIMIT,
                    day_index: cur_day,
                    max_seen_unix: now_unix,
                    max_seen_day: cur_day,
                    consumed_keys: Vec::new(),
                    url_key_aliases: HashMap::new(),
                    future_locked_days: BTreeSet::new(),
                    mac_hex: String::new(),
                };
                rec.mac_hex = compute_record_mac(&fresh_key, &rec);
                return Ok((fresh_key, rec));
            }
        }
        let _ = write_repair_locked_day(&self.repair_lock_path, locked_day);
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.missing_tampered = true;
            inner.repair_locked_day = Some(locked_day);
        }
        Err(err_msg)
    }

    fn read_and_roll_unlocked(
        &self,
        now_unix: u64,
    ) -> Result<([u8; 32], QuotaLedgerRecord), String> {
        let cur_day = beijing_day_index(now_unix);
        let (key_bytes, missing_tampered, degraded_error) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.key_bytes,
                inner.missing_tampered,
                inner.degraded_error.clone(),
            )
        };
        if missing_tampered || !self.vault_path.exists() {
            let detail = degraded_error
                .map(|e| format!(" ({})", strip_error_prefix(&e)))
                .unwrap_or_default();
            return self.try_recover_next_day_or_lock(
                cur_day,
                now_unix,
                format!(
                    "DAILY_LIMIT_TAMPERED::检测到本地加密额度账本异常或缺失，今日提取已锁定（北京时间次日 00:00 自动恢复）{detail}"
                ),
            );
        }
        if let Some(ref sp) = self.sentinel_path {
            if !sp.exists() {
                return self.try_recover_next_day_or_lock(
                    cur_day,
                    now_unix,
                    "DAILY_LIMIT_TAMPERED::检测到本地额度初始化凭据被移除，今日提取已锁定（北京时间次日 00:00 自动恢复）".into(),
                );
            }
        }

        let protected = match read_protected_secret_bytes(&self.vault_path) {
            Ok(b) => b,
            Err(e) => {
                return self.try_recover_next_day_or_lock(
                    cur_day,
                    now_unix,
                    format!(
                        "DAILY_LIMIT_TAMPERED::无法解密本地加密额度文件，今日提取已锁定（北京时间次日 00:00 自动恢复） ({e})"
                    ),
                );
            }
        };
        let mut rec = match unseal_record(&key_bytes, &protected) {
            Ok(r) => r,
            Err(e) => {
                return self.try_recover_next_day_or_lock(cur_day, now_unix, e);
            }
        };

        if now_unix.saturating_add(CLOCK_SKEW_TOLERANCE_SECS) < rec.max_seen_unix
            || cur_day < rec.max_seen_day
        {
            return Err(
                "DAILY_LIMIT_CLOCK::检测到系统时间回拨，今日额度已锁定，请恢复准确系统时间后在设置中修复账本"
                    .into(),
            );
        }

        if cur_day > rec.day_index {
            let prev_day = rec.day_index;
            if !rec.consumed_keys.is_empty() {
                rec.future_locked_days.insert(prev_day);
                while rec.future_locked_days.len() > 366 {
                    if let Some(oldest) = rec.future_locked_days.iter().next().copied() {
                        rec.future_locked_days.remove(&oldest);
                    } else {
                        break;
                    }
                }
            }
            rec.day_index = cur_day;
            rec.url_key_aliases.clear();
            if rec.future_locked_days.remove(&cur_day) {
                rec.consumed_keys = (0..DAILY_VIDEO_LIMIT)
                    .map(|i| format!("__FUTURE_LOCK_{i}__"))
                    .collect();
            } else {
                rec.consumed_keys.clear();
            }
        }
        rec.max_seen_unix = rec.max_seen_unix.max(now_unix);
        rec.max_seen_day = rec.max_seen_day.max(cur_day);
        rec.mac_hex = compute_record_mac(&key_bytes, &rec);
        Ok((key_bytes, rec))
    }

    fn write_record_locked(
        &self,
        key_bytes: &[u8; 32],
        rec: &QuotaLedgerRecord,
    ) -> Result<(), String> {
        let sealed = seal_record(key_bytes, rec)?;
        write_protected_secret_bytes(&self.vault_path, &sealed)?;
        hide_windows_path(&self.vault_path);
        Ok(())
    }
}

pub fn canonical_video_key(media_id: Option<&str>, raw_url: &str) -> String {
    if let Some(mid) = media_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(rest) = mid.strip_prefix("tg:") {
            if let Some(tail) = rest.strip_prefix("live_") {
                let parts: Vec<&str> = tail.split('_').collect();
                if parts.len() >= 2 {
                    return sha256_hex_str(&format!("tg:{}:{}", parts[0], parts[1]));
                }
            }
            return sha256_hex_str(&format!("tg:{rest}"));
        }
    }
    let clean_url = raw_url
        .trim()
        .trim_end_matches('/')
        .to_string();
    if !clean_url.is_empty() {
        return sha256_hex_str(&format!("url:{clean_url}"));
    }
    let fallback = media_id.unwrap_or("unknown").trim();
    sha256_hex_str(&format!("id:{fallback}"))
}

fn normalize_video_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        trimmed.to_ascii_lowercase()
    } else {
        sha256_hex_str(trimmed)
    }
}

fn sha256_hex_str(input: &str) -> String {
    let d = digest(&SHA256, input.as_bytes());
    hex_lower(d.as_ref())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn normalize_alias_url(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_string()
}

fn generate_csprng_key() -> Result<[u8; 32], String> {
    let mut key = [0u8; 32];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| "生成本地配额保险箱随机密钥失败".to_string())?;
    Ok(key)
}

fn read_repair_locked_day(path: &Path) -> Option<u64> {
    let raw = read_protected_secret_bytes(path).ok()?;
    let s = String::from_utf8(raw).ok()?;
    s.trim().parse::<u64>().ok()
}

fn write_repair_locked_day(path: &Path, day: u64) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = ensure_hidden_vault_dir(parent);
    }
    write_protected_secret_bytes(path, day.to_string().as_bytes())?;
    hide_windows_path(path);
    Ok(())
}

fn rebuild_fresh_vault_locked(
    vault_path: &Path,
    key_path: &Path,
    sentinel_path: Option<&Path>,
    repair_lock_path: &Path,
    now_unix: u64,
    mark_today_consumed: bool,
    future_locked_days: BTreeSet<u64>,
) -> Result<[u8; 32], String> {
    let fresh_key = generate_csprng_key()?;
    let cur_day = beijing_day_index(now_unix);
    let consumed_keys = if mark_today_consumed {
        (0..DAILY_VIDEO_LIMIT)
            .map(|i| format!("__REPAIR_LOCK_{i}__"))
            .collect()
    } else {
        Vec::new()
    };
    let mut rec = QuotaLedgerRecord {
        version: RECORD_VERSION,
        daily_limit: DAILY_VIDEO_LIMIT,
        day_index: cur_day,
        max_seen_unix: now_unix,
        max_seen_day: cur_day,
        consumed_keys,
        url_key_aliases: HashMap::new(),
        future_locked_days,
        mac_hex: String::new(),
    };
    rec.mac_hex = compute_record_mac(&fresh_key, &rec);
    let sealed = seal_record(&fresh_key, &rec)?;
    // 先写加密账本再写密钥与初始化标记，避免中断后残留半套文件导致锁死
    write_protected_secret_bytes(vault_path, &sealed)?;
    hide_windows_path(vault_path);
    write_protected_secret_bytes(key_path, &fresh_key)?;
    hide_windows_path(key_path);
    if let Some(sp) = sentinel_path {
        if let Some(parent) = sp.parent() {
            ensure_hidden_vault_dir(parent)?;
        }
        write_protected_secret_bytes(sp, SENTINEL_MAGIC)?;
        hide_windows_path(sp);
    }
    let _ = std::fs::remove_file(repair_lock_path);
    Ok(fresh_key)
}

fn load_or_migrate_vault_key_locked(
    key_path: &Path,
    vault_path: &Path,
    now_unix: u64,
) -> Result<[u8; 32], String> {
    if key_path.exists() {
        let raw = read_protected_secret_bytes(key_path)?;
        if raw.len() != 32 {
            return Err("DAILY_LIMIT_TAMPERED::配额密钥长度异常，已锁定今日提取".into());
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        return Ok(out);
    }

    let fresh_key = generate_csprng_key()?;
    if vault_path.exists() {
        let legacy_key = derive_vault_key(vault_path);
        let legacy_bak = vault_path.with_file_name(LEGACY_BACKUP_FILE_NAME);
        let protected = read_protected_secret_bytes(vault_path)
            .or_else(|_| read_protected_secret_bytes(&legacy_bak));
        if let Ok(protected) = protected {
            if let Ok(mut rec) = unseal_record(&legacy_key, &protected) {
                // 迁移前先保留旧账本备份，仅在重加密账本与新密钥均落盘成功后才删除备份
                let _ = write_protected_secret_bytes(&legacy_bak, &protected);
                hide_windows_path(&legacy_bak);
                rec.mac_hex = compute_record_mac(&fresh_key, &rec);
                let re_sealed = seal_record(&fresh_key, &rec)?;
                write_protected_secret_bytes(vault_path, &re_sealed)?;
                hide_windows_path(vault_path);
                write_protected_secret_bytes(key_path, &fresh_key)?;
                hide_windows_path(key_path);
                let _ = std::fs::remove_file(&legacy_bak);
                return Ok(fresh_key);
            }
        }
        return Err("DAILY_LIMIT_TAMPERED::旧版配额密钥验证失败，拒绝静默重置".into());
    }

    // 首次初始化：先落盘加密账本再落盘密钥，减少断电/中断造成的半初始化状态
    let day = beijing_day_index(now_unix);
    let mut rec = QuotaLedgerRecord {
        version: RECORD_VERSION,
        daily_limit: DAILY_VIDEO_LIMIT,
        day_index: day,
        max_seen_unix: now_unix,
        max_seen_day: day,
        consumed_keys: Vec::new(),
        url_key_aliases: HashMap::new(),
        future_locked_days: BTreeSet::new(),
        mac_hex: String::new(),
    };
    rec.mac_hex = compute_record_mac(&fresh_key, &rec);
    let sealed = seal_record(&fresh_key, &rec)?;
    write_protected_secret_bytes(vault_path, &sealed)?;
    hide_windows_path(vault_path);
    write_protected_secret_bytes(key_path, &fresh_key)?;
    hide_windows_path(key_path);
    Ok(fresh_key)
}

fn derive_vault_key(vault_path: &Path) -> [u8; 32] {
    let user = std::env::var_os("USERNAME")
        .or_else(|| std::env::var_os("USER"))
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "local_user".into());
    let host = std::env::var_os("COMPUTERNAME")
        .or_else(|| std::env::var_os("HOSTNAME"))
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "local_host".into());
    let path_str = vault_path.to_string_lossy();
    let material = format!("{user}|{host}|{path_str}");
    let mut buf = Vec::with_capacity(KEY_DOMAIN_SALT.len() + 1 + material.len());
    buf.extend_from_slice(KEY_DOMAIN_SALT);
    buf.push(0);
    buf.extend_from_slice(material.as_bytes());
    let d = digest(&SHA256, &buf);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

fn mac_canonical_payload(rec: &QuotaLedgerRecord) -> String {
    let mut alias_pairs: Vec<String> = rec
        .url_key_aliases
        .iter()
        .map(|(u, ks)| format!("{u}={}", ks.join(";")))
        .collect();
    alias_pairs.sort();
    let base = format!(
        "v={}|lim={}|day={}|max_u={}|max_d={}|keys={}|aliases={}",
        rec.version,
        rec.daily_limit,
        rec.day_index,
        rec.max_seen_unix,
        rec.max_seen_day,
        rec.consumed_keys.join(","),
        alias_pairs.join("|")
    );
    if rec.future_locked_days.is_empty() {
        base
    } else {
        let fut: Vec<String> = rec.future_locked_days.iter().map(|d| d.to_string()).collect();
        format!("{base}|future={}", fut.join(","))
    }
}

fn compute_record_mac(key_bytes: &[u8; 32], rec: &QuotaLedgerRecord) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key_bytes);
    let tag = hmac::sign(&key, mac_canonical_payload(rec).as_bytes());
    hex_lower(tag.as_ref())
}

fn verify_record_mac(key_bytes: &[u8; 32], rec: &QuotaLedgerRecord) -> bool {
    let Ok(sig) = decode_hex_lower(&rec.mac_hex) else {
        return false;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, key_bytes);
    hmac::verify(&key, mac_canonical_payload(rec).as_bytes(), &sig).is_ok()
}

fn decode_hex_lower(raw: &str) -> Result<Vec<u8>, ()> {
    let s = raw.trim();
    if !s.len().is_multiple_of(2) {
        return Err(());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let hi = hex_nibble(chunk[0]).ok_or(())?;
        let lo = hex_nibble(chunk[1]).ok_or(())?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn seal_record(key_bytes: &[u8; 32], rec: &QuotaLedgerRecord) -> Result<Vec<u8>, String> {
    let json = serde_json::to_vec(rec).map_err(|e| format!("序列化配额记录失败: {e}"))?;
    let mut nonce_bytes = [0u8; 12];
    SystemRandom::new()
        .fill(&mut nonce_bytes)
        .map_err(|_| "生成加密随机数失败".to_string())?;
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| "初始化 AES-256-GCM 密钥失败".to_string())?;
    let key = LessSafeKey::new(unbound);
    let mut in_out = json;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::from(AAD_LABEL),
        &mut in_out,
    )
    .map_err(|_| "加密配额记录失败".to_string())?;

    let mut framed = Vec::with_capacity(INNER_MAGIC.len() + nonce_bytes.len() + in_out.len());
    framed.extend_from_slice(INNER_MAGIC);
    framed.extend_from_slice(&nonce_bytes);
    framed.extend_from_slice(&in_out);
    Ok(framed)
}

fn unseal_record(key_bytes: &[u8; 32], framed: &[u8]) -> Result<QuotaLedgerRecord, String> {
    if framed.len() < INNER_MAGIC.len() + 12 + 16 || &framed[..4] != INNER_MAGIC {
        return Err(
            "DAILY_LIMIT_TAMPERED::检测到本地加密额度文件头部被篡改，今日提取已锁定".into(),
        );
    }
    let mut nonce_bytes = [0u8; 12];
    nonce_bytes.copy_from_slice(&framed[4..16]);
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| "DAILY_LIMIT_TAMPERED::密钥初始化失败".to_string())?;
    let key = LessSafeKey::new(unbound);
    let mut buf = framed[16..].to_vec();
    let plaintext = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(AAD_LABEL),
            &mut buf,
        )
        .map_err(|_| {
            "DAILY_LIMIT_TAMPERED::检测到本地加密额度文件损坏或被篡改，今日提取已锁定".to_string()
        })?;
    let rec: QuotaLedgerRecord = serde_json::from_slice(plaintext).map_err(|_| {
        "DAILY_LIMIT_TAMPERED::本地加密额度数据结构异常，今日提取已锁定".to_string()
    })?;
    if rec.version != RECORD_VERSION
        || rec.daily_limit != DAILY_VIDEO_LIMIT
        || rec.consumed_keys.len() > DAILY_VIDEO_LIMIT as usize
        || !verify_record_mac(key_bytes, &rec)
    {
        return Err(
            "DAILY_LIMIT_TAMPERED::检测到本地加密额度签名校验失败，今日提取已锁定".into(),
        );
    }
    Ok(rec)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// 解析 HTTP `Date` 响应头（RFC 7231 IMF-fixdate，例如 `"Wed, 23 Dec 2026 00:45:00 GMT"`）。
pub fn parse_http_date_unix(raw: &str) -> Option<u64> {
    let after_comma = raw.trim().split_once(',').map(|(_, r)| r).unwrap_or(raw).trim();
    let mut parts = after_comma.split_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let month: u32 = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let hms = parts.next()?;
    let tz = parts.next().unwrap_or("GMT");
    if tz != "GMT" && tz != "UTC" {
        return None;
    }
    let mut tp = hms.split(':');
    let hour: u64 = tp.next()?.parse().ok()?;
    let min: u64 = tp.next()?.parse().ok()?;
    let sec: u64 = tp.next()?.parse().ok()?;
    if !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 || year < 1970 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    Some((days as u64).saturating_mul(86_400) + hour * 3600 + min * 60 + sec.min(59))
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn beijing_day_index(now_unix: u64) -> u64 {
    now_unix.saturating_add(BEIJING_OFFSET_SECS) / 86_400
}

fn format_beijing_date(day_index: u64) -> String {
    // Howard Hinnant `civil_from_days` algorithm centered on 1970-01-01
    let z = (day_index as i64) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}")
}

fn strip_error_prefix(msg: &str) -> String {
    msg.split_once("::")
        .map(|(_, body)| body.to_string())
        .unwrap_or_else(|| msg.to_string())
}

fn ensure_hidden_vault_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("初始化本地加密额度目录失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    hide_windows_path(dir);
    Ok(())
}

#[cfg(windows)]
fn hide_windows_path(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x02;
    const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;

    #[link(name = "Kernel32")]
    extern "system" {
        fn GetFileAttributesW(lp_file_name: *const u16) -> u32;
        fn SetFileAttributesW(lp_file_name: *const u16, dw_file_attributes: u32) -> i32;
    }

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let cur = GetFileAttributesW(wide.as_ptr());
        if cur != INVALID_FILE_ATTRIBUTES && (cur & FILE_ATTRIBUTE_HIDDEN) == 0 {
            let _ = SetFileAttributesW(wide.as_ptr(), cur | FILE_ATTRIBUTE_HIDDEN);
        }
    }
}

#[cfg(not(windows))]
fn hide_windows_path(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_vault_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tp_oss_vault_test_{name}_{}_{}",
            std::process::id(),
            current_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn unique_video_limit_caps_at_2_and_dedups_same_video() {
        let dir = temp_vault_dir("dedup_2");
        let now = 1_765_000_000u64;
        let vault = DailyQuotaVault::open_at_with_time(dir.clone(), now).unwrap();

        let k1 = canonical_video_key(None, "https://www.bilibili.com/video/BV1xx");
        let k2 = canonical_video_key(Some("tg:live_100_22_999"), "");
        let k3 = canonical_video_key(None, "https://www.youtube.com/watch?v=abc");

        // 第 1 个视频首次消费：2 -> 1
        let s1 = vault.record_video_consumption_at(&k1, now).unwrap();
        assert_eq!(s1.daily_used, 1);
        assert_eq!(s1.daily_remaining, 1);

        // 同一视频多次重放/下载不重复扣次
        let s1_repeat = vault.record_video_consumption_at(&k1, now + 5).unwrap();
        assert_eq!(s1_repeat.daily_used, 1);
        assert_eq!(s1_repeat.daily_remaining, 1);

        // 第 2 个视频首次消费：1 -> 0
        let s2 = vault.record_video_consumption_at(&k2, now + 10).unwrap();
        assert_eq!(s2.daily_used, 2);
        assert_eq!(s2.daily_remaining, 0);

        // 已消费的第 1/2 个视频仍允许重复下载/播放
        assert!(vault.check_can_consume_video_at(&k1, now + 20).unwrap());
        assert!(vault.check_can_consume_video_at(&k2, now + 20).unwrap());

        // 第 3 个不同视频直接被拒绝
        let err = vault
            .record_video_consumption_at(&k3, now + 30)
            .unwrap_err();
        assert!(err.starts_with("DAILY_LIMIT_REACHED::"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resets_next_beijing_day_and_blocks_clock_rollback() {
        let dir = temp_vault_dir("roll_and_clock");
        // 2026-12-05 23:50:00 UTC+8 (= 15:50 UTC)
        let day1 = 1_796_485_800u64;
        let vault = DailyQuotaVault::open_at_with_time(dir.clone(), day1).unwrap();
        let k1 = canonical_video_key(None, "https://example.com/v1.mp4");
        let k2 = canonical_video_key(None, "https://example.com/v2.mp4");
        let k3 = canonical_video_key(None, "https://example.com/v3.mp4");

        vault.record_video_consumption_at(&k1, day1).unwrap();
        vault.record_video_consumption_at(&k2, day1 + 60).unwrap();
        assert!(vault.record_video_consumption_at(&k3, day1 + 120).is_err());

        // 跨北京时间零点（次日 +2h）自动重置为 2/2
        let day2 = day1 + 2 * 3600;
        let s_next = vault.record_video_consumption_at(&k3, day2).unwrap();
        assert_eq!(s_next.daily_used, 1);
        assert_eq!(s_next.daily_remaining, 1);

        // 系统时钟回拨（倒退 1 天）必须直接拒绝并锁定
        let rollback_err = vault
            .record_video_consumption_at(&k1, day1)
            .unwrap_err();
        assert!(rollback_err.starts_with("DAILY_LIMIT_CLOCK::"));
        let snap_locked = vault.snapshot_at(day1);
        assert_eq!(snap_locked.daily_remaining, 0);
        assert!(snap_locked.status_warning.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_file_is_encrypted_and_tamper_fails_closed() {
        let dir = temp_vault_dir("encrypt_tamper");
        let now = 1_765_000_000u64;
        let vault = DailyQuotaVault::open_at_with_time(dir.clone(), now).unwrap();
        let k1 = canonical_video_key(None, "https://example.com/secret_video.mp4");
        vault.record_video_consumption_at(&k1, now).unwrap();

        let disk_bytes = std::fs::read(&vault.vault_path).unwrap();
        let text_lossy = String::from_utf8_lossy(&disk_bytes);
        assert!(
            !text_lossy.contains(&k1) && !text_lossy.contains("consumed_keys"),
            "encrypted vault must not contain plaintext fields on disk"
        );
        #[cfg(target_os = "windows")]
        assert!(
            disk_bytes.starts_with(b"TPDPAPI1:"),
            "Windows vault file must carry DPAPI wrapper"
        );

        // 破坏末尾 1 个字节：必须 fail-closed（返回 TAMPERED 错误且剩余额度为 0，绝不重置为 0/2）
        let mut tampered = disk_bytes.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        std::fs::write(&vault.vault_path, &tampered).unwrap();

        let snap = vault.snapshot_at(now + 10);
        assert_eq!(snap.daily_used, DAILY_VIDEO_LIMIT);
        assert_eq!(snap.daily_remaining, 0);
        assert!(snap.status_warning.is_some());

        let err = vault
            .record_video_consumption_at("another_video", now + 20)
            .unwrap_err();
        assert!(err.starts_with("DAILY_LIMIT_TAMPERED::"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn csprng_key_migration_and_persisted_url_aliases_survive_restart() {
        let dir = temp_vault_dir("csprng_and_aliases");
        let now = 1_765_000_000u64;
        ensure_hidden_vault_dir(&dir).unwrap();
        let vault_path = dir.join(VAULT_FILE_NAME);
        let key_path = dir.join(VAULT_KEY_FILE_NAME);

        // 1. Seed legacy vault encrypted with deterministic derive_vault_key
        let legacy_key = derive_vault_key(&vault_path);
        let k_single = canonical_video_key(Some("tg:ch_100"), "");
        let k_album1 = canonical_video_key(Some("tg:ch_200"), "");
        let mut rec = QuotaLedgerRecord {
            version: RECORD_VERSION,
            daily_limit: DAILY_VIDEO_LIMIT,
            day_index: beijing_day_index(now),
            max_seen_unix: now,
            max_seen_day: beijing_day_index(now),
            consumed_keys: vec![k_single.clone(), k_album1.clone()],
            url_key_aliases: HashMap::new(),
            future_locked_days: BTreeSet::new(),
            mac_hex: String::new(),
        };
        rec.mac_hex = compute_record_mac(&legacy_key, &rec);
        let sealed_legacy = seal_record(&legacy_key, &rec).unwrap();
        write_protected_secret_bytes(&vault_path, &sealed_legacy).unwrap();

        // 2. Open migrates legacy vault onto fresh CSPRNG daily_quota.key
        let vault = DailyQuotaVault::open_at_with_time(dir.clone(), now + 5).unwrap();
        assert!(key_path.exists(), "CSPRNG key file must be persisted");
        assert_ne!(
            vault.inner.lock().unwrap().key_bytes,
            legacy_key
        );

        vault.record_url_aliases_at(
            "https://t.me/chan/100",
            std::slice::from_ref(&k_single),
            now + 6,
        );
        vault.record_url_aliases_at(
            "https://t.me/chan/200",
            std::slice::from_ref(&k_album1),
            now + 7,
        );

        // 3. Reopen cleanly from disk (simulating restart after 2/2 limit exhausted)
        let vault_restarted = DailyQuotaVault::open_at_with_time(dir.clone(), now + 15).unwrap();
        assert_eq!(vault_restarted.snapshot_at(now + 15).daily_remaining, 0);

        // Previously billed Telegram post & album URLs still pass pre-resolve check!
        let fb_100 = canonical_video_key(None, "https://t.me/chan/100");
        assert!(vault_restarted
            .check_url_or_aliases_allowed_at("https://t.me/chan/100", &fb_100, now + 20)
            .is_ok());
        let fb_200 = canonical_video_key(None, "https://t.me/chan/200");
        assert!(vault_restarted
            .check_url_or_aliases_allowed_at("https://t.me/chan/200", &fb_200, now + 20)
            .is_ok());

        // New unseen URL must still be rejected at 2/2!
        let fb_300 = canonical_video_key(None, "https://t.me/chan/300");
        assert!(vault_restarted
            .check_url_or_aliases_allowed_at("https://t.me/chan/300", &fb_300, now + 20)
            .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_q02_or_entire_vault_dir_with_sentinel_fails_closed() {
        let root = temp_vault_dir("sentinel_tamper");
        let vault_dir = root.join("vault");
        let sentinel_path = root.join("state").join(SENTINEL_FILE_NAME);
        let now = 1_765_000_000u64;

        let vault =
            DailyQuotaVault::open_with_sentinel_at(vault_dir.clone(), Some(sentinel_path.clone()), now)
                .unwrap();
        assert!(sentinel_path.exists(), "sentinel file must be created on first init");

        let k1 = canonical_video_key(None, "https://example.com/q1.mp4");
        let k2 = canonical_video_key(None, "https://example.com/q2.mp4");
        let k3 = canonical_video_key(None, "https://example.com/q3.mp4");
        vault.record_video_consumption_at(&k1, now).unwrap();
        vault.record_video_consumption_at(&k2, now + 5).unwrap();

        // 1. Delete q02.bin at runtime -> immediate fail-closed lock
        std::fs::remove_file(&vault.vault_path).unwrap();
        let snap_rt = vault.snapshot_at(now + 10);
        assert_eq!(snap_rt.daily_remaining, 0);
        assert!(snap_rt.status_warning.is_some());
        assert!(vault
            .record_video_consumption_at(&k3, now + 10)
            .unwrap_err()
            .starts_with("DAILY_LIMIT_TAMPERED::"));

        // 2. Reopen with daily_quota.key present & q02.bin missing -> Ok(vault) but locked
        let reopened_key_only =
            DailyQuotaVault::open_with_sentinel_at(vault_dir.clone(), Some(sentinel_path.clone()), now + 20)
                .unwrap();
        assert_eq!(reopened_key_only.snapshot_at(now + 20).daily_remaining, 0);
        assert!(reopened_key_only
            .record_video_consumption_at(&k3, now + 20)
            .unwrap_err()
            .starts_with("DAILY_LIMIT_TAMPERED::"));

        // 3. Delete entire vault_dir while external sentinel survives -> Ok(vault) but locked
        std::fs::remove_dir_all(&vault_dir).unwrap();
        let reopened_wiped =
            DailyQuotaVault::open_with_sentinel_at(vault_dir.clone(), Some(sentinel_path.clone()), now + 30)
                .unwrap();
        assert_eq!(reopened_wiped.snapshot_at(now + 30).daily_remaining, 0);
        assert!(reopened_wiped
            .record_video_consumption_at(&k3, now + 30)
            .unwrap_err()
            .starts_with("DAILY_LIMIT_TAMPERED::"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn op56_p1_09_missing_or_corrupt_recovers_next_beijing_day_and_manual_repair_handles_clock_skew() {
        let root = temp_vault_dir("op56_p1_09_recovery");
        let vault_dir = root.join("vault");
        let sentinel_path = root.join("state").join(SENTINEL_FILE_NAME);
        let now = 1_765_000_000u64;

        let vault = DailyQuotaVault::open_with_sentinel_at(
            vault_dir.clone(),
            Some(sentinel_path.clone()),
            now,
        )
        .unwrap();
        let k1 = canonical_video_key(None, "https://example.com/r1.mp4");
        vault.record_video_consumption_at(&k1, now).unwrap();

        // 1. Delete q02.bin -> locked same day, auto-recovers next Beijing day
        std::fs::remove_file(&vault.vault_path).unwrap();
        assert_eq!(vault.snapshot_at(now + 10).daily_remaining, 0);
        let next_day = now + 86_400;
        let recovered_snap = vault.snapshot_at(next_day);
        assert_eq!(recovered_snap.daily_remaining, DAILY_VIDEO_LIMIT);
        assert!(recovered_snap.status_warning.is_none());

        // 2. Corrupt daily_quota.key -> open_with_sentinel_at still returns Ok (non-fatal startup)
        std::fs::write(&vault.key_path, b"BAD_KEY").unwrap();
        let degraded = DailyQuotaVault::open_with_sentinel_at(
            vault_dir.clone(),
            Some(sentinel_path.clone()),
            next_day + 5,
        )
        .unwrap();
        assert_eq!(degraded.snapshot_at(next_day + 5).daily_remaining, 0);
        assert!(degraded.snapshot_at(next_day + 5).status_warning.is_some());

        // 3. Manual repair resets damaged/clock-skewed ledger, locks today 2/2, recovers next day
        let repaired = degraded.reset_damaged_ledger_at(next_day + 10).unwrap();
        assert_eq!(repaired.daily_remaining, 0);
        assert_eq!(repaired.daily_used, DAILY_VIDEO_LIMIT);
        let day_after = next_day + 86_400;
        let after_snap = degraded.snapshot_at(day_after);
        assert_eq!(after_snap.daily_remaining, DAILY_VIDEO_LIMIT);
        assert!(after_snap.status_warning.is_none());

        // 4. Simulate +400d future clock watermark:
        //    - Local repair without trusted time MUST refuse to lower watermark (prevents rollback -> repair -> restore bypass!)
        //    - Repair with verified trusted time recovers, locks today 2/2, and unlocks next day!
        let far_future = day_after + 400 * 86_400;
        let _ = degraded.snapshot_at(far_future);
        degraded.record_video_consumption_at(&k1, far_future).unwrap();
        assert!(degraded.snapshot_at(day_after + 10).status_warning.is_some());
        assert!(degraded
            .reset_damaged_ledger_at(day_after + 20)
            .unwrap_err()
            .starts_with("DAILY_LIMIT_CLOCK::"));
        let fixed_clock = degraded
            .reset_damaged_ledger_with_trusted_time_at(day_after + 20, Some(day_after + 20))
            .unwrap();
        assert_eq!(fixed_clock.daily_remaining, 0);
        assert_eq!(
            degraded.snapshot_at(day_after + 86_400).daily_remaining,
            DAILY_VIDEO_LIMIT
        );

        assert_eq!(
            parse_http_date_unix("Wed, 23 Dec 2026 00:45:00 GMT"),
            Some(1_797_986_700)
        );
        assert_eq!(parse_http_date_unix("invalid"), None);

        // 5. R2-P3-03: Clock-forward -> extract 2 -> rollback & trusted repair -> clock-forward again
        //    must STILL keep that future day locked at 2/2!
        let base_t = day_after + 2 * 86_400;
        let plus_one = base_t + 86_400;
        let kf1 = canonical_video_key(None, "https://example.com/fut1.mp4");
        let kf2 = canonical_video_key(None, "https://example.com/fut2.mp4");
        degraded.record_video_consumption_at(&kf1, plus_one).unwrap();
        degraded.record_video_consumption_at(&kf2, plus_one).unwrap();
        assert_eq!(degraded.snapshot_at(plus_one).daily_remaining, 0);
        degraded
            .reset_damaged_ledger_with_trusted_time_at(base_t, Some(base_t))
            .unwrap();
        assert!(!degraded.repair_lock_path.exists());
        assert_eq!(degraded.snapshot_at(base_t).daily_remaining, 0);
        assert_eq!(degraded.snapshot_at(plus_one).daily_remaining, 0);
        assert_eq!(
            degraded.snapshot_at(plus_one + 86_400).daily_remaining,
            DAILY_VIDEO_LIMIT
        );

        // 6. A-09: Multi-day clock jump (D -> D+1 (1 video) -> D+2 (1 video) -> repair back to D -> jump to D+1)
        //    must STILL keep D+1 locked!
        let m_base = day_after + 10 * 86_400;
        let m_plus_1 = m_base + 86_400;
        let m_plus_2 = m_base + 2 * 86_400;
        let km1 = canonical_video_key(None, "https://example.com/multi1.mp4");
        let km2 = canonical_video_key(None, "https://example.com/multi2.mp4");
        degraded.record_video_consumption_at(&km1, m_plus_1).unwrap();
        degraded.record_video_consumption_at(&km2, m_plus_2).unwrap();
        degraded
            .reset_damaged_ledger_with_trusted_time_at(m_base, Some(m_base))
            .unwrap();
        assert_eq!(degraded.snapshot_at(m_plus_1).daily_remaining, 0);
        assert_eq!(degraded.snapshot_at(m_plus_2).daily_remaining, 0);
        assert_eq!(
            degraded.snapshot_at(m_plus_2 + 86_400).daily_remaining,
            DAILY_VIDEO_LIMIT
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
