import { useSyncExternalStore } from 'react'

export type FloatingPanelId = 'chat-browser' | 'stream-pip'

export interface FloatingRect {
  x: number
  y: number
  w: number
  h: number
}

let activePanel: FloatingPanelId = 'stream-pip'
const listeners = new Set<() => void>()

export function focusFloatingPanel(id: FloatingPanelId) {
  if (activePanel === id) return
  activePanel = id
  listeners.forEach((fn) => fn())
}

export function getActiveFloatingPanel(): FloatingPanelId {
  return activePanel
}

export function getFloatingZ(id: FloatingPanelId): number {
  return activePanel === id ? 120 : 110
}

export function subscribeFloatingFocus(fn: () => void): () => void {
  listeners.add(fn)
  return () => listeners.delete(fn)
}

export function useFloatingZ(id: FloatingPanelId): number {
  return useSyncExternalStore(
    subscribeFloatingFocus,
    () => getFloatingZ(id),
    () => 110,
  )
}

export function clampRectToViewport(
  rect: FloatingRect,
  opts: { minW: number; minH: number; topMargin?: number; pad?: number },
): FloatingRect {
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800
  const topMargin = opts.topMargin ?? 44
  const pad = opts.pad ?? 8
  const maxW = Math.max(240, vw - pad * 2)
  const maxH = Math.max(120, vh - topMargin - pad)
  const w = Math.min(Math.max(rect.w, Math.min(opts.minW, maxW)), maxW)
  const h = Math.min(Math.max(rect.h, Math.min(opts.minH, maxH)), maxH)
  const x = Math.min(Math.max(rect.x, pad), Math.max(pad, vw - w - pad))
  const y = Math.min(Math.max(rect.y, topMargin), Math.max(topMargin, vh - h - pad))
  return { x: Math.round(x), y: Math.round(y), w: Math.round(w), h: Math.round(h) }
}
