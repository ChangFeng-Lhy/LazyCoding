import test from 'node:test'
import assert from 'node:assert/strict'
import {
  applyAutomaticTerminalTitle,
  applyServerTerminalTitle,
  DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH,
  MAX_TERMINAL_TITLE_DISPLAY_LENGTH,
  MIN_TERMINAL_TITLE_DISPLAY_LENGTH,
  fitTerminalTitleToWidth,
  isDefaultTerminalLabel,
  limitTerminalTitleDisplay,
  normalizeTerminalTitleDisplayLength,
  restoreAutomaticTerminalTitle,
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

test('OSC titles update automatic terminals and respect manual overrides', () => {
  const initial = {
    label: '终端 1',
    fallbackLabel: '终端 1',
    autoLabel: '',
    pinned: false,
  }
  const automatic = applyAutomaticTerminalTitle(initial, ' \tCodex\n项目\u0007 ')
  assert.deepEqual(automatic.state, {
    label: 'Codex 项目',
    fallbackLabel: '终端 1',
    autoLabel: 'Codex 项目',
    pinned: false,
  })
  assert.equal(automatic.labelChanged, true)

  const manual = { ...automatic.state, label: '手动名称', pinned: true }
  const ignored = applyAutomaticTerminalTitle(manual, '⠋ myserver')
  assert.equal(ignored.state.label, '手动名称')
  assert.equal(ignored.state.autoLabel, '⠋ myserver')
  assert.equal(ignored.state.pinned, true)
  assert.equal(ignored.labelChanged, false)

  const restored = restoreAutomaticTerminalTitle(ignored.state)
  assert.equal(restored.state.pinned, false)
  assert.equal(restored.state.label, '⠋ myserver')

  const next = applyAutomaticTerminalTitle(restored.state, '新标题')
  assert.equal(next.state.label, '新标题')
  assert.equal(next.state.autoLabel, '新标题')
  assert.equal(next.state.pinned, false)
})

test('repeated OSC titles repair a display label overwritten by a stale server value', () => {
  const state = {
    label: '旧名称',
    fallbackLabel: '终端 1',
    autoLabel: 'Codex',
    pinned: false,
  }
  const transition = applyAutomaticTerminalTitle(state, 'Codex')
  assert.equal(transition.state.label, 'Codex')
  assert.equal(transition.labelChanged, true)
})

test('server title sources distinguish automatic confirmation from manual renames', () => {
  const automatic = {
    label: 'Codex',
    fallbackLabel: '终端 1',
    autoLabel: 'Codex',
    pinned: false,
  }
  const confirmed = applyServerTerminalTitle(automatic, { label: 'Codex', source: 'auto' })
  assert.equal(confirmed.state.label, 'Codex')
  assert.equal(confirmed.state.pinned, false)
  assert.equal(confirmed.changed, false)

  const syncedAuto = applyServerTerminalTitle(automatic, { label: '新自动标题', source: 'auto' })
  assert.equal(syncedAuto.state.label, '新自动标题')
  assert.equal(syncedAuto.state.autoLabel, '新自动标题')
  assert.equal(syncedAuto.state.pinned, false)

  const manual = applyServerTerminalTitle(automatic, { label: '手动名称', source: 'manual' })
  assert.equal(manual.state.label, '手动名称')
  assert.equal(manual.state.pinned, true)

  const autoWhilePinned = applyServerTerminalTitle(manual.state, {
    label: '后台自动标题',
    source: 'auto',
  })
  assert.equal(autoWhilePinned.state.label, '手动名称')
  assert.equal(autoWhilePinned.state.autoLabel, '后台自动标题')
  assert.equal(autoWhilePinned.state.pinned, true)
  assert.equal(autoWhilePinned.syncManual, true)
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
