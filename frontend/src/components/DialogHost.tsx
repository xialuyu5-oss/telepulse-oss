import { useState } from 'react'
import { Check, ChevronRight, CircleAlert, Copy, Info, X } from 'lucide-react'
import { Button, IconButton, Modal, ModalFooter } from '@/components/ui'
import { useFlag } from '@/lib/hooks'
import { scrubPrivacyDiagnostic } from '@/lib/privacy'
import { cn, copyText } from '@/lib/utils'
import { useAppStore } from '@/store'

export function DialogHost() {
  const s = useAppStore()
  const d = s.dialog
  const [showLog, setShowLog] = useState(false)
  const [copied, flag] = useFlag()
  return (
    <Modal open={!!d} onClose={s.closeDialog} width={500}>
      {d && (() => {
        const isConfirm = d.kind === 'confirm'
        return (
        <>
          <div className="flex gap-4 px-5 pt-5">
            <span
              className={cn(
                'flex h-10 w-10 shrink-0 items-center justify-center rounded-xl ring-1',
                isConfirm
                  ? 'bg-accent/12 text-accent-fg ring-accent/25'
                  : 'bg-bad/12 text-bad ring-bad/25',
              )}
            >
              {isConfirm ? <Info size={20} /> : <CircleAlert size={20} />}
            </span>
            <div className="min-w-0 flex-1">
              <h2 className="text-title font-semibold text-fg">{d.title}</h2>
              <p className="mt-1 text-body text-fg-2">{scrubPrivacyDiagnostic(d.message, s.privacyMode)}</p>
              {!isConfirm && d.code && (
                <div className="mt-2.5 inline-flex rounded-md bg-tint-2 px-2 py-1 font-mono text-micro text-fg-3 select-text">{d.code}</div>
              )}
            </div>
            <IconButton icon={X} label="关闭" onClick={s.closeDialog} className="-mt-1 -mr-1" />
          </div>
          {d.suggestions && (
            <div className="mx-5 mt-4 rounded-xl border border-line bg-surface p-3.5">
              <div className="text-micro font-medium text-fg-3">{isConfirm ? '操作说明' : '可以尝试'}</div>
              <ul className="mt-2 space-y-2">
                {d.suggestions.map((t, i) => (
                  <li key={t} className="flex gap-2.5 text-xs text-fg-2">
                    <span className="flex h-4 w-4 shrink-0 items-center justify-center rounded-full bg-tint-2 text-[10px] text-fg-3">{i + 1}</span>
                    {t}
                  </li>
                ))}
              </ul>
            </div>
          )}
          {d.log && (
            <div className="mx-5 mt-3">
              <button type="button" onClick={() => setShowLog(!showLog)} className="flex items-center gap-1 text-micro text-fg-3 hover:text-fg-2">
                <ChevronRight size={12} className={cn('transition-transform', showLog && 'rotate-90')} />
                技术详情
              </button>
              {showLog && (
                <pre className="mt-2 max-h-36 overflow-auto rounded-lg border border-line bg-tint-1 p-3 font-mono text-[11px] leading-5 text-fg-3 select-text animate-slide-down">
                  {scrubPrivacyDiagnostic(d.log, s.privacyMode)}
                </pre>
              )}
            </div>
          )}
          <ModalFooter className="mt-5">
            {!isConfirm && (
              <Button
                variant="ghost"
                size="sm"
                icon={copied ? Check : Copy}
                onClick={() => {
                  copyText(
                    [
                      d.title,
                      scrubPrivacyDiagnostic(d.message, s.privacyMode),
                      d.code,
                      d.log ? scrubPrivacyDiagnostic(d.log, s.privacyMode) : undefined,
                    ]
                      .filter(Boolean)
                      .join('\n'),
                  )
                  flag()
                }}
              >
                {copied ? '已复制' : '复制错误信息'}
              </Button>
            )}
            <span className="flex-1" />
            <Button variant="ghost" onClick={s.closeDialog}>
              {d.cancelLabel || (isConfirm ? '取消' : '我知道了')}
            </Button>
            {d.primary && (
              <Button
                variant="primary"
                onClick={() => {
                  s.closeDialog()
                  d.primary!.run()
                }}
              >
                {d.primary.label}
              </Button>
            )}
          </ModalFooter>
        </>
        )
      })()}
    </Modal>
  )
}
