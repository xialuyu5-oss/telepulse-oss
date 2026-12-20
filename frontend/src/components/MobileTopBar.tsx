import { memo, useRef } from 'react'
import { Check, ClipboardPaste, Eye, EyeOff, ShieldCheck, FolderUp, Globe, History, Users } from 'lucide-react'
import { Avatar, Chip, Dropdown, MenuItem, StatusDot } from '@/components/ui'
import { LOCALE_OPTIONS, normalizeLocale, useI18n } from '@/lib/i18n'
import { PRIVACY_DISGUISE_TITLE } from '@/lib/privacy'
import { useAppStore } from '@/store'

export const MobileTopBar = memo(function MobileTopBar() {
  const s = useAppStore()
  const { t } = useI18n()
  const fileInputRef = useRef<HTMLInputElement>(null)

  const handlePasteClipboard = async () => {
    try {
      const text = await navigator.clipboard.readText()
      if (!text.trim()) {
        s.pushToast({ kind: 'inline', tone: 'info', title: '剪贴板为空', body: '请先复制视频链接再点击粘贴' })
        return
      }
      s.setLinkText(text.trim())
      s.parse(text.trim())
    } catch {
      s.pushToast({
        kind: 'inline',
        tone: 'info',
        title: '请直接在输入框内长按粘贴',
        body: '系统未授予后台读取剪贴板权限',
      })
    }
  }

  const handleTriggerImport = () => {
    if (!s.isMobileOs) {
      void s.importLocalVideo()
    } else {
      fileInputRef.current?.click()
    }
  }

  return (
    <header className="pt-safe flex shrink-0 items-center gap-2 border-b border-line bg-panel px-3.5 py-2 select-none">
      <div className="flex min-w-0 items-center gap-2">
        <svg width={20} height={20} viewBox="0 0 24 24" className="shrink-0" aria-hidden>
          <defs>
            <linearGradient id="tp-mob-g" x1="2" y1="1" x2="22" y2="23" gradientUnits="userSpaceOnUse">
              <stop stopColor="#7cbcff" />
              <stop offset="0.5" stopColor="#3d8eff" />
              <stop offset="1" stopColor="#5a55f5" />
            </linearGradient>
          </defs>
          <rect width="24" height="24" rx="7" fill="url(#tp-mob-g)" />
          <path
            d="M4.4 12.7h3.2l1.9-4.5 3.1 8.7 2.1-5.7 1.3 1.5h3.6"
            fill="none"
            stroke="#fff"
            strokeWidth="1.9"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
        <span className="truncate text-[14px] font-semibold tracking-tight text-fg">
          {s.privacyMode ? PRIVACY_DISGUISE_TITLE : 'TelePulse OSS'}
        </span>
        {!s.privacyMode && (
          <Chip tone="accent" size="xs">
            OSS
          </Chip>
        )}
      </div>

      <span className="flex-1" />

      <button
        type="button"
        onClick={() => s.setHistoryDrawerOpen(!s.historyDrawerOpen)}
        aria-label={t('titlebar.historyTooltip')}
        title={t('titlebar.historyTooltip')}
        aria-pressed={s.historyDrawerOpen}
        className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-tint-1 active:scale-95"
      >
        <History size={14} className={s.historyDrawerOpen ? 'text-accent-fg' : 'text-fg-2'} />
      </button>

      <Dropdown
        width={188}
        trigger={({ toggle }) => (
          <button
            type="button"
            onClick={toggle}
            aria-label="Language"
            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-tint-1 text-fg-2 active:scale-95"
          >
            <Globe size={14} className="text-fg-2" />
          </button>
        )}
      >
        {(close) => {
          const cur = normalizeLocale(s.settings.language)
          return (
            <div className="max-h-[300px] overflow-y-auto">
              {LOCALE_OPTIONS.map((opt) => (
                <MenuItem
                  key={opt.value}
                  active={cur === opt.value}
                  hint={opt.region}
                  trailing={cur === opt.value ? <Check size={13} className="text-accent-fg" /> : undefined}
                  onClick={() => {
                    s.updateSettings({ language: opt.value })
                    close()
                  }}
                >
                  {opt.value.startsWith('zh') ? opt.label : `${opt.label} · ${opt.cnName}`}
                </MenuItem>
              ))}
            </div>
          )
        }}
      </Dropdown>

      <button
        type="button"
        onClick={() => s.setQuotaOpen(true)}
        className="flex h-8 shrink-0 items-center gap-1 rounded-lg border border-line-strong bg-tint-1 px-2 text-[11px] font-medium text-fg-2 tabular-nums active:scale-95"
      >
        <ShieldCheck
          size={12}
          className={s.quota.daily_remaining === 0 ? 'text-warn' : 'text-accent-fg'}
        />
        {`${s.quota.daily_remaining}/${s.quota.daily_limit}`}
      </button>

      <button
        type="button"
        onClick={() => s.togglePrivacyMode()}
        aria-label={s.privacyMode ? '退出隐私模式' : '开启隐私模式'}
        className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-tint-1 text-fg-2 active:scale-95"
      >
        {s.privacyMode ? <EyeOff size={14} className="text-ok" /> : <Eye size={14} className="text-fg-2" />}
      </button>

      <input
        ref={fileInputRef}
        type="file"
        accept="video/*,image/*"
        className="hidden"
        onChange={(e) => {
          const f = e.target.files?.[0]
          if (f) void s.importLocalVideoFile(f)
          e.currentTarget.value = ''
        }}
      />

      <button
        type="button"
        onClick={() => void handlePasteClipboard()}
        className="flex h-8 shrink-0 items-center gap-1 rounded-lg border border-line-strong bg-tint-1 px-2.5 text-xs font-medium text-fg-2 active:scale-95"
      >
        <ClipboardPaste size={13} className="text-accent-fg" />
        {t('mobile.paste')}
      </button>

      <button
        type="button"
        onClick={handleTriggerImport}
        className="flex h-8 shrink-0 items-center gap-1 rounded-lg border border-line-strong bg-tint-1 px-2.5 text-xs font-medium text-fg-2 active:scale-95"
      >
        <FolderUp size={13} className="text-ok" />
        {t('mobile.import')}
      </button>

      {s.account && (
        <button
          type="button"
          onClick={s.openChatBrowser}
          title="嗅探群组视频"
          className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-tint-1 text-fg-2 active:scale-95"
        >
          <Users size={14} className="text-accent-fg" />
        </button>
      )}

      {s.account ? (
        <button
          type="button"
          onClick={() => s.openSettings('accounts')}
          className="flex h-8 shrink-0 items-center gap-1.5 rounded-full border border-line bg-tint-1 pr-2 pl-1"
        >
          <Avatar initials={s.privacyMode ? '••' : s.account.initials} size={22} />
          <StatusDot tone="ok" />
        </button>
      ) : (
        <button
          type="button"
          onClick={() => s.openOnboarding('login')}
          className="flex h-8 shrink-0 items-center gap-1.5 rounded-full border border-accent/35 bg-accent/15 px-2.5 text-xs font-medium text-accent-fg active:scale-95"
        >
          <StatusDot tone="idle" />
          {t('mobile.login')}
        </button>
      )}
    </header>
  )
})
