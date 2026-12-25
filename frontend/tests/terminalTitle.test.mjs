import test from 'node:test'
import assert from 'node:assert/strict'
import {
  DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH,
  MAX_TERMINAL_TITLE_DISPLAY_LENGTH,
  MIN_TERMINAL_TITLE_DISPLAY_LENGTH,
  fitTerminalTitleToWidth,
  isDefaultTerminalLabel,
  limitTerminalTitleDisplay,
  normalizeTerminalTitleDisplayLength,
  restoreSavedTermTitle,
  sanitizeTerminalTitle,
  splitGraphemes,
} from '../src/terminalTitle.ts'

test('terminal titles collapse whitespace and remove invisible or unsafe controls', () => {
  assert.equal(
    sanitizeTerminalTitle(' \tCodex\n项目\u0007  \u009b测试\u202eabc\u200b  '),
    'Codex 项目 测试abc',
  )
})

test('terminal titles preserve braille status and emoji ZWJ sequences', () => {
  assert.equal(sanitizeTerminalTitle('⠋ myserver'), '⠋ myserver')
  assert.equal(sanitizeTerminalTitle('👩‍💻 codex'), '👩‍💻 codex')
})

test('terminal titles are capped by Unicode code points without cutting surrogate pairs', () => {
  const sanitized = sanitizeTerminalTitle(` ${'😀'.repeat(125)} `)
  assert.equal(Array.from(sanitized).length, 120)
  assert.equal(sanitized, '😀'.repeat(120))
})

test('legacy default names migrate to automatic titles while custom names stay pinned', () => {
  assert.equal(isDefaultTerminalLabel('终端 2'), true)
  assert.deepEqual(
    restoreSavedTermTitle({ key: 'a', label: '终端 2' }, 1),
    { label: '终端 2', fallbackLabel: '终端 2', autoLabel: '', pinned: false },
  )
  assert.deepEqual(
    restoreSavedTermTitle({ key: 'b', label: 'Codex 讨论' }, 1),
    { label: 'Codex 讨论', fallbackLabel: '终端 2', autoLabel: '', pinned: true },
  )
})

test('saved automatic and pinned title state survives reload', () => {
  assert.deepEqual(
    restoreSavedTermTitle({
      key: 'a',
      label: '⠋ myserver',
      fallbackLabel: '终端 1',
      autoLabel: '⠋ myserver',
      pinned: false,
    }, 0),
    { label: '⠋ myserver', fallbackLabel: '终端 1', autoLabel: '⠋ myserver', pinned: false },
  )

  assert.deepEqual(
    restoreSavedTermTitle({
      key: 'b',
      label: '手动名称',
      fallbackLabel: '终端 2',
      autoLabel: 'Codex 与 myserver',
      pinned: true,
    }, 1),
    { label: '手动名称', fallbackLabel: '终端 2', autoLabel: 'Codex 与 myserver', pinned: true },
  )
})

test('terminal list titles count grapheme clusters instead of UTF-16 units', () => {
  assert.deepEqual(splitGraphemes('👩‍💻e\u0301中'), ['👩‍💻', 'e\u0301', '中'])
  assert.equal(limitTerminalTitleDisplay('👩‍💻👩‍💻👩‍💻👩‍💻', 3), '👩‍💻👩‍💻👩‍💻')
  assert.equal(limitTerminalTitleDisplay('abcdefghijk', 10), 'abcdefghij')
  assert.equal(limitTerminalTitleDisplay('超出部分不显示省略号', 10), '超出部分不显示省略号')
})

test('terminal list title display length is clamped to the supported range', () => {
  assert.equal(normalizeTerminalTitleDisplayLength(undefined), DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH)
  assert.equal(normalizeTerminalTitleDisplayLength('not-a-number'), DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH)
  assert.equal(normalizeTerminalTitleDisplayLength(0), MIN_TERMINAL_TITLE_DISPLAY_LENGTH)
  assert.equal(normalizeTerminalTitleDisplayLength(99), MAX_TERMINAL_TITLE_DISPLAY_LENGTH)
  assert.equal(normalizeTerminalTitleDisplayLength('12'), 12)
})

test('terminal list titles stop at the last whole grapheme cluster that fits the sidebar width', () => {
  const widths = { 中: 10, '👩‍💻': 12 }
  const measure = text => splitGraphemes(text).reduce(
    (sum, grapheme) => sum + (widths[grapheme] ?? 5),
    0,
  )

  assert.equal(fitTerminalTitleToWidth('abcde', 10, 15, measure), 'abc')
  assert.equal(fitTerminalTitleToWidth('中'.repeat(11), 10, 25, measure), '中中')
  assert.equal(fitTerminalTitleToWidth('👩‍💻abc', 10, 16, measure), '👩‍💻')
  assert.equal(fitTerminalTitleToWidth('abcdefghijk', 10, 1000, measure), 'abcdefghij')
  assert.equal(fitTerminalTitleToWidth('abc', 10, 3, measure), '')
})
