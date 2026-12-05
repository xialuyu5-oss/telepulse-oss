import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowDownWideNarrow,
  ArrowUpDown,
  ArrowUpNarrowWide,
  Check,
  CheckSquare,
  Download,
  FolderUp,
  Loader2,
  RefreshCw,
  SearchX,
  Trash2,
  Users,
  X,
} from 'lucide-react'
import { StatusBanner } from '@/components/StatusBanner'
import { Button, Dropdown, IconButton, MenuItem, Segmented } from '@/components/ui'
import { useI18n } from '@/lib/i18n'
import { detectLinks, platformDisplayName } from '@/lib/platforms'
import { cn, isTypingTarget } from '@/lib/utils'
import { useAppStore } from '@/store'
import type { PlatformId } from '@/types'
import { EmptyState } from './EmptyState'
import { Inspector } from './Inspector'
import { LinkBar } from './LinkBar'
import { MediaCard } from './MediaCard'

type StatusFilter = 'all' | 'local' | 'todo' | 'active' | 'done'
type Sort = 'recent' | 'date' | 'size' | 'resolution' | 'duration'
type SortDir = 'desc' | 'asc'

export function Workbench() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const sortLabels: Record<Sort, string> = {
    recent: t('wb.sortRecent'),
    date: t('wb.sortDate'),
    size: t('wb.sortSize'),
    resolution: t('wb.sortResolution'),
    duration: t('wb.sortDuration'),
  }
  const [status, setStatus] = useState<StatusFilter>('all')
  const [sort, setSort] = useState<Sort>('recent')
  const [sortDir, setSortDir] = useState<SortDir>('desc')
  const [selectMode, setSelectMode] = useState(false)
  const [batchSelected, setBatchSelected] = useState<Set<string>>(() => new Set())

  const toggleBatch = useCallback((id: string) => {
    setBatchSelected((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }, [])

  // Ctrl+V anywhere in the window pastes and parses immediately when clipboard watch is on.
  const actions = useRef(s)
  actions.current = s
  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => {
      if (!actions.current.settings.clipboard_watch) return
      if (isTypingTarget(e.target) || document.querySelector('[role="dialog"]')) return
      const text = e.clipboardData?.getData('text') ?? ''
      if (!detectLinks(text).length) return
      const clean = text.split(/\s+/).filter(Boolean).join(' ')
      actions.current.setLinkText(clean)
      actions.current.parse(clean)
    }
    document.addEventListener('paste', onPaste)
    return () => document.removeEventListener('paste', onPaste)
  }, [])

  const items = useMemo(() => {
    let list = s.mediaIds.map((id) => s.mediaById[id]).filter(Boolean)
    if (s.sourceFilter === 'saved') list = list.filter((m) => m.source.kind === 'saved')
    else if (s.sourceFilter?.startsWith('platform:')) {
      const pid = s.sourceFilter.slice('platform:'.length)
      list = list.filter((m) => m.platform === pid)
    } else if (s.sourceFilter) list = list.filter((m) => m.source.handle === s.sourceFilter)
    if (status !== 'all') {
      list = list.filter((m) => {
        const t = s.taskFor(m.id)
        const isLocal = m.platform === 'local' || m.id.startsWith('local:') || (!t && !!m.localPath)
        if (status === 'local') return isLocal
        if (status === 'todo') return !t && !isLocal
        if (status === 'done') return t?.status === 'done'
        return !!t && t.status !== 'done'
      })
    }
    const dir = sortDir === 'asc' ? 1 : -1
    if (sort === 'recent') {
      if (sortDir === 'asc') list = [...list].reverse()
    } else {
      list = [...list].sort((a, b) => {
        if (sort === 'size') {
          const sa = s.fileMetaById[a.id]?.sizeBytes || a.sizeBytes
          const sb = s.fileMetaById[b.id]?.sizeBytes || b.sizeBytes
          return (sa - sb) * dir
        }
        if (sort === 'date') {
          const ta = s.taskFor(a.id)
          const tb = s.taskFor(b.id)
          const da = a.modifiedAt || s.fileMetaById[a.id]?.modifiedMs || ta?.finishedAt || ta?.createdAt || 0
          const db = b.modifiedAt || s.fileMetaById[b.id]?.modifiedMs || tb?.finishedAt || tb?.createdAt || 0
          return (da - db) * dir
        }
        if (sort === 'resolution') {
          const ra = a.width * a.height * 1000 + a.height * 10 + a.fps
          const rb = b.width * b.height * 1000 + b.height * 10 + b.fps
          return (ra - rb) * dir
        }
        return (a.duration - b.duration) * dir
      })
    }
    return list
  }, [s.mediaIds, s.mediaById, s.sourceFilter, s.fileMetaById, status, sort, sortDir, s.tasksStructureKey])

  const empty = !s.mediaIds.length && !s.parsing
  const matchedSource = s.sourceFilter
    ? s.mediaIds.map((id) => s.mediaById[id]).find((m) => m && m.source.handle === s.sourceFilter)
    : undefined
  const filterLabel =
    s.sourceFilter === 'saved'
      ? t('sidebar.saved')
      : s.sourceFilter?.startsWith('platform:')
        ? platformDisplayName(s.sourceFilter.slice('platform:'.length) as PlatformId, locale)
        : s.sourceFilter
          ? matchedSource?.source.name ?? s.sourceFilter
          : null

  return (
    <div className="flex min-w-0 flex-1 animate-fade-in">
      <main className="relative flex min-w-0 flex-1 flex-col">
        <div
          aria-hidden
          className="pointer-events-none absolute inset-x-0 top-0 h-72 bg-[radial-gradient(900px_260px_at_50%_-90px,rgb(61_142_255/0.11),transparent_70%)]"
        />
        <div className="relative px-3.5 pt-3.5 sm:px-6 sm:pt-5">
          <LinkBar />
        </div>
        {s.banner && (
          <div className="relative px-3.5 pt-3 sm:px-6">
            <StatusBanner />
          </div>
        )}

        {empty ? (
          <EmptyState />
        ) : (
          <>
            <div className="relative flex flex-wrap items-center gap-x-2 gap-y-2 px-3.5 pt-4 pb-3 sm:gap-x-3 sm:px-6 sm:pt-5">
              <h2 className="shrink-0 text-title font-semibold text-fg">{t('wb.mediaList')}</h2>
              <span className="shrink-0 text-xs text-fg-3 tabular-nums">{t('wb.videoCount', { count: items.length })}</span>
              {filterLabel && (
                <span className="flex h-6 shrink-0 items-center gap-1 rounded-md bg-accent/12 pr-1 pl-2 text-micro font-medium text-accent-fg">
                  {filterLabel}
                  <button type="button" aria-label="Clear filter" onClick={() => s.setSourceFilter(null)} className="rounded p-0.5 hover:bg-white/10">
                    <X size={11} />
                  </button>
                </span>
              )}
              <div className="ml-auto flex min-w-0 flex-wrap items-center gap-1.5 sm:gap-2">
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={s.refreshingMedia}
                  onClick={() => void s.refreshMediaList()}
                  data-refresh-media
                  title={t('wb.refreshTitle')}
                >
                  <RefreshCw size={13} className={cn(s.refreshingMedia && 'animate-spin')} />
                  {t('wb.refresh')}
                </Button>
                <Button size="sm" variant="subtle" icon={Users} onClick={s.openChatBrowser}>
                  {t('wb.sniffChats')}
                </Button>
                {!s.isMobileLayout && (
                  <Button size="sm" variant="ghost" icon={FolderUp} onClick={() => void s.importLocalVideo()}>
                    {t('wb.importVideo')}
                  </Button>
                )}
                <Button
                  size="sm"
                  variant={selectMode ? 'secondary' : 'ghost'}
                  icon={CheckSquare}
                  onClick={() => {
                    setSelectMode((m) => !m)
                    setBatchSelected(new Set())
                  }}
                >
                  {selectMode ? t('wb.batchDone') : t('wb.batch')}
                </Button>
                <Segmented
                  size="xs"
                  value={status}
                  onChange={setStatus}
                  options={[
                    { value: 'all', label: t('wb.all') },
                    { value: 'local', label: t('wb.local') },
                    { value: 'todo', label: t('wb.todo') },
                    { value: 'active', label: t('wb.active') },
                    { value: 'done', label: t('wb.done') },
                  ]}
                />
                <div className="flex items-center gap-0.5">
                  <Dropdown
                    width={168}
                    trigger={({ toggle }) => (
                      <Button size="sm" variant="ghost" icon={ArrowUpDown} onClick={toggle}>
                        {sortLabels[sort]}
                      </Button>
                    )}
                  >
                    {(close) =>
                      (Object.keys(sortLabels) as Sort[]).map((k) => (
                        <MenuItem
                          key={k}
                          active={sort === k}
                          trailing={sort === k ? <Check size={14} className="text-accent-fg" /> : undefined}
                          onClick={() => {
                            setSort(k)
                            close()
                          }}
                        >
                          {sortLabels[k]}
                        </MenuItem>
                      ))
                    }
                  </Dropdown>
                  <IconButton
                    size="xs"
                    icon={sortDir === 'desc' ? ArrowDownWideNarrow : ArrowUpNarrowWide}
                    label={sortDir === 'desc' ? '降序 / Desc' : '升序 / Asc'}
                    tooltipSide="left"
                    onClick={() => setSortDir((d) => (d === 'desc' ? 'asc' : 'desc'))}
                  />
                </div>
              </div>
            </div>
            <div className="touch-scroll relative flex-1 overflow-y-auto px-3.5 pt-1 pb-6 sm:px-6">
              <div className="grid grid-cols-[repeat(auto-fill,minmax(168px,1fr))] gap-3 sm:grid-cols-[repeat(auto-fill,minmax(200px,1fr))] sm:gap-4">
                {s.parsing && Array.from({ length: s.parsing.count }, (_, i) => <SkeletonCard key={`sk${i}`} />)}
                {items.map((m) => (
                  <MediaCard
                    key={m.id}
                    media={m}
                    selectMode={selectMode}
                    batchChecked={selectMode ? batchSelected.has(m.id) : false}
                    onToggleBatch={toggleBatch}
                  />
                ))}
              </div>
              {selectMode && items.length > 0 && (
                <div className="sticky bottom-2 z-20 mx-auto mt-4 flex max-w-[680px] flex-wrap items-center gap-2 rounded-xl border border-line-strong bg-panel px-4 py-2.5 shadow-[0_14px_40px_rgb(0_0_0/0.65)]">
                  <Button
                    size="xs"
                    variant="ghost"
                    onClick={() => {
                      if (batchSelected.size === items.length) setBatchSelected(new Set())
                      else setBatchSelected(new Set(items.map((x) => x.id)))
                    }}
                  >
                    {batchSelected.size === items.length ? '取消全选' : `全选 (${items.length})`}
                  </Button>
                  <span className="text-micro text-fg-3 tabular-nums">已选 {batchSelected.size} 项</span>
                  <span className="flex-1" />
                  <Button
                    size="xs"
                    variant="danger"
                    icon={Trash2}
                    disabled={!batchSelected.size}
                    onClick={() => {
                      s.removeManyMedia([...batchSelected])
                      setBatchSelected(new Set())
                      setSelectMode(false)
                    }}
                  >
                    移除记录
                  </Button>
                  <Button
                    size="xs"
                    variant="primary"
                    icon={Download}
                    disabled={!batchSelected.size}
                    onClick={() => {
                      for (const id of batchSelected) s.enqueue(id)
                      setBatchSelected(new Set())
                      setSelectMode(false)
                    }}
                  >
                    批量下载 ({batchSelected.size})
                  </Button>
                </div>
              )}
              {!items.length && !s.parsing && (
                <div className="flex flex-col items-center py-20 text-center">
                  <SearchX size={22} className="text-fg-4" />
                  <div className="mt-3 text-body text-fg-2">没有符合条件的视频</div>
                  <Button
                    size="sm"
                    variant="ghost"
                    className="mt-2"
                    onClick={() => {
                      setStatus('all')
                      s.setSourceFilter(null)
                    }}
                  >
                    清除筛选
                  </Button>
                </div>
              )}
            </div>
          </>
        )}
      </main>
      {!empty && <Inspector />}
    </div>
  )
}

function SkeletonCard() {
  return (
    <div className="overflow-hidden rounded-xl border border-accent/20 bg-surface animate-fade-in">
      <div className="relative aspect-video bg-white/[0.03]">
        <div className="absolute inset-0 bg-[linear-gradient(100deg,transparent_30%,rgb(255_255_255/0.07)_50%,transparent_70%)] bg-[length:200%_100%] animate-shimmer" />
        <div className="absolute inset-0 flex items-center justify-center">
          <span className="flex items-center gap-2 rounded-full bg-black/40 px-3 py-1 text-micro text-fg-2">
            <Loader2 size={12} className="animate-spin text-accent-fg" />
            正在获取媒体信息
          </span>
        </div>
      </div>
      <div className="space-y-2 p-3">
        <div className="h-3.5 w-4/5 rounded bg-white/[0.06]" />
        <div className="h-3.5 w-3/5 rounded bg-white/[0.05]" />
        <div className="h-3 w-2/5 rounded bg-white/[0.04]" />
        <div className="mt-3 h-7 rounded-md bg-white/[0.035]" />
      </div>
    </div>
  )
}
