import { createContext, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react'
import {
  authStateToAccount,
  backend,
  descriptorToMediaItem,
  isConfirmedMissing,
  proxyConfigToUrl,
  proxyUrlToConfig,
  type AuthEventPayload,
  type DownloadFailedEvent,
  type DownloadFinishedEvent,
  type PersistedTask,
  type PersistedTgAccountArchive,
  type RustAppSettings,
  type RustAuthState,
  type RustMediaDescriptor,
  type SavedConnectionConfig,
  type ThumbnailReadyEvent,
  type TransferProgressEvent,
} from '@/lib/backend'
import { detectLinks, platformById } from '@/lib/platforms'
import {
  resolveAuthTransition,
  resolveExplicitArchiveKey,
  resolveInitialCatalogOwnerUid,
} from '@/lib/tgAccountState'
import { maskPrivacyFileName, maskPrivacyPath, maskPrivacyTitle, maskPrivacyUrl, scrubPrivacyDiagnostic } from '@/lib/privacy'
import {
  applyDocumentTheme,
  getSystemTheme,
  normalizeThemeMode,
  resolveTheme,
  type ResolvedTheme,
  type ThemeMode,
} from '@/lib/theme'
import type {
  Account,
  AppEdition,
  DailyQuotaSnapshot,
  DetectedPlayer,
  DetectedProxy,
  DownloadQuality,
  DownloadTask,
  MediaItem,
  MemoryTelemetry,
  MultiPlatformStatus,
  PlatformId,
  PlayerId,
  ProxyConfig,
  ResolvedBatch,
  ResumeBitmapInfo,
  SavedTelegramAccount,
  TaskStatus,
} from '@/types'

export type View = 'workbench' | 'downloads' | 'settings'
export type OnboardingStep = 'platform' | 'config' | 'login' | 'done'
export type SettingsSection = 'general' | 'accounts' | 'network' | 'downloads' | 'player' | 'about'
export type BannerTone = 'loading' | 'success' | 'error' | 'warning' | 'info'

export interface UIAction {
  label: string
  run: () => void
}
export interface Banner {
  id: number
  tone: BannerTone
  title: string
  detail?: string
  action?: UIAction
  sticky?: boolean
}
export interface Toast {
  id: number
  mediaId?: string
  scope?: WorkbenchScope | 'all'
  kind: 'system' | 'inline'
  slot?: string
  title: string
  body?: string
  thumb?: string
  tone?: 'ok' | 'info' | 'bad'
  actions?: UIAction[]
}
export interface ErrorInfo {
  title: string
  message: string
  kind?: 'error' | 'confirm'
  cancelLabel?: string
  code?: string
  log?: string
  suggestions?: string[]
  primary?: UIAction
}

export const PLAYER_NAMES: Record<PlayerId, string> = {
  potplayer: 'PotPlayer',
  vlc: 'VLC',
  mpv: 'MPV',
  system: '系统默认播放器',
}

const MAX_TITLE_STEM_CHARS = 36

function splitKnownVideoExt(name: string): [string, string] {
  const m = name.trim().match(/^(.*)\.(mp4|mkv|mov|webm|avi|flv|m4v|ts|mpg|mpeg|3gp|m3u8|m4a|mp3|jpe?g|png|webp|gif|bmp|avif|heic|heif)$/i)
  if (m && m[1]) return [m[1], `.${m[2].toLowerCase()}`]
  return [name.trim(), '.mp4']
}

function formatTitleStemWithEllipsis(raw: string, maxChars: number): string {
  const firstLine =
    raw
      .split(/\r?\n/)
      .map((l) => l.trim())
      .find(Boolean) ?? ''
  const sanitized = firstLine
    .replace(/[<>:"/\\|?*]/g, '_')
    .replace(/\s+/g, ' ')
    .trim()
    .replace(/^\.+/, '')
    .trim()
  const preEllipsized = /(?:\u2026|\.{2,})$/.test(sanitized)
  const body = sanitized.replace(/[\s.\u2026]+$/, '')
  if (!body) return 'video'
  const chars = Array.from(body)
  if (chars.length > maxChars) {
    const cut = chars.slice(0, maxChars).join('').replace(/[\s._\-\u2026]+$/, '')
    return `${cut || chars.slice(0, maxChars).join('')}\u2026`
  }
  return preEllipsized ? `${body}\u2026` : body
}

function computeDisplayFileName(
  raw: RustMediaDescriptor,
  settings: RustAppSettings,
  localPath?: string,
): string {
  if (localPath) {
    const base = localPath.split(/[\\/]/).pop()
    if (base) return base
  }
  const [rawStem, ext] = splitKnownVideoExt(raw.video.file_name || 'video.mp4')
  const titleSrc = raw.title?.trim() ? raw.title : rawStem
  const titleStem = formatTitleStemWithEllipsis(titleSrc, MAX_TITLE_STEM_CHARS)
  const origStem = formatTitleStemWithEllipsis(rawStem, 48)
  const srcLabel = (raw.source_label || '').trim()
  const srcTag = srcLabel.includes('收藏夹')
    ? 'Telegram 收藏夹'
    : srcLabel.replace(/^私密群组\s*/, '').replace(/^公开频道\s*/, '').split(' · ')[0] || '默认分组'
  const idStr = raw.message_id > 0 ? String(raw.message_id) : 'media'

  switch ((settings.filename_pattern || '{title}').trim()) {
    case '':
    case '{title}':
      return `${titleStem}${ext}`
    case '[{source}] {title}':
      return `[${srcTag}] ${titleStem}${ext}`
    case '{id}_{title}':
      return `${idStr}_${titleStem}${ext}`
    case '[{source}] {fileName}':
      return `[${srcTag}] ${origStem}${ext}`
    case '{id}_{fileName}':
      return `${idStr}_${origStem}${ext}`
    default:
      return `${origStem}${ext}`
  }
}

export const filePath = (m: MediaItem, dir: string) =>
  m.localPath || `${dir.replace(/[\\/]+$/, '')}\\${m.fileName}`

const DEFAULT_SETTINGS: RustAppSettings = {
  player: 'potplayer',
  custom_player_paths: {},
  notify_on_done: true,
  open_folder_on_done: false,
  close_behavior: 'quit',
  clipboard_watch: true,
  auto_resume_list: true,
  filename_pattern: '{title}',
  naming_schema_version: 2,
  max_concurrent_tasks: 2,
  workers_per_task: 8,
  web_video_quality: '1080',
  web_proxy_policy: 'auto',
  web_cookies_browser: 'none',
  web_cookies_profile: '',
  web_cookies_file: '',
  web_platform_cookies: {},
  custom_yt_dlp_path: '',
  organize_by_source: false,
  default_play_mode: 'internal',
  tg_flood_auto_retry: true,
  language: 'zh-CN',
  privacy_mode: false,
  privacy_hover_peek: false,
  boss_hotkey: 'Alt+Q',
  boss_auto_privacy: true,
  theme: 'dark',
}

const DEFAULT_QUOTA: DailyQuotaSnapshot = {
  daily_limit: 2,
  daily_used: 0,
  daily_remaining: 2,
  day_label: '',
  reset_hint: '北京时间 00:00 自动重置',
  encrypted_vault_active: true,
  status_warning: null,
}

const DEFAULT_MULTI_PLATFORM: MultiPlatformStatus = {
  available: false,
  yt_dlp_path: null,
  yt_dlp_version: null,
  ffmpeg_available: false,
  node_available: false,
  detected_browsers: [],
}

const DEFAULT_MEMORY: MemoryTelemetry = {
  used_bytes: 0,
  max_budget_bytes: 64 * 1024 * 1024,
  slab_size_bytes: 512 * 1024,
  cached_slabs: 0,
  cache_hits: 0,
  cache_misses: 0,
  evictions: 0,
}

export type WorkbenchScope = 'session' | 'history'

interface Store {
  bootstrapped: boolean
  edition: AppEdition
  platformOs: string
  isMobileOs: boolean
  isMobileLayout: boolean
  mobileInspectorOpen: boolean
  setMobileInspectorOpen: (open: boolean) => void
  view: View
  onboarding: OnboardingStep | null
  authState: RustAuthState
  account: Account | null
  savedAccounts: SavedTelegramAccount[]
  homeDc: number
  latencyMs: number | null
  savedConfig: SavedConnectionConfig | null
  configured: boolean
  mediaIds: string[]
  sessionMediaIds: string[]
  currentMediaIds: string[]
  historyMediaIds: string[]
  isMediaVisible: (id: string) => boolean
  workbenchScope: WorkbenchScope
  historyDrawerOpen: boolean
  mediaById: Record<string, MediaItem>
  fresh: string[]
  latestBatch: ResolvedBatch | null
  batchFilterId: string | null
  selectedId: string | null
  sourceFilter: string | null
  linkText: string
  parsing: { count: number } | null
  syncing: boolean
  tasks: DownloadTask[]
  concurrency: number
  workersPerTask: number
  notify: boolean
  privacyMode: boolean
  privacyHoverPeek: boolean
  themeMode: ThemeMode
  resolvedTheme: ResolvedTheme
  sidebarCollapsed: boolean
  inspectorOpen: boolean
  inspectorPinned: boolean
  queueDrawerOpen: boolean
  banner: Banner | null
  dialog: ErrorInfo | null
  toasts: Toast[]
  streamSession: { mediaId: string; pip: boolean } | null
  chatBrowserOpen: boolean
  settingsSection: SettingsSection
  proxy: ProxyConfig
  downloadDir: string
  player: PlayerId
  settings: RustAppSettings
  detectedProxies: DetectedProxy[]
  detectedPlayers: DetectedPlayer[]
  multiPlatform: MultiPlatformStatus
  bridgeAddr: string
  memory: MemoryTelemetry
  diskFreeBytes: number
  fileMetaById: Record<string, { sizeBytes: number; modifiedMs: number }>
  refreshingMedia: boolean
  quota: DailyQuotaSnapshot
  quotaOpen: boolean

  navigate: (v: View) => void
  select: (id: string | null) => void
  setSourceFilter: (h: string | null) => void
  setLinkText: (t: string) => void
  parse: (text: string) => void
  importLocalVideo: () => Promise<void>
  importLocalVideoFile: (file: File) => Promise<void>
  refreshMediaList: (opts?: { silent?: boolean }) => Promise<void>
  syncSaved: () => void
  removeMedia: (id: string) => void
  removeManyMedia: (ids: string[]) => void
  removeMediaAndTrashFile: (id: string) => Promise<void>
  importDescriptors: (list: RustMediaDescriptor[], autoDownload?: boolean) => void
  enqueue: (mediaId: string, qualityOverride?: DownloadQuality) => void
  enqueueMany: (ids: string[], qualityOverride?: DownloadQuality) => number
  setBatchFilterId: (id: string | null) => void
  dismissLatestBatch: (batchId?: string) => void
  getBatchById: (batchId: string) => ResolvedBatch | null
  batchForMedia: (mediaId: string) => ResolvedBatch | null
  pause: (id: string) => void
  resume: (id: string) => void
  cancel: (id: string) => void
  prioritize: (id: string) => void
  removeTask: (id: string) => void
  pauseAll: () => void
  startAll: () => void
  resumeInterrupted: () => void
  clearDone: () => void
  setConcurrency: (n: number) => void
  setWorkersPerTask: (n: number) => void
  setNotify: (b: boolean) => void
  updateSettings: (patch: Partial<RustAppSettings>) => void
  refreshProxies: () => Promise<DetectedProxy[]>
  refreshPlayers: () => Promise<DetectedPlayer[]>
  refreshMultiPlatform: () => Promise<MultiPlatformStatus>
  refreshDiskFree: (dir: string) => Promise<void>
  trimMemory: () => Promise<void>
  getResumeBitmapFor: (mediaId: string, fallbackFileName: string, fallbackTitle?: string) => Promise<ResumeBitmapInfo | null>
  taskFor: (mediaId: string) => DownloadTask | undefined
  queuePosition: (taskId: string) => number
  openChatBrowser: () => void
  closeChatBrowser: () => void
  quickConnectQr: () => Promise<void>
  openOnboarding: (step?: OnboardingStep) => void
  setOnboardingStep: (step: OnboardingStep) => void
  closeOnboarding: () => void
  applyAuthResult: (res: AuthEventPayload, latMs?: number) => void
  connectConfig: (apiId: number, apiHash: string, proxy: ProxyConfig, dir: string) => Promise<AuthEventPayload>
  beginAddTelegramAccount: () => Promise<void>
  switchTelegramAccount: (userId: number) => Promise<void>
  removeSavedTelegramAccount: (userId: number) => Promise<void>
  finishOnboarding: () => void
  logout: () => void
  openSettings: (section?: SettingsSection) => void
  setSettingsSection: (s: SettingsSection) => void
  setProxy: (p: ProxyConfig) => void
  setDownloadDir: (d: string) => void
  setPlayer: (p: PlayerId) => void
  showBanner: (b: Omit<Banner, 'id'>) => void
  dismissBanner: () => void
  pushToast: (t: Omit<Toast, 'id'>) => void
  dismissToast: (id: number) => void
  muteCompletionNotifications: () => void
  togglePrivacyMode: (force?: boolean) => void
  triggerBossHide: () => void
  setTheme: (mode: ThemeMode) => void
  cycleTheme: () => void
  setSidebarCollapsed: (v: boolean) => void
  toggleSidebarCollapsed: () => void
  setInspectorOpen: (v: boolean) => void
  setInspectorPinned: (v: boolean) => void
  openInspector: (mediaId?: string) => void
  setQueueDrawerOpen: (v: boolean) => void
  setHistoryDrawerOpen: (v: boolean) => void
  setWorkbenchScope: (scope: WorkbenchScope) => void
  promoteHistoryToSession: (ids: string[], opts?: { focus?: boolean; closeDrawer?: boolean }) => void
  archiveSessionToHistory: (ids?: string[]) => void
  clearHistoryArchive: () => void
  openDialog: (d: ErrorInfo) => void
  closeDialog: () => void
  reveal: (path: string) => void
  openFile: (m: MediaItem, explicitPath?: string) => void
  playStream: (m: MediaItem) => void
  playMedia: (m: MediaItem, forceMode?: 'internal' | 'external', startPip?: boolean) => void
  setStreamPip: (pip: boolean) => void
  closeStream: () => void
  openExternal: (url: string) => void
  setQuotaOpen: (open: boolean) => void
  refreshQuota: () => Promise<DailyQuotaSnapshot>
  applyQuota: (snap: DailyQuotaSnapshot) => void
}

export type AppStore = Omit<Store, 'tasks'> & { tasksStructureKey: string }

interface TasksSnapshot {
  tasks: DownloadTask[]
  byMedia: Map<string, DownloadTask>
  queuePos: Map<string, number>
  activeCount: number
  structureKey: string
}

function buildTasksSnapshot(tasks: DownloadTask[]): TasksSnapshot {
  const byMedia = new Map<string, DownloadTask>()
  const queued: DownloadTask[] = []
  let activeCount = 0
  const structParts: string[] = []
  for (const t of tasks) {
    byMedia.set(t.mediaId, t)
    if (t.status === 'downloading' || t.status === 'queued') activeCount++
    if (t.status === 'queued') queued.push(t)
    structParts.push(`${t.id}:${t.mediaId}:${t.status}:${t.localPath ?? ''}:${t.error ?? ''}:${t.interrupted ? 1 : 0}`)
  }
  queued.sort((a, b) => a.queuedAt - b.queuedAt)
  const queuePos = new Map<string, number>()
  queued.forEach((t, i) => queuePos.set(t.id, i + 1))
  return {
    tasks,
    byMedia,
    queuePos,
    activeCount,
    structureKey: structParts.join('|'),
  }
}

class TasksStore {
  snapshot: TasksSnapshot = buildTasksSnapshot([])
  private listeners = new Set<() => void>()

  subscribe = (listener: () => void) => {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  set = (updater: DownloadTask[] | ((prev: DownloadTask[]) => DownloadTask[])) => {
    const prev = this.snapshot.tasks
    const next = typeof updater === 'function' ? updater(prev) : updater
    if (next === prev) return this.snapshot
    this.snapshot = buildTasksSnapshot(next)
    for (const l of this.listeners) l()
    return this.snapshot
  }
}

const AppCtx = createContext<AppStore | null>(null)
const TasksStoreCtx = createContext<TasksStore | null>(null)

export function useAppStore(): AppStore {
  const s = useContext(AppCtx)
  if (!s) throw new Error('StoreProvider missing')
  return s
}

function useTasksStoreInstance(): TasksStore {
  const ts = useContext(TasksStoreCtx)
  if (!ts) throw new Error('StoreProvider missing')
  return ts
}

export function useTasks(): DownloadTask[] {
  const ts = useTasksStoreInstance()
  return useSyncExternalStore(ts.subscribe, () => ts.snapshot.tasks)
}

export function useTaskFor(mediaId: string): DownloadTask | undefined {
  const ts = useTasksStoreInstance()
  return useSyncExternalStore(ts.subscribe, () => ts.snapshot.byMedia.get(mediaId))
}

export function useQueuePosition(taskId?: string): number {
  const ts = useTasksStoreInstance()
  return useSyncExternalStore(ts.subscribe, () => (taskId ? ts.snapshot.queuePos.get(taskId) ?? 0 : 0))
}

export function useActiveTaskCount(): number {
  const ts = useTasksStoreInstance()
  const s = useAppStore()
  return useSyncExternalStore(ts.subscribe, () => {
    if (s.privacyMode || !ts.snapshot.activeCount) return 0
    return ts.snapshot.tasks.filter(
      (t) => (t.status === 'downloading' || t.status === 'queued') && s.isMediaVisible(t.mediaId),
    ).length
  })
}

export function useStore(): Store {
  const app = useAppStore()
  const tasks = useTasks()
  return useMemo(() => ({ ...app, tasks }), [app, tasks])
}

let seq = 100
const nid = () => ++seq
const uid = (prefix: string) =>
  typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
    ? `${prefix}-${crypto.randomUUID()}`
    : `${prefix}-${Date.now().toString(36)}-${(++seq).toString(36)}`

const BATCH_STORAGE_KEY = 'telepulse.resolved_batches.v1'

function loadStoredBatches(): Record<string, ResolvedBatch> {
  try {
    const raw = window.localStorage.getItem(BATCH_STORAGE_KEY)
    if (!raw) return {}
    const parsed = JSON.parse(raw) as Record<string, ResolvedBatch>
    if (!parsed || typeof parsed !== 'object') return {}
    return parsed
  } catch {
    return {}
  }
}

function saveStoredBatches(map: Record<string, ResolvedBatch>) {
  try {
    const entries = Object.values(map)
      .sort((a, b) => b.createdAt - a.createdAt)
      .slice(0, 40)
    const trimmed: Record<string, ResolvedBatch> = {}
    for (const b of entries) trimmed[b.id] = b
    window.localStorage.setItem(BATCH_STORAGE_KEY, JSON.stringify(trimmed))
  } catch {
    // ignore storage quota errors
  }
}

export function StoreProvider({ children }: { children: ReactNode }) {
  const [bootstrapped, setBootstrapped] = useState(false)
  const [edition] = useState<AppEdition>('oss')
  const [platformOs, setPlatformOs] = useState('windows')
  const [isMobileOs, setIsMobileOs] = useState(false)
  const [isCompactViewport, setIsCompactViewport] = useState(
    () => typeof window !== 'undefined' && window.innerWidth < 1024,
  )
  const [mobileInspectorOpen, setMobileInspectorOpenState] = useState(false)
  const [view, setView] = useState<View>('workbench')
  const [onboarding, setOnboarding] = useState<OnboardingStep | null>(null)
  const [authState, setAuthState] = useState<RustAuthState>({ state: 'logged_out' })
  const [savedAccounts, setSavedAccounts] = useState<SavedTelegramAccount[]>([])
  const [homeDc, setHomeDc] = useState(5)
  const [latencyMs, setLatencyMs] = useState<number | null>(null)
  const [savedConfig, setSavedConfig] = useState<SavedConnectionConfig | null>(null)

  const [rawMap, setRawMap] = useState<Record<string, RustMediaDescriptor>>({})
  const [coverUrls, setCoverUrls] = useState<Record<string, string>>({})
  const [localPaths, setLocalPaths] = useState<Record<string, string>>({})
  const [mediaIds, setMediaIds] = useState<string[]>([])
  const [sessionMediaIds, setSessionMediaIds] = useState<string[]>([])
  const [managedCopyIds, setManagedCopyIds] = useState<string[]>([])
  const [workbenchScope, setWorkbenchScopeState] = useState<WorkbenchScope>('session')
  const [fresh, setFresh] = useState<string[]>([])
  const [batchesById, setBatchesById] = useState<Record<string, ResolvedBatch>>(() => loadStoredBatches())
  const [latestBatchId, setLatestBatchId] = useState<string | null>(null)
  const [batchFilterId, setBatchFilterId] = useState<string | null>(null)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [sourceFilter, setSourceFilter] = useState<string | null>(null)
  const [linkText, setLinkText] = useState('')
  const [parsing, setParsing] = useState<{ count: number } | null>(null)
  const [syncing, setSyncing] = useState(false)
  const [refreshingMedia, setRefreshingMedia] = useState(false)
  const [fileMetaById, setFileMetaById] = useState<Record<string, { sizeBytes: number; modifiedMs: number }>>({})
  const refreshingMediaRef = useRef(false)

  const tasksStoreRef = useRef<TasksStore | null>(null)
  if (!tasksStoreRef.current) tasksStoreRef.current = new TasksStore()
  const tasksStore = tasksStoreRef.current
  const [tasksStructureKey, setTasksStructureKey] = useState('')
  const [settings, setSettings] = useState<RustAppSettings>(DEFAULT_SETTINGS)
  const [proxy, setProxy] = useState<ProxyConfig>({ mode: 'clash', host: '127.0.0.1', port: '7890', protocol: 'socks5' })
  const [downloadDir, setDownloadDir] = useState('')
  const [detectedProxies, setDetectedProxies] = useState<DetectedProxy[]>([])
  const [detectedPlayers, setDetectedPlayers] = useState<DetectedPlayer[]>([])
  const [multiPlatform, setMultiPlatform] = useState<MultiPlatformStatus>(DEFAULT_MULTI_PLATFORM)
  const [bridgeAddr, setBridgeAddr] = useState('127.0.0.1:0')
  const [memory, setMemory] = useState<MemoryTelemetry>(DEFAULT_MEMORY)
  const [diskFreeBytes, setDiskFreeBytes] = useState(0)

  const [banner, setBanner] = useState<Banner | null>(null)
  const [dialog, setDialog] = useState<ErrorInfo | null>(null)
  const [toasts, setToasts] = useState<Toast[]>([])
  const [streamSession, setStreamSession] = useState<{ mediaId: string; pip: boolean } | null>(null)
  const [chatBrowserOpen, setChatBrowserOpen] = useState(false)
  const [settingsSection, setSettingsSection] = useState<SettingsSection>('general')
  const [quota, setQuota] = useState<DailyQuotaSnapshot>(DEFAULT_QUOTA)
  const [quotaOpen, setQuotaOpen] = useState(false)
  const [systemTheme, setSystemTheme] = useState<ResolvedTheme>(() => getSystemTheme())
  const [sidebarCollapsed, setSidebarCollapsedState] = useState<boolean>(() => {
    try {
      return localStorage.getItem('telepulse.ui2.sidebarCollapsed') === '1'
    } catch {
      return false
    }
  })
  const [inspectorPinned, setInspectorPinnedState] = useState<boolean>(() => {
    try {
      return localStorage.getItem('telepulse.ui2.inspectorPinned') === '1'
    } catch {
      return false
    }
  })
  const [inspectorOpen, setInspectorOpenState] = useState<boolean>(() => {
    try {
      return localStorage.getItem('telepulse.ui2.inspectorPinned') === '1'
    } catch {
      return false
    }
  })
  const [queueDrawerOpen, setQueueDrawerOpenState] = useState(false)
  const [historyDrawerOpen, setHistoryDrawerOpenState] = useState(false)

  const setMobileInspectorOpen = (v: boolean) => {
    setMobileInspectorOpenState(v)
    if (v) {
      setQueueDrawerOpenState(false)
      setHistoryDrawerOpenState(false)
    }
  }
  const setInspectorOpen = (v: boolean) => {
    setInspectorOpenState(v)
    if (v && !live.current.inspectorPinned) {
      setQueueDrawerOpenState(false)
      setHistoryDrawerOpenState(false)
    }
  }
  const setQueueDrawerOpen = (v: boolean) => {
    setQueueDrawerOpenState(v)
    if (v) {
      setHistoryDrawerOpenState(false)
      setMobileInspectorOpenState(false)
      if (!live.current.inspectorPinned) setInspectorOpenState(false)
    }
  }
  const setHistoryDrawerOpen = (v: boolean) => {
    setHistoryDrawerOpenState(v)
    if (v) {
      setQueueDrawerOpenState(false)
      setMobileInspectorOpenState(false)
      if (!live.current.inspectorPinned) setInspectorOpenState(false)
    }
  }

  const themeMode = normalizeThemeMode(settings.theme)
  const resolvedTheme = resolveTheme(themeMode, systemTheme)

  useEffect(() => {
    if (typeof window === 'undefined' || !window.matchMedia) return
    const mq = window.matchMedia('(max-width: 1023px)')
    const onChange = () => setIsCompactViewport(mq.matches)
    onChange()
    mq.addEventListener('change', onChange)
    return () => mq.removeEventListener('change', onChange)
  }, [])

  const isMobileLayout = isMobileOs || isCompactViewport

  useEffect(() => {
    if (!isMobileLayout || !selectedId || !rawMap[selectedId]) {
      setMobileInspectorOpenState(false)
    }
  }, [isMobileLayout, selectedId, rawMap])

  const account = useMemo(() => authStateToAccount(authState, homeDc), [authState, homeDc])
  const configured = !!savedConfig

  const mediaById = useMemo(() => {
    const out: Record<string, MediaItem> = {}
    for (const id of mediaIds) {
      const raw = rawMap[id]
      if (!raw) continue
      const item = descriptorToMediaItem(raw, coverUrls[id], localPaths[id])
      item.fileName = computeDisplayFileName(raw, settings, localPaths[id])
      const meta = fileMetaById[id]
      if (meta) {
        if (meta.sizeBytes > 0) item.sizeBytes = meta.sizeBytes
        if (meta.modifiedMs > 0) item.modifiedAt = meta.modifiedMs
      }
      out[id] = item
    }
    return out
  }, [mediaIds, rawMap, coverUrls, localPaths, fileMetaById, settings.filename_pattern, settings.organize_by_source])

  const sessionIdSet = useMemo(() => new Set(sessionMediaIds), [sessionMediaIds])
  const currentMediaIds = useMemo(() => mediaIds.filter((id) => sessionIdSet.has(id)), [mediaIds, sessionIdSet])
  const historyMediaIds = useMemo(() => mediaIds.filter((id) => !sessionIdSet.has(id)), [mediaIds, sessionIdSet])

  const live = useRef({
    view,
    sessionIdSet,
    account,
    savedConfig,
    mediaIds,
    sessionMediaIds,
    managedCopyIds,
    workbenchScope,
    historyDrawerOpen,
    batchesById,
    mediaById,
    rawMap,
    localPaths,
    tasks: tasksStore.snapshot.tasks,
    settings,
    proxy,
    downloadDir,
    selectedId,
    latestBatchId,
    batchFilterId,
    inspectorPinned,
    mobileInspectorOpen,
    isMobileLayout,
  })
  live.current = {
    view,
    sessionIdSet,
    account,
    savedConfig,
    mediaIds,
    sessionMediaIds,
    managedCopyIds,
    workbenchScope,
    historyDrawerOpen,
    batchesById,
    mediaById,
    rawMap,
    localPaths,
    tasks: tasksStore.snapshot.tasks,
    settings,
    proxy,
    downloadDir,
    selectedId,
    latestBatchId,
    batchFilterId,
    inspectorPinned,
    mobileInspectorOpen,
    isMobileLayout,
  }

  const visibleScope = (): WorkbenchScope | 'all' => {
    const cur = live.current
    if (cur.view === 'downloads') return 'all'
    if (cur.view === 'workbench' && cur.workbenchScope === 'history') return 'history'
    return cur.historyDrawerOpen ? 'all' : 'session'
  }
  const isMediaVisible = (id: string) => {
    const cur = live.current
    if (!cur.rawMap[id] || !cur.mediaById[id]) return false
    const scope = visibleScope()
    return scope === 'all' || cur.sessionIdSet.has(id) === (scope === 'session')
  }

  const setTasks = (updater: DownloadTask[] | ((prev: DownloadTask[]) => DownloadTask[])) => {
    const prevStruct = tasksStore.snapshot.structureKey
    const snap = tasksStore.set(updater)
    live.current.tasks = snap.tasks
    if (snap.structureKey !== prevStruct) {
      setTasksStructureKey(snap.structureKey)
    }
  }

  const lastHistoryAt = useRef<Record<string, number>>({})

  const showBanner = (b: Omit<Banner, 'id'>) => setBanner({ ...b, id: nid() })
  const dismissBanner = () => setBanner(null)
  const pushToast = (t: Omit<Toast, 'id'>) => {
    setToasts((ts) => {
      if (t.kind === 'system') {
        const rest = ts.filter((x) => x.kind !== 'system')
        return [...rest, { ...t, id: nid() }]
      }
      const filtered = t.slot ? ts.filter((x) => x.slot !== t.slot) : ts
      const sys = filtered.filter((x) => x.kind === 'system')
      const inlines = filtered.filter((x) => x.kind === 'inline').slice(-1)
      return [...sys, ...inlines, { ...t, id: nid() }]
    })
  }
  const dismissToast = (id: number) => setToasts((ts) => ts.filter((t) => t.id !== id))
  const toastVisible = (t: Toast) => (!t.mediaId || isMediaVisible(t.mediaId)) && (!t.scope || t.scope === visibleScope())
  const visibleToasts = toasts.filter(toastVisible)
  useEffect(() => {
    // Hidden toasts unmount their dismiss timer. Drop them so reopening history cannot revive old actions.
    if (visibleToasts.length !== toasts.length) {
      setToasts((prev) => prev.filter(toastVisible))
    }
  }, [visibleToasts.length, toasts.length])
  const muteCompletionNotifications = () => {
    updateSettings({ notify_on_done: false })
    setToasts((ts) => ts.filter((x) => x.slot !== 'download-done'))
  }

  /* ——— 持久化 ui_state（后端会话代次 + 客户端已观测归属序号 + 成功后推进序号 + 失败显式告警） ——— */
  const savedConfigSaveChainRef = useRef<Promise<void>>(Promise.resolve())
  const connectSeqRef = useRef(0)
  const bossHideEpochRef = useRef(0)
  // 本次渲染的登录回调在老板键触发后失效。
  const bossHideEpoch = bossHideEpochRef.current
  const configSeqRef = useRef(0)
  const lastAuthEpochRef = useRef(0)
  const hasNumberedAuthEpochRef = useRef(false)
  const tgSessionEpochRef = useRef(0)
  const activeTgUserIdRef = useRef<number | null>(null)
  const catalogOwnerTgUidRef = useRef<number | null>(null)
  const bootHydratedRef = useRef(false)
  const queuedAuthEventsRef = useRef<AuthEventPayload[]>([])
  const settingsLoadedRef = useRef(false)
  const pendingSettingsPatchRef = useRef<Partial<RustAppSettings>>({})
  const settingsSaveChainRef = useRef<Promise<void>>(Promise.resolve())
  const tgAccountArchivesRef = useRef<Record<string, PersistedTgAccountArchive>>({})
  const pendingDialogCancelRef = useRef<(() => void) | null>(null)
  const applyAuthResultRef = useRef<(res: AuthEventPayload, latMs?: number) => boolean>(() => false)
  const canPersistRef = useRef(false)
  const uiSessionEpochRef = useRef(0)
  const ownedMediaSeqRef = useRef(0)
  const pendingMediaSeqRef = useRef<Map<string, number>>(new Map())
  const saveRevRef = useRef(0)
  const lastSaveErrToastAt = useRef(0)

  const noteOwnedMediaSeq = (seq?: number | null, mediaId?: string) => {
    if (typeof seq !== 'number' || !Number.isFinite(seq) || seq <= 0) return
    if (mediaId) {
      const prev = pendingMediaSeqRef.current.get(mediaId) ?? 0
      if (seq > prev) pendingMediaSeqRef.current.set(mediaId, seq)
      return
    }
    if (seq > ownedMediaSeqRef.current) {
      ownedMediaSeqRef.current = seq
    }
  }

  const persistUiStateNow = (): Promise<boolean> => {
    if (!canPersistRef.current || !backend.isTauri()) return Promise.resolve(false)
    const items: RustMediaDescriptor[] = []
    for (const id of live.current.mediaIds) {
      const d = live.current.rawMap[id]
      if (d) items.push(d)
    }
    const includedIds = new Set(items.map((d) => d.media_id))
    for (const [mid, seq] of pendingMediaSeqRef.current.entries()) {
      if (includedIds.has(mid)) {
        if (seq > ownedMediaSeqRef.current) ownedMediaSeqRef.current = seq
        pendingMediaSeqRef.current.delete(mid)
      }
    }
    const persistedTasks: PersistedTask[] = live.current.tasks.map((t) => ({
      id: t.id,
      media_id: t.mediaId,
      status: t.status,
      received: t.received,
      total: t.total,
      queued_at: t.queuedAt,
      created_at: t.createdAt,
      finished_at: t.finishedAt ?? null,
      resume_at: t.resumeAt ?? null,
      interrupted: !!t.interrupted,
      error: t.error ?? null,
      local_path: t.localPath ?? null,
      requested_quality: t.requestedQuality ?? null,
    }))
    const rev = ++saveRevRef.current
    const epoch = uiSessionEpochRef.current
    const observedSeq = ownedMediaSeqRef.current
    return backend
      .saveUiState(
        {
          media_items: items,
          tasks: persistedTasks,
          selected_id: live.current.selectedId,
          active_tg_uid: catalogOwnerTgUidRef.current,
          tg_account_archives: tgAccountArchivesRef.current,
        },
        epoch,
        rev,
        observedSeq,
      )
      .then(() => true)
      .catch((err) => {
        const now = Date.now()
        if (now - lastSaveErrToastAt.current > 8_000) {
          lastSaveErrToastAt.current = now
          pushToast({
            kind: 'inline',
            tone: 'bad',
            title: '本地列表状态保存失败',
            body: String(err),
          })
        }
        return false
      })
  }

  const persistTimer = useRef<number | undefined>(undefined)
  useEffect(() => {
    if (!bootstrapped || !backend.isTauri()) return
    window.clearTimeout(persistTimer.current)
    persistTimer.current = window.setTimeout(persistUiStateNow, 400)
    return () => window.clearTimeout(persistTimer.current)
  }, [bootstrapped, mediaIds, rawMap, selectedId, tasksStructureKey])

  useEffect(() => {
    if (!bootstrapped || !backend.isTauri()) return
    const hasDownloading = live.current.tasks.some((t) => t.status === 'downloading')
    if (!hasDownloading) return
    const iv = window.setInterval(persistUiStateNow, 10_000)
    return () => window.clearInterval(iv)
  }, [bootstrapped, tasksStructureKey])

  useEffect(() => {
    if (!bootstrapped || !backend.isTauri()) return
    const onUnload = () => persistUiStateNow()
    window.addEventListener('beforeunload', onUnload)
    return () => window.removeEventListener('beforeunload', onUnload)
  }, [bootstrapped])

  /* ——— 启动加载与 Tauri 事件监听 ——— */
  useEffect(() => {
    let active = true
    const unlisteners: (() => void)[] = []

    const bind = <T,>(ev: string, cb: (payload: T) => void) =>
      backend
        .on<T>(ev, cb)
        .then((un) => {
          if (!active) {
            un()
          } else {
            unlisteners.push(un)
          }
        })
        .catch((err) => {
          console.error(`[TelePulse] 订阅事件 ${ev} 失败:`, err)
        })

    const init = async () => {
      if (!backend.isTauri()) {
        setBootstrapped(true)
        return
      }
      try {
        await bind<AuthEventPayload>('telepulse://auth-changed', (p) => {
          if (!active) return
          if (!bootHydratedRef.current) {
            queuedAuthEventsRef.current.push(p)
            return
          }
          applyAuthResultRef.current(p)
        })
        if (!active) return

        const boot = await backend.getBootstrapState()
        if (!active) return

        setPlatformOs(boot.platform_os || 'windows')
        setIsMobileOs(!!boot.is_mobile)
        tgAccountArchivesRef.current = { ...(boot.ui_state.tg_account_archives ?? {}) }
        const initialHasLiveTg =
          (boot.ui_state.media_items ?? []).some((m) => !isNonTelegramMediaId(m.media_id)) ||
          (boot.ui_state.tasks ?? []).some((t) => !isNonTelegramMediaId(t.media_id))
        const initialOwnerUid = resolveInitialCatalogOwnerUid(
          boot.ui_state.active_tg_uid,
          {
            state: boot.auth_state,
            auth_epoch: boot.auth_epoch,
          },
          initialHasLiveTg,
        )
        catalogOwnerTgUidRef.current = initialOwnerUid
        activeTgUserIdRef.current = null
        hasNumberedAuthEpochRef.current = false
        lastAuthEpochRef.current = 0
        setSavedConfig(boot.saved_config)
        setBridgeAddr(boot.bridge_addr)
        setMemory(boot.memory)
        const mergedSettings = { ...boot.settings, ...pendingSettingsPatchRef.current }
        const hadPendingSettings = Object.keys(pendingSettingsPatchRef.current).length > 0
        pendingSettingsPatchRef.current = {}
        settingsLoadedRef.current = true
        setSettings(mergedSettings)
        if (hadPendingSettings) {
          settingsSaveChainRef.current = settingsSaveChainRef.current
            .then(() => backend.saveAppSettings(mergedSettings))
            .then(() => {})
            .catch(() => {})
        }
        setDetectedProxies(boot.detected_proxies)
        setDetectedPlayers(boot.detected_players)
        if (boot.multi_platform) setMultiPlatform(boot.multi_platform)
        if (boot.quota) setQuota(boot.quota)
        setDiskFreeBytes(boot.disk_free_bytes)

        const dlDir =
          boot.settings.download_dir?.trim() ||
          boot.saved_config?.download_dir ||
          'Downloads\\TelePulse OSS'
        setDownloadDir(dlDir)
        if (boot.saved_config?.proxy_url) {
          setProxy(proxyUrlToConfig(boot.saved_config.proxy_url))
        } else if (boot.detected_proxies.length > 0) {
          const p0 = boot.detected_proxies[0]
          setProxy({
            mode: p0.port === 7890 ? 'clash' : p0.port === 10808 ? 'v2rayn' : 'custom',
            host: p0.host,
            port: String(p0.port),
            protocol: p0.protocol === 'http' ? 'http' : 'socks5',
          })
        } else {
          setProxy(proxyUrlToConfig(null))
        }

        const rMap: Record<string, RustMediaDescriptor> = {}
        const ids: string[] = []
        const bootUidKey = initialOwnerUid !== null ? String(initialOwnerUid) : null
        const bootArch = bootUidKey ? tgAccountArchivesRef.current[bootUidKey] : undefined
        if (bootUidKey && bootArch) {
          delete tgAccountArchivesRef.current[bootUidKey]
        }
        const mergedMedia = [
          ...boot.ui_state.media_items,
          ...(bootArch?.media_items ?? []),
        ]
        for (const d of mergedMedia) {
          if (!rMap[d.media_id]) {
            rMap[d.media_id] = d
            ids.push(d.media_id)
          }
        }
        setRawMap(rMap)
        setMediaIds(ids)
        setSessionMediaIds([])
        setManagedCopyIds(boot.managed_copy_ids || [])
        setWorkbenchScopeState('session')
        setCoverUrls(boot.cover_urls || {})

        const lPaths: Record<string, string> = { ...(boot.local_paths || {}) }
        const fMeta: Record<string, { sizeBytes: number; modifiedMs: number }> = {}
        const seenTaskIds = new Set<string>()
        const restoredTasks: DownloadTask[] = [
          ...boot.ui_state.tasks,
          ...(bootArch?.tasks ?? []),
        ]
          .filter((t) => {
            if (!rMap[t.media_id] || seenTaskIds.has(t.id)) return false
            seenTaskIds.add(t.id)
            return true
          })
          .map((t) => {
            if (t.local_path) lPaths[t.media_id] = t.local_path
            if (t.finished_at) fMeta[t.media_id] = { sizeBytes: t.total || 0, modifiedMs: t.finished_at }
            return {
              id: t.id,
              mediaId: t.media_id,
              status: (t.status as TaskStatus) || 'paused',
              received: t.received,
              total: t.total,
              speed: 0,
              queuedAt: t.queued_at,
              createdAt: t.created_at,
              finishedAt: t.finished_at ?? undefined,
              resumeAt: t.resume_at ?? undefined,
              interrupted: t.interrupted,
              error: t.error ?? undefined,
              localPath: t.local_path ?? undefined,
              requestedQuality: clampOssWebQuality(t.requested_quality),
              history: [],
            }
          })
        setTasks(restoredTasks)
        setLocalPaths(lPaths)
        setFileMetaById(fMeta)
        // Cold start stays zero-exposure: do not pre-select any previous-session item into Inspector.
        setSelectedId(null)
        uiSessionEpochRef.current = boot.ui_session_epoch ?? 1
        ownedMediaSeqRef.current = boot.owned_media_seq ?? 0
        pendingMediaSeqRef.current.clear()
        saveRevRef.current = 0
        const hasUiLoadErr = !!boot.ui_state_load_error
        canPersistRef.current = !hasUiLoadErr
        if (hasUiLoadErr) {
          showBanner({
            tone: 'warning',
            sticky: true,
            title: '历史列表账本读取异常（已冻结自动落盘以保护原文件）',
            detail: boot.ui_state_load_error || '请检查 .telepulse_data/ui_state.json 与备份',
          })
        }
        live.current.mediaIds = ids
        live.current.rawMap = rMap
        live.current.tasks = restoredTasks
        live.current.localPaths = lPaths
        live.current.selectedId = null
        bootHydratedRef.current = true
        applyAuthResultRef.current({
          state: boot.auth_state,
          home_dc: boot.home_dc,
          saved_accounts: boot.saved_accounts ?? [],
          auth_epoch: boot.auth_epoch,
        })
        const queued = queuedAuthEventsRef.current.splice(0)
        for (const ev of queued) {
          applyAuthResultRef.current(ev)
        }

        if (boot.saved_config && boot.auth_state.state === 'authorized') {
          // 后台顺便探测真实代理延迟供顶栏展示
          void backend.testProxyConnection(boot.saved_config.proxy_url).then((r) => {
            if (active && r.ok && r.latency_ms) setLatencyMs(r.latency_ms)
          })
        }
      } catch (err) {
        canPersistRef.current = false
        if (active) {
          showBanner({ tone: 'error', title: '初始化核心运行时失败（已冻结自动落盘以保护历史记录）', detail: String(err) })
        }
      } finally {
        if (active) setBootstrapped(true)
      }
    }

    void init()

    void Promise.allSettled([
      bind<TransferProgressEvent[]>('telepulse://progress-batch', (updates) => {
        if (!active || !updates.length) return
        const byMedia = new Map(updates.map((u) => [u.media_id, u]))
        const now = Date.now()
        setTasks((prev) => {
          let changed = false
          const next = prev.map((t) => {
            const u = byMedia.get(t.mediaId)
            if (!u) return t
            const status: TaskStatus =
              u.phase === 'completed'
                ? 'done'
                : u.phase === 'paused'
                  ? 'paused'
                  : u.phase === 'queued'
                    ? 'queued'
                    : 'downloading'
            // P1-06: 终态/已暂停任务忽略仍在路上的 downloading / queued 遥测，防止界面回跳
            if (
              (t.status === 'done' || t.status === 'failed' || t.status === 'paused') &&
              (status === 'downloading' || status === 'queued')
            ) {
              return t
            }
            const spd = status === 'downloading' ? u.speed_bps : 0
            const newTotal = Math.max(t.total, u.total_bytes)
            if (
              t.status === status &&
              t.received === u.downloaded_bytes &&
              t.total === newTotal &&
              t.speed === spd &&
              t.activeWorkers === u.active_workers
            ) {
              return t
            }
            changed = true
            let hist = t.history
            if (status === 'downloading') {
              const lastAt = lastHistoryAt.current[t.id] ?? 0
              if (now - lastAt >= 500) {
                lastHistoryAt.current[t.id] = now
                hist = [...t.history.slice(-59), spd]
              }
            } else if (status === 'done' || status === 'paused') {
              delete lastHistoryAt.current[t.id]
            }
            return {
              ...t,
              status,
              received: u.downloaded_bytes,
              total: newTotal,
              speed: spd,
              activeWorkers: u.active_workers,
              startedAt: status === 'downloading' ? t.startedAt ?? now : t.startedAt,
              finishedAt: status === 'done' ? t.finishedAt ?? now : t.finishedAt,
              history: hist,
            }
          })
          return changed ? next : prev
        })
      }),

      bind<DownloadFinishedEvent>('telepulse://download-finished', (ev) => {
        if (!active) return
        if (!live.current.rawMap[ev.media_id]) return
        if (!isNonTelegramMediaId(ev.media_id) && !live.current.tasks.some((t) => t.mediaId === ev.media_id)) return
        noteOwnedMediaSeq(ev.owned_media_seq, ev.media_id)
        setLocalPaths((p) => ({ ...p, [ev.media_id]: ev.path }))
        if (ev.thumb_url) {
          setCoverUrls((c) => ({ ...c, [ev.media_id]: ev.thumb_url! }))
        }
        setTasks((prev) =>
          prev.map((t) =>
            t.mediaId === ev.media_id
              ? {
                  ...t,
                  status: 'done',
                  received: ev.size_bytes || t.total,
                  total: ev.size_bytes || t.total,
                  speed: 0,
                  interrupted: false,
                  localPath: ev.path,
                  finishedAt: Date.now(),
                }
              : t,
          ),
        )
        const m = live.current.mediaById[ev.media_id]
        if (isMediaVisible(ev.media_id)) {
          const thumb = ev.thumb_url || m.thumb
          const priv = live.current.settings.privacy_mode
          if (live.current.settings.notify_on_done) {
            const savedName = ev.path.split(/[\\/]/).pop() || m.fileName
            pushToast({
              kind: 'system',
              slot: 'download-done',
              mediaId: ev.media_id,
              title: m.mediaKind === 'image' ? '图片下载完成' : '下载完成',
              body: maskPrivacyFileName(savedName, priv),
              thumb: priv ? undefined : thumb,
              actions: [
                { label: '打开', run: () => isMediaVisible(ev.media_id) && void backend.openLocalFile(ev.path) },
                { label: '打开文件夹', run: () => isMediaVisible(ev.media_id) && void backend.revealInExplorer(ev.path) },
              ],
            })
          }
          if (live.current.settings.open_folder_on_done && !live.current.settings.privacy_mode) {
            void backend.revealInExplorer(ev.path)
          }
        }
      }),

      bind<DownloadFailedEvent>('telepulse://download-failed', (ev) => {
        if (!active) return
        setTasks((prev) =>
          prev.map((t) => {
            if (t.mediaId !== ev.media_id) return t
            if (ev.paused_or_cancelled || t.status === 'paused') {
              return { ...t, status: 'paused', speed: 0 }
            }
            return { ...t, status: 'failed', speed: 0, error: ev.error }
          }),
        )
      }),

      bind<MemoryTelemetry>('telepulse://memory-trimmed', (m) => {
        if (active) setMemory(m)
      }),

      bind<ThumbnailReadyEvent>('telepulse://thumbnail-ready', (ev) => {
        if (!active || !ev.thumb_url) return
        if (!live.current.rawMap[ev.media_id]) return
        setCoverUrls((c) => ({ ...c, [ev.media_id]: ev.thumb_url }))
      }),

      bind<DailyQuotaSnapshot>('telepulse://quota-updated', (q) => {
        if (active && q) setQuota(q)
      }),

      bind<boolean>('telepulse://boss-hide', (hidden) => {
        if (active && hidden) applyBossHide()
      }),
    ])

    return () => {
      active = false
      unlisteners.forEach((fn) => fn())
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  type ThumbFetchEntry = {
    status: 'inflight' | 'retryable' | 'permanent_none'
    attempts: number
    nextRetryAt: number
    contextKey: string
  }
  const thumbStateRef = useRef<Map<string, ThumbFetchEntry>>(new Map())
  const [thumbRetryTick, setThumbRetryTick] = useState(0)

  useEffect(() => {
    if (!bootstrapped || !backend.isTauri()) return
    const now = Date.now()
    const MAX_CONCURRENT_THUMB_FETCHES = 6
    const MAX_LOCAL_ATTEMPTS = 2
    const MAX_REMOTE_ATTEMPTS = 3
    const MAX_ERROR_ATTEMPTS = 4

    // 先清理已拿到封面或已不在媒体库中的状态记录
    const activeIds = new Set(mediaIds)
    for (const key of Array.from(thumbStateRef.current.keys())) {
      if (!activeIds.has(key) || coverUrls[key]) {
        thumbStateRef.current.delete(key)
      }
    }

    let inFlightCount = 0
    for (const entry of thumbStateRef.current.values()) {
      if (entry.status === 'inflight') inFlightCount += 1
    }

    const taskLocalPathByMedia = new Map<string, string>()
    for (const t of live.current.tasks) {
      if (t.localPath) taskLocalPathByMedia.set(t.mediaId, t.localPath)
    }

    // 先按实际可处理条件（本地文件 / 已登录 Telegram / 外站直链）过滤，再按并发上限切片（修复 P2 #5）
    const historyVisible = workbenchScope === 'history' || historyDrawerOpen || view === 'downloads'
    const activeTaskMediaIds = new Set(
      live.current.tasks
        .filter((t) => t.status === 'downloading' || t.status === 'queued')
        .map((t) => t.mediaId),
    )
    let earliestRetryAt = Infinity
    const eligible: { id: string; lp: string | null; link: string | null; contextKey: string }[] = []
    for (const id of mediaIds) {
      if (!sessionIdSet.has(id) && !historyVisible && !activeTaskMediaIds.has(id)) continue
      if (coverUrls[id]) continue
      const lp = localPaths[id] || taskLocalPathByMedia.get(id) || null
      const raw = rawMap[id]
      const link = raw?.original_link?.trim() || null
      const isExtWithLink = id.startsWith('ext:') && !!link
      if (!lp && !account && !isExtWithLink) continue

      const contextKey = `${lp ?? ''}|${account ? 'auth' : 'anon'}|${link ?? ''}`
      const prev = thumbStateRef.current.get(id)
      if (prev && prev.contextKey !== contextKey && prev.status !== 'inflight') {
        thumbStateRef.current.delete(id)
      }
      const cur = thumbStateRef.current.get(id)
      if (cur) {
        if (cur.status === 'inflight' || cur.status === 'permanent_none') continue
        if (cur.status === 'retryable' && now < cur.nextRetryAt) {
          if (cur.nextRetryAt < earliestRetryAt) earliestRetryAt = cur.nextRetryAt
          continue
        }
      }
      eligible.push({ id, lp, link, contextKey })
    }

    const availableSlots = Math.max(0, MAX_CONCURRENT_THUMB_FETCHES - inFlightCount)
    const batch = eligible.slice(0, availableSlots)
    for (const item of batch) {
      const prevAttempts = thumbStateRef.current.get(item.id)?.attempts ?? 0
      const attemptNo = prevAttempts + 1
      thumbStateRef.current.set(item.id, {
        status: 'inflight',
        attempts: attemptNo,
        nextRetryAt: 0,
        contextKey: item.contextKey,
      })
      const reqTgEpoch = tgSessionEpochRef.current
      void backend
        .ensureMediaThumbnail(item.id, item.lp, item.link)
        .then((url) => {
          if ((!isNonTelegramMediaId(item.id) && tgSessionEpochRef.current !== reqTgEpoch) || !live.current.rawMap[item.id]) {
            thumbStateRef.current.delete(item.id)
            return
          }
          if (url) {
            thumbStateRef.current.delete(item.id)
            setCoverUrls((c) => (c[item.id] ? c : { ...c, [item.id]: url }))
          } else {
            const maxEmptyAttempts = item.lp ? MAX_LOCAL_ATTEMPTS : MAX_REMOTE_ATTEMPTS
            if (attemptNo >= maxEmptyAttempts) {
              thumbStateRef.current.set(item.id, {
                status: 'permanent_none',
                attempts: attemptNo,
                nextRetryAt: 0,
                contextKey: item.contextKey,
              })
            } else {
              const backoffMs = 5_000 * Math.pow(3, attemptNo - 1)
              thumbStateRef.current.set(item.id, {
                status: 'retryable',
                attempts: attemptNo,
                nextRetryAt: Date.now() + backoffMs,
                contextKey: item.contextKey,
              })
            }
          }
          setThumbRetryTick((t) => t + 1)
        })
        .catch(() => {
          if ((!isNonTelegramMediaId(item.id) && tgSessionEpochRef.current !== reqTgEpoch) || !live.current.rawMap[item.id]) {
            thumbStateRef.current.delete(item.id)
            return
          }
          if (attemptNo >= MAX_ERROR_ATTEMPTS) {
            thumbStateRef.current.set(item.id, {
              status: 'permanent_none',
              attempts: attemptNo,
              nextRetryAt: 0,
              contextKey: item.contextKey,
            })
          } else {
            const backoffMs = 4_000 * Math.pow(2.5, attemptNo - 1)
            thumbStateRef.current.set(item.id, {
              status: 'retryable',
              attempts: attemptNo,
              nextRetryAt: Date.now() + backoffMs,
              contextKey: item.contextKey,
            })
          }
          setThumbRetryTick((t) => t + 1)
        })
    }

    if (Number.isFinite(earliestRetryAt)) {
      const delay = Math.max(500, earliestRetryAt - Date.now())
      const timer = window.setTimeout(() => setThumbRetryTick((t) => t + 1), delay)
      return () => window.clearTimeout(timer)
    }
  }, [bootstrapped, account, mediaIds, sessionIdSet, workbenchScope, historyDrawerOpen, view, coverUrls, localPaths, rawMap, tasksStructureKey, thumbRetryTick])

  useEffect(() => {
    if (!banner || banner.sticky || banner.tone === 'loading' || banner.tone === 'error') return
    const id = banner.id
    const t = window.setTimeout(() => setBanner((b) => (b?.id === id ? null : b)), 6500)
    return () => clearTimeout(t)
  }, [banner])

  useEffect(() => {
    if (!fresh.length) return
    const t = window.setTimeout(() => setFresh([]), 9000)
    return () => clearTimeout(t)
  }, [fresh])

  const reveal = (path: string) => {
    void backend.revealInExplorer(path).catch((e) => {
      pushToast({ kind: 'inline', tone: 'bad', title: '无法打开目录', body: String(e) })
    })
  }

  const openFile = (m: MediaItem, explicitPath?: string) => {
    const p = explicitPath || filePath(m, live.current.downloadDir)
    void backend.openLocalFile(p).catch((e) => {
      pushToast({ kind: 'inline', tone: 'bad', title: '无法打开文件', body: String(e) })
    })
  }

  const openExternal = (url: string) => {
    const full = url.startsWith('http') || url.startsWith('tg://') ? url : `https://${url}`
    void backend.openExternalUrl(full).catch((e) => {
      pushToast({ kind: 'inline', tone: 'bad', title: '无法打开链接', body: String(e) })
    })
  }

  const playStream = (m: MediaItem) => {
    const pName = PLAYER_NAMES[live.current.settings.player]
    const raw = live.current.rawMap[m.id]
    const isSaved = raw?.source_label?.includes('收藏夹') || raw?.original_link?.toLowerCase().includes('tg://saved') || false
    if (m.localPath || m.loopbackStreamUrl) {
      const target = m.localPath || m.loopbackStreamUrl!
      void backend
        .launchPlayer(live.current.settings.player, target)
        .then(() => {
          const priv = live.current.settings.privacy_mode
          pushToast({
            kind: 'inline',
            tone: 'info',
            title: `已调用 ${pName} ${m.localPath ? '播放本地文件' : '边下边播'}`,
            body: m.localPath ? maskPrivacyPath(target, priv) : maskPrivacyUrl(target, priv),
          })
        })
        .catch((e) => {
          pushToast({ kind: 'inline', tone: 'bad', title: `调用 ${pName} 失败`, body: String(e) })
        })
      return
    }
    pushToast({
      kind: 'inline',
      tone: 'info',
      title: `正在为 ${pName} 准备边下边播流地址…`,
      body: maskPrivacyTitle(m.title, live.current.settings.privacy_mode, m.mediaKind === 'image' ? 'image' : 'video'),
    })
    void backend
      .prepareStreamPlayback({
        mediaId: m.id,
        originalLink: raw?.original_link || (m.url ? `https://${m.url}` : ''),
        isSaved,
        fileName: m.fileName,
        localPath: m.localPath ?? null,
      })
      .then((res) =>
        backend.launchPlayer(live.current.settings.player, res.stream_url).then(() => {
          pushToast({
            kind: 'inline',
            tone: 'info',
            title: `已调用 ${pName} 边下边播`,
            body: maskPrivacyUrl(res.stream_url, live.current.settings.privacy_mode),
          })
        }),
      )
      .catch((e) => {
        const msg = String(e)
        if (handleDailyQuotaError(msg)) return
        pushToast({ kind: 'inline', tone: 'bad', title: `调用 ${pName} 失败`, body: msg })
      })
  }

  const playMedia = (m: MediaItem, forceMode?: 'internal' | 'external', startPip = false) => {
    if (m.mediaKind === 'image') {
      if (forceMode === 'external') {
        const raw = live.current.rawMap[m.id]
        if (m.localPath) {
          openFile(m, m.localPath)
        } else {
          const target = raw?.original_link || (m.url ? `https://${m.url}` : '')
          if (target) openExternal(target)
        }
        return
      }
      setStreamSession({ mediaId: m.id, pip: startPip })
      return
    }
    const mode = forceMode ?? live.current.settings.default_play_mode ?? 'internal'
    if (mode === 'external') {
      playStream(m)
      return
    }
    setStreamSession({ mediaId: m.id, pip: startPip })
  }
  const setStreamPip = (pip: boolean) => setStreamSession((prev) => (prev ? { ...prev, pip } : null))
  const closeStream = () => setStreamSession(null)
  const openChatBrowser = () => {
    setChatBrowserOpen(true)
  }
  const closeChatBrowser = () => setChatBrowserOpen(false)

  const quickConnectQr = async () => {
    try {
      const cfg = live.current.savedConfig
      if (!cfg?.api_id || !cfg?.api_hash) {
        pushToast({
          kind: 'inline',
          tone: 'info',
          title: '请先填入个人 Telegram API 凭据',
          body: '前往 my.telegram.org 申请个人 api_id 与 api_hash 后即可扫码或手机号登录；纯外站/直链解析可直接跳过此步。',
        })
        openOnboarding('config')
        return
      }
      let p = live.current.proxy
      if (p.mode === 'none') {
        const list = await refreshProxies()
        if (list.length > 0) {
          const p0 = list[0]
          p = {
            mode: p0.port === 7890 ? 'clash' : p0.port === 10808 ? 'v2rayn' : 'custom',
            host: p0.host,
            port: String(p0.port),
            protocol: p0.protocol === 'http' ? 'http' : 'socks5',
          }
        }
      }
      const dir = cfg.download_dir || live.current.downloadDir || 'Downloads\\TelePulse'
      const res = await connectConfig(cfg.api_id, cfg.api_hash, p, dir)
      if (bossHideEpochRef.current !== bossHideEpoch) return
      if (res.state.state === 'authorized') {
        setOnboarding(null)
        pushToast({ kind: 'inline', tone: 'ok', title: 'Telegram 会话已自动连接并就绪' })
      } else {
        setOnboarding('login')
      }
    } catch (e) {
      if (bossHideEpochRef.current !== bossHideEpoch) return
      pushToast({ kind: 'inline', tone: 'bad', title: '连接 Telegram 失败，请检查代理或 API 配置', body: String(e) })
      setOnboarding('config')
    }
  }

  /* ——— 导航与弹窗 ——— */
  const navigate = (v: View) => {
    setView(v)
  }
  const openSettings = (section?: SettingsSection) => {
    if (section) setSettingsSection(section)
    setOnboarding(null)
    navigate('settings')
  }
  const openOnboarding = (step?: OnboardingStep) => {
    if (bossHideEpochRef.current !== bossHideEpoch) return
    if (step) {
      setOnboarding(step)
      return
    }
    setOnboarding(live.current.savedConfig ? 'login' : 'platform')
  }

  const inviteError = (url: string): ErrorInfo => ({
    title: '无法直接解析邀请链接',
    message: '这是一条群组邀请链接。需先通过该邀请加入目标群组，然后复制具体的视频消息链接才能解析。',
    code: 'INVITE_LINK_JOIN_REQUIRED',
    suggestions: [
      '点击下方按钮在 Telegram 客户端中打开邀请链接并加入群组',
      '或请群成员把视频转发到你的「收藏夹」，然后点击「同步收藏夹」',
    ],
    primary: {
      label: '在 Telegram 中打开邀请',
      run: () => openExternal(url),
    },
  })

  const showErrorDialogFromMessage = (rawErr: string, hasExternal = false) => {
    const clean = rawErr
      .replace(/^AUTH_REQUIRED::/, '')
      .replace(/^COMPLIANCE_BLOCKED::/, '')
      .replace(/^INVALID_LINK::/, '')
      .replace(/^NOT_FOUND::/, '')

    if (!hasExternal && (rawErr.startsWith('AUTH_REQUIRED::') || clean.includes('登录') || clean.includes('游客'))) {
      showBanner({
        tone: 'warning',
        sticky: true,
        title: '私密/受限 Telegram 视频需扫码验证一次',
        detail: clean,
        action: { label: '⚡ 一键扫码连接', run: () => void quickConnectQr() },
      })
      return
    }
    showBanner({
      tone: 'error',
      title: '解析失败',
      detail: clean,
      action: {
        label: '查看详情',
        run: () =>
          setDialog({
            title: '解析视频链接失败',
            message: clean,
            code: hasExternal ? 'MULTI_PLATFORM_RESOLVE_ERROR' : 'MTPROTO_RESOLVE_ERROR',
            suggestions: hasExternal
              ? [
                  '海外平台（YouTube / X / TikTok 等）请确保已在「网络与代理」连接本机代理，国内平台保持「智能分流（国内直连）」',
                  '抖音 / 小红书 / B站高清或受限内容建议在「设置 → 账号与多平台」配置 Firefox Cookies 或 cookies.txt',
                ]
              : [
                  '确认已加入目标私密群组，或公开频道用户名与消息 ID 正确',
                  '确认本机代理（Clash / v2rayN）正常运行且已在「网络与代理」测通',
                ],
            primary: {
              label: hasExternal ? '前往账号与多平台设置' : '前往网络设置',
              run: () => openSettings(hasExternal ? 'accounts' : 'network'),
            },
          }),
      },
    })
  }

  /* ——— 解析链接 & 同步收藏夹 ——— */
  const upsertResolvedDescriptors = (list: RustMediaDescriptor[]) => {
    if (!list.length) return [] as string[]
    const existingIds = new Set(live.current.mediaIds)
    const wasInSession = new Set(live.current.sessionMediaIds)
    const addedIds: string[] = []
    setRawMap((prev) => {
      const next = { ...prev }
      for (const d of list) {
        next[d.media_id] = d
      }
      return next
    })
    const orderedIds = list.map((d) => d.media_id)
    for (const id of orderedIds) {
      if (!existingIds.has(id) || !wasInSession.has(id)) addedIds.push(id)
    }
    setMediaIds((prev) => [...orderedIds, ...prev.filter((id) => !orderedIds.includes(id))])
    setSessionMediaIds((prev) => [...orderedIds, ...prev.filter((id) => !orderedIds.includes(id))])
    return addedIds
  }

  const setWorkbenchScope = (nextScope: WorkbenchScope) => {
    setWorkbenchScopeState(nextScope)
    setBanner((b) => (b?.sticky && b.tone === 'success' ? null : b))
    const sess = new Set(live.current.sessionMediaIds)
    const allowedIds = live.current.mediaIds.filter((id) => (nextScope === 'session' ? sess.has(id) : !sess.has(id)))
    const allowedSet = new Set(allowedIds)
    if (live.current.selectedId && !allowedSet.has(live.current.selectedId)) {
      setSelectedId(null)
    }
    if (live.current.batchFilterId) {
      const b = getBatchById(live.current.batchFilterId)
      const countInScope = b ? b.mediaIds.filter((id) => allowedSet.has(id)).length : 0
      if (countInScope < 2) setBatchFilterId(null)
    }
  }

  const promoteHistoryToSession = (ids: string[], opts?: { focus?: boolean; closeDrawer?: boolean }) => {
    const validIds = ids.filter((id) => !!live.current.rawMap[id])
    if (!validIds.length) return
    const validSet = new Set(validIds)
    setSessionMediaIds((prev) => [...validIds, ...prev.filter((id) => !validSet.has(id))])
    setMediaIds((prev) => [...validIds, ...prev.filter((id) => !validSet.has(id))])
    setFresh(validIds)
    if (opts?.closeDrawer) setHistoryDrawerOpenState(false)
    if (opts?.focus !== false) {
      setWorkbenchScopeState('session')
      setSelectedId(validIds[0])
      setSourceFilter(null)
      setBatchFilterId(null)
      navigate('workbench')
    }
    pushToast({
      kind: 'inline',
      tone: 'ok',
      title: validIds.length === 1 ? '已调入本次工作台' : `已调入 ${validIds.length} 项到本次工作台`,
    })
  }

  const archiveSessionToHistory = (ids?: string[]) => {
    if (ids !== undefined && ids.length === 0) return
    const sess = new Set(live.current.sessionMediaIds)
    const toArchive = ids !== undefined ? ids.filter((id) => sess.has(id)) : live.current.mediaIds.filter((id) => sess.has(id))
    if (!toArchive.length) return
    const drop = new Set(toArchive)
    const remainingSessionSet = new Set(live.current.sessionMediaIds.filter((id) => !drop.has(id)))
    setSessionMediaIds((prev) => prev.filter((id) => !drop.has(id)))
    setSelectedId((cur) => (cur && drop.has(cur) ? null : cur))
    setBanner((b) => (b?.sticky && b.tone === 'success' ? null : b))
    if (ids === undefined) {
      setLatestBatchId(null)
      setBatchFilterId(null)
    } else {
      if (live.current.batchFilterId) {
        const bf = getBatchById(live.current.batchFilterId)
        if (!bf || bf.mediaIds.filter((id) => remainingSessionSet.has(id)).length < 2) {
          setBatchFilterId(null)
        }
      }
      if (live.current.latestBatchId) {
        const lb = getBatchById(live.current.latestBatchId)
        if (!lb || lb.mediaIds.filter((id) => remainingSessionSet.has(id)).length < 2) {
          setLatestBatchId(null)
        }
      }
    }
    pushToast({
      kind: 'inline',
      tone: 'info',
      title: toArchive.length === 1 ? '已归入历史归档' : `已将 ${toArchive.length} 项归入历史归档`,
    })
  }

  const computeHistoryClearBuckets = () => {
    const sess = new Set(live.current.sessionMediaIds)
    const resumableTaskIds = new Set(
      live.current.tasks
        .filter((t) => t.status !== 'done')
        .map((t) => t.mediaId),
    )
    const managedSet = new Set(live.current.managedCopyIds)
    const historyIds = live.current.mediaIds.filter((id) => !sess.has(id))
    const droppable = historyIds.filter((id) => !resumableTaskIds.has(id) && !managedSet.has(id))
    const keptManaged = historyIds.filter((id) => !resumableTaskIds.has(id) && managedSet.has(id))
    const keptResumable = historyIds.filter((id) => resumableTaskIds.has(id))
    return { droppable, keptManaged, keptResumable }
  }

  const removeCachedIds = async (
    ids: string[],
    deleteManagedCopies: boolean,
    retry: (failed: string[]) => void,
    fromRefresh = false,
  ): Promise<string[]> => {
    const raw = live.current.rawMap
    const current = (id: string) => !!raw[id] && live.current.rawMap[id] === raw[id]
    let failed: Set<string>
    try {
      const result = await backend.removeMediaCache(ids, deleteManagedCopies, fromRefresh)
      // One ID may have zero or multiple files. Only failed_media_ids identifies failures.
      const valid = Number.isSafeInteger(result.removed_count) && result.removed_count >= 0
      const failures = result.failed_media_ids
      failed = valid && Array.isArray(failures) && failures.every((id) => typeof id === 'string')
        ? new Set(failures)
        : new Set(ids)
    } catch {
      failed = new Set(ids)
    }
    const kept = ids.filter((id) => failed.has(id) && current(id) && (!fromRefresh || isMediaVisible(id)))
    if (kept.length) {
      pushToast({
        kind: 'inline',
        scope: fromRefresh ? visibleScope() : undefined,
        tone: 'bad',
        title: '部分记录清理失败，已保留供重试',
        actions: [{ label: '重试', run: () => retry(kept.filter(current)) }],
      })
    }
    return ids.filter((id) => !failed.has(id) && current(id))
  }

  const unlinkHistoryMedia = async (ids: string[]) => {
    if (!ids.length) return
    const removed = await removeCachedIds(ids, false, (failed) => {
      const eligible = new Set(computeHistoryClearBuckets().droppable)
      void unlinkHistoryMedia(failed.filter((id) => eligible.has(id)))
    })
    const eligible = new Set(computeHistoryClearBuckets().droppable)
    const dropSet = new Set(removed.filter((id) => eligible.has(id)))
    if (!dropSet.size) return
    setTasks((prev) => prev.filter((t) => !(dropSet.has(t.mediaId) && t.status === 'done')))
    setMediaIds((prev) => prev.filter((id) => !dropSet.has(id)))
    setSessionMediaIds((prev) => prev.filter((id) => !dropSet.has(id)))
    setSelectedId((cur) => (cur && dropSet.has(cur) ? null : cur))
    pruneMediaState(dropSet)
    pushToast({ kind: 'inline', tone: 'info', title: `已清理 ${dropSet.size} 条历史记录` })
  }

  const clearHistoryArchive = () => {
    const { droppable, keptManaged, keptResumable } = computeHistoryClearBuckets()
    if (droppable.length > 0) {
      const notes: string[] = []
      if (keptResumable.length > 0) notes.push(`保留 ${keptResumable.length} 个未完成/暂停的续传任务`)
      if (keptManaged.length > 0) notes.push(`保留 ${keptManaged.length} 个应用托管的导入副本`)
      setDialog({
        title: '清空历史归档记录',
        message: `将移除 ${droppable.length} 条历史记录（已下载的本地文件与外部原片不会被删除${notes.length ? `；已自动${notes.join('、')}` : ''}）。`,
        code: 'HISTORY_CLEAR_CONFIRM',
        suggestions: ['如需删除磁盘文件，请在卡片右键选择「移除并移入回收站」'],
        primary: {
          label: `确认清空 (${droppable.length})`,
          run: () => {
            const fresh = computeHistoryClearBuckets()
            const freshSet = new Set(fresh.droppable)
            const finalIds = droppable.filter((id) => freshSet.has(id))
            void unlinkHistoryMedia(finalIds)
            setHistoryDrawerOpenState(false)
          },
        },
      })
      return
    }
    if (keptManaged.length > 0) {
      setDialog({
        title: '删除历史中的托管导入副本？',
        message: `当前历史归档仅剩 ${keptManaged.length} 个应用托管导入副本（位于应用私有 imports 目录），确认后将永久删除这些副本文件。`,
        code: 'HISTORY_MANAGED_CLEAR_CONFIRM',
        suggestions: ['若想保留副本文件，请点取消并先调入本次工作台'],
        primary: {
          label: `永久删除副本 (${keptManaged.length})`,
          run: () => {
            const fresh = computeHistoryClearBuckets()
            const freshSet = new Set(fresh.keptManaged)
            const finalIds = keptManaged.filter((id) => freshSet.has(id))
            if (finalIds.length > 0) void executeRemoveManyMedia(finalIds, true)
            setHistoryDrawerOpenState(false)
          },
        },
      })
      return
    }
    pushToast({
      kind: 'inline',
      tone: 'info',
      title: keptResumable.length > 0 ? '历史中仅剩未完成/暂停的续传任务，已为你安全保留' : '当前没有可清理的历史记录',
    })
  }

  const upsertBatchRecords = (items: ResolvedBatch[]) => {
    if (!items.length) return
    setBatchesById((prev) => {
      const next = { ...prev }
      for (const b of items) next[b.id] = b
      saveStoredBatches(next)
      return next
    })
  }

  const filterExistingBatch = (b: ResolvedBatch | undefined | null): ResolvedBatch | null => {
    if (!b) return null
    const present = b.mediaIds.filter((id) => !!rawMap[id])
    if (present.length < 2) return null
    return present.length === b.mediaIds.length ? b : { ...b, mediaIds: present }
  }

  const synthesizeNaturalBatchFor = (mediaId: string): ResolvedBatch | null => {
    const raw = rawMap[mediaId]
    if (!raw) return null
    let keyId: string | null = null
    let matched: string[] = []
    if (raw.media_album_id != null && raw.media_album_id !== 0) {
      keyId = `album:${raw.chat_id}:${raw.media_album_id}`
      matched = mediaIds.filter((id) => {
        const r = rawMap[id]
        return r && r.chat_id === raw.chat_id && r.media_album_id === raw.media_album_id
      })
    } else {
      const xMatch = mediaId.match(/^ext:x:(?:img_)?(\d+)_\d+$/)
      if (xMatch) {
        const statusId = xMatch[1]
        keyId = `xtweet:${statusId}`
        matched = mediaIds.filter(
          (id) => id.startsWith(`ext:x:${statusId}_`) || id.startsWith(`ext:x:img_${statusId}_`),
        )
      } else {
        const link = (raw.original_link || '').trim()
        if (link && link !== 'tg://saved' && !link.startsWith('local-file://')) {
          keyId = `link:${link}`
          matched = mediaIds.filter((id) => (rawMap[id]?.original_link || '').trim() === link)
        }
      }
    }
    if (!keyId || matched.length < 2) return null
    return {
      id: keyId,
      url: raw.original_link || '',
      label: raw.source_label ? `${raw.source_label} · ${raw.title}` : raw.title,
      platform: mediaById[mediaId]?.platform ?? (mediaId.startsWith('ext:') && isNonTelegramMediaId(mediaId) ? 'web' : 'telegram'),
      mediaIds: matched,
      createdAt: 0,
    }
  }

  const batchForMedia = (mediaId: string): ResolvedBatch | null => {
    const candidates = Object.values(batchesById)
      .filter((b) => b.mediaIds.includes(mediaId) && b.sourceKind !== 'multi_input')
      .sort((a, b) => b.createdAt - a.createdAt)
    for (const c of candidates) {
      const valid = filterExistingBatch(c)
      if (valid) return valid
    }
    return synthesizeNaturalBatchFor(mediaId)
  }

  const getBatchById = (batchId: string): ResolvedBatch | null => {
    const stored = filterExistingBatch(batchesById[batchId])
    if (stored) return stored
    if (batchId.startsWith('album:')) {
      const rest = batchId.slice('album:'.length).split(':')
      const cid = Number(rest[0])
      const aid = Number(rest[1])
      const anchor = mediaIds.find((id) => rawMap[id]?.chat_id === cid && rawMap[id]?.media_album_id === aid)
      return anchor ? synthesizeNaturalBatchFor(anchor) : null
    }
    if (batchId.startsWith('xtweet:')) {
      const sid = batchId.slice('xtweet:'.length)
      const anchor = mediaIds.find((id) => id.startsWith(`ext:x:${sid}_`))
      return anchor ? synthesizeNaturalBatchFor(anchor) : null
    }
    if (batchId.startsWith('link:')) {
      const link = batchId.slice('link:'.length)
      const anchor = mediaIds.find((id) => (rawMap[id]?.original_link || '').trim() === link)
      return anchor ? synthesizeNaturalBatchFor(anchor) : null
    }
    return null
  }

  const latestBatch = useMemo(() => {
    if (!latestBatchId) return null
    return filterExistingBatch(batchesById[latestBatchId])
  }, [latestBatchId, batchesById, rawMap])

  const dismissLatestBatch = (targetBatchId?: string) => {
    const bid = targetBatchId ?? live.current.latestBatchId
    if (!bid) {
      setBatchFilterId(null)
      setLatestBatchId(null)
      return
    }
    if (live.current.batchFilterId === bid) setBatchFilterId(null)
    if (live.current.latestBatchId === bid) setLatestBatchId(null)
  }

  const parse = (text: string) => {
    const links = detectLinks(text)
    if (!links.length) {
      showBanner({
        tone: 'warning',
        title: '没有识别到链接',
        detail: '支持粘贴 Telegram 链接、YouTube / X / TikTok 或 B站 / 抖音 / 小红书分享口令。',
      })
      return
    }
    const ok = links.filter((l) => l.supported)
    if (!ok.length) {
      const l = links[0]
      if (l.kind === 'channel') {
        showBanner({
          tone: 'warning',
          title: '这是频道主页，请粘贴具体的消息链接',
          detail: `例如 t.me/${l.handle?.slice(1)}/1024 —— 在 Telegram 中右键消息 → 复制消息链接`,
        })
      } else {
        showBanner({
          tone: 'warning',
          title: '无法识别的链接',
          detail: '支持 t.me/... 链接，或以 http:// / https:// 开头的国内外视频链接与分享口令。',
        })
      }
      return
    }

    if (ok.every((l) => l.kind === 'invite')) {
      showBanner({
        tone: 'error',
        title: '无法直接解析群组邀请链接',
        detail: '请先加入群组，再复制消息链接解析。',
        action: { label: '查看详情', run: () => setDialog(inviteError(ok[0].url)) },
      })
      return
    }

    const targets = ok.filter((l) => l.kind !== 'invite')
    const hasExternal = targets.some((l) => l.platform !== 'telegram')

    setParsing({ count: Math.min(targets.length, 4) })
    showBanner({
      tone: 'loading',
      title: targets.length > 1 ? `正在解析 ${targets.length} 条链接…` : '正在解析视频链接…',
      detail:
        targets.length > 1
          ? '正在并行提取多平台视频元数据与封面'
          : `${targets[0].url} · ${targets[0].label}`,
    })

    void (async () => {
      const startTgEpoch = tgSessionEpochRef.current
      const startOwnerUid = catalogOwnerTgUidRef.current
      const isStaleTg = () =>
        tgSessionEpochRef.current !== startTgEpoch ||
        catalogOwnerTgUidRef.current !== startOwnerUid
      const allResolved: RustMediaDescriptor[] = []
      const perLinkBatches: ResolvedBatch[] = []
      let lastErr: string | null = null
      let lastErrIsTelegram = false
      for (const l of targets) {
        if (l.platform === 'telegram' && isStaleTg()) {
          continue
        }
        try {
          const items = await backend.resolveLink(l.url)
          if (l.platform === 'telegram' && isStaleTg()) {
            continue
          }
          const linkIds: string[] = []
          for (const it of items) {
            if (!isNonTelegramMediaId(it.media_id) && isStaleTg()) {
              continue
            }
            if (!linkIds.includes(it.media_id)) linkIds.push(it.media_id)
            if (!allResolved.some((x) => x.media_id === it.media_id)) allResolved.push(it)
          }
          if (linkIds.length >= 2) {
            const first = items[0]
            perLinkBatches.push({
              id: uid('batch'),
              url: l.url,
              label: first.source_label
                ? `${first.source_label} · ${first.title || l.label}`
                : first.title || l.label,
              platform: l.platform ?? 'web',
              mediaIds: linkIds,
              createdAt: Date.now(),
              sourceKind: 'single_link',
            })
          }
        } catch (err) {
          if (l.platform === 'telegram' && isStaleTg()) continue
          lastErr = String(err)
          lastErrIsTelegram = l.platform === 'telegram'
        }
      }
      setParsing(null)

      let commitResolved = allResolved
      let commitPerLinkBatches = perLinkBatches
      let commitTargets = targets
      if (isStaleTg()) {
        if (lastErrIsTelegram) lastErr = null
        commitResolved = allResolved.filter((d) => isNonTelegramMediaId(d.media_id))
        commitPerLinkBatches = perLinkBatches
          .filter((b) => b.platform !== 'telegram')
          .map((b) => ({ ...b, mediaIds: b.mediaIds.filter((id) => isNonTelegramMediaId(id)) }))
          .filter((b) => b.mediaIds.length >= 2)
        commitTargets = targets.filter((t) => t.platform !== 'telegram')
        if (!commitResolved.length && !lastErr) return
      }

      if (!commitResolved.length) {
        if (lastErr) {
          if (handleDailyQuotaError(lastErr)) return
          showErrorDialogFromMessage(lastErr, hasExternal)
        } else {
          showBanner({ tone: 'warning', title: '该消息或页面中未检测到可下载的视频', detail: '请确认链接包含公开或已授权的视频内容。' })
        }
        return
      }

      const added = upsertResolvedDescriptors(commitResolved)
      const resolvedIds = commitResolved.map((d) => d.media_id)
      const toStore = [...commitPerLinkBatches]
      let activeBatchId: string | null = null
      if (resolvedIds.length >= 2) {
        if (commitPerLinkBatches.length === 1 && commitTargets.length === 1) {
          activeBatchId = commitPerLinkBatches[0].id
        } else {
          const anchorTarget = commitTargets[0] ?? targets[0]
          const combined: ResolvedBatch = {
            id: uid('batch'),
            url: anchorTarget.url,
            label:
              commitTargets.length > 1
                ? `${commitTargets.length} 条链接合集（共 ${resolvedIds.length} 个视频）`
                : commitResolved[0].source_label
                  ? `${commitResolved[0].source_label} · ${commitResolved[0].title || anchorTarget.label}`
                  : commitResolved[0].title || anchorTarget.label,
            platform: anchorTarget.platform ?? 'web',
            mediaIds: resolvedIds,
            createdAt: Date.now(),
            sourceKind: commitTargets.length > 1 ? 'multi_input' : 'single_link',
          }
          toStore.push(combined)
          activeBatchId = combined.id
        }
      }
      upsertBatchRecords(toStore)
      setLatestBatchId(activeBatchId)
      setBatchFilterId(null)
      setWorkbenchScopeState('session')
      setFresh(added.length ? added : resolvedIds)
      setSelectedId(commitResolved[0].media_id)
      setSourceFilter(null)
      if (resolvedIds.length >= 2) {
        const priv = live.current.settings.privacy_mode
        const firstIsImg = commitResolved[0].video.mime_type.startsWith('image/')
        showBanner({
          tone: 'success',
          sticky: true,
          title: added.length
            ? `解析完成 · 共 ${resolvedIds.length} 个视频（新增 ${added.length} 个）`
            : `已定位同链接 ${resolvedIds.length} 个视频`,
          detail: maskPrivacyTitle(
            commitResolved[0].title || commitResolved[0].video.file_name,
            priv,
            firstIsImg ? 'image' : 'video',
          ),
          action: {
            label: `全部下载 (${resolvedIds.length})`,
            run: () => {
              const sess = new Set(live.current.sessionMediaIds)
              const allow = new Set(
                live.current.mediaIds.filter((id) => (live.current.workbenchScope === 'session' ? sess.has(id) : !sess.has(id))),
              )
              const scopedIds = resolvedIds.filter((id) => allow.has(id) && !!live.current.rawMap[id])
              if (!scopedIds.length) {
                pushToast({ kind: 'inline', tone: 'info', title: '该批次已不在当前视图范围内' })
                return
              }
              enqueueMany(scopedIds)
            },
          },
        })
      } else if (added.length) {
        const priv = live.current.settings.privacy_mode
        const firstIsImg = commitResolved[0].video.mime_type.startsWith('image/')
        showBanner({
          tone: 'success',
          title: `解析完成 · 新增 ${added.length} 个视频`,
          detail: maskPrivacyTitle(
            commitResolved[0].title || commitResolved[0].video.file_name,
            priv,
            firstIsImg ? 'image' : 'video',
          ),
        })
      } else {
        showBanner({ tone: 'info', title: '该视频已在列表中', detail: '已为你定位到对应条目。' })
      }
    })()
  }

  const applyImportedLocal = (res: {
    descriptor: RustMediaDescriptor
    local_path: string
    cover_url: string | null
    owned_media_seq?: number
    managed_copy?: boolean
  }) => {
    noteOwnedMediaSeq(res.owned_media_seq, res.descriptor.media_id)
    if (res.managed_copy) {
      setManagedCopyIds((prev) => (prev.includes(res.descriptor.media_id) ? prev : [...prev, res.descriptor.media_id]))
    }
    upsertResolvedDescriptors([res.descriptor])
    setLocalPaths((prev) => ({ ...prev, [res.descriptor.media_id]: res.local_path }))
    if (res.cover_url) {
      setCoverUrls((prev) => ({ ...prev, [res.descriptor.media_id]: res.cover_url! }))
    }
    setWorkbenchScopeState('session')
    setSelectedId(res.descriptor.media_id)
    setFresh([res.descriptor.media_id])
    setSourceFilter(null)
    navigate('workbench')
    pushToast({
      kind: 'inline',
      tone: 'ok',
      title: '已导入本地视频',
      body: res.descriptor.title,
    })
  }

  const importLocalVideo = async () => {
    try {
      const pickedList = await backend.pickLocalVideos(live.current.downloadDir)
      if (!pickedList.length) return
      showBanner({
        tone: 'loading',
        title: pickedList.length === 1 ? '正在读取本地视频元数据…' : `正在批量导入 ${pickedList.length} 个本地视频…`,
        detail: pickedList[0],
      })
      const imported: { descriptor: RustMediaDescriptor; local_path: string; cover_url: string | null; owned_media_seq?: number }[] = []
      for (const picked of pickedList) {
        try {
          const res = await backend.importLocalVideoPath(picked)
          imported.push(res)
        } catch {
          // 跳过单个无法读取的文件，继续导入其余选中视频
        }
      }
      dismissBanner()
      if (!imported.length) {
        pushToast({ kind: 'inline', tone: 'info', title: '未导入任何有效本地视频' })
        return
      }
      if (imported.length === 1) {
        applyImportedLocal(imported[0])
        return
      }
      for (const res of imported) {
        noteOwnedMediaSeq(res.owned_media_seq, res.descriptor.media_id)
      }
      const added = upsertResolvedDescriptors(imported.map((r) => r.descriptor))
      setLocalPaths((prev) => {
        const next = { ...prev }
        for (const r of imported) next[r.descriptor.media_id] = r.local_path
        return next
      })
      setCoverUrls((prev) => {
        const next = { ...prev }
        for (const r of imported) {
          if (r.cover_url) next[r.descriptor.media_id] = r.cover_url
        }
        return next
      })
      setWorkbenchScopeState('session')
      setSelectedId(imported[0].descriptor.media_id)
      setFresh(added.length ? added : imported.map((r) => r.descriptor.media_id))
      setSourceFilter(null)
      navigate('workbench')
      pushToast({
        kind: 'inline',
        tone: 'ok',
        title: `已批量导入 ${imported.length} 个本地视频`,
        body: imported[0].descriptor.title,
      })
    } catch (e) {
      showBanner({ tone: 'error', title: '导入本地视频失败', detail: String(e) })
    }
  }

  const refreshMediaList = async (opts?: { silent?: boolean }) => {
    if (refreshingMediaRef.current) return
    refreshingMediaRef.current = true
    setRefreshingMedia(true)
    try {
      const startTgEpoch = tgSessionEpochRef.current
      const withoutPath: string[] = []
      const candidates: { id: string; path: string; isLocalImport: boolean; current: () => boolean }[] = []
      for (const id of live.current.mediaIds) {
        const m = live.current.mediaById[id]
        const raw = live.current.rawMap[id]
        const t = taskFor(id)
        if (!raw || !m || t?.status === 'downloading' || t?.status === 'queued') continue
        const isLocalImport = id.startsWith('local:') || m.platform === 'local'
        const localPath = live.current.localPaths[id]
        if (!isLocalImport && t?.status !== 'done' && !localPath && !t?.localPath && !m.localPath) continue
        const path = t?.localPath || localPath || m.localPath || (isLocalImport ? '' : filePath(m, live.current.downloadDir))
        if (!path) {
          withoutPath.push(id)
          continue
        }
        // Task updates replace the object even when a re-download reuses its ID and path.
        const current = () => {
          const cur = live.current
          const item = cur.mediaById[id]
          if (!item || cur.rawMap[id] !== raw || taskFor(id) !== t || cur.localPaths[id] !== localPath) return false
          if (!isNonTelegramMediaId(id) && tgSessionEpochRef.current !== startTgEpoch) return false
          return (t?.localPath || cur.localPaths[id] || filePath(item, cur.downloadDir)) === path
        }
        candidates.push({ id, path, isLocalImport, current })
      }

      const metas = candidates.length && backend.isTauri()
        ? await backend.checkLocalFilesMeta(candidates.map((c) => c.path)).catch(() => [])
        : []
      const missingImports = candidates
        .filter((c, i) => c.isLocalImport && isConfirmedMissing(metas[i]) && c.current())
        .map((c) => c.id)
      const removed = new Set(
        missingImports.length
          ? await removeCachedIds(missingImports, false, () => void refreshMediaList(), true)
          : [],
      )
      const removedLocalIds: string[] = []
      const missingDownloadedIds: string[] = []
      const presentMeta: Record<string, { sizeBytes: number; modifiedMs: number }> = {}
      let unverified = withoutPath.filter(isMediaVisible).length
      let verified = 0
      candidates.forEach((c, idx) => {
        if (!c.current()) {
          if (isMediaVisible(c.id)) unverified++
          return
        }
        const info = metas[idx]
        if (info?.exists) {
          presentMeta[c.id] = { sizeBytes: info.size_bytes, modifiedMs: info.modified_ms }
          if (isMediaVisible(c.id)) verified++
        } else if (!isConfirmedMissing(info)) {
          if (isMediaVisible(c.id)) unverified++
        } else if (c.isLocalImport) {
          if (removed.has(c.id)) removedLocalIds.push(c.id)
        } else {
          missingDownloadedIds.push(c.id)
        }
      })

      if (Object.keys(presentMeta).length > 0 || removedLocalIds.length > 0 || missingDownloadedIds.length > 0) {
        setFileMetaById((prev) => {
          const next = { ...prev, ...presentMeta }
          for (const id of removedLocalIds) delete next[id]
          for (const id of missingDownloadedIds) delete next[id]
          return next
        })
      }

      if (removedLocalIds.length > 0) {
        const dropSet = new Set(removedLocalIds)
        setMediaIds((prev) => prev.filter((id) => !dropSet.has(id)))
        setSessionMediaIds((prev) => prev.filter((id) => !dropSet.has(id)))
        setManagedCopyIds((prev) => prev.filter((id) => !dropSet.has(id)))
        setSelectedId((cur) => (cur && dropSet.has(cur) ? null : cur))
        setTasks((prev) => prev.filter((t) => !dropSet.has(t.mediaId)))
        pruneMediaState(dropSet)
      }

      if (missingDownloadedIds.length > 0) {
        const resetSet = new Set(missingDownloadedIds)
        setLocalPaths((prev) => {
          const next = { ...prev }
          for (const id of missingDownloadedIds) delete next[id]
          return next
        })
        setTasks((prev) => prev.filter((t) => !(resetSet.has(t.mediaId) && t.status === 'done')))
      }

      if (live.current.downloadDir) {
        void refreshDiskFree(live.current.downloadDir)
      }

      const removedCount = removedLocalIds.filter(isMediaVisible).length
      const resetCount = missingDownloadedIds.filter(isMediaVisible).length
      const parts: string[] = []
      if (removedCount) parts.push(`移除 ${removedCount} 个已删本地视频`)
      if (resetCount) parts.push(`重置 ${resetCount} 个已删下载状态`)
      if (unverified && !opts?.silent) parts.push(`${unverified} 个文件暂时无法校验`)
      if (parts.length) {
        pushToast({ kind: 'inline', scope: visibleScope(), tone: 'info', title: '本地文件检查结果', body: parts.join(' · ') })
      } else if (!opts?.silent && !missingImports.some(isMediaVisible)) {
        pushToast({
          kind: 'inline',
          tone: 'ok',
          title: '媒体列表已是最新',
          scope: visibleScope(),
          body: verified ? `已校验 ${verified} 个本地文件，均正常存在` : '当前暂无已下载或本地视频',
        })
      }
    } finally {
      refreshingMediaRef.current = false
      setRefreshingMedia(false)
    }
  }

  const importLocalVideoFile = async (file: File) => {
    let uploadId: string | null = null
    try {
      const maxBytes = 300 * 1024 * 1024
      if (file.size <= 0) {
        showBanner({ tone: 'warning', title: '所选视频文件为空', detail: file.name })
        return
      }
      if (file.size > maxBytes) {
        showBanner({
          tone: 'warning',
          title: '文件过大（移动端单次流式导入上限 300 MB）',
          detail: '大体积片源建议使用标准直链或局域网共享直接打开播放。',
        })
        return
      }
      showBanner({ tone: 'loading', title: '正在分块流式导入本地视频…', detail: file.name })
      uploadId = await backend.beginImportLocalVideo(file.name, file.size)
      const chunkSize = 2 * 1024 * 1024
      for (let offset = 0; offset < file.size; offset += chunkSize) {
        const slice = file.slice(offset, Math.min(offset + chunkSize, file.size))
        const chunkBuf = await slice.arrayBuffer()
        await backend.appendImportLocalVideoChunk(uploadId, new Uint8Array(chunkBuf))
      }
      // 保留 uploadId 直到 finishImportLocalVideo 真正返回，失败时 catch 仍可向原生层发送 abort 兜底清理（修复 P1 #6）
      const res = await backend.finishImportLocalVideo(uploadId)
      uploadId = null
      dismissBanner()
      applyImportedLocal(res)
    } catch (e) {
      if (uploadId) {
        void backend.abortImportLocalVideo(uploadId).catch(() => {})
      }
      showBanner({ tone: 'error', title: '导入本地视频失败', detail: String(e) })
    }
  }

  const syncSaved = () => {
    if (!live.current.account) {
      showBanner({
        tone: 'warning',
        sticky: true,
        title: '同步收藏夹需要登录 Telegram 账号',
        detail: '收藏夹（Saved Messages）属于个人云端隐私数据。',
        action: { label: '立即登录', run: () => openOnboarding() },
      })
      openOnboarding()
      return
    }
    if (syncing) return
    const startTgEpoch = tgSessionEpochRef.current
    setSyncing(true)
    showBanner({ tone: 'loading', title: '正在同步收藏夹 (Saved Messages)…', detail: '读取你转发给自己的视频消息' })
    void backend
      .syncSavedMessages()
      .then((list) => {
        if (tgSessionEpochRef.current !== startTgEpoch) return
        if (!list.length) {
          showBanner({ tone: 'info', title: '收藏夹中暂无视频消息', detail: '向自己的 Saved Messages 转发一条视频后即可在此同步' })
          return
        }
        const added = upsertResolvedDescriptors(list)
        setWorkbenchScopeState('session')
        setFresh(added.length ? added : list.map((d) => d.media_id))
        setSelectedId(list[0].media_id)
        if (added.length) {
          showBanner({
            tone: 'success',
            title: `收藏夹已同步 · 新增 ${added.length} 个视频`,
            detail: `本次读取到 ${list.length} 个视频`,
          })
        } else {
          showBanner({ tone: 'success', title: '收藏夹已是最新', detail: `共 ${list.length} 个视频` })
        }
      })
      .catch((err) => {
        if (tgSessionEpochRef.current !== startTgEpoch) return
        showErrorDialogFromMessage(String(err))
      })
      .finally(() => setSyncing(false))
  }

  const cancelAndDropTasksForMediaIds = (dropSet: Set<string>) => {
    const matching = live.current.tasks.filter((t) => dropSet.has(t.mediaId))
    for (const t of matching) {
      if (t.status !== 'done') {
        const m = live.current.mediaById[t.mediaId]
        const raw = live.current.rawMap[t.mediaId]
        void backend.cancelDownload(
          t.mediaId,
          raw?.video.file_name ?? m?.fileName,
          raw?.source_label,
          raw?.title ?? m?.title,
        )
      }
    }
    if (matching.length > 0) {
      setTasks((prev) => prev.filter((t) => !dropSet.has(t.mediaId)))
    }
  }

  const pruneMediaState = (dropSet: Set<string>) => {
    for (const id of dropSet) {
      pendingMediaSeqRef.current.delete(id)
    }
    setRawMap((prev) => {
      let changed = false
      const next = { ...prev }
      for (const id of dropSet) {
        if (id in next) {
          delete next[id]
          changed = true
        }
      }
      return changed ? next : prev
    })
    setLocalPaths((prev) => {
      let changed = false
      const next = { ...prev }
      for (const id of dropSet) {
        if (id in next) {
          delete next[id]
          changed = true
        }
      }
      return changed ? next : prev
    })
    setCoverUrls((prev) => {
      let changed = false
      const next = { ...prev }
      for (const id of dropSet) {
        if (id in next) {
          delete next[id]
          changed = true
        }
      }
      return changed ? next : prev
    })
    setFileMetaById((prev) => {
      let changed = false
      const next = { ...prev }
      for (const id of dropSet) {
        if (id in next) {
          delete next[id]
          changed = true
        }
      }
      return changed ? next : prev
    })
    let batchesChanged = false
    const nextBatches: Record<string, ResolvedBatch> = {}
    const removedBatchIds = new Set<string>()
    for (const [bid, batch] of Object.entries(live.current.batchesById)) {
      const filteredIds = batch.mediaIds.filter((id) => !dropSet.has(id))
      if (filteredIds.length !== batch.mediaIds.length) batchesChanged = true
      if (filteredIds.length >= 2) {
        nextBatches[bid] = filteredIds.length === batch.mediaIds.length ? batch : { ...batch, mediaIds: filteredIds }
      } else {
        removedBatchIds.add(bid)
        batchesChanged = true
      }
    }
    if (batchesChanged) {
      saveStoredBatches(nextBatches)
      setBatchesById(nextBatches)
      live.current.batchesById = nextBatches
    }
    const inSession = live.current.workbenchScope === 'session'
    const remainingIds = live.current.mediaIds.filter(
      (id) => !dropSet.has(id) && live.current.sessionIdSet.has(id) === inSession,
    )
    const remainingIdSet = new Set(remainingIds)
    const isBatchDead = (bid: string | null) => {
      if (!bid) return false
      if (removedBatchIds.has(bid)) return true
      const b = nextBatches[bid] ?? getBatchById(bid)
      if (!b) return true
      return b.mediaIds.filter((id) => remainingIdSet.has(id)).length < 2
    }
    if (isBatchDead(live.current.latestBatchId)) setLatestBatchId(null)
    if (isBatchDead(live.current.batchFilterId)) setBatchFilterId(null)
  }

  const executeRemoveManyMedia = async (ids: string[], deleteManagedCopies = false, singleMode = false, trashedPath?: string) => {
    const validIds = [...new Set(ids)].filter((id) => !!live.current.rawMap[id])
    if (!validIds.length) return
    const managedSet = new Set(live.current.managedCopyIds)
    const hasManagedTarget = deleteManagedCopies && validIds.some((id) => managedSet.has(id))
    const okIds = await removeCachedIds(validIds, hasManagedTarget, (failed) => {
      if (singleMode && failed.length) void removeMedia(failed[0], trashedPath)
      else removeManyMedia(failed)
    })
    if (!okIds.length) return
    const dropSet = new Set(okIds)
    const firstTitle = live.current.mediaById[okIds[0]]?.title
    const visible = isMediaVisible(okIds[0])
    cancelAndDropTasksForMediaIds(dropSet)
    setMediaIds((prev) => prev.filter((id) => !dropSet.has(id)))
    setSessionMediaIds((prev) => prev.filter((id) => !dropSet.has(id)))
    setManagedCopyIds((prev) => prev.filter((id) => !dropSet.has(id)))
    setSelectedId((cur) => (cur && dropSet.has(cur) ? null : cur))
    pruneMediaState(dropSet)
    if (trashedPath) {
      if (!visible) return
      pushToast({
        kind: 'inline',
        tone: 'ok',
        title: live.current.isMobileLayout ? '已从列表移除并删除本地副本' : '已移除记录并将本地文件移入回收站',
        scope: visibleScope(),
        body: maskPrivacyPath(trashedPath, live.current.settings.privacy_mode),
      })
    } else if (singleMode && visible) {
      pushToast({
        kind: 'inline',
        tone: 'info',
        title: '已从列表移除',
        scope: visibleScope(),
        body: maskPrivacyTitle(firstTitle || '', live.current.settings.privacy_mode),
      })
    } else if (!singleMode) {
      pushToast({ kind: 'inline', tone: 'info', title: `已从列表移除 ${okIds.length} 个视频` })
    }
  }

  const removeMedia = async (id: string, trashedPath?: string) => {
    const raw = live.current.rawMap[id]
    if (!raw) return
    const task = taskFor(id)
    const currentPath = () => taskFor(id)?.localPath || live.current.localPaths[id] || live.current.mediaById[id]?.localPath
    const path = currentPath()
    if (trashedPath && path !== trashedPath) return
    if (live.current.managedCopyIds.includes(id)) {
      const [info] = path ? await backend.checkLocalFilesMeta([path]).catch(() => []) : []
      if (live.current.rawMap[id] !== raw || taskFor(id) !== task || currentPath() !== path) return
      if (isConfirmedMissing(info)) {
        await executeRemoveManyMedia([id], true, true, trashedPath)
        return
      }
      if (trashedPath || !info?.exists) {
        pushToast({
          kind: 'inline',
          mediaId: id,
          tone: 'bad',
          title: '暂时无法确认副本状态，已保留记录',
          actions: [{ label: '重试', run: () => void removeMedia(id, trashedPath) }],
        })
        return
      }
      if (!isMediaVisible(id)) return
      const title = maskPrivacyTitle(live.current.mediaById[id]?.title || '', live.current.settings.privacy_mode)
      setDialog({
        title: '移除应用托管的导入副本？',
        message: `「${title || '该媒体'}」是由应用托管的导入副本，移除后将永久删除应用私有 imports 目录中的副本文件。`,
        code: 'MANAGED_COPY_DELETE_CONFIRM',
        suggestions: ['外部磁盘上的原始文件不受影响'],
        primary: {
          label: '确认移除并删除副本',
          run: () => void executeRemoveManyMedia([id], true, true),
        },
      })
      return
    }
    await executeRemoveManyMedia([id], false, true, trashedPath)
  }

  const removeManyMedia = (ids: string[]) => {
    if (!ids.length) return
    const managedSet = new Set(live.current.managedCopyIds)
    const managedCount = ids.filter((id) => managedSet.has(id)).length
    if (managedCount > 0) {
      setDialog({
        title: '移除包含托管副本的媒体？',
        message: `所选 ${ids.length} 项中有 ${managedCount} 项为应用托管导入副本，确认移除后将永久删除这些副本文件。`,
        code: 'MANAGED_COPY_DELETE_CONFIRM',
        suggestions: ['外部磁盘上的原始文件不受影响'],
        primary: {
          label: `确认移除 (${ids.length})`,
          run: () => void executeRemoveManyMedia(ids, true),
        },
      })
      return
    }
    void executeRemoveManyMedia(ids)
  }

  const removeMediaAndTrashFile = async (id: string) => {
    const m = live.current.mediaById[id]
    const task = live.current.tasks.find((t) => t.mediaId === id)
    const target = task?.localPath || m?.localPath || live.current.localPaths[id]
    if (!target) {
      await removeMedia(id)
      return
    }
    try {
      await backend.trashLocalFile(target, null)
      await removeMedia(id, target)
    } catch (e) {
      pushToast({
        kind: 'inline',
        tone: 'bad',
        title: '删除本地文件失败',
        body: scrubPrivacyDiagnostic(String(e), live.current.settings.privacy_mode),
      })
    }
  }

  /* ——— 下载调度与队列 ——— */
  const startTaskInBackend = (
    mediaId: string,
    overrideRaw?: RustMediaDescriptor,
    qualityOverride?: DownloadQuality,
  ) => {
    const raw = overrideRaw ?? live.current.rawMap[mediaId]
    if (!raw) return
    const isSaved = raw.source_label.includes('收藏夹') || raw.original_link.toLowerCase().includes('tg://saved')
    const baseName = raw.video.file_name || 'video.mp4'
    const reqTgEpoch = tgSessionEpochRef.current
    void backend
      .startDownload({
        mediaId,
        originalLink: raw.original_link || '',
        isSaved,
        fileName: baseName,
        sourceLabel: raw.source_label,
        title: raw.title,
        qualityOverride: clampOssWebQuality(qualityOverride) ?? null,
      })
      .catch((e) => {
        if (!isNonTelegramMediaId(mediaId) && tgSessionEpochRef.current !== reqTgEpoch) return
        const msg = String(e)
        if (handleDailyQuotaError(msg)) {
          setTasks((ts) => ts.filter((t) => t.mediaId !== mediaId))
          return
        }
        setTasks((ts) =>
          ts.map((t) => (t.mediaId === mediaId ? { ...t, status: 'failed', error: msg } : t)),
        )
      })
  }

  const enqueue = (mediaId: string, qualityOverride?: DownloadQuality) => {
    if (
      !mediaId.startsWith('ext:') &&
      !mediaId.startsWith('direct:') &&
      !mediaId.startsWith('hls:') &&
      !mediaId.startsWith('local:') &&
      !live.current.savedConfig &&
      !live.current.account
    ) {
      if (isMobileLayout) {
        openOnboarding('login')
      } else {
        void quickConnectQr()
      }
      return
    }
    const existing = live.current.tasks.find((t) => t.mediaId === mediaId)
    if (existing) {
      const nextQ = qualityOverride ?? existing.requestedQuality
      if (existing.status === 'paused' || existing.status === 'failed') {
        setTasks((ts) =>
          ts.map((t) =>
            t.id === existing.id
              ? { ...t, status: 'queued', queuedAt: Date.now(), interrupted: false, error: undefined, requestedQuality: nextQ }
              : t,
          ),
        )
        startTaskInBackend(mediaId, undefined, nextQ)
      } else if (existing.status === 'done' && qualityOverride) {
        // Allow re-downloading in another quality or extracting M4A audio!
        setTasks((ts) =>
          ts.map((t) =>
            t.id === existing.id
              ? { ...t, status: 'queued', received: 0, speed: 0, queuedAt: Date.now(), error: undefined, requestedQuality: qualityOverride }
              : t,
          ),
        )
        startTaskInBackend(mediaId, undefined, qualityOverride)
      }
      return
    }
    const m = live.current.mediaById[mediaId]
    if (!m) return
    const now = Date.now()
    setTasks((ts) => [
      {
        id: uid('t'),
        mediaId,
        status: 'queued',
        received: 0,
        total: m.sizeBytes,
        speed: 0,
        queuedAt: now,
        createdAt: now,
        requestedQuality: qualityOverride,
        history: [],
      },
      ...ts,
    ])
    startTaskInBackend(mediaId, undefined, qualityOverride)
    pushToast({
      kind: 'inline',
      mediaId,
      tone: 'ok',
      title: '已加入多线程下载队列',
      body: maskPrivacyTitle(m.title, live.current.settings.privacy_mode, m.mediaKind === 'image' ? 'image' : 'video'),
      actions: [{ label: '查看', run: () => isMediaVisible(mediaId) && navigate('downloads') }],
    })
  }

  const enqueueMany = (ids: string[], qualityOverride?: DownloadQuality): number => {
    const unique = [...new Set(ids)].filter((id) => {
      const m = live.current.mediaById[id]
      return !!m && !id.startsWith('local:') && m.platform !== 'local'
    })
    if (!unique.length) return 0

    const needsTgAuth = unique.some(
      (id) =>
        !id.startsWith('ext:') &&
        !id.startsWith('direct:') &&
        !id.startsWith('hls:') &&
        !id.startsWith('local:'),
    )
    if (needsTgAuth && !live.current.savedConfig && !live.current.account) {
      if (isMobileLayout) openOnboarding('login')
      else void quickConnectQr()
      return 0
    }

    const existingByMedia = new Map(live.current.tasks.map((t) => [t.mediaId, t]))
    const toCreate: DownloadTask[] = []
    const toResumeIds = new Set<string>()
    const startIds: string[] = []
    const now = Date.now()

    unique.forEach((id, idx) => {
      const m = live.current.mediaById[id]
      if (!m) return
      const ex = existingByMedia.get(id)
      if (!ex) {
        if (live.current.localPaths[id]) return
        toCreate.push({
          id: uid('t'),
          mediaId: id,
          status: 'queued',
          received: 0,
          total: m.sizeBytes,
          speed: 0,
          queuedAt: now + idx,
          createdAt: now + idx,
          requestedQuality: qualityOverride,
          history: [],
        })
        startIds.push(id)
      } else if (ex.status === 'paused' || ex.status === 'failed' || (ex.status === 'done' && qualityOverride)) {
        toResumeIds.add(ex.id)
        startIds.push(id)
      }
    })

    if (!startIds.length) {
      if (unique.some(isMediaVisible)) {
        pushToast({ kind: 'inline', scope: visibleScope(), tone: 'info', title: '该组视频已全部在下载队列或已完成' })
      }
      return 0
    }

    setTasks((ts) => [
      ...toCreate,
      ...ts.map((t) =>
        toResumeIds.has(t.id)
          ? {
              ...t,
              status: 'queued' as const,
              queuedAt: Date.now(),
              resumeAt: t.total > 0 && t.received > 0 ? t.received / t.total : t.resumeAt,
              interrupted: false,
              error: undefined,
              requestedQuality: qualityOverride ?? t.requestedQuality,
            }
          : t,
      ),
    ])
    for (const id of startIds) {
      const effectiveQ = qualityOverride ?? existingByMedia.get(id)?.requestedQuality
      startTaskInBackend(id, undefined, effectiveQ)
    }
    const visibleCount = startIds.filter(isMediaVisible).length
    if (!visibleCount) return startIds.length
    pushToast({
      kind: 'inline',
      scope: visibleScope(),
      tone: 'ok',
      title: live.current.settings.privacy_mode ? '已加入下载队列' : `已将 ${visibleCount} 个视频加入下载队列`,
      actions: [{ label: '查看队列', run: () => navigate('downloads') }],
    })
    return startIds.length
  }

  const importDescriptors = (list: RustMediaDescriptor[], autoDownload = false) => {
    if (!list.length) return
    const added = upsertResolvedDescriptors(list)
    setWorkbenchScopeState('session')
    setFresh(added.length ? added : list.map((d) => d.media_id))
    setSelectedId(list[0].media_id)
    setSourceFilter(null)
    navigate('workbench')

    if (!autoDownload) {
      showBanner({
        tone: 'success',
        title: `已导入 ${list.length} 个视频到工作台`,
        detail: `其中新增 ${added.length} 个视频`,
      })
      return
    }

    const toCreate: DownloadTask[] = []
    const toResumeIds: string[] = []
    const startItems: RustMediaDescriptor[] = []
    const now = Date.now()
    const existingByMedia = new Map(live.current.tasks.map((t) => [t.mediaId, t]))

    list.forEach((d, idx) => {
      const ex = existingByMedia.get(d.media_id)
      if (!ex) {
        toCreate.push({
          id: uid('t'),
          mediaId: d.media_id,
          status: 'queued',
          received: 0,
          total: d.video.file_size_bytes,
          speed: 0,
          queuedAt: now + idx,
          createdAt: now + idx,
          history: [],
        })
        startItems.push(d)
      } else if (ex.status === 'paused' || ex.status === 'failed') {
        toResumeIds.push(ex.id)
        startItems.push(d)
      }
    })

    if (toCreate.length || toResumeIds.length) {
      const resumeSet = new Set(toResumeIds)
      setTasks((ts) => [
        ...toCreate,
        ...ts.map((t) =>
          resumeSet.has(t.id)
            ? {
                ...t,
                status: 'queued' as const,
                queuedAt: Date.now(),
                interrupted: false,
                error: undefined,
              }
            : t,
        ),
      ])
      for (const d of startItems) {
        startTaskInBackend(d.media_id, d)
      }
    }
    // 等本次导入更新会话和媒体索引后，再按可见范围计数。
    window.requestAnimationFrame(() => {
      if (bossHideEpochRef.current !== bossHideEpoch) return
      const visibleCount = startItems.filter((d) => isMediaVisible(d.media_id)).length
      if (!visibleCount) return
      pushToast({
        kind: 'inline',
        scope: visibleScope(),
        tone: 'ok',
        title: live.current.settings.privacy_mode ? '已导入并开始批量下载' : `已导入并开始批量下载 ${visibleCount} 个视频`,
        actions: [{ label: '下载管理', run: () => navigate('downloads') }],
      })
    })
  }

  const pause = (id: string) => {
    const task = live.current.tasks.find((x) => x.id === id)
    if (!task) return
    void backend.pauseDownload(task.mediaId)
    setTasks((ts) =>
      ts.map((t) =>
        t.id === id && (t.status === 'downloading' || t.status === 'queued')
          ? {
              ...t,
              status: 'paused',
              speed: 0,
              resumeAt: t.total > 0 ? t.received / t.total : undefined,
            }
          : t,
      ),
    )
  }

  const resume = (id: string) => {
    const task = live.current.tasks.find((x) => x.id === id)
    if (!task) return
    if (task.status !== 'paused' && task.status !== 'failed') return
    if (!live.current.rawMap[task.mediaId]) return
    setTasks((ts) =>
      ts.map((t) =>
        t.id === id && (t.status === 'paused' || t.status === 'failed')
          ? {
              ...t,
              status: 'queued',
              queuedAt: Date.now(),
              resumeAt: t.total > 0 && t.received > 0 ? t.received / t.total : t.resumeAt,
              interrupted: false,
              error: undefined,
            }
          : t,
      ),
    )
    startTaskInBackend(task.mediaId, undefined, clampOssWebQuality(task.requestedQuality))
  }

  const cancel = (id: string) => {
    const t = live.current.tasks.find((x) => x.id === id)
    if (t) {
      const m = live.current.mediaById[t.mediaId]
      const raw = live.current.rawMap[t.mediaId]
      void backend.cancelDownload(
        t.mediaId,
        raw?.video.file_name ?? m?.fileName,
        raw?.source_label,
        raw?.title ?? m?.title,
      )
      pushToast({
        kind: 'inline',
        mediaId: t.mediaId,
        tone: 'info',
        title: '已取消下载并清理临时分片',
        body: m ? maskPrivacyTitle(m.title, live.current.settings.privacy_mode, m.mediaKind === 'image' ? 'image' : 'video') : undefined,
      })
    }
    setTasks((ts) => ts.filter((x) => x.id !== id))
  }

  const removeTask = (id: string) => setTasks((ts) => ts.filter((x) => x.id !== id))

  const prioritize = (id: string) =>
    setTasks((ts) => ts.map((t) => (t.id === id && t.status === 'queued' ? { ...t, queuedAt: 1 } : t)))

  const pauseAll = () => {
    const targets = live.current.tasks.filter((t) => t.status === 'downloading' || t.status === 'queued')
    for (const t of targets) void backend.pauseDownload(t.mediaId)
    setTasks((ts) =>
      ts.map((t) =>
        t.status === 'downloading' || t.status === 'queued'
          ? { ...t, status: 'paused', speed: 0, resumeAt: t.total > 0 ? t.received / t.total : undefined }
          : t,
      ),
    )
  }

  const startAll = () => {
    const targets = live.current.tasks.filter((t) => t.status === 'paused' || t.status === 'failed')
    setTasks((ts) =>
      ts.map((t, i) =>
        t.status === 'paused' || t.status === 'failed'
          ? {
              ...t,
              status: 'queued',
              queuedAt: Date.now() + i,
              resumeAt: t.total > 0 && t.received > 0 ? t.received / t.total : t.resumeAt,
              interrupted: false,
              error: undefined,
            }
          : t,
      ),
    )
    for (const t of targets) startTaskInBackend(t.mediaId, undefined, t.requestedQuality)
  }

  const resumeInterrupted = () => {
    const targets = live.current.tasks.filter((t) => t.interrupted)
    setTasks((ts) =>
      ts.map((t, i) =>
        t.interrupted
          ? {
              ...t,
              status: 'queued',
              queuedAt: Date.now() + i,
              resumeAt: t.total > 0 && t.received > 0 ? t.received / t.total : t.resumeAt,
              interrupted: false,
              error: undefined,
            }
          : t,
      ),
    )
    for (const t of targets) startTaskInBackend(t.mediaId, undefined, t.requestedQuality)
  }

  const clearDone = () => setTasks((ts) => ts.filter((t) => t.status !== 'done'))
  const taskFor = (mediaId: string) => tasksStore.snapshot.byMedia.get(mediaId)
  const queuePosition = (taskId: string) => tasksStore.snapshot.queuePos.get(taskId) ?? 0

  /* ——— 设置与并发控制 ——— */
  const updateSettings = (patch: Partial<RustAppSettings>) => {
    if (!settingsLoadedRef.current) {
      pendingSettingsPatchRef.current = { ...pendingSettingsPatchRef.current, ...patch }
      setSettings((prev) => ({ ...prev, ...patch }))
      return
    }
    const next = { ...live.current.settings, ...patch }
    live.current.settings = next
    setSettings(next)
    settingsSaveChainRef.current = settingsSaveChainRef.current
      .then(() => backend.saveAppSettings(next))
      .then(() => {})
      .catch((err) => {
        pushToast({
          kind: 'inline',
          tone: 'bad',
          title: '保存应用设置失败',
          body: scrubPrivacyDiagnostic(String(err), live.current.settings.privacy_mode),
        })
      })
  }

  const setConcurrency = (n: number) => {
    const clamped = Math.min(5, Math.max(1, n))
    updateSettings({ max_concurrent_tasks: clamped })
    void backend.setDownloadConcurrency(clamped, live.current.settings.workers_per_task)
  }

  const setWorkersPerTask = (w: number) => {
    const clamped = Math.min(16, Math.max(1, w))
    updateSettings({ workers_per_task: clamped })
    void backend.setDownloadConcurrency(live.current.settings.max_concurrent_tasks, clamped)
  }

  const setNotify = (b: boolean) => updateSettings({ notify_on_done: b })
  const togglePrivacyMode = (force?: boolean) => {
    const next = typeof force === 'boolean' ? force : !live.current.settings.privacy_mode
    updateSettings({ privacy_mode: next })
  }
  const applyBossHide = () => {
    bossHideEpochRef.current++
    document.querySelectorAll('video, audio').forEach((el) => {
      const mediaEl = el as HTMLMediaElement
      try {
        mediaEl.pause()
        mediaEl.muted = true
      } catch {
        // ignore
      }
    })
    window.dispatchEvent(new CustomEvent('telepulse:boss-hide'))
    setOnboarding(null)
    setView('workbench')
    setStreamSession(null)
    setChatBrowserOpen(false)
    if (!live.current.inspectorPinned) setInspectorOpenState(false)
    setDialog(null)
    setBanner(null)
    setToasts([])
    setLatestBatchId(null)
    setHistoryDrawerOpenState(false)
    setQueueDrawerOpenState(false)
    setMobileInspectorOpenState(false)
    setWorkbenchScopeState('session')
    setSourceFilter(null)
    setBatchFilterId(null)
    setSelectedId(null)
    if (live.current.settings.boss_auto_privacy && !live.current.settings.privacy_mode) {
      updateSettings({ privacy_mode: true })
    }
  }
  const triggerBossHide = () => {
    applyBossHide()
    void backend.winBossHide()
  }
  const setTheme = (mode: ThemeMode) => {
    const normalized = normalizeThemeMode(mode)
    applyDocumentTheme(normalized, systemTheme)
    updateSettings({ theme: normalized })
  }
  const cycleTheme = () => {
    const order: ThemeMode[] = ['dark', 'light', 'system']
    const next = order[(order.indexOf(themeMode) + 1) % order.length]
    setTheme(next)
  }
  const setSidebarCollapsed = (v: boolean) => {
    setSidebarCollapsedState(v)
    try {
      localStorage.setItem('telepulse.ui2.sidebarCollapsed', v ? '1' : '0')
    } catch {
      // ignore
    }
  }
  const toggleSidebarCollapsed = () => setSidebarCollapsed(!sidebarCollapsed)
  const setInspectorPinned = (v: boolean) => {
    setInspectorPinnedState(v)
    if (v) setInspectorOpen(true)
    try {
      localStorage.setItem('telepulse.ui2.inspectorPinned', v ? '1' : '0')
    } catch {
      // ignore
    }
  }
  const openInspector = (mediaId?: string) => {
    if (mediaId) {
      if (live.current.rawMap[mediaId]) {
        const inSession = new Set(live.current.sessionMediaIds).has(mediaId)
        setWorkbenchScopeState(inSession ? 'session' : 'history')
      }
      setSelectedId(mediaId)
    }
    setInspectorOpen(true)
  }
  const setPlayer = (p: PlayerId) => updateSettings({ player: p })

  const handleSetProxy = (p: ProxyConfig) => {
    setProxy(p)
    const cfg = live.current.savedConfig
    if (cfg) {
      const nextCfg = { ...cfg, proxy_url: proxyConfigToUrl(p) }
      setSavedConfig(nextCfg)
    }
  }

  const handleSetDownloadDir = (dir: string) => {
    const prevDir = live.current.downloadDir
    const prevCfg = live.current.savedConfig
    setDownloadDir(dir)
    if (prevCfg) {
      const nextCfg = { ...prevCfg, download_dir: dir }
      live.current.savedConfig = nextCfg
      setSavedConfig(nextCfg)
    }
    void backend
      .setDownloadDir(dir)
      .then((savedDir) => {
        setDownloadDir(savedDir)
        setSettings((prev) => ({ ...prev, download_dir: savedDir }))
        const curCfg = live.current.savedConfig
        if (curCfg) {
          const nextCfg = { ...curCfg, download_dir: savedDir }
          live.current.savedConfig = nextCfg
          setSavedConfig(nextCfg)
        }
        void backend.getDiskFreeBytes(savedDir).then(setDiskFreeBytes).catch(() => {})
      })
      .catch((err) => {
        setDownloadDir(prevDir)
        live.current.savedConfig = prevCfg
        setSavedConfig(prevCfg)
        pushToast({
          kind: 'inline',
          tone: 'bad',
          title: '更改下载目录失败',
          body: scrubPrivacyDiagnostic(String(err), live.current.settings.privacy_mode),
        })
      })
  }

  const refreshProxies = async () => {
    const list = await backend.detectLocalProxies()
    setDetectedProxies(list)
    return list
  }

  const refreshPlayers = async () => {
    const list = await backend.detectPlayers()
    setDetectedPlayers(list)
    return list
  }

  const refreshMultiPlatform = async () => {
    const st = await backend.getMultiPlatformStatus()
    setMultiPlatform(st)
    return st
  }

  const refreshDiskFree = async (dir: string) => {
    const free = await backend.getDiskFreeBytes(dir)
    setDiskFreeBytes(free)
  }

  const trimMemory = async () => {
    const m = await backend.trimMemory('moderate')
    setMemory(m)
    pushToast({ kind: 'inline', tone: 'ok', title: '已释放空闲缓冲分片', body: `当前占用 ${(m.used_bytes / 1048576).toFixed(1)} MB` })
  }

  const getResumeBitmapFor = (mediaId: string, fallbackFileName: string, fallbackTitle?: string) => {
    const raw = live.current.rawMap[mediaId]
    return backend.getResumeBitmap(raw?.video.file_name || fallbackFileName, live.current.downloadDir, {
      mediaId,
      sourceLabel: raw?.source_label,
      title: raw?.title ?? fallbackTitle,
    })
  }

  /* ——— 账号与配置连接 ——— */
  const isNonTelegramMediaId = (id: string) =>
    (id.startsWith('ext:') && !id.startsWith('ext:tgweb_img:')) ||
    id.startsWith('direct:') || id.startsWith('hls:') || id.startsWith('local:')

  const clampOssWebQuality = (q?: string | null): DownloadQuality | undefined => {
    if (!q) return undefined
    if (q === '720' || q === '480' || q === '1080') return q
    return '1080'
  }

  const TG_PARTITIONS_STORAGE_KEY = 'telepulse.oss.tg_ui_partitions.v1'
  const readTgPartitions = (): Record<string, { sessionMediaIds: string[]; batchesById: Record<string, ResolvedBatch> }> => {
    try {
      const raw = localStorage.getItem(TG_PARTITIONS_STORAGE_KEY)
      return raw ? (JSON.parse(raw) as Record<string, { sessionMediaIds: string[]; batchesById: Record<string, ResolvedBatch> }>) : {}
    } catch {
      return {}
    }
  }
  const writeTgPartitions = (map: Record<string, { sessionMediaIds: string[]; batchesById: Record<string, ResolvedBatch> }>): boolean => {
    try {
      localStorage.setItem(TG_PARTITIONS_STORAGE_KEY, JSON.stringify(map))
      return true
    } catch {
      return false
    }
  }

  const confirmAccountChangeIfNeeded = (title: string, actionLabel: string, message: string): Promise<boolean> => {
    const hasTgData =
      live.current.mediaIds.some((id) => !isNonTelegramMediaId(id)) ||
      live.current.tasks.some((t) => !isNonTelegramMediaId(t.mediaId))
    if (!hasTgData) return Promise.resolve(true)
    return new Promise<boolean>((resolve) => {
      let settled = false
      const done = (accepted: boolean) => {
        if (settled) return
        settled = true
        pendingDialogCancelRef.current = null
        resolve(accepted)
      }
      pendingDialogCancelRef.current = () => {
        queueMicrotask(() => done(false))
      }
      setDialog({
        kind: 'confirm',
        cancelLabel: '取消',
        title,
        message,
        suggestions: ['当前账号的 Telegram 媒体列表、任务进度与断点将按账号 UID 自动归档', '切回该账号后会自动恢复其媒体列表、任务与续传入口'],
        primary: {
          label: actionLabel,
          run: () => done(true),
        },
      })
    })
  }

  const archiveLiveTelegramToKey = (archiveKey: string) => {
    const partitions = readTgPartitions()
    const archivedItems: RustMediaDescriptor[] = []
    for (const id of live.current.mediaIds) {
      if (!isNonTelegramMediaId(id)) {
        const desc = live.current.rawMap[id]
        if (desc) archivedItems.push(desc)
      }
    }
    const archivedTasks: PersistedTask[] = live.current.tasks
      .filter((t) => !isNonTelegramMediaId(t.mediaId))
      .map((t) => ({
        id: t.id,
        media_id: t.mediaId,
        status: t.status === 'downloading' || t.status === 'queued' ? 'paused' : t.status,
        received: t.received,
        total: t.total,
        queued_at: t.queuedAt,
        created_at: t.createdAt,
        finished_at: t.finishedAt ?? null,
        resume_at: t.resumeAt ?? null,
        interrupted: t.status === 'downloading' || t.status === 'queued' ? true : !!t.interrupted,
        error: t.error ?? null,
        local_path: t.localPath ?? live.current.localPaths[t.mediaId] ?? null,
        requested_quality: t.requestedQuality ?? null,
      }))
    if (archivedItems.length > 0 || archivedTasks.length > 0) {
      const existing = tgAccountArchivesRef.current[archiveKey]
      const mergedItems = [...(existing?.media_items ?? []), ...archivedItems]
      const seenItemIds = new Set<string>()
      const dedupItems = mergedItems.filter((d) => {
        if (seenItemIds.has(d.media_id)) return false
        seenItemIds.add(d.media_id)
        return true
      })
      const mergedTasks = [...(existing?.tasks ?? []), ...archivedTasks]
      const seenTaskIds = new Set<string>()
      const dedupTasks = mergedTasks.filter((t) => {
        if (seenTaskIds.has(t.id)) return false
        seenTaskIds.add(t.id)
        return true
      })
      tgAccountArchivesRef.current[archiveKey] = {
        media_items: dedupItems,
        tasks: dedupTasks,
      }
    }
    const prevSessionIds = live.current.sessionMediaIds.filter((id) => !isNonTelegramMediaId(id))
    const prevBatches: Record<string, ResolvedBatch> = {}
    for (const [k, v] of Object.entries(live.current.batchesById)) {
      if (v.platform === 'telegram' || detectLinks(v.url).some((l) => l.platform === 'telegram') || !v.mediaIds.every(isNonTelegramMediaId)) {
        prevBatches[k] = v
      }
    }
    if (prevSessionIds.length > 0 || Object.keys(prevBatches).length > 0) {
      const existingPart = partitions[archiveKey]
      const mergedSessionIds = Array.from(new Set([...(existingPart?.sessionMediaIds ?? []), ...prevSessionIds]))
      const mergedBatches = { ...(existingPart?.batchesById ?? {}), ...prevBatches }
      partitions[archiveKey] = { sessionMediaIds: mergedSessionIds, batchesById: mergedBatches }
      return writeTgPartitions(partitions)
    }
    return true
  }

  const clearLiveTelegramCatalog = () => {
    setMediaIds((prev) => prev.filter((id) => isNonTelegramMediaId(id)))
    setSessionMediaIds((prev) => prev.filter((id) => isNonTelegramMediaId(id)))
    setTasks((prev) => prev.filter((t) => isNonTelegramMediaId(t.mediaId)))
    for (const k of [...thumbStateRef.current.keys()]) {
      if (!isNonTelegramMediaId(k)) thumbStateRef.current.delete(k)
    }
    const nextRaw: Record<string, RustMediaDescriptor> = {}
    for (const [k, v] of Object.entries(live.current.rawMap)) {
      if (isNonTelegramMediaId(k)) nextRaw[k] = v
    }
    live.current.rawMap = nextRaw
    live.current.mediaIds = live.current.mediaIds.filter((id) => isNonTelegramMediaId(id))
    live.current.tasks = live.current.tasks.filter((t) => isNonTelegramMediaId(t.mediaId))
    setRawMap(nextRaw)
    setCoverUrls((prev) => {
      const next: Record<string, string> = {}
      for (const [k, v] of Object.entries(prev)) {
        if (isNonTelegramMediaId(k)) next[k] = v
      }
      return next
    })
    setLocalPaths((prev) => {
      const next: Record<string, string> = {}
      for (const [k, v] of Object.entries(prev)) {
        if (isNonTelegramMediaId(k)) next[k] = v
      }
      return next
    })
    setFileMetaById((prev) => {
      const next: Record<string, { sizeBytes: number; modifiedMs: number }> = {}
      for (const [k, v] of Object.entries(prev)) {
        if (isNonTelegramMediaId(k)) next[k] = v
      }
      return next
    })
    setBatchesById((prev) => {
      const next: Record<string, ResolvedBatch> = {}
      for (const [k, v] of Object.entries(prev)) {
        if (v.platform === 'telegram' || detectLinks(v.url).some((l) => l.platform === 'telegram')) continue
        if (v.mediaIds.length >= 2 && v.mediaIds.every(isNonTelegramMediaId)) next[k] = v
      }
      saveStoredBatches(next)
      live.current.batchesById = next
      return next
    })
    setSelectedId((prev) => (prev && !isNonTelegramMediaId(prev) ? null : prev))
    setStreamSession((cur) => (cur && !isNonTelegramMediaId(cur.mediaId) ? null : cur))
    setSourceFilter((sf) =>
      !sf ? null : sf === 'saved' || sf === 'platform:telegram' || (!sf.startsWith('region:') && !sf.startsWith('platform:')) ? null : sf,
    )
    setLatestBatchId(null)
    setBatchFilterId(null)
    setFresh([])
  }

  const mergeArchivedTelegramAccount = (uidKey: string): { restoreRollback: () => void; partOk: boolean } => {
    const partitions = readTgPartitions()
    const arch = tgAccountArchivesRef.current[uidKey]
    const prevPart = partitions[uidKey]
    // R4 P1-01: Never auto-merge or delete `_unassigned` Telegram archives into the next logged-in account.
    if (arch) delete tgAccountArchivesRef.current[uidKey]
    if (prevPart) delete partitions[uidKey]
    const partOk = prevPart ? writeTgPartitions(partitions) : true
    const restoreRollback = () => {
      if (arch && !tgAccountArchivesRef.current[uidKey]) {
        tgAccountArchivesRef.current[uidKey] = arch
      }
      if (prevPart) {
        const curParts = readTgPartitions()
        if (!curParts[uidKey]) {
          curParts[uidKey] = prevPart
          writeTgPartitions(curParts)
        }
      }
    }
    const itemsToMerge = [...(arch?.media_items ?? [])]
    const tasksToMerge = [...(arch?.tasks ?? [])]
    const part = prevPart
    if (itemsToMerge.length === 0 && tasksToMerge.length === 0 && !part) {
      return { restoreRollback, partOk }
    }

    const addedRaw: Record<string, RustMediaDescriptor> = {}
    const addedIds: string[] = []
    for (const d of itemsToMerge) {
      if (!live.current.rawMap[d.media_id] && !addedRaw[d.media_id]) {
        addedRaw[d.media_id] = d
        addedIds.push(d.media_id)
      }
    }
    const existingTaskIds = new Set(live.current.tasks.map((t) => t.id))
    const restoredLocalPaths: Record<string, string> = {}
    const restoredMeta: Record<string, { sizeBytes: number; modifiedMs: number }> = {}
    const addedTasks: DownloadTask[] = tasksToMerge
      .filter((t) => (live.current.rawMap[t.media_id] || addedRaw[t.media_id]) && !existingTaskIds.has(t.id))
      .map((t) => {
        if (t.local_path) restoredLocalPaths[t.media_id] = t.local_path
        if (t.finished_at) restoredMeta[t.media_id] = { sizeBytes: t.total || 0, modifiedMs: t.finished_at }
        return {
          id: t.id,
          mediaId: t.media_id,
          status: (t.status as TaskStatus) || 'paused',
          received: t.received,
          total: t.total,
          speed: 0,
          queuedAt: t.queued_at,
          createdAt: t.created_at,
          finishedAt: t.finished_at ?? undefined,
          resumeAt: t.resume_at ?? undefined,
          interrupted: t.interrupted,
          error: t.error ?? undefined,
          localPath: t.local_path ?? undefined,
          requestedQuality: clampOssWebQuality(t.requested_quality),
          history: [],
        }
      })
    if (addedIds.length > 0) {
      const mergedRaw = { ...live.current.rawMap, ...addedRaw }
      live.current.rawMap = mergedRaw
      live.current.mediaIds = [...live.current.mediaIds, ...addedIds]
      setRawMap(mergedRaw)
      setMediaIds((prev) => [...prev, ...addedIds.filter((id) => !prev.includes(id))])
    }
    if (addedTasks.length > 0) {
      live.current.tasks = [...live.current.tasks, ...addedTasks]
      setTasks((prev) => [...prev, ...addedTasks.filter((t) => !prev.some((e) => e.id === t.id))])
      if (Object.keys(restoredLocalPaths).length > 0) {
        setLocalPaths((prev) => ({ ...prev, ...restoredLocalPaths }))
      }
      if (Object.keys(restoredMeta).length > 0) {
        setFileMetaById((prev) => ({ ...prev, ...restoredMeta }))
      }
    }
    if (part?.sessionMediaIds?.length) {
      setSessionMediaIds((prev) => [
        ...prev,
        ...part.sessionMediaIds.filter((id) => !prev.includes(id) && !!(live.current.rawMap[id] || addedRaw[id])),
      ])
    }
    if (part?.batchesById) {
      setBatchesById((prev) => {
        const next = { ...prev, ...part.batchesById }
        saveStoredBatches(next)
        live.current.batchesById = next
        return next
      })
    }
    return { restoreRollback, partOk }
  }

  const archiveAndClearActiveTelegramCatalog = async (prevOwnerHint: number | null, deleteArchiveForUid?: number): Promise<boolean> => {
    const partitions = readTgPartitions()
    if (typeof deleteArchiveForUid === 'number') {
      const delKey = String(deleteArchiveForUid)
      delete tgAccountArchivesRef.current[delKey]
      delete partitions[delKey]
      const partOk = writeTgPartitions(partitions)
      if (
        catalogOwnerTgUidRef.current === deleteArchiveForUid ||
        activeTgUserIdRef.current === deleteArchiveForUid ||
        (catalogOwnerTgUidRef.current === null && prevOwnerHint === deleteArchiveForUid)
      ) {
        tgSessionEpochRef.current += 1
        clearLiveTelegramCatalog()
        catalogOwnerTgUidRef.current = null
      }
      const uiOk = await persistUiStateNow()
      return partOk && uiOk
    }
    if (activeTgUserIdRef.current !== null && prevOwnerHint !== null && activeTgUserIdRef.current !== prevOwnerHint) {
      return true
    }
    tgSessionEpochRef.current += 1
    const key = resolveExplicitArchiveKey(
      catalogOwnerTgUidRef.current ?? prevOwnerHint,
      activeTgUserIdRef.current,
    )
    const partOk = archiveLiveTelegramToKey(key)
    clearLiveTelegramCatalog()
    catalogOwnerTgUidRef.current = null
    const uiOk = await persistUiStateNow()
    return partOk && uiOk
  }

  const transitionTelegramAccountCatalog = (prevKey: string, nextKey: string): { restoreRollback: () => void; partOk: boolean } => {
    const prevPartitionsSnapshot = readTgPartitions()
    const prevArchiveSnapshot = tgAccountArchivesRef.current[prevKey]
    const nextArchiveSnapshot = tgAccountArchivesRef.current[nextKey]
    const archOk = archiveLiveTelegramToKey(prevKey)
    if (!archOk) {
      if (prevArchiveSnapshot !== undefined) {
        tgAccountArchivesRef.current[prevKey] = prevArchiveSnapshot
      } else {
        delete tgAccountArchivesRef.current[prevKey]
      }
      writeTgPartitions(prevPartitionsSnapshot)
      return { restoreRollback: () => {}, partOk: false }
    }
    clearLiveTelegramCatalog()
    const merged = mergeArchivedTelegramAccount(nextKey)
    setLinkText((cur) => {
      if (!cur.trim()) return cur
      return detectLinks(cur).some((l) => l.platform === 'telegram') ? '' : cur
    })
    setBanner(null)
    const restoreRollback = () => {
      if (prevArchiveSnapshot !== undefined) {
        tgAccountArchivesRef.current[prevKey] = prevArchiveSnapshot
      } else {
        delete tgAccountArchivesRef.current[prevKey]
      }
      if (nextArchiveSnapshot !== undefined) {
        tgAccountArchivesRef.current[nextKey] = nextArchiveSnapshot
      } else {
        delete tgAccountArchivesRef.current[nextKey]
      }
      writeTgPartitions(prevPartitionsSnapshot)
      merged.restoreRollback()
    }
    return { restoreRollback, partOk: archOk && merged.partOk }
  }

  const applyAuthResult = (res: AuthEventPayload, latMs?: number): boolean => {
    const prevOwnerUid = catalogOwnerTgUidRef.current
    const hasUnownedLiveTgData =
      prevOwnerUid === null &&
      (live.current.mediaIds.some((id) => !isNonTelegramMediaId(id)) ||
        live.current.tasks.some((t) => !isNonTelegramMediaId(t.mediaId)))
    const decision = resolveAuthTransition(
      {
        lastAuthEpoch: lastAuthEpochRef.current,
        hasNumberedAuthEpoch: hasNumberedAuthEpochRef.current,
        activeTgUserId: activeTgUserIdRef.current,
        catalogOwnerTgUid: prevOwnerUid,
        hasUnownedLiveTgData,
      },
      res,
    )
    if (decision.action === 'ignore_stale_epoch') {
      return false
    }
    hasNumberedAuthEpochRef.current = decision.hasNumberedEpoch
    lastAuthEpochRef.current = decision.nextEpoch
    let transitionRes: { restoreRollback: () => void; partOk: boolean } | null = null
    if (decision.action === 'adopt_and_merge') {
      if (prevOwnerUid !== decision.nextOwnerUid) {
        tgSessionEpochRef.current += 1
      }
      catalogOwnerTgUidRef.current = decision.nextOwnerUid
      transitionRes = mergeArchivedTelegramAccount(decision.mergeUid)
    } else if (decision.action === 'quarantine_and_restore') {
      tgSessionEpochRef.current += 1
      catalogOwnerTgUidRef.current = decision.nextOwnerUid
      transitionRes = transitionTelegramAccountCatalog(decision.quarantineKey, decision.restoreNextUid)
    } else if (decision.action === 'switch') {
      tgSessionEpochRef.current += 1
      catalogOwnerTgUidRef.current = decision.nextOwnerUid
      transitionRes = transitionTelegramAccountCatalog(decision.archivePrevUid, decision.restoreNextUid)
    }
    if (transitionRes && !transitionRes.partOk) {
      transitionRes.restoreRollback()
      pushToast({
        kind: 'inline',
        tone: 'bad',
        title: 'Telegram 账号分区保存失败',
        body: '已保留原账号归档分区状态，避免切换导致本地列表丢失；请检查存储空间或权限',
      })
    }
    activeTgUserIdRef.current = decision.nextActiveUid
    setAuthState(res.state)
    setHomeDc(res.home_dc)
    if (res.saved_accounts) setSavedAccounts(res.saved_accounts)
    if (latMs !== undefined) setLatencyMs(latMs)
    if (catalogOwnerTgUidRef.current !== prevOwnerUid) {
      const rb = transitionRes?.restoreRollback ?? null
      queueMicrotask(() => {
        void persistUiStateNow().then((ok) => {
          if (!ok && rb) rb()
        })
      })
    }
    return true
  }
  applyAuthResultRef.current = applyAuthResult

  const connectConfig = async (apiId: number, apiHash: string, p: ProxyConfig, dir: string) => {
    const t0 = performance.now()
    const proxyUrl = proxyConfigToUrl(p)
    const cfgSeq = ++configSeqRef.current
    const run = savedConfigSaveChainRef.current.then(() =>
      backend.connectTelegram({
        api_id: apiId,
        api_hash: apiHash,
        proxy_url: proxyUrl,
        download_dir: dir,
      }),
    )
    savedConfigSaveChainRef.current = run.then(() => {}).catch(() => {})
    const res = await run
    if (configSeqRef.current !== cfgSeq) return res
    const lat = Math.max(1, Math.round(performance.now() - t0))
    setSavedConfig({ api_id: apiId, api_hash: apiHash, proxy_url: proxyUrl, download_dir: dir })
    setProxy(p)
    setDownloadDir(dir)
    live.current.downloadDir = dir
    live.current.settings = { ...live.current.settings, download_dir: dir }
    setSettings((prev) => ({ ...prev, download_dir: dir }))
    applyAuthResult(res, lat)
    void refreshDiskFree(dir)
    return res
  }

  const beginAddTelegramAccount = async () => {
    const cfg = live.current.savedConfig
    if (!cfg?.api_id || !cfg?.api_hash) {
      openOnboarding('config')
      return
    }
    const ok = await confirmAccountChangeIfNeeded(
      '切换并添加新的 Telegram 账号？',
      '归档当前列表并添加',
      '添加新账号会暂时暂停当前账号的下载任务，并将其 Telegram 列表、任务与断点按 UID 归档保存。切回原账号后可恢复。',
    )
    if (!ok) return
    const seq = ++connectSeqRef.current
    pauseAll()
    const run = savedConfigSaveChainRef.current.then(async () => {
      const prevOwner = catalogOwnerTgUidRef.current ?? activeTgUserIdRef.current
      const res = await backend.beginAddTelegramAccount()
      const applied = applyAuthResultRef.current(res)
      const persisted = applied ? await archiveAndClearActiveTelegramCatalog(prevOwner) : true
      return { res, applied, persisted }
    })
    savedConfigSaveChainRef.current = run.then(() => {}).catch(() => {})
    try {
      const { applied, persisted } = await run
      if (connectSeqRef.current !== seq || !applied || bossHideEpochRef.current !== bossHideEpoch) return
      setOnboarding('login')
      pushToast({
        kind: 'inline',
        tone: persisted ? 'info' : 'bad',
        title: persisted ? '已保留原账号会话' : '原账号归档保存未完成',
        body: persisted
          ? '请扫码或使用手机号登录新 Telegram 账号，后续可随时一键切换'
          : '已打开新账号登录窗口，但本地归档列表落盘失败，请检查磁盘或存储权限',
      })
    } catch (e) {
      if (connectSeqRef.current !== seq) return
      pushToast({
        kind: 'inline',
        tone: 'bad',
        title: '准备添加新账号失败',
        body: scrubPrivacyDiagnostic(String(e), live.current.settings.privacy_mode),
      })
    }
  }

  const switchTelegramAccount = async (userId: number) => {
    const ok = await confirmAccountChangeIfNeeded(
      '切换 Telegram 账号？',
      '归档并切换账号',
      '切换账号会暂时暂停当前账号的 Telegram 任务并按 UID 归档其列表与断点，目标账号的归档列表将自动恢复。',
    )
    if (!ok) return
    const seq = ++connectSeqRef.current
    pauseAll()
    const run = savedConfigSaveChainRef.current.then(async () => {
      const res = await backend.switchTelegramAccount(userId)
      const applied = applyAuthResultRef.current(res)
      return { res, applied }
    })
    savedConfigSaveChainRef.current = run.then(() => {}).catch(() => {})
    try {
      const { applied } = await run
      if (connectSeqRef.current !== seq || !applied) return
      setOnboarding(null)
      setBanner(null)
      pushToast({
        kind: 'inline',
        tone: 'ok',
        title: '已切换 Telegram 账号',
      })
    } catch (e) {
      if (connectSeqRef.current !== seq) return
      void backend
        .listSavedTelegramAccounts()
        .then((list) => {
          if (connectSeqRef.current === seq) setSavedAccounts(list)
        })
        .catch(() => {})
      pushToast({
        kind: 'inline',
        tone: 'bad',
        title: '切换 Telegram 账号失败',
        body: scrubPrivacyDiagnostic(String(e), live.current.settings.privacy_mode),
      })
    }
  }

  const removeSavedTelegramAccount = async (userId: number) => {
    const wasActivePreview =
      activeTgUserIdRef.current === userId ||
      catalogOwnerTgUidRef.current === userId ||
      live.current.account?.userId === userId
    const hasArchive =
      !!tgAccountArchivesRef.current[String(userId)] || !!readTgPartitions()[String(userId)]
    if (wasActivePreview || hasArchive) {
      const ok = await new Promise<boolean>((resolve) => {
        let settled = false
        const done = (accepted: boolean) => {
          if (settled) return
          settled = true
          pendingDialogCancelRef.current = null
          resolve(accepted)
        }
        pendingDialogCancelRef.current = () => {
          queueMicrotask(() => done(false))
        }
        setDialog({
          kind: 'confirm',
          cancelLabel: '取消',
          title: wasActivePreview ? '移除当前 Telegram 账号？' : '移除已存账号槽位？',
          message: wasActivePreview
            ? '移除当前账号会退出登录并暂停任务，同时清除该账号的本地归档列表；已下载的本地文件不会被删除。'
            : '移除该账号会同时清除其在 ui_state.json 中的本地归档列表；已下载的本地文件不会被删除。',
          suggestions: ['本地已下载视频与导出剪辑不受影响'],
          primary: {
            label: '移除并删除归档',
            run: () => done(true),
          },
        })
      })
      if (!ok) return
    }
    const seq = ++connectSeqRef.current
    const run = savedConfigSaveChainRef.current.then(async () => {
      const prevOwner = catalogOwnerTgUidRef.current ?? activeTgUserIdRef.current
      const wasActive =
        activeTgUserIdRef.current === userId ||
        catalogOwnerTgUidRef.current === userId ||
        live.current.account?.userId === userId
      if (wasActive) pauseAll()
      const res = await backend.removeSavedTelegramAccount(userId)
      const applied = applyAuthResultRef.current(res)
      const persisted = await archiveAndClearActiveTelegramCatalog(prevOwner, userId)
      return { res, applied, wasActive, persisted }
    })
    savedConfigSaveChainRef.current = run.then(() => {}).catch(() => {})
    try {
      const { applied, wasActive, persisted } = await run
      if (connectSeqRef.current !== seq) return
      if (!applied) {
        await persistUiStateNow()
      }
      const localCleanOk = persisted && canPersistRef.current
      pushToast({
        kind: 'inline',
        tone: localCleanOk ? 'info' : 'bad',
        title: wasActive ? '已退出并移除当前账号' : '已移除已存账号槽位',
        body: !localCleanOk
          ? '账号登录凭证已从后端移除，但本地归档列表落盘未完成，请检查磁盘或存储权限'
          : undefined,
      })
    } catch (e) {
      if (connectSeqRef.current !== seq) return
      pushToast({
        kind: 'inline',
        tone: 'bad',
        title: '移除账号失败',
        body: scrubPrivacyDiagnostic(String(e), live.current.settings.privacy_mode),
      })
    }
  }

  const finishOnboarding = () => {
    setOnboarding(null)
    setBanner(null)
    navigate('workbench')
  }

  const logout = () => {
    void (async () => {
      const ok = await confirmAccountChangeIfNeeded(
        '退出当前 Telegram 账号？',
        '归档并退出登录',
        '退出登录会暂停当前账号的 Telegram 下载任务，并将列表、任务与断点按 UID 归档；重新登录后可恢复，已下载文件不受影响。',
      )
      if (!ok) return
      const seq = ++connectSeqRef.current
      pauseAll()
      const run = savedConfigSaveChainRef.current.then(async () => {
        const prevOwner = catalogOwnerTgUidRef.current ?? activeTgUserIdRef.current
        const res = await backend.logoutTelegram()
        const applied = applyAuthResultRef.current(res)
        const persisted = applied ? await archiveAndClearActiveTelegramCatalog(prevOwner) : true
        return { res, applied, persisted }
      })
      savedConfigSaveChainRef.current = run.then(() => {}).catch(() => {})
      void run
        .then(({ applied, persisted }) => {
          if (connectSeqRef.current !== seq || !applied) return
          showBanner({
            tone: 'warning',
            sticky: true,
            title: persisted ? '已退出登录' : '已退出登录（本地归档落盘异常）',
            detail: persisted
              ? '解析私密群组与收藏夹需要重新登录 Telegram，已下载的本地文件与断点已按账号归档保留。'
              : '账号已退出，但本地归档列表落盘未完成，请检查磁盘或存储权限。',
            action: { label: '重新登录', run: () => openOnboarding('login') },
          })
        })
        .catch((e) => {
          if (connectSeqRef.current !== seq) return
          pushToast({
            kind: 'inline',
            tone: 'bad',
            title: '退出登录失败，请稍后重试',
            body: scrubPrivacyDiagnostic(String(e), live.current.settings.privacy_mode),
          })
        })
    })()
  }

  const applyQuota = (snap: DailyQuotaSnapshot) => setQuota(snap)
  const refreshQuota = async () => {
    if (!backend.isTauri()) return quota
    const next = await backend.getQuotaStatus()
    setQuota(next)
    return next
  }
  const handleDailyQuotaError = (rawMsg: string): boolean => {
    const match = rawMsg.match(/DAILY_LIMIT_(REACHED|CLOCK|TAMPERED)::([\s\S]*)/)
    if (!match) return false
    const kind = match[1]
    const clean = match[2].trim()
    void refreshQuota()
    setQuotaOpen(true)
    const title =
      kind === 'CLOCK'
        ? '检测到系统时间回拨'
        : kind === 'TAMPERED'
          ? '本地加密配额状态异常'
          : '今日 2 个视频免费额度已用完'
    showBanner({
      tone: 'warning',
      title,
      detail: clean,
      action: { label: '查看额度', run: () => setQuotaOpen(true) },
    })
    return true
  }

  const initSyncedRef = useRef(false)
  useEffect(() => {
    if (!bootstrapped || !backend.isTauri() || initSyncedRef.current) return
    initSyncedRef.current = true
    void refreshMediaList({ silent: true })
  }, [bootstrapped])

  useEffect(() => {
    if (!bootstrapped || !backend.isTauri()) return
    let lastFocusSync = 0
    const onFocus = () => {
      const now = Date.now()
      if (now - lastFocusSync < 3000) return
      lastFocusSync = now
      void refreshMediaList({ silent: true })
    }
    window.addEventListener('focus', onFocus)
    return () => window.removeEventListener('focus', onFocus)
  }, [bootstrapped])

  useEffect(() => {
    if (typeof window === 'undefined' || !window.matchMedia) return
    const mq = window.matchMedia('(prefers-color-scheme: light)')
    const sync = () => setSystemTheme(mq.matches ? 'light' : 'dark')
    sync()
    mq.addEventListener('change', sync)
    return () => mq.removeEventListener('change', sync)
  }, [])

  useEffect(() => {
    applyDocumentTheme(themeMode, systemTheme)
  }, [themeMode, systemTheme])

  useEffect(() => {
    const priv = settings.privacy_mode
    document.title = priv ? 'Workspace Notes' : 'TelePulse OSS'
    document.documentElement.dataset.privacy = priv
      ? settings.privacy_hover_peek
        ? 'peek'
        : 'strict'
      : 'off'
    if (bootstrapped && backend.isTauri()) {
      void backend.winSetPrivacyTitle(priv).catch(() => {})
    }
  }, [bootstrapped, settings.privacy_mode, settings.privacy_hover_peek])

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'p') {
        e.preventDefault()
        togglePrivacyMode()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  const value: AppStore = {
    bootstrapped,
    edition,
    platformOs,
    isMobileOs,
    isMobileLayout,
    mobileInspectorOpen,
    setMobileInspectorOpen,
    view,
    onboarding,
    authState,
    account,
    savedAccounts,
    homeDc,
    latencyMs,
    savedConfig,
    configured,
    mediaIds,
    sessionMediaIds,
    currentMediaIds,
    historyMediaIds,
    isMediaVisible,
    workbenchScope,
    historyDrawerOpen,
    mediaById,
    fresh,
    latestBatch,
    batchFilterId,
    selectedId,
    sourceFilter,
    linkText,
    parsing,
    syncing,
    tasksStructureKey,
    concurrency: settings.max_concurrent_tasks,
    workersPerTask: settings.workers_per_task,
    notify: settings.notify_on_done,
    privacyMode: settings.privacy_mode,
    privacyHoverPeek: settings.privacy_hover_peek,
    themeMode,
    resolvedTheme,
    sidebarCollapsed,
    inspectorOpen,
    inspectorPinned,
    queueDrawerOpen,
    banner,
    dialog,
    toasts: visibleToasts,
    streamSession,
    chatBrowserOpen,
    settingsSection,
    quota,
    quotaOpen,
    proxy,
    downloadDir,
    player: settings.player,
    settings,
    detectedProxies,
    detectedPlayers,
    multiPlatform,
    bridgeAddr,
    memory,
    diskFreeBytes,
    fileMetaById,
    refreshingMedia,
    navigate,
    select: setSelectedId,
    setSourceFilter,
    setLinkText,
    parse,
    importLocalVideo,
    importLocalVideoFile,
    refreshMediaList,
    syncSaved,
    removeMedia,
    removeManyMedia,
    removeMediaAndTrashFile,
    importDescriptors,
    enqueue,
    enqueueMany,
    setBatchFilterId,
    dismissLatestBatch,
    getBatchById,
    batchForMedia,
    pause,
    resume,
    cancel,
    prioritize,
    removeTask,
    pauseAll,
    startAll,
    resumeInterrupted,
    clearDone,
    setConcurrency,
    setWorkersPerTask,
    setNotify,
    updateSettings,
    refreshProxies,
    refreshPlayers,
    refreshMultiPlatform,
    refreshDiskFree,
    trimMemory,
    getResumeBitmapFor,
    taskFor,
    queuePosition,
    openChatBrowser,
    closeChatBrowser,
    quickConnectQr,
    openOnboarding,
    setOnboardingStep: openOnboarding,
    closeOnboarding: () => setOnboarding(null),
    applyAuthResult,
    connectConfig,
    beginAddTelegramAccount,
    switchTelegramAccount,
    removeSavedTelegramAccount,
    finishOnboarding,
    logout,
    openSettings,
    setSettingsSection,
    setProxy: handleSetProxy,
    setDownloadDir: handleSetDownloadDir,
    setPlayer,
    showBanner,
    dismissBanner,
    pushToast,
    dismissToast,
    muteCompletionNotifications,
    togglePrivacyMode,
    triggerBossHide,
    setTheme,
    cycleTheme,
    setSidebarCollapsed,
    toggleSidebarCollapsed,
    setInspectorOpen,
    setInspectorPinned,
    openInspector,
    setQueueDrawerOpen,
    setHistoryDrawerOpen,
    setWorkbenchScope,
    promoteHistoryToSession,
    archiveSessionToHistory,
    clearHistoryArchive,
    openDialog: setDialog,
    closeDialog: () => {
      setDialog(null)
      pendingDialogCancelRef.current?.()
    },
    reveal,
    openFile,
    playStream,
    playMedia,
    setStreamPip,
    closeStream,
    openExternal,
    setQuotaOpen,
    refreshQuota,
    applyQuota,
  }

  return (
    <TasksStoreCtx.Provider value={tasksStore}>
      <AppCtx.Provider value={value}>{children}</AppCtx.Provider>
    </TasksStoreCtx.Provider>
  )
}
