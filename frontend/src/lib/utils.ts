export function cn(...xs: Array<string | false | null | undefined | 0>) {
  return xs.filter(Boolean).join(' ')
}

export const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v))

export function isTypingTarget(target: EventTarget | null) {
  const el = target as HTMLElement | null
  return !!el?.closest?.('input, textarea, select, [contenteditable="true"]')
}

export async function copyText(text: string) {
  try {
    await navigator.clipboard?.writeText(text)
  } catch {
    // WebView clipboard fallback
    const ta = document.createElement('textarea')
    ta.value = text
    ta.style.position = 'fixed'
    ta.style.opacity = '0'
    document.body.appendChild(ta)
    ta.select()
    try {
      document.execCommand('copy')
    } finally {
      document.body.removeChild(ta)
    }
  }
}
