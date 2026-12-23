import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type {
  Account,
  AppEdition,
  CacheClearResult,
  CacheStatsPayload,
  DailyQuotaSnapshot,
  DetectedPlayer,
  DetectedProxy,
  DownloadQuality,
  JoinedChatSummary,
  MediaItem,
  MediaSource,
  MemoryTelemetry,
  MultiPlatformStatus,
  PlatformId,
  PlayerId,
  ProxyConfig,
  ResumeBitmapInfo,
  SavedTelegramAccount,
  StreamPlaybackPayload,
} from '@/types'
import { detectLink, platformById } from '@/lib/platforms'
import { isImageMimeOrName } from '@/lib/privacy'

export const isTauriEnv = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

export type RustAuthState =
  | { state: 'logged_out' }
  | { state: 'waiting_qr_confirmation'; qr_link: string; qr_svg: string; expires_in_secs: number }
  | { state: 'waiting_phone_number' }
  | { state: 'waiting_verification_code'; phone_masked: string }
  | { state: 'waiting_two_factor_password'; hint: string }
  | { state: 'authorized'; user_id: number; display_name: string; username: string | null }

export interface AuthEventPayload {
  state: RustAuthState
  home_dc: number
  saved_accounts?: SavedTelegramAccount[]
  auth_epoch?: number
}

export interface RustMediaDescriptor {
  media_id: string
  tdlib_file_id: number
  chat_id: number
  message_id: number
  title: string
  source_label: string
  original_link: string
  video: {
    file_name: string
    mime_type: string
    file_size_bytes: number
    duration_secs: number
    width: number
    height: number
    video_codec: string
    audio_codec: string
    supports_streaming: boolean
    dc_id: number
  }
  protection: {
    user_has_view_permission: boolean
    can_be_saved: boolean
    chat_has_protected_content: boolean
    is_self_destructing: boolean
  }
  media_album_id: number | null
  loopback_stream_url: string | null
}

export interface SavedConnectionConfig {
  api_id: number
  api_hash: string
  proxy_url: string | null
  download_dir: string
}

export interface RustAppSettings {
  player: PlayerId
  custom_player_paths: Record<string, string>
  notify_on_done: boolean
  open_folder_on_done: boolean
  close_behavior: 'minimize' | 'quit' | 'tray'
  clipboard_watch: boolean
  auto_resume_list: boolean
  filename_pattern: string
  naming_schema_version?: number
  max_concurrent_tasks: number
  workers_per_task: number
  web_video_quality: DownloadQuality
  web_proxy_policy: 'auto' | 'always' | 'direct'
  web_cookies_browser: 'none' | 'firefox' | 'edge' | 'chrome' | 'brave' | 'chromium' | 'vivaldi' | 'opera' | 'safari' | 'file'
  web_cookies_profile?: string
  web_cookies_file: string
  web_platform_cookies?: Record<string, string>
  custom_yt_dlp_path: string
  organize_by_source: boolean
  default_play_mode: 'internal' | 'external'
  tg_flood_auto_retry: boolean
  language: string
  privacy_mode: boolean
  privacy_hover_peek: boolean
  boss_hotkey: string
  boss_auto_privacy: boolean
  theme?: 'dark' | 'light' | 'system'
  download_dir?: string
}

export interface ImportedLocalMediaPayload {
  descriptor: RustMediaDescriptor
  local_path: string
  cover_url: string | null
  owned_media_seq?: number
  managed_copy?: boolean
}

export interface PersistedTask {
  id: string
  media_id: string
  status: string
  received: number
  total: number
  queued_at: number
  created_at: number
  finished_at: number | null
  resume_at: number | null
  interrupted: boolean
  error: string | null
  local_path: string | null
  requested_quality?: string | null
}

export interface PersistedTgAccountArchive {
  media_items: RustMediaDescriptor[]
  tasks: PersistedTask[]
}

export interface PersistedUiState {
  media_items: RustMediaDescriptor[]
  tasks: PersistedTask[]
  selected_id: string | null
  active_tg_uid?: number | null
  tg_account_archives?: Record<string, PersistedTgAccountArchive>
}

export interface BootstrapPayload {
  edition: AppEdition
  platform_os: string
  is_mobile: boolean
  ui_session_epoch?: number
  owned_media_seq?: number
  managed_copy_ids?: string[]
  auth_state: RustAuthState
  home_dc: number
  saved_accounts?: SavedTelegramAccount[]
  auth_epoch?: number
  saved_config: SavedConnectionConfig | null
  bridge_addr: string
  local_media_addr: string
  memory: MemoryTelemetry
  concurrency: [number, number]
  settings: RustAppSettings
  ui_state: PersistedUiState
  ui_state_load_error?: string | null
  detected_proxies: DetectedProxy[]
  detected_players: DetectedPlayer[]
  disk_free_bytes: number
  cover_urls: Record<string, string>
  local_paths?: Record<string, string>
  multi_platform: MultiPlatformStatus
  quota: DailyQuotaSnapshot
}

export interface LocalFileMeta {
  exists: boolean
  size_bytes: number
  modified_ms: number
  /** When exists is false, only true confirms absence. Older backends may omit this flag. */
  missing_confirmed?: boolean
}

export const isConfirmedMissing = (info?: LocalFileMeta) =>
  info?.exists === false && info.missing_confirmed === true

export interface RemoveMediaCacheOutcome {
  /** Files and cache directories removed, not the number of successful media IDs. */
  removed_count: number
  failed_media_ids: string[]
}

export interface ProxyTestResult {
  ok: boolean
  dc: number
  latency_ms: number | null
  error: string | null
}

export interface TransferProgressEvent {
  media_id: string
  downloaded_bytes: number
  total_bytes: number
  speed_bps: number
  phase: 'queued' | 'downloading' | 'paused' | 'completed'
  active_workers: number
}

export interface DownloadFinishedEvent {
  media_id: string
  path: string
  size_bytes: number
  thumb_url: string | null
  owned_media_seq?: number
}

export interface DownloadFailedEvent {
  media_id: string
  paused_or_cancelled: boolean
  error: string
}

export interface ThumbnailReadyEvent {
  media_id: string
  thumb_url: string
}

export function proxyConfigToUrl(p: ProxyConfig): string | null {
  if (p.mode === 'none') return null
  if (p.mode === 'clash') return 'socks5://127.0.0.1:7890'
  if (p.mode === 'v2rayn') return 'socks5://127.0.0.1:10808'
  const rawHost = p.host.trim() || '127.0.0.1'
  const host = rawHost.includes(':') && !rawHost.startsWith('[') ? `[${rawHost}]` : rawHost
  const port = p.port.trim() || '7890'
  return `${p.protocol}://${host}:${port}`
}

export function proxyUrlToConfig(url?: string | null): ProxyConfig {
  if (!url || !url.trim()) {
    return { mode: 'none', host: '127.0.0.1', port: '7890', protocol: 'socks5' }
  }
  const trimmed = url.trim()
  const protocol: ProxyConfig['protocol'] = trimmed.toLowerCase().startsWith('http://') ? 'http' : 'socks5'
  let host = '127.0.0.1'
  let port = '7890'
  try {
    const parsed = new URL(trimmed.includes('://') ? trimmed : `${protocol}://${trimmed}`)
    host = parsed.hostname || host
    port = parsed.port || port
  } catch {
    const clean = trimmed.replace(/^(socks5|http|https|socks):\/\//i, '').replace(/\/+$/, '')
    const bracketMatch = clean.match(/^\[([^\]]+)\](?::(\d+))?$/)
    if (bracketMatch) {
      host = `[${bracketMatch[1]}]`
      port = bracketMatch[2] || port
    } else {
      const lastColon = clean.lastIndexOf(':')
      if (lastColon > 0 && /^\d+$/.test(clean.slice(lastColon + 1))) {
        host = clean.slice(0, lastColon) || host
        port = clean.slice(lastColon + 1) || port
      } else if (clean) {
        host = clean
      }
    }
  }
  if ((host === '127.0.0.1' || host === 'localhost') && port === '7890' && protocol === 'socks5') {
    return { mode: 'clash', host: '127.0.0.1', port, protocol }
  }
  if ((host === '127.0.0.1' || host === 'localhost') && port === '10808' && protocol === 'socks5') {
    return { mode: 'v2rayn', host: '127.0.0.1', port, protocol }
  }
  return { mode: 'custom', host, port, protocol }
}

export function authStateToAccount(auth: RustAuthState, homeDc: number): Account | null {
  if (auth.state !== 'authorized') return null
  const name = auth.display_name?.trim() || auth.username || `ID ${auth.user_id}`
  const initials = [...name][0]?.toUpperCase() || 'T'
  return {
    userId: auth.user_id,
    name,
    username: auth.username || `id${auth.user_id}`,
    dc: homeDc || 5,
    initials,
  }
}

export function makeCoverDataUri(opts: {
  title: string
  width: number
  height: number
  dc: number
  platformName?: string
  isPrivate: boolean
  isSaved: boolean
}) {
  const hueA = opts.isSaved ? '#2563eb' : opts.isPrivate ? '#6366f1' : '#0ea5e9'
  const hueB = opts.isPrivate ? '#1e1b4b' : '#0f172a'
  const badge = opts.height >= 2160 ? '4K UHD' : opts.height >= 1440 ? '2K QHD' : opts.height >= 1080 ? '1080P FHD' : 'HD VIDEO'
  const subLabel = opts.platformName
    ? `${opts.platformName} · ${opts.width}×${opts.height}`
    : `MTProto DC${opts.dc} · ${opts.width}×${opts.height}`
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360" viewBox="0 0 640 360">
    <defs>
      <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0%" stop-color="#0b101b"/>
        <stop offset="55%" stop-color="${hueB}"/>
        <stop offset="100%" stop-color="#090b10"/>
      </linearGradient>
      <radialGradient id="glow" cx="72%" cy="28%" r="60%">
        <stop offset="0%" stop-color="${hueA}" stop-opacity="0.34"/>
        <stop offset="100%" stop-color="${hueA}" stop-opacity="0"/>
      </radialGradient>
    </defs>
    <rect width="640" height="360" fill="url(#bg)"/>
    <rect width="640" height="360" fill="url(#glow)"/>
    <path d="M0 245 H210 L234 245 L254 195 L278 282 L302 214 L322 245 H640" fill="none" stroke="${hueA}" stroke-opacity="0.35" stroke-width="2.5" stroke-linejoin="round"/>
    <text x="320" y="168" text-anchor="middle" fill="#e2e8f0" fill-opacity="0.22" font-family="Consolas, monospace" font-size="22" font-weight="700" letter-spacing="4">${badge}</text>
    <text x="320" y="196" text-anchor="middle" fill="#94a3b8" fill-opacity="0.38" font-family="Consolas, monospace" font-size="13">${subLabel}</text>
  </svg>`
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`
}

function inferPlatformId(d: RustMediaDescriptor): PlatformId {
  if (d.media_id.startsWith('local:')) return 'local'
  if (d.media_id.startsWith('direct:') || d.media_id.startsWith('hls:')) return 'direct'
  if (d.media_id.startsWith('ext:tgweb_img:')) return 'telegram'
  if (d.media_id.startsWith('ext:')) {
    const seg = d.media_id.split(':')[1] as PlatformId | undefined
    if (seg) return seg
  }
  const detected = detectLink(d.original_link).platform
  return detected ?? 'telegram'
}

function parseMediaSource(d: RustMediaDescriptor, platform: PlatformId): MediaSource {
  const label = d.source_label || ''
  if (platform === 'local') {
    return { kind: 'chat', handle: 'local:device', name: '本地导入' }
  }
  if (platform === 'direct') {
    const host = label.split(' · ')[1] || 'HTTP 直链'
    return { kind: 'channel', handle: `direct:${host}`, name: host }
  }
  if (platform !== 'telegram') {
    const pName = platformById(platform).name
    const parts = label.split(' · ')
    const creator = parts.length > 1 ? parts.slice(1).join(' · ') : pName
    return {
      kind: 'channel',
      handle: `platform:${platform}`,
      name: creator || pName,
    }
  }
  if (label.includes('收藏夹') || d.original_link.toLowerCase().includes('tg://saved')) {
    return { kind: 'saved', handle: 'Saved Messages', name: '收藏夹' }
  }
  const cMatch = d.original_link.match(/t\.me\/c\/(\d+)/i)
  if (cMatch || label.includes('私密')) {
    const handle = cMatch ? `c/${cMatch[1]}` : label
    return { kind: 'group', handle, name: label.replace(/^私密群组\s*/, '') || handle }
  }
  const uMatch = d.original_link.match(/t\.me\/(?:s\/)?([a-zA-Z][\w]{3,31})/i)
  if (uMatch) {
    const handle = `@${uMatch[1]}`
    return { kind: 'channel', handle, name: label.replace(/^公开频道\s*/, '') || handle }
  }
  return { kind: 'chat', handle: label || 'Telegram', name: label || 'Telegram' }
}

export function descriptorToMediaItem(
  d: RustMediaDescriptor,
  coverUrl?: string,
  localPath?: string,
): MediaItem {
  const platform = inferPlatformId(d)
  const pDef = platformById(platform)
  const source = parseMediaSource(d, platform)
  const isImage = isImageMimeOrName(d.video.mime_type, d.video.file_name)
  const w = d.video.width || (isImage ? 0 : 1920)
  const h = d.video.height || (isImage ? 0 : 1080)
  const cleanUrl = d.original_link?.startsWith('tg://')
    ? undefined
    : d.original_link?.replace(/^https?:\/\//i, '') || undefined

  return {
    id: d.media_id,
    mediaKind: isImage ? 'image' : 'video',
    platform,
    title: d.title || d.video.file_name,
    fileName: d.video.file_name,
    source,
    url: cleanUrl,
    chatId: d.chat_id,
    width: w,
    height: h,
    fps: isImage ? 0 : 30,
    sizeBytes: d.video.file_size_bytes,
    duration: isImage ? 0 : Math.max(1, d.video.duration_secs),
    codec: isImage
      ? (d.video.video_codec || 'IMAGE').toUpperCase()
      : `${d.video.video_codec} · ${d.video.audio_codec}`,
    dc: d.video.dc_id || (platform === 'telegram' ? 5 : 0),
    messageId: d.message_id,
    postedAt:
      platform === 'telegram'
        ? isImage
          ? 'Telegram 云端图片'
          : 'Telegram 云端消息'
        : isImage
          ? `${pDef.name} 在线图片`
          : `${pDef.name} 在线视频`,
    thumb:
      coverUrl ||
      makeCoverDataUri({
        title: d.title,
        width: w || 1280,
        height: h || 720,
        dc: d.video.dc_id || 5,
        platformName: platform === 'telegram' ? undefined : pDef.name,
        isPrivate: source.kind === 'group',
        isSaved: source.kind === 'saved',
      }),
    loopbackStreamUrl: d.loopback_stream_url ?? undefined,
    localPath,
    protected: d.protection.chat_has_protected_content || !d.protection.can_be_saved,
    selfDestruct: d.protection.is_self_destructing,
  }
}

export const backend = {
  isTauri: isTauriEnv,

  winMinimize: () => (isTauriEnv() ? invoke<void>('win_minimize') : Promise.resolve()),
  winToggleMaximize: () => (isTauriEnv() ? invoke<boolean>('win_toggle_maximize') : Promise.resolve(false)),
  winClose: () => (isTauriEnv() ? invoke<void>('win_close') : Promise.resolve()),
  winBossHide: () => (isTauriEnv() ? invoke<boolean>('win_boss_hide') : Promise.resolve(false)),
  winSetPrivacyTitle: (privateMode: boolean) =>
    isTauriEnv() ? invoke<void>('win_set_privacy_title', { privateMode }) : Promise.resolve(),

  getBootstrapState: () => invoke<BootstrapPayload>('get_bootstrap_state'),
  getMultiPlatformStatus: () => invoke<MultiPlatformStatus>('get_multi_platform_status_cmd'),
  saveAppSettings: (settings: RustAppSettings) => invoke<RustAppSettings>('save_app_settings', { settings }),
  setDownloadDir: (downloadDir: string) =>
    isTauriEnv() ? invoke<string>('set_download_dir_cmd', { downloadDir }) : Promise.resolve(downloadDir),
  saveUiState: (
    uiState: PersistedUiState,
    sessionEpoch?: number,
    revision?: number,
    ownedMediaSeq?: number,
  ) =>
    isTauriEnv()
      ? invoke<void>('save_ui_state_cmd', {
          uiState,
          sessionEpoch: sessionEpoch ?? null,
          revision: revision ?? null,
          ownedMediaSeq: ownedMediaSeq ?? null,
        })
      : Promise.resolve(),
  pickDirectory: (initial?: string) => invoke<string | null>('pick_directory', { initial: initial ?? null }),
  pickExecutable: (initial?: string) => invoke<string | null>('pick_executable', { initial: initial ?? null }),
  pickCookiesFile: (initial?: string) => invoke<string | null>('pick_cookies_file', { initial: initial ?? null }),
  pickLocalVideo: (initial?: string) => invoke<string | null>('pick_local_video_cmd', { initial: initial ?? null }),
  pickLocalVideos: (initial?: string) => invoke<string[]>('pick_local_videos_cmd', { initial: initial ?? null }),
  checkLocalFilesMeta: (paths: string[]): Promise<LocalFileMeta[]> =>
    isTauriEnv()
      ? invoke<LocalFileMeta[]>('check_local_files_meta_cmd', { paths })
      : Promise.resolve(paths.map(() => ({ exists: true, size_bytes: 0, modified_ms: 0, missing_confirmed: false }))),
  importLocalVideoPath: (path: string) => invoke<ImportedLocalMediaPayload>('import_local_video_path_cmd', { path }),
  importLocalVideoBytes: (fileName: string, bytes: number[]) =>
    invoke<ImportedLocalMediaPayload>('import_local_video_bytes_cmd', { fileName, bytes }),
  beginImportLocalVideo: (fileName: string, totalBytes: number) =>
    invoke<string>('begin_import_local_video_cmd', { fileName, totalBytes }),
  appendImportLocalVideoChunk: (uploadId: string, chunk: Uint8Array | number[]) =>
    invoke<number>('append_import_local_video_chunk_cmd', { uploadId, chunk }),
  finishImportLocalVideo: (uploadId: string) =>
    invoke<ImportedLocalMediaPayload>('finish_import_local_video_cmd', { uploadId }),
  abortImportLocalVideo: (uploadId: string) =>
    invoke<void>('abort_import_local_video_cmd', { uploadId }),
  getDiskFreeBytes: (path: string) => invoke<number>('get_disk_free_bytes_cmd', { path }),
  readLicensesText: () => invoke<string>('read_licenses_text'),

  detectLocalProxies: () => invoke<DetectedProxy[]>('detect_local_proxies_cmd'),
  testProxyConnection: (proxyUrl: string | null) =>
    invoke<ProxyTestResult>('test_proxy_connection_cmd', { proxyUrl }),

  connectTelegram: (req: {
    api_id: number
    api_hash: string
    proxy_url: string | null
    download_dir: string
  }) => invoke<AuthEventPayload>('connect_telegram_cmd', { req }),
  exportOrPollQrLogin: () => invoke<AuthEventPayload>('export_or_poll_qr_login_cmd'),
  sendPhoneCode: (phone: string) => invoke<AuthEventPayload>('send_phone_code_cmd', { phone }),
  verifyPhoneCode: (code: string) => invoke<AuthEventPayload>('verify_phone_code_cmd', { code }),
  verify2faPassword: (password: string) => invoke<AuthEventPayload>('verify_2fa_password_cmd', { password }),
  logoutTelegram: () => invoke<AuthEventPayload>('logout_telegram_cmd'),
  listSavedTelegramAccounts: () =>
    isTauriEnv()
      ? invoke<SavedTelegramAccount[]>('list_saved_telegram_accounts_cmd')
      : Promise.resolve([]),
  beginAddTelegramAccount: () =>
    invoke<AuthEventPayload>('begin_add_telegram_account_cmd'),
  switchTelegramAccount: (userId: number) =>
    invoke<AuthEventPayload>('switch_telegram_account_cmd', { userId }),
  removeSavedTelegramAccount: (userId: number) =>
    invoke<AuthEventPayload>('remove_saved_telegram_account_cmd', { userId }),

  resolveLink: (rawUrl: string) => invoke<RustMediaDescriptor[]>('resolve_link_cmd', { rawUrl }),
  listJoinedChats: () => invoke<JoinedChatSummary[]>('list_joined_chats_cmd'),
  scanChatVideos: (args: {
    chatId: number
    limit: number
    minSizeMb: number
    keyword: string
    mediaKind?: 'all' | 'video' | 'image'
  }) =>
    invoke<RustMediaDescriptor[]>('scan_chat_videos_cmd', {
      chatId: args.chatId,
      limit: args.limit,
      minSizeMb: args.minSizeMb,
      keyword: args.keyword,
      mediaKind: args.mediaKind && args.mediaKind !== 'all' ? args.mediaKind : null,
    }),
  syncSavedMessages: () => invoke<RustMediaDescriptor[]>('sync_saved_messages_cmd'),
  trimMemory: (level: 'normal' | 'moderate' | 'critical') =>
    invoke<MemoryTelemetry>('trim_memory_cmd', { level }),

  startDownload: (args: {
    mediaId: string
    originalLink: string
    isSaved: boolean
    fileName: string
    sourceLabel?: string
    title?: string
    qualityOverride?: DownloadQuality | null
  }) =>
    invoke<void>('start_download_cmd', {
      ...args,
      qualityOverride: args.qualityOverride ?? null,
    }),
  pauseDownload: (mediaId: string) => invoke<void>('pause_download_cmd', { mediaId }),
  cancelDownload: (mediaId: string, fileName?: string, sourceLabel?: string, title?: string) =>
    invoke<void>('cancel_download_cmd', {
      mediaId,
      fileName: fileName ?? null,
      sourceLabel: sourceLabel ?? null,
      title: title ?? null,
    }),
  setDownloadConcurrency: (maxTasks: number, workersPerTask: number) =>
    invoke<[number, number]>('set_download_concurrency_cmd', { maxTasks, workersPerTask }),
  getResumeBitmap: (
    fileName: string,
    downloadDir?: string,
    opts?: { mediaId?: string; sourceLabel?: string; title?: string },
  ) =>
    invoke<ResumeBitmapInfo | null>('get_resume_bitmap_cmd', {
      fileName,
      downloadDir: downloadDir ?? null,
      mediaId: opts?.mediaId ?? null,
      sourceLabel: opts?.sourceLabel ?? null,
      title: opts?.title ?? null,
    }),

  prepareStreamPlayback: (args: {
    mediaId: string
    originalLink: string
    isSaved: boolean
    fileName: string
    localPath?: string | null
  }) =>
    invoke<StreamPlaybackPayload>('prepare_stream_playback_cmd', {
      ...args,
      localPath: args.localPath ?? null,
    }),

  detectPlayers: () => invoke<DetectedPlayer[]>('detect_players_cmd'),
  launchPlayer: (playerId: PlayerId, target: string) =>
    invoke<void>('launch_player_cmd', { playerId, target }),
  revealInExplorer: (path: string) => invoke<void>('reveal_in_explorer_cmd', { path }),
  trashLocalFile: (path: string, outputPath?: string | null) =>
    invoke<void>('trash_local_file_cmd', { path, outputPath: outputPath ?? null }),
  openLocalFile: (path: string) => invoke<void>('open_local_file_cmd', { path }),
  openExternalUrl: (url: string) => invoke<void>('open_external_url_cmd', { url }),

  ensureMediaThumbnail: (mediaId: string, localPath?: string | null, originalLink?: string | null) =>
    invoke<string | null>('ensure_media_thumbnail_cmd', {
      mediaId,
      localPath: localPath ?? null,
      originalLink: originalLink ?? null,
    }),

  getQuotaStatus: () => invoke<DailyQuotaSnapshot>('get_quota_status_cmd'),
  resetDailyQuotaVault: () => invoke<DailyQuotaSnapshot>('reset_daily_quota_vault_cmd'),
  getCacheStats: () => invoke<CacheStatsPayload>('get_cache_stats_cmd'),
  clearAppCache: (includeIncompleteParts = true) =>
    invoke<CacheClearResult>('clear_app_cache_cmd', { includeIncompleteParts }),
  removeMediaCache: (mediaIds: string[], deleteManagedCopies = false, forgetMissingManaged = false) =>
    invoke<RemoveMediaCacheOutcome>('remove_media_cache_cmd', { mediaIds, deleteManagedCopies, forgetMissingManaged }),
  exportToPublicMedia: (path: string) =>
    invoke<string>('export_to_public_media_cmd', { path }),

  on: <T,>(event: string, cb: (payload: T) => void): Promise<UnlistenFn> => {
    if (!isTauriEnv()) return Promise.resolve(() => {})
    return listen<T>(event, (e) => cb(e.payload))
  },
}
