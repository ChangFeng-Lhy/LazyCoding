import type { TimelineRef } from './gitTypes'

export const HEAD_REF_COLOR = '#59A4F9'
export const REMOTE_REF_COLOR = '#B180D7'
export const TAG_REF_COLOR = '#EA5C00'

export type ColoredCommitRef = TimelineRef & {
  color: string
}

export function explicitCommitRefColor(ref: TimelineRef) {
  if (ref.kind === 'head') return HEAD_REF_COLOR
  if (ref.kind === 'remote') return REMOTE_REF_COLOR
  if (ref.kind === 'tag') return TAG_REF_COLOR
  return undefined
}

export function compareCommitRefs(left: ColoredCommitRef, right: ColoredCommitRef) {
  const order = (ref: ColoredCommitRef) => {
    if (ref.kind === 'head') return 1
    if (ref.kind === 'remote') return 2
    if (ref.kind === 'tag') return 3
    return 4
  }
  const delta = order(left) - order(right)
  return delta || left.name.localeCompare(right.name)
}

export function commitRefGlyph(kind: string) {
  if (kind === 'tag') return '⚑'
  if (kind === 'remote') return '⌁'
  return '⎇'
}

export function readableRefTextColor(background: string) {
  const match = /^#([0-9a-f]{6})$/i.exec(background)
  if (!match) return '#fff'
  const value = Number.parseInt(match[1]!, 16)
  const red = (value >> 16) & 255
  const green = (value >> 8) & 255
  const blue = value & 255
  const luminance = (0.299 * red + 0.587 * green + 0.114 * blue) / 255
  return luminance > 0.62 ? '#171b1d' : '#fff'
}
