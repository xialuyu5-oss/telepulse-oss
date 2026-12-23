import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react'
import { createPortal } from 'react-dom'
import {
  Download,
  ExternalLink,
  GripHorizontal,
  Loader2,
  Maximize2,
  Minimize2,
  MonitorPlay,
  Pause,
  PictureInPicture2,
  Play,
  RotateCcw,
  RotateCw,
  Volume2,
  VolumeX,
  X,
  ZoomIn,
  ZoomOut,
} from 'lucide-react'
import { Button, Chip, IconButton, Tooltip } from '@/components/ui'
import { backend } from '@/lib/backend'
import { clampRectToViewport, focusFloatingPanel, getActiveFloatingPanel, useFloatingZ } from '@/lib/floating'
import { formatBytes, formatClock, formatSpeed } from '@/lib/format'
import { PlatformGlyph } from '@/lib/platforms'
import { maskPrivacyTitle } from '@/lib/privacy'
import { clamp, cn, isTypingTarget } from '@/lib/utils'
import { filePath, useAppStore, useTaskFor } from '@/store'
import type { MediaItem } from '@/types'

const RATES = [0.75, 1, 1.25, 1.5, 2]
const STREAM_PIP_WIN_KEY = 'telepulse.stream_pip_window.v1'

interface PipWindowState {
  x: number
  y: number
  w: number | null
}

function defaultPipState(): PipWindowState {
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800
  return {
    x: Math.max(16, vw - 388 - 20),
    y: Math.max(56, vh - 320 - 20),
    w: null,
  }
}

function loadSavedPipState(): PipWindowState {
  const fallback = defaultPipState()
  if (typeof window === 'undefined') return fallback
  try {
    const raw = window.localStorage.getItem(STREAM_PIP_WIN_KEY)
    if (!raw) return fallback
    const parsed = JSON.parse(raw) as Partial<PipWindowState>
    return {
      x: typeof parsed.x === 'number' && Number.isFinite(parsed.x) ? parsed.x : fallback.x,
      y: typeof parsed.y === 'number' && Number.isFinite(parsed.y) ? parsed.y : fallback.y,
      w: typeof parsed.w === 'number' && Number.isFinite(parsed.w) ? parsed.w : null,
    }
  } catch {
    return fallback
  }
}

export function StreamPlayer() {
  const s = useAppStore()
  const sess = s.streamSession
  const media = sess ? s.mediaById[sess.mediaId] : undefined
  const [pipState, setPipState] = useState<PipWindowState>(() => loadSavedPipState())

  useEffect(() => {
    if (!sess) return
    if (sess.pip) focusFloatingPanel('stream-pip')
  }, [sess?.mediaId, sess?.pip])

  useEffect(() => {
    if (typeof window === 'undefined') return
    try {
      window.localStorage.setItem(STREAM_PIP_WIN_KEY, JSON.stringify(pipState))
    } catch {}
  }, [pipState])

  if (!sess || !media || typeof document === 'undefined') return null

  return createPortal(
    <StreamPlayerInner
      key={media.id}
      media={media}
      pip={sess.pip}
      pipState={pipState}
      onPipStateChange={setPipState}
      onResetPipState={() => setPipState(defaultPipState())}
    />,
    document.body,
  )
}

function StreamPlayerInner({
  media,
  pip,
  pipState,
  onPipStateChange,
  onResetPipState,
}: {
  media: MediaItem
  pip: boolean
  pipState: PipWindowState
  onPipStateChange: (next: PipWindowState | ((prev: PipWindowState) => PipWindowState)) => void
  onResetPipState: () => void
}) {
  const s = useAppStore()
  const task = useTaskFor(media.id)
  const localFile = task?.localPath || media.localPath
  const isLocalReady = task?.status === 'done' || !!media.localPath
  const isImage = media.mediaKind === 'image'
  const floatingZ = useFloatingZ('stream-pip')

  const [viewport, setViewport] = useState(() => ({
    vw: typeof window !== 'undefined' ? window.innerWidth : 1280,
    vh: typeof window !== 'undefined' ? window.innerHeight : 800,
  }))
  const [videoAspect, setVideoAspect] = useState(() =>
    media.width > 0 && media.height > 0 ? clamp(media.width / media.height, 0.42, 2.6) : 16 / 9,
  )

  const [loading, setLoading] = useState(true)
  const [streamUrl, setStreamUrl] = useState<string | null>(null)
  const [streamMode, setStreamMode] = useState<'local' | 'mtproto' | 'proxy'>('mtproto')
  const [errorMsg, setErrorMsg] = useState<string | null>(null)
  const [retrySeq, setRetrySeq] = useState(0)
  const [preparedSeq, setPreparedSeq] = useState(0)

  const [playing, setPlaying] = useState(false)
  const [time, setTime] = useState(0)
  const [duration, setDuration] = useState(() => Math.max(0, media.duration))
  const [bufferedEnd, setBufferedEnd] = useState(0)
  const [muted, setMuted] = useState(false)
  const [volume, setVolume] = useState(0.9)
  const [rate, setRate] = useState(1)
  const [seeking, setSeeking] = useState(false)
  const [fullscreen, setFullscreen] = useState(false)

  const [imgZoom, setImgZoom] = useState(1)
  const [imgRotate, setImgRotate] = useState(0)
  const [imgPan, setImgPan] = useState({ x: 0, y: 0 })
  const [imgHover, setImgHover] = useState(false)
  const imgPanDragRef = useRef<{ startX: number; startY: number; baseX: number; baseY: number } | null>(null)
  const imgStageRef = useRef<HTMLDivElement>(null)

  const videoRef = useRef<HTMLVideoElement>(null)
  const boxRef = useRef<HTMLDivElement>(null)
  const barRef = useRef<HTMLDivElement>(null)
  const dragCleanupRef = useRef<(() => void) | null>(null)
  const pipInteractionRef = useRef<{
    mode: 'drag' | 'resize'
    startX: number
    startY: number
    startLeft: number
    startTop: number
    startW: number
    totalH: number
  } | null>(null)
  useEffect(() => () => dragCleanupRef.current?.(), [])

  useEffect(() => {
    const onResize = () => {
      setViewport({ vw: window.innerWidth, vh: window.innerHeight })
    }
    window.addEventListener('resize', onResize)
    return () => window.removeEventListener('resize', onResize)
  }, [])

  const isSaved =
    media.source.kind === 'saved' || media.source.name.includes('收藏夹')
  const originalLink =
    media.url ? `https://${media.url}` : isSaved ? 'tg://saved' : ''

  useEffect(() => {
    let alive = true
    setLoading(true)
    setErrorMsg(null)
    if (retrySeq > 0) setStreamUrl(null)
    void backend
      .prepareStreamPlayback({
        mediaId: media.id,
        originalLink,
        isSaved,
        fileName: media.fileName,
        localPath: localFile ?? null,
      })
      .then((res) => {
        if (!alive) return
        setStreamUrl(res.stream_url)
        setStreamMode((res.mode as 'local' | 'mtproto' | 'proxy') || 'mtproto')
        setPreparedSeq((n) => n + 1)
      })
      .catch((err) => {
        if (!alive) return
        setErrorMsg(String(err).replace(/^AUTH_REQUIRED::/, ''))
      })
      .finally(() => {
        if (alive) setLoading(false)
      })
    return () => {
      alive = false
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [media.id, retrySeq])

  useEffect(() => {
    const el = imgStageRef.current
    if (!el || !isImage) return
    const onWheel = (e: WheelEvent) => {
      e.preventDefault()
      const delta = e.deltaY < 0 ? 0.15 : -0.15
      setImgZoom((z) => {
        const next = clamp(Number((z + delta).toFixed(2)), 0.25, 5)
        if (next <= 1) setImgPan({ x: 0, y: 0 })
        return next
      })
    }
    el.addEventListener('wheel', onWheel, { passive: false })
    return () => el.removeEventListener('wheel', onWheel)
  }, [isImage, loading, errorMsg])

  useEffect(() => {
    const v = videoRef.current
    if (!v || !streamUrl || isImage) return
    v.src = streamUrl
    v.load()
    v.volume = volume
    v.muted = muted
    v.playbackRate = rate
    void v.play().catch(() => {})
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [streamUrl, isImage, preparedSeq])

  useEffect(() => {
    const onBossHide = () => {
      const v = videoRef.current
      if (v) {
        try {
          v.pause()
          v.muted = true
        } catch {}
      }
      if (document.fullscreenElement) {
        void document.exitFullscreen().catch(() => {})
      }
      setMuted(true)
      setPlaying(false)
    }
    window.addEventListener('telepulse:boss-hide', onBossHide)
    return () => window.removeEventListener('telepulse:boss-hide', onBossHide)
  }, [])

  useEffect(() => {
    const v = videoRef.current
    if (!v) return
    v.volume = volume
    v.muted = muted
  }, [volume, muted])

  useEffect(() => {
    const v = videoRef.current
    if (!v) return
    v.playbackRate = rate
  }, [rate])

  useEffect(() => {
    const onFs = () => setFullscreen(!!document.fullscreenElement)
    document.addEventListener('fullscreenchange', onFs)
    return () => document.removeEventListener('fullscreenchange', onFs)
  }, [])

  useEffect(() => {
    if (pip) {
      const onPipKey = (e: KeyboardEvent) => {
        if (e.key !== 'Escape') return
        if (isTypingTarget(e.target) || document.querySelector('[role="dialog"]')) return
        if (!s.chatBrowserOpen || getActiveFloatingPanel() === 'stream-pip') {
          s.closeStream()
        }
      }
      window.addEventListener('keydown', onPipKey)
      return () => window.removeEventListener('keydown', onPipKey)
    }
    const onKey = (e: KeyboardEvent) => {
      if (isTypingTarget(e.target)) return
      if (isImage) {
        if (e.key === '+' || e.key === '=') {
          e.preventDefault()
          setImgZoom((z) => clamp(Number((z + 0.2).toFixed(2)), 0.25, 5))
        } else if (e.key === '-') {
          e.preventDefault()
          setImgZoom((z) => clamp(Number((z - 0.2).toFixed(2)), 0.25, 5))
        } else if (e.key === '0') {
          e.preventDefault()
          setImgZoom(1)
          setImgPan({ x: 0, y: 0 })
        } else if (e.key === 'r' || e.key === 'R') {
          setImgRotate((r) => (r + 90) % 360)
        } else if (e.key === 'f' || e.key === 'F') {
          void toggleFullscreen()
        } else if (e.key === 'Escape') {
          if (document.fullscreenElement) {
            void document.exitFullscreen()
          } else {
            s.closeStream()
          }
        }
        return
      }
      if (e.code === 'Space') {
        e.preventDefault()
        togglePlay()
      } else if (e.key === 'ArrowLeft') {
        e.preventDefault()
        seekBy(-5)
      } else if (e.key === 'ArrowRight') {
        e.preventDefault()
        seekBy(5)
      } else if (e.key === 'm' || e.key === 'M') {
        setMuted((m) => !m)
      } else if (e.key === 'f' || e.key === 'F') {
        void toggleFullscreen()
      } else if (e.key === 'Escape') {
        if (document.fullscreenElement) {
          void document.exitFullscreen()
        } else {
          s.closeStream()
        }
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pip, duration, s.chatBrowserOpen])

  const togglePlay = () => {
    const v = videoRef.current
    if (!v) return
    if (v.paused) void v.play().catch(() => {})
    else v.pause()
  }

  const seekTo = (nextSec: number) => {
    const v = videoRef.current
    const clamped = clamp(nextSec, 0, Math.max(duration, 0.1))
    setTime(clamped)
    if (v && Number.isFinite(clamped)) {
      try {
        v.currentTime = clamped
      } catch {}
    }
  }

  const seekBy = (delta: number) => {
    const v = videoRef.current
    seekTo((v?.currentTime ?? time) + delta)
  }

  const toggleFullscreen = async () => {
    if (!boxRef.current) return
    try {
      if (document.fullscreenElement) await document.exitFullscreen()
      else await boxRef.current.requestFullscreen()
    } catch {}
  }

  const handleBarSeek = (clientX: number) => {
    if (!barRef.current || duration <= 0) return
    const rect = barRef.current.getBoundingClientRect()
    const frac = clamp((clientX - rect.left) / Math.max(rect.width, 1), 0, 1)
    seekTo(frac * duration)
  }

  const dlPct = task?.total ? clamp(task.received / task.total, 0, 1) : isLocalReady ? 1 : 0
  const hasDuration = duration > 0
  const bufPct = hasDuration ? clamp(bufferedEnd / duration, 0, 1) : 0
  const playPct = hasDuration ? clamp(time / duration, 0, 1) : 0
  const showBufferingBar = loading || (!errorMsg && bufferedEnd === 0 && !isLocalReady && time === 0)

  const modeBadge =
    streamMode === 'local' || isLocalReady
      ? '本地文件直读'
      : streamMode === 'mtproto'
        ? 'MTProto 206 边下边播'
        : 'HTTP 206 代理直连流播'

  const cinemaChromeH = 132
  const maxCinemaW = Math.max(320, Math.min(1060, viewport.vw - 32))
  const maxCinemaStageH = Math.max(180, viewport.vh - 40 - 32 - cinemaChromeH)
  const idealCinemaW = Math.round(maxCinemaStageH * videoAspect)
  const cinemaBoxW = Math.min(maxCinemaW, Math.max(Math.min(460, maxCinemaW), idealCinemaW))
  const cinemaStageH = Math.min(maxCinemaStageH, Math.round(cinemaBoxW / videoAspect))

  const pipChromeH = 104
  const autoPipW = videoAspect < 0.9 ? 276 : 388
  const maxPipW = Math.max(260, Math.min(760, viewport.vw - 24))
  const pipW = clamp(pipState.w ?? autoPipW, 260, maxPipW)
  const maxPipStageH = Math.max(140, Math.min(Math.round(viewport.vh * 0.62), viewport.vh - 44 - 16 - pipChromeH))
  const pipStageH = clamp(Math.round(pipW / videoAspect), 140, maxPipStageH)
  const pipBoxW = Math.min(pipW, Math.max(260, Math.round(pipStageH * Math.max(videoAspect, 0.72))))
  const clampedPip = clampRectToViewport(
    { x: pipState.x, y: pipState.y, w: pipBoxW, h: pipStageH + pipChromeH },
    { minW: 260, minH: 220 },
  )

  const isDesktopPip = pip && !s.isMobileLayout
  const isHeif = /\.(heic|heif)$/i.test(media.fileName) || /^heic|heif$/i.test(media.codec || '')
  const imgBlurred = s.privacyMode && !(s.privacyHoverPeek && imgHover)
  const rotatedRightAngle = imgRotate % 180 !== 0
  const effectiveStageH = fullscreen ? Math.max(240, viewport.vh - 140) : pip ? pipStageH : cinemaStageH
  const effectiveStageW = fullscreen ? Math.max(320, viewport.vw - 48) : pip ? clampedPip.w - 16 : cinemaBoxW - 16

  const beginPipInteraction = (mode: 'drag' | 'resize', e: ReactPointerEvent<HTMLElement>) => {
    if (!isDesktopPip || e.button !== 0) return
    if (mode === 'drag' && (e.target as HTMLElement).closest('button, input, a, [role="button"]')) return
    e.preventDefault()
    e.stopPropagation()
    focusFloatingPanel('stream-pip')
    e.currentTarget.setPointerCapture(e.pointerId)
    pipInteractionRef.current = {
      mode,
      startX: e.clientX,
      startY: e.clientY,
      startLeft: clampedPip.x,
      startTop: clampedPip.y,
      startW: clampedPip.w,
      totalH: clampedPip.h,
    }
  }

  const movePipInteraction = (e: ReactPointerEvent<HTMLElement>) => {
    const cur = pipInteractionRef.current
    if (!cur) return
    const dx = e.clientX - cur.startX
    if (cur.mode === 'drag') {
      const dy = e.clientY - cur.startY
      const next = clampRectToViewport(
        { x: cur.startLeft + dx, y: cur.startTop + dy, w: cur.startW, h: cur.totalH },
        { minW: 260, minH: 220 },
      )
      onPipStateChange((prev) => ({ ...prev, x: next.x, y: next.y }))
      return
    }
    const nextW = clamp(cur.startW + dx, 260, maxPipW)
    const nextStageH = clamp(Math.round(nextW / videoAspect), 140, maxPipStageH)
    const next = clampRectToViewport(
      { x: cur.startLeft, y: cur.startTop, w: nextW, h: nextStageH + pipChromeH },
      { minW: 260, minH: 220 },
    )
    onPipStateChange({ x: next.x, y: next.y, w: next.w })
  }

  const endPipInteraction = (e: ReactPointerEvent<HTMLElement>) => {
    if (!pipInteractionRef.current) return
    pipInteractionRef.current = null
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId)
    }
  }

  return (
    <div
      data-floating-panel={pip ? 'stream-pip' : undefined}
      onPointerDown={() => {
        if (isDesktopPip) focusFloatingPanel('stream-pip')
      }}
      className={cn(
        pip
          ? s.isMobileLayout
            ? 'fixed right-3 left-3 bottom-[calc(64px+env(safe-area-inset-bottom,0px))] z-[140] animate-pop-in'
            : 'fixed animate-pop-in'
          : 'fixed inset-x-0 top-11 bottom-0 z-[140] flex items-center justify-center bg-black/82 p-3 sm:p-4 animate-fade-in',
      )}
      style={
        isDesktopPip
          ? { left: clampedPip.x, top: clampedPip.y, width: clampedPip.w, zIndex: floatingZ }
          : undefined
      }
      onMouseDown={(e) => {
        if (!pip && e.target === e.currentTarget) s.setStreamPip(true)
      }}
    >
      <div
        ref={boxRef}
        className={cn(
          'relative flex max-h-full flex-col overflow-hidden border border-line-strong bg-surface shadow-[0_28px_80px_rgb(0_0_0/0.55)]',
          pip ? 'w-full rounded-xl' : 'rounded-2xl',
        )}
        style={!pip && !fullscreen ? { width: cinemaBoxW, maxHeight: '100%' } : undefined}
      >
        {/* Top Bar */}
        <div
          onPointerDown={(e) => beginPipInteraction('drag', e)}
          onPointerMove={movePipInteraction}
          onPointerUp={endPipInteraction}
          onPointerCancel={endPipInteraction}
          onDoubleClick={(e) => {
            if (!isDesktopPip || (e.target as HTMLElement).closest('button')) return
            onResetPipState()
          }}
          title={isDesktopPip ? '按住拖动悬浮预览窗 · 双击恢复右下角默认大小' : undefined}
          className={cn(
            'flex shrink-0 items-center gap-2 border-b border-line bg-panel px-3 select-none',
            pip ? 'h-9' : 'h-11 px-3.5',
            isDesktopPip && 'cursor-grab active:cursor-grabbing',
          )}
        >
          {isDesktopPip && <GripHorizontal size={14} className="shrink-0 text-fg-3" />}
          <PlatformGlyph id={media.platform} size={pip ? 14 : 16} />
          <span className={cn('min-w-0 flex-1 truncate font-medium text-fg', pip ? 'text-xs' : 'text-body')}>
            {maskPrivacyTitle(media.title, s.privacyMode, isImage ? 'image' : 'video')}
          </span>
          {!pip && (
            <Chip tone={isLocalReady ? 'ok' : 'accent'} size="xs">
              {isImage ? (isLocalReady ? '本地原图' : '高清原图预览') : modeBadge}
            </Chip>
          )}
          {!pip && task?.status === 'downloading' && (
            <span className="hidden font-mono text-micro text-accent-fg tabular-nums sm:inline">
              后台下载 {Math.floor(dlPct * 100)}% · {formatSpeed(task.speed)}
            </span>
          )}
          <div className="flex shrink-0 items-center gap-1" onPointerDown={(e) => e.stopPropagation()}>
            {!pip && (
              <Tooltip label={isImage ? '用系统查看器/浏览器打开' : '用外部播放器打开'}>
                <IconButton
                  size="sm"
                  icon={MonitorPlay}
                  label={isImage ? '用系统查看器/浏览器打开' : '用外部播放器打开'}
                  onClick={() => s.playMedia(media, 'external')}
                />
              </Tooltip>
            )}
            <Tooltip label={pip ? '放大回影院模式' : '切换到悬浮小窗边逛边看'}>
              <IconButton
                size="sm"
                icon={pip ? Maximize2 : PictureInPicture2}
                label={pip ? '放大回影院模式' : '小窗悬浮'}
                onClick={() => s.setStreamPip(!pip)}
              />
            </Tooltip>
            <IconButton
              size="sm"
              icon={X}
              label="关闭预览 (Esc)"
              onClick={s.closeStream}
              className="text-fg-2 hover:!bg-bad/20 hover:!text-bad"
            />
          </div>
        </div>

        {isImage ? (
          <>
            <div
              ref={imgStageRef}
              onMouseEnter={() => setImgHover(true)}
              onMouseLeave={() => setImgHover(false)}
              className={cn(
                'relative w-full overflow-hidden bg-[#090a0d] select-none',
                fullscreen ? 'min-h-0 flex-1' : 'shrink-0',
                imgZoom > 1 ? 'cursor-grab active:cursor-grabbing' : 'cursor-zoom-in',
              )}
              style={fullscreen ? undefined : { height: pip ? pipStageH : cinemaStageH }}
              onDoubleClick={() => {
                if (imgZoom !== 1) {
                  setImgZoom(1)
                  setImgPan({ x: 0, y: 0 })
                } else {
                  setImgZoom(2)
                }
              }}
              onPointerDown={(e) => {
                if (e.button !== 0 || imgZoom <= 1) return
                e.currentTarget.setPointerCapture(e.pointerId)
                imgPanDragRef.current = {
                  startX: e.clientX,
                  startY: e.clientY,
                  baseX: imgPan.x,
                  baseY: imgPan.y,
                }
              }}
              onPointerMove={(e) => {
                const drag = imgPanDragRef.current
                if (!drag) return
                setImgPan({
                  x: drag.baseX + (e.clientX - drag.startX),
                  y: drag.baseY + (e.clientY - drag.startY),
                })
              }}
              onPointerUp={(e) => {
                imgPanDragRef.current = null
                if (e.currentTarget.hasPointerCapture(e.pointerId)) {
                  e.currentTarget.releasePointerCapture(e.pointerId)
                }
              }}
              onPointerCancel={() => {
                imgPanDragRef.current = null
              }}
            >
              <div className="flex h-full w-full items-center justify-center p-2">
                <img
                  src={streamUrl || media.loopbackStreamUrl || media.thumb}
                  alt={maskPrivacyTitle(media.title, s.privacyMode, 'image')}
                  draggable={false}
                  onLoad={(e) => {
                    const im = e.currentTarget
                    if (im.naturalWidth > 0 && im.naturalHeight > 0) {
                      setVideoAspect(clamp(im.naturalWidth / im.naturalHeight, 0.42, 2.6))
                    }
                  }}
                  onError={() => {
                    if (streamUrl) {
                      setErrorMsg(
                        isHeif
                          ? 'WebView2 暂未安装 HEVC/HEIF 系统解码扩展，暂无法直接在内置窗口渲染，可用系统默认看图工具打开。'
                          : '原图流加载受限，可尝试重试或下载原图到本地查看。',
                      )
                    }
                  }}
                  style={{
                    transform: `translate(${imgPan.x}px, ${imgPan.y}px) scale(${imgZoom}) rotate(${imgRotate}deg)`,
                    ...(rotatedRightAngle
                      ? {
                          maxWidth: `${Math.max(120, effectiveStageH - 16)}px`,
                          maxHeight: `${Math.max(120, effectiveStageW - 16)}px`,
                        }
                      : {}),
                  }}
                  className={cn(
                    'max-h-full max-w-full object-contain transition-[transform,filter] duration-100 ease-out',
                    imgBlurred && 'blur-2xl brightness-90',
                  )}
                />
              </div>

              {loading && (
                <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-2 bg-black/55 text-fg-2">
                  <Loader2 size={22} className="animate-spin text-accent-fg" />
                  <span className="text-xs">正在加载高清原图…</span>
                </div>
              )}

              {errorMsg && (
                <div
                  className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-black/80 px-6 text-center"
                  onClick={(e) => e.stopPropagation()}
                >
                  <div className="max-w-[440px] text-body font-medium text-white">{errorMsg}</div>
                  <div className="flex flex-wrap items-center justify-center gap-2">
                    <Button size="sm" variant="secondary" icon={RotateCw} onClick={() => setRetrySeq((x) => x + 1)}>
                      重试加载
                    </Button>
                    {(localFile || isHeif) && (
                      <Button
                        size="sm"
                        variant={isHeif && localFile ? 'primary' : 'secondary'}
                        icon={ExternalLink}
                        onClick={() => (localFile ? s.openFile(media, localFile) : s.playMedia(media, 'external'))}
                      >
                        用系统应用打开
                      </Button>
                    )}
                    {!task && (
                      <Button size="sm" variant="primary" icon={Download} onClick={() => s.enqueue(media.id)}>
                        保存原图
                      </Button>
                    )}
                  </div>
                </div>
              )}
            </div>

            <div className={cn('flex shrink-0 flex-wrap items-center gap-1.5 border-t border-line bg-panel', pip ? 'px-3 py-2' : 'px-4 py-2.5')}>
              <IconButton
                size="sm"
                icon={ZoomOut}
                label="缩小 (-)"
                onClick={() =>
                  setImgZoom((z) => {
                    const next = clamp(Number((z - 0.25).toFixed(2)), 0.25, 5)
                    if (next <= 1) setImgPan({ x: 0, y: 0 })
                    return next
                  })
                }
              />
              <span className="w-11 text-center font-mono text-micro text-fg-2 tabular-nums">
                {Math.round(imgZoom * 100)}%
              </span>
              <IconButton
                size="sm"
                icon={ZoomIn}
                label="放大 (+)"
                onClick={() => setImgZoom((z) => clamp(Number((z + 0.25).toFixed(2)), 0.25, 5))}
              />
              <Button
                size="xs"
                variant="ghost"
                onClick={() => {
                  setImgZoom(1)
                  setImgRotate(0)
                  setImgPan({ x: 0, y: 0 })
                }}
              >
                适应
              </Button>
              <IconButton
                size="sm"
                icon={RotateCw}
                label="旋转 90° (R)"
                onClick={() => setImgRotate((r) => (r + 90) % 360)}
              />
              <span className="flex-1" />
              {!task && !isLocalReady && (
                <Button size="xs" variant="primary" icon={Download} onClick={() => s.enqueue(media.id)}>
                  保存原图
                </Button>
              )}
              {(task?.localPath || media.localPath) && (
                <Button
                  size="xs"
                  variant="ghost"
                  onClick={() => s.reveal(task?.localPath || media.localPath || filePath(media, s.downloadDir))}
                >
                  文件夹
                </Button>
              )}
              {!pip && (
                <IconButton
                  size="sm"
                  icon={fullscreen ? Minimize2 : Maximize2}
                  label="全屏 (F)"
                  onClick={() => void toggleFullscreen()}
                />
              )}
            </div>
          </>
        ) : (
          <>

        {/* Video Stage (exact aspect ratio, never clips top/bottom controls) */}
        <div
          className={cn(
            'relative w-full cursor-pointer bg-black',
            fullscreen ? 'min-h-0 flex-1' : 'shrink-0',
          )}
          style={fullscreen ? undefined : { height: pip ? pipStageH : cinemaStageH }}
          onClick={() => !loading && !errorMsg && togglePlay()}
        >
          <video
            ref={videoRef}
            playsInline
            preload="auto"
            poster={media.thumb}
            className="h-full w-full object-contain"
            onLoadedMetadata={(e) => {
              const v = e.currentTarget
              if (v.videoWidth > 0 && v.videoHeight > 0) {
                setVideoAspect(clamp(v.videoWidth / v.videoHeight, 0.42, 2.6))
              }
              if (Number.isFinite(v.duration) && v.duration > 0) {
                setDuration(v.duration)
              }
            }}
            onDurationChange={(e) => {
              const v = e.currentTarget
              if (Number.isFinite(v.duration) && v.duration > 0) {
                setDuration(v.duration)
              }
            }}
            onTimeUpdate={(e) => {
              if (!seeking) setTime(e.currentTarget.currentTime)
            }}
            onProgress={(e) => {
              const b = e.currentTarget.buffered
              if (b.length > 0) {
                setBufferedEnd(b.end(b.length - 1))
              }
            }}
            onPlay={() => setPlaying(true)}
            onPause={() => setPlaying(false)}
            onError={() => {
              if (streamUrl) {
                setErrorMsg(
                  media.platform === 'telegram'
                    ? '内置 HTML5 解码器不支持该封装/编码（如 HEVC 10bit），可转交 PotPlayer/VLC 边下边播，或直接下载到本机观看。'
                    : '在线流加载受限或暂不支持该封装格式，可尝试「转交外部播放器」或直接高速下载到本地观看。',
                )
              }
            }}
          />

          {loading && (
            <div className="absolute inset-0 flex flex-col items-center justify-center gap-2.5 bg-black/75 text-fg-2">
              <Loader2 size={24} className="animate-spin text-accent-fg" />
              <span className="text-xs">正在建立本机 HTTP 206 流通道…</span>
            </div>
          )}

          {errorMsg && (
            <div
              className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-black/85 px-6 text-center"
              onClick={(e) => e.stopPropagation()}
            >
              <div className="max-w-[440px] text-body font-medium text-white">{errorMsg}</div>
              <div className="flex flex-wrap items-center justify-center gap-2">
                <Button size="sm" variant="secondary" icon={RotateCw} onClick={() => setRetrySeq((x) => x + 1)}>
                  重试流连接
                </Button>
                <Button size="sm" variant="primary" icon={ExternalLink} onClick={() => s.playMedia(media, 'external')}>
                  转交外部播放器
                </Button>
                {!task && (
                  <Button size="sm" variant="subtle" icon={Download} onClick={() => s.enqueue(media.id)}>
                    下载到本地
                  </Button>
                )}
              </div>
            </div>
          )}

          {!loading && !errorMsg && !playing && (
            <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
              <span
                className={cn(
                  'flex items-center justify-center rounded-full bg-black/70 text-white ring-1 ring-white/25',
                  pip ? 'h-10 w-10' : 'h-14 w-14',
                )}
              >
                <Play size={pip ? 18 : 24} className="ml-0.5" fill="currentColor" />
              </span>
            </div>
          )}
        </div>

        {/* Controls (always visible, never clipped) */}
        <div className={cn('shrink-0 border-t border-line bg-panel', pip ? 'px-3 py-2' : 'px-4 py-2.5')}>
          {/* Progress Seek Bar */}
          <div
            ref={barRef}
            className="group relative flex h-4 cursor-pointer items-center"
            onMouseDown={(e) => {
              if (!hasDuration) return
              dragCleanupRef.current?.()
              setSeeking(true)
              handleBarSeek(e.clientX)
              const move = (ev: MouseEvent) => handleBarSeek(ev.clientX)
              const cleanup = () => {
                setSeeking(false)
                window.removeEventListener('mousemove', move)
                window.removeEventListener('mouseup', cleanup)
                if (dragCleanupRef.current === cleanup) {
                  dragCleanupRef.current = null
                }
              }
              dragCleanupRef.current = cleanup
              window.addEventListener('mousemove', move)
              window.addEventListener('mouseup', cleanup)
            }}
          >
            <div className="relative h-2 w-full overflow-hidden rounded-full bg-white/[0.16] ring-1 ring-white/[0.06]">
              {/* Initial buffering shimmer while stream warms up */}
              {showBufferingBar && (
                <div className="absolute inset-y-0 left-0 w-1/3 bg-[linear-gradient(90deg,transparent,rgb(94_162_255/0.85),transparent)] animate-indeterminate" />
              )}
              {/* Download progress bar (underlay) */}
              {dlPct > 0 && (
                <div
                  className="absolute inset-y-0 left-0 w-full origin-left bg-ok/40"
                  style={{ transform: `scaleX(${dlPct})` }}
                />
              )}
              {/* HTML5 buffered progress */}
              <div
                className="absolute inset-y-0 left-0 w-full origin-left bg-white/30"
                style={{ transform: `scaleX(${bufPct})` }}
              />
              {/* Playhead progress */}
              <div
                className="absolute inset-y-0 left-0 w-full origin-left bg-accent"
                style={{ transform: `scaleX(${playPct})` }}
              />
            </div>
            <span
              className="pointer-events-none absolute top-1/2 h-3 w-3 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white shadow ring-2 ring-black/40"
              style={{ left: `${playPct * 100}%` }}
            />
          </div>

          <div className="mt-1 flex flex-wrap items-center gap-2">
            <IconButton
              size="sm"
              icon={playing ? Pause : Play}
              label={playing ? '暂停 (Space)' : '播放 (Space)'}
              onClick={togglePlay}
            />
            {!pip && (
              <>
                <IconButton size="sm" icon={RotateCcw} label="后退 5 秒 (←)" onClick={() => seekBy(-5)} />
                <IconButton size="sm" icon={RotateCw} label="前进 5 秒 (→)" onClick={() => seekBy(5)} />
              </>
            )}

            <span className="font-mono text-micro text-fg-2 tabular-nums">
              {formatClock(Math.floor(time))} / {hasDuration ? formatClock(Math.floor(duration)) : '--:--'}
            </span>

            {!pip && (
              <>
                <div className="flex items-center gap-1.5 pl-1">
                  <IconButton
                    size="xs"
                    icon={muted || volume === 0 ? VolumeX : Volume2}
                    label="静音 (M)"
                    onClick={() => setMuted((m) => !m)}
                  />
                  <input
                    type="range"
                    min={0}
                    max={1}
                    step={0.05}
                    value={muted ? 0 : volume}
                    onChange={(e) => {
                      const v = Number(e.target.value)
                      setVolume(v)
                      if (v > 0 && muted) setMuted(false)
                    }}
                    className="range w-16"
                    style={{ ['--p' as string]: `${(muted ? 0 : volume) * 100}%` }}
                  />
                </div>
                <button
                  type="button"
                  onClick={() => setRate((r) => RATES[(RATES.indexOf(r) + 1) % RATES.length])}
                  className="rounded-md bg-white/[0.06] px-2 py-0.5 font-mono text-micro text-fg-2 hover:bg-white/[0.1] hover:text-fg"
                >
                  {rate}x
                </button>
              </>
            )}

            <span className="flex-1" />

            {/* Live Download Actions */}
            {!task && (
              <Button
                size="xs"
                variant="primary"
                icon={Download}
                onClick={() => s.enqueue(media.id)}
              >
                {pip ? '边播边存' : `边播边存 (${formatBytes(media.sizeBytes)})`}
              </Button>
            )}
            {task?.status === 'downloading' && (
              <Button
                size="xs"
                variant="subtle"
                icon={Pause}
                onClick={() => s.pause(task.id)}
              >
                已存 {Math.floor(dlPct * 100)}%
              </Button>
            )}
            {(task?.status === 'paused' || task?.status === 'failed') && (
              <Button size="xs" variant="subtle" icon={Play} onClick={() => s.resume(task.id)}>
                继续存 ({Math.floor(dlPct * 100)}%)
              </Button>
            )}
            {!pip && (
              <>
                <IconButton
                  size="sm"
                  icon={fullscreen ? Minimize2 : Maximize2}
                  label="全屏 (F)"
                  onClick={() => void toggleFullscreen()}
                />
                {task?.localPath && (
                  <Tooltip label="打开所在文件夹">
                    <Button
                      size="xs"
                      variant="ghost"
                      onClick={() => s.reveal(task.localPath || filePath(media, s.downloadDir))}
                    >
                      文件夹
                    </Button>
                  </Tooltip>
                )}
              </>
            )}
          </div>
        </div>
          </>
        )}

        {isDesktopPip && (
          <div
            onPointerDown={(e) => beginPipInteraction('resize', e)}
            onPointerMove={movePipInteraction}
            onPointerUp={endPipInteraction}
            onPointerCancel={endPipInteraction}
            title="拖拽缩放悬浮预览窗"
            className="absolute right-0 bottom-0 flex h-3.5 w-3.5 cursor-nwse-resize items-end justify-end p-0.5 text-fg-4 hover:text-fg-2"
            aria-hidden
          >
            <svg width="9" height="9" viewBox="0 0 10 10" fill="none">
              <path d="M9 3L3 9M9 6.5L6.5 9" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
            </svg>
          </div>
        )}
      </div>
    </div>
  )
}
