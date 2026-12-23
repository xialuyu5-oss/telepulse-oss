import { useEffect, useState, type ReactNode } from 'react'
import {
  ArrowDownToLine,
  Check,
  ExternalLink,
  FolderOpen,
  HardDrive,
  Info,
  LogOut,
  Monitor,
  MonitorPlay,
  Moon,
  Network,
  Plus,
  RefreshCw,
  SlidersHorizontal,
  Sun,
  Trash2,
  UserRound,
  type LucideIcon,
} from 'lucide-react'
import { ProxyPicker, proxyAddress } from '@/components/ProxyPicker'
import { Avatar, Button, Chip, Modal, ModalFooter, ModalHeader, Segmented, StatusDot, Switch, TextInput } from '@/components/ui'
import { backend, proxyConfigToUrl } from '@/lib/backend'
import { formatBytes } from '@/lib/format'
import { LOCALE_OPTIONS, normalizeLocale, useI18n, type MessageKey } from '@/lib/i18n'
import { DC_LOCATION, DOMESTIC_PLATFORMS, OVERSEAS_PLATFORMS, PlatformGlyph, isDomesticExternalPlatform } from '@/lib/platforms'
import { maskPrivacyAccount, maskPrivacyPath, scrubPrivacyDiagnostic } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { PLAYER_NAMES, useAppStore, type SettingsSection } from '@/store'
import type { CacheStatsPayload, PlatformId, PlayerId } from '@/types'

const SECTIONS: { id: SettingsSection; labelKey: MessageKey; icon: LucideIcon }[] = [
  { id: 'general', labelKey: 'settings.general', icon: SlidersHorizontal },
  { id: 'accounts', labelKey: 'settings.accounts', icon: UserRound },
  { id: 'network', labelKey: 'settings.network', icon: Network },
  { id: 'downloads', labelKey: 'settings.downloads', icon: ArrowDownToLine },
  { id: 'player', labelKey: 'settings.player', icon: MonitorPlay },
  { id: 'about', labelKey: 'settings.about', icon: Info },
]

export function Settings() {
  const s = useAppStore()
  const { t } = useI18n()
  const visibleSections = SECTIONS
  return (
    <div className={cn('flex min-h-0 min-w-0 flex-1 animate-fade-in', s.isMobileLayout && 'flex-col')}>
      {s.isMobileLayout ? (
        <nav className="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-line px-3 py-2">
          {visibleSections.map(({ id, labelKey, icon: Icon }) => (
            <button
              key={id}
              type="button"
              onClick={() => s.setSettingsSection(id)}
              className={cn(
                'flex h-8 shrink-0 items-center gap-1.5 rounded-lg px-2.5 text-xs whitespace-nowrap transition-colors',
                s.settingsSection === id ? 'bg-tint-2 font-medium text-fg' : 'text-fg-2 hover:bg-tint-1',
              )}
            >
              <Icon size={14} className={s.settingsSection === id ? 'text-accent-fg' : 'text-fg-3'} />
              {t(labelKey)}
            </button>
          ))}
        </nav>
      ) : (
        <nav className="w-[208px] shrink-0 border-r border-line p-3">
          <div className="px-2.5 pt-2 pb-3 text-xl font-semibold tracking-tight text-fg">{t('settings.title')}</div>
          <div className="space-y-0.5">
            {visibleSections.map(({ id, labelKey, icon: Icon }) => (
              <button
                key={id}
                type="button"
                onClick={() => s.setSettingsSection(id)}
                className={cn(
                  'flex h-9 w-full items-center gap-2.5 rounded-lg px-2.5 text-body transition-colors',
                  s.settingsSection === id ? 'bg-tint-2 font-medium text-fg' : 'text-fg-2 hover:bg-tint-1 hover:text-fg',
                )}
              >
                <Icon size={15} className={s.settingsSection === id ? 'text-accent-fg' : 'text-fg-3'} />
                {t(labelKey)}
              </button>
            ))}
          </div>
        </nav>
      )}
      <div className="min-w-0 flex-1 overflow-y-auto">
        <div key={s.settingsSection} className={cn('mx-auto max-w-[760px] animate-fade-in', s.isMobileLayout ? 'px-4 py-5' : 'px-8 py-7')}>
          {s.settingsSection === 'general' && <General />}
          {s.settingsSection === 'accounts' && <Accounts />}
          {s.settingsSection === 'network' && <NetworkSection />}
          {s.settingsSection === 'downloads' && <DownloadsSection />}
          {s.settingsSection === 'player' && <PlayerSection />}
          {s.settingsSection === 'about' && <About />}
        </div>
      </div>
    </div>
  )
}

function Head({ title, desc }: { title: string; desc: string }) {
  return (
    <div className="mb-6">
      <h1 className="text-xl font-semibold tracking-tight text-fg">{title}</h1>
      <p className="mt-1 text-body text-fg-3">{desc}</p>
    </div>
  )
}

function Group({ title, children, className }: { title?: string; children: ReactNode; className?: string }) {
  return (
    <section className={cn('mb-6', className)}>
      {title && <h2 className="mb-2 px-1 text-xs font-semibold text-fg-2">{title}</h2>}
      <div className="divide-y divide-line rounded-xl border border-line bg-surface">{children}</div>
    </section>
  )
}

function Row({ label, desc, children }: { label: ReactNode; desc?: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2.5 px-4 py-3.5">
      <div className="min-w-[200px] flex-1">
        <div className="text-body text-fg">{label}</div>
        {desc && <div className="mt-0.5 text-micro text-fg-3">{desc}</div>}
      </div>
      {children && <div className="flex max-w-full flex-wrap items-center gap-2">{children}</div>}
    </div>
  )
}

function General() {
  const s = useAppStore()
  const { t } = useI18n()
  const [cacheStats, setCacheStats] = useState<CacheStatsPayload | null>(null)
  const [cleaningCache, setCleaningCache] = useState(false)

  const refreshCache = () => {
    void backend.getCacheStats().then(setCacheStats).catch(() => {})
  }

  useEffect(() => {
    refreshCache()
  }, [])

  const handleClearCache = async () => {
    setCleaningCache(true)
    try {
      const res = await backend.clearAppCache(true)
      setCacheStats(res.stats)
      s.pushToast({
        kind: 'inline',
        tone: 'ok',
        title: `已清理 ${res.removed_files} 个缓存文件`,
        body: `成功释放 ${formatBytes(res.freed_bytes)} 空间（已完成下载的视频成片不受影响）`,
      })
    } catch (e) {
      s.pushToast({ kind: 'inline', tone: 'bad', title: '清理缓存失败', body: String(e) })
    } finally {
      setCleaningCache(false)
    }
  }

  const themes: { id: 'dark' | 'light' | 'system'; label: string; desc: string; icon: LucideIcon }[] = [
    { id: 'dark', label: '深色 Silver Noir', desc: '静奢曜石锌灰控制台', icon: Moon },
    { id: 'light', label: '浅色 Paper Zinc', desc: '纸白雾灰 + 浮层液态玻璃', icon: Sun },
    {
      id: 'system',
      label: '跟随系统',
      desc: `自动匹配 (${s.resolvedTheme === 'light' ? '当前浅色' : '当前深色'})`,
      icon: Monitor,
    },
  ]
  return (
    <>
      <Head title={t('settings.general')} desc="外观、多语言、空间清理与窗口行为" />
      <section className="mb-7">
        <div className="mb-2.5 flex items-center justify-between px-1">
          <h2 className="text-xs font-semibold text-fg-2">外观主题</h2>
          <span className="text-micro text-fg-3">切换即时生效 · 支持降透明度无障碍模式</span>
        </div>
        <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-3">
          {themes.map(({ id, label, desc, icon: Icon }) => {
            const active = s.themeMode === id
            return (
              <button
                key={id}
                type="button"
                aria-pressed={active}
                onClick={() => s.setTheme(id)}
                className={cn(
                  'group overflow-hidden rounded-2xl border bg-surface text-left tp-card-shadow transition-[border-color,box-shadow] duration-150',
                  active ? 'border-fg/80 shadow-[0_0_0_1px_var(--color-fg)]' : 'border-line hover:border-line-strong',
                )}
              >
                <div
                  className={cn(
                    'flex h-20 gap-1.5 p-2.5',
                    id === 'light'
                      ? 'bg-[#fafafa]'
                      : id === 'system'
                        ? 'bg-[linear-gradient(90deg,#0b0b0c_50%,#fafafa_50%)]'
                        : 'bg-[#0b0b0c]',
                  )}
                >
                  <div className={cn('w-8 rounded-md border', id === 'light' ? 'border-black/8 bg-white shadow-xs' : 'border-white/10 bg-[#161618]')} />
                  <div className="flex flex-1 flex-col gap-1.5">
                    <div
                      className={cn(
                        'h-3 rounded border',
                        id === 'light'
                          ? 'border-black/8 bg-white shadow-xs'
                          : id === 'system'
                            ? 'border-black/10 bg-white/90 shadow-xs'
                            : 'border-white/10 bg-[#1c1c1f]',
                      )}
                    />
                    <div className="grid flex-1 grid-cols-3 gap-1.5">
                      {[0, 1, 2].map((k) => (
                        <div
                          key={k}
                          className={cn(
                            'rounded',
                            k === 0
                              ? 'bg-[#3a617e]'
                              : id === 'light'
                                ? 'border border-black/6 bg-white shadow-xs'
                                : id === 'system' && k === 2
                                  ? 'border border-black/8 bg-white shadow-xs'
                                  : 'bg-[#1c1c1f]',
                          )}
                        />
                      ))}
                    </div>
                  </div>
                </div>
                <div className="flex items-start gap-2.5 border-t border-line bg-surface px-3.5 py-2.5 text-fg">
                  <Icon size={14} className={cn('mt-0.5 shrink-0', active ? 'text-fg' : 'text-fg-3')} />
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-body font-medium">{label}</div>
                    <div className="truncate text-[11px] text-fg-3">{desc}</div>
                  </div>
                  {active && <Check size={14} className="mt-0.5 shrink-0 text-fg" />}
                </div>
              </button>
            )
          })}
        </div>
      </section>
      <Group title="启动、多语言与窗口">
        <div className="px-4 py-3.5">
          <div className="text-body text-fg">{t('settings.language')}</div>
          <div className="mt-0.5 text-micro text-fg-3">{t('settings.languageDesc')}</div>
          <div className="mt-3 grid grid-cols-2 gap-2 sm:grid-cols-3 md:grid-cols-4">
            {LOCALE_OPTIONS.map((o) => {
              const active = normalizeLocale(s.settings.language) === o.value
              return (
                <button
                  key={o.value}
                  type="button"
                  onClick={() => s.updateSettings({ language: o.value })}
                  className={cn(
                    'flex items-center justify-between gap-2 rounded-lg border px-2.5 py-2 text-left transition-colors',
                    active
                      ? 'border-fg/60 bg-tint-2 text-fg'
                      : 'border-line bg-tint-1 text-fg-2 hover:border-line-strong hover:bg-tint-2',
                  )}
                >
                  <div className="min-w-0">
                    <div className="truncate text-xs font-medium">
                      {o.value.startsWith('zh') ? o.label : `${o.label} · ${o.cnName}`}
                    </div>
                    <div className="truncate text-[10px] text-fg-3">{o.region}</div>
                  </div>
                  {active && <Check size={13} className="shrink-0 text-accent-fg" />}
                </button>
              )
            })}
          </div>
        </div>
        <Row label="启动时恢复未完成的下载" desc="重启应用后自动校验 `.resume.json` 断点并列出未完成任务">
          <Switch
            checked={s.settings.auto_resume_list}
            onChange={(v) => s.updateSettings({ auto_resume_list: v })}
            label="启动时恢复未完成的下载"
          />
        </Row>
        <Row label="点击关闭按钮时">
          <Segmented
            size="xs"
            value={s.settings.close_behavior === 'minimize' ? 'minimize' : 'quit'}
            onChange={(v) => s.updateSettings({ close_behavior: v })}
            options={[
              { value: 'minimize', label: '最小化窗口' },
              { value: 'quit', label: '退出程序' },
            ]}
          />
        </Row>
        <Row label="监听剪贴板 (Ctrl+V)" desc="在工作台按 Ctrl+V 自动识别并立即解析剪贴板链接">
          <Switch
            checked={s.settings.clipboard_watch}
            onChange={(v) => s.updateSettings({ clipboard_watch: v })}
            label="监听剪贴板"
          />
        </Row>
        <Row label="下载完成弹出通知" desc="每次仅保留最新 1 条通知，不会在右下角堆叠弹出；关闭后静默落盘">
          <Switch
            checked={s.notify}
            onChange={s.setNotify}
            label="下载完成弹出通知"
          />
        </Row>
      </Group>

      <Group title="隐私与老板键 (一键隐藏)">
        <Row label="隐私模式 (Ctrl+Shift+P)" desc="模糊全部封面缩略图，打码标题、文件名、群组来源与账号，并将窗口标题伪装为 Workspace Notes">
          <Switch
            checked={s.settings.privacy_mode}
            onChange={(v) => s.updateSettings({ privacy_mode: v })}
            label="隐私模式"
          />
        </Row>
        <Row label="悬停临时预览封面" desc="隐私模式下鼠标悬停卡片时临时清晰显示封面">
          <Switch
            checked={s.settings.privacy_hover_peek}
            onChange={(v) => s.updateSettings({ privacy_hover_peek: v })}
            label="悬停临时预览封面"
          />
        </Row>
        {!s.isMobileOs && (
          <>
            {(!s.platformOs || s.platformOs === 'windows') && (
              <Row label="全局老板键 (一键隐藏/恢复)" desc="全局快捷键可一键隐藏窗口并静音播放；再次按下或重新运行程序即可恢复显示">
                <Segmented
                  size="xs"
                  value={s.settings.boss_hotkey || 'Alt+Q'}
                  onChange={(v) => s.updateSettings({ boss_hotkey: v })}
                  options={[
                    { value: 'Alt+Q', label: 'Alt+Q' },
                    { value: 'Alt+Z', label: 'Alt+Z' },
                    { value: 'Ctrl+Shift+H', label: 'Ctrl+Shift+H' },
                    { value: 'Alt+Backquote', label: 'Alt+`' },
                    { value: 'none', label: '禁用' },
                  ]}
                />
              </Row>
            )}
            <Row
              label={(!s.platformOs || s.platformOs === 'windows') ? '一键隐藏时自动开启隐私模式' : '一键最小化时自动开启隐私模式'}
              desc={(!s.platformOs || s.platformOs === 'windows') ? '触发老板键或点击标题栏「隐藏」时自动进入隐私模式' : '点击标题栏「隐藏」最小化并静音时自动进入隐私模式'}
            >
              <Switch
                checked={s.settings.boss_auto_privacy}
                onChange={(v) => s.updateSettings({ boss_auto_privacy: v })}
                label="一键隐藏时自动开启隐私模式"
              />
            </Row>
          </>
        )}
      </Group>

      <Group title={t('settings.cacheTitle')}>
        <Row
          label={
            <span className="flex items-center gap-2">
              <HardDrive size={15} className="text-accent-fg" />
              可安全释放的缓存空间
            </span>
          }
          desc={
            cacheStats
              ? `${t('settings.cacheThumbs')} ${formatBytes(cacheStats.thumb_bytes)} (${cacheStats.thumb_files}) · ${t('settings.cacheTemp')} ${formatBytes(cacheStats.temp_import_bytes)} (${cacheStats.temp_import_files}) · ${t('settings.cacheParts')} ${formatBytes(cacheStats.incomplete_part_bytes)} (${cacheStats.incomplete_part_files})`
              : t('settings.cacheDesc')
          }
        >
          <Chip tone={cacheStats && cacheStats.reclaimable_bytes > 0 ? 'accent' : 'ok'} size="xs">
            {cacheStats ? formatBytes(cacheStats.reclaimable_bytes) : '扫描中…'}
          </Chip>
          <Button size="xs" variant="ghost" icon={RefreshCw} onClick={refreshCache}>
            刷新
          </Button>
          <Button
            size="sm"
            variant="subtle"
            icon={Trash2}
            loading={cleaningCache}
            disabled={!cacheStats || cacheStats.reclaimable_bytes === 0}
            onClick={() => void handleClearCache()}
          >
            {t('settings.cacheCleanBtn')}
          </Button>
        </Row>
        {cacheStats && (
          <Row
            label="已下载成片目录（受保护，清理缓存绝不误删）"
            desc={
              <span className="font-mono">
                {cacheStats.download_dir} · 共 {cacheStats.completed_video_files} 个文件 ({formatBytes(cacheStats.completed_video_bytes)})
              </span>
            }
          >
            <Button size="xs" icon={FolderOpen} onClick={() => s.reveal(cacheStats.download_dir)}>
              打开下载目录
            </Button>
          </Row>
        )}
      </Group>
    </>
  )
}

function maskHash(hash?: string) {
  if (!hash) return '未配置'
  if (hash.length <= 8) return '••••••••'
  return `${hash.slice(0, 4)}••••••••••••••••••••••••${hash.slice(-4)}`
}

const PER_PLATFORM_COOKIE_TARGETS: { id: PlatformId; name: string; hint: string }[] = [
  { id: 'bilibili', name: '哔哩哔哩', hint: '大会员 / 番剧' },
  { id: 'douyin', name: '抖音', hint: '无水印高清 / 合集' },
  { id: 'xiaohongshu', name: '小红书', hint: '视频笔记 / 原画' },
  { id: 'weibo', name: '微博', hint: '高清视频 / 私密关注' },
  { id: 'youtube', name: 'YouTube', hint: '年龄限制 / 会员' },
  { id: 'x', name: 'X (Twitter)', hint: '敏感 / 关注可见内容' },
  { id: 'tiktok', name: 'TikTok', hint: '原画 / 区域内容' },
  { id: 'instagram', name: 'Instagram', hint: 'Reels / 登录墙' },
  { id: 'twitch', name: 'Twitch', hint: '订阅回放 VOD' },
  { id: 'niconico', name: 'Niconico', hint: '会员画质 / 限制稿件' },
]

const BROWSER_COOKIE_LABELS: Record<string, string> = {
  none: '不使用',
  firefox: 'Firefox',
  edge: 'Edge',
  chrome: 'Chrome',
  brave: 'Brave',
  chromium: 'Chromium',
  vivaldi: 'Vivaldi',
  opera: 'Opera',
  safari: 'Safari',
  file: '全局 cookies.txt',
}

function Accounts() {
  const s = useAppStore()
  const a = s.account
  const [probing, setProbing] = useState(false)
  const mp = s.multiPlatform
  const platformCookies = s.settings.web_platform_cookies || {}
  const configuredPlatformCookieCount = Object.values(platformCookies).filter((v) => v?.trim()).length

  const browserOptionKeys = Array.from(
    new Set([
      'none',
      'firefox',
      'edge',
      'chrome',
      ...mp.detected_browsers.filter((b) => b in BROWSER_COOKIE_LABELS),
      ...(s.settings.web_cookies_browser && s.settings.web_cookies_browser in BROWSER_COOKIE_LABELS
        ? [s.settings.web_cookies_browser]
        : []),
      'file',
    ]),
  )
  const isBrowserProfileMode =
    s.settings.web_cookies_browser !== 'none' && s.settings.web_cookies_browser !== 'file'

  const pickYtDlp = () => {
    void backend.pickExecutable(s.settings.custom_yt_dlp_path || mp.yt_dlp_path || undefined).then((p) => {
      if (!p) return
      s.updateSettings({ custom_yt_dlp_path: p })
      window.setTimeout(() => void s.refreshMultiPlatform(), 150)
    })
  }

  const pickCookies = () => {
    void backend.pickCookiesFile(s.settings.web_cookies_file || undefined).then((p) => {
      if (!p) return
      s.updateSettings({ web_cookies_browser: 'file', web_cookies_file: p })
    })
  }

  const pickPlatformCookie = (platformId: PlatformId) => {
    void backend.pickCookiesFile(platformCookies[platformId] || undefined).then((p) => {
      if (!p) return
      s.updateSettings({
        web_platform_cookies: {
          ...platformCookies,
          [platformId]: p,
        },
      })
    })
  }

  const clearPlatformCookie = (platformId: PlatformId) => {
    const next = { ...platformCookies }
    delete next[platformId]
    s.updateSettings({ web_platform_cookies: next })
  }

  return (
    <>
      <Head
        title="账号与多平台"
        desc={
          s.isMobileOs
            ? 'Telegram 支持多账号独立加密会话与一键切换；同时支持本地视频导入与标准 HTTP(S) 媒体直链。'
            : 'Telegram 支持多账号独立加密会话与一键切换；国内外 29+ 主流视频平台支持最高 1080P 网页画质、浏览器 Profile 与分平台独立 Cookies 隔离。'
        }
      />
      <Group title="Telegram 多账号管理">
        <div className="flex flex-wrap items-center gap-4 px-4 py-4">
          <div className="relative">
            {a ? (
              <Avatar initials={s.privacyMode ? 'PU' : a.initials} size={44} />
            ) : (
              <span className="flex h-11 w-11 items-center justify-center rounded-full border border-dashed border-fg-4">
                <UserRound size={18} className="text-fg-3" />
              </span>
            )}
            <PlatformGlyph id="telegram" size={18} className="absolute -right-1 -bottom-1 rounded-full ring-2 ring-surface" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <span className="text-title font-semibold text-fg">{a ? maskPrivacyAccount(a.name, s.privacyMode) : 'Telegram'}</span>
              {a ? (
                <Chip tone="ok" size="xs">
                  当前已登录
                </Chip>
              ) : (
                <Chip size="xs">未登录</Chip>
              )}
            </div>
            <div className="mt-0.5 text-xs text-fg-3">
              {a
                ? `@${s.privacyMode ? 'hidden_user' : a.username}${!s.privacyMode && a.userId ? ` · ID ${a.userId}` : ''} · DC${a.dc} ${DC_LOCATION[a.dc] ?? ''} · 独立加密会话已保存`
                : s.savedAccounts.length > 0
                  ? `本机已加密保存 ${s.savedAccounts.length} 个账号，可在下方一键恢复`
                  : '登录后才能解析 Telegram 私密群组与收藏夹内容'}
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {a ? (
              <>
                <Button size="sm" icon={Plus} onClick={() => void s.beginAddTelegramAccount()}>
                  添加新账号
                </Button>
                <Button size="sm" variant="danger" icon={LogOut} onClick={s.logout}>
                  退出当前账号
                </Button>
              </>
            ) : (
              <Button size="sm" variant="primary" onClick={() => s.openOnboarding()}>
                登录 Telegram
              </Button>
            )}
          </div>
        </div>
        {s.savedAccounts.length > 0 && (
          <div className="divide-y divide-line border-t border-line bg-tint-1/40">
            {s.savedAccounts.map((acc) => {
              const isCurrent = !!a && a.userId === acc.user_id
              const displayName = acc.display_name || acc.username || `ID ${acc.user_id}`
              return (
                <div key={acc.user_id} className="flex flex-wrap items-center gap-3 px-4 py-2.5 text-xs">
                  <Avatar initials={s.privacyMode ? 'PU' : [...displayName][0]?.toUpperCase() || 'T'} size={28} />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="truncate font-medium text-fg">{maskPrivacyAccount(displayName, s.privacyMode)}</span>
                      {isCurrent && (
                        <Chip tone="ok" size="xs">
                          当前使用
                        </Chip>
                      )}
                    </div>
                    <div className="truncate text-micro text-fg-3">
                      {s.privacyMode
                        ? '已加密隔离存储于本机'
                        : `@${acc.username || `id${acc.user_id}`} · ID ${acc.user_id} · DC${acc.home_dc} ${DC_LOCATION[acc.home_dc] ?? ''}`}
                    </div>
                  </div>
                  {!isCurrent && (
                    <Button size="xs" variant="secondary" icon={RefreshCw} onClick={() => void s.switchTelegramAccount(acc.user_id)}>
                      一键切换
                    </Button>
                  )}
                  <Button
                    size="xs"
                    variant="ghost"
                    icon={Trash2}
                    onClick={() => void s.removeSavedTelegramAccount(acc.user_id)}
                  >
                    {isCurrent ? '退出并移除' : '移除'}
                  </Button>
                </div>
              )
            })}
          </div>
        )}
        <Row
          label="API 凭据"
          desc={
            <span className="font-mono">
              {s.savedConfig
                ? s.privacyMode
                  ? 'api_id •••••• · api_hash ••••••••••'
                  : `api_id ${s.savedConfig.api_id} · api_hash ${maskHash(s.savedConfig.api_hash)}`
                : '尚未填写 api_id / api_hash'}
            </span>
          }
        >
          <Button size="sm" variant="ghost" onClick={() => s.openOnboarding('config')}>
            修改
          </Button>
        </Row>
      </Group>

      <Group title="开源版每日提取额度">
        <Row
          label="当前提取配额"
          desc={`今日已用 ${s.quota.daily_used}/${s.quota.daily_limit} 个独立视频（${s.quota.day_label} · ${s.quota.reset_hint}）`}
        >
          <Chip tone={s.quota.daily_remaining === 0 || s.quota.status_warning ? 'warn' : 'ok'} size="xs">
            剩余 {s.quota.daily_remaining} / {s.quota.daily_limit}
          </Chip>
          {s.quota.status_warning && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                void backend
                  .resetDailyQuotaVault()
                  .then((snap) => {
                    s.applyQuota(snap)
                    s.pushToast({
                      kind: 'inline',
                      tone: 'ok',
                      title: '额度账本已重建修复',
                      body: snap.status_warning ?? '今日额度按已用满锁定，北京时间次日 00:00 自动恢复。',
                    })
                  })
                  .catch((err) => {
                    s.pushToast({
                      kind: 'inline',
                      tone: 'bad',
                      title: '修复额度账本失败',
                      body: scrubPrivacyDiagnostic(String(err), s.privacyMode),
                    })
                  })
              }}
            >
              修复异常账本
            </Button>
          )}
          <Button size="sm" variant="primary" onClick={() => s.setQuotaOpen(true)}>
            查看配额详情
          </Button>
        </Row>
      </Group>

      <>
          <Group title="多平台解析引擎（国内 & 海外）">
            <Row
              label={
                <span className="flex items-center gap-2">
                  <StatusDot tone={mp.available ? 'ok' : 'warn'} />
                  yt-dlp 外部解析核心
                  {mp.yt_dlp_version && (
                    <Chip tone="ok" size="xs">
                      {mp.yt_dlp_version}
                    </Chip>
                  )}
                </span>
              }
              desc={
                <span className="font-mono">
                  {mp.yt_dlp_path ? maskPrivacyPath(mp.yt_dlp_path, s.privacyMode) : '未检测到 yt-dlp.exe（请安装 yt-dlp 或手动指定路径）'} · FFmpeg {mp.ffmpeg_available ? '已就绪' : '缺失'}
                </span>
              }
            >
              <Button
                size="xs"
                variant="ghost"
                icon={RefreshCw}
                loading={probing}
                onClick={() => {
                  setProbing(true)
                  void s.refreshMultiPlatform().finally(() => setProbing(false))
                }}
              >
                重新检测
              </Button>
              <Button size="xs" onClick={pickYtDlp}>
                指定 yt-dlp.exe…
              </Button>
            </Row>
            <Row label="默认网页画质" desc="工作台内仍可针对单条网页视频独立选择清晰度（网页平台格式上限 1080p，Telegram/直链保持原画）">
              <Segmented
                size="xs"
                value={s.settings.web_video_quality}
                onChange={(v) => s.updateSettings({ web_video_quality: v })}
                options={[
                  { value: '1080', label: '1080p' },
                  { value: '720', label: '720p' },
                  { value: '480', label: '480p' },
                ]}
              />
            </Row>
            <Row
              label="代理分流策略"
              desc={
                s.settings.web_proxy_policy === 'auto'
                  ? '智能分流：YouTube / X / TikTok 等海外平台走本机代理，B站 / 抖音 / 小红书等国内平台默认直连'
                  : s.settings.web_proxy_policy === 'always'
                    ? '所有国内外平台统一经由本机代理访问'
                    : '所有平台全部直连（不使用代理）'
              }
            >
              <Segmented
                size="xs"
                value={s.settings.web_proxy_policy}
                onChange={(v) => s.updateSettings({ web_proxy_policy: v })}
                options={[
                  { value: 'auto', label: '智能分流' },
                  { value: 'always', label: '全部走代理' },
                  { value: 'direct', label: '全部直连' },
                ]}
              />
            </Row>
            <Row
              label="全局登录态 Cookies"
              desc="作为未单独绑定平台 cookies.txt 时的兜底登录态（Chrome/Edge 运行中易锁库，推荐 Firefox 或分平台 cookies.txt）"
            >
              <Segmented
                size="xs"
                value={s.settings.web_cookies_browser}
                onChange={(v) =>
                  s.updateSettings({
                    web_cookies_browser: v as typeof s.settings.web_cookies_browser,
                  })
                }
                options={browserOptionKeys.map((k) => ({
                  value: k,
                  label: BROWSER_COOKIE_LABELS[k] || k,
                }))}
              />
            </Row>
            {isBrowserProfileMode && (
              <Row
                label="浏览器多用户配置 (Profile)"
                desc="同一浏览器登录了多个账号时填写配置目录名（留空使用默认 Profile，已严防参数注入）"
              >
                <div className="flex flex-wrap items-center justify-end gap-1.5">
                  {['', 'Default', 'Profile 1', 'Profile 2'].map((preset) => (
                    <Button
                      key={preset || 'auto'}
                      size="xs"
                      variant={!s.privacyMode && (s.settings.web_cookies_profile || '') === preset ? 'primary' : 'ghost'}
                      onClick={() => s.updateSettings({ web_cookies_profile: preset })}
                    >
                      {preset || '默认'}
                    </Button>
                  ))}
                  <TextInput
                    mono
                    type={s.privacyMode ? 'password' : 'text'}
                    value={s.settings.web_cookies_profile || ''}
                    onChange={(e) => s.updateSettings({ web_cookies_profile: e.target.value })}
                    placeholder="如 Profile 1"
                    wrapperClassName="w-36"
                  />
                </div>
              </Row>
            )}
            {s.settings.web_cookies_browser === 'file' && (
              <Row
                label="全局 cookies.txt 路径"
                desc={<span className="font-mono">{s.settings.web_cookies_file ? maskPrivacyPath(s.settings.web_cookies_file, s.privacyMode) : '尚未选择导出的 cookies.txt 文件'}</span>}
              >
                <Button size="sm" icon={FolderOpen} onClick={pickCookies}>
                  选择文件…
                </Button>
              </Row>
            )}
            <div className="border-t border-line px-4 py-3">
              <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                <div>
                  <div className="text-body font-medium text-fg">分平台独立 Cookies 保险箱（多平台账号隔离）</div>
                  <div className="text-micro text-fg-3">
                    为不同平台单独绑定导出的 Netscape cookies.txt；优先级高于全局 Cookies，且严格仅对对应平台生效，防止跨站泄露
                  </div>
                </div>
                <Chip tone={configuredPlatformCookieCount > 0 ? 'ok' : 'neutral'} size="xs">
                  已隔离 {configuredPlatformCookieCount} 个平台
                </Chip>
              </div>
              <div className="space-y-3">
                {[
                  {
                    key: 'domestic',
                    title: '国内平台独立 Cookies',
                    badge: '默认直连',
                    tone: 'ok' as const,
                    items: PER_PLATFORM_COOKIE_TARGETS.filter((x) => isDomesticExternalPlatform(x.id)),
                  },
                  {
                    key: 'overseas',
                    title: '海外平台独立 Cookies',
                    badge: '默认智能代理',
                    tone: 'accent' as const,
                    items: PER_PLATFORM_COOKIE_TARGETS.filter((x) => !isDomesticExternalPlatform(x.id)),
                  },
                ].map((group) => (
                  <div key={group.key}>
                    <div className="mb-1.5 flex items-center gap-2 px-0.5">
                      <span className="text-[11px] font-semibold text-fg-2">{group.title}</span>
                      <Chip tone={group.tone} size="xs">
                        {group.badge} · {group.items.length} 站
                      </Chip>
                    </div>
                    <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                      {group.items.map((item) => {
                        const bound = platformCookies[item.id]?.trim() || ''
                        return (
                          <div key={item.id} className="flex items-center gap-2.5 rounded-lg border border-line bg-tint-1/50 px-3 py-2">
                            <PlatformGlyph id={item.id} size={22} />
                            <div className="min-w-0 flex-1">
                              <div className="flex items-center gap-1.5">
                                <span className="text-xs font-medium text-fg">{item.name}</span>
                                {bound && (
                                  <Chip tone="ok" size="xs">
                                    已绑定
                                  </Chip>
                                )}
                              </div>
                              <div className="truncate font-mono text-[10.5px] text-fg-3">
                                {bound ? maskPrivacyPath(bound, s.privacyMode) : item.hint}
                              </div>
                            </div>
                            <Button size="xs" variant="ghost" onClick={() => pickPlatformCookie(item.id)}>
                              {bound ? '更换' : '绑定'}
                            </Button>
                            {bound && (
                              <Button size="xs" variant="ghost" onClick={() => clearPlatformCookie(item.id)}>
                                清除
                              </Button>
                            )}
                          </div>
                        )
                      })}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </Group>

          <section className="mb-6">
            <div className="mb-2 flex items-baseline justify-between px-1">
              <h2 className="text-xs font-semibold text-fg-2">国内主流平台（默认直连）</h2>
              <span className="text-micro text-fg-3">支持分享口令自动提取链接</span>
            </div>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              {DOMESTIC_PLATFORMS.map((p) => (
                <div key={p.id} className="flex items-start gap-3 rounded-xl border border-line bg-surface p-4">
                  <PlatformGlyph id={p.id} size={32} />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="text-body font-medium text-fg">{p.name}</span>
                      <Chip tone={p.status === 'live' ? 'ok' : 'warn'} size="xs">
                        {p.status === 'live' ? '已接入' : '待适配'}
                      </Chip>
                    </div>
                    <div className="mt-0.5 text-micro text-fg-3">{p.blurb}</div>
                    <div className="mt-2 font-mono text-[10.5px] text-fg-4">{p.example}</div>
                  </div>
                </div>
              ))}
            </div>
          </section>

          <section className="mb-6">
            <div className="mb-2 flex items-baseline justify-between px-1">
              <h2 className="text-xs font-semibold text-fg-2">海外主流平台 & 通用站点（默认智能走代理）</h2>
              <span className="text-micro text-fg-3">内置 1,800+ 站点提取器</span>
            </div>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              {OVERSEAS_PLATFORMS.map((p) => (
                <div key={p.id} className="flex items-start gap-3 rounded-xl border border-line bg-surface p-4">
                  <PlatformGlyph id={p.id} size={32} />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="text-body font-medium text-fg">{p.name}</span>
                      <Chip tone={p.status === 'live' ? 'ok' : 'warn'} size="xs">
                        {p.status === 'live' ? '已接入' : '待适配'}
                      </Chip>
                    </div>
                    <div className="mt-0.5 text-micro text-fg-3">{p.blurb}</div>
                    <div className="mt-2 font-mono text-[10.5px] text-fg-4">{p.example}</div>
                  </div>
                </div>
              ))}
            </div>
          </section>
        </>
    </>
  )
}

function NetworkSection() {
  const s = useAppStore()
  const [reconnecting, setReconnecting] = useState(false)
  const dc = s.account?.dc ?? s.homeDc ?? 5

  const applyAndReconnect = () => {
    if (!s.savedConfig) {
      s.openOnboarding('config')
      return
    }
    setReconnecting(true)
    void s
      .connectConfig(s.savedConfig.api_id, s.savedConfig.api_hash, s.proxy, s.downloadDir)
      .then(() => {
        s.pushToast({ kind: 'inline', tone: 'ok', title: '已应用代理设置并重连 MTProto', body: proxyAddress(s.proxy) })
      })
      .catch((e) => {
        s.pushToast({ kind: 'inline', tone: 'bad', title: '重连 Telegram 失败', body: String(e) })
      })
      .finally(() => setReconnecting(false))
  }

  return (
    <>
      <Head title="网络与代理" desc="下载速度取决于代理吞吐与并发连接数（默认每任务 8 条独立 TCP 连接）；国内网络通常需要本机代理。" />
      <Group title="当前连接">
        <Row
          label={
            <span className="flex items-center gap-2">
              <StatusDot tone={s.account ? 'ok' : s.configured ? 'warn' : 'idle'} pulse={!!s.account} />
              {s.account
                ? `已连接 DC${dc} · ${DC_LOCATION[dc] ?? ''}${s.latencyMs != null ? ` · ${s.latencyMs} ms` : ''}`
                : s.configured
                  ? '已配置（未登录账号）'
                  : '未连接'}
            </span>
          }
          desc={<span className="font-mono">经由 {proxyConfigToUrl(s.proxy) ?? '直连'}</span>}
        >
          <Button size="sm" variant="primary" loading={reconnecting} onClick={applyAndReconnect}>
            保存并重连
          </Button>
        </Row>
      </Group>
      <section className="mb-6">
        <h2 className="mb-2 px-1 text-xs font-semibold text-fg-2">代理</h2>
        <div className="rounded-xl border border-line bg-surface p-4">
          <ProxyPicker value={s.proxy} onChange={s.setProxy} />
        </div>
      </section>
    </>
  )
}

function DownloadsSection() {
  const s = useAppStore()
  const pickDir = () => {
    void backend.pickDirectory(s.downloadDir).then((d) => {
      if (d) s.setDownloadDir(d)
    })
  }
  return (
    <>
      <Head title="下载" desc="MTProto 多独立 TCP 连接分片下载，单片 512 KB；通过 `.resume.json` 持久化分片位图。" />
      <Group title="保存位置">
        <Row
          label="默认下载目录"
          desc={
            <span className="font-mono">
              {maskPrivacyPath(s.downloadDir, s.privacyMode)} {s.diskFreeBytes > 0 ? `· 剩余 ${formatBytes(s.diskFreeBytes)}` : ''}
            </span>
          }
        >
          <Button size="sm" icon={FolderOpen} onClick={pickDir}>
            更改…
          </Button>
        </Row>
      </Group>
      <Group title="并发与连接池">
        <Row label="同时下载任务数" desc="超出上限的任务会自动进入「排队中」">
          <Segmented
            size="xs"
            value={s.concurrency}
            onChange={s.setConcurrency}
            options={[1, 2, 3, 4, 5].map((n) => ({ value: n, label: `${n}` }))}
          />
        </Row>
        <Row label="单任务独立 TCP 连接线程数" desc="多独立 SenderPool 并发拉取，突破 Telegram 单连接流控">
          <Segmented
            size="xs"
            value={s.workersPerTask}
            onChange={s.setWorkersPerTask}
            options={[4, 8, 12, 16].map((n) => ({ value: n, label: `${n} 线程` }))}
          />
        </Row>
        <Row label="完成后发送系统通知" desc="仅展示最新 1 个完成文件并自动收起；也可在弹窗上直接点「不再提示」">
          <Switch checked={s.notify} onChange={s.setNotify} label="完成后发送系统通知" />
        </Row>
        <Row label="完成后自动打开所在文件夹">
          <Switch
            checked={s.settings.open_folder_on_done}
            onChange={(v) => s.updateSettings({ open_folder_on_done: v })}
            label="完成后自动打开所在文件夹"
          />
        </Row>
        <Row label="按来源群组/平台自动建子目录" desc="开启后下载文件将自动按来源归类存放（如 Telegram_Official/xxx.mp4）">
          <Switch
            checked={s.settings.organize_by_source}
            onChange={(v) => s.updateSettings({ organize_by_source: v })}
            label="按来源群组/平台自动建子目录"
          />
        </Row>
        <Row label="文件命名规则" desc="默认与导入视频标题一致，超过 36 字自动截断并附省略号「…」，重名自动编号防覆盖">
          <Segmented
            size="xs"
            value={s.settings.filename_pattern || '{title}'}
            onChange={(v) => s.updateSettings({ filename_pattern: v })}
            options={[
              { value: '{title}', label: '视频标题' },
              { value: '[{source}] {title}', label: '[来源] 标题' },
              { value: '{id}_{title}', label: 'ID_标题' },
              { value: '{fileName}', label: '原文件名' },
            ]}
          />
        </Row>
        <Row label="Telegram 限流 (FLOOD_WAIT) 智能退避" desc="触发高频保护时自动按服务端等待秒数休眠后继续，而非直接失败">
          <Switch
            checked={s.settings.tg_flood_auto_retry}
            onChange={(v) => s.updateSettings({ tg_flood_auto_retry: v })}
            label="Telegram 限流智能退避"
          />
        </Row>
        <Row label="分片大小" desc="由 Telegram MTProto 协议对齐决定">
          <span className="font-mono text-xs text-fg-3">512 KB</span>
        </Row>
      </Group>
    </>
  )
}

function PlayerSection() {
  const s = useAppStore()
  const [scanning, setScanning] = useState(false)
  const list = s.detectedPlayers.length
    ? s.detectedPlayers
    : [
        { id: 'potplayer' as const, name: 'PotPlayer', path: null, installed: false },
        { id: 'vlc' as const, name: 'VLC', path: null, installed: false },
        { id: 'mpv' as const, name: 'MPV', path: null, installed: false },
        { id: 'system' as const, name: '系统默认播放器', path: null, installed: true },
      ]

  const browseExe = (id: PlayerId) => {
    void backend.pickExecutable(s.settings.custom_player_paths[id] ?? undefined).then((p) => {
      if (!p) return
      s.updateSettings({
        player: id,
        custom_player_paths: { ...s.settings.custom_player_paths, [id]: p },
      })
    })
  }

  return (
    <>
      <Head title="播放器与流服务" desc="默认在程序内通过本机 127.0.0.1 HTTP 206 流式播放器即时预览，也支持一键转交系统外部播放器。" />
      <Group title="默认边下边播方式">
        <Row label="点击「播放」默认行为" desc="程序内播放器支持影院模式与右下角悬浮小窗，后台边下边存实时同步">
          <Segmented
            size="xs"
            value={s.settings.default_play_mode || 'internal'}
            onChange={(v) => s.updateSettings({ default_play_mode: v as 'internal' | 'external' })}
            options={[
              { value: 'internal', label: '程序内内置（推荐）' },
              { value: 'external', label: '系统外部播放器' },
            ]}
          />
        </Row>
      </Group>
      <Group title="调用的系统播放器">
        <div className="flex items-center justify-between px-4 py-2.5 text-micro text-fg-3">
          <span>自动扫描本机 PotPlayer / VLC / MPV，也支持手动指定 .exe 路径</span>
          <Button
            size="xs"
            variant="ghost"
            icon={RefreshCw}
            loading={scanning}
            onClick={() => {
              setScanning(true)
              void s.refreshPlayers().finally(() => setScanning(false))
            }}
          >
            重新扫描
          </Button>
        </div>
        {list.map((p) => {
          const custom = s.settings.custom_player_paths[p.id]
          const resolvedPath = custom || p.path
          return (
            <div key={p.id} className="flex items-center gap-3 px-4 py-3 hover:bg-tint-1">
              <button
                type="button"
                onClick={() => s.setPlayer(p.id)}
                className="flex min-w-0 flex-1 items-center gap-3 text-left"
              >
                <span className={cn('flex h-4 w-4 shrink-0 items-center justify-center rounded-full border', s.player === p.id ? 'border-fg bg-[var(--color-accent-btn)]' : 'border-line-strong')}>
                  {s.player === p.id && <span className="h-1.5 w-1.5 rounded-full bg-[var(--color-accent-ink)]" />}
                </span>
                <div className="min-w-0 flex-1">
                  <div className="text-body text-fg">{p.name}</div>
                  <div className="truncate font-mono text-micro text-fg-3">
                    {resolvedPath || (p.id === 'system' ? '使用 Windows 默认媒体关联应用' : '未在默认路径检测到')}
                  </div>
                </div>
              </button>
              <Chip tone={resolvedPath || p.id === 'system' ? 'ok' : 'neutral'} size="xs">
                {custom ? '已自定义' : p.installed ? '已检测到' : '回退系统默认'}
              </Chip>
              {p.id !== 'system' && (
                <Button size="xs" variant="ghost" onClick={() => browseExe(p.id)}>
                  指定路径…
                </Button>
              )}
            </div>
          )
        })}
      </Group>
      <Group title="本机 HTTP 206 流服务与内存池">
        <Row
          label={
            <span className="flex items-center gap-2">
              <StatusDot tone="ok" />
              本机环回流服务运行中
            </span>
          }
          desc={<span className="font-mono">http://{s.bridgeAddr}/stream/…</span>}
        />
        <Row
          label="有界分片内存池 (BoundedSlabPool)"
          desc={
            <span className="font-mono">
              已用 {(s.memory.used_bytes / 1048576).toFixed(1)} MB / {(s.memory.max_budget_bytes / 1048576).toFixed(0)} MB · 驻留分片 {s.memory.cached_slabs} · 命中 {s.memory.cache_hits}
            </span>
          }
        >
          <Button size="sm" variant="subtle" icon={Trash2} onClick={() => void s.trimMemory()}>
            释放空闲分片
          </Button>
        </Row>
      </Group>
    </>
  )
}

function About() {
  const [licenseOpen, setLicenseOpen] = useState(false)
  const [licenseText, setLicenseText] = useState('')

  useEffect(() => {
    if (!licenseOpen || licenseText) return
    void backend.readLicensesText().then(setLicenseText).catch(() => {})
  }, [licenseOpen, licenseText])

  return (
    <>
      <Head title="关于" desc="版本信息与开源许可" />
      <div className="mb-6 flex items-center gap-4 rounded-xl border border-line bg-surface p-5">
        <span className="flex h-14 w-14 shrink-0 items-center justify-center rounded-2xl border border-white/15 bg-[linear-gradient(135deg,#edf3f7,#a3bed0_38%,#3a617e_72%,#0f1f2e)] shadow-[0_12px_28px_-12px_rgb(15_31_46/0.55)]">
          <svg width="28" height="28" viewBox="0 0 24 24" aria-hidden>
            <path d="M3.4 12.7h3.6l2-4.8 3.2 9.2 2.2-6 1.4 1.6h4.8" fill="none" stroke="#fff" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-title font-semibold text-fg">TelePulse OSS</span>
            <Chip tone="accent" size="xs">
              MIT 开源精简版
            </Chip>
          </div>
          <div className="text-micro text-fg-3">
            纯 Rust MTProto + Tauri v2 开源客户端 · 每日 2 个独立视频加密限额 · 网页解析上限 1080P（原画直链不受限）与并发分片下载
          </div>
        </div>
      </div>
      <Group title="开源许可">
        <Row label="开源许可证清单" desc="仅采用 MIT / Apache-2.0 / BSD / ISC 等非传染性宽松许可">
          <Button size="sm" variant="ghost" iconRight={ExternalLink} onClick={() => setLicenseOpen(true)}>
            查看清单
          </Button>
        </Row>
        <Row label="Telegram MTProto 客户端引擎" desc="基于纯 Rust grammers (MIT OR Apache-2.0)" />
      </Group>
      <Modal open={licenseOpen} onClose={() => setLicenseOpen(false)} width={640}>
        <ModalHeader title="第三方开源协议审计清单" subtitle="THIRD_PARTY_LICENSES.md" onClose={() => setLicenseOpen(false)} />
        <div className="max-h-[60vh] overflow-y-auto px-5 pb-5">
          <pre className="rounded-xl border border-line bg-tint-1 p-4 font-mono text-[11.5px] leading-6 whitespace-pre-wrap text-fg-2 select-text">
            {licenseText || '正在读取许可清单…'}
          </pre>
        </div>
        <ModalFooter>
          <span className="flex-1" />
          <Button variant="primary" onClick={() => setLicenseOpen(false)}>
            关闭
          </Button>
        </ModalFooter>
      </Modal>
    </>
  )
}
