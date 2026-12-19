import { CircleAlert, CircleCheck, Info, Loader2, TriangleAlert, X } from 'lucide-react'
import { Button, IconButton } from '@/components/ui'
import { scrubPrivacyDiagnostic } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { useAppStore, type BannerTone } from '@/store'

const TONE: Record<BannerTone, { icon: typeof Info; box: string; icon_: string }> = {
  loading: { icon: Loader2, box: 'border-accent/25 bg-accent/[0.07]', icon_: 'text-accent-fg animate-spin' },
  success: { icon: CircleCheck, box: 'border-ok/20 bg-ok/[0.06]', icon_: 'text-ok' },
  error: { icon: CircleAlert, box: 'border-bad/25 bg-bad/[0.07]', icon_: 'text-bad' },
  warning: { icon: TriangleAlert, box: 'border-warn/25 bg-warn/[0.06]', icon_: 'text-warn' },
  info: { icon: Info, box: 'border-line-strong bg-tint-1', icon_: 'text-fg-2' },
}

export function StatusBanner({ className }: { className?: string }) {
  const { banner, dismissBanner, privacyMode } = useAppStore()
  if (!banner) return null
  const t = TONE[banner.tone]
  const Icon = t.icon
  return (
    <div
      key={banner.id}
      role="status"
      className={cn('relative flex items-center gap-3 overflow-hidden rounded-xl border py-2 pr-2 pl-3.5 animate-slide-down', t.box, className)}
    >
      <Icon size={16} className={cn('shrink-0', t.icon_)} />
      <div className="flex min-w-0 flex-1 items-baseline gap-2.5">
        <span className="shrink-0 truncate text-body font-medium text-fg">{scrubPrivacyDiagnostic(banner.title, privacyMode)}</span>
        {banner.detail && <span className="min-w-0 truncate text-xs text-fg-3">{scrubPrivacyDiagnostic(banner.detail, privacyMode)}</span>}
      </div>
      {banner.action && (
        <Button size="sm" variant="subtle" onClick={banner.action.run}>
          {banner.action.label}
        </Button>
      )}
      {banner.tone !== 'loading' && <IconButton size="xs" icon={X} label="关闭" onClick={dismissBanner} />}
      {banner.tone === 'loading' && (
        <span className="absolute inset-x-0 bottom-0 h-[2px] overflow-hidden">
          <span className="absolute inset-y-0 left-0 w-1/4 bg-[linear-gradient(90deg,transparent,#5ea2ff,transparent)] animate-indeterminate" />
        </span>
      )}
    </div>
  )
}
