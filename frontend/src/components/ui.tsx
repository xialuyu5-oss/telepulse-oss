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
    'text-[var(--color-accent-ink)] bg-[var(--color-accent-btn)] shadow-[inset_0_1px_0_rgb(255_255_255/0.18),0_2px_10px_-2px_rgb(0_0_0/0.25)] hover:bg-[var(--color-accent-btn-hi)] active:scale-[0.985]',
  secondary:
    'text-fg bg-surface border border-line-strong shadow-[inset_0_1px_0_rgb(255_255_255/0.06)] hover:bg-hover hover:border-line-strong',
  ghost: 'text-fg-2 hover:text-fg hover:bg-tint-2',
  subtle: 'text-fg-2 bg-tint-1 hover:bg-tint-2 hover:text-fg',
  danger: 'text-bad hover:bg-bad/10',
  outline: 'text-fg-2 border border-line-strong hover:text-fg hover:bg-tint-1',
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
          active && 'bg-tint-2 text-fg',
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
            className="pointer-events-none fixed z-[200] flex max-w-[280px] items-center gap-2 rounded-lg border tp-glass-popover px-2.5 py-1 text-micro font-medium text-fg animate-fade-in"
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
        'inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[5px] border border-line-strong bg-tint-1 px-1 font-mono text-[10.5px] leading-none font-medium text-fg-2',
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
  neutral: 'bg-tint-2 text-fg-2',
  accent: 'bg-accent/15 text-accent-fg',
  ok: 'bg-ok/12 text-ok',
  warn: 'bg-warn/12 text-warn',
  bad: 'bg-bad/12 text-bad',
  guard: 'bg-guard/12 text-guard',
  outline: 'border border-line-strong text-fg-3',
  solid: 'bg-[var(--color-accent-btn)] text-[var(--color-accent-ink)]',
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
        checked ? 'bg-accent shadow-[inset_0_0_0_1px_rgb(255_255_255/0.15)]' : 'bg-tint-3',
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
      className={cn('inline-flex max-w-full flex-wrap items-center gap-0.5 rounded-xl border border-line bg-tint-1 p-0.5', block && 'flex w-full', className)}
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
        'flex items-center gap-2 rounded-xl border bg-surface/90 px-2.5 transition-[border-color,box-shadow,background-color] duration-150 focus-within:bg-surface',
        invalid
          ? 'border-bad/60 focus-within:shadow-[0_0_0_3px_rgb(242_112_107/0.16)]'
          : 'border-line-strong hover:border-line-strong focus-within:border-fg/45 focus-within:shadow-[0_0_0_3px_var(--color-tint-2)]',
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
          checked ? 'border-fg bg-[var(--color-accent-btn)] text-[var(--color-accent-ink)]' : 'border-line-strong bg-surface group-hover:border-fg/50',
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
  downloading: 'bg-[linear-gradient(90deg,var(--color-accent-lo),var(--color-accent-hi))]',
  queued: 'bg-tint-3',
  paused: 'bg-fg-3/50',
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
  value: number | null
  status?: TaskStatus
  resumeAt?: number
  size?: 'xs' | 'sm' | 'md'
  className?: string
}) {
  const h = size === 'xs' ? 'h-1' : size === 'sm' ? 'h-1.5' : 'h-2'
  const ratio = value === null ? null : clamp(value, 0, 1)
  return (
    <div className={cn('relative w-full overflow-hidden rounded-full bg-tint-2', h, className)}>
      {status === 'queued' && <div className="absolute inset-0 stripes opacity-30" />}
      {ratio === null ? (
        <div className={cn('absolute inset-y-0 left-0 w-1/4 animate-indeterminate rounded-full', FILL[status])} />
      ) : (
        <div
          className={cn('h-full w-full origin-left rounded-full transition-transform duration-200 ease-linear', FILL[status])}
          style={{ transform: `scaleX(${ratio})` }}
        />
      )}
      {ratio !== null && resumeAt != null && resumeAt > 0.01 && resumeAt < 0.99 && status !== 'done' && (
        <span className="absolute inset-y-0 w-[2px] bg-canvas" style={{ left: `calc(${resumeAt * 100}% - 1px)` }} />
      )}
    </div>
  )
}

/* ——— Dropdown (portal, fixed position) ——— */

function getVisibleFocusable(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE_SEL)].filter((el) => {
    if (el.getAttribute('tabindex') === '-1') return false
    if (el.closest('[hidden], [aria-hidden="true"], [inert]')) return false
    const style = window.getComputedStyle(el)
    if (style.display === 'none' || style.visibility === 'hidden') return false
    return el.getClientRects().length > 0
  })
}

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
  const triggerFocusRef = useRef<HTMLElement | null>(null)
  const [style, setStyle] = useState<CSSProperties>({})

  const closeMenu = (restoreFocus = false) => {
    setOpen(false)
    if (restoreFocus) {
      window.setTimeout(() => {
        triggerFocusRef.current?.focus?.({ preventScroll: true })
      }, 0)
    }
  }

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
    const layerId = pushOverlay()
    const prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
    triggerFocusRef.current = prevFocus
    const focusTimer = window.setTimeout(() => {
      const items = menu.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])')
      items?.[0]?.focus({ preventScroll: true })
    }, 10)
    const down = (e: MouseEvent) => {
      const t = e.target as Node
      if (!anchor.current?.contains(t) && !menu.current?.contains(t)) setOpen(false)
    }
    const onFocusOut = () => {
      window.setTimeout(() => {
        const ae = document.activeElement
        if (ae && (anchor.current?.contains(ae) || menu.current?.contains(ae))) return
        setOpen(false)
      }, 0)
    }
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && isTopOverlay(layerId)) {
        e.preventDefault()
        e.stopPropagation()
        closeMenu(true)
        return
      }
      if (e.key === 'Tab' && isTopOverlay(layerId)) {
        const ae = triggerFocusRef.current
        const trapScope = ae?.closest<HTMLElement>('[role="dialog"], [data-focus-scope="true"]')
        const scope = trapScope ?? document.body
        const all = getVisibleFocusable(scope).filter((el) => !menu.current?.contains(el))
        const curIdx = ae ? all.indexOf(ae) : -1
        let nextEl: HTMLElement | undefined
        if (all.length > 0 && curIdx >= 0) {
          const targetIdx = curIdx + (e.shiftKey ? -1 : 1)
          if (targetIdx >= 0 && targetIdx < all.length) {
            nextEl = all[targetIdx]
          } else if (trapScope) {
            nextEl = e.shiftKey ? all[all.length - 1] : all[0]
          }
        }
        if (nextEl) {
          e.preventDefault()
          closeMenu(false)
          window.setTimeout(() => {
            nextEl.focus({ preventScroll: true })
          }, 0)
        } else {
          e.preventDefault()
          closeMenu(true)
        }
        return
      }
      if ((e.key === 'ArrowDown' || e.key === 'ArrowUp' || e.key === 'Home' || e.key === 'End') && menu.current) {
        const ae = document.activeElement as HTMLElement | null
        const insideMenu = !!ae && (menu.current.contains(ae) || anchor.current?.contains(ae))
        if (!insideMenu) return
        const items = [...menu.current.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])')]
        if (!items.length) return
        e.preventDefault()
        if (e.key === 'Home') {
          items[0]?.focus()
          return
        }
        if (e.key === 'End') {
          items[items.length - 1]?.focus()
          return
        }
        const curIdx = items.indexOf(ae as HTMLElement)
        const dir = e.key === 'ArrowDown' ? 1 : -1
        const nextIdx = curIdx < 0 ? 0 : (curIdx + dir + items.length) % items.length
        items[nextIdx]?.focus()
      }
    }
    const close = () => setOpen(false)
    const menuEl = menu.current
    const anchorEl = anchor.current
    document.addEventListener('mousedown', down)
    menuEl?.addEventListener('focusout', onFocusOut)
    anchorEl?.addEventListener('focusout', onFocusOut)
    window.addEventListener('keydown', key)
    window.addEventListener('resize', close)
    return () => {
      popOverlay(layerId)
      window.clearTimeout(focusTimer)
      document.removeEventListener('mousedown', down)
      menuEl?.removeEventListener('focusout', onFocusOut)
      anchorEl?.removeEventListener('focusout', onFocusOut)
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
            data-shortcut-isolated="true"
            style={style}
            className={cn(
              'fixed z-[150] rounded-xl border tp-glass-popover p-1 animate-slide-down',
              className,
            )}
          >
            {children(() => closeMenu(true))}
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
        danger ? 'text-bad hover:bg-bad/10' : 'text-fg-2 hover:bg-tint-2 hover:text-fg',
        active && 'bg-tint-2 text-fg',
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

/* ——— Shared Overlay Stack (topmost Escape closes one layer at a time) ——— */

let overlaySeq = 0
const overlayStack: number[] = []
function pushOverlay() {
  const id = ++overlaySeq
  overlayStack.push(id)
  return id
}
function popOverlay(id: number) {
  const idx = overlayStack.indexOf(id)
  if (idx >= 0) overlayStack.splice(idx, 1)
}
function isTopOverlay(id: number) {
  return overlayStack.length > 0 && overlayStack[overlayStack.length - 1] === id
}

const FOCUSABLE_SEL = 'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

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
  const panelRef = useRef<HTMLDivElement>(null)
  const onCloseRef = useRef(onClose)
  const dismissibleRef = useRef(dismissible)
  onCloseRef.current = onClose
  dismissibleRef.current = dismissible

  useEffect(() => {
    if (!open) return
    const layerId = pushOverlay()
    const prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const focusTimer = window.setTimeout(() => {
      const el = panelRef.current
      if (!el || el.contains(document.activeElement)) return
      const first = getVisibleFocusable(el)[0]
      ;(first ?? el).focus({ preventScroll: true })
    }, 10)
    const onFocusIn = (e: FocusEvent) => {
      if (!isTopOverlay(layerId) || !panelRef.current) return
      const t = e.target as HTMLElement | null
      if (!t || panelRef.current.contains(t)) return
      if (t.closest?.('[role="menu"]')) return
      const first = getVisibleFocusable(panelRef.current)[0]
      ;(first ?? panelRef.current).focus({ preventScroll: true })
    }
    const h = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && dismissibleRef.current && isTopOverlay(layerId)) {
        e.preventDefault()
        onCloseRef.current()
        return
      }
      if (e.key === 'Tab' && panelRef.current && isTopOverlay(layerId)) {
        const list = getVisibleFocusable(panelRef.current)
        if (list.length === 0) {
          e.preventDefault()
          panelRef.current.focus({ preventScroll: true })
          return
        }
        const first = list[0]
        const last = list[list.length - 1]
        const ae = document.activeElement as HTMLElement | null
        const inside = !!ae && panelRef.current.contains(ae)
        if (!inside) {
          e.preventDefault()
          ;(e.shiftKey ? last : first).focus()
        } else if (e.shiftKey && (ae === first || ae === panelRef.current)) {
          e.preventDefault()
          last.focus()
        } else if (!e.shiftKey && ae === last) {
          e.preventDefault()
          first.focus()
        }
      }
    }
    window.addEventListener('keydown', h)
    document.addEventListener('focusin', onFocusIn)
    return () => {
      popOverlay(layerId)
      window.clearTimeout(focusTimer)
      window.removeEventListener('keydown', h)
      document.removeEventListener('focusin', onFocusIn)
      prevFocus?.focus?.({ preventScroll: true })
    }
  }, [open])
  if (!open) return null
  return createPortal(
    <div className="fixed inset-x-0 top-11 bottom-0 z-[90] flex items-center justify-center p-6">
      <div className="absolute inset-0 bg-canvas/75 backdrop-blur-sm animate-fade-in" onMouseDown={dismissible ? onClose : undefined} />
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        tabIndex={-1}
        className={cn(
          'relative flex max-h-full flex-col overflow-hidden rounded-2xl border border-line-strong bg-surface shadow-[0_30px_90px_-12px_rgb(0_0_0/0.55)] outline-none animate-pop-in',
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
  return <div className={cn('flex shrink-0 items-center gap-2 border-t border-line bg-tint-1 px-5 py-3.5', className)}>{children}</div>
}

export function useDrawerPresence(open: boolean, exitMs = 270): boolean {
  const [staying, setStaying] = useState(open)
  useEffect(() => {
    if (open) {
      setStaying(true)
      return
    }
    const timer = window.setTimeout(() => setStaying(false), exitMs)
    return () => window.clearTimeout(timer)
  }, [open, exitMs])
  useEffect(() => {
    const onBossHide = () => setStaying(false)
    window.addEventListener('telepulse:boss-hide', onBossHide)
    return () => window.removeEventListener('telepulse:boss-hide', onBossHide)
  }, [])
  return open || staying
}

export function GlassDrawer({
  open,
  onClose,
  pinned = false,
  backdrop = true,
  width = 380,
  ariaLabel,
  className,
  children,
}: {
  open: boolean
  onClose: () => void
  pinned?: boolean
  backdrop?: boolean
  width?: number
  ariaLabel?: string
  className?: string
  children: ReactNode
}) {
  const drawerRef = useRef<HTMLElement>(null)
  const onCloseRef = useRef(onClose)
  onCloseRef.current = onClose
  const [rendered, setRendered] = useState(open)
  const [entered, setEntered] = useState(pinned ? open : false)

  useEffect(() => {
    if (pinned) {
      setRendered(open)
      setEntered(open)
      return
    }
    let raf1 = 0
    let raf2 = 0
    let timer = 0
    if (open) {
      setRendered(true)
      raf1 = window.requestAnimationFrame(() => {
        raf2 = window.requestAnimationFrame(() => {
          setEntered(true)
        })
      })
    } else {
      setEntered(false)
      timer = window.setTimeout(() => setRendered(false), 260)
    }
    return () => {
      if (raf1) window.cancelAnimationFrame(raf1)
      if (raf2) window.cancelAnimationFrame(raf2)
      if (timer) window.clearTimeout(timer)
    }
  }, [open, pinned])

  useEffect(() => {
    if (pinned) return
    const onBossHide = () => {
      setEntered(false)
      setRendered(false)
    }
    window.addEventListener('telepulse:boss-hide', onBossHide)
    return () => window.removeEventListener('telepulse:boss-hide', onBossHide)
  }, [pinned])

  useEffect(() => {
    if (!open || pinned) return
    const layerId = pushOverlay()
    const prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const focusTimer = backdrop
      ? window.setTimeout(() => {
          const el = drawerRef.current
          if (!el || el.contains(document.activeElement)) return
          const first = getVisibleFocusable(el)[0]
          ;(first ?? el).focus({ preventScroll: true })
        }, 10)
      : 0
    const onFocusIn = (e: FocusEvent) => {
      if (!backdrop || !isTopOverlay(layerId) || !drawerRef.current) return
      const t = e.target as HTMLElement | null
      if (!t || drawerRef.current.contains(t)) return
      if (t.closest?.('[role="menu"]')) return
      const first = getVisibleFocusable(drawerRef.current)[0]
      ;(first ?? drawerRef.current).focus({ preventScroll: true })
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && isTopOverlay(layerId)) {
        e.preventDefault()
        onCloseRef.current()
        return
      }
      if (backdrop && e.key === 'Tab' && drawerRef.current && isTopOverlay(layerId)) {
        const list = getVisibleFocusable(drawerRef.current)
        if (list.length === 0) {
          e.preventDefault()
          drawerRef.current.focus({ preventScroll: true })
          return
        }
        const first = list[0]
        const last = list[list.length - 1]
        const ae = document.activeElement as HTMLElement | null
        const inside = !!ae && drawerRef.current.contains(ae)
        if (!inside) {
          e.preventDefault()
          ;(e.shiftKey ? last : first).focus()
        } else if (e.shiftKey && (ae === first || ae === drawerRef.current)) {
          e.preventDefault()
          last.focus()
        } else if (!e.shiftKey && ae === last) {
          e.preventDefault()
          first.focus()
        }
      }
    }
    window.addEventListener('keydown', onKey)
    if (backdrop) document.addEventListener('focusin', onFocusIn)
    return () => {
      popOverlay(layerId)
      if (focusTimer) window.clearTimeout(focusTimer)
      window.removeEventListener('keydown', onKey)
      if (backdrop) {
        document.removeEventListener('focusin', onFocusIn)
        prevFocus?.focus?.({ preventScroll: true })
      }
    }
  }, [open, pinned, backdrop])

  if (pinned) {
    if (!open) return null
    return (
      <aside
        aria-label={ariaLabel || 'Inspector'}
        data-shortcut-isolated="true"
        className={cn('flex shrink-0 flex-col border-s border-line bg-panel transition-all duration-200', className)}
        style={{ width }}
      >
        {children}
      </aside>
    )
  }

  if (!rendered) return null

  return createPortal(
    <>
      {backdrop && (
        <div
          className={cn(
            'fixed inset-x-0 top-11 bottom-0 z-[55] transition-opacity duration-[260ms] ease-[cubic-bezier(0.22,1,0.36,1)]',
            entered ? 'opacity-100' : 'pointer-events-none opacity-0',
          )}
          style={{ background: 'var(--tp-drawer-scrim)' }}
          onMouseDown={onClose}
        />
      )}
      <aside
        ref={drawerRef}
        role={backdrop ? 'dialog' : 'complementary'}
        aria-modal={backdrop ? 'true' : undefined}
        aria-label={ariaLabel || 'Drawer'}
        data-state={entered ? 'open' : 'closed'}
        data-floating-panel="true"
        data-focus-scope="true"
        tabIndex={-1}
        className={cn(
          'fixed top-[54px] end-3.5 bottom-3.5 z-[60] flex max-w-[calc(100vw-28px)] flex-col overflow-hidden rounded-[22px] border outline-none tp-glass-drawer',
          'transition-[translate,scale,opacity] duration-[360ms] ease-[cubic-bezier(0.22,1.03,0.28,1)]',
          entered ? 'translate-x-0 scale-100 opacity-100' : 'pointer-events-none translate-x-[calc(100%+24px)] rtl:-translate-x-[calc(100%+24px)] scale-[0.984] opacity-0',
          className,
        )}
        style={{ width }}
      >
        {children}
      </aside>
    </>,
    document.body,
  )
}

/* ——— BottomSheet ——— */

export function BottomSheet({
  open,
  onClose,
  title,
  children,
  className,
}: {
  open: boolean
  onClose: () => void
  title: string
  children: ReactNode
  className?: string
}) {
  const panelRef = useRef<HTMLElement>(null)
  const onCloseRef = useRef(onClose)
  onCloseRef.current = onClose

  useEffect(() => {
    if (!open) return
    const layerId = pushOverlay()
    const prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const focusTimer = window.setTimeout(() => {
      const el = panelRef.current
      if (!el || el.contains(document.activeElement)) return
      const first = getVisibleFocusable(el)[0]
      ;(first ?? el).focus({ preventScroll: true })
    }, 10)
    const onFocusIn = (e: FocusEvent) => {
      if (!isTopOverlay(layerId) || !panelRef.current) return
      const t = e.target as HTMLElement | null
      if (!t || panelRef.current.contains(t)) return
      if (t.closest?.('[role="menu"]')) return
      const first = getVisibleFocusable(panelRef.current)[0]
      ;(first ?? panelRef.current).focus({ preventScroll: true })
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && isTopOverlay(layerId)) {
        e.preventDefault()
        e.stopPropagation()
        onCloseRef.current()
        return
      }
      if (e.key === 'Tab' && panelRef.current && isTopOverlay(layerId)) {
        const list = getVisibleFocusable(panelRef.current)
        if (list.length === 0) {
          e.preventDefault()
          panelRef.current.focus({ preventScroll: true })
          return
        }
        const first = list[0]
        const last = list[list.length - 1]
        const ae = document.activeElement as HTMLElement | null
        const inside = !!ae && panelRef.current.contains(ae)
        if (!inside) {
          e.preventDefault()
          ;(e.shiftKey ? last : first).focus()
        } else if (e.shiftKey && (ae === first || ae === panelRef.current)) {
          e.preventDefault()
          last.focus()
        } else if (!e.shiftKey && ae === last) {
          e.preventDefault()
          first.focus()
        }
      }
    }
    window.addEventListener('keydown', onKey)
    document.addEventListener('focusin', onFocusIn)
    return () => {
      popOverlay(layerId)
      window.clearTimeout(focusTimer)
      window.removeEventListener('keydown', onKey)
      document.removeEventListener('focusin', onFocusIn)
      prevFocus?.focus?.({ preventScroll: true })
    }
  }, [open])

  if (!open) return null
  return createPortal(
    <div
      className="fixed inset-0 z-[80] flex items-end bg-black/65 animate-fade-in"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose()
      }}
    >
      <aside
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        data-floating-panel="true"
        tabIndex={-1}
        className={cn(
          'pb-safe flex max-h-[84dvh] w-full flex-col overflow-hidden rounded-t-2xl border-t outline-none tp-glass-drawer animate-slide-up',
          className,
        )}
      >
        {children}
      </aside>
    </div>,
    document.body,
  )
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
