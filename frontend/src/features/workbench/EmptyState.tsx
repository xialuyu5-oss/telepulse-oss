import { useEffect, useRef } from 'react'
import { Bookmark, FolderUp, Loader2, Users, type LucideIcon } from 'lucide-react'
import { Kbd } from '@/components/ui'
import { useI18n } from '@/lib/i18n'
import { exampleLinks, PlatformGlyph } from '@/lib/platforms'
import { useAppStore } from '@/store'

export function EmptyState() {
  const s = useAppStore()
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const fileRef = useRef<HTMLInputElement>(null)
  const tryLink = (url: string) => {
    if (s.parsing) return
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
    <div className="touch-scroll flex flex-1 justify-center overflow-y-auto px-4 py-4 sm:px-8">
      <div className="my-auto flex w-full max-w-[660px] flex-col items-center text-center animate-slide-up">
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
        <div className="tp-eyebrow mt-5 text-fg-3">
          {isZh ? 'OPEN SOURCE · 2 VIDEOS / DAY · 1080P MAX' : 'OPEN SOURCE · 2 DISTINCT VIDEOS / DAY · 1080P MAX'}
        </div>
        <h2 className="tp-display mt-2 text-fg">
          {t('empty.title')}
        </h2>
        {isZh ? (
          <p className="mt-2.5 max-w-[540px] text-[13.5px] leading-[22px] text-fg-2">
            <span className="sm:block">
              支持 Telegram MTProto 与国内外主流平台，
              <span className="whitespace-nowrap">每日限 2 条</span>
              <span className="whitespace-nowrap">独立视频</span>。
            </span>
            <span className="sm:block">
              网页提取上限 <span className="whitespace-nowrap">1080P</span>，Telegram 与直链保持
              <span className="whitespace-nowrap">原画质</span>并支持
              <span className="whitespace-nowrap">边下边播</span>。
            </span>
          </p>
        ) : (
          <p className="mt-2.5 max-w-[520px] text-[13.5px] leading-[22px] text-pretty text-fg-2">
            {t('empty.desc')}
          </p>
        )}

        <div className="mt-5 grid w-full max-w-[660px] grid-cols-1 gap-2 sm:grid-cols-3">
          {exampleLinks(locale).map((e) => (
            <button
              key={e.url}
              type="button"
              title={e.url}
              onClick={() => tryLink(e.url)}
              className="group flex h-9 min-w-0 items-center gap-2 rounded-[10px] border border-line bg-surface px-3 text-xs tp-card-shadow transition-[border-color,background-color] duration-200 hover:border-line-strong hover:bg-raised"
            >
              <span className="inline-flex shrink-0 opacity-85 saturate-[0.8] transition-all duration-200 group-hover:opacity-100 group-hover:saturate-100">
                <PlatformGlyph id={e.id} size={14} />
              </span>
              <span className="shrink-0 font-medium text-fg">{e.label}</span>
              <span className="tp-readout min-w-0 flex-1 truncate text-left text-[11px] text-fg-3">
                {e.shortUrl}
              </span>
            </button>
          ))}
        </div>
        {!s.isMobileLayout && s.settings.clipboard_watch && (
          <div className="mt-2.5 flex items-center gap-1.5 text-micro text-fg-3">
            {isZh ? (
              <>
                在窗口任意位置按 <Kbd>Ctrl</Kbd>
                <Kbd>V</Kbd> 直接粘贴解析
              </>
            ) : (
              <>
                Press <Kbd>Ctrl</Kbd>
                <Kbd>V</Kbd> anywhere to resolve
              </>
            )}
          </div>
        )}

        <div className="mt-6 grid w-full grid-cols-1 gap-3 text-left sm:grid-cols-3">
          <ActionCard
            tag="GROUP SNIFFER"
            icon={Users}
            title={t('empty.sniffChats')}
            desc={t('empty.sniffChatsDesc')}
            onClick={s.openChatBrowser}
          />
          <ActionCard
            tag="SAVED MESSAGES"
            icon={Bookmark}
            title={t('empty.syncSaved')}
            desc={t('empty.syncSavedDesc')}
            onClick={s.syncSaved}
            loading={s.syncing}
          />
          <ActionCard
            tag="LOCAL MEDIA"
            icon={FolderUp}
            title={t('empty.importLocal')}
            desc={t('empty.importLocalDesc')}
            onClick={triggerLocalImport}
          />
        </div>

        <div className="tp-eyebrow mt-5 flex flex-wrap items-center justify-center gap-x-4 gap-y-1 text-[10px] tracking-[0.06em] text-fg-4">
          <span>{t('empty.domesticRow')} · B站 / 抖音 / 小红书 / 微博 / 西瓜 / 知乎</span>
          <span aria-hidden className="hidden text-line-strong sm:inline">|</span>
          <span>{t('empty.overseasRow')} · Telegram / YouTube / X / TikTok / Instagram</span>
        </div>
      </div>
    </div>
  )
}

function Illustration({ isZh }: { isZh: boolean }) {
  return (
    <div
      className="relative h-[88px] w-full max-w-[440px] overflow-hidden rounded-[18px] border border-white/35 shadow-[0_16px_34px_-16px_rgb(15_31_46/0.30)]"
      style={{ background: 'linear-gradient(110deg, #edf3f7 0%, #a3bed0 36%, #3a617e 68%, #0f1f2e 100%)' }}
      aria-hidden
    >
      <svg className="pointer-events-none absolute inset-0 h-full w-full" viewBox="0 0 440 88" fill="none">
        <path d="M240 -12 C266 28, 266 60, 240 100" stroke="#ffffff" strokeOpacity="0.34" strokeWidth="1" />
        <path d="M214 -12 C240 28, 240 60, 214 100" stroke="#ffffff" strokeOpacity="0.16" strokeWidth="0.75" />
        <polygon points="140,0 198,0 264,88 206,88" fill="#ffffff" fillOpacity="0.08" />
      </svg>
      <div className="relative flex h-full flex-col justify-between px-6 py-4 text-left">
        <div className="flex items-center justify-between">
          <span className="tp-eyebrow text-[10px] text-[#0f1f2e]/85">
            {isZh ? 'TELEPULSE · OSS' : 'TELEPULSE · OPEN SOURCE'}
          </span>
          <span className="tp-eyebrow text-[10px] text-[#edf3f7]/85">
            1080P MAX
          </span>
        </div>
        <div className="flex items-end justify-between">
          <span className="text-[20px] leading-none font-semibold tracking-[-0.025em] text-[#0b1824]">
            TelePulse
          </span>
          <span className="tp-readout text-[28px] leading-none font-medium tracking-[-0.03em] text-[#f5f8fb]">
            32+
          </span>
        </div>
      </div>
    </div>
  )
}

function ActionCard({
  tag,
  icon: Icon,
  title,
  desc,
  onClick,
  loading,
}: {
  tag: string
  icon: LucideIcon
  title: string
  desc: string
  onClick: () => void
  loading?: boolean
}) {
  const rafRef = useRef(0)
  useEffect(
    () => () => {
      if (rafRef.current) window.cancelAnimationFrame(rafRef.current)
    },
    [],
  )
  return (
    <button
      type="button"
      disabled={loading}
      onClick={onClick}
      onPointerMove={(e) => {
        if (e.pointerType !== 'mouse') return
        const el = e.currentTarget
        const x = e.clientX
        const y = e.clientY
        if (rafRef.current) return
        rafRef.current = window.requestAnimationFrame(() => {
          rafRef.current = 0
          const r = el.getBoundingClientRect()
          el.style.setProperty('--light-x', `${x - r.left}px`)
          el.style.setProperty('--light-y', `${y - r.top}px`)
          el.setAttribute('data-card-lit', '')
        })
      }}
      onPointerLeave={(e) => {
        if (rafRef.current) {
          window.cancelAnimationFrame(rafRef.current)
          rafRef.current = 0
        }
        e.currentTarget.removeAttribute('data-card-lit')
      }}
      className="group relative flex flex-col gap-1.5 overflow-hidden rounded-2xl border border-line bg-surface p-4 text-left tp-card-shadow transition-[border-color,background-color] duration-200 hover:border-line-strong hover:bg-raised disabled:opacity-70 disabled:cursor-wait"
    >
      <span className="ql-card-light" aria-hidden />
      <div className="flex items-center justify-between">
        <span className="tp-eyebrow text-[9.5px] text-fg-3">{tag}</span>
        <span className="text-fg-3 transition-colors group-hover:text-accent-fg">
          {loading ? <Loader2 size={14} className="animate-spin" /> : <Icon size={14} />}
        </span>
      </div>
      <span className="text-card font-semibold text-fg">{title}</span>
      <span className="text-micro leading-[17px] text-fg-3">{desc}</span>
    </button>
  )
}
