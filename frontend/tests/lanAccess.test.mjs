import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import {
  copyText,
  normalizeConnectedDevices,
  normalizeLanAddresses,
  visibleConnectedDevices,
} from '../src/lanAccess.ts'

test('LAN addresses keep only reachable HTTP(S) URLs and remove duplicates', () => {
  assert.deepEqual(normalizeLanAddresses([
    { interface: 'en0', url: 'https://192.168.1.8:3443/remote' },
    { interface: 'en0 duplicate', url: 'https://192.168.1.8:3443/remote' },
    { interface: 'ipv6', url: 'https://[fd00::8]:3443/remote' },
    { interface: 'public', url: 'https://203.0.113.8:3443/remote' },
    { interface: 'loopback', url: 'http://127.0.0.1:3443/remote' },
    { interface: 'bad', url: 'javascript:alert(1)' },
    null,
  ]), [{ interface: 'en0', url: 'https://192.168.1.8:3443/remote' }])
})

test('connected LAN devices use known device labels and collapse duplicate addresses', () => {
  const devices = normalizeConnectedDevices([
    { kind: 'phone', address: '192.168.1.20' },
    { kind: 'phone', address: 'fd00::20' },
    { kind: 'phone', address: '192.168.1.20' },
    { kind: 'tablet', address: '192.168.1.21' },
    { kind: 'other', address: '192.168.1.22' },
    { kind: 'phone', address: '' },
  ])
  assert.deepEqual(devices, [
    { kind: 'phone', label: '手机', address: '192.168.1.20' },
    { kind: 'tablet', label: '平板', address: '192.168.1.21' },
    { kind: 'computer', label: '电脑', address: '192.168.1.22' },
  ])
  const summary = visibleConnectedDevices(devices, 2)
  assert.equal(summary.visible.length, 2)
  assert.equal(summary.hidden, 1)
})

test('settings uses an accordion entry and in-modal LAN share view', () => {
  const source = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8')
  for (const token of [
    'lan-access-row',
    'lan-disclosure',
    'lan-connected-devices',
    'lan-show-qr-button',
    'settings-subview-header',
    'settings-back-button',
    'lan-link-row',
    'lan-copy-button',
    'lan-qr-row',
    'remoteQrDataUrl',
    'copyRemoteUrl',
  ]) {
    assert.match(source, new RegExp(token), token)
  }
})

test('copy falls back to the selection command and reports clipboard API failure', async () => {
  const calls = []
  const target = {
    activeElement: null,
    body: { appendChild() {} },
    createElement() {
      return {
        value: '',
        style: {},
        setAttribute() {},
        focus() {},
        select() { calls.push('select') },
        remove() {},
      }
    },
    execCommand(command) {
      calls.push(command)
      return true
    },
  }
  const clipboard = { writeText: async () => { throw new Error('denied') } }
  assert.equal(await copyText('https://192.168.1.8:3443/remote', target, clipboard), true)
  assert.deepEqual(calls, ['select', 'copy'])
})
