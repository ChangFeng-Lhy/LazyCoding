export const DEFAULT_TERMINAL_FONT_SIZE = 16
export const MIN_TERMINAL_FONT_SIZE = 12
export const MAX_TERMINAL_FONT_SIZE = 28

export const TERMINAL_FONT_FAMILY = '"Nerd Font Symbols", "JetBrains Mono", "Cascadia Code", "SFMono-Regular", Consolas, monospace'
export const APP_TERMINAL_FONT_FAMILY = `"JetBrainsMono Nerd Font Mono", "JetBrainsMono Nerd Font", ${TERMINAL_FONT_FAMILY}`

const TERMINAL_FONT_LOAD_TIMEOUT_MS = 1200
let terminalFontLoadPromise: Promise<void> | undefined

/**
 * 字体加载只是渐进增强，任何异常都必须吞掉，不能影响页面挂载。
 * 本地字体就绪后 xterm 会使用统一的 JetBrains Mono 字形。
 */
export function ensureTerminalFontLoaded(): Promise<void> {
  if (typeof document === 'undefined' || typeof document.fonts?.load !== 'function') {
    return Promise.resolve()
  }
  if (!terminalFontLoadPromise) {
    terminalFontLoadPromise = new Promise<void>(resolve => {
      let settled = false
      const finish = () => {
        if (settled) return
        settled = true
        globalThis.clearTimeout(timer)
        resolve()
      }
      const timer = globalThis.setTimeout(finish, TERMINAL_FONT_LOAD_TIMEOUT_MS)
      try {
        void Promise.all([
          document.fonts.load('400 14px "JetBrains Mono"', 'W'),
          document.fonts.load('700 14px "JetBrains Mono"', 'W'),
          document.fonts.load('400 14px "Nerd Font Symbols"', '\uf17c\uf07c'),
          document.fonts.load('700 14px "Nerd Font Symbols"', '\uf17c\uf07c'),
        ]).then(finish, finish)
      } catch {
        finish()
      }
    })
  }
  return terminalFontLoadPromise
}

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
