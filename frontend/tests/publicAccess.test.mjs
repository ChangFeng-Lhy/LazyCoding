import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { probeRemotePairing } from '../src/remoteTerminal.ts'

test('local settings link to the public terminal and manage its expiring challenge', () => {
  const source = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8')
  for (const token of [
    '/api/public/access',
    'public-address-input',
    'PUBLIC_REMOTE_PORT = 3397',
    'isIpv4Literal',
    'https://${address}',
    '本机主动连接公网服务器',
    '公网远程终端',
    'publicRemoteOrigin}/remote',
    'publicAccessInfo.connected',
    'JSON.stringify({ enabled, address })',
    '应用公网设置',
    'publicAccessInfo.pairingChallenge',
    'publicAccessInfo.challengeExpiresInSeconds',
    '@click="rotatePublicChallenge"',
  ]) {
    assert.ok(source.includes(token), `expected public access UI to include ${token}`)
  }
  assert.match(source, /fetch\('\/api\/public\/access\/challenge', \{\s*method: 'POST',\s*headers: authHeaders\(\)/)
  for (const removed of [
    'public-workbench',
    '__myserver/relay-info',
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

test('public pairing probes the static marker when the computer is offline and recovers on retry', async () => {
  let online = false
  const paths = []
  const request = async path => {
    paths.push(path)
    if (path === '/api/pair/info') {
      return online
        ? Response.json({ endpoint: 'public', codeLength: 12 })
        : new Response(null, { status: 503 })
    }
    assert.equal(path, '/__myserver/relay-info')
    return Response.json({ mode: 'public-remote' })
  }
  assert.deepEqual(await probeRemotePairing(false, request), { endpoint: 'public', offline: true })
  assert.deepEqual(paths, ['/api/pair/info', '/__myserver/relay-info'])
  online = true
  paths.length = 0
  assert.deepEqual(await probeRemotePairing(true, request), { endpoint: 'public', offline: false })
  assert.deepEqual(paths, ['/api/pair/info'])
})

test('LAN pairing uses the PIN metadata without requiring a relay marker', async () => {
  const request = async path => {
    assert.equal(path, '/api/pair/info')
    return Response.json({ endpoint: 'lan', codeLength: 5 })
  }
  assert.deepEqual(await probeRemotePairing(false, request), { endpoint: 'lan', offline: false })
  assert.deepEqual(await probeRemotePairing(false, async () => new Response(null, { status: 404 })), {
    endpoint: 'lan', offline: false,
  })
})

test('remote pairing exposes recovery UI and offers the LAN CA only on LAN', () => {
  const component = readFileSync(new URL('../src/components/RemoteTerminal.vue', import.meta.url), 'utf8')
  assert.match(component, /12 位一次性配对码/)
  assert.match(component, /配对码 5 分钟后失效/)
  assert.match(component, /本机电脑未连接/)
  assert.match(component, /class="remote-pair-retry"[^>]+@click="loadPairingInfo"/)
  assert.match(component, /showLocalCaNote = computed\(\(\) => isLanPairing\.value && secureTransport/)
  assert.match(component, /new WebSocket\(`\$\{location\.protocol/)
  assert.match(component, /href="\/ca\.crt" download/)
  assert.doesNotMatch(component, /\?token=/)
})
