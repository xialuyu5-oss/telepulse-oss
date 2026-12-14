import { useRef } from 'react'
import { ArrowDownToLine, Bookmark, FolderUp, Link2, Loader2, Users, type LucideIcon } from 'lucide-react'
import { Kbd, Tooltip } from '@/components/ui'
import { useI18n } from '@/lib/i18n'
import { exampleLinks, LIVE_PLATFORMS, PlatformGlyph } from '@/lib/platforms'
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
          accept="video/*"
          className="hidden"
          onChange={(e) => {
            const f = e.target.files?.[0]
            if (f) void s.importLocalVideoFile(f)
            e.currentTarget.value = ''
          }}
        />
        {!s.isMobileLayout && <Illustration isZh={isZh} />}
        <h2 className="mt-4 text-[20px] leading-7 font-semibold tracking-tight text-fg sm:mt-8 sm:text-[22px] sm:leading-8">
          {t('empty.titlePro')}
        </h2>
        <p className="mt-2 max-w-[490px] text-body text-fg-2">
          {t('empty.descPro')}
        </p>

        <div className="mt-5 flex flex-wrap items-center justify-center gap-2 sm:mt-6">
          <span className="text-micro text-fg-3">{t('empty.tryDemo')}</span>
          {exampleLinks(locale).map((e) => (
            <button
              key={e.url}
              type="button"
              onClick={() => tryLink(e.url)}
              className="group flex h-8 items-center gap-2 rounded-lg border border-line-strong bg-white/[0.03] px-2.5 text-xs transition-colors hover:border-accent/40 hover:bg-accent/[0.06]"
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

        <div className="mt-8 flex flex-wrap items-center justify-center gap-2.5 text-micro text-fg-3 sm:mt-10">
          <span>{t('empty.supportedPlatforms')}</span>
          <div className="flex flex-wrap items-center justify-center gap-1.5">
            {LIVE_PLATFORMS.filter((p) => !['telegram', 'web', 'direct', 'local'].includes(p.id)).map((p) => (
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
  )
}

function Illustration({ isZh }: { isZh: boolean }) {
  return (
    <div className="relative h-[156px] w-[340px]" aria-hidden>
      <div className="absolute top-1/2 left-1/2 h-[160px] w-[320px] -translate-x-1/2 -translate-y-1/2 rounded-full bg-accent/[0.13] blur-3xl" />
      <div className="absolute top-9 left-1 flex h-[80px] w-[128px] -rotate-[7deg] flex-col justify-between rounded-xl bg-[linear-gradient(135deg,#192236,#0e1320)] p-2.5 opacity-65 shadow-2xl ring-1 ring-white/10">
        <PlatformGlyph id="bilibili" size={15} />
        <div className="space-y-1">
          <div className="h-1.5 w-16 rounded-full bg-white/20" />
          <div className="h-1 w-10 rounded-full bg-white/10" />
        </div>
      </div>
      <div className="absolute top-10 right-1 flex h-[80px] w-[128px] rotate-[7deg] flex-col justify-between rounded-xl bg-[linear-gradient(135deg,#1d1934,#10131e)] p-2.5 opacity-65 shadow-2xl ring-1 ring-white/10">
        <ArrowDownToLine size={14} className="text-accent-fg" />
        <div className="flex items-end gap-0.5">
          {[35, 70, 50, 90, 60, 40, 80, 55].map((h, idx) => (
            <span key={idx} style={{ height: `${Math.round(h * 0.22)}px` }} className="w-1.5 rounded-sm bg-accent/55" />
          ))}
        </div>
      </div>
      <div className="absolute top-[46px] left-1/2 h-[108px] w-[188px] -translate-x-1/2 overflow-hidden rounded-2xl bg-[radial-gradient(circle_at_70%_20%,rgb(61_142_255/0.38),#101522_62%,#090b10_100%)] shadow-[0_24px_60px_-12px_rgb(0_0_0/0.9)] ring-1 ring-white/15">
        <PlatformGlyph id="telegram" size={18} className="absolute top-2.5 left-2.5" />
        <span className="absolute top-2.5 right-2.5 rounded bg-white/10 px-1.5 py-0.5 font-mono text-[9px] text-white/80">
          WEB 1080P · OSS
        </span>
        <div className="absolute right-2.5 bottom-2.5 left-2.5">
          <div className="mb-1 flex justify-between font-mono text-[9.5px] text-white/80">
            <span>MTProto</span>
            <span>{isZh ? '8~16 线程' : '8–16 Threads'}</span>
          </div>
          <div className="h-1.5 overflow-hidden rounded-full bg-white/15">
            <div className="h-full w-[68%] rounded-full bg-[linear-gradient(90deg,#2f7cf0,#64aaff)]" />
          </div>
        </div>
      </div>
      <div className="absolute top-0 left-1/2 flex h-8 -translate-x-1/2 items-center gap-2 rounded-full border border-line-strong bg-[#15181e] px-3 font-mono text-micro text-fg-2 shadow-[0_10px_30px_-8px_rgb(0_0_0/0.8)]">
        <Link2 size={13} className="text-accent-fg" />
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
      className="group flex items-center gap-3 rounded-xl border border-line bg-surface p-3.5 transition-colors hover:border-white/[0.12] hover:bg-raised"
    >
      <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-white/[0.05] text-fg-2 transition-colors group-hover:text-accent-fg">
        {loading ? <Loader2 size={17} className="animate-spin" /> : <Icon size={17} />}
      </span>
      <span className="min-w-0">
        <span className="block text-body font-medium text-fg">{title}</span>
        <span className="block truncate text-micro text-fg-3">{desc}</span>
      </span>
    </button>
  )
}
