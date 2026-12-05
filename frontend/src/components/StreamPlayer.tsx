import { useEffect, useRef, useState } from 'react'
import {
  Download,
  ExternalLink,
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
} from 'lucide-react'
import { Button, Chip, IconButton, Tooltip } from '@/components/ui'
import { backend } from '@/lib/backend'
import { formatBytes, formatClock, formatSpeed } from '@/lib/format'
import { PlatformGlyph, platformById } from '@/lib/platforms'
import { clamp, cn, isTypingTarget } from '@/lib/utils'
import { filePath, useAppStore, useTaskFor } from '@/store'
import type { MediaItem } from '@/types'

const RATES = [0.75, 1, 1.25, 1.5, 2]

export function StreamPlayer() {
  const s = useAppStore()
  const sess = s.streamSession
  const media = sess ? s.mediaById[sess.mediaId] : undefined
  if (!sess || !media) return null
  return <StreamPlayerInner key={media.id} media={media} pip={sess.pip} />
}

function StreamPlayerInner({ media, pip }: { media: MediaItem; pip: boolean }) {
  const s = useAppStore()
  const task = useTaskFor(media.id)
  const localFile = task?.localPath || media.localPath
  const isLocalReady = task?.status === 'done' || !!media.localPath

  const [loading, setLoading] = useState(true)
  const [streamUrl, setStreamUrl] = useState<string | null>(null)
  const [streamMode, setStreamMode] = useState<'local' | 'mtproto' | 'proxy'>('mtproto')
  const [errorMsg, setErrorMsg] = useState<string | null>(null)
  const [retrySeq, setRetrySeq] = useState(0)

  const [playing, setPlaying] = useState(false)
  const [time, setTime] = useState(0)
  const [duration, setDuration] = useState(() => Math.max(1, media.duration))
  const [bufferedEnd, setBufferedEnd] = useState(0)
  const [muted, setMuted] = useState(false)
  const [volume, setVolume] = useState(0.9)
  const [rate, setRate] = useState(1)
  const [seeking, setSeeking] = useState(false)
  const [fullscreen, setFullscreen] = useState(false)

  const videoRef = useRef<HTMLVideoElement>(null)
  const boxRef = useRef<HTMLDivElement>(null)
  const barRef = useRef<HTMLDivElement>(null)
  const dragCleanupRef = useRef<(() => void) | null>(null)
  useEffect(() => () => dragCleanupRef.current?.(), [])

  const isSaved =
    media.source.kind === 'saved' || media.source.name.includes('收藏夹')
  const originalLink =
    media.url ? `https://${media.url}` : isSaved ? 'tg://saved' : ''

  useEffect(() => {
    let alive = true
    setLoading(true)
    setErrorMsg(null)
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
      })
      .catch((err) => {
        if (!alive) return
        setErrorMsg(
          String(err).replace(/^(?:AUTH_REQUIRED|DAILY_LIMIT_REACHED|DAILY_LIMIT_CLOCK|DAILY_LIMIT_TAMPERED)::/, ''),
        )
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
    const v = videoRef.current
    if (!v || !streamUrl) return
    v.src = streamUrl
    v.volume = volume
    v.muted = muted
    v.playbackRate = rate
    void v.play().catch(() => {})
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [streamUrl])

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
    if (pip) return
    const onKey = (e: KeyboardEvent) => {
      if (isTypingTarget(e.target)) return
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
  }, [pip, duration])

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
    if (!barRef.current) return
    const rect = barRef.current.getBoundingClientRect()
    const frac = clamp((clientX - rect.left) / Math.max(rect.width, 1), 0, 1)
    seekTo(frac * duration)
  }

  const dlPct = task?.total ? clamp(task.received / task.total, 0, 1) : isLocalReady ? 1 : 0
  const bufPct = duration > 0 ? clamp(bufferedEnd / duration, 0, 1) : 0
  const playPct = duration > 0 ? clamp(time / duration, 0, 1) : 0

  const modeBadge =
    streamMode === 'local' || isLocalReady
      ? '本地文件直读'
      : streamMode === 'mtproto'
        ? 'MTProto 206 边下边播'
        : 'HTTP 206 代理直连流播'

  return (
    <div
      className={cn(
        pip
          ? s.isMobileLayout
            ? 'fixed right-3 left-3 bottom-[calc(64px+env(safe-area-inset-bottom,0px))] z-[140] animate-pop-in'
            : 'fixed right-5 bottom-5 z-[140] w-[372px] animate-pop-in'
          : 'fixed inset-0 z-[140] flex items-center justify-center bg-black/82 p-3 sm:p-5 animate-fade-in',
      )}
      onMouseDown={(e) => {
        if (!pip && e.target === e.currentTarget) s.setStreamPip(true)
      }}
    >
      <div
        ref={boxRef}
        className={cn(
          'flex flex-col overflow-hidden border border-line-strong bg-[#0e1015] shadow-[0_28px_80px_rgb(0_0_0/0.85)]',
          pip ? 'w-full rounded-xl' : 'w-full max-w-[1040px] rounded-2xl',
        )}
      >
        {/* Top Bar */}
        <div
          className={cn(
            'flex items-center gap-2 border-b border-line bg-panel px-3.5',
            pip ? 'h-9' : 'h-11',
          )}
        >
          <PlatformGlyph id={media.platform} size={pip ? 14 : 16} />
          <span className={cn('min-w-0 flex-1 truncate font-medium text-fg', pip ? 'text-xs' : 'text-body')}>
            {media.title}
          </span>
          {!pip && (
            <Chip tone={isLocalReady ? 'ok' : 'accent'} size="xs">
              {modeBadge}
            </Chip>
          )}
          {!pip && task?.status === 'downloading' && (
            <span className="hidden font-mono text-micro text-accent-fg tabular-nums sm:inline">
              后台下载 {Math.floor(dlPct * 100)}% · {formatSpeed(task.speed)}
            </span>
          )}
          <div className="flex items-center gap-1">
            {!pip && (
              <Tooltip label="用外部播放器打开">
                <IconButton
                  size="sm"
                  icon={MonitorPlay}
                  label="用外部播放器打开"
                  onClick={() => s.playMedia(media, 'external')}
                />
              </Tooltip>
            )}
            <Tooltip label={pip ? '放大回影院模式' : '切换到右下角小窗边逛边看'}>
              <IconButton
                size="sm"
                icon={pip ? Maximize2 : PictureInPicture2}
                label={pip ? '放大回影院模式' : '小窗悬浮'}
                onClick={() => s.setStreamPip(!pip)}
              />
            </Tooltip>
            <IconButton size="sm" icon={X} label="关闭播放器" onClick={s.closeStream} />
          </div>
        </div>

        {/* Video Stage */}
        <div
          className="relative aspect-video w-full cursor-pointer bg-black"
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
                    ? '内置 HTML5 解码器不支持该封装/编码（如 HEVC 10bit），可转交 PotPlayer/VLC 边下边播，或下载后剪辑。'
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

        {/* Controls */}
        <div className={cn('border-t border-line bg-panel', pip ? 'px-3 py-2' : 'px-4 py-2.5')}>
          {/* Progress Seek Bar */}
          <div
            ref={barRef}
            className="group relative flex h-4 cursor-pointer items-center"
            onMouseDown={(e) => {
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
            <div className="relative h-1.5 w-full overflow-hidden rounded-full bg-white/[0.1]">
              {/* Download progress bar (underlay) */}
              {dlPct > 0 && (
                <div
                  className="absolute inset-y-0 left-0 w-full origin-left bg-ok/35"
                  style={{ transform: `scaleX(${dlPct})` }}
                />
              )}
              {/* HTML5 buffered progress */}
              <div
                className="absolute inset-y-0 left-0 w-full origin-left bg-white/25"
                style={{ transform: `scaleX(${bufPct})` }}
              />
              {/* Playhead progress */}
              <div
                className="absolute inset-y-0 left-0 w-full origin-left bg-accent"
                style={{ transform: `scaleX(${playPct})` }}
              />
            </div>
            <span
              className="pointer-events-none absolute top-1/2 h-3 w-3 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white shadow"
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
              {formatClock(Math.floor(time))} / {formatClock(Math.floor(duration))}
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

            {/* Live Download & Clip Actions */}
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
      </div>
    </div>
  )
}
