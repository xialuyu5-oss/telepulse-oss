import { ShieldCheck, Lock, RefreshCw, AlertTriangle, CheckCircle2 } from 'lucide-react'
import { Button, Chip, Modal, ModalFooter, ModalHeader } from '@/components/ui'
import { useAppStore } from '@/store'

export function QuotaModal() {
  const s = useAppStore()
  const q = s.quota
  const locked = Boolean(q.status_warning) || q.daily_remaining === 0

  return (
    <Modal open={s.quotaOpen} onClose={() => s.setQuotaOpen(false)} width={460}>
      <ModalHeader
        title="开源版每日提取额度"
        subtitle="TelePulse OSS 每日固定可免费解析 / 播放 / 下载最多 2 个不同视频（本地加密保险箱校验）"
        onClose={() => s.setQuotaOpen(false)}
      />

      <div className="space-y-4 px-5 pb-5">
        <div className="rounded-xl border border-line bg-white/[0.025] p-4">
          <div className="flex items-center justify-between gap-3">
            <div>
              <div className="text-micro text-fg-3">今日剩余可用名额（{q.day_label}）</div>
              <div className="mt-1 flex items-baseline gap-2">
                <span className="font-mono text-[28px] font-bold tracking-tight text-fg tabular-nums">
                  {q.daily_remaining}
                </span>
                <span className="text-body text-fg-3">/ {q.daily_limit} 个独立视频</span>
              </div>
            </div>
            <Chip tone={locked ? 'warn' : 'ok'} size="md">
              {locked ? '今日已用完' : `已用 ${q.daily_used} 次`}
            </Chip>
          </div>
          <div className="mt-3 h-2 overflow-hidden rounded-full bg-white/[0.06]">
            <div
              className={locked ? 'h-full rounded-full bg-warn transition-all' : 'h-full rounded-full bg-accent transition-all'}
              style={{ width: `${Math.min(100, Math.round((q.daily_used / Math.max(1, q.daily_limit)) * 100))}%` }}
            />
          </div>
          <div className="mt-2.5 flex items-center justify-between text-micro text-fg-3">
            <span>{q.reset_hint}</span>
            <span className="inline-flex items-center gap-1 text-ok">
              <ShieldCheck size={13} />
              {q.encrypted_vault_active ? 'AES-256-GCM + DPAPI 已保护' : '本地配额保护'}
            </span>
          </div>
        </div>

        {q.status_warning && (
          <div className="flex items-start gap-2.5 rounded-xl border border-bad/30 bg-bad/10 p-3 text-micro text-bad">
            <AlertTriangle size={15} className="mt-0.5 shrink-0" />
            <div className="leading-relaxed">{q.status_warning}</div>
          </div>
        )}

        <div className="space-y-2 rounded-xl border border-line bg-white/[0.015] p-3.5 text-micro leading-relaxed text-fg-2">
          <div className="flex items-center gap-2 font-medium text-fg">
            <Lock size={13} className="text-accent-fg" />
            <span>去重计数与开源限制说明</span>
          </div>
          <div className="flex items-start gap-2 text-fg-3">
            <CheckCircle2 size={13} className="mt-0.5 shrink-0 text-ok" />
            <span>同一视频在当天内反复解析、在线试播或下载，共享同一个名额，不重复扣减。</span>
          </div>
          <div className="flex items-start gap-2 text-fg-3">
            <CheckCircle2 size={13} className="mt-0.5 shrink-0 text-ok" />
            <span>播放列表解析若超出今日剩余名额，将自动截取至可消费数量上限。</span>
          </div>
          <div className="flex items-start gap-2 text-fg-3">
            <CheckCircle2 size={13} className="mt-0.5 shrink-0 text-ok" />
            <span>从本机导入视频及已下载到本地的视频可随时无限次离线播放与查看。</span>
          </div>
        </div>
      </div>

      <ModalFooter>
        <span className="flex-1" />
        <Button variant="subtle" icon={RefreshCw} onClick={() => void s.refreshQuota()}>
          刷新状态
        </Button>
        <Button variant="primary" onClick={() => s.setQuotaOpen(false)}>
          知道了
        </Button>
      </ModalFooter>
    </Modal>
  )
}
