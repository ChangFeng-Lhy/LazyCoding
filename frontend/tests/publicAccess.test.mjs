import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

test('local settings configure an independent loopback-only public endpoint', () => {
  const source = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8')
  for (const token of [
    '/api/public/access',
    '/api/public/access/challenge',
    'public-origin-input',
    'public-proxy-peers',
    'public-proxy-hops',
    'pairingChallenge',
    'trustedProxyPeers',
    'trustedProxyHops',
    '127.0.0.1:3444',
    '应用公网设置',
    'verifyPublicHttpsOrigin',
    "mode: 'no-cors'",
    "credentials: 'omit'",
  ]) {
    assert.ok(source.includes(token), `expected public access UI to include ${token}`)
  }
})

test('public pairing uses a short code and renders the same-origin remote page', () => {
  const component = readFileSync(new URL('../src/components/RemoteTerminal.vue', import.meta.url), 'utf8')
  assert.match(component, /fetch\('\/api\/pair\/info'/)
  assert.match(component, /12 位一次性配对码/)
  assert.match(component, /配对码 5 分钟后失效/)
  assert.match(component, /new WebSocket\(`\$\{location\.protocol/)
  assert.doesNotMatch(component, /\?token=/)
})
