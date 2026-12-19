import { useEffect, useRef, useState, type MouseEvent, type ReactNode } from 'react'
import type { MediaItem } from '@/types'
import { MediaCard } from './MediaCard'

const VIRTUALIZE_THRESHOLD = 48
const OVERSCAN_ROWS = 3

interface VirtualMediaGridProps {
  items: MediaItem[]
  scrollEl: HTMLDivElement | null
  responsiveMobile?: boolean
  selectMode: boolean
  batchSelected: Set<string>
  onToggleBatch: (id: string) => void
  onContextMenu: (e: MouseEvent, media: MediaItem) => void
  skeletons?: ReactNode
}

/**
 * Virtualizes the workbench media card grid once the item count crosses
 * `VIRTUALIZE_THRESHOLD`, keeping small lists on native CSS auto-fill grid
 * while capping DOM and thumbnail pressure on multi-hundred-item libraries.
 */
export function VirtualMediaGrid({
  items,
  scrollEl,
  responsiveMobile = false,
  selectMode,
  batchSelected,
  onToggleBatch,
  onContextMenu,
  skeletons,
}: VirtualMediaGridProps) {
  const virtualized = items.length > VIRTUALIZE_THRESHOLD
  const containerRef = useRef<HTMLDivElement | null>(null)
  const firstCardRef = useRef<HTMLDivElement | null>(null)

  const [gridWidth, setGridWidth] = useState(960)
  const [viewportHeight, setViewportHeight] = useState(800)
  const [scrollTop, setScrollTop] = useState(0)
  const [isNarrow, setIsNarrow] = useState(() => (typeof window !== 'undefined' ? window.innerWidth < 640 : false))
  const [measured, setMeasured] = useState<{ bucket: string; height: number } | null>(null)

  useEffect(() => {
    if (!responsiveMobile || typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      setIsNarrow(false)
      return
    }
    const mq = window.matchMedia('(max-width: 639px)')
    const sync = () => setIsNarrow(mq.matches)
    sync()
    mq.addEventListener('change', sync)
    return () => mq.removeEventListener('change', sync)
  }, [responsiveMobile])

  useEffect(() => {
    if (!virtualized) return
    const target = containerRef.current
    if (target) {
      const w = target.clientWidth
      if (w > 0) setGridWidth(w)
    }
    if (scrollEl) {
      if (scrollEl.clientHeight > 0) setViewportHeight(scrollEl.clientHeight)
      setScrollTop(scrollEl.scrollTop)
    }

    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        if (entry.target === target && entry.contentRect.width > 0) {
          setGridWidth(entry.contentRect.width)
        } else if (entry.target === scrollEl && entry.contentRect.height > 0) {
          setViewportHeight(entry.contentRect.height)
        }
      }
    })
    if (target) ro.observe(target)
    if (scrollEl) ro.observe(scrollEl)
    return () => ro.disconnect()
  }, [virtualized, scrollEl])

  useEffect(() => {
    if (!virtualized || !scrollEl) return
    setScrollTop(scrollEl.scrollTop)
    let raf = 0
    const onScroll = () => {
      if (raf) return
      raf = requestAnimationFrame(() => {
        raf = 0
        setScrollTop(scrollEl.scrollTop)
      })
    }
    scrollEl.addEventListener('scroll', onScroll, { passive: true })
    return () => {
      scrollEl.removeEventListener('scroll', onScroll)
      if (raf) cancelAnimationFrame(raf)
    }
  }, [virtualized, scrollEl])

  const minColPx = responsiveMobile && isNarrow ? 176 : 248
  const gapPx = responsiveMobile && isNarrow ? 14 : 22
  const cols = Math.max(1, Math.floor((gridWidth + gapPx) / (minColPx + gapPx)))
  const colWidth = Math.max(100, (gridWidth - gapPx * (cols - 1)) / cols)
  const estimatedCardHeight = Math.round((colWidth * 9) / 16 + 139)
  const sizeBucket = `${cols}:${Math.round(gridWidth / 20)}:${gapPx}`
  const cardHeight = measured && measured.bucket === sizeBucket ? measured.height : estimatedCardHeight
  const rowStride = cardHeight + gapPx
  const totalRows = Math.ceil(items.length / cols)
  const gridOffsetTop = containerRef.current?.offsetTop ?? 0
  const relScrollTop = Math.max(0, scrollTop - gridOffsetTop)
  const rawStart = Math.max(0, Math.floor(relScrollTop / rowStride) - OVERSCAN_ROWS)
  const startRow = Math.min(rawStart, Math.max(0, totalRows - 1))
  const endRow = Math.min(
    totalRows,
    Math.max(startRow + 1, Math.ceil((relScrollTop + viewportHeight) / rowStride) + OVERSCAN_ROWS),
  )

  useEffect(() => {
    if (!virtualized || typeof ResizeObserver === 'undefined') return
    const cardEl = firstCardRef.current
    if (!cardEl) return
    const record = (h: number) => {
      const rounded = Math.round(h)
      if (rounded <= 80) return
      setMeasured((prev) => {
        if (prev && prev.bucket === sizeBucket && Math.abs(prev.height - rounded) <= 1) return prev
        return { bucket: sizeBucket, height: rounded }
      })
    }
    record(cardEl.getBoundingClientRect().height)
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        record(entry.contentRect.height)
      }
    })
    ro.observe(cardEl)
    return () => ro.disconnect()
  }, [virtualized, startRow, cols, sizeBucket])

  const nativeGridClass = responsiveMobile
    ? 'grid grid-cols-[repeat(auto-fill,minmax(176px,1fr))] gap-3.5 sm:grid-cols-[repeat(auto-fill,minmax(248px,1fr))] sm:gap-[22px]'
    : 'grid grid-cols-[repeat(auto-fill,minmax(248px,1fr))] gap-[22px]'

  if (!virtualized) {
    return (
      <div className={nativeGridClass}>
        {skeletons}
        {items.map((m) => (
          <MediaCard
            key={m.id}
            media={m}
            selectMode={selectMode}
            batchChecked={selectMode ? batchSelected.has(m.id) : false}
            onToggleBatch={onToggleBatch}
            onContextMenu={onContextMenu}
          />
        ))}
      </div>
    )
  }

  const startIdx = startRow * cols
  const endIdx = Math.min(items.length, endRow * cols)
  const slice = items.slice(startIdx, endIdx)
  const paddingTop = startRow * rowStride
  const paddingBottom = Math.max(0, (totalRows - endRow) * rowStride)

  return (
    <>
      {skeletons && <div className={responsiveMobile ? `${nativeGridClass} mb-3 sm:mb-4` : `${nativeGridClass} mb-4`}>{skeletons}</div>}
      <div ref={containerRef} style={{ paddingTop, paddingBottom }}>
        <div
          className="grid"
          style={{
            gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`,
            gap: `${gapPx}px`,
          }}
        >
          {slice.map((m, idx) => (
            <div key={m.id} ref={idx === 0 ? firstCardRef : undefined} data-virtual-card className="flex flex-col">
              <MediaCard
                media={m}
                selectMode={selectMode}
                batchChecked={selectMode ? batchSelected.has(m.id) : false}
                onToggleBatch={onToggleBatch}
                onContextMenu={onContextMenu}
              />
            </div>
          ))}
        </div>
      </div>
    </>
  )
}
