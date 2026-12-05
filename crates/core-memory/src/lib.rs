//! `core-memory`: 定长零拷贝分片内存池 (`BoundedSlabPool`) 与系统级三级内存压力协调器。
//!
//! 专为多端（特别是 2GB 内存的 Android TV 电视与盒子）设计，即使连续播放 4GB 4K 长视频，
//! 内存水位也严格锁定在预设上限内，并支持系统回调一键弹性回收。

use bytes::Bytes;
use core_ports::{ClientFormFactor, MediaId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

/// 标准分片粒度：512 KB（平衡 MTProto 分片吞吐与拖动进度条响应延迟）
pub const DEFAULT_SLAB_SIZE_BYTES: usize = 512 * 1024;

/// 操作系统内存压力等级（对接 Android `onTrimMemory` / iOS `didReceiveMemoryWarning`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPressureLevel {
    /// 正常前台运行
    Normal,
    /// 系统内存轻度告警：主动释放至少 50% 缓存槽位
    Warning,
    /// 系统紧急内存回收或退居后台闲置：清空全部缓存槽位
    CriticalOrBackground,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SlabKey {
    media_id: MediaId,
    slab_index: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryTelemetry {
    pub used_bytes: usize,
    pub max_bytes: usize,
    pub active_slabs: usize,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub evicted_slabs: u64,
}

struct PoolInner {
    max_bytes: usize,
    used_bytes: usize,
    entries: HashMap<SlabKey, Bytes>,
    lru_order: VecDeque<SlabKey>,
    cache_hits: u64,
    cache_misses: u64,
    evicted_slabs: u64,
}

/// 线程安全、确定性上限的零拷贝环形分片内存池
#[derive(Clone)]
pub struct BoundedSlabPool {
    slab_size: usize,
    inner: Arc<Mutex<PoolInner>>,
}

impl BoundedSlabPool {
    /// 按客户端设备形态初始化最适合的内存上限
    pub fn for_form_factor(form_factor: ClientFormFactor) -> Self {
        let max_bytes = match form_factor {
            ClientFormFactor::DesktopMouse => 64 * 1024 * 1024,    // PC: 64 MB
            ClientFormFactor::MobileTouch => 24 * 1024 * 1024,     // Mobile: 24 MB
            ClientFormFactor::AndroidTvRemote => 16 * 1024 * 1024, // Android TV: 16 MB 硬上限
        };
        Self::with_budget(max_bytes, DEFAULT_SLAB_SIZE_BYTES)
    }

    pub fn with_budget(max_bytes: usize, slab_size: usize) -> Self {
        let effective_slab = slab_size.max(4096);
        let effective_max = max_bytes.max(effective_slab);
        Self {
            slab_size: effective_slab,
            inner: Arc::new(Mutex::new(PoolInner {
                max_bytes: effective_max,
                used_bytes: 0,
                entries: HashMap::new(),
                lru_order: VecDeque::new(),
                cache_hits: 0,
                cache_misses: 0,
                evicted_slabs: 0,
            })),
        }
    }

    pub fn slab_size(&self) -> usize {
        self.slab_size
    }

    /// 零拷贝读取分片（`Bytes::clone` 仅递增原子引用计数，不复制底层内存）
    pub fn get(&self, media_id: &MediaId, slab_index: u64) -> Option<Bytes> {
        let key = SlabKey {
            media_id: media_id.clone(),
            slab_index,
        };
        let mut guard = self.inner.lock().expect("slab pool mutex poisoned");
        if let Some(chunk) = guard.entries.get(&key).cloned() {
            guard.cache_hits += 1;
            Self::touch_lru(&mut guard.lru_order, &key);
            Some(chunk)
        } else {
            guard.cache_misses += 1;
            None
        }
    }

    /// 写入分片；若超出 `max_bytes` 水位线，自动按 LRU 淘汰旧分片，保证内存绝不越界
    pub fn put(&self, media_id: &MediaId, slab_index: u64, data: Bytes) {
        if data.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().expect("slab pool mutex poisoned");
        if data.len() > guard.max_bytes {
            // 单块大于总池上限时不驻留缓存，直接交由流通道消费后即时 Drop
            return;
        }

        let key = SlabKey {
            media_id: media_id.clone(),
            slab_index,
        };

        if let Some(prev) = guard.entries.remove(&key) {
            guard.used_bytes = guard.used_bytes.saturating_sub(prev.len());
            guard.lru_order.retain(|k| k != &key);
        }

        while guard.used_bytes + data.len() > guard.max_bytes {
            let Some(oldest_key) = guard.lru_order.pop_front() else {
                break;
            };
            if let Some(evicted) = guard.entries.remove(&oldest_key) {
                guard.used_bytes = guard.used_bytes.saturating_sub(evicted.len());
                guard.evicted_slabs += 1;
            }
        }

        guard.used_bytes += data.len();
        guard.entries.insert(key.clone(), data);
        guard.lru_order.push_back(key);
    }

    /// 清除单个视频任务的全部驻留分片（任务取消或关闭播放器窗口时立即释放）
    pub fn purge_media(&self, media_id: &MediaId) -> usize {
        let mut guard = self.inner.lock().expect("slab pool mutex poisoned");
        let mut freed = 0usize;
        guard.lru_order.retain(|k| &k.media_id != media_id);
        guard.entries.retain(|k, v| {
            if &k.media_id == media_id {
                freed += v.len();
                false
            } else {
                true
            }
        });
        guard.used_bytes = guard.used_bytes.saturating_sub(freed);
        freed
    }

    /// 响应操作系统或用户触发的弹性内存压力回收，返回本次实际释放的字节数
    pub fn on_memory_pressure(&self, level: MemoryPressureLevel) -> usize {
        let mut guard = self.inner.lock().expect("slab pool mutex poisoned");
        let before = guard.used_bytes;
        match level {
            MemoryPressureLevel::Normal => 0,
            MemoryPressureLevel::Warning => {
                let target = guard.used_bytes / 2;
                while guard.used_bytes > target {
                    let Some(oldest) = guard.lru_order.pop_front() else {
                        break;
                    };
                    if let Some(evicted) = guard.entries.remove(&oldest) {
                        guard.used_bytes = guard.used_bytes.saturating_sub(evicted.len());
                        guard.evicted_slabs += 1;
                    }
                }
                before.saturating_sub(guard.used_bytes)
            }
            MemoryPressureLevel::CriticalOrBackground => {
                let count = guard.entries.len() as u64;
                guard.entries.clear();
                guard.lru_order.clear();
                guard.used_bytes = 0;
                guard.evicted_slabs += count;
                before
            }
        }
    }

    pub fn telemetry(&self) -> MemoryTelemetry {
        let guard = self.inner.lock().expect("slab pool mutex poisoned");
        MemoryTelemetry {
            used_bytes: guard.used_bytes,
            max_bytes: guard.max_bytes,
            active_slabs: guard.entries.len(),
            cache_hits: guard.cache_hits,
            cache_misses: guard.cache_misses,
            evicted_slabs: guard.evicted_slabs,
        }
    }

    fn touch_lru(order: &mut VecDeque<SlabKey>, key: &SlabKey) {
        if order.back() == Some(key) {
            return;
        }
        order.retain(|k| k != key);
        order.push_back(key.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_tv_profile_enforces_strict_16mb_budget() {
        let pool = BoundedSlabPool::for_form_factor(ClientFormFactor::AndroidTvRemote);
        assert_eq!(pool.telemetry().max_bytes, 16 * 1024 * 1024);

        let media = MediaId("tg:tv_4k_video".into());
        let one_mb = Bytes::from(vec![7u8; 1024 * 1024]);

        // 连续写入 25 MB 分片，内存池必须严格控制在 <= 16 MB
        for idx in 0..25 {
            pool.put(&media, idx, one_mb.clone());
        }

        let stats = pool.telemetry();
        assert_eq!(stats.used_bytes, 16 * 1024 * 1024);
        assert_eq!(stats.active_slabs, 16);
        assert_eq!(stats.evicted_slabs, 9);

        // 最早的 0..9 已被淘汰，最新的 9..25 命中缓存
        assert!(pool.get(&media, 0).is_none());
        assert!(pool.get(&media, 24).is_some());

        // 触发后台/紧急回收后立即归零
        let freed = pool.on_memory_pressure(MemoryPressureLevel::CriticalOrBackground);
        assert_eq!(freed, 16 * 1024 * 1024);
        assert_eq!(pool.telemetry().used_bytes, 0);
    }
}
