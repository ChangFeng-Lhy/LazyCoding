import test from 'node:test'
import assert from 'node:assert/strict'
import {
  QUICKBALL_ENABLED_KEY,
  QUICKBALL_POSITION_KEY,
  REMOTE_PAIRING_KEY,
  createRemoteAuthMessage,
  quickKeyData,
  readPairingCode,
  readQuickballEnabled,
  readQuickballPosition,
  remoteCloseState,
  remoteMessageEffect,
  sendQuickKey,
  writePairingCode,
  writeQuickballEnabled,
  writeQuickballPosition,
} from '../src/remoteTerminal.ts'

function memoryStorage(initial = {}) {
  const values = new Map(Object.entries(initial))
  return {
    getItem(key) {
      return values.get(key) ?? null
    },
    setItem(key, value) {
      values.set(key, String(value))
    },
  }
}

test('quickball is off by default and persists only the device setting', () => {
  const storage = memoryStorage()
  assert.equal(readQuickballEnabled(storage), false)
  writeQuickballEnabled(storage, true)
  assert.equal(storage.getItem(QUICKBALL_ENABLED_KEY), 'true')
  assert.equal(readQuickballEnabled(storage), true)
  writeQuickballEnabled(storage, false)
  assert.equal(readQuickballEnabled(storage), false)
  assert.equal(storage.getItem(REMOTE_PAIRING_KEY), null)
  assert.deepEqual(readQuickballPosition(storage), { edge: 'right', topRatio: 1 })
  writeQuickballPosition(storage, { edge: 'left', topRatio: 0.35 })
  assert.deepEqual(readQuickballPosition(storage), { edge: 'left', topRatio: 0.35 })
  assert.equal(storage.getItem(QUICKBALL_POSITION_KEY), '{"edge":"left","topRatio":0.35}')
})

test('pairing code storage uses a separate session-scoped key', () => {
  const storage = memoryStorage()
  writePairingCode(storage, 'pair-code')
  assert.equal(storage.getItem(REMOTE_PAIRING_KEY), 'pair-code')
  assert.equal(readPairingCode(storage), 'pair-code')
  assert.equal(storage.getItem(QUICKBALL_ENABLED_KEY), null)
})

test('normal cursor keys match xterm keyboard data and application cursor mode', () => {
  const normal = {
    up: '\u001b[A',
    down: '\u001b[B',
    left: '\u001b[D',
    right: '\u001b[C',
    escape: '\u001b',
    'ctrl-c': '\u0003',
    'ctrl-d': '\u0004',
    tab: '\t',
    enter: '\r',
  }
  for (const [key, data] of Object.entries(normal)) {
    assert.equal(quickKeyData(key, false), data, key)
  }
  assert.equal(quickKeyData('up', true), '\u001bOA')
  assert.equal(quickKeyData('down', true), '\u001bOB')
  assert.equal(quickKeyData('left', true), '\u001bOD')
  assert.equal(quickKeyData('right', true), '\u001bOC')
})

test('one quick action enters xterm once and reaches its input event once', () => {
  const inputCalls = []
  const websocketInput = []
  const terminal = {
    modes: { applicationCursorKeysMode: false },
    input(data, wasUserInput) {
      inputCalls.push({ data, wasUserInput })
      websocketInput.push(data)
    },
  }
  sendQuickKey(terminal, 'ctrl-c')
  assert.deepEqual(inputCalls, [{ data: '\u0003', wasUserInput: false }])
  assert.deepEqual(websocketInput, ['\u0003'])
})

test('remote authentication always attaches the selected existing session', () => {
  const first = createRemoteAuthMessage('pair-code', 42)
  const reconnect = createRemoteAuthMessage('pair-code', 42)
  assert.deepEqual(first, reconnect)
  assert.equal(first.sessionId, 42)
  assert.equal(first.clientKind, 'remote')
  assert.equal('cwd' in first, false)
})

test('pairing, dead-session, and control failures map to explicit states', () => {
  assert.equal(remoteMessageEffect({ type: 'auth_failed' }, 42), 'auth-failed')
  assert.equal(remoteMessageEffect({ type: 'session_missing' }, 42), 'session-ended')
  assert.equal(remoteMessageEffect({ type: 'input_rejected' }, 42), 'control-rejected')
  assert.equal(remoteMessageEffect({ type: 'ready', sessionId: 42 }, 42), 'ready')
  assert.equal(remoteMessageEffect({ type: 'ready', sessionId: 43 }, 42), 'session-mismatch')
  assert.equal(remoteCloseState('connected'), 'disconnected')
  assert.equal(remoteCloseState('connecting'), 'disconnected')
  assert.equal(remoteCloseState('ended'), 'ended')
})
