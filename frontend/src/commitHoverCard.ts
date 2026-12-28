import type { CommitStats, TimelineCommit } from './gitTypes'

export const HOVER_CARD_OPEN_DELAY_MS = 100
export const HOVER_CARD_CLOSE_DELAY_MS = 120
export const HOVER_CARD_VIEWPORT_MARGIN_PX = 8
export const HOVER_CARD_GAP_PX = 8
export const HOVER_CARD_MIN_HEIGHT_PX = 72


export type CommitHoverTarget = {
  commit: TimelineCommit
  anchor: HTMLElement
}

export type CommitHoverScheduler = {
  setTimeout(task: () => void, delayMs: number): unknown
  clearTimeout(handle: unknown): void
  requestFrame(task: () => void): unknown
  cancelFrame(handle: unknown): void
}

export type CommitHoverControllerOptions = {
  onShow(target: CommitHoverTarget): void
  onHide(): void
  scheduler?: CommitHoverScheduler
  openDelayMs?: number
  closeDelayMs?: number
}

export type CommitHoverController = {
  enter(commit: TimelineCommit, anchor: HTMLElement): void
  leave(anchor: HTMLElement): void
  focus(commit: TimelineCommit, anchor: HTMLElement): void
  blur(anchor: HTMLElement): void
  cardEnter(): void
  cardLeave(): void
  dismiss(): void
  dispose(): void
}

const defaultCommitHoverScheduler: CommitHoverScheduler = {
  setTimeout(task, delayMs) {
    return setTimeout(task, delayMs)
  },
  clearTimeout(handle) {
    clearTimeout(handle as ReturnType<typeof setTimeout>)
  },
  requestFrame(task) {
    if (
      typeof window !== 'undefined'
      && typeof window.requestAnimationFrame === 'function'
      && typeof window.cancelAnimationFrame === 'function'
    ) {
      return window.requestAnimationFrame(() => task())
    }
    return setTimeout(task, 16)
  },
  cancelFrame(handle) {
    if (
      typeof window !== 'undefined'
      && typeof window.requestAnimationFrame === 'function'
      && typeof window.cancelAnimationFrame === 'function'
    ) {
      window.cancelAnimationFrame(handle as number)
      return
    }
    clearTimeout(handle as ReturnType<typeof setTimeout>)
  },
}

/**
 * 提交图 hover 状态机。
 *
 * 首次打开保留意图延迟，过滤快速扫过；卡片已经打开后，换行只合并到下一帧并
 * 展示该帧最新目标，避免鼠标快速移动时旧卡片持续停留或逐行重绘。
 */
export function createCommitHoverController(
  options: CommitHoverControllerOptions,
): CommitHoverController {
  const scheduler = options.scheduler ?? defaultCommitHoverScheduler
  const openDelayMs = options.openDelayMs ?? HOVER_CARD_OPEN_DELAY_MS
  const closeDelayMs = options.closeDelayMs ?? HOVER_CARD_CLOSE_DELAY_MS
  let active: CommitHoverTarget | null = null
  let hoverAnchor: HTMLElement | null = null
  let focusAnchor: HTMLElement | null = null
  let cardHovered = false
  let openTimer: unknown
  let closeTimer: unknown
  let frame: unknown
  let pending: CommitHoverTarget | null = null
  let disposed = false

  function clearOpenTimer() {
    if (openTimer === undefined) return
    scheduler.clearTimeout(openTimer)
    openTimer = undefined
  }

  function clearCloseTimer() {
    if (closeTimer === undefined) return
    scheduler.clearTimeout(closeTimer)
    closeTimer = undefined
  }

  function cancelFrame() {
    if (frame !== undefined) {
      scheduler.cancelFrame(frame)
      frame = undefined
    }
    pending = null
  }

  function sameTarget(left: CommitHoverTarget, right: CommitHoverTarget) {
    return left.commit.hash === right.commit.hash && left.anchor === right.anchor
  }

  function show(target: CommitHoverTarget) {
    if (disposed || !target.anchor.isConnected) return
    clearCloseTimer()
    active = target
    options.onShow(target)
  }

  function shouldKeepOpen() {
    return cardHovered
      || (focusAnchor !== null && active !== null && focusAnchor === active.anchor)
      || (hoverAnchor !== null && active !== null && hoverAnchor === active.anchor)
  }

  function scheduleClose() {
    clearOpenTimer()
    clearCloseTimer()
    if (active === null) {
      pending = null
      return
    }
    closeTimer = scheduler.setTimeout(() => {
      closeTimer = undefined
      if (shouldKeepOpen()) return
      cancelFrame()
      if (active !== null) {
        active = null
        options.onHide()
      }
    }, closeDelayMs)
  }

  function runFrame() {
    frame = undefined
    const target = pending
    pending = null
    if (!target || !target.anchor.isConnected) return
    if (hoverAnchor !== target.anchor && !cardHovered) return
    if (active !== null && sameTarget(active, target)) return
    show(target)
  }

  function scheduleFrame(target: CommitHoverTarget) {
    pending = target
    if (frame !== undefined) return
    frame = scheduler.requestFrame(runFrame)
  }

  function enter(commit: TimelineCommit, anchor: HTMLElement) {
    if (disposed || !anchor.isConnected) return
    hoverAnchor = anchor
    const target = { commit, anchor }
    if (active !== null && sameTarget(active, target)) {
      clearOpenTimer()
      clearCloseTimer()
      cancelFrame()
      return
    }
    clearOpenTimer()
    clearCloseTimer()
    if (active !== null) {
      scheduleFrame(target)
      return
    }
    pending = target
    openTimer = scheduler.setTimeout(() => {
      openTimer = undefined
      const pendingTarget = pending
      pending = null
      if (!pendingTarget || !pendingTarget.anchor.isConnected) return
      if (hoverAnchor !== pendingTarget.anchor && !cardHovered) return
      show(pendingTarget)
    }, openDelayMs)
  }

  function leave(anchor: HTMLElement) {
    if (disposed) return
    if (hoverAnchor === anchor) hoverAnchor = null
    if (hoverAnchor === null) scheduleClose()
  }

  function focus(commit: TimelineCommit, anchor: HTMLElement) {
    if (disposed || !anchor.isConnected) return
    focusAnchor = anchor
    clearOpenTimer()
    clearCloseTimer()
    cancelFrame()
    const target = { commit, anchor }
    if (active !== null && sameTarget(active, target)) return
    show(target)
  }

  function blur(anchor: HTMLElement) {
    if (disposed) return
    if (focusAnchor === anchor) focusAnchor = null
    if (hoverAnchor === null && !cardHovered) scheduleClose()
  }

  function cardEnter() {
    if (disposed) return
    cardHovered = true
    clearCloseTimer()
    if (pending !== null && frame === undefined) scheduleFrame(pending)
  }

  function cardLeave() {
    if (disposed) return
    cardHovered = false
    if (hoverAnchor === null) scheduleClose()
  }

  function dismiss() {
    if (disposed) return
    clearOpenTimer()
    clearCloseTimer()
    cancelFrame()
    hoverAnchor = null
    focusAnchor = null
    cardHovered = false
    if (active !== null) {
      active = null
      options.onHide()
    }
  }

  function dispose() {
    if (disposed) return
    disposed = true
    clearOpenTimer()
    clearCloseTimer()
    cancelFrame()
    active = null
    hoverAnchor = null
    focusAnchor = null
    cardHovered = false
  }

  return { enter, leave, focus, blur, cardEnter, cardLeave, dismiss, dispose }
}

/**
 * 产品选择：卡片顶部显示 author/author date。
 * 后端同时返回 committer/committer date，切换这里即可改口径。
 */
export type CommitIdentityChoice = 'author' | 'committer'
export const COMMIT_CARD_IDENTITY: CommitIdentityChoice = 'author'

/**
 * 产品选择：底部同时显示唯一短 hash 与完整 OID。
 * 若后续决定只显示一种，可切换为 'short' 或 'full'。
 */
export type CommitHashChoice = 'short' | 'full' | 'both'
export const COMMIT_CARD_HASH_CHOICE: CommitHashChoice = 'both'

export type BoxRect = {
  left: number
  top: number
  right: number
  bottom: number
  width: number
  height: number
}

export type ViewportBox = {
  left: number
  top: number
  width: number
  height: number
}

export type CommitCardPositionInput = {
  anchor: BoxRect
  cardWidth: number
  naturalHeight: number
  viewportWidth: number
  viewportHeight: number
  margin?: number
  gap?: number
  minHeight?: number
  preferSide?: boolean
}

export type CommitCardPosition = {
  left: number
  top: number
  maxHeight: number
  placement: 'top' | 'bottom' | 'left' | 'right'
}

export type CommitCardIdentity = {
  mode: CommitIdentityChoice
  label: '作者' | '提交者'
  name: string
  date: string
  formattedDate: string
}

export type CommitCardHashes = {
  mode: CommitHashChoice
  short: string
  full: string
  showShort: boolean
  showFull: boolean
  ariaLabel: string
}

function clamp(value: number, min: number, max: number) {
  return Math.min(max, Math.max(min, value))
}

function finiteOrZero(value: number) {
  return Number.isFinite(value) ? Math.max(0, value) : 0
}

export function formatCommitDate(
  value: string | undefined,
  locale?: string,
  timeZone?: string,
) {
  if (!value) return ''
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return value
  return new Intl.DateTimeFormat(locale, {
    dateStyle: 'medium',
    timeStyle: 'short',
    timeZone,
  }).format(date)
}

export function commitCardIdentity(
  commit: Pick<TimelineCommit, 'author' | 'date' | 'authorDate' | 'committer' | 'committerDate'>,
  mode: CommitIdentityChoice = COMMIT_CARD_IDENTITY,
  locale?: string,
  timeZone?: string,
): CommitCardIdentity {
  if (mode === 'committer') {
    const date = commit.committerDate || commit.authorDate || commit.date
    return {
      mode,
      label: '提交者',
      name: commit.committer || commit.author,
      date,
      formattedDate: formatCommitDate(date, locale, timeZone),
    }
  }
  const date = commit.authorDate || commit.date
  return {
    mode: 'author',
    label: '作者',
    name: commit.author,
    date,
    formattedDate: formatCommitDate(date, locale, timeZone),
  }
}

export function commitCardHashes(
  commit: Pick<TimelineCommit, 'hash' | 'short'>,
  mode: CommitHashChoice = COMMIT_CARD_HASH_CHOICE,
): CommitCardHashes {
  const short = commit.short
  const full = commit.hash
  const showShort = mode !== 'full'
  const showFull = mode !== 'short'
  const ariaLabel = mode === 'both'
    ? `唯一短哈希 ${short}`
    : mode === 'full'
      ? `完整 OID ${full}`
      : `唯一短哈希 ${short}`
  return { mode, short, full, showShort, showFull, ariaLabel }
}

export function commitFileCountLabel(files: number) {
  return `${files} ${files === 1 ? 'file' : 'files'}`
}

export function commitStatsLabel(stats: CommitStats) {
  return `${commitFileCountLabel(stats.files)} · +${stats.insertions} -${stats.deletions}`
}

export function commitStatsAriaLabel(stats: CommitStats) {
  const binary = stats.binaryFiles > 0 ? `，其中 ${stats.binaryFiles} 个二进制文件` : ''
  return `${stats.files} 个文件，新增 ${stats.insertions} 行，删除 ${stats.deletions} 行${binary}`
}

/**
 * 固定层定位策略：桌面布局优先锚定在行右侧，空间不足则翻转左侧；竖向夹紧平移。
 * 左右都不足以容纳时回退到下方/上方翻转并水平夹紧；两侧都放不下时限制高度，
 * 由卡片正文内部滚动。返回的卡片矩形始终落在视口安全边距内。
 */
export function computeCommitCardPosition(input: CommitCardPositionInput): CommitCardPosition {
  const margin = finiteOrZero(input.margin ?? HOVER_CARD_VIEWPORT_MARGIN_PX)
  const gap = finiteOrZero(input.gap ?? HOVER_CARD_GAP_PX)
  const minHeight = finiteOrZero(input.minHeight ?? HOVER_CARD_MIN_HEIGHT_PX)
  const viewportWidth = finiteOrZero(input.viewportWidth)
  const viewportHeight = finiteOrZero(input.viewportHeight)
  const usableWidth = Math.max(0, viewportWidth - margin * 2)
  const usableHeight = Math.max(0, viewportHeight - margin * 2)
  const cardWidth = Math.min(finiteOrZero(input.cardWidth), usableWidth)
  const desiredHeight = Math.min(finiteOrZero(input.naturalHeight), usableHeight)

  const belowTop = input.anchor.bottom + gap
  const aboveBottom = input.anchor.top - gap
  const belowSpace = Math.max(0, viewportHeight - margin - belowTop)
  const aboveSpace = Math.max(0, aboveBottom - margin)
  const sideTop = clamp(
    input.anchor.top + input.anchor.height / 2 - desiredHeight / 2,
    margin,
    Math.max(margin, viewportHeight - margin - desiredHeight),
  )

  if (input.preferSide) {
    const rightLeft = input.anchor.right + gap
    if (rightLeft + cardWidth <= viewportWidth - margin) {
      return { left: rightLeft, top: sideTop, maxHeight: desiredHeight, placement: 'right' }
    }
    const leftLeft = input.anchor.left - gap - cardWidth
    if (leftLeft >= margin) {
      return { left: leftLeft, top: sideTop, maxHeight: desiredHeight, placement: 'left' }
    }
  }

  let placement: 'top' | 'bottom'
  let top: number
  let maxHeight: number

  if (belowSpace >= desiredHeight) {
    placement = 'bottom'
    maxHeight = desiredHeight
    top = belowTop
  } else if (aboveSpace >= desiredHeight) {
    placement = 'top'
    maxHeight = desiredHeight
    top = aboveBottom - desiredHeight
  } else {
    placement = belowSpace >= aboveSpace ? 'bottom' : 'top'
    const sideSpace = placement === 'bottom' ? belowSpace : aboveSpace
    if (sideSpace >= minHeight) {
      maxHeight = Math.min(desiredHeight, sideSpace)
      top = placement === 'bottom' ? belowTop : aboveBottom - maxHeight
    } else {
      // 极端矮视口：优先保证卡片完整落在视口内，允许它临时覆盖锚点所在行。
      maxHeight = desiredHeight
      const preferredTop = placement === 'bottom'
        ? belowTop
        : aboveBottom - maxHeight
      top = clamp(preferredTop, margin, Math.max(margin, viewportHeight - margin - maxHeight))
    }
  }

  top = clamp(top, margin, Math.max(margin, viewportHeight - margin - maxHeight))
  const preferredLeft = input.anchor.left + input.anchor.width / 2 - cardWidth / 2
  const left = clamp(
    preferredLeft,
    margin,
    Math.max(margin, viewportWidth - margin - cardWidth),
  )

  return { left, top, maxHeight, placement }
}

export function isAnchorVisible(anchor: BoxRect, viewportWidth: number, viewportHeight: number) {
  return anchor.bottom > 0
    && anchor.top < viewportHeight
    && anchor.right > 0
    && anchor.left < viewportWidth
}

/** `getBoundingClientRect()` 与 fixed 定位使用布局视口坐标；缩放平移时转换到 visualViewport 坐标。 */
export function viewportRelativeRect(rect: BoxRect, viewport: ViewportBox): BoxRect {
  return {
    left: rect.left - viewport.left,
    top: rect.top - viewport.top,
    right: rect.right - viewport.left,
    bottom: rect.bottom - viewport.top,
    width: rect.width,
    height: rect.height,
  }
}

let tooltipIdSequence = 0

export function nextCommitTooltipId() {
  tooltipIdSequence += 1
  return `commit-hover-card-${tooltipIdSequence}`
}
