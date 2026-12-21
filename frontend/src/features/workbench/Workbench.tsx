import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from 'react'
import { createPortal } from 'react-dom'
import {
  Archive,
  ArrowDownWideNarrow,
  ArrowUpDown,
  ArrowUpNarrowWide,
  Check,
  CheckSquare,
  CornerUpLeft,
  Download,
  Eye,
  FolderOpen,
  FolderUp,
  History,
  Link2,
  Loader2,
  PanelRight,
  Pause,
  Play,
  RefreshCw,
  RotateCw,
  SearchX,
  Trash2,
  Users,
  X,
} from 'lucide-react'
import { StatusBanner } from '@/components/StatusBanner'
import { Button, Dropdown, IconButton, MenuItem, Segmented } from '@/components/ui'
import { useI18n } from '@/lib/i18n'
import {
  detectLinks,
  isDomesticExternalPlatform,
  isOverseasExternalPlatform,
  PlatformGlyph,
  platformDisplayName,
} from '@/lib/platforms'
import { maskPrivacySource, maskPrivacyTitle } from '@/lib/privacy'
import { cn, copyText, isTypingTarget } from '@/lib/utils'
import { filePath, useAppStore, useTasks } from '@/store'
import type { MediaItem, PlatformId, ResolvedBatch } from '@/types'
import { EmptyState } from './EmptyState'
import { Inspector } from './Inspector'
import { LinkBar } from './LinkBar'
import { VirtualMediaGrid } from './VirtualMediaGrid'

type StatusFilter = 'all' | 'video' | 'image' | 'local' | 'todo' | 'active' | 'done'
type Sort = 'recent' | 'date' | 'size' | 'resolution' | 'duration'
type SortDir = 'desc' | 'asc'

export function Workbench() {
  const s = useAppStore()
  const { locale, rtl, t } = useI18n()
  const tasks = useTasks()
  const sessionTab = useRef<HTMLButtonElement>(null)
  const historyTab = useRef<HTMLButtonElement>(null)
  const inHistory = s.workbenchScope === 'history'
  const privateHistory = inHistory && s.privacyMode
  const showHistoryCounts = inHistory && !s.privacyMode
  const activeScopeIds = inHistory ? s.historyMediaIds : s.currentMediaIds
  const activeScopeSet = useMemo(() => new Set(activeScopeIds), [activeScopeIds])
  const resumableInterruptedIds = useMemo(() => {
    if (!showHistoryCounts) return []
    const unfinished = new Set<string>()
    for (const tk of tasks) {
      if (activeScopeSet.has(tk.mediaId) && (tk.interrupted || tk.status === 'paused' || tk.status === 'failed')) {
        unfinished.add(tk.mediaId)
      }
    }
    return activeScopeIds.filter((id) => unfinished.has(id))
  }, [tasks, showHistoryCounts, activeScopeSet, activeScopeIds])
  const resumableInterruptedCount = resumableInterruptedIds.length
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
  const [cardCtxMenu, setCardCtxMenu] = useState<{ mediaId: string; x: number; y: number } | null>(null)
  const [scrollEl, setScrollEl] = useState<HTMLDivElement | null>(null)

  useEffect(() => {
    const clearSelection = () => {
      setSelectMode(false)
      setBatchSelected(new Set())
      setCardCtxMenu(null)
    }
    clearSelection()
    window.addEventListener('telepulse:boss-hide', clearSelection)
    return () => window.removeEventListener('telepulse:boss-hide', clearSelection)
  }, [s.workbenchScope])

  const toggleBatch = useCallback((id: string) => {
    setBatchSelected((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }, [])

  const openCardContextMenu = useCallback((e: ReactMouseEvent, m: MediaItem) => {
    setCardCtxMenu({ mediaId: m.id, x: e.clientX, y: e.clientY })
  }, [])

  // Ctrl+V pastes & parses; Delete removes selected video(s) when not typing or inside a modal.
  const actions = useRef(s)
  actions.current = s
  const selectStateRef = useRef({ selectMode, batchSelected, cardCtxMenu })
  selectStateRef.current = { selectMode, batchSelected, cardCtxMenu }
  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => {
      if (!actions.current.settings.clipboard_watch) return
      if (
        actions.current.mobileInspectorOpen ||
        isTypingTarget(e.target) ||
        document.querySelector('[role="dialog"]') ||
        (e.target as HTMLElement | null)?.closest?.('[data-floating-panel], [data-shortcut-isolated]')
      ) {
        return
      }
      const text = e.clipboardData?.getData('text') ?? ''
      const allowed = detectLinks(text).filter((l) => l.supported)
      if (!allowed.length) return
      const clean = allowed.map((l) => l.url).join(' ')
      actions.current.setLinkText(clean)
      actions.current.parse(clean)
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Delete') return
      if (
        actions.current.mobileInspectorOpen ||
        isTypingTarget(e.target) ||
        document.querySelector('[role="dialog"]') ||
        (e.target as HTMLElement | null)?.closest?.('[data-floating-panel], [data-shortcut-isolated]')
      ) {
        return
      }
      const selState = selectStateRef.current
      if (selState.cardCtxMenu) {
        const ctxId = selState.cardCtxMenu.mediaId
        e.preventDefault()
        if (selState.selectMode && selState.batchSelected.has(ctxId) && selState.batchSelected.size > 0) {
          const targets = [...selState.batchSelected].filter((id) => visibleIdsRef.current.has(id))
          if (targets.length > 0) actions.current.removeManyMedia(targets)
          setBatchSelected(new Set())
          setSelectMode(false)
        } else if (visibleIdsRef.current.has(ctxId) && actions.current.mediaById[ctxId]) {
          actions.current.removeMedia(ctxId)
        }
        setCardCtxMenu(null)
        return
      }
      if (selState.selectMode) {
        const targets = [...selState.batchSelected].filter((id) => visibleIdsRef.current.has(id))
        if (targets.length > 0) {
          e.preventDefault()
          actions.current.removeManyMedia(targets)
          setBatchSelected(new Set())
          setSelectMode(false)
          setCardCtxMenu(null)
        }
        return
      }
      if (
        actions.current.selectedId &&
        visibleIdsRef.current.has(actions.current.selectedId) &&
        actions.current.mediaById[actions.current.selectedId]
      ) {
        e.preventDefault()
        actions.current.removeMedia(actions.current.selectedId)
        setCardCtxMenu(null)
      }
    }
    document.addEventListener('paste', onPaste)
    window.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('paste', onPaste)
      window.removeEventListener('keydown', onKeyDown)
    }
  }, [])

  const matchesSourceFilter = useCallback(
    (m: MediaItem, sf: string | null) => {
      if (!sf) return true
      if (sf === 'saved') return m.source.kind === 'saved'
      if (sf === 'region:domestic') return isDomesticExternalPlatform(m.platform)
      if (sf === 'region:overseas') return isOverseasExternalPlatform(m.platform)
      if (sf.startsWith('platform:')) return m.platform === sf.slice('platform:'.length)
      return m.source.handle === sf
    },
    [],
  )

  const activeFilterBatch = useMemo(() => {
    if (!s.batchFilterId) return null
    const b = s.getBatchById(s.batchFilterId)
    if (!b) return null
    const scoped = b.mediaIds.filter((id) => activeScopeSet.has(id))
    return scoped.length >= 2 ? { ...b, mediaIds: scoped } : null
  }, [s.batchFilterId, activeScopeSet, s.mediaById])

  const shownBatch = useMemo(() => {
    if (activeFilterBatch) return activeFilterBatch
    if (!s.latestBatch) return null
    const scoped = s.latestBatch.mediaIds.filter((id) => activeScopeSet.has(id))
    return scoped.length >= 2 ? { ...s.latestBatch, mediaIds: scoped } : null
  }, [activeFilterBatch, s.latestBatch, activeScopeSet])

  const items = useMemo(() => {
    let list = activeScopeIds.map((id) => s.mediaById[id]).filter(Boolean)
    if (activeFilterBatch) {
      const allow = new Set(activeFilterBatch.mediaIds)
      list = list.filter((m) => allow.has(m.id))
    }
    if (s.sourceFilter) list = list.filter((m) => matchesSourceFilter(m, s.sourceFilter))
    if (status !== 'all') {
      list = list.filter((m) => {
        if (status === 'image') return m.mediaKind === 'image'
        if (status === 'video') return m.mediaKind !== 'image'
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
  }, [activeScopeIds, s.mediaById, s.sourceFilter, activeFilterBatch, s.fileMetaById, status, sort, sortDir, s.tasksStructureKey, matchesSourceFilter])

  const offerHistorySearch = !inHistory && !!s.sourceFilter

  const visibleIdSet = useMemo(() => new Set(items.map((x) => x.id)), [items])
  const visibleIdsRef = useRef<Set<string>>(visibleIdSet)
  visibleIdsRef.current = visibleIdSet
  useEffect(() => {
    setBatchSelected((prev) => {
      if (prev.size === 0) return prev
      let changed = false
      const next = new Set<string>()
      for (const id of prev) {
        if (visibleIdSet.has(id)) next.add(id)
        else changed = true
      }
      return changed ? next : prev
    })
  }, [visibleIdSet])

  const isScopeEmpty = !activeScopeIds.length && !s.parsing
  const empty = isScopeEmpty
  const matchedSource = s.sourceFilter
    ? activeScopeIds.map((id) => s.mediaById[id]).find((m) => m && m.source.handle === s.sourceFilter)
    : undefined
  const filterLabel =
    s.sourceFilter === 'saved'
      ? t('sidebar.saved')
      : s.sourceFilter === 'region:domestic'
        ? t('sidebar.domesticPlatforms')
        : s.sourceFilter === 'region:overseas'
          ? t('sidebar.overseasPlatforms')
          : s.sourceFilter?.startsWith('platform:')
            ? platformDisplayName(s.sourceFilter.slice('platform:'.length) as PlatformId, locale)
            : s.sourceFilter
              ? matchedSource
                ? maskPrivacySource(matchedSource.source.name, s.privacyMode)
                : s.privacyMode || s.workbenchScope === 'session'
                  ? '已隐藏来源'
                  : s.sourceFilter
              : null

  return (
    <div className="flex min-w-0 flex-1 animate-fade-in">
      <main className="relative flex min-w-0 flex-1 flex-col">
        <div
          aria-hidden
          className="pointer-events-none absolute inset-x-0 top-0 h-80"
          style={{ background: 'var(--tp-stage-sheen)' }}
        />
        <div className="relative px-3.5 pt-4 sm:px-7 sm:pt-6">
          <LinkBar />
        </div>
        {s.banner && (
          <div className="relative px-3.5 pt-3 sm:px-7">
            <StatusBanner />
          </div>
        )}

        <div className="relative flex flex-wrap items-center gap-2 px-3.5 pt-3.5 sm:px-7 sm:pt-4">
          <div
            role="tablist"
            aria-label="工作台视图切换"
            onKeyDown={(e) => {
              if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) return
              e.preventDefault()
              const toHistory = e.key === 'End' || (e.key !== 'Home' && e.target === sessionTab.current)
              s.setWorkbenchScope(toHistory ? 'history' : 'session')
              const target = toHistory ? historyTab : sessionTab
              target.current?.focus()
            }}
            className="relative inline-grid grid-cols-2 items-center rounded-[11px] border border-line bg-panel/85 p-1"
          >
            <span
              aria-hidden
              className="pointer-events-none absolute inset-y-1 start-1 w-[calc(50%-4px)] rounded-[8px] bg-[var(--color-accent-btn)] shadow-[inset_0_1px_0_rgb(255_255_255/0.22),0_2px_8px_-2px_rgb(0_0_0/0.2)] transition-transform duration-300 ease-[var(--ql-ease)]"
              style={{ transform: inHistory ? (rtl ? 'translateX(-100%)' : 'translateX(100%)') : 'translateX(0%)' }}
            />
            <button
              type="button"
              role="tab"
              ref={sessionTab}
              aria-selected={!inHistory}
              tabIndex={inHistory ? -1 : 0}
              onClick={() => s.setWorkbenchScope('session')}
              className={cn(
                'relative z-10 inline-flex h-7 items-center justify-center gap-1.5 rounded-[8px] px-3 text-xs font-medium whitespace-nowrap transition-colors',
                s.workbenchScope === 'session'
                  ? 'text-[var(--color-accent-ink)]'
                  : 'text-fg-2 hover:text-fg',
              )}
            >
              <span>{t('wb.tabSession')}</span>
              <span className="tp-readout text-[10.5px] opacity-80">{s.currentMediaIds.length}</span>
            </button>
            <button
              type="button"
              role="tab"
              ref={historyTab}
              aria-selected={inHistory}
              tabIndex={inHistory ? 0 : -1}
              onClick={() => s.setWorkbenchScope('history')}
              className={cn(
                'relative z-10 inline-flex h-7 items-center justify-center gap-1.5 rounded-[8px] px-3 text-xs font-medium whitespace-nowrap transition-colors',
                s.workbenchScope === 'history'
                  ? 'text-[var(--color-accent-ink)]'
                  : 'text-fg-2 hover:text-fg',
              )}
            >
              <span>{t('wb.tabHistory')}</span>
              {showHistoryCounts && (
                <span className="tp-readout text-[10.5px] opacity-80">{activeScopeIds.length}</span>
              )}
            </button>
          </div>

          {isScopeEmpty && filterLabel && (
            <span className="flex h-6 shrink-0 items-center gap-1 rounded-md bg-accent/12 pr-1 pl-2 text-micro font-medium text-accent-fg">
              {filterLabel}
              <button type="button" aria-label="Clear filter" onClick={() => s.setSourceFilter(null)} className="rounded p-0.5 hover:bg-tint-2">
                <X size={11} />
              </button>
            </span>
          )}

          {isScopeEmpty && offerHistorySearch && (
            <Button size="xs" variant="secondary" icon={History} onClick={() => s.setWorkbenchScope('history')}>
              {t('wb.viewInHistory')}
            </Button>
          )}

          {resumableInterruptedCount > 0 && (
            <button
              type="button"
              onClick={() => {
                setStatus('all')
                s.setSourceFilter(null)
                s.promoteHistoryToSession(resumableInterruptedIds)
              }}
              className="group inline-flex h-7 items-center gap-2 rounded-lg border border-warn/30 bg-warn/10 px-2.5 text-micro text-warn transition-colors hover:border-warn/50 hover:bg-warn/16"
            >
              <span>{t('wb.resumeHint', { count: resumableInterruptedCount })}</span>
              <span className="inline-flex items-center gap-1 font-semibold underline-offset-2 group-hover:underline">
                <CornerUpLeft size={12} />
                {t('wb.migrateUnfinishedBtn')}
              </span>
            </button>
          )}

          <div className="ms-auto flex flex-wrap items-center gap-1.5">
            {!inHistory && s.currentMediaIds.length > 0 && (
              <Button size="xs" variant="ghost" icon={Archive} onClick={() => s.archiveSessionToHistory()}>
                {t('wb.archiveSessionBtn')}
              </Button>
            )}
            {inHistory && activeScopeIds.length > 0 && (
              <>
                <Button size="xs" variant="secondary" icon={CornerUpLeft} onClick={() => s.promoteHistoryToSession(activeScopeIds)}>
                  {t('wb.promoteAllBtn')}
                </Button>
                <Button size="xs" variant="ghost" icon={Trash2} onClick={s.clearHistoryArchive}>
                  {t('wb.clearHistoryBtn')}
                </Button>
              </>
            )}
          </div>
        </div>

        {empty ? (
          s.workbenchScope === 'history' ? (
            <div className="flex flex-1 flex-col items-center justify-center px-6 text-center">
              <div className="flex h-12 w-12 items-center justify-center rounded-2xl border border-line bg-tint-1 text-fg-3">
                <History size={22} />
              </div>
              <div className="mt-3 text-title font-semibold text-fg">{t('wb.historyEmptyTitle')}</div>
              <p className="mt-1.5 max-w-[380px] text-body text-fg-3">{t('wb.historyEmptyDesc')}</p>
              <Button size="sm" variant="secondary" className="mt-4" onClick={() => s.setWorkbenchScope('session')}>
                {t('wb.backToSession')}
              </Button>
            </div>
          ) : (
            <EmptyState />
          )
        ) : (
          <>
            <div className="relative flex flex-wrap items-center gap-x-2 gap-y-2.5 px-3.5 pt-4 pb-3 sm:gap-x-3 sm:px-7 sm:pt-6 sm:pb-3.5">
              <h2 className="shrink-0 text-title font-semibold text-fg">{t('wb.mediaList')}</h2>
              {!privateHistory && (
                <span className="shrink-0 text-xs text-fg-3 tabular-nums">{t('wb.videoCount', { count: items.length })}</span>
              )}
              {filterLabel && (
                <span className="flex h-6 shrink-0 items-center gap-1 rounded-md bg-accent/12 pr-1 pl-2 text-micro font-medium text-accent-fg">
                  {filterLabel}
                  <button type="button" aria-label="Clear filter" onClick={() => s.setSourceFilter(null)} className="rounded p-0.5 hover:bg-tint-2">
                    <X size={11} />
                  </button>
                </span>
              )}
              {activeFilterBatch && (
                <span className="flex h-6 shrink-0 items-center gap-1 rounded-md bg-ok/12 pr-1 pl-2 text-micro font-medium text-ok">
                  {privateHistory ? t('wb.batch') : locale.startsWith('zh') ? `合集:${activeFilterBatch.mediaIds.length} 个视频` : `Batch:${activeFilterBatch.mediaIds.length}`}
                  <button type="button" aria-label="Clear batch filter" onClick={() => s.setBatchFilterId(null)} className="rounded p-0.5 hover:bg-tint-2">
                    <X size={11} />
                  </button>
                </span>
              )}
              <div className="ms-auto flex min-w-0 flex-wrap items-center gap-1.5 sm:gap-2">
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
                <Button
                  size="sm"
                  variant={s.chatBrowserOpen ? 'secondary' : 'subtle'}
                  icon={Users}
                  onClick={() => (s.chatBrowserOpen ? s.closeChatBrowser() : s.openChatBrowser())}
                >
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
                    { value: 'video', label: locale.startsWith('zh') ? '视频' : 'Video' },
                    { value: 'image', label: locale.startsWith('zh') ? '图片' : 'Image' },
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
                {!s.isMobileLayout && (
                  <Button
                    size="sm"
                    variant={s.inspectorOpen ? 'secondary' : 'ghost'}
                    icon={PanelRight}
                    onClick={() => s.setInspectorOpen(!s.inspectorOpen)}
                    title={s.inspectorOpen ? '收起详情抽屉' : '打开详情抽屉'}
                  >
                    {t('inspector.title')}
                  </Button>
                )}
              </div>
            </div>
            {shownBatch && shownBatch.mediaIds.length >= 2 && (
              <div className="relative px-3.5 pb-3 sm:px-7 sm:pb-3.5">
                <ResolvedBatchBar
                  batch={shownBatch}
                  isZh={locale.startsWith('zh')}
                  filtered={s.batchFilterId === shownBatch.id}
                  onToggleFilter={() => {
                    if (s.batchFilterId === shownBatch.id) {
                      s.setBatchFilterId(null)
                    } else {
                      s.setSourceFilter(null)
                      setStatus('all')
                      s.setBatchFilterId(shownBatch.id)
                    }
                  }}
                  onDownloadAll={() => s.enqueueMany(shownBatch.mediaIds)}
                  onRemoveBatch={() => s.removeManyMedia(shownBatch.mediaIds)}
                  onDismiss={() => s.dismissLatestBatch(shownBatch.id)}
                />
              </div>
            )}
            <div ref={setScrollEl} className="touch-scroll relative flex-1 overflow-y-auto px-3.5 pt-1 pb-6 sm:px-7 sm:pb-7">
              <VirtualMediaGrid
                items={items}
                scrollEl={scrollEl}
                responsiveMobile
                selectMode={selectMode}
                batchSelected={batchSelected}
                onToggleBatch={toggleBatch}
                onContextMenu={openCardContextMenu}
                skeletons={
                  s.parsing ? Array.from({ length: s.parsing.count }, (_, i) => <SkeletonCard key={`sk${i}`} />) : null
                }
              />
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
                    {batchSelected.size === items.length ? '取消全选' : privateHistory ? '全选' : `全选 (${items.length})`}
                  </Button>
                  {!privateHistory && <span className="text-micro text-fg-3 tabular-nums">已选 {batchSelected.size} 项</span>}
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
                  {s.workbenchScope === 'history' ? (
                    <Button
                      size="xs"
                      variant="secondary"
                      icon={CornerUpLeft}
                      disabled={!batchSelected.size}
                      onClick={() => {
                        s.promoteHistoryToSession([...batchSelected])
                        setBatchSelected(new Set())
                        setSelectMode(false)
                      }}
                    >
                      {privateHistory ? t('history.bringIn') : t('wb.promoteSelectedBtn', { count: batchSelected.size })}
                    </Button>
                  ) : (
                    <Button
                      size="xs"
                      variant="secondary"
                      icon={Archive}
                      disabled={!batchSelected.size}
                      onClick={() => {
                        s.archiveSessionToHistory([...batchSelected])
                        setBatchSelected(new Set())
                        setSelectMode(false)
                      }}
                    >
                      {t('wb.archiveOne')}
                    </Button>
                  )}
                  <Button
                    size="xs"
                    variant="primary"
                    icon={Download}
                    disabled={!batchSelected.size}
                    onClick={() => {
                      s.enqueueMany([...batchSelected])
                      setBatchSelected(new Set())
                      setSelectMode(false)
                    }}
                  >
                    批量下载{!privateHistory && ` (${batchSelected.size})`}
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
                      s.setBatchFilterId(null)
                    }}
                  >
                    清除筛选
                  </Button>
                  {offerHistorySearch && (
                    <Button
                      size="sm"
                      variant="secondary"
                      icon={History}
                      className="mt-2"
                      onClick={() => s.setWorkbenchScope('history')}
                    >
                      {t('wb.viewInHistory')}
                    </Button>
                  )}
                </div>
              )}
            </div>
          </>
        )}
      </main>
      {!empty && <Inspector />}
      {cardCtxMenu && s.mediaById[cardCtxMenu.mediaId] && (
        <MediaCardContextMenu
          media={s.mediaById[cardCtxMenu.mediaId]}
          x={cardCtxMenu.x}
          y={cardCtxMenu.y}
          batchSelectedIds={selectMode && batchSelected.has(cardCtxMenu.mediaId) && batchSelected.size > 1 ? [...batchSelected] : null}
          onClearBatch={() => {
            setBatchSelected(new Set())
            setSelectMode(false)
          }}
          onClose={() => setCardCtxMenu(null)}
        />
      )}
    </div>
  )
}

function ResolvedBatchBar({
  batch,
  isZh,
  filtered,
  onToggleFilter,
  onDownloadAll,
  onRemoveBatch,
  onDismiss,
}: {
  batch: ResolvedBatch
  isZh: boolean
  filtered: boolean
  onToggleFilter: () => void
  onDownloadAll: () => void
  onRemoveBatch: () => void
  onDismiss: () => void
}) {
  const s = useAppStore()
  const { t } = useI18n()
  const total = batch.mediaIds.length
  const privateHistory = s.workbenchScope === 'history' && s.privacyMode
  let doneCount = 0
  let activeCount = 0
  let actionableCount = 0
  for (const id of batch.mediaIds) {
    const m = s.mediaById[id]
    const task = s.taskFor(id)
    const isLocal = m?.platform === 'local' || id.startsWith('local:')
    if (isLocal || task?.status === 'done' || (!task && !!m?.localPath)) doneCount++
    else if (task?.status === 'downloading' || task?.status === 'queued') activeCount++
    else actionableCount++
  }
  const allDone = doneCount === total
  const dlLabel = allDone
    ? isZh
      ? `全部已下载 (${total})`
      : `All Downloaded (${total})`
    : actionableCount > 0
      ? actionableCount === total
        ? isZh
          ? `全部下载 (${total})`
          : `Download All (${total})`
        : isZh
          ? `下载剩余 (${actionableCount})`
          : `Remaining (${actionableCount})`
      : isZh
        ? `全部下载中 (${activeCount})`
        : `Downloading (${activeCount})`

  return (
    <div className="flex flex-wrap items-center gap-2.5 rounded-xl border border-accent/25 bg-accent/[0.06] px-3.5 py-2">
      <PlatformGlyph id={batch.platform} size={16} className="shrink-0" />
      <div className="flex min-w-0 flex-1 items-center gap-2">
        {!privateHistory && (
          <>
            <span className="shrink-0 whitespace-nowrap text-xs font-semibold text-fg">
              {isZh ? `本波解析 · 共 ${total} 个视频` : `Latest Batch · ${total} videos`}
            </span>
            <span className="shrink-0 whitespace-nowrap rounded-md bg-tint-2 px-1.5 py-0.5 font-mono text-[11px] text-fg-2 tabular-nums">
              {isZh ? `已完成 ${doneCount}/${total}` : `${doneCount}/${total} done`}
              {activeCount > 0 ? (isZh ? ` · 队列中 ${activeCount}` : ` · ${activeCount} active`) : ''}
            </span>
          </>
        )}
        <span className="min-w-0 truncate text-xs text-fg-3" title={maskPrivacyTitle(batch.label, s.privacyMode)}>
          {maskPrivacyTitle(batch.label, s.privacyMode)}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        <Button size="xs" variant={filtered ? 'secondary' : 'ghost'} onClick={onToggleFilter} className="shrink-0 whitespace-nowrap">
          {filtered ? (isZh ? '显示全部' : 'Show All') : (isZh ? '仅看本波' : 'Only Batch') + (privateHistory ? '' : ` (${total})`)}
        </Button>
        <Button
          size="xs"
          variant="primary"
          icon={allDone ? Check : Download}
          disabled={allDone || actionableCount === 0}
          onClick={onDownloadAll}
          className="shrink-0 whitespace-nowrap"
        >
          {privateHistory ? t('card.download') : dlLabel}
        </Button>
        <Button
          size="xs"
          variant="ghost"
          icon={Trash2}
          onClick={onRemoveBatch}
          className="shrink-0 whitespace-nowrap text-fg-2 hover:!bg-bad/12 hover:!text-bad"
        >
          {isZh ? '移除这组' : 'Remove Batch'}
        </Button>
        <IconButton size="xs" icon={X} label={isZh ? '隐藏此提示条' : 'Dismiss'} onClick={onDismiss} />
      </div>
    </div>
  )
}

function MediaCardContextMenu({
  media,
  x,
  y,
  batchSelectedIds,
  onClearBatch,
  onClose,
}: {
  media: MediaItem
  x: number
  y: number
  batchSelectedIds: string[] | null
  onClearBatch: () => void
  onClose: () => void
}) {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const privateHistory = s.workbenchScope === 'history' && s.privacyMode
  const task = s.taskFor(media.id)
  const localTarget = task?.localPath || media.localPath || (media.platform === 'local' ? filePath(media, s.downloadDir) : '')
  const ref = useRef<HTMLDivElement>(null)

  useEffect(() => {
    const onPointerDown = (e: globalThis.MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose()
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose()
    }
    const onScrollOrResize = () => onClose()
    window.addEventListener('mousedown', onPointerDown, true)
    window.addEventListener('keydown', onKey)
    window.addEventListener('scroll', onScrollOrResize, true)
    window.addEventListener('resize', onScrollOrResize)
    return () => {
      window.removeEventListener('mousedown', onPointerDown, true)
      window.removeEventListener('keydown', onKey)
      window.removeEventListener('scroll', onScrollOrResize, true)
      window.removeEventListener('resize', onScrollOrResize)
    }
  }, [onClose])

  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800
  const menuW = 236
  const menuH = 270
  const left = Math.min(x, vw - menuW - 10)
  const top = Math.min(y, vh - menuH - 10)

  const act = (fn: () => void) => () => {
    onClose()
    fn()
  }

  return createPortal(
    <div
      ref={ref}
      role="menu"
      onContextMenu={(e) => e.preventDefault()}
      style={{ left: Math.max(8, left), top: Math.max(8, top) }}
      className="fixed z-[220] w-[236px] overflow-hidden rounded-xl border tp-glass-popover p-1.5 animate-pop-in"
    >
      <div
        className="truncate px-2.5 py-1 text-[10.5px] font-medium text-fg-3"
        title={maskPrivacyTitle(media.title, s.privacyMode, media.mediaKind === 'image' ? 'image' : 'video')}
      >
        {maskPrivacyTitle(media.title, s.privacyMode, media.mediaKind === 'image' ? 'image' : 'video')}
      </div>
      <CtxMenuBtn
        icon={media.mediaKind === 'image' ? Eye : Play}
        label={
          media.mediaKind === 'image'
            ? isZh
              ? '查看大图预览'
              : 'View Original Image'
            : s.settings.default_play_mode === 'external'
              ? isZh
                ? '外部播放器播放'
                : 'Play Externally'
              : isZh
                ? '程序内播放 / 边下边播'
                : 'Play in App'
        }
        onClick={act(() => s.playMedia(media, media.mediaKind === 'image' ? 'internal' : undefined))}
      />
      {!task && !localTarget && (
        <CtxMenuBtn icon={Download} label={t('card.download')} onClick={act(() => s.enqueue(media.id))} />
      )}
      {task?.status === 'downloading' && (
        <CtxMenuBtn icon={Pause} label={isZh ? '暂停下载' : 'Pause Download'} onClick={act(() => s.pause(task.id))} />
      )}
      {task?.status === 'paused' && (
        <CtxMenuBtn icon={Play} label={isZh ? '继续下载' : 'Resume Download'} onClick={act(() => s.resume(task.id))} />
      )}
      {task?.status === 'failed' && (
        <CtxMenuBtn icon={RotateCw} label={isZh ? '重试下载' : 'Retry Download'} onClick={act(() => s.resume(task.id))} />
      )}
      {!!localTarget && (
        <CtxMenuBtn icon={FolderOpen} label={isZh ? '打开所在文件夹' : 'Open Containing Folder'} onClick={act(() => s.reveal(localTarget))} />
      )}
      {media.url && (
        <CtxMenuBtn icon={Link2} label={isZh ? '复制原始链接' : 'Copy Source Link'} onClick={act(() => void copyText(`https://${media.url}`))} />
      )}
      <div className="my-1 h-px bg-line" />
      {s.workbenchScope === 'history' ? (
        <CtxMenuBtn
          icon={CornerUpLeft}
          label={t('wb.promoteOne')}
          onClick={act(() => s.promoteHistoryToSession(batchSelectedIds ?? [media.id]))}
        />
      ) : (
        <CtxMenuBtn
          icon={Archive}
          label={t('wb.archiveOne')}
          onClick={act(() => s.archiveSessionToHistory(batchSelectedIds ?? [media.id]))}
        />
      )}
      <div className="my-1 h-px bg-line" />
      <CtxMenuBtn
        icon={Trash2}
        label={batchSelectedIds
          ? (isZh ? '移除已选' : 'Remove Selected') + (privateHistory ? '' : ` (${batchSelectedIds.length})`)
          : t('card.remove')}
        shortcut={batchSelectedIds ? undefined : 'Del'}
        danger
        onClick={act(() => {
          if (batchSelectedIds) {
            s.removeManyMedia(batchSelectedIds)
            onClearBatch()
          } else {
            s.removeMedia(media.id)
          }
        })}
      />
      {!!localTarget && (
        <CtxMenuBtn
          icon={Trash2}
          label={s.isMobileLayout ? (isZh ? '移除并删除本地副本' : 'Remove & Delete Local Copy') : isZh ? '移除并移入回收站' : 'Remove & Move File to Trash'}
          danger
          onClick={act(() => void s.removeMediaAndTrashFile(media.id))}
        />
      )}
    </div>,
    document.body,
  )
}

function CtxMenuBtn({
  icon: Icon,
  label,
  shortcut,
  disabled,
  danger,
  onClick,
}: {
  icon: typeof Play
  label: string
  shortcut?: string
  disabled?: boolean
  danger?: boolean
  onClick: () => void
}) {
  return (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      onClick={onClick}
      className={cn(
        'flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs transition-colors disabled:pointer-events-none disabled:opacity-35',
        danger ? 'text-bad hover:bg-bad/12' : 'text-fg-2 hover:bg-tint-2 hover:text-fg',
      )}
    >
      <Icon size={13} className="shrink-0" />
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {shortcut && <span className="rounded bg-tint-2 px-1 py-0.5 font-mono text-[9.5px] text-fg-3">{shortcut}</span>}
    </button>
  )
}

function SkeletonCard() {
  return (
    <div className="overflow-hidden rounded-2xl border border-accent/20 bg-surface tp-card-shadow animate-fade-in">
      <div className="relative aspect-video bg-tint-1">
        <div className="absolute inset-0 bg-[linear-gradient(100deg,transparent_30%,rgb(255_255_255/0.07)_50%,transparent_70%)] bg-[length:200%_100%] animate-shimmer" />
        <div className="absolute inset-0 flex items-center justify-center">
          <span className="flex items-center gap-2 rounded-full bg-black/55 px-3 py-1 text-micro text-white">
            <Loader2 size={12} className="animate-spin text-accent-fg" />
            正在获取媒体信息
          </span>
        </div>
      </div>
      <div className="space-y-2 p-3.5">
        <div className="h-3.5 w-4/5 rounded bg-tint-2" />
        <div className="h-3.5 w-3/5 rounded bg-tint-2" />
        <div className="h-3 w-2/5 rounded bg-tint-1" />
        <div className="mt-3 h-7 rounded-md bg-tint-1" />
      </div>
    </div>
  )
}
