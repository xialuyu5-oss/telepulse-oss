import { useRef } from 'react'
import { ArrowDownToLine, Bookmark, FolderUp, History, Link2, Loader2, Users, type LucideIcon } from 'lucide-react'
import { Button, Kbd, Tooltip } from '@/components/ui'
import { useI18n } from '@/lib/i18n'
import { DOMESTIC_EXTERNAL_LIVE, exampleLinks, OVERSEAS_EXTERNAL_LIVE, PlatformGlyph } from '@/lib/platforms'
import { useAppStore } from '@/store'

export function EmptyState() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const fileRef = useRef<HTMLInputElement>(null)
  const tryLink = (url: string) => {
    s.setLinkText(url)
    s.parse(url)
  }
  const triggerLocalImport = () => {
    if (!s.isMobileOs) {
      void s.importLocalVideo()
    } else {
      fileRef.current?.click()
    }
  }
  return (
    <div className="touch-scroll flex flex-1 items-start justify-center overflow-y-auto px-4 pt-4 pb-10 sm:px-8 sm:pb-12">
      <div className="my-auto flex w-full max-w-[580px] flex-col items-center text-center animate-slide-up">
        <input
          ref={fileRef}
          type="file"
          accept="video/*,image/*"
          className="hidden"
          onChange={(e) => {
            const f = e.target.files?.[0]
            if (f) void s.importLocalVideoFile(f)
            e.currentTarget.value = ''
          }}
        />
        {!s.isMobileLayout && <Illustration isZh={isZh} />}
        <h2 className="mt-4 text-[20px] leading-7 font-semibold tracking-tight text-fg sm:mt-8 sm:text-[22px] sm:leading-8">
          {t('empty.title')}
        </h2>
        <p className="mt-2 max-w-[490px] text-body text-fg-2">
          {t('empty.desc')}
        </p>

        <div className="mt-5 flex flex-wrap items-center justify-center gap-2 sm:mt-6">
          <span className="text-micro text-fg-3">{t('empty.tryDemo')}</span>
          {exampleLinks(locale).map((e) => (
            <button
              key={e.url}
              type="button"
              onClick={() => tryLink(e.url)}
              className="group flex h-8 items-center gap-2 rounded-lg border border-line-strong bg-tint-1 px-2.5 text-xs transition-colors hover:border-accent/40 hover:bg-accent/[0.06]"
            >
              <span className="text-fg-3 group-hover:text-accent-fg">{e.label}</span>
              <span className="font-mono text-fg-2">{e.url}</span>
            </button>
          ))}
        </div>
        {!s.isMobileLayout && (
          <div className="mt-3 flex items-center gap-1.5 text-micro text-fg-3">
            {isZh ? (
              <>
                复制链接后，在窗口任意位置按 <Kbd>Ctrl</Kbd>
                <Kbd>V</Kbd> 即可直接解析
              </>
            ) : (
              <>
                Copy any link and press <Kbd>Ctrl</Kbd>
                <Kbd>V</Kbd> anywhere to resolve
              </>
            )}
          </div>
        )}

        <div className="mt-5 flex flex-wrap items-center justify-center gap-2 rounded-xl border border-line bg-surface px-3.5 py-2 text-micro text-fg-2">
          <History size={13} className="text-accent-fg" />
          <Button size="xs" variant="ghost" onClick={() => s.setHistoryDrawerOpen(true)}>
            {t('empty.openHistoryDrawer')}
          </Button>
          <Button size="xs" variant="secondary" onClick={() => s.setWorkbenchScope('history')}>
            {t('empty.openHistoryTab')}
          </Button>
        </div>

        <div className="my-5 flex w-full max-w-[440px] items-center gap-3 text-micro text-fg-4 sm:my-7">
          <span className="h-px flex-1 bg-line" />
          {t('empty.quickStart')}
          <span className="h-px flex-1 bg-line" />
        </div>

        <div className="grid w-full grid-cols-1 gap-2.5 text-left sm:grid-cols-3 sm:gap-3">
          {s.account ? (
            <ActionCard icon={Users} title={t('empty.sniffChats')} desc={t('empty.sniffChatsDesc')} onClick={s.openChatBrowser} />
          ) : (
            <ActionCard icon={Users} title={t('empty.sniffChats')} desc={t('empty.sniffChatsDesc')} onClick={s.openChatBrowser} />
          )}
          <ActionCard icon={Bookmark} title={t('empty.syncSaved')} desc={t('empty.syncSavedDesc')} onClick={s.syncSaved} loading={s.syncing} />
          <ActionCard icon={FolderUp} title={t('empty.importLocal')} desc={t('empty.importLocalDesc')} onClick={triggerLocalImport} />
        </div>

        <div className="mt-8 flex w-full flex-col items-center gap-2 text-micro text-fg-3 sm:mt-10">
          <div className="flex flex-wrap items-center justify-center gap-2">
            <span className="shrink-0 rounded bg-ok/12 px-1.5 py-0.5 text-[10px] font-medium text-ok">
              {t('empty.domesticRow')}
            </span>
            <div className="flex flex-wrap items-center justify-center gap-1.5">
              {DOMESTIC_EXTERNAL_LIVE.map((p) => (
                <Tooltip key={p.id} label={`${p.name} · ${p.blurb}`}>
                  <span className="inline-flex rounded-md transition-transform hover:scale-110">
                    <PlatformGlyph id={p.id} size={18} />
                  </span>
                </Tooltip>
              ))}
            </div>
          </div>
          <div className="flex flex-wrap items-center justify-center gap-2">
            <span className="shrink-0 rounded bg-accent/14 px-1.5 py-0.5 text-[10px] font-medium text-accent-fg">
              {t('empty.overseasRow')}
            </span>
            <div className="flex flex-wrap items-center justify-center gap-1.5">
              <Tooltip label="Telegram · MTProto 8–16 线程">
                <span className="inline-flex rounded-md transition-transform hover:scale-110">
                  <PlatformGlyph id="telegram" size={18} />
                </span>
              </Tooltip>
              {OVERSEAS_EXTERNAL_LIVE.map((p) => (
                <Tooltip key={p.id} label={`${p.name} · ${p.blurb}`}>
                  <span className="inline-flex rounded-md transition-transform hover:scale-110">
                    <PlatformGlyph id={p.id} size={18} />
                  </span>
                </Tooltip>
              ))}
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}

function Illustration({ isZh }: { isZh: boolean }) {
  return (
    <div className="relative flex h-[156px] w-[360px] max-w-full items-center justify-center" aria-hidden>
      <div
        className="relative h-[128px] w-[312px] overflow-hidden rounded-[22px] border border-white/20 shadow-[0_24px_56px_-18px_rgb(15_31_46/0.55)]"
        style={{ background: 'linear-gradient(105deg, #f1f6f9 0%, #d1e0ea 40%, #264863 64%, #0d1b28 100%)' }}
      >
        <svg className="pointer-events-none absolute inset-0 h-full w-full" viewBox="0 0 312 128" fill="none">
          <path d="M168 -10 C190 42, 190 86, 168 138" stroke="#ffffff" strokeOpacity="0.32" strokeWidth="1" />
          <path d="M150 -10 C172 42, 172 86, 150 138" stroke="#ffffff" strokeOpacity="0.16" strokeWidth="0.75" />
          <path d="M132 -10 C154 42, 154 86, 132 138" stroke="#ffffff" strokeOpacity="0.10" strokeWidth="0.75" />
          <polygon points="84,0 138,0 210,128 156,128" fill="#ffffff" fillOpacity="0.06" />
        </svg>
        <div className="absolute inset-x-5 top-4 flex items-center justify-between">
          <span className="inline-flex items-center gap-1.5 font-mono text-[10px] font-medium tracking-[0.14em] text-[#0b1824] uppercase">
            <PlatformGlyph id="telegram" size={14} />
            OSS LITE
          </span>
          <span className="font-mono text-[10px] font-medium tracking-[0.1em] text-[#f5f8fb]">
            1080P MAX
          </span>
        </div>
        <div className="absolute inset-x-5 bottom-4 flex items-end justify-between">
          <div>
            <div className="text-[18px] leading-6 font-semibold tracking-tight text-[#0b1824]">
              TelePulse
            </div>
            <div className="font-mono text-[10px] font-medium text-[#0f1f2e]/90">
              {isZh ? '开源免费 · 多账号' : 'Open Source'}
            </div>
          </div>
          <div className="font-mono text-[26px] leading-none font-medium tracking-tight text-[#f5f8fb] tabular-nums">
            32+
          </div>
        </div>
      </div>
      <div className="absolute -top-1 left-1/2 flex h-7 -translate-x-1/2 items-center gap-2 rounded-full border border-line-strong bg-surface px-3 font-mono text-[11px] text-fg-2 shadow-[0_8px_20px_-8px_rgb(0_0_0/0.25)]">
        <Link2 size={12} className="text-accent-fg" />
        t.me/Telegram/441
      </div>
    </div>
  )
}

function ActionCard({
  icon: Icon,
  title,
  desc,
  onClick,
  loading,
}: {
  icon: LucideIcon
  title: string
  desc: string
  onClick: () => void
  loading?: boolean
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="group flex items-center gap-3 rounded-2xl border border-line bg-surface p-4 tp-card-shadow transition-colors hover:border-line-strong hover:bg-raised"
    >
      <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-tint-2 text-fg-2 transition-colors group-hover:text-accent-fg">
        {loading ? <Loader2 size={17} className="animate-spin" /> : <Icon size={17} />}
      </span>
      <span className="min-w-0">
        <span className="block text-body font-medium text-fg">{title}</span>
        <span className="block truncate text-micro text-fg-3">{desc}</span>
      </span>
    </button>
  )
}
