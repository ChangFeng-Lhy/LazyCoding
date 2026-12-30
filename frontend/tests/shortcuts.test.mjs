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
  SHORTCUT_CONFIG_VERSION,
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

test('defaults bind ctrl arrow keys, F6 focus cycling, and preserve other actions', () => {
  const config = createDefaultShortcutConfig()
  assert.equal(formatChord(config.actions['terminal.previous'][0]), 'Ctrl+↑')
  assert.equal(config.actions['terminal.previous'][1], null)
  assert.equal(formatChord(config.actions['terminal.next'][0]), 'Ctrl+↓')
  assert.equal(config.actions['terminal.next'][1], null)
  assert.equal(formatChord(config.actions['project.previous'][0]), 'Ctrl+←')
  assert.equal(config.actions['project.previous'][1], null)
  assert.equal(formatChord(config.actions['project.next'][0]), 'Ctrl+→')
  assert.equal(config.actions['project.next'][1], null)
  assert.equal(formatChord(config.actions['terminal.new'][0]), 'Alt+N')
  assert.equal(formatChord(config.actions['terminal.close'][0]), 'Ctrl+Q')
  assert.equal(formatChord(config.actions['focus.next'][0]), 'F6')
  assert.equal(formatChord(config.actions['focus.previous'][0]), 'Shift+F6')
  assert.equal(config.actions['focus.previous'][1], null)
  assert.equal(formatChord(config.actions['terminal.moveUp'][0]), 'Alt+Shift+↑')
  assert.equal(config.actions['terminal.close'][1], null)
  assert.equal(countShortcutBindings(config), 10)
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
  assert.equal(captureShortcutChord(key({ code: 'F6', key: 'F6' })).kind, 'chord')
  const shiftedF6 = captureShortcutChord(key({ code: 'F6', key: 'F6', shiftKey: true }))
  assert.equal(shiftedF6.kind, 'chord')
  assert.equal(shiftedF6.chord.shift, true)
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
  assert.equal(findShortcutMatch(config, key({ code: 'ArrowUp', ctrlKey: true })).actionId, 'terminal.previous')
  assert.equal(findShortcutMatch(config, key({ code: 'ArrowDown', ctrlKey: true })).actionId, 'terminal.next')
  assert.equal(findShortcutMatch(config, key({ code: 'ArrowLeft', ctrlKey: true })).actionId, 'project.previous')
  assert.equal(findShortcutMatch(config, key({ code: 'ArrowRight', ctrlKey: true })).actionId, 'project.next')
  assert.equal(findShortcutMatch(config, key({ code: 'ArrowDown', altKey: true })), null)
})

test('conflict detection covers other slots and same-action duplicates', () => {
  const config = createDefaultShortcutConfig()
  const ctrlLeft = config.actions['project.previous'][0]
  assert.deepEqual(findShortcutConflict(config, 'terminal.new', 0, ctrlLeft), {
    actionId: 'project.previous',
    slotIndex: 0,
  })
  assert.deepEqual(findShortcutConflict(config, 'project.previous', 1, ctrlLeft), {
    actionId: 'project.previous',
    slotIndex: 0,
  })
  assert.equal(findShortcutConflict(config, 'project.previous', 0, ctrlLeft), null)
})

test('assignment is immutable and conflict replacement clears exactly one other slot', () => {
  const original = createDefaultShortcutConfig()
  const ctrlLeft = original.actions['project.previous'][0]
  const assigned = assignShortcutBinding(original, 'terminal.new', 1, ctrlLeft)
  assert.equal(original.actions['terminal.new'][1], null)
  assert.equal(chordsEqual(assigned.actions['terminal.new'][1], ctrlLeft), true)

  const replaced = replaceShortcutBinding(
    original,
    'terminal.new',
    1,
    ctrlLeft,
    { actionId: 'project.previous', slotIndex: 0 },
  )
  assert.equal(replaced.actions['project.previous'][0], null)
  assert.equal(chordsEqual(replaced.actions['terminal.new'][1], ctrlLeft), true)
  assert.equal(chordsEqual(original.actions['project.previous'][0], ctrlLeft), true)

  const cleared = clearShortcutBinding(original, 'terminal.new', 0)
  assert.equal(cleared.actions['terminal.new'][0], null)
})

test('stored configuration preserves explicit empty slots, fills new actions, and repairs duplicates', () => {
  const defaults = createDefaultShortcutConfig()
  const partial = {
    version: SHORTCUT_CONFIG_VERSION,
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
  assert.deepEqual(normalized.actions['project.previous'], defaults.actions['project.previous'])
  assert.deepEqual(normalized.actions['project.next'], defaults.actions['project.next'])

  const roundtrip = parseShortcutConfig(serializeShortcutConfig(normalized))
  assert.deepEqual(roundtrip, normalized)
  assert.deepEqual(parseShortcutConfig('{bad json'), defaults)
  assert.deepEqual(parseShortcutConfig(null), defaults)
})

test('legacy focus toggle migrates customized bindings and replaces untouched defaults with F6', () => {
  const defaults = createDefaultShortcutConfig()
  const untouched = normalizeStoredShortcutConfig({
    version: 1,
    actions: {
      'focus.toggle': [
        { code: 'KeyF', label: 'F', ctrl: true, alt: false, shift: false, meta: false },
        null,
      ],
    },
  })
  assert.deepEqual(untouched.actions['focus.next'], defaults.actions['focus.next'])
  assert.deepEqual(untouched.actions['focus.previous'], defaults.actions['focus.previous'])

  const customChord = { code: 'KeyJ', label: 'J', ctrl: true, alt: true, shift: false, meta: false }
  const customized = normalizeStoredShortcutConfig({
    version: 1,
    actions: {
      'focus.toggle': [customChord, null],
    },
  })
  assert.deepEqual(customized.actions['focus.next'], [customChord, null])
  assert.deepEqual(customized.actions['focus.previous'], defaults.actions['focus.previous'])

  const cleared = normalizeStoredShortcutConfig({
    version: 1,
    actions: {
      'focus.toggle': [null, null],
    },
  })
  assert.deepEqual(cleared.actions['focus.next'], [null, null])
})

test('legacy terminal switch defaults migrate without overwriting customized bindings', () => {
  const defaults = createDefaultShortcutConfig()
  const migrated = normalizeStoredShortcutConfig({
    version: 1,
    actions: {
      'terminal.previous': [
        { code: 'ArrowUp', label: '↑', ctrl: false, alt: true, shift: false, meta: false },
        { code: 'ArrowLeft', label: '←', ctrl: true, alt: false, shift: false, meta: false },
      ],
      'terminal.next': [
        { code: 'ArrowDown', label: '↓', ctrl: false, alt: true, shift: false, meta: false },
        { code: 'ArrowRight', label: '→', ctrl: true, alt: false, shift: false, meta: false },
      ],
    },
  })
  assert.deepEqual(migrated.actions['terminal.previous'], defaults.actions['terminal.previous'])
  assert.deepEqual(migrated.actions['terminal.next'], defaults.actions['terminal.next'])
  assert.deepEqual(migrated.actions['project.next'], defaults.actions['project.next'])

  const customize = { ...defaults.actions['terminal.previous'][0], alt: true, ctrl: false }
  const custom = normalizeStoredShortcutConfig({
    version: 1,
    actions: {
      'terminal.previous': [customize, null],
      'project.previous': [null, null],
    },
  })
  assert.deepEqual(custom.actions['terminal.previous'][0], customize)
  assert.deepEqual(custom.actions['project.previous'], [null, null])
})

test('display and accessibility formats use their own key vocabularies', () => {
  const chord = createDefaultShortcutConfig().actions['project.previous'][0]
  assert.deepEqual(chordDisplayParts(chord), ['Ctrl', '←'])
  assert.equal(formatChord(chord), 'Ctrl+←')
  assert.equal(toAriaKeyshortcuts([chord, createDefaultShortcutConfig().actions['terminal.new'][0]]), 'Control+ArrowLeft Alt+N')
  assert.equal(toAriaKeyshortcuts(createDefaultShortcutConfig().actions['focus.previous']), 'Shift+F6')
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
