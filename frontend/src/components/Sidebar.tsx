import { memo, useMemo, useState, type ReactNode } from 'react'
import { ArrowDownToLine, Bookmark, ChevronDown, ChevronRight, Globe, LayoutGrid, Megaphone, MessageCircle, PanelLeftClose, PanelLeftOpen, Plus, RefreshCw, Settings, Users, Wifi, type LucideIcon } from 'lucide-react'
import { IconButton, Progress, SectionLabel, Sparkline, StatusDot, Tooltip } from '@/components/ui'
import { useMedia } from '@/lib/hooks'
import { useI18n } from '@/lib/i18n'
import {
  DOMESTIC_EXTERNAL_LIVE,
  FEATURED_DOMESTIC_IDS,
  FEATURED_OVERSEAS_IDS,
  isDomesticExternalPlatform,
  isOverseasExternalPlatform,
  LIVE_PLATFORMS,
  OVERSEAS_EXTERNAL_LIVE,
  PlatformGlyph,
  platformDisplayName,
} from '@/lib/platforms'
import { maskPrivacySource } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { useActiveTaskCount, useAppStore, useTasks } from '@/store'
import type { PlatformId, SourceKind } from '@/types'

const MB = 1024 ** 2
export const SOURCE_ICON: Record<SourceKind, LucideIcon> = {
  channel: Megaphone,
  group: Users,
  saved: Bookmark,
  chat: MessageCircle,
}

export const Sidebar = memo(function Sidebar() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const mediaWide = useMedia('(min-width: 1180px)')
  const wide = mediaWide && !s.sidebarCollapsed
  const badge = useActiveTaskCount()
  const [domesticCollapsed, setDomesticCollapsed] = useState(false)
  const [overseasCollapsed, setOverseasCollapsed] = useState(false)

  const activeScopeIds = s.workbenchScope === 'history' ? s.historyMediaIds : s.currentMediaIds
  const showCounts = s.workbenchScope !== 'history' || !s.privacyMode

  const savedCount = useMemo(
    () =>
      activeScopeIds.reduce((n, id) => {
        const m = s.mediaById[id]
        return m && m.platform === 'telegram' && m.source.kind === 'saved' ? n + 1 : n
      }, 0),
    [activeScopeIds, s.mediaById],
  )
  const sources = useMemo(() => {
    const map = new Map<string, { handle: string; name: string; kind: SourceKind; count: number }>()
    for (const id of activeScopeIds) {
      const m = s.mediaById[id]
      if (!m || m.platform !== 'telegram' || m.source.kind === 'saved') continue
      const cur = map.get(m.source.handle)
      if (cur) cur.count++
      else map.set(m.source.handle, { ...m.source, count: 1 })
    }
    return [...map.values()]
  }, [activeScopeIds, s.mediaById])

  const externalCounts = useMemo(() => {
    const map = new Map<PlatformId, number>()
    for (const id of activeScopeIds) {
      const m = s.mediaById[id]
      if (!m || m.platform === 'telegram') continue
      map.set(m.platform, (map.get(m.platform) ?? 0) + 1)
    }
    return map
  }, [activeScopeIds, s.mediaById])

  const domesticPlatforms = useMemo(
    () =>
      DOMESTIC_EXTERNAL_LIVE.filter(
        (p) => externalCounts.has(p.id) || FEATURED_DOMESTIC_IDS.includes(p.id),
      ),
    [externalCounts],
  )
  const overseasPlatforms = useMemo(
    () =>
      OVERSEAS_EXTERNAL_LIVE.filter(
        (p) => externalCounts.has(p.id) || FEATURED_OVERSEAS_IDS.includes(p.id),
      ),
    [externalCounts],
  )
  let domesticTotal = 0
  let overseasTotal = 0
  for (const [platform, count] of externalCounts) {
    if (isDomesticExternalPlatform(platform)) domesticTotal += count
    if (isOverseasExternalPlatform(platform)) overseasTotal += count
  }

  return (
    <nav className={cn('flex shrink-0 flex-col border-r border-line bg-panel transition-[width] duration-200', wide ? 'w-[224px]' : 'w-[68px]')}>
      <div className={cn('flex items-center px-2.5 pt-2.5 pb-1', wide ? 'justify-between' : 'justify-center')}>
        {wide && <span className="px-1.5 text-[10.5px] font-semibold tracking-wider text-fg-3 uppercase">导航</span>}
        <IconButton
          size="xs"
          icon={wide ? PanelLeftClose : PanelLeftOpen}
          label={wide ? '收起侧栏' : '展开侧栏'}
          tooltipSide="right"
          onClick={s.toggleSidebarCollapsed}
        />
      </div>
      <div className="space-y-1 p-2.5 pt-1">
        <NavItem wide={wide} icon={LayoutGrid} label={t('nav.workbench')} active={s.view === 'workbench'} onClick={() => s.navigate('workbench')} />
        <NavItem
          wide={wide}
          icon={ArrowDownToLine}
          label={t('nav.downloads')}
          active={s.view === 'downloads'}
          onClick={() => s.navigate('downloads')}
          badge={badge || undefined}
        />
      </div>
      <div className="mx-3 h-px bg-line" />

      <div className="flex-1 overflow-x-hidden overflow-y-auto p-2.5">
        {wide ? (
          <>
            <SectionLabel
              action={
                <div className="flex items-center gap-0.5">
                  <IconButton size="xs" icon={Users} label="浏览已加入群组/频道视频" onClick={s.openChatBrowser} />
                  <IconButton size="xs" icon={Plus} label="连接设置" onClick={() => s.openSettings('accounts')} />
                </div>
              }
            >
              {t('sidebar.sources')}
            </SectionLabel>
            <button
              type="button"
              onClick={() => {
                const fk = 'platform:telegram'
                s.setSourceFilter(s.sourceFilter === fk ? null : fk)
                s.navigate('workbench')
              }}
              className={cn(
                'flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-start text-body transition-colors',
                s.sourceFilter === 'platform:telegram' ? 'bg-tint-2 text-fg' : 'hover:bg-tint-1',
              )}
            >
              <PlatformGlyph id="telegram" size={16} />
              <span className="flex-1 font-medium text-fg">Telegram</span>
              {s.account ? (
                <span className="flex items-center gap-1.5 text-micro text-fg-3">
                  <StatusDot tone="ok" />
                  {t('titlebar.connected')}
                </span>
              ) : (
                <span className="text-micro text-fg-3">{t('sidebar.notLoggedIn')}</span>
              )}
            </button>
            <div className="ml-[17px] space-y-px border-l border-line pl-2">
              <SourceItem
                icon={LayoutGrid}
                label={t('sidebar.allVideos')}
                count={showCounts ? activeScopeIds.length : undefined}
                active={!s.sourceFilter}
                onClick={() => {
                  s.setSourceFilter(null)
                  s.navigate('workbench')
                }}
              />
              <SourceItem
                icon={Bookmark}
                label={t('sidebar.saved')}
                count={showCounts ? savedCount : undefined}
                active={s.sourceFilter === 'saved'}
                onClick={() => {
                  s.setSourceFilter('saved')
                  s.navigate('workbench')
                }}
                trailing={
                  <IconButton
                    size="xs"
                    icon={RefreshCw}
                    label="同步我的收藏夹"
                    iconClassName={s.syncing ? 'animate-spin' : undefined}
                    className={cn(!s.syncing && 'opacity-0 group-hover:opacity-100 focus-visible:opacity-100')}
                    onClick={(e) => {
                      e.stopPropagation()
                      s.syncSaved()
                    }}
                  />
                }
              />
              {sources.map((src) => (
                <SourceItem
                  key={src.handle}
                  icon={SOURCE_ICON[src.kind]}
                  label={maskPrivacySource(src.name, s.privacyMode)}
                  sub={s.privacyMode ? '•••' : src.handle}
                  count={showCounts ? src.count : undefined}
                  active={s.sourceFilter === src.handle}
                  onClick={() => {
                    s.setSourceFilter(src.handle)
                    s.navigate('workbench')
                  }}
                />
              ))}
            </div>

            <div className="mt-5">
              <div className="flex h-7 items-center gap-1 px-1">
                <button
                  type="button"
                  onClick={() => {
                    s.setSourceFilter(s.sourceFilter === 'region:domestic' ? null : 'region:domestic')
                    s.navigate('workbench')
                  }}
                  className={cn(
                    'flex min-w-0 flex-1 items-center gap-1.5 rounded-md px-1.5 py-0.5 text-start text-micro font-medium transition-colors',
                    s.sourceFilter === 'region:domestic' ? 'bg-tint-2 text-fg' : 'text-fg-3 hover:bg-tint-1 hover:text-fg-2',
                  )}
                >
                  <span className="truncate">{t('sidebar.domesticPlatforms')}</span>
                  <span className="shrink-0 rounded bg-ok/12 px-1 py-px text-[9.5px] font-medium text-ok">
                    {t('sidebar.directTag')}
                  </span>
                  {showCounts && domesticTotal > 0 && (
                  <span className={cn('ms-auto font-mono text-[10px] tabular-nums', s.sourceFilter === 'region:domestic' ? 'text-fg-2' : 'text-fg-3')}>
                      {domesticTotal}
                    </span>
                  )}
                </button>
                <IconButton
                  size="xs"
                  icon={domesticCollapsed ? ChevronRight : ChevronDown}
                  label={domesticCollapsed ? '展开国内平台' : '折叠国内平台'}
                  onClick={() => setDomesticCollapsed((c) => !c)}
                />
              </div>
              {!domesticCollapsed && (
                <div className="mt-0.5 space-y-px">
                  {domesticPlatforms.map((p) => {
                    const cnt = externalCounts.get(p.id) ?? 0
                    const filterKey = `platform:${p.id}`
                    const active = s.sourceFilter === filterKey
                    return (
                      <Tooltip key={p.id} label={`${p.name} · ${p.blurb}`} side="right" className="flex w-full">
                        <button
                          type="button"
                          onClick={() => {
                            s.setSourceFilter(active ? null : filterKey)
                            s.navigate('workbench')
                          }}
                          className={cn(
                            'flex h-7 w-full items-center gap-2.5 rounded-lg px-2.5 text-start text-xs transition-colors',
                            active ? 'bg-tint-2 text-fg' : 'text-fg-2 hover:bg-tint-1 hover:text-fg',
                          )}
                        >
                          <PlatformGlyph id={p.id} size={15} />
                          <span className="min-w-0 flex-1 truncate">{platformDisplayName(p.id, locale)}</span>
                          {showCounts && cnt > 0 && (
                            <span className="min-w-4 text-right font-mono text-micro text-fg-3 tabular-nums">{cnt}</span>
                          )}
                        </button>
                      </Tooltip>
                    )
                  })}
                </div>
              )}
            </div>

            <div className="mt-4">
              <div className="flex h-7 items-center gap-1 px-1">
                <button
                  type="button"
                  onClick={() => {
                    s.setSourceFilter(s.sourceFilter === 'region:overseas' ? null : 'region:overseas')
                    s.navigate('workbench')
                  }}
                  className={cn(
                    'flex min-w-0 flex-1 items-center gap-1.5 rounded-md px-1.5 py-0.5 text-start text-micro font-medium transition-colors',
                    s.sourceFilter === 'region:overseas' ? 'bg-tint-2 text-fg' : 'text-fg-3 hover:bg-tint-1 hover:text-fg-2',
                  )}
                >
                  <span className="truncate">{t('sidebar.overseasPlatforms')}</span>
                  <span className="shrink-0 rounded bg-accent/14 px-1 py-px text-[9.5px] font-medium text-accent-fg">
                    {t('sidebar.proxyTag')}
                  </span>
                  {showCounts && overseasTotal > 0 && (
                  <span className={cn('ms-auto font-mono text-[10px] tabular-nums', s.sourceFilter === 'region:overseas' ? 'text-fg-2' : 'text-fg-3')}>
                      {overseasTotal}
                    </span>
                  )}
                </button>
                <IconButton size="xs" icon={Settings} label="多平台与 Cookie 设置" onClick={() => s.openSettings('accounts')} />
                <IconButton
                  size="xs"
                  icon={overseasCollapsed ? ChevronRight : ChevronDown}
                  label={overseasCollapsed ? '展开海外平台' : '折叠海外平台'}
                  onClick={() => setOverseasCollapsed((c) => !c)}
                />
              </div>
              {!overseasCollapsed && (
                <div className="mt-0.5 space-y-px">
                  {overseasPlatforms.map((p) => {
                    const cnt = externalCounts.get(p.id) ?? 0
                    const filterKey = `platform:${p.id}`
                    const active = s.sourceFilter === filterKey
                    return (
                      <Tooltip key={p.id} label={`${p.name} · ${p.blurb}`} side="right" className="flex w-full">
                        <button
                          type="button"
                          onClick={() => {
                            s.setSourceFilter(active ? null : filterKey)
                            s.navigate('workbench')
                          }}
                          className={cn(
                            'flex h-7 w-full items-center gap-2.5 rounded-lg px-2.5 text-start text-xs transition-colors',
                            active ? 'bg-tint-2 text-fg' : 'text-fg-2 hover:bg-tint-1 hover:text-fg',
                          )}
                        >
                          <PlatformGlyph id={p.id} size={15} />
                          <span className="min-w-0 flex-1 truncate">{platformDisplayName(p.id, locale)}</span>
                          {showCounts && cnt > 0 && (
                            <span className="min-w-4 text-right font-mono text-micro text-fg-3 tabular-nums">{cnt}</span>
                          )}
                        </button>
                      </Tooltip>
                    )
                  })}
                  {(externalCounts.get('web') ?? 0) > 0 && (
                    <button
                      type="button"
                      onClick={() => {
                        s.setSourceFilter(s.sourceFilter === 'platform:web' ? null : 'platform:web')
                        s.navigate('workbench')
                      }}
                      className={cn(
                        'flex h-7 w-full items-center gap-2.5 rounded-lg px-2.5 text-start text-xs transition-colors',
                        s.sourceFilter === 'platform:web' ? 'bg-tint-2 text-fg' : 'text-fg-2 hover:bg-tint-1 hover:text-fg',
                      )}
                    >
                      <PlatformGlyph id="web" size={15} />
                      <span className="min-w-0 flex-1 truncate">{platformDisplayName('web', locale)}</span>
                      {showCounts && <span className="min-w-4 text-right font-mono text-micro text-fg-3 tabular-nums">{externalCounts.get('web')}</span>}
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => s.openSettings('accounts')}
                    className="flex h-7 w-full items-center gap-2 rounded-lg px-2.5 text-start text-micro text-fg-3 transition-colors hover:bg-tint-1 hover:text-fg-2"
                  >
                    <span className={cn('h-1.5 w-1.5 rounded-full', s.multiPlatform.available ? 'bg-ok' : 'bg-warn')} />
                    <span className="truncate">
                      {s.multiPlatform.available ? t('sidebar.engineReady', { count: LIVE_PLATFORMS.length - 1 }) : t('sidebar.engineSetup')}
                    </span>
                  </button>
                </div>
              )}
            </div>
          </>
        ) : (
          <div className="flex flex-col items-center gap-1">
            <Tooltip label={s.account ? 'Telegram · Connected' : 'Telegram'} side="right">
              <button
                type="button"
                aria-label="Telegram"
                aria-pressed={s.sourceFilter === 'platform:telegram'}
                onClick={() => {
                  const fk = 'platform:telegram'
                  s.setSourceFilter(s.sourceFilter === fk ? null : fk)
                  s.navigate('workbench')
                }}
                className={cn(
                  'group flex h-9 w-9 items-center justify-center rounded-[10px] transition-all duration-200 hover:bg-tint-2',
                  s.sourceFilter === 'platform:telegram' && 'bg-tint-2 ring-1 ring-line-strong',
                )}
              >
                <span className={cn('inline-flex transition-all duration-200', s.sourceFilter === 'platform:telegram' ? 'opacity-100 saturate-100' : 'opacity-75 saturate-[0.65] group-hover:opacity-100 group-hover:saturate-100')}>
                  <PlatformGlyph id="telegram" size={18} />
                </span>
              </button>
            </Tooltip>
            <IconButton
              size="lg"
              icon={Bookmark}
              label={t('sidebar.saved')}
              tooltipSide="right"
              active={s.sourceFilter === 'saved'}
              aria-pressed={s.sourceFilter === 'saved'}
              onClick={() => {
                s.setSourceFilter(s.sourceFilter === 'saved' ? null : 'saved')
                s.navigate('workbench')
              }}
            />
            <div className="my-1 h-px w-6 bg-line" />
            <Tooltip label={`${t('sidebar.domesticPlatforms')} · ${t('sidebar.directTag')}`} side="right">
              <button
                type="button"
                aria-label={`${t('sidebar.domesticPlatforms')} (${t('sidebar.directTag')})`}
                aria-pressed={s.sourceFilter === 'region:domestic'}
                onClick={() => {
                  s.setSourceFilter(s.sourceFilter === 'region:domestic' ? null : 'region:domestic')
                  s.navigate('workbench')
                }}
                className={cn(
                  'flex h-8 w-8 items-center justify-center rounded-lg transition-colors hover:bg-tint-2',
                  s.sourceFilter === 'region:domestic' ? 'bg-tint-2 text-ok' : 'text-fg-3 hover:text-fg-2',
                )}
              >
                <Wifi size={15} />
              </button>
            </Tooltip>
            {domesticPlatforms.map((p) => {
              const fk = `platform:${p.id}`
              const active = s.sourceFilter === fk
              const label = platformDisplayName(p.id, locale)
              return (
                <Tooltip key={p.id} label={`${label} · ${t('sidebar.directTag')}`} side="right">
                  <button
                    type="button"
                    aria-label={`${label} (${t('sidebar.directTag')})`}
                    aria-pressed={active}
                    onClick={() => {
                      s.setSourceFilter(active ? null : fk)
                      s.navigate('workbench')
                    }}
                    className={cn(
                      'group flex h-9 w-9 items-center justify-center rounded-[10px] transition-all duration-200 hover:bg-tint-2',
                      active ? 'bg-tint-2 ring-1 ring-line-strong' : 'bg-tint-1/60',
                    )}
                  >
                    <span className={cn('inline-flex transition-all duration-200', active ? 'opacity-100 saturate-100' : 'opacity-75 saturate-[0.65] group-hover:opacity-100 group-hover:saturate-100')}>
                      <PlatformGlyph id={p.id} size={18} />
                    </span>
                  </button>
                </Tooltip>
              )
            })}
            <div className="my-1 h-px w-6 bg-line" />
            <Tooltip label={`${t('sidebar.overseasPlatforms')} · ${t('sidebar.proxyTag')}`} side="right">
              <button
                type="button"
                aria-label={`${t('sidebar.overseasPlatforms')} (${t('sidebar.proxyTag')})`}
                aria-pressed={s.sourceFilter === 'region:overseas'}
                onClick={() => {
                  s.setSourceFilter(s.sourceFilter === 'region:overseas' ? null : 'region:overseas')
                  s.navigate('workbench')
                }}
                className={cn(
                  'flex h-8 w-8 items-center justify-center rounded-lg transition-colors hover:bg-tint-2',
                  s.sourceFilter === 'region:overseas' ? 'bg-tint-2 text-accent-fg' : 'text-fg-3 hover:text-fg-2',
                )}
              >
                <Globe size={15} />
              </button>
            </Tooltip>
            {overseasPlatforms.map((p) => {
              const fk = `platform:${p.id}`
              const active = s.sourceFilter === fk
              const label = platformDisplayName(p.id, locale)
              return (
                <Tooltip key={p.id} label={`${label} · ${t('sidebar.proxyTag')}`} side="right">
                  <button
                    type="button"
                    aria-label={`${label} (${t('sidebar.proxyTag')})`}
                    aria-pressed={active}
                    onClick={() => {
                      s.setSourceFilter(active ? null : fk)
                      s.navigate('workbench')
                    }}
                    className={cn(
                      'group flex h-9 w-9 items-center justify-center rounded-[10px] transition-all duration-200 hover:bg-tint-2',
                      active ? 'bg-tint-2 ring-1 ring-line-strong' : 'bg-tint-1/60',
                    )}
                  >
                    <span className={cn('inline-flex transition-all duration-200', active ? 'opacity-100 saturate-100' : 'opacity-75 saturate-[0.65] group-hover:opacity-100 group-hover:saturate-100')}>
                      <PlatformGlyph id={p.id} size={18} />
                    </span>
                  </button>
                </Tooltip>
              )
            })}
          </div>
        )}
      </div>

      <TransferWidget wide={wide} />
      <div className="border-t border-line p-2.5">
        <NavItem wide={wide} icon={Settings} label={t('nav.settings')} active={s.view === 'settings'} onClick={() => s.openSettings()} />
      </div>
    </nav>
  )
})

function NavItem({
  wide,
  icon: Icon,
  label,
  active,
  onClick,
  badge,
}: {
  wide: boolean
  icon: LucideIcon
  label: string
  active?: boolean
  onClick: () => void
  badge?: number
}) {
  if (!wide) {
    return (
      <Tooltip label={label} side="right" className="flex w-full justify-center">
        <button
          type="button"
          onClick={onClick}
          aria-label={label}
          className={cn(
            'relative flex h-10 w-10 items-center justify-center rounded-[10px] transition-colors',
            active ? 'bg-tint-2 text-accent-fg' : 'text-fg-3 hover:bg-tint-2 hover:text-fg-2',
          )}
        >
          <Icon size={18} />
          {!!badge && (
            <span className="absolute -top-0.5 -right-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-[var(--color-accent-btn)] px-1 text-[10px] font-semibold text-[var(--color-accent-ink)] tabular-nums">
              {badge}
            </span>
          )}
        </button>
      </Tooltip>
    )
  }
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        'group relative flex h-9 w-full items-center gap-3 rounded-lg px-2.5 text-body transition-colors',
        active ? 'bg-tint-2 text-fg' : 'text-fg-2 hover:bg-tint-1 hover:text-fg',
      )}
    >
      {active && <span className="absolute top-2 bottom-2 -start-2.5 w-[3px] rounded-e-full bg-accent" />}
      <Icon size={17} className={active ? 'text-accent-fg' : 'text-fg-3 group-hover:text-fg-2'} />
      <span className="flex-1 text-start font-medium">{label}</span>
      {!!badge && (
        <span className="rounded-full bg-accent/20 px-1.5 text-micro leading-[18px] font-semibold text-accent-fg tabular-nums">{badge}</span>
      )}
    </button>
  )
}

function SourceItem({
  icon: Icon,
  label,
  sub,
  count,
  active,
  onClick,
  trailing,
}: {
  icon: LucideIcon
  label: string
  sub?: string
  count?: number
  active?: boolean
  onClick: () => void
  trailing?: ReactNode
}) {
  return (
    <div
      title={sub}
      className={cn(
        'group flex h-8 items-center gap-1 rounded-md px-1 text-[12.5px] transition-colors',
        active ? 'bg-tint-2 text-fg' : 'text-fg-2 hover:bg-tint-1 hover:text-fg',
      )}
    >
      <button
        type="button"
        onClick={onClick}
        className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-1 py-1 text-start focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-accent"
      >
        <Icon size={14} className={cn('shrink-0', active ? 'text-accent-fg' : 'text-fg-3')} />
        <span className="min-w-0 flex-1 truncate">{label}</span>
      </button>
      {trailing}
      {count !== undefined && <span className="min-w-4 pr-1 text-right text-micro text-fg-3 tabular-nums">{count}</span>}
    </div>
  )
}

function TransferWidget({ wide }: { wide: boolean }) {
  const s = useAppStore()
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const tasks = useTasks().filter((t) => !s.privacyMode && s.isMediaVisible(t.mediaId))
  const live = tasks.filter((t) => t.status === 'downloading')
  const pending = tasks.filter((t) => t.status === 'downloading' || t.status === 'queued')
  const queued = pending.length - live.length
  const speed = live.reduce((a, t) => a + t.speed, 0)
  const N = 40
  const agg = useMemo(
    () =>
      Array.from({ length: N }, (_, i) =>
        live.reduce((a, t) => {
          const idx = t.history.length - N + i
          return a + (idx >= 0 ? t.history[idx] : 0)
        }, 0),
      ),
    [live],
  )
  const total = pending.reduce((a, t) => a + t.total, 0)
  const received = pending.reduce((a, t) => a + t.received, 0)

  if (!wide) {
    return (
      <Tooltip
        label={
          live.length
            ? isZh
              ? `下载中 ${(speed / MB).toFixed(1)} MB/s`
              : `Downloading ${(speed / MB).toFixed(1)} MB/s`
            : isZh
              ? '没有进行中的下载'
              : 'No active downloads'
        }
        side="right"
        className="flex justify-center pb-2"
      >
        <button type="button" onClick={() => s.setQueueDrawerOpen(true)} className="flex w-11 flex-col items-center gap-0.5 rounded-lg py-1.5 hover:bg-tint-2">
          <ArrowDownToLine size={14} className={live.length ? 'text-accent-fg' : 'text-fg-4'} />
          <span className="font-mono text-[10px] text-fg-3 tabular-nums">{live.length ? (speed / MB).toFixed(1) : '—'}</span>
        </button>
      </Tooltip>
    )
  }

  if (!pending.length) {
    return (
      <button
        type="button"
        onClick={() => s.setQueueDrawerOpen(true)}
        className="mx-2.5 mb-2.5 flex items-center gap-2.5 rounded-xl border border-line bg-surface/80 px-3 py-2.5 text-start text-micro text-fg-3 transition-colors hover:border-line-strong hover:bg-surface"
      >
        <ArrowDownToLine size={14} className="text-fg-4" />
        <span className="flex-1 truncate">{isZh ? '传输队列空闲' : 'Queue idle'}</span>
      </button>
    )
  }

  return (
    <button
      type="button"
      onClick={() => s.setQueueDrawerOpen(true)}
      className="mx-2.5 mb-2.5 rounded-xl border border-line tp-glass-bar p-3 text-start transition-colors hover:border-line-strong"
    >
      <div className="flex items-center justify-between text-micro text-fg-3">
        <span className="flex items-center gap-1.5">
          <ArrowDownToLine size={12} className="text-accent-fg" />
          {isZh ? '传输中' : 'Transferring'}
        </span>
        <span className="tabular-nums">
          {isZh ? `${live.length} 进行 · ${queued} 排队` : `${live.length} active · ${queued} queued`}
        </span>
      </div>
      <div className="mt-1 flex items-end justify-between gap-2">
        <span className="font-mono text-[17px] leading-6 font-semibold text-fg tabular-nums">
          {(speed / MB).toFixed(1)}
          <span className="ml-1 font-sans text-micro font-normal text-fg-3">MB/s</span>
        </span>
        <Sparkline data={agg} width={88} height={24} />
      </div>
      <Progress value={total ? received / total : 0} size="xs" className="mt-2" />
    </button>
  )
}
