const MAX_TERMINAL_TITLE_LENGTH = 120
const LINE_BREAKS = /\r\n|[\t\n\r\v\f\u0085\u2028\u2029]/g
const CONTROL_CHARACTERS = /[\u0000-\u001f\u007f-\u009f]/g
const BIDI_AND_ZERO_WIDTH = /[\u061c\u200b\u200e\u200f\u202a-\u202e\u2066-\u2069]/g
const DEFAULT_TERMINAL_TITLE = /^终端 \d+$/

export type PersistedTermTitle = {
  key: string
  label: string
  id?: number
  fallbackLabel?: string
  autoLabel?: string
  pinned?: boolean
}

export type RestoredTermTitle = {
  label: string
  fallbackLabel: string
  autoLabel: string
  pinned: boolean
}

export function sanitizeTerminalTitle(value: string, maxLength = MAX_TERMINAL_TITLE_LENGTH) {
  const normalized = value
    .replace(LINE_BREAKS, ' ')
    .replace(BIDI_AND_ZERO_WIDTH, '')
    .replace(CONTROL_CHARACTERS, '')
    .replace(/\s+/gu, ' ')
    .trim()
  return Array.from(normalized).slice(0, Math.max(0, maxLength)).join('').trim()
}

export function isDefaultTerminalLabel(value: string) {
  return DEFAULT_TERMINAL_TITLE.test(value.trim())
}

export function restoreSavedTermTitle(saved: PersistedTermTitle, index: number): RestoredTermTitle {
  const savedLabel = sanitizeTerminalTitle(saved.label)
  const indexFallback = `终端 ${index + 1}`
  const hasTitleState = typeof saved.fallbackLabel === 'string'
    || typeof saved.autoLabel === 'string'
    || typeof saved.pinned === 'boolean'

  if (!hasTitleState) {
    if (isDefaultTerminalLabel(savedLabel)) {
      return {
        label: savedLabel,
        fallbackLabel: savedLabel,
        autoLabel: '',
        pinned: false,
      }
    }
    const pinned = savedLabel.length > 0
    return {
      label: pinned ? savedLabel : indexFallback,
      fallbackLabel: indexFallback,
      autoLabel: '',
      pinned,
    }
  }

  const fallbackLabel = sanitizeTerminalTitle(saved.fallbackLabel ?? '') || indexFallback
  const autoLabel = sanitizeTerminalTitle(saved.autoLabel ?? '')
  const pinned = saved.pinned === true
  const label = pinned
    ? savedLabel || autoLabel || fallbackLabel
    : autoLabel || fallbackLabel
  return { label, fallbackLabel, autoLabel, pinned }
}
