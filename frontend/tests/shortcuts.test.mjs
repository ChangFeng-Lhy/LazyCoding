import test from 'node:test'
import assert from 'node:assert/strict'
import {
  assignShortcutBinding,
  captureShortcutChord,
  chordDisplayParts,
  chordsEqual,
  clearShortcutBinding,
  countShortcutBindings,
  createDefaultShortcutConfig,
  findShortcutConflict,
  findShortcutMatch,
  formatChord,
  normalizeStoredShortcutConfig,
  parseShortcutConfig,
  replaceShortcutBinding,
  serializeShortcutConfig,
  toAriaKeyshortcuts,
} from '../src/shortcuts.ts'
import { adjacentIndex, nextTermKeyAfterRemoval } from '../src/terminalShortcutActions.ts'

const key = (overrides = {}) => ({
  code: '',
  key: '',
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...overrides,
})

test('defaults bind two simultaneous shortcuts to terminal switching and preserve other actions', () => {
  const config = createDefaultShortcutConfig()
  assert.deepEqual(
    config.actions['terminal.previous'].map(chord => formatChord(chord)),
    ['Alt+↑', 'Ctrl+←'],
  )
  assert.deepEqual(
    config.actions['terminal.next'].map(chord => formatChord(chord)),
    ['Alt+↓', 'Ctrl+→'],
  )
  assert.equal(formatChord(config.actions['terminal.new'][0]), 'Alt+N')
  assert.equal(formatChord(config.actions['terminal.close'][0]), 'Ctrl+Q')
  assert.equal(formatChord(config.actions['focus.toggle'][0]), 'Ctrl+F')
  assert.equal(formatChord(config.actions['terminal.moveUp'][0]), 'Alt+Shift+↑')
  assert.equal(config.actions['terminal.close'][1], null)
  assert.equal(countShortcutBindings(config), 9)
})

test('capture uses physical code plus exact modifiers and rejects plain or partial keys', () => {
  const captured = captureShortcutChord(key({ code: 'ArrowLeft', key: 'ArrowLeft', ctrlKey: true }))
  assert.equal(captured.kind, 'chord')
  assert.equal(captured.chord.code, 'ArrowLeft')
  assert.equal(captured.chord.label, '←')
  assert.equal(captured.chord.ctrl, true)
  assert.deepEqual(captureShortcutChord(key({ code: 'ControlLeft', key: 'Control', ctrlKey: true })), {
    kind: 'modifier',
  })
  assert.equal(captureShortcutChord(key({ code: 'KeyQ', key: 'q', ctrlKey: true })).chord.shift, false)
  assert.equal(captureShortcutChord(key({ code: 'KeyA', key: 'a' })).kind, 'invalid')
  assert.equal(captureShortcutChord(key({ code: 'KeyA', key: 'A', shiftKey: true })).kind, 'invalid')
  assert.equal(captureShortcutChord(key({ key: 'a', ctrlKey: true })).kind, 'invalid')
})

test('matching is exact, layout-stable, and ignored during IME composition', () => {
  const config = createDefaultShortcutConfig()
  assert.deepEqual(findShortcutMatch(config, key({ code: 'KeyQ', ctrlKey: true })), {
    actionId: 'terminal.close',
    slotIndex: 0,
    chord: config.actions['terminal.close'][0],
  })
  assert.equal(findShortcutMatch(config, key({ code: 'KeyQ', key: 'q', ctrlKey: true, shiftKey: true })), null)
  assert.equal(findShortcutMatch(config, key({ code: 'KeyQ', key: 'q', ctrlKey: true, isComposing: true })), null)
  assert.equal(findShortcutMatch(config, key({ code: 'KeyQ', key: 'Process', ctrlKey: true, keyCode: 229 })), null)
  assert.equal(findShortcutMatch(config, key({ code: 'ArrowRight', ctrlKey: true })).actionId, 'terminal.next')
})

test('conflict detection covers other slots and same-action duplicates', () => {
  const config = createDefaultShortcutConfig()
  const ctrlLeft = config.actions['terminal.previous'][1]
  assert.deepEqual(findShortcutConflict(config, 'terminal.new', 0, ctrlLeft), {
    actionId: 'terminal.previous',
    slotIndex: 1,
  })
  assert.deepEqual(findShortcutConflict(config, 'terminal.previous', 0, ctrlLeft), {
    actionId: 'terminal.previous',
    slotIndex: 1,
  })
  assert.equal(findShortcutConflict(config, 'terminal.previous', 1, ctrlLeft), null)
})

test('assignment is immutable and conflict replacement clears exactly one other slot', () => {
  const original = createDefaultShortcutConfig()
  const ctrlLeft = original.actions['terminal.previous'][1]
  const assigned = assignShortcutBinding(original, 'terminal.new', 1, ctrlLeft)
  assert.equal(original.actions['terminal.new'][1], null)
  assert.equal(chordsEqual(assigned.actions['terminal.new'][1], ctrlLeft), true)

  const replaced = replaceShortcutBinding(
    original,
    'terminal.new',
    1,
    ctrlLeft,
    { actionId: 'terminal.previous', slotIndex: 1 },
  )
  assert.equal(replaced.actions['terminal.previous'][1], null)
  assert.equal(chordsEqual(replaced.actions['terminal.new'][1], ctrlLeft), true)
  assert.equal(chordsEqual(original.actions['terminal.previous'][1], ctrlLeft), true)

  const cleared = clearShortcutBinding(original, 'terminal.new', 0)
  assert.equal(cleared.actions['terminal.new'][0], null)
})

test('stored configuration preserves explicit empty slots, fills new actions, and repairs duplicates', () => {
  const defaults = createDefaultShortcutConfig()
  const partial = {
    version: 1,
    actions: {
      'terminal.new': [null, null],
      'terminal.close': [
        { ...defaults.actions['terminal.close'][0] },
        { ...defaults.actions['terminal.close'][0] },
      ],
    },
  }
  const normalized = normalizeStoredShortcutConfig(partial)
  assert.deepEqual(normalized.actions['terminal.new'], [null, null])
  assert.equal(normalized.actions['terminal.close'][1], null)
  assert.deepEqual(normalized.actions['terminal.previous'], defaults.actions['terminal.previous'])

  const roundtrip = parseShortcutConfig(serializeShortcutConfig(normalized))
  assert.deepEqual(roundtrip, normalized)
  assert.deepEqual(parseShortcutConfig('{bad json'), defaults)
  assert.deepEqual(parseShortcutConfig(null), defaults)
})

test('display and accessibility formats use their own key vocabularies', () => {
  const chord = createDefaultShortcutConfig().actions['terminal.previous'][1]
  assert.deepEqual(chordDisplayParts(chord), ['Ctrl', '←'])
  assert.equal(formatChord(chord), 'Ctrl+←')
  assert.equal(toAriaKeyshortcuts([chord, createDefaultShortcutConfig().actions['terminal.new'][0]]), 'Control+ArrowLeft Alt+N')
})

test('terminal navigation wraps and chooses a deterministic neighbor after removal', () => {
  assert.equal(adjacentIndex(3, 0, -1), 2)
  assert.equal(adjacentIndex(3, 2, 1), 0)
  assert.equal(adjacentIndex(0, 0, 1), -1)

  const terms = [{ key: 'a' }, { key: 'b' }, { key: 'c' }]
  assert.equal(nextTermKeyAfterRemoval(terms, 'a'), 'b')
  assert.equal(nextTermKeyAfterRemoval(terms, 'b'), 'c')
  assert.equal(nextTermKeyAfterRemoval(terms, 'c'), 'b')
  assert.equal(nextTermKeyAfterRemoval(terms, 'a', 'c'), 'c')
  assert.equal(nextTermKeyAfterRemoval([{ key: 'only' }], 'only'), undefined)
})
