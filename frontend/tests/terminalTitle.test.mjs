import test from 'node:test'
import assert from 'node:assert/strict'
import {
  isDefaultTerminalLabel,
  restoreSavedTermTitle,
  sanitizeTerminalTitle,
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
