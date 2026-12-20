import { memo, useEffect, useMemo, useState } from 'react'
import { CornerUpLeft, FolderOpen, History, LayoutGrid, Search, Trash2, X } from 'lucide-react'
import { BottomSheet, Button, Chip, GlassDrawer, IconButton, TextInput, useDrawerPresence } from '@/components/ui'
import { formatBytes, formatClock } from '@/lib/format'
import { useI18n } from '@/lib/i18n'
import {
  PlatformGlyph,
  isDomesticExternalPlatform,
  isOverseasExternalPlatform,
  platformDisplayName,
} from '@/lib/platforms'
import { maskPrivacySource, maskPrivacyTitle } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { filePath, useAppStore, useTasks } from '@/store'
import type { DownloadTask, MediaItem } from '@/types'

type HistoryFilter = 'all' | 'domestic' | 'overseas' | 'done'
const PAGE_SIZE = 80

function hasLocalFile(task: DownloadTask | undefined, m: MediaItem): boolean {
  if (task) return task.status === 'done'
  return Boolean(m.localPath || m.platform === 'local')
}

function resolveLocalPath(m: MediaItem, task: DownloadTask | undefined, downloadDir: string): string {
  if (task) return task.status === 'done' ? task.localPath || m.localPath || filePath(m, downloadDir) : ''
  if (m.localPath || m.platform === 'local') return m.localPath || filePath(m, downloadDir)
  return ''
}

export const HistoryDrawer = memo(function HistoryDrawer() {
  const { historyDrawerOpen } = useAppStore()
  const present = useDrawerPresence(historyDrawerOpen)
  if (!present) return null
  return <HistoryDrawerBody />
})

function HistoryDrawerBody() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const tasks = useTasks()
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState<HistoryFilter>('all')
  const [limit, setLimit] = useState(PAGE_SIZE)
  const [expanded, setExpanded] = useState(false)
  const hasFilters = !!query.trim() || filter !== 'all'

  useEffect(() => {
    setLimit(PAGE_SIZE)
  }, [query, filter, s.privacyMode])

  useEffect(() => {
    if (s.privacyMode) setQuery('')
  }, [s.privacyMode])

  const taskByMedia = useMemo(() => {
    const map = new Map<string, DownloadTask>()
    for (const tk of tasks) map.set(tk.mediaId, tk)
    return map
  }, [tasks])

  const counts = useMemo(() => {
    let domestic = 0
    let overseas = 0
    let done = 0
    for (const id of s.historyMediaIds) {
      const m = s.mediaById[id]
      if (!m) continue
      if (isDomesticExternalPlatform(m.platform)) domestic += 1
      if (isOverseasExternalPlatform(m.platform)) overseas += 1
      if (hasLocalFile(taskByMedia.get(id), m)) done += 1
    }
    return { all: s.historyMediaIds.length, domestic, overseas, done }
  }, [s.historyMediaIds, s.mediaById, taskByMedia])

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase()
    return s.historyMediaIds
      .map((id) => s.mediaById[id])
      .filter((m): m is MediaItem => {
        if (!m) return false
        if (filter === 'domestic' && !isDomesticExternalPlatform(m.platform)) return false
        if (filter === 'overseas' && !isOverseasExternalPlatform(m.platform)) return false
        if (filter === 'done' && !hasLocalFile(taskByMedia.get(m.id), m)) return false
        if (!q) return true
        if (s.privacyMode) {
          return m.platform.toLowerCase().includes(q) || platformDisplayName(m.platform, locale).toLowerCase().includes(q)
        }
        return (
          m.title.toLowerCase().includes(q) ||
          m.source.name.toLowerCase().includes(q) ||
          m.source.handle.toLowerCase().includes(q) ||
          m.platform.toLowerCase().includes(q) ||
          platformDisplayName(m.platform, locale).toLowerCase().includes(q)
        )
      })
  }, [s.historyMediaIds, s.mediaById, s.privacyMode, filter, query, taskByMedia, locale])

  const filterOptions: { value: HistoryFilter; label: string; count: number }[] = [
    { value: 'all', label: t('history.filterAll'), count: counts.all },
    { value: 'domestic', label: t('history.filterDomestic'), count: counts.domestic },
    { value: 'overseas', label: t('sidebar.overseasPlatforms'), count: counts.overseas },
    { value: 'done', label: t('history.filterDone'), count: counts.done },
  ]

  const expandGrid = () => {
    // Keep the drawer mounted when the grid needs its local query and filters.
    if (hasFilters || expanded) {
      setExpanded(!expanded)
      return
    }
    s.setHistoryDrawerOpen(false)
    s.setWorkbenchScope('history')
    s.navigate('workbench')
  }
  const gridLabel = expanded ? t('wb.historyDrawerBtn') : t('history.expandGrid')

  const inner = (
    <div className="flex min-h-0 flex-1 flex-col select-none">
      <div className="flex shrink-0 items-center gap-2 border-b border-[var(--tp-glass-border)] px-5 py-3.5">
        <div className="min-w-0 flex-1">
          <div className="tp-eyebrow text-fg-3">ARCHIVE · QUICK RECALL</div>
          <div className="mt-0.5 flex items-center gap-2">
            <h2 className="text-title font-semibold text-fg">{t('history.drawerTitle')}</h2>
            {!s.privacyMode && <Chip tone="accent" className="tp-readout">{counts.all}</Chip>}
          </div>
        </div>
        <Button size="xs" variant="ghost" onClick={expandGrid}>
          {gridLabel}
        </Button>
        <IconButton icon={X} label="关闭历史抽屉" size="sm" onClick={() => s.setHistoryDrawerOpen(false)} />
      </div>

      <div className="shrink-0 space-y-2.5 border-b border-[var(--tp-glass-border)] px-4 py-3">
        <TextInput
          leading={<Search size={14} className="text-fg-3" />}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t('history.searchPlaceholder')}
          wrapperClassName="w-full"
        />
        <div className="flex flex-wrap items-center gap-1.5">
          {filterOptions.map((opt) => {
            const active = filter === opt.value
            return (
              <button
                key={opt.value}
                type="button"
                aria-pressed={active}
                onClick={() => setFilter(opt.value)}
                className={cn(
                  'inline-flex h-6 items-center gap-1 rounded-md px-2 text-micro font-medium whitespace-nowrap transition-colors',
                  active
                    ? 'bg-[var(--color-accent-btn)] text-[var(--color-accent-ink)]'
                    : opt.value === 'domestic'
                      ? 'bg-ok/12 text-ok hover:bg-ok/18'
                      : opt.value === 'overseas'
                        ? 'bg-accent/14 text-accent-fg hover:bg-accent/20'
                        : 'bg-tint-2 text-fg-2 hover:text-fg',
                )}
              >
                <span>{opt.label}</span>
                {!s.privacyMode && <span className="tp-readout text-[10px] opacity-80">{opt.count}</span>}
              </button>
            )
          })}
        </div>
      </div>

      <div className={cn(
        'touch-scroll min-h-0 flex-1 overflow-y-auto p-4',
        expanded && filtered.length
          ? 'grid grid-cols-[repeat(auto-fit,minmax(min(100%,380px),1fr))] content-start gap-2.5'
          : 'space-y-2.5',
      )}>
        {s.historyMediaIds.length === 0 ? (
          <div className="flex h-full min-h-[220px] flex-col items-center justify-center gap-2 px-6 text-center">
            <History size={24} className="text-fg-4" />
            <div className="text-body font-medium text-fg-2">{t('wb.historyEmptyTitle')}</div>
            <p className="max-w-[260px] text-micro text-fg-3">{t('wb.historyEmptyDesc')}</p>
          </div>
        ) : filtered.length === 0 ? (
          <div className="flex h-full min-h-[180px] flex-col items-center justify-center gap-2 text-center">
            <Search size={20} className="text-fg-4" />
            <div className="text-body text-fg-2">{t('history.noMatches')}</div>
            <Button
              size="xs"
              variant="ghost"
              onClick={() => {
                setQuery('')
                setFilter('all')
              }}
            >
              {t('wb.all')}
            </Button>
          </div>
        ) : (
          filtered.slice(0, limit).map((m) => {
            const task = taskByMedia.get(m.id)
            const isImg = m.mediaKind === 'image'
            const localTarget = resolveLocalPath(m, task, s.downloadDir)
            const title = maskPrivacyTitle(m.title, s.privacyMode, isImg ? 'image' : 'video')
            const sourceName = maskPrivacySource(m.source.name, s.privacyMode)
            const sizeBytes = s.fileMetaById[m.id]?.sizeBytes || m.sizeBytes
            return (
              <div
                key={m.id}
                className="group flex items-center gap-3 rounded-xl border border-transparent bg-[var(--tp-glass-row)] p-2.5 transition-colors hover:border-[var(--tp-glass-border)] hover:bg-[var(--tp-glass-row-hover)]"
              >
                <div className="relative aspect-video w-20 shrink-0 overflow-hidden rounded-lg bg-black">
                  {m.thumb ? (
                    <img
                      src={m.thumb}
                      alt=""
                      loading="lazy"
                      decoding="async"
                      draggable={false}
                      className={cn(
                        'h-full w-full object-cover transition-[transform,filter] duration-200',
                        m.selfDestruct && 'scale-110 blur-lg brightness-75',
                        s.privacyMode && 'scale-110 blur-xl brightness-75',
                        !m.selfDestruct && s.privacyMode && s.privacyHoverPeek && 'group-hover:scale-100 group-hover:blur-none group-hover:brightness-100',
                      )}
                    />
                  ) : (
                    <div className="flex h-full w-full items-center justify-center bg-tint-2">
                      <PlatformGlyph id={m.platform} size={18} />
                    </div>
                  )}
                  {!isImg && m.duration > 0 && (
                    <span className="absolute right-1 bottom-1 rounded bg-black/75 px-1 font-mono text-[9px] leading-3.5 text-white/90 tabular-nums">
                      {formatClock(m.duration)}
                    </span>
                  )}
                </div>

                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5 text-[10.5px] text-fg-3">
                    <PlatformGlyph id={m.platform} size={12} className="shrink-0" />
                    <span className="truncate">{platformDisplayName(m.platform, locale)}</span>
                    <span>·</span>
                    <span className="truncate">{sourceName}</span>
                  </div>
                  <div className="mt-0.5 truncate text-xs font-medium text-fg" title={title}>
                    {title}
                  </div>
                  <div className="mt-0.5 flex items-center gap-1.5 font-mono text-[10px] text-fg-3 tabular-nums">
                    {m.height > 0 && <span>{m.height >= 2160 ? '4K' : `${m.height}p`}</span>}
                    {sizeBytes > 0 && (
                      <>
                        {m.height > 0 && <span>·</span>}
                        <span>{formatBytes(sizeBytes)}</span>
                      </>
                    )}
                    {localTarget && (
                      <>
                        <span>·</span>
                        <span className="text-ok">{t('wb.done')}</span>
                      </>
                    )}
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-1">
                  <Button
                    size="xs"
                    variant="secondary"
                    icon={CornerUpLeft}
                    onClick={() => s.promoteHistoryToSession([m.id], { focus: true, closeDrawer: false })}
                  >
                    {t('history.bringIn')}
                  </Button>
                  {localTarget && (
                    <IconButton
                      size="xs"
                      icon={FolderOpen}
                      label={t('inspector.openFolder')}
                      onClick={() => s.reveal(localTarget)}
                    />
                  )}
                  <IconButton
                    size="xs"
                    icon={Trash2}
                    label={t('card.remove')}
                    onClick={() => s.removeMedia(m.id)}
                  />
                </div>
              </div>
            )
          })
        )}
        {filtered.length > limit && (
          <Button variant="ghost" className="col-span-full w-full" onClick={() => setLimit((n) => n + PAGE_SIZE)}>
            {locale.startsWith('zh') ? '加载更多' : 'Load more'}
          </Button>
        )}
      </div>

      <div className="flex shrink-0 items-center gap-2 border-t border-[var(--tp-glass-border)] p-4">
        <Button
          variant="ghost"
          size="md"
          icon={Trash2}
          disabled={s.historyMediaIds.length === 0}
          onClick={s.clearHistoryArchive}
        >
          {t('wb.clearHistoryBtn')}
        </Button>
        <Button variant="primary" size="md" icon={expanded ? History : LayoutGrid} className="flex-1" onClick={expandGrid}>
          {hasFilters || expanded ? gridLabel : t('history.expandWorkbench')}
        </Button>
      </div>
    </div>
  )

  if (s.isMobileLayout) {
    return (
      <BottomSheet
        open={s.historyDrawerOpen}
        onClose={() => s.setHistoryDrawerOpen(false)}
        title={s.privacyMode ? t('history.drawerTitle') : `${t('history.drawerTitle')} (${counts.all})`}
        className={expanded ? 'h-dvh max-h-dvh' : undefined}
      >
        {inner}
      </BottomSheet>
    )
  }

  return (
    <GlassDrawer
      open={s.historyDrawerOpen}
      onClose={() => s.setHistoryDrawerOpen(false)}
      width={408}
      ariaLabel={t('history.drawerTitle')}
      className={cn('select-none', expanded && '!w-full')}
    >
      {inner}
    </GlassDrawer>
  )
}
