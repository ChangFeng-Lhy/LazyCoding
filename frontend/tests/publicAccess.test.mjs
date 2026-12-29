import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

test('public settings contain only the address and enabled state', () => {
  const source = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8')
  for (const token of [
    '/api/public/access',
    '/api/public/access/challenge',
    'public-address-input',
    'PUBLIC_REMOTE_PORT = 3397',
    '0.0.0.0:3397',
    'isIpv4Literal',
    'https://${address}',
    '标准 443',
    'pairingChallenge',
    'JSON.stringify({ enabled, address })',
    '应用公网设置',
    '/ca.crt',
  ]) {
    assert.ok(source.includes(token), `expected public access UI to include ${token}`)
  }
  for (const removed of [
    'trustedProxyPeers',
    'trustedProxyHops',
    'publicProxyPeersDraft',
    'publicProxyHopsDraft',
    '127.0.0.1:3444',
    'verifyPublicHttpsOrigin',
    'X-Forwarded',
  ]) {
    assert.ok(!source.includes(removed), `expected public access UI to remove ${removed}`)
  }
})

test('public pairing uses a short code, same-origin transport, and downloadable local CA', () => {
  const component = readFileSync(new URL('../src/components/RemoteTerminal.vue', import.meta.url), 'utf8')
  assert.match(component, /fetch\('\/api\/pair\/info'/)
  assert.match(component, /12 位一次性配对码/)
  assert.match(component, /配对码 5 分钟后失效/)
  assert.match(component, /new WebSocket\(`\$\{location\.protocol/)
  assert.match(component, /href="\/ca\.crt" download/)
  assert.doesNotMatch(component, /\?token=/)
})
