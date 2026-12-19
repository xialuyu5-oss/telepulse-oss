import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react'
import { createPortal } from 'react-dom'
import {
  Bookmark,
  Check,
  Download,
  Eye,
  GripHorizontal,
  Image as ImageIcon,
  Loader2,
  Maximize2,
  Megaphone,
  Minus,
  Play,
  QrCode,
  RefreshCw,
  RotateCcw,
  Search,
  Shield,
  Users,
  X,
} from 'lucide-react'
import { Button, Chip, IconButton, Modal, ModalFooter, ModalHeader, Segmented, TextInput } from '@/components/ui'
import { backend, descriptorToMediaItem, type RustMediaDescriptor } from '@/lib/backend'
import { clampRectToViewport, focusFloatingPanel, getActiveFloatingPanel, useFloatingZ, type FloatingRect } from '@/lib/floating'
import { formatBytes, formatClock } from '@/lib/format'
import { isImageMimeOrName, maskPrivacySource, maskPrivacyTitle } from '@/lib/privacy'
import { cn, isTypingTarget } from '@/lib/utils'
import { useAppStore } from '@/store'
import type { JoinedChatSummary } from '@/types'

const CHAT_BROWSER_WIN_KEY = 'telepulse.chat_browser_window.v1'
const MIN_WIN_W = 520
const MIN_WIN_H = 320

function defaultChatRect(): FloatingRect {
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800
  const w = Math.min(860, Math.max(520, vw - 48))
  const h = Math.min(540, Math.max(340, vh - 104))
  return clampRectToViewport(
    {
      x: Math.round((vw - w) / 2),
      y: Math.max(52, Math.round((vh - h) / 2)),
      w,
      h,
    },
    { minW: MIN_WIN_W, minH: MIN_WIN_H },
  )
}

function loadSavedChatWindow(): { rect: FloatingRect; collapsed: boolean } {
  const fallback = defaultChatRect()
  if (typeof window === 'undefined') return { rect: fallback, collapsed: false }
  try {
    const raw = window.localStorage.getItem(CHAT_BROWSER_WIN_KEY)
    if (!raw) return { rect: fallback, collapsed: false }
    const parsed = JSON.parse(raw) as Partial<FloatingRect> & { collapsed?: boolean }
    const rect = clampRectToViewport(
      {
        x: typeof parsed.x === 'number' && Number.isFinite(parsed.x) ? parsed.x : fallback.x,
        y: typeof parsed.y === 'number' && Number.isFinite(parsed.y) ? parsed.y : fallback.y,
        w: typeof parsed.w === 'number' && Number.isFinite(parsed.w) ? parsed.w : fallback.w,
        h: typeof parsed.h === 'number' && Number.isFinite(parsed.h) ? parsed.h : fallback.h,
      },
      { minW: MIN_WIN_W, minH: MIN_WIN_H },
    )
    return { rect, collapsed: Boolean(parsed.collapsed) }
  } catch {
    return { rect: fallback, collapsed: false }
  }
}

export function ChatBrowserModal() {
  const s = useAppStore()
  const open = s.chatBrowserOpen
  const isMobile = s.isMobileLayout
  const floatingZ = useFloatingZ('chat-browser')

  const [chats, setChats] = useState<JoinedChatSummary[]>([])
  const [chatsLoading, setChatsLoading] = useState(false)
  const [chatQuery, setChatQuery] = useState('')
  const [activeChatId, setActiveChatId] = useState<number>(0)

  const [limit, setLimit] = useState(80)
  const [minSizeMb, setMinSizeMb] = useState(0)
  const [mediaKind, setMediaKind] = useState<'all' | 'video' | 'image'>('all')
  const [keyword, setKeyword] = useState('')

  const [scanning, setScanning] = useState(false)
  const [videos, setVideos] = useState<RustMediaDescriptor[]>([])
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set())
  const [error, setError] = useState<string | null>(null)

  const [winState, setWinState] = useState<{ rect: FloatingRect; collapsed: boolean }>(() => loadSavedChatWindow())
  const { rect, collapsed } = winState

  const interactionRef = useRef<{
    mode: 'drag' | 'resize-r' | 'resize-b' | 'resize-rb'
    startX: number
    startY: number
    startRect: FloatingRect
  } | null>(null)

  useEffect(() => {
    if (!open || isMobile) return
    focusFloatingPanel('chat-browser')
    setWinState((prev) => ({
      ...prev,
      rect: clampRectToViewport(prev.rect, { minW: MIN_WIN_W, minH: prev.collapsed ? 48 : MIN_WIN_H }),
    }))
  }, [open, isMobile])

  useEffect(() => {
    if (isMobile || typeof window === 'undefined') return
    try {
      window.localStorage.setItem(CHAT_BROWSER_WIN_KEY, JSON.stringify({ ...rect, collapsed }))
    } catch {}
  }, [rect, collapsed, isMobile])

  useEffect(() => {
    if (!open || isMobile) return
    const onResize = () => {
      setWinState((prev) => ({
        ...prev,
        rect: clampRectToViewport(prev.rect, { minW: MIN_WIN_W, minH: prev.collapsed ? 48 : MIN_WIN_H }),
      }))
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      if (isTypingTarget(e.target)) return
      if (document.querySelector('[role="dialog"]')) return
      if (s.streamSession && !s.streamSession.pip) return
      if (!s.streamSession || getActiveFloatingPanel() === 'chat-browser') {
        s.closeChatBrowser()
      }
    }
    window.addEventListener('resize', onResize)
    window.addEventListener('keydown', onKeyDown)
    return () => {
      window.removeEventListener('resize', onResize)
      window.removeEventListener('keydown', onKeyDown)
    }
  }, [open, isMobile, s])

  const loadChats = async () => {
    if (!s.account) return
    setChatsLoading(true)
    setError(null)
    try {
      const list = await backend.listJoinedChats()
      setChats(list)
      const firstGroup = list.find((c) => c.chat_id !== 0) ?? list[0]
      if (firstGroup) {
        setActiveChatId(firstGroup.chat_id)
        void scanChat(firstGroup.chat_id, limit, minSizeMb, keyword, mediaKind)
      }
    } catch (e) {
      setError(String(e).replace(/^AUTH_REQUIRED::/, ''))
    } finally {
      setChatsLoading(false)
    }
  }

  const scanChat = async (
    cid: number,
    lim = limit,
    minMb = minSizeMb,
    kw = keyword,
    kind: 'all' | 'video' | 'image' = mediaKind,
  ) => {
    setScanning(true)
    setError(null)
    try {
      const list = await backend.scanChatVideos({
        chatId: cid,
        limit: lim,
        minSizeMb: kind === 'image' ? 0 : minMb,
        keyword: kw,
        mediaKind: kind,
      })
      setVideos(list)
      setSelectedIds(new Set())
    } catch (e) {
      setVideos([])
      setError(String(e).replace(/^AUTH_REQUIRED::/, ''))
    } finally {
      setScanning(false)
    }
  }

  useEffect(() => {
    if (!open || !s.account) return
    if (!chats.length) {
      void loadChats()
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, s.account])

  const filteredChats = useMemo(() => {
    const q = chatQuery.trim().toLowerCase()
    if (!q) return chats
    return chats.filter(
      (c) =>
        c.title.toLowerCase().includes(q) ||
        (c.username && c.username.toLowerCase().includes(q)),
    )
  }, [chats, chatQuery])

  const selectedList = useMemo(
    () => videos.filter((v) => selectedIds.has(v.media_id)),
    [videos, selectedIds],
  )
  const selectedTotalBytes = useMemo(
    () => selectedList.reduce((acc, v) => acc + v.video.file_size_bytes, 0),
    [selectedList],
  )

  const toggleItem = (id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  const toggleAll = () => {
    if (selectedIds.size === videos.length) {
      setSelectedIds(new Set())
    } else {
      setSelectedIds(new Set(videos.map((v) => v.media_id)))
    }
  }

  const resetWindow = () => {
    setWinState({ rect: defaultChatRect(), collapsed: false })
  }

  const beginInteraction = (
    mode: 'drag' | 'resize-r' | 'resize-b' | 'resize-rb',
    e: ReactPointerEvent<HTMLElement>,
  ) => {
    if (e.button !== 0) return
    if (mode === 'drag' && (e.target as HTMLElement).closest('button, input, a, [role="button"]')) return
    e.preventDefault()
    e.stopPropagation()
    focusFloatingPanel('chat-browser')
    e.currentTarget.setPointerCapture(e.pointerId)
    interactionRef.current = {
      mode,
      startX: e.clientX,
      startY: e.clientY,
      startRect: rect,
    }
  }

  const moveInteraction = (e: ReactPointerEvent<HTMLElement>) => {
    const cur = interactionRef.current
    if (!cur) return
    const dx = e.clientX - cur.startX
    const dy = e.clientY - cur.startY
    const sr = cur.startRect
    if (cur.mode === 'drag') {
      const activeW = collapsed ? Math.min(360, sr.w) : sr.w
      const activeH = collapsed ? 48 : sr.h
      const clamped = clampRectToViewport(
        { x: sr.x + dx, y: sr.y + dy, w: activeW, h: activeH },
        { minW: collapsed ? 280 : MIN_WIN_W, minH: collapsed ? 48 : MIN_WIN_H },
      )
      setWinState((prev) => ({
        ...prev,
        rect: { ...sr, x: clamped.x, y: clamped.y },
      }))
      return
    }
    const nextW = cur.mode === 'resize-r' || cur.mode === 'resize-rb' ? sr.w + dx : sr.w
    const nextH = cur.mode === 'resize-b' || cur.mode === 'resize-rb' ? sr.h + dy : sr.h
    setWinState((prev) => ({
      ...prev,
      rect: clampRectToViewport({ x: sr.x, y: sr.y, w: nextW, h: nextH }, { minW: MIN_WIN_W, minH: MIN_WIN_H }),
    }))
  }

  const endInteraction = (e: ReactPointerEvent<HTMLElement>) => {
    if (!interactionRef.current) return
    interactionRef.current = null
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId)
    }
  }

  const bodyContent = !s.account ? (
    <>
      <div className="flex flex-1 flex-col items-center justify-center overflow-y-auto px-8 py-10 text-center">
        <div className="flex h-14 w-14 items-center justify-center rounded-2xl border border-line-strong bg-tint-1 text-accent-fg">
          <QrCode size={26} />
        </div>
        <h3 className="mt-4 text-title font-semibold text-fg">扫码验证一次即可浏览全部已加入群组</h3>
        <p className="mt-1.5 max-w-[460px] text-micro text-fg-3">
          Telegram 官方协议规定读取私密群组 (`t.me/c/...`)、收藏夹和历史消息列表必须验证账号成员身份；我们已内置免填 API 通道，扫码后即刻解锁。
        </p>
        <div className="mt-6 flex flex-wrap items-center justify-center gap-3">
          <Button
            variant="primary"
            size="lg"
            icon={QrCode}
            onClick={() => {
              s.closeChatBrowser()
              void s.quickConnectQr()
            }}
          >
            免填 API 一键扫码解锁
          </Button>
          <Button variant="ghost" onClick={s.closeChatBrowser}>
            先用免登录解析公开/外站链接
          </Button>
        </div>
      </div>
      <ModalFooter>
        <span className="flex-1 text-micro text-fg-3">登录后支持直接浏览包含「禁转发/禁复制」保护的已加入群组视频</span>
        <Button size="sm" variant="ghost" onClick={s.closeChatBrowser}>
          关闭
        </Button>
      </ModalFooter>
    </>
  ) : (
    <>
      <div
        className={cn(
          'grid min-h-0 flex-1 border-t border-line',
          rect.w < 680 && !isMobile ? 'grid-cols-[184px_minmax(0,1fr)]' : 'grid-cols-[232px_minmax(0,1fr)]',
        )}
      >
        {/* Left Chat List */}
        <aside className="flex min-h-0 flex-col border-r border-line bg-panel">
          <div className="flex shrink-0 items-center gap-1.5 border-b border-line p-2.5">
            <TextInput
              inputSize="sm"
              leading={<Search size={13} />}
              placeholder="筛选群组/频道…"
              value={chatQuery}
              onChange={(e) => setChatQuery(e.target.value)}
              wrapperClassName="flex-1"
            />
            <Button
              size="xs"
              variant="ghost"
              icon={RefreshCw}
              loading={chatsLoading}
              onClick={() => void loadChats()}
            />
          </div>
          <div className="flex-1 space-y-0.5 overflow-y-auto p-2">
            {chatsLoading && !chats.length ? (
              <div className="flex items-center justify-center gap-2 py-12 text-micro text-fg-3">
                <Loader2 size={14} className="animate-spin" />
                加载会话列表…
              </div>
            ) : (
              filteredChats.map((c) => {
                const active = activeChatId === c.chat_id
                const Icon = c.kind === 'saved' ? Bookmark : c.kind === 'channel' ? Megaphone : Users
                return (
                  <button
                    key={c.chat_id}
                    type="button"
                    onClick={() => {
                      setActiveChatId(c.chat_id)
                      void scanChat(c.chat_id, limit, minSizeMb, keyword, mediaKind)
                    }}
                    className={cn(
                      'flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-xs transition-colors',
                      active ? 'bg-accent/15 text-fg' : 'text-fg-2 hover:bg-tint-1 hover:text-fg',
                    )}
                  >
                    <Icon size={14} className={active ? 'shrink-0 text-accent-fg' : 'shrink-0 text-fg-3'} />
                    <div className="min-w-0 flex-1">
                      <div className="truncate font-medium">{maskPrivacySource(c.title, s.privacyMode)}</div>
                      {c.username && (
                        <div className="truncate font-mono text-[10.5px] text-fg-3">
                          @{s.privacyMode ? '•••' : c.username}
                        </div>
                      )}
                    </div>
                    {c.is_protected && (
                      <span title="群组开启了禁止保存/转发（TelePulse 仍可直接下载）">
                        <Shield size={12} className="shrink-0 text-guard" />
                      </span>
                    )}
                  </button>
                )
              })
            )}
          </div>
        </aside>

        {/* Right Video Results */}
        <section className="flex min-h-0 flex-col bg-surface/40">
          <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-line px-4 py-2.5">
            <TextInput
              inputSize="sm"
              leading={<Search size={13} />}
              placeholder="按标题/文件名筛选…"
              value={keyword}
              onChange={(e) => setKeyword(e.target.value)}
              onKeyDown={(e) => e.key === 'Enter' && void scanChat(activeChatId, limit, minSizeMb, keyword)}
              wrapperClassName="w-40 sm:w-44"
            />
            <Segmented
              size="xs"
              value={mediaKind}
              onChange={(kind) => {
                setMediaKind(kind)
                void scanChat(activeChatId, limit, minSizeMb, keyword, kind)
              }}
              options={[
                { value: 'all', label: '全部' },
                { value: 'video', label: '视频' },
                { value: 'image', label: '图片' },
              ]}
            />
            <Segmented
              size="xs"
              value={minSizeMb}
              onChange={(v) => {
                setMinSizeMb(v)
                void scanChat(activeChatId, limit, v, keyword, mediaKind)
              }}
              options={[
                { value: 0, label: '全部大小' },
                { value: 20, label: '>20MB' },
                { value: 100, label: '>100MB' },
                { value: 500, label: '>500MB' },
              ]}
            />
            <Segmented
              size="xs"
              value={limit}
              onChange={(v) => {
                setLimit(v)
                void scanChat(activeChatId, v, minSizeMb, keyword, mediaKind)
              }}
              options={[
                { value: 30, label: '30条' },
                { value: 80, label: '80条' },
                { value: 150, label: '150条' },
              ]}
            />
            <span className="flex-1" />
            <Button
              size="xs"
              variant="secondary"
              icon={RefreshCw}
              loading={scanning}
              onClick={() => void scanChat(activeChatId, limit, minSizeMb, keyword, mediaKind)}
            >
              扫描媒体
            </Button>
          </div>

          <div className="min-h-0 flex-1 overflow-y-auto p-3">
            {error && (
              <div className="mb-2 rounded-lg border border-bad/25 bg-bad/10 px-3 py-2 text-micro text-bad">
                {error}
              </div>
            )}

            {scanning ? (
              <div className="flex h-full min-h-[160px] flex-col items-center justify-center gap-2 text-xs text-fg-3">
                <Loader2 size={20} className="animate-spin text-accent-fg" />
                正在拉取群组近期视频元数据…
              </div>
            ) : !videos.length ? (
              <div className="flex h-full min-h-[160px] flex-col items-center justify-center text-center text-xs text-fg-3">
                当前筛选条件下未扫描到视频，可切换左侧其他群组或放宽大小筛选。
              </div>
            ) : (
              <div className="space-y-1">
                {videos.map((v) => {
                  const checked = selectedIds.has(v.media_id)
                  const isImg = isImageMimeOrName(v.video.mime_type, v.video.file_name)
                  const titleText = maskPrivacyTitle(v.title, s.privacyMode, isImg ? 'image' : 'video')
                  const fileText = maskPrivacyTitle(v.video.file_name, s.privacyMode, isImg ? 'image' : 'video')
                  return (
                    <div
                      key={v.media_id}
                      onClick={() => toggleItem(v.media_id)}
                      className={cn(
                        'flex cursor-pointer items-center gap-3 rounded-xl border px-3 py-2 transition-colors',
                        checked
                          ? 'border-accent/45 bg-accent/[0.08]'
                          : 'border-transparent bg-tint-1 hover:bg-tint-2',
                      )}
                    >
                      <span
                        className={cn(
                          'flex h-4 w-4 shrink-0 items-center justify-center rounded border',
                          checked ? 'border-accent bg-accent text-white' : 'border-line-strong bg-surface',
                        )}
                      >
                        {checked && <Check size={11} strokeWidth={2.5} />}
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1.5">
                          {isImg && (
                            <span className="inline-flex shrink-0 items-center gap-0.5 rounded bg-accent/15 px-1 py-0.5 text-[10px] font-medium text-accent-fg">
                              <ImageIcon size={10} />
                              图
                            </span>
                          )}
                          <span className="truncate text-body font-medium text-fg">{titleText}</span>
                        </div>
                        <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 font-mono text-micro text-fg-3 tabular-nums">
                          <span>{v.video.width}×{v.video.height}</span>
                          <span>·</span>
                          <span>{isImg ? '图片' : formatClock(v.video.duration_secs)}</span>
                          <span>·</span>
                          <span>{formatBytes(v.video.file_size_bytes)}</span>
                          <span>·</span>
                          <span className="truncate">{fileText}</span>
                        </div>
                      </div>
                      {v.protection.chat_has_protected_content && (
                        <Chip tone="guard" size="xs" icon={Shield}>
                          禁转发
                        </Chip>
                      )}
                      <Button
                        size="xs"
                        variant="ghost"
                        icon={isImg ? Eye : Play}
                        onClick={(e) => {
                          e.stopPropagation()
                          s.importDescriptors([v], false)
                          const item = s.mediaById[v.media_id] ?? descriptorToMediaItem(v)
                          focusFloatingPanel('stream-pip')
                          s.playMedia(item, 'internal', true)
                        }}
                      >
                        预览
                      </Button>
                    </div>
                  )
                })}
              </div>
            )}
          </div>
        </section>
      </div>

      <ModalFooter className="flex-wrap">
        <Button size="sm" variant="ghost" disabled={!videos.length} onClick={toggleAll}>
          {selectedIds.size === videos.length && videos.length > 0 ? '取消全选' : `全选 (${videos.length})`}
        </Button>
        <span className="text-micro text-fg-3 tabular-nums">
          {selectedList.length > 0
            ? `已选 ${selectedList.length} 项 · 共 ${formatBytes(selectedTotalBytes)}`
            : `共扫描到 ${videos.length} 项`}
        </span>
        <span className="flex-1" />
        <Button size="sm" variant="ghost" onClick={s.closeChatBrowser}>
          关闭
        </Button>
        <Button
          size="sm"
          variant="secondary"
          disabled={!selectedList.length}
          onClick={() => {
            s.importDescriptors(selectedList, false)
            s.closeChatBrowser()
          }}
        >
          仅导入工作台
        </Button>
        <Button
          size="sm"
          variant="primary"
          icon={Download}
          disabled={!selectedList.length}
          onClick={() => {
            s.importDescriptors(selectedList, true)
            s.closeChatBrowser()
          }}
        >
          导入并批量下载 ({selectedList.length})
        </Button>
      </ModalFooter>
    </>
  )

  if (isMobile) {
    return (
      <Modal open={open} onClose={s.closeChatBrowser} width={960}>
        <ModalHeader
          icon={
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-accent/15 text-accent-fg">
              <Users size={18} />
            </span>
          }
          title="Telegram 群组 / 频道视频嗅探器"
          subtitle="直接浏览已加入的私密群组、公开频道与收藏夹视频，无需回客户端逐条复制链接"
          onClose={s.closeChatBrowser}
        />
        {bodyContent}
      </Modal>
    )
  }

  if (!open || typeof document === 'undefined') return null

  return createPortal(
    <div
      data-floating-panel="chat-browser"
      onPointerDown={() => focusFloatingPanel('chat-browser')}
      className="fixed flex flex-col overflow-hidden rounded-2xl border tp-glass-popover animate-pop-in"
      style={{
        left: rect.x,
        top: rect.y,
        width: collapsed ? Math.min(360, rect.w) : rect.w,
        height: collapsed ? 'auto' : rect.h,
        maxHeight: 'calc(100dvh - 52px)',
        zIndex: floatingZ,
      }}
    >
      {/* Draggable Title Bar */}
      <div
        onPointerDown={(e) => beginInteraction('drag', e)}
        onPointerMove={moveInteraction}
        onPointerUp={endInteraction}
        onPointerCancel={endInteraction}
        onDoubleClick={(e) => {
          if ((e.target as HTMLElement).closest('button')) return
          resetWindow()
        }}
        title="按住拖动窗口位置 · 双击恢复居中默认尺寸"
        className="flex shrink-0 cursor-grab items-center gap-2.5 border-b border-line bg-panel px-3.5 py-2.5 select-none active:cursor-grabbing"
      >
        <GripHorizontal size={15} className="shrink-0 text-fg-3" />
        <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-accent/15 text-accent-fg">
          <Users size={15} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h2 className="truncate text-body font-semibold text-fg">Telegram 群组 / 频道视频嗅探器</h2>
            {collapsed && (
              <span className="shrink-0 rounded-md bg-tint-2 px-1.5 py-0.5 font-mono text-[10.5px] text-fg-2 tabular-nums">
                {videos.length} 个{selectedList.length > 0 ? ` · 已选 ${selectedList.length}` : ''}
              </span>
            )}
          </div>
          {!collapsed && (
            <div className="truncate text-[11px] text-fg-3">
              按住标题栏自由拖动位置 · 右下角调尺寸 · 预览时以悬浮小窗播放不遮挡操作
            </div>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1" onPointerDown={(e) => e.stopPropagation()}>
          <IconButton
            size="sm"
            icon={collapsed ? Maximize2 : Minus}
            label={collapsed ? '展开嗅探面板' : '收起为悬浮条'}
            onClick={() => setWinState((prev) => ({ ...prev, collapsed: !prev.collapsed }))}
          />
          {!collapsed && (
            <IconButton size="sm" icon={RotateCcw} label="居中复位位置与尺寸" onClick={resetWindow} />
          )}
          <IconButton
            size="sm"
            icon={X}
            label="关闭嗅探器 (Esc)"
            onClick={s.closeChatBrowser}
            className="text-fg-2 hover:!bg-bad/20 hover:!text-bad"
          />
        </div>
      </div>

      {!collapsed && bodyContent}

      {!collapsed && (
        <>
          <div
            onPointerDown={(e) => beginInteraction('resize-r', e)}
            onPointerMove={moveInteraction}
            onPointerUp={endInteraction}
            onPointerCancel={endInteraction}
            className="absolute top-12 right-0 bottom-4 w-1.5 cursor-ew-resize"
            aria-hidden
          />
          <div
            onPointerDown={(e) => beginInteraction('resize-b', e)}
            onPointerMove={moveInteraction}
            onPointerUp={endInteraction}
            onPointerCancel={endInteraction}
            className="absolute right-4 bottom-0 left-2 h-1.5 cursor-ns-resize"
            aria-hidden
          />
          <div
            onPointerDown={(e) => beginInteraction('resize-rb', e)}
            onPointerMove={moveInteraction}
            onPointerUp={endInteraction}
            onPointerCancel={endInteraction}
            title="拖拽调整嗅探窗口尺寸"
            className="absolute right-0 bottom-0 flex h-4 w-4 cursor-nwse-resize items-end justify-end p-0.5 text-fg-4 hover:text-fg-2"
            aria-hidden
          >
            <svg width="10" height="10" viewBox="0 0 10 10" fill="none">
              <path d="M9 3L3 9M9 6.5L6.5 9" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
            </svg>
          </div>
        </>
      )}
    </div>,
    document.body,
  )
}
