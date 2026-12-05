const KB = 1024
const MB = KB * 1024
const GB = MB * 1024

const pad = (n: number) => String(n).padStart(2, '0')

export function formatBytes(b: number) {
  if (!Number.isFinite(b) || b <= 0) return '0 B'
  if (b >= GB) return `${(b / GB).toFixed(2)} GB`
  if (b >= MB) return `${(b / MB).toFixed(b >= 100 * MB ? 0 : 1)} MB`
  if (b >= KB) return `${Math.round(b / KB)} KB`
  return `${Math.round(b)} B`
}

export function formatSpeed(bps: number) {
  if (!Number.isFinite(bps) || bps <= 0) return '0.0 MB/s'
  if (bps < MB) return `${Math.round(bps / KB)} KB/s`
  return `${(bps / MB).toFixed(1)} MB/s`
}

/** 18:42 · 1:02:05 */
export function formatClock(sec: number) {
  const s = Math.max(0, Math.round(sec))
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  const ss = s % 60
  return h ? `${h}:${pad(m)}:${pad(ss)}` : `${m}:${pad(ss)}`
}

export function formatEta(sec: number) {
  if (!Number.isFinite(sec) || sec < 0) return '--:--'
  return formatClock(sec)
}

export function formatEtaWords(sec: number, locale?: string) {
  const isEn = Boolean(locale && !locale.toLowerCase().startsWith('zh'))
  if (!Number.isFinite(sec) || sec < 0) return isEn ? 'Calculating' : '计算中'
  const s = Math.round(sec)
  if (s < 60) return isEn ? `${s}s` : `${s} 秒`
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  if (h) return isEn ? `${h}h ${m}m` : `${h} 小时 ${m} 分`
  return isEn ? `${m}m ${s % 60}s` : `${m} 分 ${s % 60} 秒`
}

/** Timecode MM:SS.FF (or HH:MM:SS.FF) where FF is the frame index. */
export function formatTC(t: number, fps: number, hours = false) {
  const safeFps = Math.max(1, Math.round(fps || 30))
  const total = Math.max(0, Math.round(t * safeFps))
  const f = total % safeFps
  const s = Math.floor(total / safeFps)
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  const ss = s % 60
  if (hours) return `${pad(h)}:${pad(m)}:${pad(ss)}.${pad(f)}`
  return `${pad(m + h * 60)}:${pad(ss)}.${pad(f)}`
}

/** Accepts "1:12", "01:12.04", "1:01:12.04" (frames after the dot) or plain seconds "72.5". */
export function parseTC(input: string, fps: number): number | null {
  const safeFps = Math.max(1, Math.round(fps || 30))
  const s = input.trim()
  if (!s) return null
  if (!s.includes(':')) {
    const v = Number(s)
    return Number.isFinite(v) && v >= 0 ? v : null
  }
  const [main, frac] = s.split('.')
  const parts = main.split(':').map((p) => (p === '' ? NaN : Number(p)))
  if (parts.length > 3 || parts.some((p) => !Number.isFinite(p) || p < 0)) return null
  let sec = 0
  for (const p of parts) sec = sec * 60 + p
  let frames = 0
  if (frac !== undefined) {
    if (!/^\d{1,2}$/.test(frac)) return null
    frames = Number(frac)
    if (frames >= safeFps) return null
  }
  return sec + frames / safeFps
}

export function formatPercent(v: number) {
  return `${Math.floor(Math.min(1, Math.max(0, v)) * 100)}%`
}

export function formatRelative(ts: number, now = Date.now(), locale?: string) {
  const isEn = Boolean(locale && !locale.toLowerCase().startsWith('zh'))
  const d = Math.max(0, now - ts) / 1000
  if (d < 60) return isEn ? 'Just now' : '刚刚'
  if (d < 3600) return isEn ? `${Math.floor(d / 60)}m ago` : `${Math.floor(d / 60)} 分钟前`
  if (d < 86400) return isEn ? `${Math.floor(d / 3600)}h ago` : `${Math.floor(d / 3600)} 小时前`
  return isEn ? `${Math.floor(d / 86400)}d ago` : `${Math.floor(d / 86400)} 天前`
}

export const UNITS = { KB, MB, GB }
