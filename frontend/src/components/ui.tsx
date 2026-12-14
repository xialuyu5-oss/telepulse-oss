import {
  forwardRef,
  memo,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type CSSProperties,
  type InputHTMLAttributes,
  type ReactNode,
} from 'react'
import { createPortal } from 'react-dom'
import { Loader2, X, type LucideIcon } from 'lucide-react'
import { cn, clamp } from '@/lib/utils'
import type { TaskStatus } from '@/types'

/* ——— Buttons ——— */

type ButtonVariant = 'primary' | 'secondary' | 'ghost' | 'subtle' | 'danger' | 'outline'
type ButtonSize = 'xs' | 'sm' | 'md' | 'lg'

const VARIANTS: Record<ButtonVariant, string> = {
  primary:
    'text-white bg-[linear-gradient(180deg,#4b97ff_0%,#2f7ff4_100%)] shadow-[inset_0_1px_0_rgb(255_255_255/0.24),0_1px_2px_rgb(0_0_0/0.5),0_0_0_1px_rgb(28_92_196/0.95)] hover:brightness-110 active:brightness-95',
  secondary:
    'text-fg bg-raised border border-line-strong shadow-[inset_0_1px_0_rgb(255_255_255/0.04)] hover:bg-hover hover:border-white/15',
  ghost: 'text-fg-2 hover:text-fg hover:bg-white/[0.06]',
  subtle: 'text-fg-2 bg-white/[0.05] hover:bg-white/[0.09] hover:text-fg',
  danger: 'text-bad hover:bg-bad/10',
  outline: 'text-fg-2 border border-line-strong hover:text-fg hover:bg-white/[0.04]',
}
const SIZES: Record<ButtonSize, string> = {
  xs: 'h-6 px-2 text-micro rounded-md gap-1',
  sm: 'h-7 px-2.5 text-xs rounded-md gap-1.5',
  md: 'h-8 px-3 text-body rounded-lg gap-1.5',
  lg: 'h-10 px-4 text-sm rounded-[10px] gap-2',
}
const ICON_PX: Record<ButtonSize, number> = { xs: 12, sm: 14, md: 15, lg: 16 }

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant
  size?: ButtonSize
  icon?: LucideIcon
  iconRight?: LucideIcon
  loading?: boolean
  block?: boolean
}

export function Button({
  variant = 'secondary',
  size = 'md',
  icon: Icon,
  iconRight: IconRight,
  loading,
  block,
  className,
  children,
  disabled,
  type = 'button',
  ...rest
}: ButtonProps) {
  const px = ICON_PX[size]
  return (
    <button
      type={type}
      disabled={disabled || loading}
      className={cn(
        'inline-flex max-w-full min-w-0 shrink-0 items-center justify-center overflow-hidden font-medium whitespace-nowrap select-none transition-[background-color,border-color,color,filter,box-shadow] duration-150 disabled:pointer-events-none disabled:opacity-40',
        VARIANTS[variant],
        SIZES[size],
        block && 'w-full',
        loading && '!opacity-80',
        className,
      )}
      {...rest}
    >
      {loading ? (
        <Loader2 size={px} className="shrink-0 animate-spin" />
      ) : Icon ? (
        <Icon size={px} strokeWidth={2} className="shrink-0" />
      ) : null}
      {children != null && children !== false && <span className="min-w-0 truncate">{children}</span>}
      {IconRight && <IconRight size={px} strokeWidth={2} className="shrink-0 opacity-70" />}
    </button>
  )
}

export interface IconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  icon: LucideIcon
  label: string
  size?: 'xs' | 'sm' | 'md' | 'lg'
  variant?: ButtonVariant
  active?: boolean
  shortcut?: string
  tooltipSide?: TooltipSide
  iconClassName?: string
}

export function IconButton({
  icon: Icon,
  label,
  size = 'sm',
  variant = 'ghost',
  active,
  shortcut,
  tooltipSide = 'top',
  className,
  iconClassName,
  type = 'button',
  ...rest
}: IconButtonProps) {
  const dim = { xs: 'h-6 w-6 rounded-md', sm: 'h-7 w-7 rounded-md', md: 'h-8 w-8 rounded-lg', lg: 'h-10 w-10 rounded-[10px]' }[size]
  const px = { xs: 13, sm: 15, md: 16, lg: 18 }[size]
  return (
    <Tooltip label={label} shortcut={shortcut} side={tooltipSide}>
      <button
        type={type}
        aria-label={label}
        className={cn(
          'inline-flex shrink-0 items-center justify-center transition-[background-color,color,filter] duration-150 disabled:pointer-events-none disabled:opacity-35',
          VARIANTS[variant],
          dim,
          active && 'bg-white/[0.08] text-fg',
          className,
        )}
        {...rest}
      >
        <Icon size={px} strokeWidth={2} className={iconClassName} />
      </button>
    </Tooltip>
  )
}

/* ——— Tooltip (portal so it never clips) ——— */

type TooltipSide = 'top' | 'bottom' | 'left' | 'right'

export function Tooltip({
  label,
  shortcut,
  side = 'top',
  children,
  className,
  delay = 320,
}: {
  label?: ReactNode
  shortcut?: string
  side?: TooltipSide
  children: ReactNode
  className?: string
  delay?: number
}) {
  const ref = useRef<HTMLSpanElement>(null)
  const timer = useRef<number | undefined>(undefined)
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null)
  useEffect(() => () => window.clearTimeout(timer.current), [])
  if (!label) return <>{children}</>

  const show = () => {
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => {
      const r = ref.current?.getBoundingClientRect()
      if (!r) return
      const x = side === 'left' ? r.left - 8 : side === 'right' ? r.right + 8 : r.left + r.width / 2
      const y = side === 'top' ? r.top - 8 : side === 'bottom' ? r.bottom + 8 : r.top + r.height / 2
      setPos({ x: clamp(x, 12, window.innerWidth - 12), y })
    }, delay)
  }
  const hide = () => {
    window.clearTimeout(timer.current)
    setPos(null)
  }
  const transform = {
    top: 'translate(-50%, -100%)',
    bottom: 'translate(-50%, 0)',
    left: 'translate(-100%, -50%)',
    right: 'translate(0, -50%)',
  }[side]

  return (
    <span
      ref={ref}
      className={cn('inline-flex', className)}
      onMouseEnter={show}
      onMouseLeave={hide}
      onFocus={show}
      onBlur={hide}
      onPointerDown={hide}
    >
      {children}
      {pos &&
        createPortal(
          <div
            role="tooltip"
            className="pointer-events-none fixed z-[200] flex max-w-[280px] items-center gap-2 rounded-md border border-white/10 bg-[#1b1e25] px-2 py-1 text-micro font-medium text-fg shadow-[0_8px_24px_rgb(0_0_0/0.5)] animate-fade-in"
            style={{ left: pos.x, top: pos.y, transform }}
          >
            <span>{label}</span>
            {shortcut && <Kbd>{shortcut}</Kbd>}
          </div>,
          document.body,
        )}
    </span>
  )
}

export function Kbd({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <kbd
      className={cn(
        'inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[5px] border border-white/10 bg-white/[0.05] px-1 font-mono text-[10.5px] leading-none font-medium text-fg-2 shadow-[inset_0_-1px_0_rgb(255_255_255/0.05)]',
        className,
      )}
    >
      {children}
    </kbd>
  )
}

/* ——— Chips ——— */

export type ChipTone = 'neutral' | 'accent' | 'ok' | 'warn' | 'bad' | 'guard' | 'outline' | 'solid' | 'glass'
const TONES: Record<ChipTone, string> = {
  neutral: 'bg-white/[0.06] text-fg-2',
  accent: 'bg-accent/15 text-accent-fg',
  ok: 'bg-ok/12 text-ok',
  warn: 'bg-warn/12 text-warn',
  bad: 'bg-bad/12 text-bad',
  guard: 'bg-guard/12 text-guard',
  outline: 'border border-line-strong text-fg-3',
  solid: 'bg-accent text-white',
  glass: 'bg-black/75 text-white/90',
}

export function Chip({
  tone = 'neutral',
  size = 'sm',
  icon: Icon,
  children,
  className,
}: {
  tone?: ChipTone
  size?: 'xs' | 'sm' | 'md'
  icon?: LucideIcon
  children?: ReactNode
  className?: string
}) {
  const s = {
    xs: 'h-[18px] px-1.5 text-[10.5px] gap-1 rounded',
    sm: 'h-5 px-1.5 text-micro gap-1 rounded-md',
    md: 'h-6 px-2 text-xs gap-1.5 rounded-md',
  }[size]
  return (
    <span className={cn('inline-flex shrink-0 items-center font-medium whitespace-nowrap', s, TONES[tone], className)}>
      {Icon && <Icon size={size === 'md' ? 13 : 11} strokeWidth={2.2} />}
      {children}
    </span>
  )
}

export function StatusDot({ tone = 'ok', pulse, className }: { tone?: 'ok' | 'warn' | 'bad' | 'idle' | 'accent'; pulse?: boolean; className?: string }) {
  const color = { ok: 'bg-ok', warn: 'bg-warn', bad: 'bg-bad', idle: 'bg-fg-4', accent: 'bg-accent' }[tone]
  return (
    <span className={cn('relative inline-flex h-1.5 w-1.5 shrink-0', className)}>
      {pulse && <span className={cn('absolute -inset-0.5 rounded-full opacity-25', color)} />}
      <span className={cn('relative h-1.5 w-1.5 rounded-full', color)} />
    </span>
  )
}

/* ——— Form controls ——— */

export function Switch({
  checked,
  onChange,
  disabled,
  size = 'md',
  label,
}: {
  checked: boolean
  onChange: (v: boolean) => void
  disabled?: boolean
  size?: 'sm' | 'md'
  label?: string
}) {
  const sm = size === 'sm'
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cn(
        'relative inline-flex shrink-0 items-center rounded-full transition-colors duration-200 disabled:opacity-40',
        sm ? 'h-4 w-7' : 'h-5 w-9',
        checked ? 'bg-accent shadow-[inset_0_0_0_1px_rgb(255_255_255/0.12)]' : 'bg-white/[0.12]',
      )}
    >
      <span
        className={cn(
          'absolute left-0.5 rounded-full bg-white shadow-[0_1px_2px_rgb(0_0_0/0.4)] transition-transform duration-200',
          sm ? 'h-3 w-3' : 'h-4 w-4',
          checked && (sm ? 'translate-x-3' : 'translate-x-4'),
        )}
      />
    </button>
  )
}

export interface SegOption<T> {
  value: T
  label: ReactNode
  icon?: LucideIcon
  disabled?: boolean
}

export function Segmented<T extends string | number>({
  value,
  onChange,
  options,
  size = 'sm',
  block,
  className,
}: {
  value: T
  onChange: (v: T) => void
  options: SegOption<T>[]
  size?: 'xs' | 'sm' | 'md'
  block?: boolean
  className?: string
}) {
  return (
    <div
      role="radiogroup"
      className={cn('inline-flex max-w-full flex-wrap items-center gap-0.5 rounded-lg border border-line bg-white/[0.035] p-0.5', block && 'flex w-full', className)}
    >
      {options.map((o) => {
        const active = o.value === value
        const Icon = o.icon
        return (
          <button
            key={String(o.value)}
            type="button"
            role="radio"
            aria-checked={active}
            disabled={o.disabled}
            onClick={() => onChange(o.value)}
            className={cn(
              'inline-flex min-w-0 items-center justify-center gap-1.5 rounded-md font-medium whitespace-nowrap transition-[background-color,color,box-shadow] duration-150 disabled:pointer-events-none disabled:opacity-35',
              size === 'xs' ? 'h-6 px-2 text-micro' : size === 'sm' ? 'h-7 px-2.5 text-xs' : 'h-8 px-3 text-body',
              block && 'min-w-fit flex-1',
              active
                ? 'bg-hover text-fg shadow-[0_1px_2px_rgb(0_0_0/0.45),inset_0_0_0_1px_rgb(255_255_255/0.08)]'
                : 'text-fg-3 hover:text-fg-2',
            )}
          >
            {Icon && <Icon size={13} strokeWidth={2} />}
            {o.label}
          </button>
        )
      })}
    </div>
  )
}

export interface TextInputProps extends InputHTMLAttributes<HTMLInputElement> {
  leading?: ReactNode
  trailing?: ReactNode
  mono?: boolean
  invalid?: boolean
  inputSize?: 'sm' | 'md' | 'lg'
  wrapperClassName?: string
}

export const TextInput = forwardRef<HTMLInputElement, TextInputProps>(function TextInput(
  { leading, trailing, mono, invalid, inputSize = 'md', className, wrapperClassName, ...rest },
  ref,
) {
  return (
    <div
      className={cn(
        'flex items-center gap-2 rounded-lg border bg-black/25 px-2.5 transition-[border-color,box-shadow,background-color] duration-150 focus-within:bg-black/35',
        invalid
          ? 'border-bad/60 focus-within:shadow-[0_0_0_3px_rgb(242_112_107/0.16)]'
          : 'border-line-strong hover:border-white/[0.16] focus-within:border-accent/70 focus-within:shadow-[0_0_0_3px_rgb(61_142_255/0.18)]',
        inputSize === 'sm' ? 'h-7' : inputSize === 'lg' ? 'h-10' : 'h-9',
        wrapperClassName,
      )}
    >
      {leading && <span className="flex shrink-0 items-center text-fg-3">{leading}</span>}
      <input
        ref={ref}
        spellCheck={false}
        className={cn(
          'h-full min-w-0 flex-1 bg-transparent text-fg outline-none placeholder:text-fg-4',
          mono ? 'font-mono text-[12.5px]' : 'text-body',
          className,
        )}
        {...rest}
      />
      {trailing && <span className="flex shrink-0 items-center text-fg-3">{trailing}</span>}
    </div>
  )
})

export function Field({
  label,
  hint,
  error,
  aside,
  children,
  className,
}: {
  label: ReactNode
  hint?: ReactNode
  error?: ReactNode
  aside?: ReactNode
  children: ReactNode
  className?: string
}) {
  return (
    <div className={className}>
      <div className="mb-1.5 flex items-center justify-between gap-2">
        <span className="text-xs font-medium text-fg-2">{label}</span>
        {aside}
      </div>
      {children}
      {(error || hint) && <p className={cn('mt-1.5 text-micro', error ? 'text-bad' : 'text-fg-3')}>{error || hint}</p>}
    </div>
  )
}

export function Checkbox({ checked, onChange, children }: { checked: boolean; onChange: (v: boolean) => void; children: ReactNode }) {
  return (
    <button type="button" role="checkbox" aria-checked={checked} onClick={() => onChange(!checked)} className="group flex items-center gap-2 text-xs text-fg-2 hover:text-fg">
      <span
        className={cn(
          'flex h-4 w-4 items-center justify-center rounded-[5px] border transition-colors',
          checked ? 'border-accent bg-accent text-white' : 'border-white/20 bg-black/20 group-hover:border-white/30',
        )}
      >
        {checked && (
          <svg width="10" height="10" viewBox="0 0 12 12" fill="none" aria-hidden>
            <path d="M2.5 6.2 5 8.6l4.6-5.2" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        )}
      </span>
      {children}
    </button>
  )
}

/* ——— Progress ——— */

const FILL: Record<TaskStatus, string> = {
  downloading: 'bg-[linear-gradient(90deg,#2f7cf0,#64aaff)]',
  queued: 'bg-white/20',
  paused: 'bg-[#53698d]',
  done: 'bg-ok',
  failed: 'bg-bad/70',
}

export function Progress({
  value,
  status = 'downloading',
  resumeAt,
  size = 'sm',
  className,
}: {
  value: number
  status?: TaskStatus
  resumeAt?: number
  size?: 'xs' | 'sm' | 'md'
  className?: string
}) {
  const h = size === 'xs' ? 'h-1' : size === 'sm' ? 'h-1.5' : 'h-2'
  const ratio = clamp(value, 0, 1)
  return (
    <div className={cn('relative w-full overflow-hidden rounded-full bg-white/[0.07]', h, className)}>
      {status === 'queued' && <div className="absolute inset-0 stripes opacity-30" />}
      <div
        className={cn('h-full w-full origin-left rounded-full transition-transform duration-200 ease-linear', FILL[status])}
        style={{ transform: `scaleX(${ratio})` }}
      />
      {resumeAt != null && resumeAt > 0.01 && resumeAt < 0.99 && status !== 'done' && (
        <span className="absolute inset-y-0 w-[2px] bg-canvas" style={{ left: `calc(${resumeAt * 100}% - 1px)` }} />
      )}
    </div>
  )
}

/* ——— Dropdown (portal, fixed position) ——— */

export function Dropdown({
  trigger,
  children,
  align = 'end',
  side = 'bottom',
  width = 220,
  className,
}: {
  trigger: (p: { open: boolean; toggle: () => void }) => ReactNode
  children: (close: () => void) => ReactNode
  align?: 'start' | 'end' | 'center'
  side?: 'top' | 'bottom'
  width?: number
  className?: string
}) {
  const [open, setOpen] = useState(false)
  const anchor = useRef<HTMLDivElement>(null)
  const menu = useRef<HTMLDivElement>(null)
  const [style, setStyle] = useState<CSSProperties>({})

  useLayoutEffect(() => {
    if (!open || !anchor.current) return
    const r = anchor.current.getBoundingClientRect()
    const left = align === 'start' ? r.left : align === 'end' ? r.right - width : r.left + r.width / 2 - width / 2
    const s: CSSProperties = { width, left: clamp(left, 8, window.innerWidth - width - 8) }
    if (side === 'bottom') s.top = r.bottom + 6
    else s.bottom = window.innerHeight - r.top + 6
    setStyle(s)
  }, [open, align, side, width])

  useEffect(() => {
    if (!open) return
    const down = (e: MouseEvent) => {
      const t = e.target as Node
      if (!anchor.current?.contains(t) && !menu.current?.contains(t)) setOpen(false)
    }
    const key = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false)
    const close = () => setOpen(false)
    document.addEventListener('mousedown', down)
    window.addEventListener('keydown', key)
    window.addEventListener('resize', close)
    return () => {
      document.removeEventListener('mousedown', down)
      window.removeEventListener('keydown', key)
      window.removeEventListener('resize', close)
    }
  }, [open])

  return (
    <div ref={anchor} className="relative inline-flex">
      {trigger({ open, toggle: () => setOpen((o) => !o) })}
      {open &&
        createPortal(
          <div
            ref={menu}
            role="menu"
            style={style}
            className={cn(
              'fixed z-[150] rounded-xl border border-line-strong bg-[#15181e]/98 p-1 shadow-[0_18px_50px_-10px_rgb(0_0_0/0.75),inset_0_1px_0_rgb(255_255_255/0.04)] animate-slide-down',
              className,
            )}
          >
            {children(() => setOpen(false))}
          </div>,
          document.body,
        )}
    </div>
  )
}

export function MenuItem({
  icon: Icon,
  children,
  hint,
  onClick,
  danger,
  active,
  disabled,
  trailing,
}: {
  icon?: LucideIcon
  children: ReactNode
  hint?: ReactNode
  onClick?: () => void
  danger?: boolean
  active?: boolean
  disabled?: boolean
  trailing?: ReactNode
}) {
  return (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      onClick={onClick}
      className={cn(
        'flex min-h-8 w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-body transition-colors disabled:pointer-events-none disabled:opacity-40',
        danger ? 'text-bad hover:bg-bad/10' : 'text-fg-2 hover:bg-white/[0.06] hover:text-fg',
        active && 'bg-white/[0.05] text-fg',
      )}
    >
      {Icon && <Icon size={15} className="shrink-0 opacity-80" />}
      <span className="min-w-0 flex-1">
        <span className="block truncate">{children}</span>
        {hint && <span className="block text-micro text-fg-3">{hint}</span>}
      </span>
      {trailing}
    </button>
  )
}

export const MenuSeparator = () => <div className="my-1 h-px bg-line" />
export const MenuLabel = ({ children }: { children: ReactNode }) => (
  <div className="px-2.5 pt-2 pb-1 text-micro font-medium text-fg-3">{children}</div>
)

/* ——— Modal ——— */

export function Modal({
  open,
  onClose,
  width = 520,
  dismissible = true,
  children,
  className,
}: {
  open: boolean
  onClose: () => void
  width?: number
  dismissible?: boolean
  children: ReactNode
  className?: string
}) {
  useEffect(() => {
    if (!open || !dismissible) return
    const h = (e: KeyboardEvent) => e.key === 'Escape' && onClose()
    window.addEventListener('keydown', h)
    return () => window.removeEventListener('keydown', h)
  }, [open, dismissible, onClose])
  if (!open) return null
  return createPortal(
    <div className="fixed inset-x-0 top-10 bottom-0 z-[90] flex items-center justify-center p-6">
      <div className="absolute inset-0 bg-[rgb(4_5_8/0.74)] animate-fade-in" onMouseDown={dismissible ? onClose : undefined} />
      <div
        role="dialog"
        aria-modal="true"
        className={cn(
          'relative flex max-h-full flex-col overflow-hidden rounded-2xl border border-line-strong bg-[#111318] shadow-[0_30px_90px_-12px_rgb(0_0_0/0.85),inset_0_1px_0_rgb(255_255_255/0.05)] animate-pop-in',
          className,
        )}
        style={{ width: `min(${width}px, calc(100vw - 32px))` }}
      >
        {children}
      </div>
    </div>,
    document.body,
  )
}

export function ModalHeader({
  icon,
  title,
  subtitle,
  onClose,
}: {
  icon?: ReactNode
  title: ReactNode
  subtitle?: ReactNode
  onClose?: () => void
}) {
  return (
    <div className="flex shrink-0 items-start gap-3 px-5 pt-5 pb-4">
      {icon}
      <div className="min-w-0 flex-1">
        <h2 className="text-title font-semibold text-fg">{title}</h2>
        {subtitle && <div className="mt-0.5 text-xs text-fg-3">{subtitle}</div>}
      </div>
      {onClose && <IconButton icon={X} label="关闭" size="sm" onClick={onClose} className="-mt-1 -mr-1" />}
    </div>
  )
}

export function ModalFooter({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn('flex shrink-0 items-center gap-2 border-t border-line bg-white/[0.015] px-5 py-3.5', className)}>{children}</div>
}

/* ——— Misc ——— */

export function LogoMark({ size = 20, className }: { size?: number; className?: string }) {
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, '')
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" className={cn('shrink-0', className)} aria-hidden>
      <defs>
        <linearGradient id={`${id}g`} x1="2" y1="1" x2="22" y2="23" gradientUnits="userSpaceOnUse">
          <stop stopColor="#7cbcff" />
          <stop offset="0.5" stopColor="#3d8eff" />
          <stop offset="1" stopColor="#5a55f5" />
        </linearGradient>
      </defs>
      <rect width="24" height="24" rx="7" fill={`url(#${id}g)`} />
      <rect x="0.5" y="0.5" width="23" height="23" rx="6.5" fill="none" stroke="#fff" strokeOpacity="0.2" />
      <path d="M4.4 12.7h3.2l1.9-4.5 3.1 8.7 2.1-5.7 1.3 1.5h3.6" fill="none" stroke="#fff" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

export function Avatar({ initials, size = 24, className }: { initials: string; size?: number; className?: string }) {
  return (
    <span
      className={cn(
        'inline-flex shrink-0 items-center justify-center rounded-full bg-[linear-gradient(135deg,#ffb36b_0%,#ff6f91_55%,#a66bff_100%)] font-semibold text-white shadow-[inset_0_0_0_1px_rgb(255_255_255/0.18)]',
        className,
      )}
      style={{ width: size, height: size, fontSize: Math.round(size * 0.44) }}
    >
      {initials}
    </span>
  )
}

export function SectionLabel({ children, action, className }: { children: ReactNode; action?: ReactNode; className?: string }) {
  return (
    <div className={cn('flex h-7 items-center justify-between px-2.5', className)}>
      <span className="text-micro font-medium text-fg-3">{children}</span>
      {action}
    </div>
  )
}

export const Sparkline = memo(function Sparkline({
  data,
  width = 120,
  height = 32,
  className,
  max,
}: {
  data: number[]
  width?: number
  height?: number
  className?: string
  max?: number
}) {
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, '')
  if (data.length < 2) {
    return (
      <svg width={width} height={height} className={className} aria-hidden>
        <line x1="0" x2={width} y1={height - 1} y2={height - 1} stroke="rgb(255 255 255 / 0.12)" strokeDasharray="2 3" />
      </svg>
    )
  }
  const top = max ?? Math.max(...data) * 1.15
  const pts = data.map((v, i) => [(i / (data.length - 1)) * width, height - 1 - (v / (top || 1)) * (height - 3)] as const)
  const line = pts.map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(1)} ${y.toFixed(1)}`).join(' ')
  return (
    <svg width={width} height={height} viewBox={`0 0 ${width} ${height}`} className={className} aria-hidden preserveAspectRatio="none">
      <defs>
        <linearGradient id={`${id}a`} x1="0" y1="0" x2="0" y2="1">
          <stop stopColor="#3d8eff" stopOpacity="0.35" />
          <stop offset="1" stopColor="#3d8eff" stopOpacity="0" />
        </linearGradient>
      </defs>
      <path d={`${line} L${width} ${height} L0 ${height} Z`} fill={`url(#${id}a)`} />
      <path d={line} fill="none" stroke="#5ea2ff" strokeWidth="1.5" strokeLinejoin="round" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
    </svg>
  )
})
