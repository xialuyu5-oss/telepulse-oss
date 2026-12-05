import { useEffect, useState } from 'react'
import { CircleAlert, CircleCheck, Radar, RefreshCw } from 'lucide-react'
import { Button, Segmented, TextInput } from '@/components/ui'
import { backend, proxyConfigToUrl, type ProxyTestResult } from '@/lib/backend'
import { cn } from '@/lib/utils'
import { useAppStore } from '@/store'
import type { ProxyConfig, ProxyMode } from '@/types'

const OPTIONS: { mode: ProxyMode; title: string; sub: string }[] = [
  { mode: 'none', title: '直连', sub: '不使用代理' },
  { mode: 'clash', title: 'Clash', sub: '127.0.0.1:7890' },
  { mode: 'v2rayn', title: 'v2rayN', sub: '127.0.0.1:10808' },
  { mode: 'custom', title: '自定义', sub: '手动填写端口' },
]

export const proxyAddress = (p: ProxyConfig) => proxyConfigToUrl(p) ?? '直连'

export function ProxyPicker({ value, onChange }: { value: ProxyConfig; onChange: (p: ProxyConfig) => void }) {
  const s = useAppStore()
  const [testing, setTesting] = useState(false)
  const [result, setResult] = useState<ProxyTestResult | null>(null)
  const [scanning, setScanning] = useState(false)

  useEffect(() => {
    void s.refreshProxies()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const set = (patch: Partial<ProxyConfig>) => {
    onChange({ ...value, ...patch })
    setResult(null)
  }

  const runTest = () => {
    setTesting(true)
    setResult(null)
    void backend
      .testProxyConnection(proxyConfigToUrl(value))
      .then(setResult)
      .catch((e) => setResult({ ok: false, dc: 5, latency_ms: null, error: String(e) }))
      .finally(() => setTesting(false))
  }

  const scan = () => {
    setScanning(true)
    void s.refreshProxies().finally(() => setScanning(false))
  }

  const activePort = value.mode === 'clash' ? 7890 : value.mode === 'v2rayn' ? 10808 : value.mode === 'custom' ? Number(value.port) : 0
  const usingDetected = s.detectedProxies.some((p) => p.port === activePort)
  const recommended = s.detectedProxies[0]

  return (
    <div>
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-4" role="radiogroup">
        {OPTIONS.map((o) => {
          const active = value.mode === o.mode
          return (
            <button
              key={o.mode}
              type="button"
              role="radio"
              aria-checked={active}
              onClick={() => set({ mode: o.mode })}
              className={cn(
                'min-w-0 rounded-xl border px-3 py-2.5 text-left transition-[border-color,background-color]',
                active ? 'border-accent/60 bg-accent/[0.08] shadow-[0_0_0_1px_rgb(61_142_255/0.3)]' : 'border-line-strong bg-white/[0.02] hover:border-white/20',
              )}
            >
              <div className={cn('truncate text-body font-medium', active ? 'text-fg' : 'text-fg-2')}>{o.title}</div>
              <div className="mt-0.5 truncate font-mono text-[10.5px] text-fg-3">{o.mode === 'custom' && active ? `${value.host || '127.0.0.1'}:${value.port || '—'}` : o.sub}</div>
            </button>
          )
        })}
      </div>

      {value.mode === 'custom' && (
        <div className="mt-2.5 grid grid-cols-1 gap-2 sm:grid-cols-[156px_minmax(0,1fr)_96px] animate-slide-down">
          <Segmented
            block
            size="sm"
            value={value.protocol}
            onChange={(v) => set({ protocol: v })}
            options={[
              { value: 'socks5', label: 'SOCKS5' },
              { value: 'http', label: 'HTTP' },
            ]}
            className="h-9"
          />
          <TextInput mono value={value.host} onChange={(e) => set({ host: e.target.value })} aria-label="代理地址" />
          <TextInput mono value={value.port} onChange={(e) => set({ port: e.target.value.replace(/\D/g, '').slice(0, 5) })} aria-label="端口" leading=":" />
        </div>
      )}

      <div className="mt-2.5 flex items-center gap-2">
        {usingDetected ? (
          <span className="flex min-w-0 flex-1 items-center gap-1.5 text-micro text-ok">
            <Radar size={13} className="shrink-0" />
            本机端口 127.0.0.1:{activePort} 正在监听
          </span>
        ) : recommended ? (
          <span className="flex min-w-0 flex-1 items-center gap-1.5 text-micro text-fg-3">
            <Radar size={13} className="shrink-0 text-accent-fg" />
            检测到本机 {recommended.host}:{recommended.port} ({recommended.label}) 正在运行
            <button
              type="button"
              className="font-medium text-accent-fg hover:underline"
              onClick={() =>
                set({
                  mode: recommended.port === 7890 ? 'clash' : recommended.port === 10808 ? 'v2rayn' : 'custom',
                  host: recommended.host,
                  port: String(recommended.port),
                  protocol: recommended.protocol === 'http' ? 'http' : 'socks5',
                })
              }
            >
              使用此端口
            </button>
          </span>
        ) : (
          <span className="flex min-w-0 flex-1 items-center gap-1.5 text-micro text-fg-3">
            <Radar size={13} className="shrink-0 text-fg-4" />
            未检测到本机常见代理端口（可手动填写自定义端口）
          </span>
        )}
        <Button size="sm" variant="ghost" icon={RefreshCw} loading={scanning} onClick={scan}>
          重新探测
        </Button>
        <Button size="sm" onClick={runTest} loading={testing}>
          测试连接
        </Button>
      </div>
      {result?.ok && (
        <div className="mt-2 flex items-center gap-2 rounded-lg bg-ok/[0.07] px-3 py-2 text-micro text-ok animate-slide-down">
          <CircleCheck size={13} />
          连接正常 · 已握手 DC{result.dc} 新加坡 · 延迟 {result.latency_ms} ms
        </div>
      )}
      {result && !result.ok && (
        <div className="mt-2 flex items-center gap-2 rounded-lg bg-bad/[0.07] px-3 py-2 text-micro text-bad animate-slide-down">
          <CircleAlert size={13} />
          {result.error || `无法连接 ${proxyAddress(value)}`}
        </div>
      )}
    </div>
  )
}
