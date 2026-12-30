import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import {
  applyRemoteSessionLabel,
  DEVICE_KIND_LABELS,
  PIN_LENGTH,
  PUBLIC_CHALLENGE_LENGTH,
  QUICKBALL_ENABLED_KEY,
  QUICKBALL_POSITION_KEY,
  SESSION_TOKEN_KEY,
  clearSessionToken,
  createRemoteAuthMessage,
  createRemoteCreateMessage,
  detectDeviceKind,
  deviceKindLabel,
  fitRemoteTerminalSize,
  parseTerminalSize,
  quickKeyData,
  readQuickballEnabled,
  readQuickballPosition,
  readSessionToken,
  remoteCloseState,
  remoteMessageEffect,
  remoteProjectsFromSessions,
  remoteSessionProjectPath,
  sanitizePinInput,
  sanitizePairingCodeInput,
  sendQuickKey,
  shouldUseRemoteDrawer,
  writeQuickballEnabled,
  writeQuickballPosition,
  writeSessionToken,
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
    removeItem(key) {
      values.delete(key)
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
  assert.equal(storage.getItem(SESSION_TOKEN_KEY), null)
  assert.deepEqual(readQuickballPosition(storage), { edge: 'right', topRatio: 1 })
  writeQuickballPosition(storage, { edge: 'left', topRatio: 0.35 })
  assert.deepEqual(readQuickballPosition(storage), { edge: 'left', topRatio: 0.35 })
  assert.equal(storage.getItem(QUICKBALL_POSITION_KEY), '{"edge":"left","topRatio":0.35}')
})

test('session token storage is separate from device preferences and can be cleared', () => {
  const storage = memoryStorage()
  writeSessionToken(storage, 'session-token')
  assert.equal(storage.getItem(SESSION_TOKEN_KEY), 'session-token')
  assert.equal(readSessionToken(storage), 'session-token')
  assert.equal(storage.getItem(QUICKBALL_ENABLED_KEY), null)
  clearSessionToken(storage)
  assert.equal(readSessionToken(storage), '')
})

test('PIN input keeps at most five digits and ignores separators', () => {
  assert.equal(PIN_LENGTH, 5)
  assert.equal(sanitizePinInput(' 04-217 99'), '04217')
  assert.equal(sanitizePinInput('abc'), '')
})

test('public pairing input accepts twelve digits without changing the LAN PIN limit', () => {
  assert.equal(PUBLIC_CHALLENGE_LENGTH, 12)
  assert.equal(sanitizePairingCodeInput('12 34-5678 9012', PUBLIC_CHALLENGE_LENGTH), '123456789012')
  assert.equal(sanitizePairingCodeInput('12345678901299', PUBLIC_CHALLENGE_LENGTH), '123456789012')
  assert.equal(sanitizePinInput('123456789012'), '12345')

  const component = readFileSync(new URL('../src/components/RemoteTerminal.vue', import.meta.url), 'utf8')
  assert.match(component, /probeRemotePairing\(isPublicPairing\.value\)/)
  assert.match(component, /JSON\.stringify\(isPublicPairing\.value \? \{ code: submittedPin \} : \{ pin: submittedPin \}\)/)
  assert.match(component, /:maxlength="pairingCodeLength"/)
  assert.match(component, /writeSessionToken\(sessionStorage, body\.token\)/)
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

test('device detection groups clients into phone, tablet, and computer', () => {
  assert.equal(detectDeviceKind({
    userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Mobile/15E148',
    maxTouchPoints: 5,
  }), 'phone')
  assert.equal(detectDeviceKind({
    userAgent: 'Mozilla/5.0 (Linux; Android 14; Pixel 9) AppleWebKit/537.36 Mobile Safari/537.36',
    userAgentData: { mobile: true, platform: 'Android' },
    maxTouchPoints: 5,
  }), 'phone')
  assert.equal(detectDeviceKind({
    userAgent: 'Mozilla/5.0 (Linux; Android 14; SM-X700) AppleWebKit/537.36 Safari/537.36',
    userAgentData: { mobile: false, platform: 'Android' },
    maxTouchPoints: 5,
  }), 'tablet')
  assert.equal(detectDeviceKind({
    userAgent: 'Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X) AppleWebKit/605.1.15',
    maxTouchPoints: 5,
  }), 'tablet')
  assert.equal(detectDeviceKind({
    userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15',
    platform: 'MacIntel',
    maxTouchPoints: 5,
  }), 'tablet')
  assert.equal(detectDeviceKind({
    userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36',
    userAgentData: { mobile: false, platform: 'Windows' },
    maxTouchPoints: 10,
  }), 'computer')
  assert.equal(detectDeviceKind({
    userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36',
    userAgentData: { mobile: true, platform: 'Android' },
  }), 'phone')
  assert.deepEqual(DEVICE_KIND_LABELS, { phone: '手机', tablet: '平板', computer: '电脑' })
  assert.equal(deviceKindLabel('phone'), '手机')
  assert.equal(deviceKindLabel('tablet'), '平板')
  assert.equal(deviceKindLabel('computer'), '电脑')
})

test('remote authentication attaches a selected session or creates in an allowed project', () => {
  const first = createRemoteAuthMessage('session-token', 42, 'phone')
  const reconnect = createRemoteAuthMessage('session-token', 42, 'phone')
  assert.deepEqual(first, reconnect)
  assert.equal(first.token, 'session-token')
  assert.equal(first.sessionId, 42)
  assert.equal(first.deviceKind, 'phone')
  assert.equal(createRemoteAuthMessage('session-token', 42).deviceKind, 'computer')
  assert.equal('clientKind' in first, false)
  assert.equal('cwd' in first, false)

  const created = createRemoteCreateMessage('session-token', '/home/me/project', 'create-1', 'tablet')
  assert.deepEqual(created, {
    type: 'auth',
    token: 'session-token',
    cwd: '/home/me/project',
    createRequestId: 'create-1',
    deviceKind: 'tablet',
  })
  assert.equal('sessionId' in created, false)
})

test('pairing, dead-session, and control failures map to explicit states', () => {
  assert.equal(remoteMessageEffect({ type: 'auth_failed' }, 42), 'auth-failed')
  assert.equal(remoteMessageEffect({ type: 'lan_disabled' }, 42), 'lan-disabled')
  assert.equal(remoteMessageEffect({ type: 'session_missing' }, 42), 'session-ended')
  assert.equal(remoteMessageEffect({ type: 'input_rejected' }, 42), 'rejected')
  assert.equal(remoteMessageEffect({ type: 'ready', sessionId: 42 }, 42), 'ready')
  assert.equal(remoteMessageEffect({ type: 'ready', sessionId: 77 }, null), 'ready')
  assert.equal(remoteMessageEffect({ type: 'ready', sessionId: 43 }, 42), 'session-mismatch')
  assert.equal(remoteCloseState('connected'), 'disconnected')
  assert.equal(remoteCloseState('connecting'), 'disconnected')
  assert.equal(remoteCloseState('ended'), 'ended')
})

test('remote terminal display never exceeds the fitted mobile viewport', () => {
  assert.deepEqual(
    fitRemoteTerminalSize({ cols: 38, rows: 31 }, { cols: 140, rows: 35 }),
    { cols: 38, rows: 31 },
  )
  assert.deepEqual(
    fitRemoteTerminalSize({ cols: 38, rows: 31 }, { cols: 30, rows: 20 }),
    { cols: 30, rows: 20 },
  )
  assert.deepEqual(fitRemoteTerminalSize({ cols: 38, rows: 31 }, null), { cols: 38, rows: 31 })
  assert.equal(fitRemoteTerminalSize(null, { cols: 140, rows: 35 }), null)
})

test('shared terminal sizes are parsed and clamped before use', () => {
  assert.deepEqual(parseTerminalSize({ cols: 48, rows: 24 }), { cols: 48, rows: 24 })
  assert.deepEqual(parseTerminalSize({ cols: 999, rows: 0 }), { cols: 500, rows: 1 })
  assert.equal(parseTerminalSize({ cols: 'foo', rows: 24 }), null)
  assert.equal(parseTerminalSize(null), null)
  assert.equal(parseTerminalSize('48x24'), null)
})

test('remote sessions group under project folders with a legacy directory fallback', () => {
  const sessions = [
    { id: 1, label: '终端 #1', directory: 'myserver', projectPath: '/home/me/myserver', status: 'online' },
    { id: 2, label: '终端 #2', directory: 'myserver', projectPath: '/home/me/myserver', status: 'online' },
    { id: 3, label: '终端 #3', directory: 'legacy', status: 'online' },
  ]
  assert.equal(remoteSessionProjectPath(sessions[0]), '/home/me/myserver')
  assert.equal(remoteSessionProjectPath(sessions[2]), 'legacy')
  assert.deepEqual(remoteProjectsFromSessions(sessions), [
    { path: '/home/me/myserver', name: 'myserver', active: true },
    { path: 'legacy', name: 'legacy', active: false },
  ])
})

test('session label updates replace only the matching remote terminal', () => {
  const sessions = [
    { id: 7, label: '终端 #7', directory: 'myserver', projectPath: '/home/me/myserver', status: 'online' },
    { id: 8, label: '终端 #8', directory: 'myserver', projectPath: '/home/me/myserver', status: 'online' },
  ]
  const updated = applyRemoteSessionLabel(sessions, 7, 'Codex 任务')
  assert.equal(updated[0].label, 'Codex 任务')
  assert.equal(updated[1], sessions[1])
  assert.equal(applyRemoteSessionLabel(updated, 7, '  '), updated)
  assert.equal(applyRemoteSessionLabel(updated, 7, 'Codex 任务'), updated)
})

test('remote view keeps the bottom status strip out of the keyboard layout', () => {
  const component = readFileSync(new URL('../src/components/RemoteTerminal.vue', import.meta.url), 'utf8')
  const remoteStyles = readFileSync(new URL('../src/styles/_remote.scss', import.meta.url), 'utf8')
  const portraitStyles = readFileSync(new URL('../src/styles/_remote_portrait.scss', import.meta.url), 'utf8')
  const html = readFileSync(new URL('../index.html', import.meta.url), 'utf8')

  assert.doesNotMatch(component, /class="remote-status"/)
  assert.doesNotMatch(remoteStyles, /\.remote-status\b/)
  assert.doesNotMatch(portraitStyles, /\.remote-status\b/)
  assert.match(component, /role="status"/)
  assert.match(component, /class="remote-notice"/)
  assert.match(remoteStyles, /grid-template-rows: auto auto minmax\(0, 1fr\);/)
  assert.match(remoteStyles, /\.remote-shell\.keyboard-open/)
  assert.match(html, /interactive-widget=resizes-visual/)
})

test('phone portrait and tablet use the left drawer while other landscape layouts keep the picker bars', () => {
  assert.equal(shouldUseRemoteDrawer(true, 'phone'), true)
  assert.equal(shouldUseRemoteDrawer(true, 'tablet'), true)
  assert.equal(shouldUseRemoteDrawer(false, 'tablet'), true)
  assert.equal(shouldUseRemoteDrawer(false, 'phone'), false)
  assert.equal(shouldUseRemoteDrawer(false, 'computer'), false)

  const component = readFileSync(new URL('../src/components/RemoteTerminal.vue', import.meta.url), 'utf8')
  const remoteStyles = readFileSync(new URL('../src/styles/_remote.scss', import.meta.url), 'utf8')
  const portraitStyles = readFileSync(new URL('../src/styles/_remote_portrait.scss', import.meta.url), 'utf8')

  assert.match(component, /id="remote-navigation-drawer"/)
  assert.match(component, /class="remote-drawer-trigger"/)
  assert.match(component, /const usesLeftDrawer = computed\(\(\) => shouldUseRemoteDrawer\(isPortrait\.value, deviceKind\)\)/)
  assert.match(component, /v-if="pairingState === 'paired' && !usesLeftDrawer" class="remote-project-picker"/)
  assert.match(component, /v-else-if="!usesLeftDrawer" class="remote-session-picker"/)
  assert.match(component, /id="remote-drawer-terminal-tab"/)
  assert.match(component, /id="remote-drawer-git-tab"/)
  assert.match(component, /const drawerView = ref<RemoteDrawerView>\('terminal'\)/)
  assert.match(component, /<RemoteSourceControl/)
  assert.doesNotMatch(component, /remote-https-badge/)
  assert.doesNotMatch(remoteStyles, /\.remote-shell\s*\{[^}]*padding-top:/s)
  assert.match(remoteStyles, /\.remote-header\s*\{[^}]*padding-top: 0;/s)
  assert.doesNotMatch(portraitStyles, /env\(safe-area-inset-top\)/)
  assert.match(portraitStyles, /\.remote-shell\.remote-portrait \.remote-header\s*\{[^}]*margin-top: 8px;/s)
  assert.match(portraitStyles, /\.remote-shell\.remote-portrait \.remote-header\s*\{[^}]*padding: 0 0 0;/s)
  assert.match(portraitStyles, /\.remote-drawer-layer\s*\{/)
})

test('portrait terminal stays measurable while unpaired to avoid xterm wide letter spacing', () => {
  const portraitStyles = readFileSync(new URL('../src/styles/_remote_portrait.scss', import.meta.url), 'utf8')

  assert.match(
    portraitStyles,
    /\.remote-shell\.remote-portrait\.is-unpaired \.remote-terminal-frame\s*\{[^}]*visibility: hidden;/s,
  )
  assert.doesNotMatch(
    portraitStyles,
    /\.remote-shell\.remote-portrait\.is-unpaired \.remote-terminal-frame[^{]*\{[^}]*display: none;/s,
  )
})
