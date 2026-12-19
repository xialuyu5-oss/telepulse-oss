export type ThemeMode = 'dark' | 'light' | 'system'
export type ResolvedTheme = 'dark' | 'light'

export const THEME_STORAGE_KEY = 'telepulse.theme.v1'

export function normalizeThemeMode(raw?: string | null): ThemeMode {
  if (raw === 'light' || raw === 'system' || raw === 'dark') return raw
  return 'dark'
}

export function getSystemTheme(): ResolvedTheme {
  if (typeof window === 'undefined' || !window.matchMedia) return 'dark'
  return window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark'
}

export function resolveTheme(mode: ThemeMode, systemTheme: ResolvedTheme = getSystemTheme()): ResolvedTheme {
  return mode === 'system' ? systemTheme : mode
}

export function applyDocumentTheme(mode: ThemeMode, systemTheme?: ResolvedTheme): ResolvedTheme {
  const normalized = normalizeThemeMode(mode)
  const resolved = resolveTheme(normalized, systemTheme)
  if (typeof document !== 'undefined') {
    document.documentElement.dataset.theme = resolved
    document.documentElement.dataset.themeMode = normalized
    document.documentElement.style.colorScheme = resolved
    const meta = document.querySelector('meta[name="theme-color"]')
    if (meta) meta.setAttribute('content', resolved === 'light' ? '#f4f6fa' : '#08090c')
  }
  try {
    localStorage.setItem(THEME_STORAGE_KEY, normalized)
  } catch {
    // ignore storage quota errors
  }
  return resolved
}
