import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

test('public settings describe the active local workbench relay without pairing challenges', () => {
  const source = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8')
  for (const token of [
    '/api/public/access',
    'public-address-input',
    'PUBLIC_REMOTE_PORT = 3397',
    'isIpv4Literal',
    'https://${address}',
    '公网服务器只提供正常本地工作台页面和转发',
    '本机主动连接公网服务器',
    '公网工作台',
    'publicAccessInfo.connected',
    'JSON.stringify({ enabled, address })',
    '应用公网设置',
    '/__myserver/relay-info',
  ]) {
    assert.ok(source.includes(token), `expected public access UI to include ${token}`)
  }
  for (const removed of [
    'pairingChallenge',
    'rotatePublicChallenge',
    '/api/public/access/challenge',
    'publicRemoteOrigin}/remote',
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
