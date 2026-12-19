export type PlatformId =
  | 'telegram'
  | 'bilibili'
  | 'douyin'
  | 'xiaohongshu'
  | 'kuaishou'
  | 'weibo'
  | 'ixigua'
  | 'acfun'
  | 'zhihu'
  | 'douyu'
  | 'huya'
  | 'xiaoyuzhou'
  | 'netease'
  | 'youtube'
  | 'x'
  | 'tiktok'
  | 'instagram'
  | 'reddit'
  | 'twitch'
  | 'kick'
  | 'tumblr'
  | 'vimeo'
  | 'facebook'
  | 'pinterest'
  | 'threads'
  | 'bluesky'
  | 'soundcloud'
  | 'dailymotion'
  | 'niconico'
  | 'direct'
  | 'local'
  | 'web'

export type DownloadQuality = '1080' | '720' | '480'
export type WebVideoQuality = DownloadQuality
export type AppEdition = 'oss'
export type SourceKind = 'channel' | 'group' | 'saved' | 'chat'

export interface MultiPlatformStatus {
  available: boolean
  yt_dlp_path?: string | null
  yt_dlp_version?: string | null
  ffmpeg_available: boolean
  node_available: boolean
  detected_browsers: string[]
}

export type MediaKind = 'video' | 'image'

export interface MediaSource {
  kind: SourceKind
  handle: string
  name: string
}

export interface MediaItem {
  id: string
  mediaKind?: MediaKind
  platform: PlatformId
  title: string
  fileName: string
  source: MediaSource
  /** Public or private message link when one exists (saved messages have none). */
  url?: string
  chatId?: number
  width: number
  height: number
  fps: number
  sizeBytes: number
  duration: number
  codec: string
  dc: number
  messageId: number
  postedAt: string
  thumb: string
  loopbackStreamUrl?: string
  localPath?: string
  modifiedAt?: number
  /** noforwards: still downloadable, shown as a weak hint only */
  protected?: boolean
  selfDestruct?: boolean
}

export interface ResolvedBatch {
  id: string
  url: string
  label: string
  platform: PlatformId
  mediaIds: string[]
  createdAt: number
  sourceKind?: 'single_link' | 'multi_input'
}

export type TaskStatus = 'queued' | 'downloading' | 'paused' | 'done' | 'failed'

export interface DownloadTask {
  id: string
  mediaId: string
  status: TaskStatus
  received: number
  total: number
  speed: number
  activeWorkers?: number
  queuedAt: number
  createdAt: number
  startedAt?: number
  finishedAt?: number
  /** Fraction where the current run resumed from (breakpoint resume marker). */
  resumeAt?: number
  /** Left unfinished when the app was last closed. */
  interrupted?: boolean
  error?: string
  localPath?: string
  requestedQuality?: DownloadQuality
  history: number[]
}

export interface Account {
  userId?: number
  name: string
  username: string
  phone?: string
  dc: number
  initials: string
}

export interface SavedTelegramAccount {
  user_id: number
  display_name: string
  username: string | null
  home_dc: number
  session_file: string
  last_active_unix: number
}

export interface Segment {
  id: string
  start: number
  end: number
}

export interface Scene {
  start: number
  end: number
  img: string
  name: string
  loudness: number
}

export type ProxyMode = 'none' | 'clash' | 'v2rayn' | 'custom'
export interface ProxyConfig {
  mode: ProxyMode
  host: string
  port: string
  protocol: 'socks5' | 'http'
}

export type PlayerId = 'potplayer' | 'vlc' | 'mpv' | 'system'

export interface DetectedProxy {
  host: string
  port: number
  protocol: string
  label: string
}

export interface DetectedPlayer {
  id: PlayerId
  name: string
  path?: string | null
  installed: boolean
}

export interface ResumeBitmapInfo {
  total_chunks: number
  done_chunks: number
  completed_bytes: number
  total_bytes: number
  cells: number[]
}

export interface MemoryTelemetry {
  used_bytes: number
  max_budget_bytes: number
  slab_size_bytes: number
  cached_slabs: number
  cache_hits: number
  cache_misses: number
  evictions: number
}

export interface JoinedChatSummary {
  chat_id: number
  title: string
  kind: 'saved' | 'channel' | 'group' | string
  username: string | null
  is_protected: boolean
}

export interface StreamPlaybackPayload {
  stream_url: string
  mode: 'local' | 'mtproto' | 'proxy' | string
  local_ready: boolean
}

export interface DailyQuotaSnapshot {
  daily_limit: number
  daily_used: number
  daily_remaining: number
  day_label: string
  reset_hint: string
  encrypted_vault_active: boolean
  status_warning?: string | null
}

export interface CacheStatsPayload {
  cache_dir: string
  download_dir: string
  thumb_bytes: number
  thumb_files: number
  temp_import_bytes: number
  temp_import_files: number
  incomplete_part_bytes: number
  incomplete_part_files: number
  completed_video_bytes: number
  completed_video_files: number
  reclaimable_bytes: number
}

export interface CacheClearResult {
  freed_bytes: number
  removed_files: number
  stats: CacheStatsPayload
}
