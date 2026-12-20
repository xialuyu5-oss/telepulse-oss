import { memo, useEffect, useState } from 'react'
import { ArrowDownToLine, Check, ChevronDown, Eye, EyeOff, Globe, History, LogOut, Minus, Monitor, Moon, Network, Plus, RefreshCw, Shield, ShieldCheck, ShieldOff, Square, Sun, UserRound, X } from 'lucide-react'
import { Avatar, Dropdown, MenuItem, MenuLabel, MenuSeparator, StatusDot } from '@/components/ui'
import { backend, proxyConfigToUrl } from '@/lib/backend'
import { LOCALE_OPTIONS, normalizeLocale, useI18n } from '@/lib/i18n'
import { dcLocationLabel, PlatformGlyph } from '@/lib/platforms'
import { PRIVACY_DISGUISE_TITLE, maskPrivacyAccount } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { useActiveTaskCount, useAppStore } from '@/store'

export const TitleBar = memo(function TitleBar() {
  const s = useAppStore()
  const { t } = useI18n()
  const activeCount = useActiveTaskCount()
  const showHistoryCount = !s.privacyMode && (s.historyDrawerOpen || (s.view === 'workbench' && s.workbenchScope === 'history'))
  const historyCount = showHistoryCount ? s.historyMediaIds.length : 0
  const rawHotkey = (s.settings.boss_hotkey || '').trim()
  const hotkeyHint = !rawHotkey || rawHotkey === 'none' ? '点击立即隐藏' : rawHotkey
  const isWindows = !s.platformOs || s.platformOs === 'windows'
  const ThemeIcon = s.themeMode === 'system' ? Monitor : s.resolvedTheme === 'light' ? Sun : Moon
  const themeLabel = s.themeMode === 'system' ? '跟随系统' : s.themeMode === 'light' ? '浅色' : '深色'
  return (
    <header
      data-tauri-drag-region
      className="relative z-30 flex h-11 shrink-0 items-center border-b border-line tp-glass-bar pl-3.5 select-none"
    >
      <div data-tauri-drag-region className="flex shrink-0 items-center gap-2 pr-3">
        <span data-tauri-drag-region className="pointer-events-none inline-flex items-center gap-2">
          {s.privacyMode ? (
            <span className="flex h-[18px] w-[18px] shrink-0 items-center justify-center rounded-[5px] bg-tint-2 text-fg-2">
              <Shield size={12} />
            </span>
          ) : (
            <LogoWrapper />
          )}
          <span className="text-[13px] font-semibold tracking-tight text-fg">
            {s.privacyMode ? PRIVACY_DISGUISE_TITLE : 'TelePulse OSS'}
          </span>
        </span>
      </div>
      <div data-tauri-drag-region className="flex-1 self-stretch" />
      <div className="flex min-w-0 items-center gap-1 pr-2">
        <button
          type="button"
          onClick={() => s.togglePrivacyMode()}
          title={`隐私模式 (Ctrl+Shift+P)${s.privacyMode ? ' · 已开启' : ' · 未开启'}`}
          aria-pressed={s.privacyMode}
          className={cn(
            'flex h-7 shrink-0 items-center gap-1 rounded-lg border px-1.5 text-micro whitespace-nowrap transition-colors',
            s.privacyMode
              ? 'border-[#8fa89b]/45 bg-[#1e4d45]/25 text-ok'
              : 'border-transparent text-fg-3 hover:bg-tint-2 hover:text-fg',
          )}
        >
          {s.privacyMode ? <EyeOff size={13} /> : <Eye size={13} />}
          <span className="hidden sm:inline">{s.privacyMode ? '隐私' : '隐私'}</span>
        </button>
        <button
          type="button"
          onClick={s.triggerBossHide}
          title={isWindows ? `一键隐藏窗口并静音 (${hotkeyHint})` : '一键最小化并静音'}
          className="flex h-7 shrink-0 items-center gap-1 rounded-lg px-1.5 text-micro whitespace-nowrap text-fg-3 transition-colors hover:bg-tint-2 hover:text-fg"
        >
          <ShieldOff size={13} />
          <span className="hidden sm:inline">隐藏</span>
        </button>
        <button
          type="button"
          onClick={() => s.setHistoryDrawerOpen(!s.historyDrawerOpen)}
          title={t('titlebar.historyTooltip')}
          aria-pressed={s.historyDrawerOpen}
          className={cn(
            'flex h-7 shrink-0 items-center gap-1 rounded-lg border px-1.5 text-micro whitespace-nowrap transition-colors',
            s.historyDrawerOpen
              ? 'border-line-strong bg-tint-2 text-fg'
              : 'border-transparent text-fg-3 hover:bg-tint-2 hover:text-fg',
          )}
        >
          <History size={13} />
          <span className="hidden md:inline">{t('titlebar.history')}</span>
          {historyCount > 0 && (
            <span className="font-mono text-[10px] text-fg-3 tabular-nums">{historyCount}</span>
          )}
        </button>
        <button
          type="button"
          onClick={() => s.setQueueDrawerOpen(!s.queueDrawerOpen)}
          title="快速传输队列抽屉"
          aria-pressed={s.queueDrawerOpen}
          className={cn(
            'flex h-7 shrink-0 items-center gap-1 rounded-lg border px-1.5 text-micro whitespace-nowrap transition-colors',
            s.queueDrawerOpen
              ? 'border-line-strong bg-tint-2 text-fg'
              : activeCount > 0
                ? 'border-transparent bg-tint-1 text-fg hover:bg-tint-2'
                : 'border-transparent text-fg-3 hover:bg-tint-2 hover:text-fg',
          )}
        >
          <ArrowDownToLine size={13} className={activeCount > 0 ? 'text-accent-fg' : undefined} />
          <span className="hidden md:inline">队列</span>
          {activeCount > 0 && (
            <span className="rounded-full bg-[var(--color-accent-btn)] px-1.5 text-[10px] leading-4 font-semibold text-[var(--color-accent-ink)] tabular-nums">
              {activeCount}
            </span>
          )}
        </button>
        <button
          type="button"
          onClick={s.cycleTheme}
          title={`当前主题：${themeLabel}（点击切换 深色 / 浅色 / 跟随系统）`}
          className="flex h-7 shrink-0 items-center gap-1 rounded-lg px-1.5 text-micro whitespace-nowrap text-fg-3 transition-colors hover:bg-tint-2 hover:text-fg"
        >
          <ThemeIcon size={13} />
          <span className="hidden lg:inline">{themeLabel}</span>
        </button>
        <LanguagePill />
        <QuotaPill />
        <ConnectionPill />
        <AccountBadge />
      </div>
      <WindowControls />
    </header>
  )
})

function LogoWrapper() {
  return (
    <svg width={18} height={18} viewBox="0 0 24 24" className="shrink-0" aria-hidden>
      <defs>
        <linearGradient id="tp-title-g" x1="2" y1="1" x2="22" y2="23" gradientUnits="userSpaceOnUse">
          <stop stopColor="#3a617e" />
          <stop offset="0.55" stopColor="#1e3a50" />
          <stop offset="1" stopColor="#0f1f2e" />
        </linearGradient>
      </defs>
      <rect width="24" height="24" rx="7" fill="url(#tp-title-g)" />
      <rect x="0.5" y="0.5" width="23" height="23" rx="6.5" fill="none" stroke="#a3bed0" strokeOpacity="0.32" />
      <path d="M4.4 12.7h3.2l1.9-4.5 3.1 8.7 2.1-5.7 1.3 1.5h3.6" fill="none" stroke="#edf3f7" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

function LanguagePill() {
  const s = useAppStore()
  const current = normalizeLocale(s.settings.language)
  const curOpt = LOCALE_OPTIONS.find((o) => o.value === current) ?? LOCALE_OPTIONS[0]
  return (
    <Dropdown
      width={208}
      trigger={({ toggle, open }) => (
        <button
          type="button"
          onClick={toggle}
          title="界面语言 / Interface Language (11)"
          className={cn(
            'flex h-7 shrink-0 items-center gap-1 rounded-lg px-2 text-micro text-fg-3 transition-colors hover:bg-tint-2 hover:text-fg',
            open && 'bg-tint-2 text-fg',
          )}
        >
          <Globe size={12} className="text-fg-3" />
          <span>{curOpt.short}</span>
        </button>
      )}
    >
      {(close) => (
        <div className="max-h-[340px] overflow-y-auto">
          {LOCALE_OPTIONS.map((opt) => (
            <MenuItem
              key={opt.value}
              active={current === opt.value}
              hint={opt.region}
              trailing={current === opt.value ? <Check size={13} className="text-accent-fg" /> : undefined}
              onClick={() => {
                s.updateSettings({ language: opt.value })
                close()
              }}
            >
              {opt.value.startsWith('zh') ? opt.label : `${opt.label} · ${opt.cnName}`}
            </MenuItem>
          ))}
        </div>
      )}
    </Dropdown>
  )
}

function QuotaPill() {
  const s = useAppStore()
  const { t } = useI18n()
  const q = s.quota
  const exhausted = q.daily_remaining === 0 || Boolean(q.status_warning)
  const label = t('quota.free', { left: q.daily_remaining, limit: q.daily_limit })
  return (
    <button
      type="button"
      onClick={() => s.setQuotaOpen(true)}
      className={cn(
        'flex h-7 shrink-0 items-center gap-1.5 rounded-lg border px-2 text-micro whitespace-nowrap transition-colors',
        exhausted
          ? 'border-warn/40 bg-warn/15 text-warn hover:bg-warn/25'
          : 'border-line bg-tint-1 text-fg-2 hover:bg-tint-2',
      )}
    >
      <ShieldCheck size={12} className={exhausted ? 'text-warn' : 'text-accent-fg'} />
      <span className="tabular-nums">{label}</span>
    </button>
  )
}

function ConnectionPill() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const connected = !!s.account || s.configured
  if (!connected) {
    return (
      <button
        type="button"
        onClick={() => s.openSettings('network')}
        className="flex h-7 shrink-0 items-center gap-2 rounded-lg px-2.5 text-micro whitespace-nowrap text-fg-3 transition-colors hover:bg-tint-2 hover:text-fg-2"
      >
        <StatusDot tone="ok" />
        {t('titlebar.guestReady')}
      </button>
    )
  }
  const proxyUrl = proxyConfigToUrl(s.proxy)
  const proxyLabel = !proxyUrl
    ? t('titlebar.direct')
    : s.proxy.mode === 'clash'
      ? '7890'
      : s.proxy.mode === 'v2rayn'
        ? '10808'
        : s.proxy.port || '7890'
  const dc = s.account?.dc ?? s.homeDc ?? 5

  return (
    <button
      type="button"
      onClick={() => s.openSettings('network')}
      className="flex h-7 shrink-0 items-center gap-2 rounded-lg px-2 text-micro whitespace-nowrap text-fg-3 transition-colors hover:bg-tint-2 hover:text-fg-2 lg:px-2.5"
    >
      <StatusDot tone={s.account ? 'ok' : 'warn'} pulse={!!s.account} />
      <span className="text-fg-2">
        {s.privacyMode ? '已加密连接' : s.account ? t('titlebar.connected') : t('titlebar.pendingAuth')}
      </span>
      {!s.privacyMode && (
        <>
          <span className="hidden font-mono tabular-nums lg:inline">
            DC{dc} · {dcLocationLabel(dc, locale)}
            {s.latencyMs != null ? ` · ${s.latencyMs} ms` : ''}
          </span>
          <span className="hidden h-3 w-px bg-line-strong md:inline-block" />
          <Network size={12} className="hidden md:inline-block" />
          <span className="hidden font-mono tabular-nums md:inline">
            {proxyUrl ? `${t('titlebar.proxy')} ${proxyLabel}` : t('titlebar.direct')}
          </span>
        </>
      )}
    </button>
  )
}

function AccountBadge() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const a = s.account
  const otherSaved = s.savedAccounts.filter((acc) => !a || acc.user_id !== a.userId)
  const platformCookieCount = Object.values(s.settings.web_platform_cookies || {}).filter((v) => v?.trim()).length
  const hasGlobalCookie =
    s.settings.web_cookies_browser &&
    s.settings.web_cookies_browser !== 'none' &&
    (s.settings.web_cookies_browser !== 'file' || !!s.settings.web_cookies_file?.trim())

  if (!a && s.savedAccounts.length === 0) {
    return (
      <button
        type="button"
        onClick={() => void s.quickConnectQr()}
        title="连接 Telegram 账号以解锁私密群组与收藏夹"
        className="flex h-7 shrink-0 items-center gap-2 rounded-lg border border-line-strong bg-tint-1 pr-2.5 pl-1.5 text-xs whitespace-nowrap transition-colors hover:bg-tint-2"
      >
        <span className="flex h-[18px] w-[18px] items-center justify-center rounded-full border border-dashed border-fg-3/60">
          <UserRound size={10} className="text-fg-3" />
        </span>
        <span className="text-fg-2">{t('titlebar.guest')}</span>
        <span className="h-3 w-px bg-line-strong" />
        <span className="font-medium text-accent-fg">{t('titlebar.quickQr')}</span>
      </button>
    )
  }

  const mpHint =
    platformCookieCount > 0
      ? `已隔离 ${platformCookieCount} 个平台 Cookies`
      : hasGlobalCookie
        ? '已配置浏览器 / 全局 Cookies'
        : s.multiPlatform.available
          ? '29+ 站点已接入 · 1080P 上限'
          : '29+ 站点 · 点击配置引擎与 Cookies'

  return (
    <Dropdown
      width={292}
      trigger={({ toggle, open }) => (
        <button
          type="button"
          onClick={toggle}
          className={cn(
            'flex h-7 shrink-0 items-center gap-2 rounded-lg pr-1.5 pl-1 whitespace-nowrap transition-colors hover:bg-tint-2',
            !a && 'border border-line-strong bg-tint-1 pl-1.5',
            open && 'bg-tint-2',
          )}
        >
          {a ? (
            <span className="relative">
              <Avatar initials={s.privacyMode ? 'PU' : a.initials} size={22} />
              {!s.privacyMode && (
                <PlatformGlyph id="telegram" size={11} className="absolute -right-1 -bottom-0.5 rounded-full ring-2 ring-canvas" />
              )}
            </span>
          ) : (
            <span className="flex h-[18px] w-[18px] items-center justify-center rounded-full border border-dashed border-fg-3/60">
              <UserRound size={10} className="text-fg-3" />
            </span>
          )}
          <span className="max-w-[96px] truncate text-xs font-medium text-fg">
            {a ? maskPrivacyAccount(a.name, s.privacyMode) : `已存 ${s.savedAccounts.length} 账号`}
          </span>
          <ChevronDown size={13} className="shrink-0 text-fg-3" />
        </button>
      )}
    >
      {(close) => (
        <>
          {a ? (
            <div className="flex items-center gap-3 px-2.5 py-2.5">
              <Avatar initials={s.privacyMode ? 'PU' : a.initials} size={38} />
              <div className="min-w-0">
                <div className="text-body font-semibold text-fg">{maskPrivacyAccount(a.name, s.privacyMode)}</div>
                <div className="truncate text-micro text-fg-3">
                  @{s.privacyMode ? 'hidden_user' : a.username}
                  {!s.privacyMode && a.userId ? ` · ID ${a.userId}` : ''}
                </div>
              </div>
            </div>
          ) : (
            <div className="px-2.5 py-2 text-xs text-fg-3">当前处于未登录状态，可一键恢复本机已存 Telegram 会话。</div>
          )}
          {otherSaved.length > 0 && (
            <>
              <MenuSeparator />
              <MenuLabel>一键切换 Telegram 账号</MenuLabel>
              {otherSaved.map((acc) => {
                const display = acc.display_name || acc.username || `ID ${acc.user_id}`
                const hint = s.privacyMode ? '已加密保存' : `DC${acc.home_dc}`
                return (
                  <MenuItem
                    key={acc.user_id}
                    icon={RefreshCw}
                    hint={hint}
                    onClick={() => {
                      close()
                      void s.switchTelegramAccount(acc.user_id)
                    }}
                  >
                    {maskPrivacyAccount(display, s.privacyMode)}
                  </MenuItem>
                )
              })}
            </>
          )}
          <MenuSeparator />
          <MenuLabel>已连接的平台</MenuLabel>
          {a && (
            <div className="flex h-8 items-center gap-2.5 px-2.5 text-body text-fg-2">
              <PlatformGlyph id="telegram" size={16} />
              Telegram
              <span className="ml-auto flex items-center gap-1.5 text-micro text-ok">
                <StatusDot tone="ok" />
                {s.privacyMode ? '已连接' : `DC${a.dc} ${dcLocationLabel(a.dc, locale)}`}
              </span>
            </div>
          )}
          <MenuItem
            icon={Plus}
            hint={mpHint}
            onClick={() => {
              close()
              s.openSettings('accounts')
            }}
          >
            多平台与 Cookies
          </MenuItem>
          <MenuSeparator />
          <MenuItem
            icon={UserRound}
            onClick={() => {
              close()
              s.openSettings('accounts')
            }}
          >
            账号与平台设置
          </MenuItem>
          <MenuItem
            icon={RefreshCw}
            onClick={() => {
              close()
              void s.beginAddTelegramAccount()
            }}
          >
            {a ? '添加 / 切换新账号' : '登录新 Telegram 账号'}
          </MenuItem>
          {a && (
            <MenuItem
              icon={LogOut}
              danger
              onClick={() => {
                close()
                s.logout()
              }}
            >
              退出当前账号
            </MenuItem>
          )}
        </>
      )}
    </Dropdown>
  )
}

function WindowControls() {
  const s = useAppStore()
  const [max, setMax] = useState(false)
  useEffect(() => {
    const onResize = () => {
      void backend.isTauri()
    }
    window.addEventListener('resize', onResize)
    return () => window.removeEventListener('resize', onResize)
  }, [])

  const items = [
    {
      icon: Minus,
      label: '最小化',
      px: 14,
      run: () => void backend.winMinimize(),
    },
    {
      icon: Square,
      label: max ? '还原' : '最大化',
      px: 11,
      run: () => void backend.winToggleMaximize().then(setMax),
    },
    {
      icon: X,
      label: '关闭',
      px: 15,
      run: () => {
        if (s.settings.close_behavior === 'minimize') void backend.winMinimize()
        else void backend.winClose()
      },
    },
  ]

  return (
    <div className="flex h-full items-stretch">
      {items.map(({ icon: Icon, label, px, run }, i) => (
        <button
          key={label}
          type="button"
          aria-label={label}
          onClick={run}
          className={cn(
            'flex w-[46px] items-center justify-center text-fg-3 transition-colors',
            i === 2 ? 'hover:bg-[#c42b1c] hover:text-white' : 'hover:bg-tint-2 hover:text-fg',
          )}
        >
          <Icon size={px} strokeWidth={1.6} />
        </button>
      ))}
    </div>
  )
}
