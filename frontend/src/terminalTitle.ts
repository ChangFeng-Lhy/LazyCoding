import type { SessionLabelSource } from './sessionLifecycle'

const MAX_TERMINAL_TITLE_LENGTH = 120
export const DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH = 10
export const MIN_TERMINAL_TITLE_DISPLAY_LENGTH = 1
export const MAX_TERMINAL_TITLE_DISPLAY_LENGTH = 40
const LINE_BREAKS = /\r\n|[\t\n\r\v\f\u0085\u2028\u2029]/g
const CONTROL_CHARACTERS = /[\u0000-\u001f\u007f-\u009f]/g
const BIDI_AND_ZERO_WIDTH = /[\u061c\u200b\u200e\u200f\u202a-\u202e\u2066-\u2069]/g
const DEFAULT_TERMINAL_TITLE = /^终端 \d+$/

type GraphemeSegmenter = {
  segment(input: string): Iterable<{ segment: string }>
}

type GraphemeSegmenterConstructor = new (
  locales?: string | string[],
  options?: { granularity: 'grapheme' },
) => GraphemeSegmenter

const Segmenter = (Intl as typeof Intl & { Segmenter?: GraphemeSegmenterConstructor }).Segmenter
const graphemeSegmenter = Segmenter ? new Segmenter(undefined, { granularity: 'grapheme' }) : null

export type PersistedTermTitle = {
  key: string
  label: string
  id?: number
  createRequestId?: string
  serverRevision?: number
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

export type TerminalTitleState = RestoredTermTitle

export type TerminalTitleTransition = {
  state: TerminalTitleState
  changed: boolean
  labelChanged: boolean
}

export type ServerTerminalTitleTransition = TerminalTitleTransition & {
  syncManual: boolean
}

export function normalizeTerminalTitleDisplayLength(value: unknown) {
  const parsed = typeof value === 'number' ? value : Number(value)
  if (!Number.isFinite(parsed)) return DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH
  return Math.min(
    MAX_TERMINAL_TITLE_DISPLAY_LENGTH,
    Math.max(MIN_TERMINAL_TITLE_DISPLAY_LENGTH, Math.round(parsed)),
  )
}

export function splitGraphemes(value: string) {
  if (!value) return []
  if (!graphemeSegmenter) return Array.from(value)
  return Array.from(graphemeSegmenter.segment(value), item => item.segment)
}

export function limitTerminalTitleDisplay(value: string, maxGraphemes: number) {
  const limit = normalizeTerminalTitleDisplayLength(maxGraphemes)
  return splitGraphemes(value).slice(0, limit).join('')
}

export function fitTerminalTitleToWidth(
  value: string,
  maxGraphemes: number,
  availableWidth: number,
  measureWidth: (text: string) => number,
) {
  const limit = normalizeTerminalTitleDisplayLength(maxGraphemes)
  const graphemes = splitGraphemes(value).slice(0, limit)
  if (!graphemes.length || !Number.isFinite(availableWidth) || availableWidth <= 0) return ''

  let low = 0
  let high = graphemes.length
  while (low < high) {
    const middle = Math.ceil((low + high) / 2)
    const candidate = graphemes.slice(0, middle).join('')
    if (measureWidth(candidate) <= availableWidth) low = middle
    else high = middle - 1
  }
  return graphemes.slice(0, low).join('')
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

export function applyAutomaticTerminalTitle(
  state: TerminalTitleState,
  rawTitle: string,
): TerminalTitleTransition {
  const autoLabel = sanitizeTerminalTitle(rawTitle)
  if (!autoLabel) return { state, changed: false, labelChanged: false }
  const label = state.pinned ? state.label : autoLabel
  const nextState = { ...state, autoLabel, label }
  return {
    state: nextState,
    changed: nextState.autoLabel !== state.autoLabel || nextState.label !== state.label,
    labelChanged: nextState.label !== state.label,
  }
}

export function restoreAutomaticTerminalTitle(state: TerminalTitleState): TerminalTitleTransition {
  if (!state.pinned) return { state, changed: false, labelChanged: false }
  const label = state.autoLabel || state.fallbackLabel
  return {
    state: { ...state, label, pinned: false },
    changed: true,
    labelChanged: label !== state.label,
  }
}

export function applyServerTerminalTitle(
  state: TerminalTitleState,
  update: { label: string; source?: SessionLabelSource },
): ServerTerminalTitleTransition {
  const label = sanitizeTerminalTitle(update.label)
  if (!label) {
    return { state, changed: false, labelChanged: false, syncManual: false }
  }

  if (update.source === 'auto') {
    if (state.pinned) {
      const nextState = { ...state, autoLabel: label }
      return {
        state: nextState,
        changed: nextState.autoLabel !== state.autoLabel,
        labelChanged: false,
        syncManual: true,
      }
    }
    const nextState = { ...state, autoLabel: label, label }
    return {
      state: nextState,
      changed: nextState.autoLabel !== state.autoLabel || nextState.label !== state.label,
      labelChanged: nextState.label !== state.label,
      syncManual: false,
    }
  }

  const pinned = update.source === 'manual' ? true : state.pinned
  const nextState = { ...state, label, pinned }
  return {
    state: nextState,
    changed: nextState.label !== state.label || nextState.pinned !== state.pinned,
    labelChanged: nextState.label !== state.label,
    syncManual: false,
  }
}
