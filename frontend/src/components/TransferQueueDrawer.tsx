import { memo } from 'react'
import { ArrowDownToLine, ExternalLink, FolderOpen, Pause, Play, RotateCcw, X } from 'lucide-react'
import { Button, Chip, GlassDrawer, IconButton, Progress, useDrawerPresence } from '@/components/ui'
import { formatBytes } from '@/lib/format'
import { isImageMimeOrName, maskPrivacyTitle, scrubPrivacyDiagnostic } from '@/lib/privacy'
import { filePath, useAppStore, useTasks } from '@/store'

const MB = 1024 ** 2

export const TransferQueueDrawer = memo(function TransferQueueDrawer() {
  const { queueDrawerOpen } = useAppStore()
  const present = useDrawerPresence(queueDrawerOpen)
  if (!present) return null
  return <TransferQueueDrawerBody />
})

function TransferQueueDrawerBody() {
  const s = useAppStore()
  const tasks = useTasks()

  const downloading = tasks.filter((t) => t.status === 'downloading')
  const queued = tasks.filter((t) => t.status === 'queued')
  const resumable = tasks.filter((t) => t.status === 'paused' || t.status === 'failed')
  const done = tasks.filter((t) => t.status === 'done')
  const list = [...downloading, ...queued.slice(0, 6), ...resumable.slice(0, 8), ...done.slice(0, 4)]
  const hiddenCount = tasks.length - list.length
  const activeCount = downloading.length + queued.length
  const speed = downloading.reduce((acc, t) => acc + t.speed, 0)

  return (
    <GlassDrawer
      open={s.queueDrawerOpen}
      onClose={() => s.setQueueDrawerOpen(false)}
      width={388}
      ariaLabel="快速传输队列"
      className="select-none"
    >
      <div className="flex shrink-0 items-center gap-2 border-b border-[var(--tp-glass-border)] px-5 py-3.5">
        <div className="min-w-0 flex-1">
          <div className="tp-eyebrow text-fg-3">TRANSFER · QUEUE</div>
          <div className="mt-0.5 flex items-center gap-2">
            <h2 className="text-title font-semibold text-fg">快速传输队列</h2>
            {speed > 0 && (
              <Chip tone="accent" className="tp-readout">
                {(speed / MB).toFixed(1)} MB/s
              </Chip>
            )}
          </div>
        </div>
        <IconButton icon={X} label="关闭队列抽屉" size="sm" onClick={() => s.setQueueDrawerOpen(false)} />
      </div>

      {(activeCount > 0 || resumable.length > 0) && (
        <div className="flex shrink-0 items-center justify-between border-b border-[var(--tp-glass-border)] px-5 py-2.5 text-micro text-fg-2">
          <span>
            {activeCount > 0
              ? `${activeCount} 项正在传输或排队`
              : `${resumable.length} 项已暂停或待重试`}
          </span>
          <div className="flex items-center gap-1.5">
            <Button size="xs" variant="ghost" icon={Pause} disabled={activeCount === 0} onClick={s.pauseAll}>
              全部暂停
            </Button>
            <Button size="xs" variant="ghost" icon={Play} disabled={resumable.length === 0} onClick={s.startAll}>
              全部开始
            </Button>
          </div>
        </div>
      )}

      <div className="flex-1 space-y-3 overflow-y-auto p-5">
        {list.length === 0 ? (
          <div className="flex h-full min-h-[240px] flex-col items-center justify-center gap-2 text-center">
            <ArrowDownToLine size={24} className="text-fg-4" />
            <div className="text-body font-medium text-fg-2">当前暂无下载任务</div>
            <p className="max-w-[240px] text-micro text-fg-3">
              在工作台解析媒体并点击下载后，这里会实时展示并发分片速率与进度。
            </p>
          </div>
        ) : (
          list.map((t) => {
            const m = s.mediaById[t.mediaId]
            const title = m
              ? maskPrivacyTitle(m.title, s.privacyMode, m.mediaKind === 'image' || isImageMimeOrName(undefined, m.fileName) ? 'image' : 'video')
              : s.privacyMode
                ? '已隐藏媒体'
                : t.mediaId
            const targetPath = t.localPath || m?.localPath || (m ? filePath(m, s.downloadDir) : '')
            const indeterminate = t.total <= 0 && (t.status === 'downloading' || t.status === 'queued')
            const pct = t.total > 0 ? Math.min(1, t.received / t.total) : t.status === 'done' ? 1 : 0
            const displayError = t.error ? scrubPrivacyDiagnostic(t.error, s.privacyMode) : ''

            return (
              <div key={t.id} className="rounded-xl border border-transparent bg-[var(--tp-glass-row)] p-3.5 transition-colors hover:border-[var(--tp-glass-border)] hover:bg-[var(--tp-glass-row-hover)]">
                <div className="flex items-start gap-2.5">
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-card font-medium text-fg">{title}</div>
                    <div className="tp-readout mt-1 flex items-center gap-2 text-[11px] text-fg-3">
                      <span>
                        {formatBytes(t.received)}
                        {t.total > 0 ? ` / ${formatBytes(t.total)}` : ''}
                      </span>
                      {!indeterminate && (
                        <>
                          <span>·</span>
                          <span>{Math.round(pct * 100)}%</span>
                        </>
                      )}
                      {t.status === 'downloading' && t.speed > 0 && (
                        <>
                          <span>·</span>
                          <span className="text-accent-fg">{(t.speed / MB).toFixed(1)} MB/s</span>
                        </>
                      )}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    {t.status === 'downloading' || t.status === 'queued' ? (
                      <IconButton size="xs" icon={Pause} label="暂停" onClick={() => s.pause(t.id)} />
                    ) : t.status === 'paused' || t.status === 'failed' ? (
                      <IconButton size="xs" icon={t.status === 'failed' ? RotateCcw : Play} label="继续" onClick={() => s.resume(t.id)} />
                    ) : targetPath ? (
                      <IconButton
                        size="xs"
                        icon={FolderOpen}
                        label="打开所在文件夹"
                        onClick={() => s.reveal(targetPath)}
                      />
                    ) : null}
                  </div>
                </div>
                <Progress value={indeterminate ? null : pct} status={t.status} resumeAt={t.resumeAt} size="xs" className="mt-2.5" />
                {displayError && <div className="mt-1.5 truncate text-micro text-bad">{displayError}</div>}
              </div>
            )
          })
        )}
        {hiddenCount > 0 && <div className="text-center text-micro text-fg-3">+{hiddenCount}</div>}
      </div>

      <div className="shrink-0 border-t border-[var(--tp-glass-border)] p-4">
        <Button
          variant="primary"
          size="md"
          icon={ExternalLink}
          className="w-full"
          onClick={() => {
            s.setQueueDrawerOpen(false)
            s.navigate('downloads')
          }}
        >
          打开完整下载管理页
        </Button>
      </div>
    </GlassDrawer>
  )
}
