import { useEffect, useRef, useState, type ReactNode } from 'react'
import {
  ArrowLeft,
  ArrowRight,
  Bookmark,
  Check,
  CircleAlert,
  ExternalLink,
  Eye,
  EyeOff,
  FolderOpen,
  KeyRound,
  Link2,
  Loader2,
  LockKeyhole,
  QrCode,
  RefreshCw,
  Download,
  Smartphone,
  type LucideIcon,
} from 'lucide-react'
import { ProxyPicker, proxyAddress } from '@/components/ProxyPicker'
import { Avatar, Button, Chip, Field, LogoMark, Segmented, TextInput } from '@/components/ui'
import { backend, type AuthEventPayload } from '@/lib/backend'
import { formatBytes } from '@/lib/format'
import { DC_LOCATION, PLATFORMS, PlatformGlyph } from '@/lib/platforms'
import { maskPrivacyAccount } from '@/lib/privacy'
import { cn } from '@/lib/utils'
import { useAppStore, type OnboardingStep } from '@/store'
import type { ProxyConfig } from '@/types'

const STEPS: { id: OnboardingStep; title: string; desc: string }[] = [
  { id: 'platform', title: '选择平台', desc: '选择要连接的视频来源' },
  { id: 'config', title: '连接配置', desc: 'API 凭据、网络代理与下载目录' },
  { id: 'login', title: '登录账号', desc: '扫码，或手机号 + 验证码' },
  { id: 'done', title: '完成', desc: '开始解析与下载' },
]

export function Onboarding() {
  const s = useAppStore()
  const step = s.onboarding ?? 'platform'
  return (
    <div className="flex min-h-0 min-w-0 flex-1 animate-fade-in">
      {!s.isMobileLayout && <BrandPanel step={step} />}
      <main className="relative flex min-w-0 flex-1 flex-col overflow-y-auto">
        {step !== 'done' && (
          <div className="absolute top-4 right-5 z-10">
            <Button variant="ghost" size="sm" onClick={s.closeOnboarding}>
              稍后再说
            </Button>
          </div>
        )}
        <div className="m-auto w-full max-w-[540px] px-4 py-6 sm:px-8 sm:py-12" key={step}>
          <div className="animate-slide-up">
            {step === 'platform' && <PlatformStep />}
            {step === 'config' && <ConfigStep />}
            {step === 'login' && <LoginStep />}
            {step === 'done' && <DoneStep />}
          </div>
        </div>
      </main>
    </div>
  )
}

function BrandPanel({ step }: { step: OnboardingStep }) {
  const idx = STEPS.findIndex((x) => x.id === step)
  return (
    <aside className="relative flex w-[360px] shrink-0 flex-col overflow-hidden border-r border-line bg-panel p-8 xl:w-[400px]">
      <div aria-hidden className="pointer-events-none absolute inset-0">
        <div className="absolute -top-28 -left-24 h-96 w-96 rounded-full bg-[radial-gradient(circle,rgb(61_142_255/0.22)_0%,transparent_70%)]" />
        <div className="absolute -right-24 bottom-4 h-80 w-80 rounded-full bg-[radial-gradient(circle,rgb(106_92_255/0.16)_0%,transparent_70%)]" />
        <div className="absolute inset-0 dot-grid [mask-image:linear-gradient(180deg,black_0%,transparent_65%)]" />
        <svg className="absolute right-0 bottom-28 left-0 w-full opacity-[0.35]" height="80" viewBox="0 0 400 80" preserveAspectRatio="none">
          <path
            d="M0 50 H120 L138 50 L150 18 L166 70 L182 30 L194 50 H260 L272 50 L282 36 L292 58 L302 50 H400"
            fill="none"
            stroke="url(#pulse)"
            strokeWidth="1.6"
            strokeLinejoin="round"
          />
          <defs>
            <linearGradient id="pulse" x1="0" x2="1">
              <stop offset="0" stopColor="#3d8eff" stopOpacity="0" />
              <stop offset="0.45" stopColor="#5ea2ff" />
              <stop offset="1" stopColor="#6a5cff" stopOpacity="0" />
            </linearGradient>
          </defs>
        </svg>
      </div>

      <div className="relative flex items-center gap-3">
        <LogoMark size={34} />
        <div>
          <div className="text-[17px] leading-6 font-semibold tracking-tight text-fg">TelePulse</div>
          <div className="text-micro text-fg-3">视频解析 · 断点续传 · 边下边播</div>
        </div>
      </div>

      <h1 className="relative mt-10 text-[26px] leading-[36px] font-semibold tracking-tight text-fg">
        把频道里的好视频，
        <br />
        高速存到本地。
      </h1>
      <p className="relative mt-3 text-body text-fg-2">全面支持 Telegram 与国内外主流视频平台（B站、抖音、小红书、YouTube、X、TikTok 等）。Telegram 仅需配置一次，其他平台可直接免登录解析。</p>

      <ol className="relative mt-10">
        {STEPS.map((st, i) => {
          const done = i < idx
          const active = i === idx
          return (
            <li key={st.id} className="relative flex gap-3.5 pb-6 last:pb-0">
              {i < STEPS.length - 1 && <span className={cn('absolute top-7 bottom-1 left-[13px] w-px', done ? 'bg-accent/60' : 'bg-line-strong')} />}
              <span
                className={cn(
                  'relative flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-xs font-semibold tabular-nums transition-colors',
                  done && 'bg-accent text-white',
                  active && 'bg-accent/15 text-accent-fg ring-2 ring-accent/70',
                  !done && !active && 'bg-tint-1 text-fg-4 ring-1 ring-line-strong',
                )}
              >
                {done ? <Check size={14} strokeWidth={3} /> : i + 1}
              </span>
              <div className="pt-0.5">
                <div className={cn('text-body font-medium', active ? 'text-fg' : done ? 'text-fg-2' : 'text-fg-3')}>{st.title}</div>
                <div className="text-micro text-fg-3">{st.desc}</div>
              </div>
            </li>
          )
        })}
      </ol>

      <div className="relative mt-auto flex gap-2.5 rounded-xl border border-line bg-surface p-3.5 text-micro text-fg-3">
        <LockKeyhole size={14} className="mt-px shrink-0 text-fg-2" />
        API 凭据与登录会话仅保存在本机 `.telepulse_data` 目录，TelePulse 不会上传你的任何账号信息。
      </div>
    </aside>
  )
}

function StepHeader({ eyebrow, title, desc }: { eyebrow: string; title: string; desc: ReactNode }) {
  return (
    <div>
      <div className="text-micro font-medium text-accent-fg">{eyebrow}</div>
      <h2 className="mt-1.5 text-[24px] leading-8 font-semibold tracking-tight text-fg">{title}</h2>
      <p className="mt-1.5 text-body text-fg-2">{desc}</p>
    </div>
  )
}

function Block({ title, aside, children }: { title: string; aside?: ReactNode; children: ReactNode }) {
  return (
    <section className="mt-6">
      <div className="mb-2.5 flex items-center justify-between">
        <h3 className="text-xs font-semibold text-fg">{title}</h3>
        {aside}
      </div>
      {children}
    </section>
  )
}

/* ——— Step 1 · platform ——— */

function PlatformStep() {
  const s = useAppStore()
  const tg = PLATFORMS[0]
  const multi = PLATFORMS.filter(
    (p) => p.status === 'live' && p.id !== 'telegram' && p.id !== 'web' && p.id !== 'direct' && p.id !== 'local',
  ).slice(0, 8)
  return (
    <>
      <StepHeader
        eyebrow="第 1 步 · 共 3 步"
        title="选择要连接的平台"
        desc="B站、抖音、小红书、YouTube、X、TikTok 等国内外主流平台已内置就绪（每日最多 2 个不同视频），可免登录直接使用；解析 Telegram 频道与私密群组需要完成下列配置。"
      />
      <button
        type="button"
        onClick={() => s.setOnboardingStep('config')}
        className="mt-6 flex w-full items-center gap-4 rounded-2xl border border-accent/60 bg-accent/[0.07] p-4 text-left shadow-[0_0_0_1px_rgb(61_142_255/0.3),0_18px_40px_-20px_rgb(61_142_255/0.5)]"
      >
        <PlatformGlyph id={tg.id} size={40} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="text-title font-semibold text-fg">{tg.name}</span>
            <Chip tone="ok" size="xs">
              MTProto 高速引擎
            </Chip>
          </div>
          <div className="mt-0.5 text-xs text-fg-2">{tg.blurb}</div>
        </div>
        <span className="flex h-5 w-5 items-center justify-center rounded-full bg-accent text-white">
          <Check size={12} strokeWidth={3} />
        </span>
      </button>
      <div className="mt-3 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
        {multi.map((p) => (
          <div key={p.id} className="flex items-center gap-3 rounded-xl border border-line bg-tint-1 p-3">
            <PlatformGlyph id={p.id} size={26} />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-1.5">
                <span className="truncate text-body font-medium text-fg">{p.name}</span>
                <Chip tone="ok" size="xs">
                  已支持
                </Chip>
              </div>
              <div className="truncate text-micro text-fg-3">{p.blurb}</div>
            </div>
          </div>
        ))}
      </div>
      <div className="mt-8 flex flex-wrap items-center justify-between gap-2">
        <Button variant="secondary" size="md" onClick={s.closeOnboarding}>
          暂不登录，先用免登录解析
        </Button>
        <div className="flex items-center gap-2">
          <Button variant="ghost" size="md" onClick={() => s.setOnboardingStep('config')}>
            高级配置
          </Button>
          <Button variant="primary" size="lg" icon={QrCode} onClick={() => void s.quickConnectQr()}>
            连接 Telegram 账号
          </Button>
        </div>
      </div>
    </>
  )
}

/* ——— Step 2 · config ——— */

function ConfigStep() {
  const s = useAppStore()
  const [apiId, setApiId] = useState(() => (s.savedConfig?.api_id ? String(s.savedConfig.api_id) : ''))
  const [apiHash, setApiHash] = useState(() => s.savedConfig?.api_hash || '')
  const [showHash, setShowHash] = useState(false)
  const [proxy, setProxy] = useState<ProxyConfig>(s.proxy)
  const [dir, setDir] = useState(s.downloadDir)
  const [freeBytes, setFreeBytes] = useState(s.diskFreeBytes)
  const [connecting, setConnecting] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (!dir) return
    void backend.getDiskFreeBytes(dir).then(setFreeBytes).catch(() => {})
  }, [dir])

  const effectiveId = Number(apiId)
  const effectiveHash = apiHash
  const idValid = /^\d{5,10}$/.test(apiId)
  const hashValid = /^[a-f0-9]{16,64}$/i.test(apiHash)

  const pickDir = () => {
    void backend.pickDirectory(dir).then((picked) => {
      if (picked) setDir(picked)
    })
  }

  const connect = () => {
    setError(null)
    setConnecting(true)
    void s
      .connectConfig(effectiveId, effectiveHash, proxy, dir)
      .then((res) => {
        if (res.state.state === 'authorized') {
          s.setOnboardingStep('done')
        } else {
          s.setOnboardingStep('login')
        }
      })
      .catch((err) => {
        setError(String(err))
      })
      .finally(() => setConnecting(false))
  }

  const detectedFirst = s.detectedProxies[0]

  return (
    <>
      <StepHeader
        eyebrow="第 2 步 · 共 3 步"
        title="连接配置"
        desc="请输入个人 Telegram API ID / Hash 连接官方 MTProto（仅使用 Telegram 私密群或收藏夹时需要；外站与直链解析可随时跳过登录）。"
      />

      <Block
        title="个人 Telegram API 凭据"
        aside={
          <button
            type="button"
            onClick={() => s.openExternal('https://my.telegram.org/apps')}
            className="flex items-center gap-1 text-micro font-medium text-accent-fg hover:underline"
          >
            前往 my.telegram.org/apps 申请
            <ExternalLink size={11} />
          </button>
        }
      >
        <div className="grid grid-cols-[1fr_1.7fr] gap-3">
          <Field label="API ID" error={apiId && !idValid ? '应为 5–10 位数字' : undefined}>
            <TextInput mono inputMode="numeric" placeholder="例如 31736065" value={apiId} invalid={!!apiId && !idValid} onChange={(e) => setApiId(e.target.value.trim())} />
          </Field>
          <Field label="API Hash" error={apiHash && !hashValid ? '应为 32 位十六进制字符' : undefined}>
            <TextInput
              mono
              type={showHash ? 'text' : 'password'}
              placeholder="32 位十六进制字符串"
              value={apiHash}
              invalid={!!apiHash && !hashValid}
              onChange={(e) => setApiHash(e.target.value.trim())}
              trailing={
                <button type="button" aria-label={showHash ? '隐藏' : '显示'} onClick={() => setShowHash(!showHash)} className="text-fg-3 hover:text-fg-2">
                  {showHash ? <EyeOff size={14} /> : <Eye size={14} />}
                </button>
              }
            />
          </Field>
        </div>
        <p className="mt-2.5 text-micro text-fg-3">
          遵循 Telegram 开发者条款：每个客户端需使用您自己名下应用申请的 api_id / api_hash；仅解析公众号直链或第三方视频站可点击上方返回「暂不登录」。
        </p>
      </Block>

      {!s.isMobileOs && (
        <Block title="网络代理">
          <ProxyPicker value={proxy} onChange={setProxy} />
        </Block>
      )}

      <Block title="下载目录">
        <div className="flex gap-2">
          <TextInput mono readOnly value={dir} leading={<FolderOpen size={14} />} wrapperClassName="flex-1" />
          <Button className="h-9" onClick={pickDir}>
            选择文件夹…
          </Button>
        </div>
        <p className="mt-2 text-micro text-fg-3">
          {freeBytes > 0 ? `剩余空间 ${formatBytes(freeBytes)} · ` : ''}
          下载文件默认保存在所配置的下载目录中
        </p>
      </Block>

      {error && (
        <div className="mt-5 flex gap-3 rounded-xl border border-bad/25 bg-bad/[0.06] p-3.5 animate-slide-down">
          <CircleAlert size={16} className="mt-0.5 shrink-0 text-bad" />
          <div className="min-w-0 flex-1">
            <div className="text-body font-medium text-fg">连接失败</div>
            <p className="mt-0.5 text-micro text-fg-2">{error}</p>
            {detectedFirst && (
              <Button
                size="xs"
                variant="subtle"
                className="mt-2"
                onClick={() => {
                  setProxy({
                    mode: detectedFirst.port === 7890 ? 'clash' : detectedFirst.port === 10808 ? 'v2rayn' : 'custom',
                    host: detectedFirst.host,
                    port: String(detectedFirst.port),
                    protocol: detectedFirst.protocol === 'http' ? 'http' : 'socks5',
                  })
                  setError(null)
                }}
              >
                改用检测到的 {detectedFirst.host}:{detectedFirst.port}
              </Button>
            )}
          </div>
        </div>
      )}

      <div className="mt-8 flex items-center gap-2">
        <Button variant="ghost" icon={ArrowLeft} onClick={() => s.setOnboardingStep('platform')}>
          上一步
        </Button>
        <span className="flex-1" />
        <Button variant="primary" size="lg" iconRight={ArrowRight} loading={connecting} disabled={!idValid || !hashValid} onClick={connect}>
          {connecting ? '正在连接 Telegram…' : '保存配置并连接'}
        </Button>
      </div>
    </>
  )
}

/* ——— Step 3 · login ——— */

function LoginStep() {
  const s = useAppStore()
  const [method, setMethod] = useState<'qr' | 'phone'>(s.isMobileLayout ? 'phone' : 'qr')
  const [needPasswordHint, setNeedPasswordHint] = useState<string | null>(() =>
    s.authState.state === 'waiting_two_factor_password' ? s.authState.hint : null,
  )

  const handleAuthReply = (res: AuthEventPayload) => {
    s.applyAuthResult(res)
    if (res.state.state === 'authorized') {
      s.setOnboardingStep('done')
    } else if (res.state.state === 'waiting_two_factor_password') {
      setNeedPasswordHint(res.state.hint)
    }
  }

  return (
    <>
      <StepHeader eyebrow="第 3 步 · 共 3 步" title="登录 Telegram 账号" desc="只需登录一次，之后启动 TelePulse 会自动恢复会话，且支持多账号一键切换。" />
      {s.savedAccounts.length > 0 && (
        <div className="mt-4 flex flex-wrap items-center gap-2 rounded-xl border border-line bg-surface px-3.5 py-2.5 text-xs text-fg-2">
          <span>已保存 {s.savedAccounts.length} 个本机账号：</span>
          {s.savedAccounts.map((acc, idx) => {
            const label = s.privacyMode ? `已保存账号 ${idx + 1}` : acc.display_name || acc.username || `ID ${acc.user_id}`
            return (
              <Button
                key={acc.user_id}
                size="xs"
                variant="secondary"
                icon={RefreshCw}
                onClick={() => void s.switchTelegramAccount(acc.user_id)}
              >
                切回 {label}
              </Button>
            )
          })}
        </div>
      )}
      {needPasswordHint !== null ? (
        <TwoFactor
          hint={needPasswordHint}
          onAuth={handleAuthReply}
          onBack={() => setNeedPasswordHint(null)}
        />
      ) : (
        <>
          <Segmented
            block
            size="md"
            value={method}
            onChange={setMethod}
            className="mt-6"
            options={[
              { value: 'qr', label: '扫码登录', icon: QrCode },
              { value: 'phone', label: '手机号登录', icon: Smartphone },
            ]}
          />
          {method === 'qr' ? (
            <QrLogin onAuth={handleAuthReply} />
          ) : (
            <PhoneLogin onAuth={handleAuthReply} />
          )}
        </>
      )}
      <div className="mt-8 flex items-center">
        <Button variant="ghost" icon={ArrowLeft} onClick={() => s.setOnboardingStep('config')}>
          修改连接配置
        </Button>
        <span className="ml-auto font-mono text-micro text-fg-3">{proxyAddress(s.proxy)}</span>
      </div>
    </>
  )
}

function QrLogin({ onAuth }: { onAuth: (res: AuthEventPayload) => void }) {
  const [qrSvg, setQrSvg] = useState<string | null>(null)
  const [left, setLeft] = useState(30)
  const [loading, setLoading] = useState(true)
  const [err, setErr] = useState<string | null>(null)
  const onAuthRef = useRef(onAuth)
  const mountedRef = useRef(true)
  const reqSeqRef = useRef(0)
  onAuthRef.current = onAuth

  const pollOnce = () => {
    if (!mountedRef.current) return Promise.resolve()
    const seq = ++reqSeqRef.current
    setErr(null)
    return backend
      .exportOrPollQrLogin()
      .then((res) => {
        if (!mountedRef.current || reqSeqRef.current !== seq) return
        if (res.state.state === 'waiting_qr_confirmation') {
          setQrSvg(res.state.qr_svg)
          setLeft(Math.max(1, res.state.expires_in_secs || 30))
        } else {
          onAuthRef.current(res)
        }
      })
      .catch((e) => {
        if (mountedRef.current && reqSeqRef.current === seq) setErr(String(e))
      })
      .finally(() => {
        if (mountedRef.current && reqSeqRef.current === seq) setLoading(false)
      })
  }

  useEffect(() => {
    mountedRef.current = true
    void pollOnce()
    const pollIv = window.setInterval(() => {
      void pollOnce()
    }, 2500)
    const tickIv = window.setInterval(() => {
      if (mountedRef.current) setLeft((l) => Math.max(0, l - 1))
    }, 1000)
    return () => {
      mountedRef.current = false
      window.clearInterval(pollIv)
      window.clearInterval(tickIv)
    }
  }, [])

  const R = 7
  const C = 2 * Math.PI * R

  return (
    <div className="mt-6 grid grid-cols-1 items-start justify-items-center gap-5 animate-fade-in sm:grid-cols-[auto_1fr] sm:justify-items-start sm:gap-7">
      <div>
        <div className="relative flex h-[224px] w-[224px] items-center justify-center rounded-2xl bg-white p-3.5 shadow-[0_24px_60px_-24px_rgb(61_142_255/0.6)]">
          {qrSvg ? (
            <div className="h-[196px] w-[196px]">
              <img
                src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(qrSvg)}`}
                alt="Telegram 登录二维码"
                className="h-full w-full object-contain"
                draggable={false}
              />
            </div>
          ) : (
            <div className="flex flex-col items-center gap-2 text-xs text-slate-500">
              <Loader2 size={24} className="animate-spin text-accent" />
              {loading ? '请求官方二维码…' : '等待刷新'}
            </div>
          )}
          <span className="absolute top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white p-1">
            <PlatformGlyph id="telegram" size={34} />
          </span>
        </div>
        <div className="mt-3 flex items-center justify-center gap-2 text-micro text-fg-3">
          <svg width="18" height="18" viewBox="0 0 18 18" className="-rotate-90" aria-hidden>
            <circle cx="9" cy="9" r={R} fill="none" stroke="rgb(255 255 255 / 0.1)" strokeWidth="2" />
            <circle
              cx="9"
              cy="9"
              r={R}
              fill="none"
              stroke="#5ea2ff"
              strokeWidth="2"
              strokeLinecap="round"
              strokeDasharray={C}
              strokeDashoffset={C * (1 - Math.min(30, left) / 30)}
              className="transition-[stroke-dashoffset] duration-1000 ease-linear"
            />
          </svg>
          <span className="tabular-nums">{left} 秒后刷新</span>
          <button
            type="button"
            onClick={() => {
              setLoading(true)
              void pollOnce()
            }}
            className="flex items-center gap-1 font-medium text-accent-fg hover:underline"
          >
            <RefreshCw size={11} />
            刷新
          </button>
        </div>
      </div>
      <div className="pt-1">
        <ol className="space-y-4">
          {[
            ['在手机上打开 Telegram', '确保手机已登录同一账号'],
            ['进入「设置 → 设备 → 连接桌面设备」', 'iOS 与 Android 路径相同'],
            ['扫描二维码并确认', '每 2.5 秒自动同步扫码确认状态'],
          ].map(([t, d], i) => (
            <li key={t} className="flex gap-3">
              <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-tint-2 text-micro font-semibold text-fg-2 tabular-nums">{i + 1}</span>
              <div>
                <div className="text-body text-fg">{t}</div>
                <div className="text-micro text-fg-3">{d}</div>
              </div>
            </li>
          ))}
        </ol>
        {err && (
          <div className="mt-4 rounded-lg border border-bad/25 bg-bad/[0.06] px-3 py-2 text-micro text-bad">
            {err}
          </div>
        )}
      </div>
    </div>
  )
}

function PhoneLogin({ onAuth }: { onAuth: (res: AuthEventPayload) => void }) {
  const [dialCode, setDialCode] = useState('+86')
  const [phone, setPhone] = useState('')
  const [phase, setPhase] = useState<'phone' | 'sending' | 'code' | 'verifying'>('phone')
  const [maskedPhone, setMaskedPhone] = useState('')
  const [code, setCode] = useState<string[]>(['', '', '', '', ''])
  const [resend, setResend] = useState(0)
  const [err, setErr] = useState<string | null>(null)
  const refs = useRef<(HTMLInputElement | null)[]>([])

  const digits = phone.replace(/\D/g, '')
  const phoneValid = digits.length >= 6
  const fullPhone = `${dialCode.startsWith('+') ? dialCode : `+${dialCode}`}${digits}`

  useEffect(() => {
    if (resend <= 0) return
    const t = window.setTimeout(() => setResend((r) => r - 1), 1000)
    return () => clearTimeout(t)
  }, [resend])

  const send = () => {
    setErr(null)
    setPhase('sending')
    void backend
      .sendPhoneCode(fullPhone)
      .then((res) => {
        if (res.state.state === 'waiting_verification_code') {
          setMaskedPhone(res.state.phone_masked)
          setPhase('code')
          setResend(60)
          window.setTimeout(() => refs.current[0]?.focus(), 30)
        } else {
          onAuth(res)
        }
      })
      .catch((e) => {
        setErr(String(e))
        setPhase('phone')
      })
  }

  const fill = (next: string[]) => {
    setCode(next)
    setErr(null)
    if (next.every((d) => d)) {
      setPhase('verifying')
      void backend
        .verifyPhoneCode(next.join(''))
        .then(onAuth)
        .catch((e) => {
          setErr(String(e))
          setCode(['', '', '', '', ''])
          setPhase('code')
          window.setTimeout(() => refs.current[0]?.focus(), 30)
        })
    }
  }

  if (phase === 'phone' || phase === 'sending') {
    return (
      <div className="mt-6 animate-fade-in">
        <Field label="手机号" hint="验证码会发送到你已登录的 Telegram App 内（而不是普通短信）" error={err ?? undefined}>
          <div className="flex gap-2">
            <TextInput
              mono
              value={dialCode}
              onChange={(e) => setDialCode(e.target.value.replace(/[^\d+]/g, '').slice(0, 5))}
              aria-label="国际区号"
              wrapperClassName="w-24 shrink-0"
            />
            <TextInput
              mono
              autoFocus
              inputMode="tel"
              placeholder="138 0000 0000"
              value={phone}
              onChange={(e) => setPhone(e.target.value.replace(/[^\d ]/g, '').slice(0, 18))}
              onKeyDown={(e) => e.key === 'Enter' && phoneValid && send()}
              wrapperClassName="flex-1"
            />
          </div>
        </Field>
        <div className="mt-5 flex items-center justify-end gap-2">
          <Button variant="primary" loading={phase === 'sending'} disabled={!phoneValid} onClick={send}>
            发送验证码
          </Button>
        </div>
      </div>
    )
  }

  return (
    <div className="mt-6 animate-fade-in">
      <div className="text-body text-fg-2">
        验证码已发送至 <span className="font-mono text-fg">{maskedPhone || fullPhone}</span> 的 Telegram App
        <button type="button" onClick={() => setPhase('phone')} className="ml-2 text-xs font-medium text-accent-fg hover:underline">
          修改号码
        </button>
      </div>
      <div className="mt-4 flex gap-2.5">
        {code.map((d, i) => (
          <input
            key={i}
            ref={(el) => {
              refs.current[i] = el
            }}
            value={d}
            inputMode="numeric"
            aria-label={`验证码第 ${i + 1} 位`}
            disabled={phase === 'verifying'}
            onChange={(e) => {
              const v = e.target.value.replace(/\D/g, '').slice(-1)
              const next = [...code]
              next[i] = v
              fill(next)
              if (v && i < 4) refs.current[i + 1]?.focus()
            }}
            onKeyDown={(e) => {
              if (e.key === 'Backspace' && !code[i] && i > 0) refs.current[i - 1]?.focus()
            }}
            onPaste={(e) => {
              const v = e.clipboardData.getData('text').replace(/\D/g, '').slice(0, 5)
              if (!v) return
              e.preventDefault()
              fill(Array.from({ length: 5 }, (_, k) => v[k] ?? ''))
            }}
            className="h-14 w-12 rounded-xl border border-line-strong bg-surface text-center font-mono text-[22px] font-semibold text-fg outline-none transition-[border-color,box-shadow] focus:border-accent/70 focus:shadow-[0_0_0_3px_rgb(61_142_255/0.18)] disabled:opacity-60"
          />
        ))}
      </div>
      {err && <p className="mt-2.5 text-micro text-bad">{err}</p>}
      <div className="mt-3 flex items-center gap-3 text-micro text-fg-3">
        {phase === 'verifying' ? (
          <span className="text-accent-fg">正在验证…</span>
        ) : resend > 0 ? (
          <span className="tabular-nums">{resend} 秒后可重新发送</span>
        ) : (
          <button type="button" className="font-medium text-accent-fg hover:underline" onClick={send}>
            重新发送验证码
          </button>
        )}
      </div>
    </div>
  )
}

function TwoFactor({ hint, onAuth, onBack }: { hint: string; onAuth: (res: AuthEventPayload) => void; onBack: () => void }) {
  const [pwd, setPwd] = useState('')
  const [show, setShow] = useState(false)
  const [checking, setChecking] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  const submit = () => {
    setErr(null)
    setChecking(true)
    void backend
      .verify2faPassword(pwd)
      .then(onAuth)
      .catch((e) => setErr(String(e)))
      .finally(() => setChecking(false))
  }

  return (
    <div className="mt-6 rounded-2xl border border-line bg-surface p-5 animate-slide-up">
      <div className="flex items-center gap-3">
        <span className="flex h-10 w-10 items-center justify-center rounded-xl bg-accent/15 text-accent-fg ring-1 ring-accent/25">
          <KeyRound size={18} />
        </span>
        <div>
          <div className="text-body font-semibold text-fg">该账号已开启两步验证</div>
          <div className="text-micro text-fg-3">请输入你在 Telegram 中设置的云密码</div>
        </div>
      </div>
      <Field
        label="两步验证密码"
        className="mt-5"
        error={err ?? undefined}
        hint={hint ? `密码提示：${hint}` : undefined}
      >
        <TextInput
          autoFocus
          type={show ? 'text' : 'password'}
          value={pwd}
          invalid={!!err}
          onChange={(e) => {
            setPwd(e.target.value)
            setErr(null)
          }}
          onKeyDown={(e) => e.key === 'Enter' && pwd && submit()}
          placeholder="输入两步验证密码"
          trailing={
            <button type="button" aria-label={show ? '隐藏密码' : '显示密码'} onClick={() => setShow(!show)} className="text-fg-3 hover:text-fg-2">
              {show ? <EyeOff size={14} /> : <Eye size={14} />}
            </button>
          }
        />
      </Field>
      <div className="mt-5 flex items-center gap-2">
        <Button variant="ghost" size="sm" onClick={onBack}>
          返回
        </Button>
        <span className="flex-1" />
        <Button variant="primary" loading={checking} disabled={!pwd} onClick={submit}>
          验证并登录
        </Button>
      </div>
    </div>
  )
}

/* ——— Step 4 · done ——— */

function DoneStep() {
  const s = useAppStore()
  const a = s.account
  const dc = a?.dc ?? s.homeDc ?? 5
  const tips: { icon: LucideIcon; title: string; desc: string }[] = [
    { icon: Link2, title: '粘贴即解析', desc: '复制 t.me 链接后在窗口内 Ctrl+V' },
    { icon: Bookmark, title: '同步收藏夹', desc: '转发给自己的视频一键拉取' },
    { icon: Download, title: '下载与续传', desc: '多线程分片续传，支持边下边播' },
  ]
  return (
    <div className="flex flex-col items-center text-center">
      <div className="relative">
        <div className="absolute inset-0 scale-150 rounded-full bg-accent/25 blur-2xl" />
        <Avatar initials={s.privacyMode ? 'PU' : a?.initials || 'T'} size={76} className="relative text-[30px]" />
        {!s.privacyMode && (
          <PlatformGlyph id="telegram" size={26} className="absolute -right-1 -bottom-1 rounded-full ring-4 ring-canvas" />
        )}
      </div>
      <div className="mt-6 flex items-center gap-2 text-micro font-medium text-ok">
        <Check size={13} strokeWidth={3} />
        登录成功
      </div>
      <h2 className="mt-1.5 text-[26px] leading-9 font-semibold tracking-tight text-fg">
        欢迎，{maskPrivacyAccount(a?.name || 'Telegram 用户', s.privacyMode)}
      </h2>
      <p className="mt-1 text-body text-fg-2">
        {s.privacyMode
          ? '已登录 Telegram · 已加密保存会话'
          : `已登录 Telegram · @${a?.username || 'authorized'} · DC${dc} ${DC_LOCATION[dc] ?? ''}`}
      </p>
      <div className="mt-8 grid w-full grid-cols-3 gap-3 text-left">
        {tips.map(({ icon: Icon, title, desc }) => (
          <div key={title} className="rounded-xl border border-line bg-surface p-3.5">
            <Icon size={17} className="text-accent-fg" />
            <div className="mt-2.5 text-body font-medium text-fg">{title}</div>
            <div className="mt-0.5 text-micro text-fg-3">{desc}</div>
          </div>
        ))}
      </div>
      <Button variant="primary" size="lg" iconRight={ArrowRight} className="mt-8 min-w-[220px]" onClick={s.finishOnboarding}>
        开始使用
      </Button>
      <p className="mt-3 text-micro text-fg-3">下次启动会自动恢复登录，无需重复操作</p>
    </div>
  )
}
