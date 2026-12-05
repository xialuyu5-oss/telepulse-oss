import { useEffect } from 'react'
import { createPortal } from 'react-dom'
import { CircleAlert, CircleCheck, Info, X } from 'lucide-react'
import { LogoMark } from '@/components/ui'
import { useAppStore, type Toast } from '@/store'

export function Toasts() {
  const s = useAppStore()
  const system = s.toasts.filter((t) => t.kind === 'system')
  const inline = s.toasts.filter((t) => t.kind === 'inline')
  return createPortal(
    <>
      <div className="pointer-events-none fixed right-4 bottom-4 z-[160] flex w-[364px] flex-col gap-2">
        {system.map((t) => (
          <SystemToast key={t.id} t={t} />
        ))}
      </div>
      <div className="pointer-events-none fixed bottom-6 left-1/2 z-[160] flex -translate-x-1/2 flex-col items-center gap-2">
        {inline.map((t) => (
          <InlineToast key={t.id} t={t} />
        ))}
      </div>
    </>,
    document.body,
  )
}

function useAutoDismiss(id: number, ms: number) {
  const { dismissToast } = useAppStore()
  useEffect(() => {
    const t = window.setTimeout(() => dismissToast(id), ms)
    return () => clearTimeout(t)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, ms])
}

function SystemToast({ t }: { t: Toast }) {
  const s = useAppStore()
  useAutoDismiss(t.id, 9000)
  return (
    <div className="pointer-events-auto overflow-hidden rounded-lg border border-white/10 bg-[#202227]/98 shadow-[0_18px_44px_rgb(0_0_0/0.6)] animate-slide-in-right">
      <div className="flex items-center gap-2 px-3 pt-2.5 text-micro text-fg-3">
        <LogoMark size={14} />
        TelePulse
        <span className="ml-auto">现在</span>
        <button type="button" aria-label="关闭通知" onClick={() => s.dismissToast(t.id)} className="rounded p-0.5 hover:bg-white/10 hover:text-fg">
          <X size={12} />
        </button>
      </div>
      <div className="flex gap-3 px-3 pt-2 pb-3">
        {t.thumb && <img src={t.thumb} alt="" className="h-12 w-20 shrink-0 rounded object-cover" />}
        <div className="min-w-0">
          <div className="text-body font-semibold text-fg">{t.title}</div>
          <div className="mt-0.5 line-clamp-2 text-xs text-fg-2">{t.body}</div>
        </div>
      </div>
      {t.actions && (
        <div className="grid gap-1.5 px-3 pb-3" style={{ gridTemplateColumns: `repeat(${t.actions.length}, minmax(0, 1fr))` }}>
          {t.actions.map((a) => (
            <button
              key={a.label}
              type="button"
              className="h-8 rounded-md bg-white/[0.08] text-xs text-fg transition-colors hover:bg-white/[0.14]"
              onClick={() => {
                a.run()
                s.dismissToast(t.id)
              }}
            >
              {a.label}
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

function InlineToast({ t }: { t: Toast }) {
  const s = useAppStore()
  useAutoDismiss(t.id, 3400)
  const Icon = t.tone === 'ok' ? CircleCheck : t.tone === 'bad' ? CircleAlert : Info
  const color = t.tone === 'ok' ? 'text-ok' : t.tone === 'bad' ? 'text-bad' : 'text-accent-fg'
  return (
    <div className="pointer-events-auto flex max-w-[560px] items-center gap-2.5 rounded-xl border border-line-strong bg-[#17191f]/98 py-2 pr-2 pl-3 shadow-[0_14px_34px_rgb(0_0_0/0.55)] animate-slide-up">
      <Icon size={15} className={`shrink-0 ${color}`} />
      <span className="shrink-0 text-xs font-medium text-fg">{t.title}</span>
      {t.body && <span className="min-w-0 truncate text-micro text-fg-3">{t.body}</span>}
      {t.actions?.map((a) => (
        <button
          key={a.label}
          type="button"
          className="shrink-0 rounded-md px-2 py-1 text-micro font-medium text-accent-fg hover:bg-white/[0.06]"
          onClick={() => {
            a.run()
            s.dismissToast(t.id)
          }}
        >
          {a.label}
        </button>
      ))}
      {!t.actions?.length && <span className="w-1" />}
    </div>
  )
}
