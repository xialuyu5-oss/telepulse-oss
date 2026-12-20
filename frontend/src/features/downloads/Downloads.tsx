import { memo, useEffect, useMemo, useState, type MouseEvent, type ReactNode } from 'react'
import {
  ArrowDownToLine,
  ArrowUp,
  Bell,
  BellOff,
  CircleAlert,
  CircleCheck,
  Clock,
  FolderOpen,
  Gauge,
  History,
  Image as ImageIcon,
  Inbox,
  Layers,
  MonitorPlay,
  Pause,
  Play,
  RotateCw,
  Timer,
  Trash2,
  X,
  type LucideIcon,
} from 'lucide-react'
import { Button, Chip, IconButton, Progress, Segmented, Sparkline, Switch } from '@/components/ui'
import { backend } from '@/lib/backend'
import { formatBytes, formatEta, formatEtaWords, formatRelative, formatSpeed } from '@/lib/format'
import { useI18n } from '@/lib/i18n'
import { dcLocationLabel, PlatformGlyph, platformById, platformDisplayName } from '@/lib/platforms'
import { maskPrivacyPath, maskPrivacySource, maskPrivacyTitle, maskPrivacyUrl } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { filePath, useAppStore, useQueuePosition, useTasks } from '@/store'
import type { DownloadTask, ResumeBitmapInfo } from '@/types'

type Filter = 'all' | 'active' | 'paused' | 'done' | 'failed'
const CHUNK = 512 * 1024
const ROW_GRID =
  'grid items-center gap-3 @[780px]:gap-4 grid-cols-[52px_minmax(0,1fr)_minmax(0,1.05fr)_208px] @[780px]:grid-cols-[64px_minmax(0,1.1fr)_minmax(0,1.1fr)_212px]'

export function Downloads() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const tasks = useTasks()
  const [filter, setFilter] = useState<Filter>('all')
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [mobileDetailOpen, setMobileDetailOpen] = useState(false)
  const [resumeDismissed, setResumeDismissed] = useState(false)

  const running = useMemo(() => tasks.filter((t) => t.status === 'downloading'), [tasks])
  const queued = useMemo(() => tasks.filter((t) => t.status === 'queued'), [tasks])
  const paused = useMemo(() => tasks.filter((t) => t.status === 'paused'), [tasks])
  const failed = useMemo(() => tasks.filter((t) => t.status === 'failed'), [tasks])
  const done = useMemo(() => tasks.filter((t) => t.status === 'done'), [tasks])
  const interrupted = useMemo(() => tasks.filter((t) => t.interrupted), [tasks])
  const pending = useMemo(() => [...running, ...queued], [running, queued])

  const ordered = useMemo(
    () => [
      ...tasks.filter((t) => t.status !== 'done').sort((a, b) => a.createdAt - b.createdAt),
      ...[...done].sort((a, b) => (b.finishedAt ?? 0) - (a.finishedAt ?? 0)),
    ],
    [tasks, done],
  )
  const visible = useMemo(
    () =>
      ordered.filter((t) =>
        filter === 'all'
          ? true
          : filter === 'active'
            ? t.status === 'downloading' || t.status === 'queued'
            : t.status === filter,
      ),
    [ordered, filter],
  )
  const selected = tasks.find((t) => t.id === selectedId) ?? running[0] ?? ordered[0]

  const speed = running.reduce((a, t) => a + t.speed, 0)
  const N = 48
  const agg = useMemo(
    () =>
      Array.from({ length: N }, (_, i) =>
        running.reduce((a, t) => {
          const idx = t.history.length - N + i
          return a + (idx >= 0 ? t.history[idx] : 0)
        }, 0),
      ),
    [running],
  )
  const remainingBytes = pending.reduce((a, t) => a + Math.max(0, t.total - t.received), 0)
  const tabs: { id: Filter; label: string; count: number }[] = [
    { id: 'all', label: t('wb.all'), count: tasks.length },
    { id: 'active', label: t('dl.active'), count: pending.length },
    { id: 'paused', label: t('dl.paused'), count: paused.length },
    { id: 'done', label: t('dl.done'), count: done.length },
    { id: 'failed', label: t('dl.failed'), count: failed.length },
  ]

  return (
    <div className="flex min-w-0 flex-1 animate-fade-in">
      <main className="@container flex min-w-0 flex-1 flex-col">
        <header className="shrink-0 px-4 pt-3 sm:px-5 sm:pt-5 @[780px]:px-6">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-3">
            <div className="mr-auto">
              <h1 className="text-xl font-semibold tracking-tight text-fg">{t('nav.downloads')}</h1>
              <p className="mt-0.5 text-micro text-fg-3">
                MTProto 512KB &amp; Multi-Platform · <span className="font-mono">{maskPrivacyPath(s.downloadDir, s.privacyMode)}</span>
              </p>
            </div>
            <div className="flex items-center gap-2">
              <span className="text-xs text-fg-3">{t('dl.concurrent')}</span>
              <Segmented
                size="xs"
                value={s.concurrency}
                onChange={s.setConcurrency}
                options={[1, 2, 3, 4].map((n) => ({ value: n, label: `${n}` }))}
              />
            </div>
            <div className="flex items-center gap-2">
              <span className="text-xs text-fg-3">{t('dl.threads')}</span>
              <Segmented
                size="xs"
                value={s.workersPerTask}
                onChange={s.setWorkersPerTask}
                options={[4, 8, 12, 16].map((n) => ({ value: n, label: `${n}` }))}
              />
            </div>
            <div className="h-5 w-px bg-line" />
            <Button size="sm" icon={Pause} onClick={s.pauseAll} disabled={!pending.length}>
              {t('dl.pauseAll')}
            </Button>
            <Button size="sm" variant="primary" icon={Play} onClick={s.startAll} disabled={!paused.length && !failed.length}>
              {t('dl.startAll')}
            </Button>
          </div>

          <div className="mt-4 grid grid-cols-2 gap-3 @[720px]:grid-cols-4">
            <Stat icon={Gauge} label={t('dl.totalSpeed')} value={running.length ? formatSpeed(speed) : '—'} sub={`${s.workersPerTask} TCP workers`}>
              {running.length ? <Sparkline data={agg} width={140} height={15} className="mt-0.5 h-[15px] w-full" /> : undefined}
            </Stat>
            <Stat icon={ArrowDownToLine} label={t('dl.active')} value={`${running.length} / ${s.concurrency}`} sub={`${running.length} / ${s.concurrency}`} />
            <Stat icon={Layers} label={t('dl.queued')} value={`${queued.length}`} sub={`${queued.length}`} />
            <Stat
              icon={Timer}
              label={t('dl.eta')}
              value={pending.length && speed ? formatEta(remainingBytes / speed) : '—'}
              sub={pending.length ? formatBytes(remainingBytes) : '—'}
            />
          </div>

          {interrupted.length > 0 && !resumeDismissed && (
            <div className="mt-4 flex items-center gap-3 rounded-xl border border-accent/25 bg-accent/[0.06] py-2.5 pr-2.5 pl-4 animate-slide-down">
              <History size={18} className="shrink-0 text-accent-fg" />
              <div className="min-w-0 flex-1">
                <div className="text-body font-medium text-fg">
                  {isZh ? `检测到 ${interrupted.length} 个上次关闭时未完成的任务` : `Detected ${interrupted.length} unfinished task(s) from last session`}
                </div>
                <div className="text-micro text-fg-3">
                  {isZh ? '分片位图已保存在 `.resume.json`，继续时会自动从断点处续传。' : 'Chunk bitmaps are saved in .resume.json for automatic resume.'}
                </div>
              </div>
              <Button size="sm" variant="ghost" onClick={() => setResumeDismissed(true)}>
                {isZh ? '稍后' : 'Later'}
              </Button>
              <Button size="sm" variant="primary" icon={Play} onClick={s.resumeInterrupted}>
                {isZh ? '全部继续' : 'Resume All'}
              </Button>
            </div>
          )}

          <div className="mt-4 flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5 border-b border-line">
            <div className="flex shrink-0 items-center">
              {tabs.map((t) => (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => setFilter(t.id)}
                  className={cn(
                    'relative -mb-px flex h-9 shrink-0 items-center gap-1.5 px-3 text-body whitespace-nowrap transition-colors',
                    filter === t.id ? 'font-medium text-fg' : 'text-fg-3 hover:text-fg-2',
                  )}
                >
                  {t.label}
                  <span className={cn('text-micro tabular-nums', filter === t.id ? 'text-fg-3' : 'text-fg-4')}>{t.count}</span>
                  {filter === t.id && <span className="absolute inset-x-2 -bottom-px h-[2px] rounded-full bg-accent" />}
                </button>
              ))}
            </div>
            <div className="ml-auto flex shrink-0 flex-wrap items-center gap-1 pb-1">
              <div className="mr-2 flex items-center gap-2 text-micro whitespace-nowrap text-fg-2">
                {s.notify ? <Bell size={13} className="shrink-0 text-accent-fg" /> : <BellOff size={13} className="shrink-0 text-fg-4" />}
                {t('dl.notifyDone')}
                <Switch size="sm" checked={s.notify} onChange={s.setNotify} label={t('dl.notifyDone')} />
              </div>
              <Button size="xs" variant="ghost" icon={Trash2} onClick={s.clearDone} disabled={!done.length} className="whitespace-nowrap">
                {t('dl.clearDone')}
              </Button>
              <Button size="xs" variant="ghost" icon={FolderOpen} onClick={() => s.reveal(s.downloadDir)} className="whitespace-nowrap">
                {t('dl.openDir')}
              </Button>
            </div>
          </div>
        </header>

        <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-6 sm:px-5 @[780px]:px-6">
          {visible.length > 0 && !s.isMobileLayout && (
            <div className={cn('sticky top-0 z-10 bg-canvas px-3 pt-3 pb-2 text-micro text-fg-4', ROW_GRID)}>
              <span />
              <span>{t('dl.colFile')}</span>
              <span>{t('dl.colProgress')}</span>
              <span>{t('dl.colActions')}</span>
            </div>
          )}
          <div className="space-y-1.5 pt-2 sm:space-y-1 sm:pt-0">
            {visible.map((tItem) => (
              <TaskRow
                key={tItem.id}
                task={tItem}
                compact={s.isMobileLayout}
                selected={selected?.id === tItem.id}
                onSelect={(id) => {
                  setSelectedId(id)
                  if (s.isMobileLayout) setMobileDetailOpen(true)
                }}
              />
            ))}
          </div>
          {!visible.length && (
            <div className="flex flex-col items-center py-24 text-center">
              <div className="flex h-12 w-12 items-center justify-center rounded-2xl border border-line bg-tint-1 text-fg-3">
                <Inbox size={20} />
              </div>
              <div className="mt-4 text-body font-medium text-fg-2">{tasks.length ? t('dl.emptyFilter') : t('dl.emptyTitle')}</div>
              {!tasks.length && (
                <Button size="sm" variant="secondary" className="mt-4" onClick={() => s.navigate('workbench')}>
                  {t('dl.goWorkbench')}
                </Button>
              )}
            </div>
          )}
        </div>
      </main>
      {!s.isMobileLayout && <TaskDetail task={selected} />}
      {s.isMobileLayout && mobileDetailOpen && selected && (
        <div
          className="fixed inset-0 z-40 flex flex-col justify-end bg-black/60 backdrop-blur-[2px]"
          onClick={() => setMobileDetailOpen(false)}
        >
          <div className="pb-safe" onClick={(e) => e.stopPropagation()}>
            <TaskDetail task={selected} compact onClose={() => setMobileDetailOpen(false)} />
          </div>
        </div>
      )}
    </div>
  )
}

function Stat({ icon: Icon, label, value, sub, children }: { icon: LucideIcon; label: string; value: string; sub: string; children?: ReactNode }) {
  return (
    <div className="relative overflow-hidden rounded-xl border border-line bg-surface px-3.5 py-3 shadow-[inset_0_1px_0_rgb(255_255_255/0.03)]">
      <div className="flex items-center gap-1.5 text-micro text-fg-3">
        <Icon size={12} />
        {label}
      </div>
      <div className="mt-1 font-mono text-[19px] leading-7 font-semibold text-fg tabular-nums">{value}</div>
      {children ?? <div className="truncate text-micro text-fg-3">{sub}</div>}
    </div>
  )
}

function StatusChip({ task }: { task: DownloadTask }) {
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const qPos = useQueuePosition(task.status === 'queued' ? task.id : undefined)
  switch (task.status) {
    case 'downloading':
      return (
        <Chip tone="accent" icon={ArrowDownToLine}>
          {isZh ? '下载中' : 'Downloading'}
          {task.activeWorkers ? ` · ${task.activeWorkers}T` : ''}
        </Chip>
      )
    case 'queued':
      return (
        <Chip icon={Clock}>
          {isZh ? `排队 · 第 ${Math.max(1, qPos)} 位` : `Queued · #${Math.max(1, qPos)}`}
        </Chip>
      )
    case 'paused':
      return <Chip icon={Pause}>{isZh ? '已暂停' : 'Paused'}</Chip>
    case 'failed':
      return (
        <Chip tone="bad" icon={CircleAlert}>
          {isZh ? '失败' : 'Failed'}
        </Chip>
      )
    case 'done':
      return (
        <Chip tone="ok" icon={CircleCheck}>
          {isZh ? '已完成' : 'Completed'}
        </Chip>
      )
  }
}

const TaskRow = memo(function TaskRow({
  task,
  compact,
  selected,
  onSelect,
}: {
  task: DownloadTask
  compact?: boolean
  selected: boolean
  onSelect: (id: string) => void
}) {
  const s = useAppStore()
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const m = s.mediaById[task.mediaId]
  if (!m) return null
  const pct = task.total ? task.received / task.total : 0
  const eta = (task.total - task.received) / Math.max(task.speed, 1)
  const resolvedPath = task.localPath || filePath(m, s.downloadDir)
  const stop = (fn: () => void) => (e: MouseEvent) => {
    e.stopPropagation()
    fn()
  }

  const isImage = m.mediaKind === 'image'
  const actions: { icon: LucideIcon; label: string; run: () => void; danger?: boolean }[] = []
  if (task.status === 'downloading') {
    if (!isImage) {
      actions.push({ icon: MonitorPlay, label: isZh ? '程序内边下边播' : 'Stream in App', run: () => s.playMedia(m, 'internal') })
    }
    actions.push({ icon: Pause, label: isZh ? '暂停' : 'Pause', run: () => s.pause(task.id) })
  }
  if (task.status === 'queued') actions.push({ icon: ArrowUp, label: isZh ? '排到队首' : 'Move to Top', run: () => s.prioritize(task.id) })
  if (task.status === 'paused') {
    if (!isImage) {
      actions.push({ icon: MonitorPlay, label: isZh ? '程序内边下边播' : 'Stream in App', run: () => s.playMedia(m, 'internal') })
    }
    actions.push({ icon: Play, label: isZh ? '继续（断点续传）' : 'Resume', run: () => s.resume(task.id) })
  }
  if (task.status === 'failed') actions.push({ icon: RotateCw, label: isZh ? '重试' : 'Retry', run: () => s.resume(task.id) })
  if (task.status === 'done') {
    if (isImage) {
      actions.push({ icon: ImageIcon, label: isZh ? '查看原图' : 'View Image', run: () => s.playMedia(m, 'internal') })
    }
    actions.push({ icon: Play, label: isZh ? '打开文件' : 'Open File', run: () => s.openFile(m, resolvedPath) })
  }
  actions.push({ icon: FolderOpen, label: isZh ? '打开所在文件夹' : 'Open Folder', run: () => s.reveal(resolvedPath) })
  if (task.status === 'done') actions.push({ icon: Trash2, label: isZh ? '删除记录（保留文件）' : 'Remove Entry (Keep File)', run: () => s.removeTask(task.id), danger: true })
  else actions.push({ icon: X, label: isZh ? '取消下载' : 'Cancel Download', run: () => s.cancel(task.id), danger: true })

  const rawSourceLabel =
    m.platform === 'telegram'
      ? m.source.kind === 'saved'
        ? isZh
          ? '收藏夹'
          : 'Saved Messages'
        : m.source.handle
      : m.source.name
  const displayTitle = maskPrivacyTitle(m.title, s.privacyMode)
  const displaySource = maskPrivacySource(rawSourceLabel, s.privacyMode)

  if (compact) {
    return (
      <div
        role="row"
        onClick={() => onSelect(task.id)}
        className={cn(
          'group rounded-xl border p-3 transition-colors',
          selected ? 'border-accent/40 bg-accent/[0.06]' : 'border-line bg-surface/60 hover:bg-tint-1',
        )}
      >
        <div className="flex items-center gap-3">
          <div className="relative h-9 w-[56px] shrink-0 overflow-hidden rounded-md bg-black ring-1 ring-line">
            <img
              src={m.thumb}
              alt=""
              loading="lazy"
              decoding="async"
              draggable={false}
              className={cn(
                'h-full w-full object-cover transition-[filter,transform] duration-200',
                m.selfDestruct && 'blur-sm',
                s.privacyMode && 'scale-110 blur-lg',
                !m.selfDestruct && s.privacyMode && s.privacyHoverPeek && 'group-hover:scale-100 group-hover:blur-none',
                (task.status === 'paused' || task.status === 'queued' || task.status === 'failed') && 'opacity-60 grayscale-[45%]',
              )}
            />
            {task.status === 'done' && (
              <span className="absolute inset-0 flex items-center justify-center bg-black/35">
                <CircleCheck size={15} className="text-ok" />
              </span>
            )}
          </div>
          <div className="min-w-0 flex-1">
            <div className="truncate text-body font-medium text-fg">{displayTitle}</div>
            <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-micro text-fg-3">
              <PlatformGlyph id={m.platform} size={12} />
              <span className="truncate">{displaySource}</span>
              <span className="text-fg-4">·</span>
              <span className="shrink-0 tabular-nums">{formatBytes(task.total)}</span>
            </div>
          </div>
        </div>
        <div className="mt-2.5">
          <Progress value={pct} status={task.status} resumeAt={task.resumeAt} size="sm" />
          <div className="mt-1.5 flex items-center justify-between gap-2 text-micro text-fg-3 tabular-nums">
            <div className="min-w-0 flex-1 truncate">
              {task.status === 'done' ? (
                <span>
                  {isZh ? '完成于 ' : 'Completed '}
                  {formatRelative(task.finishedAt ?? Date.now(), Date.now(), locale)}
                </span>
              ) : task.status === 'failed' ? (
                <span className="text-bad">{task.error}</span>
              ) : (
                <span>
                  {formatBytes(task.received)} / {formatBytes(task.total)}
                  {task.status === 'downloading' ? ` · ${formatSpeed(task.speed)} · ${formatEta(eta)}` : ''}
                </span>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-1">
              <StatusChip task={task} />
              {actions.map((a) => (
                <IconButton
                  key={a.label}
                  size="sm"
                  icon={a.icon}
                  label={a.label}
                  onClick={stop(a.run)}
                  className={a.danger ? 'hover:!bg-bad/10 hover:!text-bad' : undefined}
                />
              ))}
            </div>
          </div>
        </div>
      </div>
    )
  }

  return (
    <div
      role="row"
      onClick={() => onSelect(task.id)}
      onDoubleClick={() => task.status === 'done' && s.openFile(m, resolvedPath)}
      className={cn(
        'group rounded-xl border px-3 py-2.5 [contain:layout_paint] transition-colors',
        ROW_GRID,
        selected ? 'border-accent/40 bg-accent/[0.06]' : 'border-transparent hover:bg-tint-1',
      )}
    >
      <div className="relative h-8 w-[52px] overflow-hidden rounded-md bg-black ring-1 ring-line @[780px]:h-9 @[780px]:w-16">
        <img
          src={m.thumb}
          alt=""
          loading="lazy"
          decoding="async"
          draggable={false}
          className={cn(
            'h-full w-full object-cover transition-[filter,transform] duration-200',
            m.selfDestruct && 'blur-sm',
            s.privacyMode && 'scale-110 blur-lg',
            !m.selfDestruct && s.privacyMode && s.privacyHoverPeek && 'group-hover:scale-100 group-hover:blur-none',
            (task.status === 'paused' || task.status === 'queued' || task.status === 'failed') && 'opacity-60 grayscale-[45%]',
          )}
        />
        {task.status === 'done' && (
          <span className="absolute inset-0 flex items-center justify-center bg-black/35">
            <CircleCheck size={15} className="text-ok" />
          </span>
        )}
      </div>

      <div className="min-w-0">
        <div className="truncate text-body font-medium text-fg">{displayTitle}</div>
        <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-micro text-fg-3">
          <PlatformGlyph id={m.platform} size={12} />
          <span className="truncate">{displaySource}</span>
          <span className="text-fg-4">·</span>
          <span className="shrink-0 tabular-nums">{formatBytes(task.total)}</span>
          {task.interrupted && (
            <Chip tone="warn" size="xs" icon={History}>
              {isZh ? '上次未完成' : 'Unfinished'}
            </Chip>
          )}
        </div>
      </div>

      <div className="min-w-0 overflow-hidden">
        <Progress value={pct} status={task.status} resumeAt={task.resumeAt} size="sm" />
        <div className="mt-1.5 flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 text-micro leading-4 text-fg-3 tabular-nums">
          {task.status === 'done' ? (
            <span className="truncate">
              {isZh
                ? `完成于 ${formatRelative(task.finishedAt ?? Date.now(), Date.now(), locale)} · 双击打开文件`
                : `Completed ${formatRelative(task.finishedAt ?? Date.now(), Date.now(), locale)} · Double-click to open`}
            </span>
          ) : task.status === 'failed' ? (
            <span className="truncate text-bad">{task.error}</span>
          ) : (
            <>
              <span className="whitespace-nowrap text-fg-2">
                {formatBytes(task.received)} / {formatBytes(task.total)}
              </span>
              {task.status === 'downloading' && (
                <>
                  <span className="whitespace-nowrap text-accent-fg">{formatSpeed(task.speed)}</span>
                  <span className="whitespace-nowrap">
                    {isZh ? '剩余' : 'ETA'} {formatEta(eta)}
                  </span>
                </>
              )}
              {task.status === 'queued' && <span className="truncate">{isZh ? '等待空闲下载槽' : 'Waiting for slot'}</span>}
              {task.status === 'paused' && <span className="truncate">{isZh ? '进度已保存' : 'Progress saved'}</span>}
              {task.resumeAt != null && task.status === 'downloading' && (
                <span className="truncate text-fg-3">
                  {isZh ? `自 ${Math.round(task.resumeAt * 100)}% 续传` : `Resuming from ${Math.round(task.resumeAt * 100)}%`}
                </span>
              )}
            </>
          )}
        </div>
      </div>

      <div className="flex min-w-0 items-center justify-between gap-1.5 overflow-hidden">
        <StatusChip task={task} />
        <div className="flex shrink-0 items-center gap-0.5">
          {actions.map((a) => (
            <IconButton
              key={a.label}
              size="sm"
              icon={a.icon}
              label={a.label}
              onClick={stop(a.run)}
              className={a.danger ? 'hover:!bg-bad/10 hover:!text-bad' : undefined}
            />
          ))}
        </div>
      </div>
    </div>
  )
})

function TaskDetail({ task, compact, onClose }: { task?: DownloadTask; compact?: boolean; onClose?: () => void }) {
  const s = useAppStore()
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const m = task ? s.mediaById[task.mediaId] : undefined
  if (!task || !m) {
    return (
      <aside className="flex w-[280px] shrink-0 flex-col items-center justify-center border-l border-line bg-panel px-8 text-center text-micro text-fg-3 xl:w-[312px] 2xl:w-[340px]">
        {isZh ? '选择任务查看分片与速度详情' : 'Select a task to inspect chunks & speed'}
      </aside>
    )
  }
  const pct = task.total ? task.received / task.total : 0
  const peak = task.history.length ? Math.max(...task.history) : 0
  const avg = task.history.length ? task.history.reduce((a, b) => a + b, 0) / task.history.length : 0
  const live = task.status === 'downloading'
  const resolvedPath = task.localPath || filePath(m, s.downloadDir)

  return (
    <aside
      className={cn(
        'flex flex-col border-line bg-panel',
        compact ? 'max-h-[85dvh] w-full rounded-t-2xl border-t' : 'w-[280px] shrink-0 border-l xl:w-[312px] 2xl:w-[340px]',
      )}
    >
      <div className="flex h-11 shrink-0 items-center justify-between border-b border-line px-4 text-xs font-medium text-fg-3">
        <span>{isZh ? '任务详情' : 'Task Details'}</span>
        {onClose && <IconButton size="xs" icon={X} label={isZh ? '关闭' : 'Close'} onClick={onClose} />}
      </div>
      <div key={task.id} className="flex-1 space-y-4 overflow-y-auto p-4 animate-fade-in">
        <div className="group relative aspect-video overflow-hidden rounded-xl bg-black ring-1 ring-line">
          <img
            src={m.thumb}
            alt=""
            draggable={false}
            className={cn(
              'h-full w-full object-cover transition-[filter,transform] duration-200',
              (m.selfDestruct || s.privacyMode) && 'scale-110 blur-lg',
              !m.selfDestruct && s.privacyMode && s.privacyHoverPeek && 'group-hover:scale-100 group-hover:blur-none',
            )}
          />
          <div className="pointer-events-none absolute inset-0 bg-[linear-gradient(180deg,transparent_35%,rgb(0_0_0/0.8)_100%)]" />
          <div className="pointer-events-none absolute right-3 bottom-3 left-3 flex items-end justify-between">
            <span className="font-mono text-[28px] leading-none font-semibold text-white tabular-nums">
              {(pct * 100).toFixed(task.status === 'done' ? 0 : 1)}
              <span className="ml-0.5 text-sm text-white/60">%</span>
            </span>
            <StatusChip task={task} />
          </div>
        </div>
        <div>
          <div className="text-body font-semibold text-fg">{maskPrivacyTitle(m.title, s.privacyMode)}</div>
          <div className="mt-1 truncate font-mono text-[11.5px] text-fg-3" title={maskPrivacyTitle(m.fileName, s.privacyMode)}>
            {maskPrivacyTitle(m.fileName, s.privacyMode)}
          </div>
        </div>

        <Progress value={pct} status={task.status} resumeAt={task.resumeAt} size="md" />

        <div className="grid grid-cols-3 gap-2">
          <MiniStat label={isZh ? '当前速度' : 'Speed'} value={live ? formatSpeed(task.speed) : '—'} accent={live} />
          <MiniStat
            label={isZh ? '剩余时间' : 'Remaining'}
            value={
              live && task.speed > 0
                ? formatEtaWords((task.total - task.received) / task.speed, locale)
                : task.status === 'done'
                  ? isZh
                    ? '已完成'
                    : 'Done'
                  : '—'
            }
          />
          <MiniStat label={isZh ? '已下载' : 'Downloaded'} value={formatBytes(task.received)} />
        </div>

        <div className="rounded-xl border border-line bg-surface p-3">
          <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-micro text-fg-3">
            <span className="whitespace-nowrap">{isZh ? '实时速度 · 近 30 秒' : 'Speed (30s)'}</span>
            <span className="font-mono whitespace-nowrap tabular-nums">
              {isZh ? `均值 ${formatSpeed(avg)} · 峰值 ${formatSpeed(peak)}` : `Avg ${formatSpeed(avg)} · Peak ${formatSpeed(peak)}`}
            </span>
          </div>
          <Sparkline data={live ? task.history : []} width={290} height={52} className="mt-2.5 w-full" />
          {!live && <div className="mt-1 text-center text-[10.5px] text-fg-4">{isZh ? '任务未在传输' : 'Not transferring'}</div>}
        </div>

        {m.platform === 'telegram' && <ChunkMap task={task} mediaId={m.id} fileName={m.fileName} title={m.title} />}

        <dl className="space-y-2.5 text-xs">
          <DetailRow label={isZh ? '保存到' : 'Save To'}>
            <span className="font-mono text-[11.5px] select-text">{maskPrivacyPath(resolvedPath, s.privacyMode)}</span>
          </DetailRow>
          <DetailRow label={isZh ? '来源' : 'Source'}>
            {maskPrivacySource(m.source.name, s.privacyMode)}{' '}
            <span className="font-mono text-[11.5px] text-fg-3">
              {m.platform === 'telegram'
                ? m.source.kind === 'saved'
                  ? ''
                  : s.privacyMode
                    ? '•••'
                    : m.source.handle
                : platformDisplayName(m.platform, locale)}
            </span>
          </DetailRow>
          {m.url && (
            <DetailRow label={isZh ? '原始链接' : 'Origin URL'}>
              <span className="font-mono text-[11.5px] select-text">{maskPrivacyUrl(m.url, s.privacyMode)}</span>
            </DetailRow>
          )}
          <DetailRow label={m.platform === 'telegram' ? (isZh ? '数据中心' : 'Data Center') : isZh ? '所属平台' : 'Platform'}>
            {m.platform === 'telegram' ? `DC${m.dc} · ${dcLocationLabel(m.dc, locale)}` : platformDisplayName(m.platform, locale)}
          </DetailRow>
          <DetailRow label={isZh ? '创建时间' : 'Created'}>{formatRelative(task.createdAt, Date.now(), locale)}</DetailRow>
        </dl>
      </div>
      <div className="flex gap-2 border-t border-line p-3">
        {task.status === 'downloading' && (
          <Button size="sm" icon={Pause} className="flex-1" onClick={() => s.pause(task.id)}>
            {isZh ? '暂停' : 'Pause'}
          </Button>
        )}
        {(task.status === 'paused' || task.status === 'failed') && (
          <Button size="sm" variant="primary" icon={task.status === 'failed' ? RotateCw : Play} className="flex-1" onClick={() => s.resume(task.id)}>
            {task.status === 'failed' ? (isZh ? '重试' : 'Retry') : isZh ? '继续下载' : 'Resume'}
          </Button>
        )}
        {task.status === 'queued' && (
          <Button size="sm" icon={ArrowUp} className="flex-1" onClick={() => s.prioritize(task.id)}>
            {isZh ? '排到队首' : 'Move to Top'}
          </Button>
        )}
        {task.status === 'done' && (
          <Button
            size="sm"
            variant="primary"
            icon={m.mediaKind === 'image' ? ImageIcon : Play}
            className="flex-1"
            onClick={() => (m.mediaKind === 'image' ? s.playMedia(m, 'internal') : s.openFile(m, resolvedPath))}
          >
            {m.mediaKind === 'image' ? (isZh ? '查看原图' : 'View Image') : isZh ? '打开文件' : 'Open File'}
          </Button>
        )}
        <Button size="sm" icon={FolderOpen} className="flex-1" onClick={() => s.reveal(resolvedPath)}>
          {isZh ? '打开文件夹' : 'Open Folder'}
        </Button>
      </div>
    </aside>
  )
}

function MiniStat({ label, value, accent }: { label: string; value: string; accent?: boolean }) {
  return (
    <div className="rounded-lg border border-line bg-surface px-2.5 py-2">
      <div className="text-[10.5px] text-fg-3">{label}</div>
      <div className={cn('mt-0.5 truncate font-mono text-xs font-semibold tabular-nums', accent ? 'text-accent-fg' : 'text-fg')}>{value}</div>
    </div>
  )
}

function DetailRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex gap-3">
      <dt className="w-20 shrink-0 text-fg-3">{label}</dt>
      <dd className="min-w-0 flex-1 break-all text-fg-2">{children}</dd>
    </div>
  )
}

const ChunkMap = memo(function ChunkMap({
  task,
  mediaId,
  fileName,
  title,
}: {
  task: DownloadTask
  mediaId: string
  fileName: string
  title: string
}) {
  const s = useAppStore()
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const [bitmap, setBitmap] = useState<ResumeBitmapInfo | null>(null)

  useEffect(() => {
    let alive = true
    const pull = () => {
      if (task.status === 'done') {
        setBitmap(null)
        return
      }
      void s
        .getResumeBitmapFor(mediaId, fileName, title)
        .then((bm) => {
          if (!alive) return
          setBitmap((prev) => {
            if (!bm) return prev ? null : prev
            if (
              prev &&
              prev.done_chunks === bm.done_chunks &&
              prev.total_chunks === bm.total_chunks &&
              prev.cells.length === bm.cells.length &&
              prev.cells.every((v, idx) => v === bm.cells[idx])
            ) {
              return prev
            }
            return bm
          })
        })
        .catch(() => {})
    }
    pull()
    if (task.status === 'downloading') {
      const iv = window.setInterval(pull, 2500)
      return () => {
        alive = false
        window.clearInterval(iv)
      }
    }
    return () => {
      alive = false
    }
  }, [task.id, task.status, mediaId, fileName, title, s.downloadDir])

  const COLS = 24
  const N = COLS * 8
  const chunks = bitmap?.total_chunks ?? Math.max(1, Math.ceil(task.total / CHUNK))
  const doneChunks = bitmap?.done_chunks ?? Math.floor(task.received / CHUNK)
  const fallbackDoneCells = Math.floor((task.total ? task.received / task.total : 0) * N)
  const inflight = task.status === 'downloading' ? Math.min(8, task.activeWorkers ?? s.workersPerTask) : 0
  const doneColor =
    task.status === 'done' ? 'bg-ok/80' : task.status === 'failed' ? 'bg-bad/55' : task.status === 'paused' ? 'bg-[#53698d]' : 'bg-accent'

  return (
    <div className="rounded-xl border border-line bg-surface p-3">
      <div className="flex items-center justify-between text-micro text-fg-3">
        <span>
          {isZh ? '真实分片位图' : 'Live Chunk Bitmap'} {bitmap ? '(.resume.json)' : ''}
        </span>
        <span className="font-mono tabular-nums">
          {doneChunks.toLocaleString()} / {chunks.toLocaleString()} {isZh ? '片' : 'chunks'}
        </span>
      </div>
      <div className="mt-2.5 grid gap-[3px]" style={{ gridTemplateColumns: `repeat(${COLS}, minmax(0, 1fr))` }}>
        {Array.from({ length: N }, (_, i) => {
          let cls = 'bg-tint-2'
          if (task.status === 'done') {
            cls = 'bg-ok/80'
          } else if (bitmap && bitmap.cells.length === N) {
            const v = bitmap.cells[i]
            if (v === 2) cls = doneColor
            else if (v === 1) cls = task.status === 'downloading' ? 'bg-accent-hi' : 'bg-accent/45'
          } else {
            if (i < fallbackDoneCells) cls = doneColor
            else if (i < fallbackDoneCells + inflight) cls = 'bg-accent-hi'
          }
          return <span key={i} className={cn('aspect-square rounded-[2px]', cls)} />
        })}
      </div>
      <div className="mt-2.5 flex flex-wrap gap-x-3 gap-y-1 text-[10.5px] text-fg-3">
        <Legend cls={doneColor} label={isZh ? '已完成' : 'Completed'} />
        {inflight > 0 && <Legend cls="bg-accent-hi" label={isZh ? `并发传输 (${inflight} 连接)` : `Active (${inflight} conns)`} />}
        <Legend cls="bg-tint-2" label={isZh ? '待下载' : 'Pending'} />
      </div>
    </div>
  )
})

function Legend({ cls, label }: { cls: string; label: string }) {
  return (
    <span className="flex items-center gap-1.5">
      <span className={cn('h-2 w-2 rounded-[2px]', cls)} />
      {label}
    </span>
  )
}
