export const PRIVACY_DISGUISE_TITLE = 'Workspace Notes'

export function isImageMimeOrName(mime?: string, fileName?: string): boolean {
  const m = (mime || '').trim().toLowerCase()
  if (m.startsWith('image/')) return true
  const n = (fileName || '').trim().toLowerCase().split('?')[0].split('#')[0]
  return /\.(jpg|jpeg|png|webp|gif|bmp|avif|heic|heif)$/i.test(n)
}

function shortStableTag(raw: string): string {
  let h = 2166136261
  for (let i = 0; i < raw.length; i++) {
    h ^= raw.charCodeAt(i)
    h = Math.imul(h, 16777619)
  }
  return ((h >>> 0) % 0xffff).toString(16).toUpperCase().padStart(4, '0')
}

export function maskPrivacyTitle(
  raw: string,
  privacy: boolean,
  kind: 'video' | 'image' = 'video',
  indexHint?: string | number,
): string {
  if (!privacy) return raw
  const tag = indexHint !== undefined ? String(indexHint) : shortStableTag(raw || kind)
  return kind === 'image' ? `Image #${tag}` : `Media #${tag}`
}

export function maskPrivacyFileName(fileName: string, privacy: boolean): string {
  if (!privacy) return fileName
  const trimmed = (fileName || '').trim()
  const extMatch = trimmed.match(/(\.[a-z0-9]{2,6})$/i)
  const ext = extMatch ? extMatch[1].toLowerCase() : '.mp4'
  const isImg = /\.(jpg|jpeg|png|webp|gif|bmp|avif|heic|heif)$/i.test(ext)
  const tag = shortStableTag(trimmed || ext)
  return `${isImg ? 'image' : 'media'}_${tag.toLowerCase()}${ext}`
}

export function maskPrivacySource(source: string, privacy: boolean): string {
  if (!privacy) return source
  return '已隐藏来源'
}

export function maskPrivacyPath(path: string, privacy: boolean): string {
  if (!privacy) return path
  if (!path) return ''
  return '•••\\hidden_media'
}

export function maskPrivacyUrl(url: string, privacy: boolean): string {
  if (!privacy) return url
  if (!url) return ''
  return 'https://hidden.local/•••'
}

export function maskPrivacyAccount(name: string, privacy: boolean): string {
  if (!privacy) return name
  return 'Private User'
}

export function scrubPrivacyDiagnostic(raw: string, privacy: boolean): string {
  if (!privacy || !raw) return raw
  return raw
    .replace(/\b(?:https?|socks5h?|tg|local-file):\/\/[^\s"'<>]+/gi, 'https://hidden.local/•••')
    .replace(/\bt\.me\/[^\s"'<>]+/gi, 't.me/•••')
    .replace(/(?:\\\\\?\\)?[A-Za-z]:[\\/][^\r\n"'<>|*?]+/g, '•••\\hidden_media')
    .replace(/(?:^|[\s(=])(?:\/(?:Users|home|var|tmp|mnt|Volumes))\/[^\s"'<>]+/g, ' •••/hidden_media')
    .replace(/@[A-Za-z0-9_]{3,}/g, '@hidden')
    .replace(/\b[^\s\\/:"*?<>|]+\.(?:mp4|mkv|mov|webm|avi|flv|m4v|ts|mpg|mpeg|3gp|jpe?g|png|webp|gif|bmp|avif|heic|heif)\b/gi, 'hidden_media')
}
