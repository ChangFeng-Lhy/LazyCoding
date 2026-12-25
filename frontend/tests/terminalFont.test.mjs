import test from 'node:test'
import assert from 'node:assert/strict'
import {
  DEFAULT_TERMINAL_FONT_SIZE,
  MAX_TERMINAL_FONT_SIZE,
  MIN_TERMINAL_FONT_SIZE,
  normalizeTerminalFontSize,
  terminalListFontSize,
} from '../src/terminalFont.ts'

test('terminal font size is clamped to the supported range', () => {
  assert.equal(normalizeTerminalFontSize(undefined), DEFAULT_TERMINAL_FONT_SIZE)
  assert.equal(normalizeTerminalFontSize('not-a-number'), DEFAULT_TERMINAL_FONT_SIZE)
  assert.equal(normalizeTerminalFontSize(0), MIN_TERMINAL_FONT_SIZE)
  assert.equal(normalizeTerminalFontSize(99), MAX_TERMINAL_FONT_SIZE)
  assert.equal(normalizeTerminalFontSize('18'), 18)
  assert.equal(normalizeTerminalFontSize(17.6), 18)
})

test('terminal list titles scale with the terminal font while staying readable', () => {
  assert.equal(terminalListFontSize(MIN_TERMINAL_FONT_SIZE), 11)
  assert.equal(terminalListFontSize(DEFAULT_TERMINAL_FONT_SIZE), 12)
  assert.equal(terminalListFontSize(MAX_TERMINAL_FONT_SIZE), 18)
})
