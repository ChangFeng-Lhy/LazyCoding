import { spawn } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const workspace = '/home/lihy/code/rust/myserver'
const localPort = 3101
const lanPort = 3444
const debugPort = 9334
const projectPath = workspace
const configDir = await mkdtemp(join(tmpdir(), 'myserver-proto-config-'))
const profileDir = await mkdtemp(join(tmpdir(), 'myserver-proto-chrome-'))
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))
let server
let chrome

function waitForServer(proc) {
  return new Promise((resolve, reject) => {
    let buffer = ''
    const timer = setTimeout(() => reject(new Error('server startup timeout\n' + buffer)), 10000)
    proc.stdout.setEncoding('utf8')
    proc.stderr.setEncoding('utf8')
    proc.stdout.on('data', chunk => {
      buffer += chunk
      const match = buffer.match(/配对 PIN：(\d{5})/)
      if (match) { clearTimeout(timer); resolve(match[1]) }
    })
    proc.stderr.on('data', chunk => { buffer += chunk })
    proc.on('exit', code => { clearTimeout(timer); reject(new Error(`server exited ${code}\n${buffer}`)) })
  })
}

async function waitHttp(url, timeout = 10000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    try {
      const res = await fetch(url)
      if (res.ok || res.status === 404) return
    } catch {}
    await sleep(100)
  }
  throw new Error(`timeout waiting ${url}`)
}

class CDP {
  constructor(wsUrl) {
    this.wsUrl = wsUrl
    this.id = 0
    this.pending = new Map()
    this.events = []
    this.ws = new WebSocket(wsUrl)
  }
  async connect() {
    await new Promise((resolve, reject) => {
      this.ws.addEventListener('open', resolve, { once: true })
      this.ws.addEventListener('error', reject, { once: true })
    })
    this.ws.addEventListener('message', event => {
      const message = JSON.parse(event.data)
      if (message.id) {
        const pending = this.pending.get(message.id)
        if (!pending) return
        this.pending.delete(message.id)
        if (message.error) pending.reject(new Error(JSON.stringify(message.error)))
        else pending.resolve(message.result)
      } else {
        message.receivedAt = Date.now()
        this.events.push(message)
      }
    })
  }
  send(method, params = {}) {
    const id = ++this.id
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject })
      this.ws.send(JSON.stringify({ id, method, params }))
    })
  }
  close() { this.ws.close() }
}

async function newPage(url, initScript) {
  const res = await fetch(`http://127.0.0.1:${debugPort}/json/new`, { method: 'PUT' })
  const target = await res.json()
  const cdp = new CDP(target.webSocketDebuggerUrl)
  await cdp.connect()
  await Promise.all([cdp.send('Page.enable'), cdp.send('Runtime.enable'), cdp.send('Network.enable')])
  if (initScript) await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: initScript })
  const page = { target, cdp }
  await cdp.send('Page.navigate', { url })
  await waitFor(page, `location.href === ${JSON.stringify(url)} && document.readyState === 'complete'`)
  return page
}

async function evaluate(page, expression) {
  const result = await page.cdp.send('Runtime.evaluate', {
    expression, awaitPromise: true, returnByValue: true, userGesture: true,
  })
  if (result.exceptionDetails) {
    throw new Error(result.exceptionDetails.text + '\n' + JSON.stringify(result.exceptionDetails.exception))
  }
  return result.result.value
}

async function waitFor(page, expression, timeout = 10000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    const value = await evaluate(page, expression).catch(() => false)
    if (value) return value
    await sleep(20)
  }
  throw new Error(`timeout: ${expression}`)
}

async function remoteCreate(remote, requestId) {
  return evaluate(remote, `new Promise((resolve, reject) => {
    const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/ws')
    ws.binaryType = 'arraybuffer'
    ws.onopen = () => {
      const sentAt = Date.now()
      window.__lastCreateSentAt = sentAt
      ws.send(JSON.stringify({
        type: 'auth', token: window.__remoteToken,
        cwd: ${JSON.stringify(projectPath)}, createRequestId: ${JSON.stringify(requestId)}, deviceKind: 'phone',
      }))
    }
    ws.onmessage = event => {
      if (typeof event.data !== 'string') return
      const message = JSON.parse(event.data)
      if (message.type === 'ready') {
        window.__lastRemoteWs = ws
        resolve({ sessionId: message.sessionId, sentAt: window.__lastCreateSentAt, readyAt: Date.now() })
      }
    }
    ws.onerror = () => reject(new Error('remote ws error'))
  })`)
}

async function reconcileAll(local, ids = []) {
  await evaluate(local, `(async () => {
    const snapshot = await fetch('/api/remote/sessions', {
      headers: { Authorization: 'Bearer ' + window.__localToken },
    }).then(r => r.json())
    for (const session of [...snapshot.sessions, ...${JSON.stringify(ids)}.map(id => ({ id }))]) {
      await fetch('/api/local/sessions/end', {
        method: 'POST',
        headers: { Authorization: 'Bearer ' + window.__localToken, 'Content-Type': 'application/json' },
        body: JSON.stringify({ sessionId: session.id }),
      })
    }
  })()`)
}

try {
  server = spawn(join(workspace, 'target/debug/myserver'), [
    '--http', '--listen', `127.0.0.1:${localPort}`, '--web-root', join(workspace, 'frontend/dist'),
  ], {
    cwd: workspace,
    env: { ...process.env, MYSERVER_CONFIG_DIR: configDir, MYSERVER_LAN_PORT: String(lanPort) },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  const pin = await waitForServer(server)
  await waitHttp(`http://127.0.0.1:${localPort}/`)

  chrome = spawn('/home/lihy/.local/bin/chromium', [
    '--headless=new', '--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage',
    `--remote-debugging-port=${debugPort}`, `--user-data-dir=${profileDir}`, 'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe'] })
  await waitHttp(`http://127.0.0.1:${debugPort}/json/version`)

  const local = await newPage(`http://127.0.0.1:${localPort}/`, `(() => {
    if (location.origin !== ${JSON.stringify(`http://127.0.0.1:${localPort}`)} || location.pathname !== '/') return
    if (sessionStorage.getItem('__proto_seeded')) return
    sessionStorage.setItem('__proto_seeded', '1')
    localStorage.setItem('myserver.projects', JSON.stringify([{ path: ${JSON.stringify(projectPath)}, name: 'myserver', terms: [] }]))
    localStorage.setItem('myserver.active-path', ${JSON.stringify(projectPath)})
  })()`)
  await waitFor(local, `!!document.querySelector('.local-state')`)
  const localToken = await evaluate(local, `fetch('/api/local/session', { method: 'POST' }).then(r => r.json()).then(x => x.token)`)
  await evaluate(local, `(async () => {
    window.__localToken = ${JSON.stringify(localToken)}
    const sessionToken = sessionStorage.getItem('myserver.session-token') || window.__localToken
    await fetch('/api/local/projects', {
      method: 'POST',
      headers: { Authorization: 'Bearer ' + sessionToken, 'Content-Type': 'application/json' },
      body: JSON.stringify({ projects: [{ path: ${JSON.stringify(projectPath)} }], activePath: ${JSON.stringify(projectPath)} }),
    })
    const response = await fetch('/api/remote/settings', {
      method: 'PUT',
      headers: { Authorization: 'Bearer ' + sessionToken, 'Content-Type': 'application/json' },
      body: JSON.stringify({ enabled: true }),
    })
    window.__lan = await response.json()
  })()`)
  await waitHttp(`http://127.0.0.1:${lanPort}/remote`)

  const remote = await newPage(`http://127.0.0.1:${lanPort}/remote`)
  await evaluate(remote, `(async () => {
    const response = await fetch('/api/pair', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ pin: ${JSON.stringify(pin)} }),
    })
    const body = await response.json()
    window.__remoteToken = body.token
    return body.token
  })()`)

  const results = {}

  // Add helper DOM target for visible-state timestamps.
  await evaluate(local, `(() => {
    const node = document.createElement('pre')
    node.id = 'proto-visible'
    node.hidden = true
    document.body.appendChild(node)
    window.__actionHelpers = {
      async rename(id, label) {
        window.__renameSentAt = Date.now()
        const response = await fetch('/api/local/sessions/name', {
          method: 'POST', headers: { Authorization: 'Bearer ' + window.__localToken, 'Content-Type': 'application/json' },
          body: JSON.stringify({ sessionId: id, label }),
        })
        return { sentAt: window.__renameSentAt, status: response.status, body: await response.json() }
      },
      async end(id) {
        window.__endSentAt = Date.now()
        const response = await fetch('/api/local/sessions/end', {
          method: 'POST', headers: { Authorization: 'Bearer ' + window.__localToken, 'Content-Type': 'application/json' },
          body: JSON.stringify({ sessionId: id }),
        })
        return { sentAt: window.__endSentAt, status: response.status, body: await response.json() }
      },
      apiSnapshot() {
        return fetch('/api/remote/sessions', { headers: { Authorization: 'Bearer ' + window.__localToken } }).then(r => r.json())
      },
    }
  })()`)

  // Strategy 1: 1-second polling only.
  await evaluate(local, `(async () => {
    const state = window.__poll = { kind: 'polling', sessions: new Map(), seenAt: {}, labelSeenAt: {}, removedSeenAt: {}, polls: 0, timer: undefined, enabled: true }
    const render = () => {
      const list = Array.from(state.sessions.values()).sort((a,b) => a.id-b.id)
      document.querySelector('#proto-visible').textContent = JSON.stringify(list)
      const now = Date.now()
      for (const session of list) {
        if (!(session.id in state.seenAt)) state.seenAt[session.id] = now
        const marker = session.id + ':' + session.label
        if (!(marker in state.labelSeenAt)) state.labelSeenAt[marker] = now
      }
    }
    state.refresh = async () => {
      if (!state.enabled) return
      const snapshot = await window.__actionHelpers.apiSnapshot()
      const next = new Map(snapshot.sessions.map(session => [session.id, session]))
      for (const id of state.sessions.keys()) if (!next.has(id) && !(id in state.removedSeenAt)) state.removedSeenAt[id] = Date.now()
      state.sessions = next
      state.revision = snapshot.revision
      state.polls += 1
      render()
    }
    await state.refresh()
    state.timer = setInterval(() => void state.refresh(), 1000)
  })()`)

  const polling = []
  for (let i = 0; i < 4; i += 1) {
    const created = await remoteCreate(remote, `poll-create-${i}`)
    await waitFor(local, `window.__poll.seenAt[${created.sessionId}] !== undefined`, 3000)
    const createdAt = await evaluate(local, `window.__poll.seenAt[${created.sessionId}]`)
    const renamed = await evaluate(local, `window.__actionHelpers.rename(${created.sessionId}, ${JSON.stringify(`轮询改名 ${i}`)})`)
    await waitFor(local, `window.__poll.labelSeenAt[${JSON.stringify(`${created.sessionId}:轮询改名 ${i}`)}] !== undefined`, 3000)
    const renamedAt = await evaluate(local, `window.__poll.labelSeenAt[${JSON.stringify(`${created.sessionId}:轮询改名 ${i}`)}]`)
    const ended = await evaluate(local, `window.__actionHelpers.end(${created.sessionId})`)
    await waitFor(local, `window.__poll.removedSeenAt[${created.sessionId}] !== undefined`, 3000)
    const endedAt = await evaluate(local, `window.__poll.removedSeenAt[${created.sessionId}]`)
    polling.push({ id: created.sessionId, createMs: createdAt - created.sentAt, renameMs: renamedAt - renamed.sentAt, endMs: endedAt - ended.sentAt })
  }
  await evaluate(local, `(() => { const p = window.__poll; p.enabled = false; clearInterval(p.timer); return true })()`)
  const pollOffline = await remoteCreate(remote, 'poll-reconnect')
  const pollReconnectAt = await evaluate(local, `(() => {
    const p = window.__poll
    p.reconnectAt = Date.now()
    p.enabled = true
    p.timer = setInterval(() => void p.refresh(), 1000)
    return p.reconnectAt
  })()`)
  await waitFor(local, `window.__poll.seenAt[${pollOffline.sessionId}] !== undefined`, 3000)
  const pollVisibleAfterReconnect = await evaluate(local, `window.__poll.seenAt[${pollOffline.sessionId}]`)
  await reconcileAll(local, [pollOffline.sessionId])
  results.polling = {
    intervalMs: 1000,
    samples: polling,
    average: {
      createMs: polling.reduce((sum, x) => sum + x.createMs, 0) / polling.length,
      renameMs: polling.reduce((sum, x) => sum + x.renameMs, 0) / polling.length,
      endMs: polling.reduce((sum, x) => sum + x.endMs, 0) / polling.length,
    },
    reconnectConvergenceMs: pollVisibleAfterReconnect - pollReconnectAt,
    duplicateHandling: 'snapshot keyed by server session id',
    correctnessUnderDropDuplicateReorder: 'event loss is irrelevant; convergence is bounded by poll interval',
    approximateClientLoc: 28,
  }

  // Strategy 2: lifecycle broadcast without revisions; initial snapshot + snapshot only on explicit reconnect.
  await evaluate(local, `(async () => {
    const state = window.__broadcast = {
      kind: 'broadcast-only', sessions: new Map(), seenAt: {}, labelSeenAt: {}, removedSeenAt: {},
      lastUpsert: undefined, lastRemoved: undefined, dropNextUpsert: false, ws: undefined,
    }
    const render = () => {
      const list = Array.from(state.sessions.values()).sort((a,b) => a.id-b.id)
      document.querySelector('#proto-visible').textContent = JSON.stringify(list)
      const now = Date.now()
      for (const session of list) {
        if (!(session.id in state.seenAt)) state.seenAt[session.id] = now
        const marker = session.id + ':' + session.label
        if (!(marker in state.labelSeenAt)) state.labelSeenAt[marker] = now
      }
    }
    state.apply = message => {
      if (message.type === 'session_upsert') {
        state.lastUpsert = message
        if (state.dropNextUpsert) { state.dropNextUpsert = false; return }
        state.sessions.set(message.session.id, { ...message.session })
        render()
      } else if (message.type === 'session_removed') {
        state.lastRemoved = message
        state.sessions.delete(message.sessionId)
        if (!(message.sessionId in state.removedSeenAt)) state.removedSeenAt[message.sessionId] = Date.now()
        render()
      }
    }
    state.open = async () => {
      await state.apiRefresh()
      await new Promise((resolve, reject) => {
        const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/ws/events')
        state.ws = ws
        ws.onopen = () => { ws.send(JSON.stringify({ type: 'auth', token: window.__localToken })); resolve() }
        ws.onmessage = event => {
          if (typeof event.data !== 'string') return
          const message = JSON.parse(event.data)
          // This candidate intentionally ignores session_snapshot and revision/tombstones.
          if (message.type === 'session_upsert' || message.type === 'session_removed') state.apply(message)
        }
        ws.onerror = reject
      })
    }
    state.apiRefresh = async () => {
      const snapshot = await window.__actionHelpers.apiSnapshot()
      state.sessions = new Map(snapshot.sessions.map(session => [session.id, session]))
      render()
    }
    state.reconnect = async () => {
      state.ws?.close()
      await state.open()
    }
    await state.open()
  })()`)

  const broadcast = []
  for (let i = 0; i < 4; i += 1) {
    const created = await remoteCreate(remote, `broadcast-create-${i}`)
    await waitFor(local, `window.__broadcast.seenAt[${created.sessionId}] !== undefined`, 3000)
    const createdAt = await evaluate(local, `window.__broadcast.seenAt[${created.sessionId}]`)
    const renamed = await evaluate(local, `window.__actionHelpers.rename(${created.sessionId}, ${JSON.stringify(`广播改名 ${i}`)})`)
    await waitFor(local, `window.__broadcast.labelSeenAt[${JSON.stringify(`${created.sessionId}:广播改名 ${i}`)}] !== undefined`, 3000)
    const renamedAt = await evaluate(local, `window.__broadcast.labelSeenAt[${JSON.stringify(`${created.sessionId}:广播改名 ${i}`)}]`)
    const ended = await evaluate(local, `window.__actionHelpers.end(${created.sessionId})`)
    await waitFor(local, `window.__broadcast.removedSeenAt[${created.sessionId}] !== undefined`, 3000)
    const endedAt = await evaluate(local, `window.__broadcast.removedSeenAt[${created.sessionId}]`)
    broadcast.push({ id: created.sessionId, createMs: createdAt - created.sentAt, renameMs: renamedAt - renamed.sentAt, endMs: endedAt - ended.sentAt })
  }

  // Fault 1: replay an old create-upsert after its remove (models duplicate/out-of-order delivery).
  const ghostId = broadcast[0].id
  const oldCreate = await evaluate(local, `(() => {
    const state = window.__broadcast
    // Recreate and capture a real create upsert whose remove is already known, then replay it after remove.
    return { armed: true }
  })()`)
  const dupCreate = await remoteCreate(remote, 'broadcast-ghost')
  await waitFor(local, `window.__broadcast.seenAt[${dupCreate.sessionId}] !== undefined`, 3000)
  const duplicateMessage = await evaluate(local, `window.__broadcast.lastUpsert`)
  await evaluate(local, `window.__actionHelpers.end(${dupCreate.sessionId})`)
  await waitFor(local, `window.__broadcast.removedSeenAt[${dupCreate.sessionId}] !== undefined`, 3000)
  const afterRemove = await evaluate(local, `window.__broadcast.sessions.has(${dupCreate.sessionId})`)
  await evaluate(local, `(msg => window.__broadcast.apply(msg))(${JSON.stringify(duplicateMessage)})`)
  const ghostResurrected = await evaluate(local, `window.__broadcast.sessions.has(${dupCreate.sessionId})`)
  await reconcileAll(local, [dupCreate.sessionId])

  // Fault 2: drop one real upsert, then observe divergence until explicit reconnect.
  await evaluate(local, `window.__broadcast.dropNextUpsert = true`)
  const dropped = await remoteCreate(remote, 'broadcast-drop')
  await sleep(500)
  const droppedMissing = await evaluate(local, `!window.__broadcast.sessions.has(${dropped.sessionId})`)
  const broadcastReconnectStart = Date.now()
  await evaluate(local, `window.__broadcast.reconnect()`)
  await waitFor(local, `window.__broadcast.sessions.has(${dropped.sessionId})`, 3000)
  const reconnectVisibleAt = await evaluate(local, `window.__broadcast.seenAt[${dropped.sessionId}]`)
  await reconcileAll(local, [dropped.sessionId])

  results.broadcastOnly = {
    samples: broadcast,
    average: {
      createMs: broadcast.reduce((sum, x) => sum + x.createMs, 0) / broadcast.length,
      renameMs: broadcast.reduce((sum, x) => sum + x.renameMs, 0) / broadcast.length,
      endMs: broadcast.reduce((sum, x) => sum + x.endMs, 0) / broadcast.length,
    },
    reconnectConvergenceMs: reconnectVisibleAt - broadcastReconnectStart,
    duplicateAfterRemove: { presentAfterRemove: afterRemove, resurrectedAsGhost: ghostResurrected },
    droppedEvent: { missingBeforeReconnect: droppedMissing, repairedOnReconnect: true },
    correctnessUnderDropDuplicateReorder: !ghostResurrected && !droppedMissing,
    approximateClientLoc: 52,
  }
  await evaluate(local, `window.__broadcast.ws?.close()`)

  // Strategy 3: versioned deltas + epoch/revision snapshot repair + gap detection + safety snapshot.
  await evaluate(local, `(async () => {
    const state = window.__versioned = {
      kind: 'versioned', epoch: '', revision: 0, sessions: new Map(), removed: new Map(),
      seenAt: {}, labelSeenAt: {}, removedSeenAt: {}, lastUpsert: undefined, dropNextUpsert: false,
      ws: undefined, resyncs: 0, resyncTimer: undefined, safetyIntervalMs: 10000, lastSnapshotAt: 0,
    }
    const render = () => {
      const list = Array.from(state.sessions.values()).sort((a,b) => a.id-b.id)
      document.querySelector('#proto-visible').textContent = JSON.stringify(list)
      const now = Date.now()
      for (const session of list) {
        if (!(session.id in state.seenAt)) state.seenAt[session.id] = now
        const marker = session.id + ':' + session.label
        if (!(marker in state.labelSeenAt)) state.labelSeenAt[marker] = now
      }
    }
    state.requestResync = () => {
      if (state.ws?.readyState === WebSocket.OPEN) {
        state.resyncs += 1
        state.ws.send(JSON.stringify({ type: 'resync' }))
      }
    }
    state.applySnapshot = message => {
      if (state.epoch && message.epoch !== state.epoch) {
        state.sessions = new Map()
        state.removed = new Map()
        state.revision = 0
      }
      state.epoch = message.epoch
      const incoming = new Map((message.sessions || []).map(session => [session.id, { ...session, revision: session.revision ?? message.revision }]))
      const next = new Map()
      for (const [id, session] of state.sessions) {
        if ((session.revision ?? 0) > message.revision) next.set(id, session)
      }
      for (const [id, session] of incoming) {
        const tomb = state.removed.get(id) ?? 0
        if (tomb > message.revision) continue
        if ((state.sessions.get(id)?.revision ?? 0) > message.revision) continue
        next.set(id, session)
        if (tomb <= session.revision) state.removed.delete(id)
      }
      for (const [id, session] of state.sessions) {
        if (!incoming.has(id) && (session.revision ?? 0) <= message.revision) {
          if (!next.has(id)) state.removed.set(id, Math.max(state.removed.get(id) ?? 0, message.revision))
        }
      }
      state.sessions = next
      state.revision = Math.max(state.revision, message.revision)
      render()
      state.lastSnapshotAt = Date.now()
    }
    state.applyUpsert = message => {
      state.lastUpsert = message
      if (message.epoch && state.epoch && message.epoch !== state.epoch) { state.requestResync(); return 'epoch-mismatch' }
      if (message.epoch) state.epoch = message.epoch
      if (message.revision <= state.revision) return 'duplicate'
      if (message.revision > state.revision + 1) state.requestResync()
      const session = { ...message.session, revision: message.revision }
      const tomb = state.removed.get(session.id) ?? 0
      const existing = state.sessions.get(session.id)
      if (message.revision <= tomb || (existing?.revision ?? 0) >= message.revision) return 'stale'
      state.sessions.set(session.id, session)
      state.revision = message.revision
      render()
      return 'applied'
    }
    state.applyRemoved = message => {
      if (message.epoch && state.epoch && message.epoch !== state.epoch) { state.requestResync(); return 'epoch-mismatch' }
      if (message.revision <= state.revision) return 'duplicate'
      if (message.revision > state.revision + 1) state.requestResync()
      const existing = state.sessions.get(message.sessionId)
      if ((existing?.revision ?? 0) > message.revision) return 'stale'
      state.sessions.delete(message.sessionId)
      state.removed.set(message.sessionId, Math.max(state.removed.get(message.sessionId) ?? 0, message.revision))
      state.revision = message.revision
      if (!(message.sessionId in state.removedSeenAt)) state.removedSeenAt[message.sessionId] = Date.now()
      render()
      return 'applied'
    }
    state.handle = message => {
      if (message.type === 'session_snapshot') { state.applySnapshot(message); return 'snapshot' }
      if (message.type === 'session_upsert') {
        if (state.dropNextUpsert) { state.dropNextUpsert = false; return 'dropped-injected' }
        return state.applyUpsert(message)
      }
      if (message.type === 'session_removed') return state.applyRemoved(message)
      return 'ignored'
    }
    state.open = () => new Promise((resolve, reject) => {
      const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/ws/events')
      state.ws = ws
      ws.onopen = () => ws.send(JSON.stringify({ type: 'auth', token: window.__localToken }))
      ws.onmessage = event => {
        if (typeof event.data !== 'string') return
        const message = JSON.parse(event.data)
        state.handle(message)
        if (message.type === 'session_snapshot') resolve()
      }
      ws.onerror = reject
    })
    state.reconnect = async () => {
      state.ws?.close()
      await state.open()
    }
    await state.open()
    state.resyncTimer = setInterval(() => state.requestResync(), state.safetyIntervalMs)
  })()`)

  const versioned = []
  for (let i = 0; i < 4; i += 1) {
    const created = await remoteCreate(remote, `versioned-create-${i}`)
    await waitFor(local, `window.__versioned.seenAt[${created.sessionId}] !== undefined`, 3000)
    const createdAt = await evaluate(local, `window.__versioned.seenAt[${created.sessionId}]`)
    const renamed = await evaluate(local, `window.__actionHelpers.rename(${created.sessionId}, ${JSON.stringify(`版本改名 ${i}`)})`)
    await waitFor(local, `window.__versioned.labelSeenAt[${JSON.stringify(`${created.sessionId}:版本改名 ${i}`)}] !== undefined`, 3000)
    const renamedAt = await evaluate(local, `window.__versioned.labelSeenAt[${JSON.stringify(`${created.sessionId}:版本改名 ${i}`)}]`)
    const ended = await evaluate(local, `window.__actionHelpers.end(${created.sessionId})`)
    await waitFor(local, `window.__versioned.removedSeenAt[${created.sessionId}] !== undefined`, 3000)
    const endedAt = await evaluate(local, `window.__versioned.removedSeenAt[${created.sessionId}]`)
    versioned.push({ id: created.sessionId, createMs: createdAt - created.sentAt, renameMs: renamedAt - renamed.sentAt, endMs: endedAt - ended.sentAt })
  }

  // Fault 1: replay old create upsert after remove and old rename after newer rename.
  const vDup = await remoteCreate(remote, 'versioned-dup')
  await waitFor(local, `window.__versioned.seenAt[${vDup.sessionId}] !== undefined`, 3000)
  const vCreateMsg = await evaluate(local, `window.__versioned.lastUpsert`)
  const oldRenameResult = await evaluate(local, `window.__actionHelpers.rename(${vDup.sessionId}, '旧名字')`)
  const oldRenameMsg = await evaluate(local, `window.__versioned.lastUpsert`)
  await evaluate(local, `window.__actionHelpers.rename(${vDup.sessionId}, '新名字')`)
  await waitFor(local, `window.__versioned.sessions.get(${vDup.sessionId})?.label === '新名字'`, 2000)
  const oldRenameEffect = await evaluate(local, `window.__versioned.handle(${JSON.stringify(oldRenameMsg)})`)
  const labelAfterOldRename = await evaluate(local, `window.__versioned.sessions.get(${vDup.sessionId})?.label`)
  await evaluate(local, `window.__actionHelpers.end(${vDup.sessionId})`)
  await waitFor(local, `window.__versioned.removedSeenAt[${vDup.sessionId}] !== undefined`, 3000)
  const dupEffect = await evaluate(local, `window.__versioned.handle(${JSON.stringify(vCreateMsg)})`)
  const ghostPresent = await evaluate(local, `window.__versioned.sessions.has(${vDup.sessionId})`)
  await reconcileAll(local, [vDup.sessionId])

  // Fault 2: dropped upsert is detected by the next revision gap and repaired by resync.
  await evaluate(local, `window.__versioned.dropNextUpsert = true; window.__versioned.resyncs = 0`)
  const vDropped = await remoteCreate(remote, 'versioned-drop')
  await sleep(100)
  const missingAfterDrop = await evaluate(local, `!window.__versioned.sessions.has(${vDropped.sessionId})`)
  const gapAction = await evaluate(local, `window.__actionHelpers.rename(${vDropped.sessionId}, '丢事件后修复')`)
  await waitFor(local, `window.__versioned.sessions.get(${vDropped.sessionId})?.label === '丢事件后修复'`, 3000)
  const repairedAfterGapAt = await evaluate(local, `window.__versioned.labelSeenAt[${JSON.stringify(`${vDropped.sessionId}:丢事件后修复`)}]`)
  const resyncsAfterGap = await evaluate(local, `window.__versioned.resyncs`)

  // Fault 3: reconnect after changes while the event socket was closed: one session
  // stays online with a new label, one previously known session ends, one transient disappears.
  const vKnownEnd = await remoteCreate(remote, 'versioned-known-end')
  await waitFor(local, `window.__versioned.sessions.has(${vKnownEnd.sessionId})`, 3000)
  await evaluate(local, `window.__versioned.ws.close()`)
  const vOfflineOnline = await remoteCreate(remote, 'versioned-offline-online')
  await evaluate(local, `window.__actionHelpers.rename(${vOfflineOnline.sessionId}, '离线改名')`)
  await evaluate(local, `window.__actionHelpers.end(${vKnownEnd.sessionId})`)
  const vOfflineTransient = await remoteCreate(remote, 'versioned-offline-transient')
  await evaluate(local, `window.__actionHelpers.end(${vOfflineTransient.sessionId})`)
  await sleep(100)
  const versionedReconnectStart = Date.now()
  await evaluate(local, `window.__versioned.reconnect()`)
  await waitFor(local, `window.__versioned.sessions.has(${vOfflineOnline.sessionId}) && window.__versioned.sessions.get(${vOfflineOnline.sessionId})?.label === '离线改名' && !window.__versioned.sessions.has(${vKnownEnd.sessionId}) && !window.__versioned.sessions.has(${vOfflineTransient.sessionId})`, 3000)
  const versionedSnapshotAt = await evaluate(local, `window.__versioned.lastSnapshotAt`)
  const reconnectSessionAbsent = await evaluate(local, `!window.__versioned.sessions.has(${vOfflineTransient.sessionId}) && !window.__versioned.sessions.has(${vKnownEnd.sessionId})`)

  // Fault 4: a lost last event has no following revision gap and is repaired by the safety snapshot.
  await evaluate(local, `window.__versioned.dropNextUpsert = true`)
  const vSilentDrop = await remoteCreate(remote, 'versioned-silent-drop')
  await waitFor(local, `window.__versioned.seenAt[${vSilentDrop.sessionId}] !== undefined`, 12000)
  const silentDropRepairAt = await evaluate(local, `window.__versioned.seenAt[${vSilentDrop.sessionId}]`)
  await reconcileAll(local, [vOfflineOnline.sessionId, vDropped.sessionId, vSilentDrop.sessionId])

  results.versionedSnapshotDelta = {
    samples: versioned,
    average: {
      createMs: versioned.reduce((sum, x) => sum + x.createMs, 0) / versioned.length,
      renameMs: versioned.reduce((sum, x) => sum + x.renameMs, 0) / versioned.length,
      endMs: versioned.reduce((sum, x) => sum + x.endMs, 0) / versioned.length,
    },
    duplicateAfterRemove: { effect: dupEffect, ghostPresent },
    staleRenameAfterNewerRename: { effect: oldRenameEffect, finalLabel: labelAfterOldRename },
    droppedEvent: {
      missingImmediately: missingAfterDrop,
      repairedByRevisionGap: true,
      gapRepairMs: repairedAfterGapAt - gapAction.sentAt,
      resyncRequests: resyncsAfterGap,
    },
    reconnectConvergenceMs: versionedSnapshotAt - versionedReconnectStart,
    reconnectMatchedAbsentSnapshot: reconnectSessionAbsent,
    silentLastEventLoss: {
      safetySnapshotIntervalMs: 10000,
      repairedBySafetySnapshot: true,
      repairMs: silentDropRepairAt - vSilentDrop.sentAt,
    },
    correctnessUnderDropDuplicateReorder: !ghostPresent && labelAfterOldRename === '新名字' && reconnectSessionAbsent,
    approximateClientLoc: 92,
  }

  await evaluate(local, `clearInterval(window.__versioned.resyncTimer)`)
  await reconcileAll(local)
  results.environment = {
    measuredAt: new Date().toISOString(),
    server: 'real Rust myserver binary',
    clients: 'Chromium local workbench origin + Chromium LAN /remote origin',
    transport: 'HTTP/WS isolated test instance',
    localPort, lanPort,
  }
  console.log(JSON.stringify(results, null, 2))
} finally {
  try { chrome?.kill('SIGTERM') } catch {}
  try { server?.kill('SIGTERM') } catch {}
  await sleep(200)
  await rm(profileDir, { recursive: true, force: true }).catch(() => {})
  await rm(configDir, { recursive: true, force: true }).catch(() => {})
}
