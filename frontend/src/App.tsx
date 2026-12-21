import { lazy, Suspense, useLayoutEffect } from 'react'
import { DialogHost } from '@/components/DialogHost'
import { HistoryDrawer } from '@/components/HistoryDrawer'
import { MobileTabBar } from '@/components/MobileTabBar'
import { MobileTopBar } from '@/components/MobileTopBar'
import { Sidebar } from '@/components/Sidebar'
import { TitleBar } from '@/components/TitleBar'
import { Toasts } from '@/components/Toasts'
import { TransferQueueDrawer } from '@/components/TransferQueueDrawer'
import { Workbench } from '@/features/workbench/Workbench'
import { useI18n } from '@/lib/i18n'
import { cn } from '@/lib/utils'
import { StoreProvider, useAppStore } from '@/store'

const Settings = lazy(() => import('@/features/settings/Settings').then((m) => ({ default: m.Settings })))
const Downloads = lazy(() => import('@/features/downloads/Downloads').then((m) => ({ default: m.Downloads })))
const Onboarding = lazy(() => import('@/features/onboarding/Onboarding').then((m) => ({ default: m.Onboarding })))
const ChatBrowserModal = lazy(() =>
  import('@/features/workbench/ChatBrowserModal').then((m) => ({ default: m.ChatBrowserModal })),
)
const StreamPlayer = lazy(() => import('@/components/StreamPlayer').then((m) => ({ default: m.StreamPlayer })))
const QuotaModal = lazy(() => import('@/components/QuotaModal').then((m) => ({ default: m.QuotaModal })))

export default function App() {
  return (
    <StoreProvider>
      <Shell />
    </StoreProvider>
  )
}

function Shell() {
  const s = useAppStore()
  const { locale, rtl } = useI18n()
  const modalDrawerOpen = !s.isMobileLayout && (s.historyDrawerOpen || s.queueDrawerOpen)
  useLayoutEffect(() => {
    document.documentElement.lang = locale
    document.documentElement.dir = rtl ? 'rtl' : 'ltr'
  }, [locale, rtl])

  return (
    <div
      lang={locale}
      dir={rtl ? 'rtl' : 'ltr'}
      className={cn(
        'flex h-[100dvh] w-screen flex-col overflow-hidden bg-canvas text-fg select-none',
        !s.isMobileLayout && 'min-h-[560px]',
      )}
    >
      {s.isMobileLayout ? <MobileTopBar /> : <TitleBar />}
      <div
        data-receded={modalDrawerOpen ? 'true' : undefined}
        inert={modalDrawerOpen || undefined}
        className="tp-stage-shell flex min-h-0 flex-1"
      >
        {!s.bootstrapped ? (
          <div className="flex flex-1 items-center justify-center text-body text-fg-3">正在连接 TelePulse 核心引擎…</div>
        ) : s.onboarding ? (
          <Suspense fallback={<div className="flex flex-1 items-center justify-center text-body text-fg-3">Loading…</div>}>
            <Onboarding />
          </Suspense>
        ) : (
          <>
            {!s.isMobileLayout && <Sidebar />}
            {s.view === 'workbench' && <Workbench />}
            {s.view === 'downloads' && (
              <Suspense fallback={<div className="flex flex-1 items-center justify-center text-body text-fg-3">Loading…</div>}>
                <Downloads />
              </Suspense>
            )}
            {s.view === 'settings' && (
              <Suspense fallback={<div className="flex flex-1 items-center justify-center text-body text-fg-3">Loading…</div>}>
                <Settings />
              </Suspense>
            )}
          </>
        )}
      </div>
      {s.isMobileLayout && s.bootstrapped && !s.onboarding && <MobileTabBar />}
      {!!s.streamSession && (
        <Suspense fallback={null}>
          <StreamPlayer />
        </Suspense>
      )}
      {s.chatBrowserOpen && (
        <Suspense fallback={null}>
          <ChatBrowserModal />
        </Suspense>
      )}
      {s.quotaOpen && (
        <Suspense fallback={null}>
          <QuotaModal />
        </Suspense>
      )}
      <TransferQueueDrawer />
      <HistoryDrawer />
      <DialogHost />
      <Toasts />
    </div>
  )
}
