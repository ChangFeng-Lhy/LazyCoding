export const DEFAULT_TERMINAL_FONT_SIZE = 16
export const MIN_TERMINAL_FONT_SIZE = 12
export const MAX_TERMINAL_FONT_SIZE = 28

const LIST_FONT_OFFSET = 4
const MIN_LIST_FONT_SIZE = 11
const MAX_LIST_FONT_SIZE = 18

export function normalizeTerminalFontSize(value: unknown) {
  const parsed = typeof value === 'number' ? value : Number(value)
  if (!Number.isFinite(parsed)) return DEFAULT_TERMINAL_FONT_SIZE
  return Math.min(
    MAX_TERMINAL_FONT_SIZE,
    Math.max(MIN_TERMINAL_FONT_SIZE, Math.round(parsed)),
  )
}

export function terminalListFontSize(value: unknown) {
  const size = normalizeTerminalFontSize(value) - LIST_FONT_OFFSET
  return Math.min(MAX_LIST_FONT_SIZE, Math.max(MIN_LIST_FONT_SIZE, size))
}
