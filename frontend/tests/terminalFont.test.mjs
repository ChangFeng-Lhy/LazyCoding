import test from 'node:test'
import assert from 'node:assert/strict'
import { existsSync, readFileSync } from 'node:fs'
import {
  APP_TERMINAL_FONT_FAMILY,
  DEFAULT_TERMINAL_FONT_SIZE,
  MAX_TERMINAL_FONT_SIZE,
  MIN_TERMINAL_FONT_SIZE,
  normalizeTerminalFontSize,
  TERMINAL_FONT_FAMILY,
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

test('terminals bundle JetBrains Mono so mobile fallback fonts cannot widen glyphs', () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8')
  const remote = readFileSync(new URL('../src/components/RemoteTerminal.vue', import.meta.url), 'utf8')
  const app = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8')

  assert.match(TERMINAL_FONT_FAMILY, /^"Nerd Font Symbols"/)
  assert.match(APP_TERMINAL_FONT_FAMILY, /JetBrains Mono/)
  assert.match(main, /@fontsource\/jetbrains-mono\/400\.css/)
  assert.match(main, /@fontsource\/jetbrains-mono\/700\.css/)
  assert.match(main, /Nerd Font Symbols|ensureTerminalFontLoaded/)
  assert.match(main, /void ensureTerminalFontLoaded\(\)/)
  assert.doesNotMatch(main, /await ensureTerminalFontLoaded\(\)/)
  assert.match(remote, /fontFamily: TERMINAL_FONT_FAMILY/)
  assert.match(app, /fontFamily: APP_TERMINAL_FONT_FAMILY/)
})

test('remote terminal bundles the Nerd Font symbol glyphs used by shell prompts', () => {
  const tokens = readFileSync(new URL('../src/styles/_tokens.scss', import.meta.url), 'utf8')
  const fontPath = new URL('../src/assets/fonts/JetBrainsMonoNerdSymbols.woff2', import.meta.url)

  assert.ok(existsSync(fontPath))
  assert.match(tokens, /@font-face\s*\{[^}]*font-family: "Nerd Font Symbols";/s)
  assert.match(tokens, /unicode-range: U\+E000-F8FF, U\+F0000-FFFFD, U\+100000-10FFFD;/)
  assert.match(tokens, /--mono: "Nerd Font Symbols", "JetBrains Mono"/)
})

test('mobile browsers cannot autosize UI text and Avenir Next no longer wins on Apple devices', () => {
  const tokens = readFileSync(new URL('../src/styles/_tokens.scss', import.meta.url), 'utf8')
  const foundation = readFileSync(new URL('../src/styles/_foundation.scss', import.meta.url), 'utf8')

  assert.doesNotMatch(tokens, /^\s*font-family:\s*"Avenir Next"/m)
  assert.match(tokens, /font-family: -apple-system, BlinkMacSystemFont/)
  assert.match(foundation, /-webkit-text-size-adjust: 100%;/)
  assert.match(foundation, /(?<!-webkit-)text-size-adjust: 100%;/)
})
