import { useEffect, useMemo, useRef, useState } from 'react'
import { Bookmark, CircleCheck, CircleHelp, Link2, TriangleAlert, X, Zap } from 'lucide-react'
import { Button, IconButton, Kbd } from '@/components/ui'
import { useI18n } from '@/lib/i18n'
import { detectLinks, platformById, PlatformGlyph, type DetectedLink } from '@/lib/platforms'
import { maskPrivacyUrl } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { useAppStore } from '@/store'
import type { PlatformId } from '@/types'

export function LinkBar() {
  const s = useAppStore()
  const { t } = useI18n()
  const inputRef = useRef<HTMLInputElement>(null)
  const [revealed, setRevealed] = useState(false)
  useEffect(() => {
    if (s.privacyMode) setRevealed(false)
  }, [s.privacyMode])
  useEffect(() => {
    const onBoss = () => {
      setRevealed(false)
      inputRef.current?.blur()
    }
    window.addEventListener('telepulse:boss-hide', onBoss)
    return () => window.removeEventListener('telepulse:boss-hide', onBoss)
  }, [])
  const links = useMemo(() => detectLinks(s.linkText), [s.linkText])
  const ok = links.filter((l) => l.supported)
  const busy = !!s.parsing
  const maskedInput = s.privacyMode && !revealed && !!s.linkText.trim()
  const visibleLinks = maskedInput ? [] : links
  const submit = () => {
    if (ok.length && !busy) s.parse(ok.map((l) => l.url).join(' '))
  }

  return (
    <div className="@container">
      <div className="flex items-center gap-1.5 rounded-2xl border border-line bg-surface p-1.5 pl-2 transition-[border-color,box-shadow] duration-200 focus-within:border-fg/45 focus-within:shadow-[0_0_0_3px_var(--color-tint-2)] sm:gap-2 sm:p-2 sm:pl-2.5">
        {(!s.isMobileLayout || visibleLinks.length > 0) && <DetectChip links={visibleLinks} />}
        <input
          ref={inputRef}
          type="text"
          readOnly={maskedInput}
          value={maskedInput ? maskPrivacyUrl(s.linkText, true) : s.linkText}
          onPointerDown={(e) => {
            if (e.button === 0) setRevealed(true)
          }}
          onBlur={() => setRevealed(false)}
          onChange={(e) => {
            setRevealed(true)
            s.setLinkText(e.target.value)
          }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return
            if (e.key === 'Enter') {
              submit()
              return
            }
            if (e.key === 'Escape' && s.privacyMode) {
              setRevealed(false)
              return
            }
            if (
              maskedInput &&
              (e.key === 'F2' ||
                e.key === 'Backspace' ||
                e.key === 'Delete' ||
                (!e.ctrlKey && !e.metaKey && !e.altKey && e.key.length === 1))
            ) {
              setRevealed(true)
            }
          }}
          onPaste={(e) => {
            const txt = e.clipboardData.getData('text')
            if (maskedInput || /\n/.test(txt)) {
              e.preventDefault()
              const clean = txt.split(/\s+/).filter(Boolean).join(' ')
              if (maskedInput && !clean) return
              setRevealed(true)
              s.setLinkText(maskedInput ? clean : s.linkText ? `${s.linkText} ${clean}` : clean)
            }
          }}
          placeholder={
            s.isMobileLayout
              ? t('linkbar.placeholderMobile')
              : t('linkbar.placeholder')
          }
          spellCheck={false}
          aria-label="视频链接"
          className="h-9 min-w-0 flex-1 bg-transparent font-mono text-[13px] text-fg outline-none placeholder:font-sans placeholder:text-fg-4 sm:h-10"
        />
        {s.linkText && (
          <IconButton
            icon={X}
            label="清空"
            onClick={() => {
              setRevealed(true)
              s.setLinkText('')
              inputRef.current?.focus()
            }}
          />
        )}
        <div className="mx-0.5 hidden h-6 w-px bg-line sm:block" />
        <Button
          variant="ghost"
          size="lg"
          icon={Bookmark}
          loading={s.syncing}
          onClick={s.syncSaved}
          title={t('linkbar.syncSaved')}
          className="hidden shrink-0 px-2.5 sm:inline-flex @[560px]:px-3 [&>span]:hidden @[560px]:[&>span]:inline"
        >
          {t('linkbar.syncSaved')}
        </Button>
        <Button
          variant="primary"
          size={s.isMobileLayout ? 'md' : 'lg'}
          icon={Zap}
          loading={busy}
          disabled={!ok.length}
          onClick={submit}
          className="shrink-0 px-3 @[560px]:min-w-[116px]"
        >
          {busy ? t('linkbar.parsing') : s.isMobileLayout ? t('linkbar.parseShort') : t('linkbar.parseNow')}
        </Button>
      </div>
      <Helper links={visibleLinks} clipboardWatch={s.settings.clipboard_watch} />
    </div>
  )
}

function DetectChip({ links }: { links: DetectedLink[] }) {
  const { locale, t } = useI18n()
  const isZh = locale.startsWith('zh')
  const base = 'flex h-8 shrink-0 items-center gap-2 rounded-lg pr-2.5 text-xs font-medium'
  if (!links.length) {
    return (
      <span className={cn(base, 'gap-1.5 bg-tint-2 pl-2.5 font-normal text-fg-3')}>
        <Link2 size={14} />
        {t('linkbar.autoDetect')}
      </span>
    )
  }
  if (links.length > 1) {
    const platforms = [...new Set(links.map((l) => l.platform).filter(Boolean))] as PlatformId[]
    return (
      <span className={cn(base, 'bg-accent/12 pl-1.5 text-accent-fg')}>
        <span className="flex -space-x-1.5">
          {platforms.map((p) => (
            <PlatformGlyph key={p} id={p} size={18} className="rounded-full ring-2 ring-surface" />
          ))}
        </span>
        {isZh ? `${links.length} 条链接` : `${links.length} links`}
      </span>
    )
  }
  const l = links[0]
  if (!l.platform) {
    return (
      <span className={cn(base, 'gap-1.5 bg-warn/10 pl-2.5 text-warn')}>
        <CircleHelp size={14} />
        {isZh ? '未识别' : 'Unrecognized'}
      </span>
    )
  }
  const p = platformById(l.platform)
  const soon = p.status === 'soon'
  return (
    <span className={cn(base, 'pl-1.5', soon ? 'bg-tint-2 text-fg-2' : l.supported ? 'bg-accent/15 text-accent-fg' : 'bg-warn/10 text-warn')}>
      <PlatformGlyph id={p.id} size={18} muted={soon} />
      {p.name}
      {soon && <span className="rounded border border-line-strong px-1 text-[10px] leading-4 font-normal text-fg-3">{isZh ? '即将支持' : 'Soon'}</span>}
    </span>
  )
}

function Helper({ links, clipboardWatch }: { links: DetectedLink[]; clipboardWatch: boolean }) {
  const { locale } = useI18n()
  const isZh = locale.startsWith('zh')
  const wrap = 'mt-2 flex h-5 items-center gap-1.5 overflow-hidden px-2 text-micro whitespace-nowrap'
  if (!links.length) {
    return (
      <div className={cn(wrap, 'flex-wrap gap-x-5 gap-y-1 text-fg-3')}>
        <span className="flex items-center gap-1.5">
          <code className="tp-readout text-[11px] font-medium text-fg-2">{isZh ? 't.me/频道/123' : 't.me/channel/123'}</code>
          <span className="text-fg-4">Telegram</span>
        </span>
        <span className="flex items-center gap-1.5">
          <code className="tp-readout text-[11px] font-medium text-fg-2">bilibili.com/BV…</code>
          <span className="text-fg-4">{isZh ? 'B站 / 抖音 / 小红书' : 'CN Sites'}</span>
        </span>
        <span className="hidden items-center gap-1.5 @[620px]:flex">
          <code className="tp-readout text-[11px] font-medium text-fg-2">youtu.be / x.com</code>
          <span className="text-fg-4">{isZh ? '海外代理分流' : 'Global Sites'}</span>
        </span>
        {clipboardWatch && (
          <span className="ml-auto hidden items-center gap-1.5 2xl:flex">
            <Kbd>Ctrl</Kbd>
            <Kbd>V</Kbd> {isZh ? '随时粘贴' : 'paste anywhere'}
          </span>
        )}
      </div>
    )
  }
  if (links.length > 1) {
    const ok = links.filter((l) => l.supported).length
    const skip = links.length - ok
    return (
      <div className={cn(wrap, 'text-fg-2')}>
        <CircleCheck size={13} className="text-ok" />
        {isZh ? (
          <>
            {ok} 条可解析{skip > 0 && <span className="text-fg-3"> · {skip} 条暂不支持，将被跳过</span>}
            <span className="ml-auto text-fg-3">按 Enter 批量解析</span>
          </>
        ) : (
          <>
            {ok} supported{skip > 0 && <span className="text-fg-3"> · {skip} skipped</span>}
            <span className="ml-auto text-fg-3">Press Enter to resolve batch</span>
          </>
        )}
      </div>
    )
  }
  const l = links[0]
  if (l.kind === 'invite') {
    return (
      <div className={cn(wrap, 'text-warn')}>
        <TriangleAlert size={13} />
        {isZh
          ? '群组邀请链接 · 需要当前账号已加入该群组才能读取视频'
          : 'Group invite link · Your signed-in account must already be a member'}
      </div>
    )
  }
  if (l.kind === 'channel') {
    return (
      <div className={cn(wrap, 'text-warn')}>
        <TriangleAlert size={13} />
        {isZh
          ? '这是频道主页链接 · 请在 Telegram 中右键具体消息 → 复制消息链接'
          : 'Channel profile URL · Right-click a specific message in Telegram → Copy Message Link'}
      </div>
    )
  }
  if (!l.supported) {
    return (
      <div className={cn(wrap, 'text-bad')}>
        <CircleHelp size={13} />
        {isZh
          ? '无法识别该链接 · 请确认粘贴 t.me 或 http(s):// 视频页链接'
          : 'Unrecognized link · Paste a valid t.me or http(s):// video URL'}
      </div>
    )
  }
  return (
    <div className={cn(wrap, 'text-fg-2')}>
      <CircleCheck size={13} className="text-ok" />
      {isZh ? `已识别 · ${l.label}` : `Detected · ${l.label}`}
      <span className="ml-auto text-fg-3">{isZh ? '按 Enter 立即解析' : 'Press Enter to resolve'}</span>
    </div>
  )
}
