import { memo } from 'react'
import { ArrowDownToLine, Compass, Settings as SettingsIcon } from 'lucide-react'
import { useI18n } from '@/lib/i18n'
import { cn } from '@/lib/utils'
import { useActiveTaskCount, useAppStore } from '@/store'

export const MobileTabBar = memo(function MobileTabBar() {
  const s = useAppStore()
  const { t } = useI18n()
  const activeCount = useActiveTaskCount()

  const tabs = [
    {
      id: 'workbench' as const,
      label: t('nav.media'),
      icon: Compass,
      badge: 0,
      onClick: () => s.navigate('workbench'),
    },
    {
      id: 'downloads' as const,
      label: t('nav.transfer'),
      icon: ArrowDownToLine,
      badge: activeCount,
      onClick: () => s.navigate('downloads'),
    },
    {
      id: 'settings' as const,
      label: t('nav.settings'),
      icon: SettingsIcon,
      badge: 0,
      onClick: () => s.navigate('settings'),
    },
  ]

  return (
    <nav
      aria-label="主导航"
      className="pb-safe grid shrink-0 grid-cols-3 border-t border-line tp-glass-bar select-none"
    >
      {tabs.map(({ id, label, icon: Icon, badge, onClick }) => {
        const active = s.view === id
        return (
          <button
            key={id}
            type="button"
            onClick={onClick}
            className={cn(
              'relative flex h-[54px] flex-col items-center justify-center gap-0.5 text-[11px] font-medium transition-colors active:bg-tint-1',
              active ? 'text-accent-fg' : 'text-fg-3',
            )}
          >
            <span className="relative flex h-6 w-6 items-center justify-center">
              <Icon size={19} strokeWidth={active ? 2.1 : 1.75} />
              {badge > 0 && (
                <span className="absolute -top-1 -right-2.5 flex h-4 min-w-[16px] items-center justify-center rounded-full bg-[var(--color-accent-btn)] px-1 font-mono text-[10px] font-semibold text-[var(--color-accent-ink)] tabular-nums">
                  {badge > 99 ? '99+' : badge}
                </span>
              )}
            </span>
            <span>{label}</span>
          </button>
        )
      })}
    </nav>
  )
})
