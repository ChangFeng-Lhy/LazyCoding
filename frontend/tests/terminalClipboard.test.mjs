import test from 'node:test'
import assert from 'node:assert/strict'
import { isCtrlVPaste, terminalClipboardAction } from '../src/terminalClipboard.ts'

const key = (overrides = {}) => ({
  type: 'keydown',
  code: '',
  key: '',
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  ...overrides,
})

test('Ctrl/Cmd+C copies only when the terminal has a selection', () => {
  assert.equal(terminalClipboardAction(key({ code: 'KeyC', key: 'c', ctrlKey: true }), true), 'copy')
  assert.equal(terminalClipboardAction(key({ code: 'KeyC', key: 'c', metaKey: true }), true), 'copy')
  assert.equal(terminalClipboardAction(key({ code: 'KeyC', key: 'c', ctrlKey: true }), false), null)
  assert.equal(terminalClipboardAction(key({ code: 'KeyC', key: 'c', metaKey: true }), false), null)
})

test('Ctrl+Insert and Shift+Insert provide browser-safe clipboard shortcuts', () => {
  assert.equal(terminalClipboardAction(key({ code: 'Insert', key: 'Insert', ctrlKey: true }), true), 'copy')
  assert.equal(terminalClipboardAction(key({ code: 'Insert', key: 'Insert', metaKey: true }), true), 'copy')
  assert.equal(terminalClipboardAction(key({ code: 'Insert', key: 'Insert', shiftKey: true }), false), 'paste')
})

test('Ctrl+Shift+C is not stolen as a copy shortcut', () => {
  assert.equal(terminalClipboardAction(key({ code: 'KeyC', key: 'C', ctrlKey: true, shiftKey: true }), true), null)
})

test('clipboard handling runs once on keydown and ignores unrelated input', () => {
  assert.equal(terminalClipboardAction(key({ type: 'keyup', code: 'KeyC', key: 'c', ctrlKey: true }), true), null)
  assert.equal(terminalClipboardAction(key({ code: 'KeyC', key: 'c', ctrlKey: true, altKey: true }), true), null)
  assert.equal(terminalClipboardAction(key({ code: 'KeyV', key: 'v', ctrlKey: true }), false), null)
})

test('only plain Ctrl+V keydown can bypass terminal encoding for native paste', () => {
  const paste = { code: 'KeyV', key: 'v', ctrlKey: true }
  assert.equal(isCtrlVPaste(key(paste)), true)
  assert.equal(isCtrlVPaste(key({ ...paste, type: 'keyup' })), false)
  assert.equal(isCtrlVPaste(key({ ...paste, shiftKey: true })), false)
  assert.equal(isCtrlVPaste(key({ ...paste, altKey: true })), false)
  assert.equal(isCtrlVPaste(key({ ...paste, metaKey: true })), false)
})
