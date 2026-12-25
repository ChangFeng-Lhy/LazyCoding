export const DEFAULT_TERM_LIST_RATIO = 55
export const MIN_TERM_LIST_RATIO = 18
export const MAX_TERM_LIST_RATIO = 72
export const TERM_ACTION_LIMIT_RATIO = 2 / 3
export const TERM_DRAG_EDGE_PX = 28
export const TERM_DRAG_MAX_SPEED_PX = 14

function nonNegative(value: number) {
  return Number.isFinite(value) ? Math.max(0, value) : 0
}

export function normalizeTermListRatio(value: unknown) {
  const parsed = typeof value === 'number' ? value : Number(value)
  if (!Number.isFinite(parsed)) return DEFAULT_TERM_LIST_RATIO
  return Math.min(MAX_TERM_LIST_RATIO, Math.max(MIN_TERM_LIST_RATIO, Math.round(parsed)))
}

export function termListRatioLimit(
  stackTop: number,
  stackHeight: number,
  splitterHeight: number,
  viewportHeight: number,
) {
  const height = nonNegative(stackHeight)
  if (!height || !Number.isFinite(stackTop) || !Number.isFinite(viewportHeight) || viewportHeight <= 0) {
    return MAX_TERM_LIST_RATIO
  }
  const cap = Math.max(0, viewportHeight * TERM_ACTION_LIMIT_RATIO - stackTop - nonNegative(splitterHeight))
  return Math.min(MAX_TERM_LIST_RATIO, Math.max(MIN_TERM_LIST_RATIO, Math.floor((cap / height) * 100)))
}

export function dragEdgeScrollVelocity(
  pointerY: number,
  top: number,
  bottom: number,
  edge = TERM_DRAG_EDGE_PX,
  maxSpeed = TERM_DRAG_MAX_SPEED_PX,
) {
  const height = bottom - top
  if (!Number.isFinite(height) || height <= 0 || !Number.isFinite(pointerY) || maxSpeed <= 0) return 0
  const edgeSize = Math.min(nonNegative(edge), height / 2)
  if (edgeSize <= 0) return 0
  const topEdge = top + edgeSize
  const bottomEdge = bottom - edgeSize
  if (pointerY < topEdge) {
    const ratio = Math.min(1, (topEdge - pointerY) / edgeSize)
    return -Math.max(1, Math.round(ratio * maxSpeed))
  }
  if (pointerY > bottomEdge) {
    const ratio = Math.min(1, (pointerY - bottomEdge) / edgeSize)
    return Math.max(1, Math.round(ratio * maxSpeed))
  }
  return 0
}
