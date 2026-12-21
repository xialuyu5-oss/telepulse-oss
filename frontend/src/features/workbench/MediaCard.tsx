import { memo, type MouseEvent, type ReactNode } from 'react'
import { Check, CornerUpLeft, Download, Eye, FolderOpen, Image as ImageIcon, Info, Loader2, Pause, Play, RotateCw, Shield, Timer, Trash2, X, type LucideIcon } from 'lucide-react'
import { Button, Chip, IconButton, Progress, Tooltip } from '@/components/ui'
import { SOURCE_ICON } from '@/components/Sidebar'
import { formatBytes, formatClock, formatEta, formatSpeed } from '@/lib/format'
import { useI18n } from '@/lib/i18n'
import { PlatformGlyph, SOURCE_KIND_LABEL, platformDisplayName } from '@/lib/platforms'
import { maskPrivacySource, maskPrivacyTitle } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { filePath, useAppStore, useQueuePosition, useTaskFor } from '@/store'
import type { DownloadTask, MediaItem } from '@/types'

export function resLabel(m: MediaItem) {
  if (m.mediaKind === 'image') {
    return m.width > 0 && m.height > 0 ? `${m.width}×${m.height}` : '原图'
  }
  const base = m.height >= 2160 ? '4K' : m.height >= 1440 ? '2K' : `${m.height}p`
  return m.fps >= 50 ? `${base}${m.fps}` : base
}

const cardLightRaf = new WeakMap<HTMLElement, { raf: number; clientX: number; clientY: number }>()

function canUseCardLight(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false
  return (
    window.matchMedia('(hover: hover) and (pointer: fine)').matches &&
    window.matchMedia('(prefers-reduced-motion: no-preference)').matches &&
    !window.matchMedia('(prefers-reduced-transparency: reduce)').matches
  )
}

const stop = (fn: () => void) => (e: MouseEvent) => {
  e.stopPropagation()
  fn()
}

export const MediaCard = memo(function MediaCard({
  media,
  selectMode,
  batchChecked,
  onToggleBatch,
  onContextMenu,
}: {
  media: MediaItem
  selectMode?: boolean
  batchChecked?: boolean
  onToggleBatch?: (id: string) => void
  onContextMenu?: (e: MouseEvent, media: MediaItem) => void
}) {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const task = useTaskFor(media.id)
  const selected = s.selectedId === media.id
  const fresh = s.fresh.includes(media.id)
  const SrcIcon = SOURCE_ICON[media.source.kind]
  const isImage = media.mediaKind === 'image'
  const rawSourceName =
    media.platform === 'telegram'
      ? media.source.kind === 'saved'
        ? isZh
          ? '我的收藏夹'
          : 'Saved Messages'
        : media.source.handle
      : media.source.name

  return (
    <article
      onClick={() => {
        if (selectMode && onToggleBatch) onToggleBatch(media.id)
        else {
          s.select(media.id)
          if (s.isMobileLayout) s.setMobileInspectorOpen(true)
        }
      }}
      onContextMenu={(e) => {
        if (!onContextMenu) return
        e.preventDefault()
        e.stopPropagation()
        s.select(media.id)
        onContextMenu(e, media)
      }}
      onDoubleClick={() => !selectMode && s.playMedia(media)}
      onPointerMove={(e) => {
        if (!canUseCardLight()) return
        const el = e.currentTarget
        const existing = cardLightRaf.get(el)
        if (existing) {
          existing.clientX = e.clientX
          existing.clientY = e.clientY
          return
        }
        const entry = { raf: 0, clientX: e.clientX, clientY: e.clientY }
        entry.raf = window.requestAnimationFrame(() => {
          cardLightRaf.delete(el)
          const r = el.getBoundingClientRect()
          el.style.setProperty('--light-x', `${Math.round(entry.clientX - r.left)}px`)
          el.style.setProperty('--light-y', `${Math.round(entry.clientY - r.top)}px`)
          el.setAttribute('data-card-lit', '')
        })
        cardLightRaf.set(el, entry)
      }}
      onPointerLeave={(e) => {
        const el = e.currentTarget
        const existing = cardLightRaf.get(el)
        if (existing) {
          window.cancelAnimationFrame(existing.raf)
          cardLightRaf.delete(el)
        }
        el.removeAttribute('data-card-lit')
      }}
      className={cn(
        'group relative flex flex-col overflow-hidden rounded-2xl border bg-surface tp-card-shadow [content-visibility:auto] [contain-intrinsic-size:280px] transition-[border-color,box-shadow,background-color] duration-200',
        batchChecked || selected
          ? 'border-fg/80 shadow-[0_0_0_1px_var(--color-fg),var(--tp-card-shadow)]'
          : 'border-line hover:border-line-strong hover:bg-raised',
        fresh && 'animate-pop-in',
      )}
    >
      <span className="ql-card-light" aria-hidden />
      <div className="relative aspect-video overflow-hidden bg-black">
        <img
          src={media.thumb}
          alt=""
          loading="lazy"
          decoding="async"
          draggable={false}
          className={cn(
            'h-full w-full object-cover transition-[transform,filter] duration-200 ease-out group-hover:scale-[1.03]',
            media.selfDestruct && 'scale-110 blur-lg brightness-75 group-hover:scale-110',
            s.privacyMode && 'scale-110 blur-xl brightness-90',
            !media.selfDestruct && s.privacyMode && s.privacyHoverPeek && 'group-hover:scale-100 group-hover:blur-none group-hover:brightness-100',
          )}
        />
        <div className="pointer-events-none absolute inset-0 bg-[linear-gradient(180deg,rgb(0_0_0/0.4)_0%,transparent_32%,transparent_56%,rgb(0_0_0/0.72)_100%)]" />

        <div className="absolute top-2 left-2 flex items-center gap-1">
          {selectMode && (
            <span
              className={cn(
                'flex h-5 w-5 items-center justify-center rounded-md border',
                batchChecked ? 'border-fg bg-[var(--color-accent-btn)] text-[var(--color-accent-ink)]' : 'border-white/35 bg-black/75',
              )}
            >
              {batchChecked && <Check size={12} strokeWidth={2.8} />}
            </span>
          )}
          <span className="flex h-5 items-center gap-1 rounded-md bg-black/75 pr-1.5 pl-0.5 text-[10.5px] font-medium text-white/90">
            <PlatformGlyph id={media.platform} size={15} />
            {media.platform === 'telegram'
              ? locale.startsWith('zh')
                ? SOURCE_KIND_LABEL[media.source.kind]
                : 'Telegram'
              : platformDisplayName(media.platform, locale)}
          </span>
          {fresh && (
            <Chip tone="solid" size="xs">
              {t('card.newBadge')}
            </Chip>
          )}
        </div>
        <div className="absolute top-2 right-2 flex gap-1">
          {media.protected && (
            <Tooltip label={isZh ? '已开启禁止转发 · 不影响下载' : 'Forward-restricted · Download supported'}>
              <span className="flex h-5 w-5 items-center justify-center rounded-md bg-black/75 text-guard">
                <Shield size={11} strokeWidth={2.4} />
              </span>
            </Tooltip>
          )}
          {media.selfDestruct && (
            <Tooltip label={isZh ? '限时视频（阅后即焚）· 仍可下载' : 'Self-destructing video · Download supported'}>
              <span className="flex h-5 w-5 items-center justify-center rounded-md bg-black/75 text-guard">
                <Timer size={11} strokeWidth={2.4} />
              </span>
            </Tooltip>
          )}
        </div>
        <span className="absolute bottom-2 left-2 rounded-[4px] bg-white/90 px-1 text-[10px] leading-4 font-bold text-black/85">{resLabel(media)}</span>
        {isImage ? (
          <span className="absolute right-2 bottom-2 flex items-center gap-1 rounded-[4px] bg-black/75 px-1.5 font-mono text-[10.5px] leading-[18px] text-white/90">
            <ImageIcon size={10} />
            IMG
          </span>
        ) : (
          <span className="absolute right-2 bottom-2 rounded-[4px] bg-black/75 px-1.5 font-mono text-[11px] leading-[18px] text-white/90">
            {formatClock(media.duration)}
          </span>
        )}

        {media.selfDestruct && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center transition-opacity group-hover:opacity-0 group-focus-within:opacity-0">
            <span className="flex items-center gap-1.5 rounded-full bg-black/75 px-2.5 py-1 text-micro text-white/85">
              <Timer size={12} />
              {isZh ? '限时视频 · 预览已模糊' : 'Timed video · Blurred'}
            </span>
          </div>
        )}
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center gap-2 opacity-0 transition-opacity duration-200 group-hover:opacity-100 group-focus-within:opacity-100">
          <HoverAction
            icon={isImage ? Eye : Play}
            label={
              isImage
                ? isZh
                  ? '查看大图预览'
                  : 'Preview Image'
                : s.settings.default_play_mode === 'external'
                  ? isZh
                    ? '外部播放器边下边播'
                    : 'Stream in External Player'
                  : isZh
                    ? '程序内边下边播'
                    : 'Stream in Built-in Player'
            }
            onClick={() => s.playMedia(media, isImage ? 'internal' : undefined)}
          />
          {!s.isMobileLayout && s.workbenchScope === 'history' && (
            <HoverAction
              icon={CornerUpLeft}
              label={t('wb.promoteOne')}
              onClick={() => s.promoteHistoryToSession([media.id])}
            />
          )}
          {!s.isMobileLayout && (
            <HoverAction icon={Info} label={isZh ? '查看详情抽屉' : 'Inspect Details'} onClick={() => s.openInspector(media.id)} />
          )}
        </div>
      </div>

      <div className="flex flex-1 flex-col p-3.5 pb-3">
        <h3 className="line-clamp-2 min-h-[38px] text-body leading-[19px] font-medium text-fg">
          {maskPrivacyTitle(media.title, s.privacyMode, isImage ? 'image' : 'video')}
        </h3>
        <div className="mt-1.5 flex items-center gap-1.5 text-xs text-fg-3">
          <SrcIcon size={12} className="shrink-0" />
          <span className="truncate">{maskPrivacySource(rawSourceName, s.privacyMode)}</span>
          <span className="text-fg-4">·</span>
          <span className="shrink-0 tabular-nums">{formatBytes(media.sizeBytes)}</span>
        </div>
        <div className="mt-2.5 border-t border-line pt-2.5">
          <CardFooter media={media} task={task} />
        </div>
      </div>
    </article>
  )
})

function HoverAction({ icon: Icon, label, onClick, disabled }: { icon: LucideIcon; label: string; onClick: () => void; disabled?: boolean }) {
  return (
    <Tooltip label={label}>
      <button
        type="button"
        aria-label={label}
        disabled={disabled}
        onClick={stop(onClick)}
        onDoubleClick={(e) => e.stopPropagation()}
        className="pointer-events-auto flex h-9 w-9 items-center justify-center rounded-full bg-black/70 text-white ring-1 ring-white/20 transition-colors hover:bg-white hover:text-black hover:ring-white disabled:opacity-40 disabled:hover:bg-black/70 disabled:hover:text-white disabled:hover:ring-white/20"
      >
        <Icon size={16} />
      </button>
    </Tooltip>
  )
}

function CardFooter({ media, task }: { media: MediaItem; task?: DownloadTask }) {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const qPos = useQueuePosition(task?.status === 'queued' ? task.id : undefined)
  if (!task && (media.localPath || media.platform === 'local')) {
    const localTarget = media.localPath || filePath(media, s.downloadDir)
    const isImage = media.mediaKind === 'image'
    return (
      <div className="flex h-7 items-center justify-between gap-2">
        <span className="flex items-center gap-1.5 text-micro font-medium text-accent-fg">
          <span className="h-1.5 w-1.5 rounded-full bg-accent" />
          {isImage ? (isZh ? '本地图片' : 'Local Image') : t('card.localVideo')}
        </span>
        <div className="flex items-center gap-0.5">
          <Button size="xs" variant="subtle" icon={isImage ? Eye : Play} onClick={stop(() => s.playMedia(media, isImage ? 'internal' : undefined))}>
            {isImage ? (isZh ? '查看' : 'View') : isZh ? '播放' : 'Play'}
          </Button>
          <IconButton
            size="xs"
            icon={FolderOpen}
            label={isZh ? '打开所在文件夹' : 'Open Folder'}
            tooltipSide="left"
            onClick={stop(() => s.reveal(localTarget))}
          />
          <IconButton
            size="xs"
            icon={Trash2}
            label={t('card.remove')}
            tooltipSide="left"
            className="text-fg-3 hover:!bg-bad/12 hover:!text-bad"
            onClick={stop(() => s.removeMedia(media.id))}
          />
        </div>
      </div>
    )
  }
  if (!task) {
    return (
      <div className="flex h-7 items-center justify-between gap-1.5">
        <span className="truncate text-micro text-fg-3 tabular-nums">
          {media.platform === 'telegram' ? `DC${media.dc}` : platformDisplayName(media.platform, locale)} · {media.codec.split(' ')[0]}
        </span>
        <div className="flex shrink-0 items-center gap-0.5">
          <IconButton
            size="xs"
            icon={Trash2}
            label={t('card.remove')}
            tooltipSide="top"
            className="text-fg-3 hover:!bg-bad/12 hover:!text-bad"
            onClick={stop(() => s.removeMedia(media.id))}
          />
          <Button size="sm" variant="subtle" icon={Download} onClick={stop(() => s.enqueue(media.id))} className="hover:!bg-[var(--color-accent-btn)] hover:!text-[var(--color-accent-ink)]">
            {media.mediaKind === 'image' ? (isZh ? '保存' : 'Save') : t('card.download')}
          </Button>
        </div>
      </div>
    )
  }
  const pct = task.total ? task.received / task.total : 0
  const bar = (extra: ReactNode, action?: ReactNode) => (
    <div className="flex h-7 items-center gap-1.5">
      <div className="flex min-w-0 flex-1 flex-col justify-center gap-1.5">
        <div className="flex items-center justify-between gap-2 text-micro leading-3 tabular-nums">{extra}</div>
        <Progress value={pct} status={task.status} resumeAt={task.resumeAt} size="xs" />
      </div>
      {action}
      <IconButton
        size="xs"
        icon={Trash2}
        label={t('card.remove')}
        tooltipSide="left"
        className="text-fg-3 hover:!bg-bad/12 hover:!text-bad"
        onClick={stop(() => s.removeMedia(media.id))}
      />
    </div>
  )
  switch (task.status) {
    case 'downloading':
      return bar(
        <>
          <span className="font-semibold text-accent-fg">{Math.floor(pct * 100)}%</span>
          <span className="truncate text-fg-3">
            {task.speed > 0
              ? `${formatSpeed(task.speed)} · ${isZh ? '剩余' : 'ETA'} ${formatEta((task.total - task.received) / Math.max(task.speed, 1))}`
              : isZh
                ? '连接分片中…'
                : 'Connecting chunks…'}
          </span>
        </>,
        <IconButton size="xs" icon={Pause} label={isZh ? '暂停' : 'Pause'} onClick={stop(() => s.pause(task.id))} />,
      )
    case 'queued':
      return bar(
        <>
          <span className="flex items-center gap-1 text-fg-2">
            <Loader2 size={10} className="animate-spin text-fg-3" />
            {isZh ? '排队中' : 'Queued'}
          </span>
          <span className="text-fg-3">{isZh ? `第 ${Math.max(1, qPos)} 位` : `#${Math.max(1, qPos)}`}</span>
        </>,
        <IconButton size="xs" icon={X} label={isZh ? '取消下载' : 'Cancel'} onClick={stop(() => s.cancel(task.id))} />,
      )
    case 'paused':
      return bar(
        <>
          <span className="text-fg-2">
            {isZh ? `已暂停 · ${Math.floor(pct * 100)}%` : `Paused · ${Math.floor(pct * 100)}%`}
          </span>
          {task.interrupted && <span className="text-warn">{isZh ? '上次未完成' : 'Interrupted'}</span>}
        </>,
        <IconButton size="xs" icon={Play} label={isZh ? '继续下载（断点续传）' : 'Resume Download'} onClick={stop(() => s.resume(task.id))} />,
      )
    case 'failed':
      return (
        <div className="flex h-7 items-center justify-between gap-1.5">
          <span className="truncate text-micro text-bad">
            {isZh ? `失败 · 已保留 ${Math.floor(pct * 100)}%` : `Failed · ${Math.floor(pct * 100)}% saved`}
          </span>
          <div className="flex shrink-0 items-center gap-0.5">
            <Button size="xs" variant="subtle" icon={RotateCw} onClick={stop(() => s.resume(task.id))}>
              {isZh ? '重试' : 'Retry'}
            </Button>
            <IconButton
              size="xs"
              icon={Trash2}
              label={t('card.remove')}
              tooltipSide="left"
              className="text-fg-3 hover:!bg-bad/12 hover:!text-bad"
              onClick={stop(() => s.removeMedia(media.id))}
            />
          </div>
        </div>
      )
    case 'done':
      return (
        <div className="flex h-7 items-center justify-between gap-2">
          <span className="flex items-center gap-1.5 text-micro font-medium text-ok">
            <span className="h-1.5 w-1.5 rounded-full bg-ok" />
            {isZh ? '已下载' : 'Saved'}
          </span>
          <div className="flex items-center gap-0.5">
            <IconButton
              size="xs"
              icon={FolderOpen}
              label={isZh ? '打开所在文件夹' : 'Open Folder'}
              tooltipSide="left"
              onClick={stop(() => s.reveal(task.localPath || media.localPath || filePath(media, s.downloadDir)))}
            />
            <IconButton
              size="xs"
              icon={Trash2}
              label={t('card.remove')}
              tooltipSide="left"
              className="text-fg-3 hover:!bg-bad/12 hover:!text-bad"
              onClick={stop(() => s.removeMedia(media.id))}
            />
          </div>
        </div>
      )
  }
}
