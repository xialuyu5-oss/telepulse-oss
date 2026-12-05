import { memo, useEffect, useState } from 'react'
import { Check, ChevronDown, Globe, LogOut, Minus, Network, Plus, RefreshCw, ShieldCheck, Square, UserRound, X } from 'lucide-react'
import { Avatar, Dropdown, MenuItem, MenuLabel, MenuSeparator, StatusDot } from '@/components/ui'
import { backend, proxyConfigToUrl } from '@/lib/backend'
import { LOCALE_OPTIONS, normalizeLocale, useI18n } from '@/lib/i18n'
import { dcLocationLabel, PlatformGlyph } from '@/lib/platforms'
import { cn } from '@/lib/utils'
import { useAppStore } from '@/store'

export const TitleBar = memo(function TitleBar() {
  const s = useAppStore()
  return (
    <header
      data-tauri-drag-region
      className="relative z-30 flex h-10 shrink-0 items-center border-b border-line bg-canvas pl-3.5 select-none"
    >
      <div data-tauri-drag-region className="flex shrink-0 items-center gap-2 pr-3">
        <span data-tauri-drag-region className="pointer-events-none inline-flex items-center gap-2">
          <LogoWrapper />
          <span className="text-[13px] font-semibold tracking-tight text-fg">
            TelePulse OSS
          </span>
        </span>
      </div>
      <div data-tauri-drag-region className="flex-1 self-stretch" />
      <div className="flex min-w-0 items-center gap-1.5 pr-2">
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
          <stop stopColor="#7cbcff" />
          <stop offset="0.5" stopColor="#3d8eff" />
          <stop offset="1" stopColor="#5a55f5" />
        </linearGradient>
      </defs>
      <rect width="24" height="24" rx="7" fill="url(#tp-title-g)" />
      <rect x="0.5" y="0.5" width="23" height="23" rx="6.5" fill="none" stroke="#fff" strokeOpacity="0.2" />
      <path d="M4.4 12.7h3.2l1.9-4.5 3.1 8.7 2.1-5.7 1.3 1.5h3.6" fill="none" stroke="#fff" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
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
            'flex h-7 shrink-0 items-center gap-1 rounded-lg border border-line bg-white/[0.03] px-2 text-micro text-fg-2 transition-colors hover:bg-white/[0.06]',
            open && 'bg-white/[0.07]',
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
          : 'border-line bg-white/[0.03] text-fg-2 hover:bg-white/[0.06]',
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
        className="flex h-7 shrink-0 items-center gap-2 rounded-lg px-2.5 text-micro whitespace-nowrap text-fg-3 transition-colors hover:bg-white/[0.05] hover:text-fg-2"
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
      className="flex h-7 shrink-0 items-center gap-2 rounded-lg px-2 text-micro whitespace-nowrap text-fg-3 transition-colors hover:bg-white/[0.05] hover:text-fg-2 lg:px-2.5"
    >
      <StatusDot tone={s.account ? 'ok' : 'warn'} pulse={!!s.account} />
      <span className="text-fg-2">{s.account ? t('titlebar.connected') : t('titlebar.pendingAuth')}</span>
      <span className="hidden font-mono tabular-nums lg:inline">
        DC{dc} · {dcLocationLabel(dc, locale)}
        {s.latencyMs != null ? ` · ${s.latencyMs} ms` : ''}
      </span>
      <span className="hidden h-3 w-px bg-line-strong md:inline-block" />
      <Network size={12} className="hidden md:inline-block" />
      <span className="hidden font-mono tabular-nums md:inline">
        {proxyUrl ? `${t('titlebar.proxy')} ${proxyLabel}` : t('titlebar.direct')}
      </span>
    </button>
  )
}

function AccountBadge() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const a = s.account
  if (!a) {
    return (
      <button
        type="button"
        onClick={() => void s.quickConnectQr()}
        title="免填 API 凭据一键扫码解锁 Telegram 私密群与收藏夹"
        className="flex h-7 shrink-0 items-center gap-2 rounded-lg border border-line-strong bg-white/[0.03] pr-2.5 pl-1.5 text-xs whitespace-nowrap transition-colors hover:bg-white/[0.06]"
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
  return (
    <Dropdown
      width={272}
      trigger={({ toggle, open }) => (
        <button
          type="button"
          onClick={toggle}
          className={cn('flex h-7 shrink-0 items-center gap-2 rounded-lg pr-1.5 pl-1 whitespace-nowrap transition-colors hover:bg-white/[0.06]', open && 'bg-white/[0.06]')}
        >
          <span className="relative">
            <Avatar initials={a.initials} size={22} />
            <PlatformGlyph id="telegram" size={11} className="absolute -right-1 -bottom-0.5 rounded-full ring-2 ring-canvas" />
          </span>
          <span className="max-w-[96px] truncate text-xs font-medium text-fg">{a.name}</span>
          <ChevronDown size={13} className="shrink-0 text-fg-3" />
        </button>
      )}
    >
      {(close) => (
        <>
          <div className="flex items-center gap-3 px-2.5 py-2.5">
            <Avatar initials={a.initials} size={38} />
            <div className="min-w-0">
              <div className="text-body font-semibold text-fg">{a.name}</div>
              <div className="truncate text-micro text-fg-3">
                @{a.username}
                {a.userId ? ` · ID ${a.userId}` : ''}
              </div>
            </div>
          </div>
          <MenuSeparator />
          <MenuLabel>已连接的平台</MenuLabel>
          <div className="flex h-8 items-center gap-2.5 px-2.5 text-body text-fg-2">
            <PlatformGlyph id="telegram" size={16} />
            Telegram
            <span className="ml-auto flex items-center gap-1.5 text-micro text-ok">
              <StatusDot tone="ok" />
              DC{a.dc} {dcLocationLabel(a.dc, locale)}
            </span>
          </div>
          <MenuItem
            icon={Plus}
            hint="YouTube、哔哩哔哩、抖音即将支持"
            onClick={() => {
              close()
              s.openSettings('accounts')
            }}
          >
            连接更多平台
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
              s.openOnboarding('login')
            }}
          >
            切换账号
          </MenuItem>
          <MenuItem
            icon={LogOut}
            danger
            onClick={() => {
              close()
              s.logout()
            }}
          >
            退出登录
          </MenuItem>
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
            i === 2 ? 'hover:bg-[#c42b1c] hover:text-white' : 'hover:bg-white/[0.06] hover:text-fg',
          )}
        >
          <Icon size={px} strokeWidth={1.6} />
        </button>
      ))}
    </div>
  )
}
