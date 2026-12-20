import { useMemo, useState, type ReactNode } from 'react'
import {
  ArrowRight,
  Check,
  ChevronDown,
  CircleAlert,
  CircleCheck,
  Clock,
  Copy,
  Download,
  Ellipsis,
  ExternalLink,
  Eye,
  Folder,
  FolderOpen,
  History,
  Image as ImageIcon,
  Link2,
  MonitorPlay,
  MousePointerClick,
  Pause,
  Pin,
  PinOff,
  Play,
  RefreshCw,
  RotateCw,
  Shield,
  Smartphone,
  Timer,
  Trash2,
  X,
  type LucideIcon,
} from 'lucide-react'
import { BottomSheet, Button, Chip, Dropdown, GlassDrawer, IconButton, MenuItem, MenuLabel, MenuSeparator, Progress, StatusDot, Tooltip } from '@/components/ui'
import { backend } from '@/lib/backend'
import { formatBytes, formatClock, formatEtaWords, formatSpeed } from '@/lib/format'
import { useFlag } from '@/lib/hooks'
import { useI18n, type MessageKey } from '@/lib/i18n'
import { dcLocationLabel, PlatformGlyph, platformById, platformDisplayName, sourceKindLabel } from '@/lib/platforms'
import { maskPrivacyPath, maskPrivacySource, maskPrivacyTitle, maskPrivacyUrl } from '@/lib/privacy'
import { cn, copyText } from '@/lib/utils'
import { PLAYER_NAMES, filePath, useAppStore, useQueuePosition, useTaskFor } from '@/store'
import type { DownloadQuality, DownloadTask, MediaItem, ResolvedBatch } from '@/types'
import { resLabel } from './MediaCard'

export function Inspector() {
  const s = useAppStore()
  const { t } = useI18n()
  const media = s.selectedId ? s.mediaById[s.selectedId] : null

  if (s.isMobileLayout) {
    return (
      <BottomSheet
        open={Boolean(s.mobileInspectorOpen && media)}
        onClose={() => s.setMobileInspectorOpen(false)}
        title={t('inspector.title')}
      >
        {media && <InspectorBody key={media.id} media={media} onCloseMobile={() => s.setMobileInspectorOpen(false)} />}
      </BottomSheet>
    )
  }

  return (
    <GlassDrawer
      open={s.inspectorOpen}
      onClose={() => s.setInspectorOpen(false)}
      pinned={s.inspectorPinned}
      backdrop={false}
      width={s.inspectorPinned ? 332 : 380}
      ariaLabel={t('inspector.title')}
    >
      {media ? (
        <InspectorBody key={media.id} media={media} />
      ) : (
        <>
          <div className="flex h-12 shrink-0 items-center gap-1 border-b border-line pr-2.5 pl-4">
            <span className="flex-1 text-xs font-semibold text-fg-2">{t('inspector.title')}</span>
            <IconButton
              size="sm"
              icon={s.inspectorPinned ? PinOff : Pin}
              label={s.inspectorPinned ? '取消固定（切换悬浮抽屉）' : '固定为右侧栏'}
              onClick={() => s.setInspectorPinned(!s.inspectorPinned)}
            />
            <IconButton size="sm" icon={X} label="关闭" onClick={() => s.setInspectorOpen(false)} />
          </div>
          <div className="flex flex-1 flex-col items-center justify-center px-10 text-center">
            <div className="flex h-12 w-12 items-center justify-center rounded-2xl border border-line bg-tint-1 text-fg-3">
              <MousePointerClick size={20} />
            </div>
            <div className="mt-4 text-body font-medium text-fg-2">{t('inspector.emptyTitle')}</div>
            <p className="mt-1 text-micro text-fg-3">{t('inspector.emptyDesc')}</p>
          </div>
        </>
      )}
    </GlassDrawer>
  )
}

function InspectorBody({ media, onCloseMobile }: { media: MediaItem; onCloseMobile?: () => void }) {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const task = useTaskFor(media.id)
  const rawGroupBatch = s.batchForMedia(media.id)
  const activeScopeSet = useMemo(
    () => new Set(s.workbenchScope === 'session' ? s.currentMediaIds : s.historyMediaIds),
    [s.workbenchScope, s.currentMediaIds, s.historyMediaIds],
  )
  const groupBatch = useMemo(() => {
    if (!rawGroupBatch) return null
    const scoped = rawGroupBatch.mediaIds.filter((id) => activeScopeSet.has(id))
    return scoped.length >= 2 ? { ...rawGroupBatch, mediaIds: scoped } : null
  }, [rawGroupBatch, activeScopeSet])

  const handleExportPublic = async (targetPath: string) => {
    try {
      const savedPath = await backend.exportToPublicMedia(targetPath)
      s.pushToast({
        kind: 'inline',
        tone: 'ok',
        title: isZh ? '已存入系统公共媒体目录' : 'Saved to Public Media Library',
        body: savedPath,
      })
    } catch (e) {
      s.pushToast({
        kind: 'inline',
        tone: 'bad',
        title: isZh ? '导出到公共相册失败' : 'Failed to Export to Gallery',
        body: String(e),
      })
    }
  }

  return (
    <>
      <div className="flex h-12 shrink-0 items-center gap-0.5 border-b border-line pr-2.5 pl-4">
        <span className="flex-1 text-xs font-semibold text-fg-2">{t('inspector.title')}</span>
        {onCloseMobile ? (
          <IconButton icon={X} label={isZh ? '关闭详情' : 'Close Inspector'} onClick={onCloseMobile} />
        ) : (
          <IconButton
            icon={s.inspectorPinned ? PinOff : Pin}
            label={s.inspectorPinned ? '取消固定（切换悬浮抽屉）' : '固定为右侧栏'}
            onClick={() => s.setInspectorPinned(!s.inspectorPinned)}
          />
        )}
        {media.url && (
          <IconButton
            icon={ExternalLink}
            label={isZh ? `在 ${platformById(media.platform).name} 中打开` : `Open on ${platformDisplayName(media.platform, locale)}`}
            onClick={() => s.openExternal(media.url!)}
          />
        )}
        {media.url && <CopyIconButton text={`https://${media.url}`} label={isZh ? '复制原始链接' : 'Copy Original URL'} />}
        <IconButton
          icon={Trash2}
          label={t('card.remove')}
          className="text-fg-3 hover:!bg-bad/12 hover:!text-bad"
          onClick={() => s.removeMedia(media.id)}
        />
        <Dropdown
          width={200}
          trigger={({ toggle }) => <IconButton icon={Ellipsis} label={isZh ? '更多操作' : 'More Actions'} onClick={toggle} />}
        >
          {(close) => (
            <>
              {media.url && (
                <MenuItem
                  icon={RefreshCw}
                  onClick={() => {
                    close()
                    s.setLinkText(media.url!)
                    s.parse(media.url!)
                  }}
                >
                  {isZh ? '重新解析' : 'Re-resolve'}
                </MenuItem>
              )}
              <MenuItem icon={Link2} onClick={() => { close(); void copyText(media.fileName) }}>
                {isZh ? '复制文件名' : 'Copy File Name'}
              </MenuItem>
              <MenuSeparator />
              <MenuItem
                icon={Trash2}
                danger
                onClick={() => {
                  close()
                  s.removeMedia(media.id)
                }}
              >
                {t('card.remove')}
              </MenuItem>
              {(task?.localPath || media.localPath) && (
                <MenuItem
                  icon={Trash2}
                  danger
                  onClick={() => {
                    close()
                    void s.removeMediaAndTrashFile(media.id)
                  }}
                >
                  {s.isMobileLayout
                    ? isZh
                      ? '移除并删除本地副本'
                      : 'Remove & Delete Local Copy'
                    : isZh
                      ? '移除并删本地文件（回收站）'
                      : 'Remove & Move File to Trash'}
                </MenuItem>
              )}
            </>
          )}
        </Dropdown>
        {!onCloseMobile && (
          <IconButton icon={X} label={isZh ? '关闭抽屉' : 'Close Drawer'} onClick={() => s.setInspectorOpen(false)} />
        )}
      </div>

      <div className="flex-1 overflow-y-auto">
        <div className="space-y-4 p-4 animate-fade-in">
          <div className="group relative aspect-video overflow-hidden rounded-xl bg-black ring-1 ring-line">
            <img
              src={media.thumb}
              alt=""
              draggable={false}
              className={cn(
                'h-full w-full object-cover transition-[filter,transform] duration-200',
                (media.selfDestruct || s.privacyMode) && 'scale-110 blur-lg brightness-75',
                !media.selfDestruct && s.privacyMode && s.privacyHoverPeek && 'group-hover:scale-100 group-hover:blur-none group-hover:brightness-100',
              )}
            />
            <div className="pointer-events-none absolute inset-0 bg-[linear-gradient(180deg,transparent_50%,rgb(0_0_0/0.7)_100%)]" />
            <button
              type="button"
              aria-label={
                media.mediaKind === 'image'
                  ? isZh
                    ? '查看大图预览'
                    : 'Preview Image'
                  : s.settings.default_play_mode === 'external'
                    ? '外部播放器边下边播'
                    : '程序内边下边播'
              }
              onClick={() => s.playMedia(media, media.mediaKind === 'image' ? 'internal' : undefined)}
              className="absolute inset-0 flex items-center justify-center"
            >
              <span className="flex h-12 w-12 items-center justify-center rounded-full bg-black/70 text-white ring-1 ring-white/25 transition-[background-color,transform,box-shadow] duration-200 group-hover:scale-105 group-hover:bg-accent group-hover:ring-accent">
                {media.mediaKind === 'image' ? <Eye size={20} /> : <Play size={20} className="ml-0.5" fill="currentColor" />}
              </span>
            </button>
            <span className="absolute bottom-2 left-2.5 text-micro font-medium text-white/85">
              {media.mediaKind === 'image' ? resLabel(media) : `${resLabel(media)} · ${media.fps} fps`}
            </span>
            <span className="absolute right-2.5 bottom-2 font-mono text-micro text-white/85">
              {media.mediaKind === 'image' ? (isZh ? '图片' : 'IMG') : formatClock(media.duration)}
            </span>
          </div>

          <div>
            <h2 className="text-title font-semibold text-fg">
              {maskPrivacyTitle(media.title, s.privacyMode, media.mediaKind === 'image' ? 'image' : 'video')}
            </h2>
            <div className="mt-1.5 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-xs text-fg-3">
              <PlatformGlyph id={media.platform} size={14} />
              <span className="text-fg-2">{maskPrivacySource(media.source.name, s.privacyMode)}</span>
              {media.source.kind !== 'saved' && (
                <span className="font-mono text-[11.5px]">{s.privacyMode ? '•••' : media.source.handle}</span>
              )}
              <Chip size="xs">{sourceKindLabel(media.source.kind, locale)}</Chip>
            </div>
          </div>

          {media.protected && (
            <Notice
              icon={Shield}
              title={isZh ? '已开启「禁止转发」保护' : 'Forwarding Restricted'}
              desc={isZh ? '不影响下载与本地播放。请仅用于个人存档，勿二次传播。' : 'Downloads and local playback still work for personal archiving.'}
            />
          )}
          {media.selfDestruct && (
            <Notice
              icon={Timer}
              title={isZh ? '限时视频（阅后即焚）' : 'Self-Destructing Video'}
              desc={isZh ? '在 Telegram 中查看后会自动销毁，TelePulse 仍可下载，建议尽快保存。' : 'Expires after viewing in Telegram. TelePulse can archive it locally.'}
            />
          )}

          <DownloadBlock
            media={media}
            task={task}
            onExportPublic={handleExportPublic}
          />

          {groupBatch && <BatchGroupCard batch={groupBatch} />}

          <div className="flex flex-wrap gap-2">
            {media.mediaKind === 'image' ? (
              <Button icon={ImageIcon} onClick={() => s.playMedia(media, 'internal')} className="flex-1">
                {isZh ? '查看原图' : 'View Original Image'}
              </Button>
            ) : (
              <PlayerButton media={media} />
            )}
          </div>

          <StreamField media={media} />
        </div>

        <Section title={t('inspector.fileInfo')}>
          <Row label={t('inspector.fileName')} mono>
            <span className="select-text">{maskPrivacyTitle(media.fileName, s.privacyMode, media.mediaKind === 'image' ? 'image' : 'video')}</span>
          </Row>
          <Row label={t('inspector.size')}>{formatBytes(media.sizeBytes)}</Row>
          <Row label={t('inspector.resolution')}>
            {media.width} × {media.height} <span className="text-fg-3">({resLabel(media)})</span>
          </Row>
          {media.mediaKind !== 'image' && (
            <>
              <Row label={t('inspector.fps')}>{media.fps} fps</Row>
              <Row label={t('inspector.duration')}>{formatClock(media.duration)}</Row>
            </>
          )}
          <Row label={t('inspector.codec')}>{media.codec}</Row>
        </Section>
        <Section
          title={
            <>
              <PlatformGlyph id={media.platform} size={13} />
              {t('inspector.sourceInfo')} · {platformDisplayName(media.platform, locale)}
            </>
          }
        >
          <Row label={media.platform === 'telegram' ? (isZh ? '来源' : 'Source') : isZh ? '作者/频道' : 'Channel'}>
            {maskPrivacySource(media.source.name, s.privacyMode)}
            {media.platform === 'telegram' && media.source.kind !== 'saved' && (
              <span className="ml-1.5 font-mono text-[11.5px] text-fg-3">{s.privacyMode ? '•••' : media.source.handle}</span>
            )}
          </Row>
          {media.platform === 'telegram' ? (
            <>
              <Row label={isZh ? '消息 ID' : 'Message ID'} mono>
                #{media.messageId}
              </Row>
              <Row label={isZh ? '数据中心' : 'Data Center'}>
                DC{media.dc} · {dcLocationLabel(media.dc, locale)}
              </Row>
              <Row label={isZh ? '内容保护' : 'Protection'}>
                {media.protected ? (
                  <span className="text-guard">{isZh ? '禁止转发（不影响下载）' : 'Forward-restricted (downloadable)'}</span>
                ) : media.selfDestruct ? (
                  <span className="text-guard">{isZh ? '限时查看' : 'Timed'}</span>
                ) : (
                  isZh ? '无' : 'None'
                )}
              </Row>
            </>
          ) : (
            <Row label={isZh ? '网络路由' : 'Route'}>
              {platformById(media.platform).region === 'domestic'
                ? isZh
                  ? '国内站点 · 默认直连'
                  : 'CN Site · Direct'
                : isZh
                  ? '海外站点 · 智能代理/直连'
                  : 'Global · Smart Proxy / Direct'}
            </Row>
          )}
        </Section>
      </div>

    </>
  )
}

function BatchGroupCard({ batch }: { batch: ResolvedBatch }) {
  const s = useAppStore()
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const total = batch.mediaIds.length
  let doneCount = 0
  let activeCount = 0
  let actionableCount = 0
  for (const id of batch.mediaIds) {
    const m = s.mediaById[id]
    const t = s.taskFor(id)
    const isLocal = m?.platform === 'local' || id.startsWith('local:')
    if (isLocal || t?.status === 'done' || (!t && !!m?.localPath)) doneCount++
    else if (t?.status === 'downloading' || t?.status === 'queued') activeCount++
    else actionableCount++
  }
  const allDone = doneCount === total
  const filtered = s.batchFilterId === batch.id
  const dlLabel = allDone
    ? isZh
      ? '全部已下载'
      : 'All Downloaded'
    : actionableCount > 0
      ? actionableCount === total
        ? isZh
          ? `全部下载 (${total})`
          : `Download All (${total})`
        : isZh
          ? `下载剩余 (${actionableCount})`
          : `Remaining (${actionableCount})`
      : isZh
        ? `全部已在队列 (${activeCount})`
        : `In Queue (${activeCount})`

  return (
    <div className="rounded-xl border border-accent/20 bg-accent/[0.04] p-3">
      <div className="flex items-center justify-between gap-2">
        <span className="min-w-0 truncate text-xs font-medium text-fg">
          {isZh ? `同链接合集 · 共 ${total} 个视频` : `Same-Link Batch · ${total} videos`}
        </span>
        <span className="shrink-0 whitespace-nowrap font-mono text-[11px] text-fg-3 tabular-nums">
          {doneCount}/{total}
        </span>
      </div>
      <div className="mt-2.5 flex flex-wrap gap-1.5">
        <Button
          size="xs"
          variant="primary"
          icon={allDone ? Check : Download}
          disabled={allDone || actionableCount === 0}
          onClick={() => s.enqueueMany(batch.mediaIds)}
          className="min-w-0 flex-1 shrink-0 whitespace-nowrap"
        >
          {dlLabel}
        </Button>
        <Button
          size="xs"
          variant={filtered ? 'secondary' : 'ghost'}
          onClick={() => {
            if (filtered) s.setBatchFilterId(null)
            else {
              s.setSourceFilter(null)
              s.setBatchFilterId(batch.id)
            }
          }}
          className="shrink-0 whitespace-nowrap"
        >
          {filtered ? (isZh ? '取消筛选' : 'Show All') : isZh ? '仅看这组' : 'Filter Group'}
        </Button>
      </div>
    </div>
  )
}

function Notice({ icon: Icon, title, desc }: { icon: LucideIcon; title: string; desc: string }) {
  return (
    <div className="flex gap-2.5 rounded-xl border border-guard/15 bg-guard/[0.06] px-3 py-2.5">
      <Icon size={15} className="mt-0.5 shrink-0 text-guard" />
      <div>
        <div className="text-xs font-medium text-fg">{title}</div>
        <div className="mt-0.5 text-micro text-fg-3">{desc}</div>
      </div>
    </div>
  )
}

const QUALITY_PILLS: { value: DownloadQuality; labelKey: MessageKey }[] = [
  { value: '1080', labelKey: 'quality.1080' },
  { value: '720', labelKey: 'quality.720' },
  { value: '480', labelKey: 'quality.480' },
]

function DownloadBlock({
  media,
  task,
  onExportPublic,
}: {
  media: MediaItem
  task?: DownloadTask
  onExportPublic: (path: string) => void
}) {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const qPos = useQueuePosition(task?.status === 'queued' ? task.id : undefined)
  const supportsQualityChoice =
    media.mediaKind !== 'image' &&
    media.platform !== 'telegram' &&
    media.platform !== 'local' &&
    media.platform !== 'direct'
  const [selectedQuality, setSelectedQuality] = useState<DownloadQuality>(() => {
    const def = s.settings.web_video_quality || '1080'
    return def === '720' || def === '480' ? def : '1080'
  })

  if (media.platform === 'local' && media.localPath && !task) {
    return (
      <div className="rounded-xl border border-line-strong bg-tint-1 p-3.5">
        <div className="flex items-center gap-2 text-body font-medium text-fg">
          <CircleCheck size={15} className="text-ok" />
          {media.mediaKind === 'image' ? (isZh ? '已就绪本地图片' : 'Local Image Ready') : isZh ? '已就绪本地视频' : 'Local Video Ready'}
        </div>
        <p className="mt-1 truncate font-mono text-[11.5px] text-fg-3 select-text" title={maskPrivacyPath(media.localPath, s.privacyMode)}>
          {maskPrivacyPath(media.localPath, s.privacyMode)}
        </p>
        {s.isMobileOs && (
          <div className="mt-2.5 flex gap-1.5">
            <Button size="sm" icon={Smartphone} onClick={() => onExportPublic(media.localPath!)} className="flex-1">
              {t('inspector.savePublic')}
            </Button>
          </div>
        )}
      </div>
    )
  }

  if (!task) {
    return (
      <div className="space-y-2.5">
        {supportsQualityChoice && (
          <div className="rounded-xl border border-line bg-tint-1 p-2.5">
            <div className="mb-1.5 flex items-center justify-between text-[11px] text-fg-3">
              <span>{t('inspector.qualityLabel')}</span>
              <span className="text-[10.5px] text-fg-4" title={isZh ? '仅网页平台格式选择上限 1080p，Telegram 与直链保留原画' : '1080p format cap applies to web platforms only; Telegram & direct HTTP stay original'}>
                {isZh ? '网页上限 1080p' : 'Web Cap: 1080p'}
              </span>
            </div>
            <div className="grid grid-cols-3 gap-1">
              {QUALITY_PILLS.map((opt) => {
                const active = selectedQuality === opt.value
                return (
                  <button
                    key={opt.value}
                    type="button"
                    onClick={() => setSelectedQuality(opt.value)}
                    className={cn(
                      'flex h-7 items-center justify-center gap-1 rounded-md border px-1.5 text-[11px] font-medium transition-colors',
                      active
                        ? 'border-accent/60 bg-accent/15 text-accent-fg'
                        : 'border-line bg-surface text-fg-3 hover:border-line-strong hover:text-fg-2',
                    )}
                  >
                    <span className="truncate">{t(opt.labelKey)}</span>
                  </button>
                )
              })}
            </div>
          </div>
        )}

        <Button
          variant="primary"
          size="lg"
          block
          icon={Download}
          onClick={() => s.enqueue(media.id, supportsQualityChoice ? selectedQuality : undefined)}
          className="h-11 text-[14px]"
        >
          {isZh ? `${t('inspector.downloadFast')}（${s.workersPerTask} 线程）` : `${t('inspector.downloadFast')} (${s.workersPerTask} Threads)`}
        </Button>
        <div className="flex items-center gap-1.5 px-0.5 text-micro text-fg-3">
          <Folder size={12} className="shrink-0" />
          <span className="min-w-0 flex-1 truncate font-mono" title={maskPrivacyPath(s.downloadDir, s.privacyMode)}>
            {maskPrivacyPath(s.downloadDir, s.privacyMode)}
          </span>
          <button type="button" className="shrink-0 font-medium text-accent-fg hover:underline" onClick={() => s.openSettings('downloads')}>
            {t('inspector.changeDir')}
          </button>
        </div>
      </div>
    )
  }
  const pct = task.total ? task.received / task.total : 0
  const frame = 'rounded-xl border p-3.5'
  const resolvedPath = task.localPath || filePath(media, s.downloadDir)
  switch (task.status) {
    case 'downloading':
      return (
        <div className={cn(frame, 'border-accent/25 bg-accent/[0.05]')}>
          <div className="flex items-baseline justify-between">
            <span className="font-mono text-[22px] leading-7 font-semibold text-fg tabular-nums">
              {(pct * 100).toFixed(1)}
              <span className="ml-0.5 text-sm text-fg-3">%</span>
            </span>
            <span className="font-mono text-xs text-accent-fg tabular-nums">
              {task.speed > 0 ? formatSpeed(task.speed) : isZh ? '握手分片中…' : 'Connecting chunks…'}
            </span>
          </div>
          <Progress value={pct} status="downloading" resumeAt={task.resumeAt} size="sm" className="mt-2" />
          <div className="mt-2 flex justify-between text-micro text-fg-3 tabular-nums">
            <span>
              {formatBytes(task.received)} / {formatBytes(task.total)}
            </span>
            <span>
              {task.speed > 0
                ? isZh
                  ? `剩余 ${formatEtaWords((task.total - task.received) / Math.max(task.speed, 1), locale)}`
                  : `ETA ${formatEtaWords((task.total - task.received) / Math.max(task.speed, 1), locale)}`
                : isZh
                  ? `${task.activeWorkers ?? s.workersPerTask} 连接并发`
                  : `${task.activeWorkers ?? s.workersPerTask} connections`}
            </span>
          </div>
          <div className="mt-3 flex flex-wrap gap-1.5">
            <Button size="sm" icon={Pause} onClick={() => s.pause(task.id)} className="min-w-[84px] flex-1">
              {isZh ? '暂停' : 'Pause'}
            </Button>
            <Button size="sm" variant="ghost" icon={X} onClick={() => s.cancel(task.id)}>
              {isZh ? '取消' : 'Cancel'}
            </Button>
            <Button size="sm" variant="ghost" iconRight={ArrowRight} onClick={() => s.navigate('downloads')}>
              {t('nav.downloads')}
            </Button>
          </div>
        </div>
      )
    case 'queued':
      return (
        <div className={cn(frame, 'border-line-strong bg-tint-1')}>
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-2 text-body font-medium text-fg">
              <Clock size={15} className="text-fg-3" />
              排队中 · 第 {Math.max(1, qPos)} 位
            </span>
            <Chip size="xs">同时下载上限 {s.concurrency}</Chip>
          </div>
          <Progress value={pct} status="queued" size="sm" className="mt-3" />
          <p className="mt-2 text-micro text-fg-3">前方任务完成后将自动开始。</p>
          <div className="mt-3 flex flex-wrap gap-1.5">
            <Button size="sm" icon={Play} onClick={() => s.prioritize(task.id)} className="min-w-[84px] flex-1">
              排到队首
            </Button>
            <Button size="sm" variant="ghost" icon={X} onClick={() => s.cancel(task.id)}>
              取消
            </Button>
          </div>
        </div>
      )
    case 'paused':
      return (
        <div className={cn(frame, 'border-line-strong bg-tint-1')}>
          <div className="flex items-center justify-between">
            <span className="text-body font-medium text-fg">已暂停 · {(pct * 100).toFixed(1)}%</span>
            {task.interrupted && (
              <Chip tone="warn" size="xs" icon={History}>
                上次未完成
              </Chip>
            )}
          </div>
          <Progress value={pct} status="paused" size="sm" className="mt-3" />
          <p className="mt-2 text-micro text-fg-3">
            已保存 {formatBytes(task.received)}（`.resume.json` 位图已落盘），继续将从断点续传。
          </p>
          <div className="mt-3 flex flex-wrap gap-1.5">
            <Button size="sm" variant="primary" icon={Play} onClick={() => s.resume(task.id)} className="min-w-[84px] flex-1">
              继续下载
            </Button>
            <Button size="sm" variant="ghost" icon={X} onClick={() => s.cancel(task.id)}>
              取消
            </Button>
          </div>
        </div>
      )
    case 'failed':
      return (
        <div className={cn(frame, 'border-bad/25 bg-bad/[0.05]')}>
          <div className="flex items-center gap-2 text-body font-medium text-fg">
            <CircleAlert size={15} className="text-bad" />
            下载失败
          </div>
          <p className="mt-1.5 text-micro text-fg-2">{task.error}</p>
          <Progress value={pct} status="failed" size="sm" className="mt-3" />
          <p className="mt-2 text-micro text-fg-3">已下载的 {Math.floor(pct * 100)}% 已保留，重试将从断点继续。</p>
          <div className="mt-3 flex gap-1.5">
            <Button size="sm" variant="primary" icon={RotateCw} onClick={() => s.resume(task.id)} className="flex-1">
              重试
            </Button>
            <Button size="sm" variant="ghost" onClick={() => s.openSettings('network')}>
              检查网络设置
            </Button>
          </div>
        </div>
      )
    case 'done':
      return (
        <div className={cn(frame, 'border-ok/20 bg-ok/[0.05]')}>
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 text-body font-medium text-fg">
              <CircleCheck size={15} className="text-ok" />
              {t('inspector.downloaded')}
            </div>
            <button
              type="button"
              onClick={() => s.openSettings('downloads')}
              className="text-[11px] font-medium text-accent-fg hover:underline"
            >
              {t('inspector.changeDir')}
            </button>
          </div>
          <p className="mt-1.5 truncate font-mono text-[11.5px] text-fg-3 select-text" title={maskPrivacyPath(resolvedPath, s.privacyMode)}>
            {maskPrivacyPath(resolvedPath, s.privacyMode)}
          </p>
          <div className="mt-3 flex gap-1.5">
            <Button size="sm" icon={Play} onClick={() => s.openFile(media, resolvedPath)} className="flex-1">
              {t('inspector.openFile')}
            </Button>
            <Button size="sm" icon={FolderOpen} onClick={() => s.reveal(resolvedPath)} className="flex-1">
              {t('inspector.openFolder')}
            </Button>
          </div>
          {s.isMobileOs && (
            <div className="mt-2 flex gap-1.5">
              <Button
                size="sm"
                variant="secondary"
                icon={Smartphone}
                onClick={() => onExportPublic(resolvedPath)}
                className="flex-1"
              >
                {t('inspector.savePublic')}
              </Button>
            </div>
          )}
        </div>
      )
  }
}

function PlayerButton({ media }: { media: MediaItem }) {
  const s = useAppStore()
  const { t } = useI18n()
  const list = s.detectedPlayers.length
    ? s.detectedPlayers
    : [
        { id: 'potplayer' as const, name: 'PotPlayer', path: null, installed: false },
        { id: 'vlc' as const, name: 'VLC', path: null, installed: false },
        { id: 'mpv' as const, name: 'MPV', path: null, installed: false },
        { id: 'system' as const, name: 'System Player', path: null, installed: true },
      ]

  const useInternal = s.settings.default_play_mode !== 'external'

  return (
    <div className="flex min-w-[210px] flex-[2_1_210px]">
      <Tooltip label={useInternal ? t('inspector.playInternal') : `${PLAYER_NAMES[s.player]}`} className="min-w-0 flex-1">
        <Button icon={MonitorPlay} onClick={() => s.playMedia(media)} className="w-full !rounded-r-none">
          {useInternal ? t('inspector.playInternal') : t('inspector.playExternal')}
        </Button>
      </Tooltip>
      <Dropdown
        width={256}
        trigger={({ toggle, open }) => (
          <button
            type="button"
            onClick={toggle}
            title={useInternal ? t('inspector.modeBuiltIn') : PLAYER_NAMES[s.player]}
            className={cn(
              'flex h-8 max-w-[116px] shrink-0 items-center gap-1 rounded-r-lg border border-l-0 border-line-strong bg-raised px-2 text-micro text-fg-3 transition-colors hover:bg-hover hover:text-fg-2',
              open && 'bg-hover text-fg-2',
            )}
          >
            <span className="truncate">{useInternal ? t('inspector.modeBuiltIn') : PLAYER_NAMES[s.player]}</span>
            <ChevronDown size={12} className="shrink-0" />
          </button>
        )}
      >
        {(close) => (
          <>
            <MenuLabel>立即播放方式</MenuLabel>
            <MenuItem
              icon={Play}
              onClick={() => {
                s.playMedia(media, 'internal', false)
                close()
              }}
            >
              程序内影院边下边播
            </MenuItem>
            <MenuItem
              icon={MonitorPlay}
              onClick={() => {
                s.playMedia(media, 'internal', true)
                close()
              }}
            >
              右下角小窗悬浮播放
            </MenuItem>
            <MenuItem
              icon={ExternalLink}
              onClick={() => {
                s.playMedia(media, 'external')
                close()
              }}
            >
              立即用 {PLAYER_NAMES[s.player]} 外部播放
            </MenuItem>
            <MenuSeparator />
            <MenuLabel>切换外部播放器</MenuLabel>
            {list.map((p) => {
              const custom = s.settings.custom_player_paths[p.id]
              const pathHint = custom || p.path || (p.id === 'system' ? '系统关联应用' : '未在本机默认路径检测到（点击仍可回退系统打开）')
              return (
                <MenuItem
                  key={p.id}
                  active={s.player === p.id}
                  hint={pathHint}
                  trailing={s.player === p.id ? <Check size={14} className="text-accent-fg" /> : undefined}
                  onClick={() => {
                    s.setPlayer(p.id)
                    s.playMedia(media, 'external')
                    close()
                  }}
                >
                  {p.name}
                </MenuItem>
              )
            })}
          </>
        )}
      </Dropdown>
    </div>
  )
}

function StreamField({ media }: { media: MediaItem }) {
  const s = useAppStore()
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const url = media.loopbackStreamUrl
  const [copied, flag] = useFlag()
  const isTg = media.platform === 'telegram'
  return (
    <div>
      <div className="mb-1.5 flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
        <span className="text-xs font-medium text-fg-2">
          {isTg ? (isZh ? '本机 HTTP 206 流地址' : 'Local HTTP 206 Stream URL') : isZh ? '直连音视频流地址' : 'Direct Media Stream URL'}
        </span>
        <span className="flex items-center gap-1.5 text-micro text-fg-3">
          <StatusDot tone={url ? 'ok' : 'idle'} />
          {url
            ? isTg
              ? isZh
                ? '流服务运行中'
                : 'Stream Ready'
              : isZh
                ? '直链已就绪'
                : 'Direct URL Ready'
            : isTg
              ? isZh
                ? '等待解析'
                : 'Pending Resolve'
              : isZh
                ? '分轨音视频需下载后合并播放'
                : 'Separate A/V tracks — download to mux'}
        </span>
      </div>
      <div className="flex h-9 items-center gap-1 rounded-lg border border-line-strong bg-surface/90 pr-1 pl-2.5">
        <span className="min-w-0 flex-1 truncate font-mono text-[11.5px] text-fg-2 select-text">
          {url
            ? maskPrivacyUrl(url, s.privacyMode)
            : (isTg
              ? isZh
                ? '点击右上角菜单「重新解析」以签发本机流会话'
                : 'Use menu "Re-resolve" to issue a local stream session'
              : isZh
                ? '该平台高清视频采用音视频分轨传输，请点击上方按钮高速下载合并'
                : 'High-res video uses separate A/V streams — click above to download & mux')}
        </span>
        {url && (
          <Button
            size="xs"
            variant={copied ? 'subtle' : 'ghost'}
            icon={copied ? Check : Copy}
            onClick={() => {
              void copyText(url)
              flag()
            }}
            className={copied ? '!text-ok' : undefined}
          >
            {copied ? (isZh ? '已复制' : 'Copied') : isZh ? '复制' : 'Copy'}
          </Button>
        )}
      </div>
      <p className="mt-1.5 text-micro text-fg-3">
        {isZh ? '可粘贴到 PotPlayer、VLC、MPV 等任意支持 HTTP Range 的播放器' : 'Paste into PotPlayer, VLC, MPV, or any HTTP Range player'}
      </p>
    </div>
  )
}

function CopyIconButton({ text, label }: { text: string; label: string }) {
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const [copied, flag] = useFlag()
  return (
    <IconButton
      icon={copied ? Check : Link2}
      label={copied ? (isZh ? '已复制' : 'Copied') : label}
      iconClassName={copied ? 'text-ok' : undefined}
      onClick={() => {
        void copyText(text)
        flag()
      }}
    />
  )
}

function Section({ title, children }: { title: ReactNode; children: ReactNode }) {
  return (
    <section className="border-t border-line px-4 py-4">
      <h3 className="mb-3 flex items-center gap-1.5 text-micro font-medium text-fg-3">{title}</h3>
      <dl className="space-y-2.5">{children}</dl>
    </section>
  )
}

function Row({ label, children, mono }: { label: string; children: ReactNode; mono?: boolean }) {
  return (
    <div className="flex gap-3 text-xs">
      <dt className="min-w-16 max-w-24 shrink-0 break-words text-fg-3">{label}</dt>
      <dd className={cn('min-w-0 flex-1 break-all text-fg-2', mono && 'font-mono text-[11.5px]')}>{children}</dd>
    </div>
  )
}
