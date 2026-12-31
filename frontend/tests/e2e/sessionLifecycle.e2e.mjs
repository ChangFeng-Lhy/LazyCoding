import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import net from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, isAbsolute, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const scriptDir = dirname(fileURLToPath(import.meta.url))
const frontendDir = resolve(scriptDir, '../..')
const workspace = resolve(frontendDir, '..')
const outputPath = process.env.MYSERVER_E2E_OUTPUT
  ? resolve(workspace, process.env.MYSERVER_E2E_OUTPUT)
  : ''
const skipBuild = ['1', 'true', 'yes'].includes((process.env.MYSERVER_E2E_SKIP_BUILD || '').toLowerCase())
const sleep = ms => new Promise(resolvePromise => setTimeout(resolvePromise, ms))

function freePort() {
  return new Promise((resolvePort, reject) => {
    const server = net.createServer()
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const address = server.address()
      const port = typeof address === 'object' && address ? address.port : 0
      server.close(error => error ? reject(error) : resolvePort(port))
    })
  })
}

function commandPath() {
  const windowsCandidates = process.platform === 'win32' ? [
    process.env.CHROME_PATH,
    process.env.ProgramFiles && join(process.env.ProgramFiles, 'Google/Chrome/Application/chrome.exe'),
    process.env.ProgramFiles && join(process.env.ProgramFiles, 'Microsoft/Edge/Application/msedge.exe'),
    process.env['ProgramFiles(x86)'] && join(process.env['ProgramFiles(x86)'], 'Microsoft/Edge/Application/msedge.exe'),
    process.env.LOCALAPPDATA && join(process.env.LOCALAPPDATA, 'Google/Chrome/Application/chrome.exe'),
  ] : []
  const candidates = [
    ...windowsCandidates,
    process.env.CHROME_PATH,
    '/home/lihy/.local/bin/chromium',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
    '/usr/bin/google-chrome',
  ].filter(Boolean)
  for (const candidate of candidates) {
    if (isAbsolute(candidate) && existsSync(candidate)) return candidate
    const result = spawnSync(process.platform === 'win32' ? 'where.exe' : 'which', [candidate], { encoding: 'utf8' })
    if (result.status === 0 && result.stdout.trim()) return result.stdout.trim()
  }
  throw new Error('未找到 Chromium；可通过 CHROME_PATH 指定浏览器路径。')
}

const terminalInputRecorder = `(() => {
  if (window.__myserverInputRecorderInstalled) return
  window.__myserverInputRecorderInstalled = true
  window.__myserverTerminalInputs = []
  const originalSend = WebSocket.prototype.send
  WebSocket.prototype.send = function (data) {
    if (typeof data === 'string') {
      try {
        const message = JSON.parse(data)
        if (message.type === 'input') window.__myserverTerminalInputs.push(message.data)
      } catch {}
    }
    return originalSend.call(this, data)
  }
})()`

async function pressChord(page, key, code, virtualKey, modifiers, commands) {
  const parameters = {
    key,
    code,
    windowsVirtualKeyCode: virtualKey,
    nativeVirtualKeyCode: virtualKey,
    modifiers,
  }
  await page.cdp.send('Input.dispatchKeyEvent', { ...parameters, type: 'rawKeyDown', commands })
  await page.cdp.send('Input.dispatchKeyEvent', { ...parameters, type: 'keyUp' })
}

async function selectTerminalMarker(page, marker) {
  const target = await evaluate(page, `(() => {
    const row = Array.from(document.querySelectorAll('.xterm-rows > div'))
      .find(candidate => candidate.textContent?.trim() === ${JSON.stringify(marker)})
    if (!row) return null
    const walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT)
    let offset = row.textContent.indexOf(${JSON.stringify(marker)}) + ${Math.floor(marker.length / 2)}
    while (walker.nextNode()) {
      const node = walker.currentNode
      if (offset >= node.length) {
        offset -= node.length
        continue
      }
      const range = document.createRange()
      range.setStart(node, offset)
      range.setEnd(node, offset + 1)
      const rect = range.getBoundingClientRect()
      return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
    }
    return null
  })()`)
  assert.ok(target, `终端中未出现可选择的文本 ${marker}`)
  await page.cdp.send('Input.dispatchMouseEvent', {
    ...target, type: 'mouseMoved',
  })
  await page.cdp.send('Input.dispatchMouseEvent', {
    ...target, type: 'mousePressed', button: 'left', buttons: 1, clickCount: 2,
  })
  await page.cdp.send('Input.dispatchMouseEvent', {
    ...target, type: 'mouseReleased', button: 'left', buttons: 0, clickCount: 2,
  })
}

const terminalSelectionMarker = 'MYSERVERSELECTION'

async function assertTerminalRowRendering(page, host) {
  const rowSelector = JSON.stringify(`${host} .xterm-rows > div`)
  const marker = JSON.stringify(terminalSelectionMarker)
  await waitFor(page, `Array.from(document.querySelectorAll(${rowSelector})).some(row => row.textContent.trim() === ${marker})`)
  await page.cdp.send('Page.bringToFront')
  await selectTerminalMarker(page, terminalSelectionMarker)
  const selection = await waitFor(page, `(() => {
    const box = document.querySelector(${JSON.stringify(`${host} .xterm-selection > div`)})
    if (!box) return null
    const rect = box.getBoundingClientRect()
    return {
      clip: { x: Math.ceil(rect.x) + 1, y: Math.ceil(rect.y) + 1,
        width: Math.floor(rect.width) - 3, height: Math.floor(rect.height) - 3, scale: 1 },
      background: getComputedStyle(box).backgroundColor,
    }
  })()`)
  const screenshot = await page.cdp.send('Page.captureScreenshot', { format: 'png', clip: selection.clip })
  const painted = await evaluate(page, `(${(async (png, background) => {
    const response = await fetch('data:image/png;base64,' + png)
    const image = await createImageBitmap(await response.blob())
    const canvas = document.createElement('canvas')
    canvas.width = image.width
    canvas.height = image.height
    const context = canvas.getContext('2d')
    context.fillStyle = background
    context.fillRect(0, 0, 1, 1)
    const [red, green, blue] = context.getImageData(0, 0, 1, 1).data
    context.drawImage(image, 0, 0)
    const { data } = context.getImageData(0, 0, image.width, image.height)
    let backgroundPixels = 0
    let textPixels = 0
    for (let i = 0; i < data.length; i += 4) {
      const difference = Math.max(Math.abs(data[i] - red), Math.abs(data[i + 1] - green), Math.abs(data[i + 2] - blue))
      if (difference === 0) backgroundPixels++
      if (difference > 40) textPixels++
    }
    return { backgroundPixels, textPixels }
  }).toString()})(${JSON.stringify(screenshot.data)}, ${JSON.stringify(selection.background)})`)
  assert.ok(painted.backgroundPixels > 20 && painted.textPixels > 20, `${host} 应同时绘出选区底色和文字，实际像素 ${JSON.stringify(painted)}`)

  const overflow = await evaluate(page, `(() => {
    const row = document.querySelector(${rowSelector})
    const style = getComputedStyle(row)
    return {
      x: style.overflowX,
      y: style.overflowY,
      fontSize: Number.parseFloat(style.fontSize),
      paddingRight: Number.parseFloat(getComputedStyle(row.closest('.xterm')).paddingRight),
    }
  })()`)
  assert.equal(overflow.x, 'visible', `${host} 应保留水平方向伸出的字形`)
  assert.equal(overflow.y, 'clip', `${host} 应裁住行的上下边界`)
  assert.ok(overflow.paddingRight >= overflow.fontSize * 0.15)
}

function run(command, args, options) {
  const result = spawnSync(command, args, { stdio: 'inherit', ...options })
  if (result.status !== 0) throw new Error(`${command} ${args.join(' ')} 失败`)
}

function waitForServer(proc) {
  return new Promise((resolvePin, reject) => {
    let buffer = ''
    const timer = setTimeout(() => reject(new Error(`服务启动超时\n${buffer}`)), 15_000)
    proc.stdout.setEncoding('utf8')
    proc.stderr.setEncoding('utf8')
    proc.stdout.on('data', chunk => {
      buffer += chunk
      const match = buffer.match(/配对 PIN：(\d{5})/)
      if (match) {
        clearTimeout(timer)
        resolvePin(match[1])
      }
    })
    proc.stderr.on('data', chunk => { buffer += chunk })
    proc.once('exit', code => {
      clearTimeout(timer)
      reject(new Error(`服务提前退出（${code}）\n${buffer}`))
    })
  })
}

async function waitHttp(url, timeout = 15_000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    try {
      const response = await fetch(url)
      if (response.ok || response.status === 404) return
    } catch {}
    await sleep(100)
  }
  throw new Error(`等待 ${url} 超时`)
}

class CDP {
  constructor(webSocketUrl) {
    this.webSocketUrl = webSocketUrl
    this.nextId = 0
    this.pending = new Map()
    this.events = []
    this.socket = new WebSocket(webSocketUrl)
  }

  async connect() {
    await new Promise((resolveOpen, reject) => {
      const timeout = setTimeout(() => {
        this.socket.close()
        reject(new Error('Chromium DevTools WebSocket connection timed out'))
      }, 10_000)
      this.socket.addEventListener('open', () => {
        clearTimeout(timeout)
        resolveOpen()
      }, { once: true })
      this.socket.addEventListener('error', error => {
        clearTimeout(timeout)
        reject(error)
      }, { once: true })
    })
    this.socket.addEventListener('close', () => {
      for (const { reject } of this.pending.values()) {
        reject(new Error('Chromium DevTools WebSocket closed'))
      }
      this.pending.clear()
    })
    this.socket.addEventListener('message', event => {
      const message = JSON.parse(event.data)
      if (message.id) {
        const pending = this.pending.get(message.id)
        if (!pending) return
        this.pending.delete(message.id)
        if (message.error) pending.reject(new Error(JSON.stringify(message.error)))
        else pending.resolve(message.result)
        return
      }
      message.receivedAt = Date.now()
      this.events.push(message)
    })
  }

  send(method, params = {}) {
    const id = ++this.nextId
    return new Promise((resolveSend, reject) => {
      const timeout = setTimeout(() => {
        this.pending.delete(id)
        const detail = method === 'Runtime.evaluate' ? ` (${params.expression.slice(0, 100)})` : ''
        reject(new Error(`Chromium DevTools ${method} timed out${detail}`))
      }, 10_000)
      this.pending.set(id, {
        resolve: value => { clearTimeout(timeout); resolveSend(value) },
        reject: error => { clearTimeout(timeout); reject(error) },
      })
      try {
        this.socket.send(JSON.stringify({ id, method, params }))
      } catch (error) {
        clearTimeout(timeout)
        this.pending.delete(id)
        reject(error)
      }
    })
  }

  close() {
    this.socket.close()
  }
}

async function newPage(debugPort, url, options = {}) {
  const response = await fetch(`http://127.0.0.1:${debugPort}/json/new`, { method: 'PUT' })
  const target = await response.json()
  const cdp = new CDP(target.webSocketDebuggerUrl)
  await cdp.connect()
  await Promise.all([
    cdp.send('Page.enable'),
    cdp.send('Runtime.enable'),
    cdp.send('Network.enable'),
  ])
  if (options.userAgent) {
    await cdp.send('Emulation.setUserAgentOverride', {
      userAgent: options.userAgent,
      acceptLanguage: 'zh-CN',
      platform: 'Android',
    })
    await cdp.send('Emulation.setDeviceMetricsOverride', {
      width: 900,
      height: 600,
      deviceScaleFactor: 1,
      mobile: false,
    })
  }
  for (const script of options.initScripts || []) {
    await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: script })
  }
  const page = { target, cdp }
  await cdp.send('Page.navigate', { url })
  await waitFor(page, `location.href === ${JSON.stringify(url)} && document.readyState === 'complete'`)
  return page
}

async function evaluate(page, expression) {
  const result = await page.cdp.send('Runtime.evaluate', {
    expression,
    awaitPromise: true,
    returnByValue: true,
    userGesture: true,
  })
  if (result.exceptionDetails) {
    throw new Error(`${result.exceptionDetails.text}\n${JSON.stringify(result.exceptionDetails.exception)}`)
  }
  return result.result.value
}

async function waitFor(page, expression, timeout = 15_000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    const value = await evaluate(page, expression).catch(() => false)
    if (value) return value
    await sleep(20)
  }
  const diagnostic = await evaluate(page, `document.body?.innerText || ''`).catch(() => '')
  throw new Error(`等待条件超时：${expression}\n页面文本：${diagnostic.slice(0, 1200)}`)
}

const trackWebSocketsScript = `(() => {
  const NativeWebSocket = window.WebSocket
  if (!NativeWebSocket || NativeWebSocket.__myserverTracked) return
  const tracked = new Proxy(NativeWebSocket, {
    construct(target, args) {
      const socket = Reflect.construct(target, args, target)
      ;(window.__trackedWebSockets ||= []).push(socket)
      return socket
    },
  })
  Object.defineProperty(tracked, '__myserverTracked', { value: true })
  window.WebSocket = tracked
})()`

function installTerminalFailureProbe() {
  const probe = window.__terminalFailureProbe = { modes: [], sockets: [], alerts: 0 }
  const nativeAlert = window.alert
  window.alert = message => {
    probe.alerts += 1
    return nativeAlert.call(window, message)
  }
  window.WebSocket = new Proxy(window.WebSocket, {
    construct(target, [url, ...protocols]) {
      const mode = new URL(url).pathname === '/ws' ? probe.modes.shift() : undefined
      // A real failed WebSocket upgrade. The home page responds with HTTP.
      const socket = new target(mode === 'handshake' ? new URL('/', url) : url, ...protocols)
      if (!mode) return socket
      const trace = []
      probe.sockets.push(trace)
      socket.addEventListener('open', () => trace.push('open'))
      socket.addEventListener('error', () => trace.push('error'))
      socket.addEventListener('close', event => trace.push(`close:${event.code}:${event.wasClean}`))
      socket.addEventListener('message', event => {
        if (typeof event.data === 'string') trace.push(`message:${JSON.parse(event.data).type}`)
      })
      if (mode === 'missing-directory' || mode === 'session-missing') {
        const send = socket.send.bind(socket)
        socket.send = data => {
          const message = JSON.parse(data)
          if (message.type === 'auth') {
            if (mode === 'missing-directory') message.cwd += '/__missing_terminal_failure_e2e_directory__'
            else message.sessionId = 999999
          }
          send(JSON.stringify(message))
        }
      }
      return socket
    },
  })
}

function installLocalSessionFailureProbe() {
  const probe = window.__localSessionFailureProbe = { failures: 1 }
  const nativeFetch = window.fetch.bind(window)
  window.fetch = (input, init) => {
    const rawUrl = typeof input === 'string'
      ? input
      : input instanceof URL
        ? input.href
        : input.url
    if (probe.failures > 0 && new URL(rawUrl, location.href).pathname === '/api/local/session') {
      probe.failures -= 1
      return Promise.resolve(new Response(JSON.stringify({
        error: '本机服务尚未连接到公网转发服务器',
      }), {
        status: 503,
        headers: { 'Content-Type': 'application/json' },
      }))
    }
    return nativeFetch(input, init)
  }
}

async function checkLocalSessionConnectionToast(debugPort, origin) {
  const page = await newPage(debugPort, origin, {
    initScripts: [`(${installLocalSessionFailureProbe.toString()})()`],
  })
  const dialogCount = () => page.cdp.events
    .filter(event => event.method === 'Page.javascriptDialogOpening').length
  try {
    await waitFor(page, `document.querySelector('.toast-message-action')?.textContent?.includes(${JSON.stringify('无法连接本机服务：本机服务尚未连接到公网转发服务器（HTTP 503）')})`)
    assert.equal(await evaluate(page, `!!document.querySelector('.pairing-gate-backdrop, [role="dialog"][aria-modal="true"]')`), false)
    assert.equal(await evaluate(page, `document.querySelectorAll('.toast-host').length`), 1)
    assert.equal(await evaluate(page, `document.querySelector('.toast-action')?.textContent?.trim()`), '重试')
    assert.equal(await evaluate(page, `document.querySelector('.toast-message-action').tabIndex`), -1)
    assert.equal(await evaluate(page, `getComputedStyle(document.querySelector('.toast-host')).pointerEvents`), 'none')
    assert.equal(await evaluate(page, `getComputedStyle(document.querySelector('.toast-message-action')).pointerEvents`), 'auto')
    assert.equal(dialogCount(), 0)
    await evaluate(page, `document.querySelector('.toast-action').click()`)
    await waitFor(page, `!!sessionStorage.getItem('myserver.session-token')`)
    await waitFor(page, `!document.querySelector('.toast-message-action')`)
    assert.equal(await evaluate(page, `window.__localSessionFailureProbe.failures`), 0)
    assert.equal(dialogCount(), 0)
    return { retryRecovered: true, alertCalls: 0, modalCount: 0 }
  } finally {
    await page.cdp.send('Page.close').catch(() => {})
    page.cdp.close()
  }
}

async function checkTerminalConnectionToasts(page) {
  await page.cdp.send('Page.bringToFront')
  const dismissDialog = event => {
    if (JSON.parse(event.data).method === 'Page.javascriptDialogOpening') {
      void page.cdp.send('Page.handleJavaScriptDialog', { accept: true }).catch(() => {})
    }
  }
  const dialogCount = () => page.cdp.events.filter(event => event.method === 'Page.javascriptDialogOpening').length
  const checks = {}
  page.cdp.socket.addEventListener('message', dismissDialog)
  try {
    for (const [mode, reason, trace] of [
      ['missing-directory', '项目目录不存在', ['open', 'message:error', 'close:1005:true']],
      ['handshake', '终端连接失败', ['error', 'close:1006:false']],
    ]) {
      const reduceMotion = mode === 'handshake'
      if (reduceMotion) {
        await page.cdp.send('Emulation.setEmulatedMedia', {
          features: [{ name: 'prefers-reduced-motion', value: 'reduce' }],
        })
      }
      const hostCount = await evaluate(page, `(() => {
        const probe = window.__terminalFailureProbe
        const terminal = document.querySelector('.terminal-host.visible .xterm-helper-textarea')
        terminal.focus()
        probe.samples = []
        probe.sockets = []
        probe.lostFocus = 0
        const onBlur = () => { probe.lostFocus += 1 }
        terminal.addEventListener('blur', onBlur)
        window.addEventListener('blur', onBlur)
        const observer = new MutationObserver(() => {
          const visible = Array.from(document.querySelectorAll('.toast-message'))
            .filter(node => node.getClientRects().length > 0 && getComputedStyle(node).visibility === 'visible')
          probe.samples.push({
            at: performance.now(),
            count: visible.length,
            message: visible[0]?.textContent,
            focused: terminal === document.activeElement && document.hasFocus(),
            animation: visible[0] && getComputedStyle(visible[0]).animationName,
          })
        })
        probe.stop = () => {
          observer.disconnect()
          terminal.removeEventListener('blur', onBlur)
          window.removeEventListener('blur', onBlur)
        }
        const hosts = document.querySelectorAll('.toast-host')
        if (hosts.length === 1) observer.observe(hosts[0], { childList: true, subtree: true, characterData: true })
        const selected = document.querySelector('.term-item.selected')
        const add = document.querySelector('.add-term')
        probe.modes.push(${JSON.stringify(mode)}, ${JSON.stringify(mode)})
        add.click()
        add.click()
        selected.click()
        return hosts.length
      })()`)
      assert.equal(hostCount, 1, '应用只应挂载一个 toast host')
      await waitFor(page, `window.__terminalFailureProbe.sockets.filter(trace => trace.at(-1)?.startsWith('close:')).length === 2`)
      assert.equal(await evaluate(page, 'window.__terminalFailureProbe.alerts'), 0)
      assert.equal(dialogCount(), 0)
      await waitFor(page, `document.querySelector('#app > .toast-host[role="status"][aria-live="polite"][aria-atomic="true"] > .toast-message')?.textContent === ${JSON.stringify(reason)}`)
      assert.equal(await evaluate(page, "document.querySelector('.toast-host').tabIndex"), -1)
      assert.equal(await evaluate(page, "document.querySelector('.toast-message').tabIndex"), -1)

      const text = 'toast-focus-probe'
      const previousInputCount = await evaluate(page, 'window.__myserverTerminalInputs.length')
      await page.cdp.send('Input.insertText', { text })
      await waitFor(page, `window.__myserverTerminalInputs.slice(${previousInputCount}).join('').includes(${JSON.stringify(text)}) && !!document.querySelector('.toast-message')`, 1500)
      await pressChord(page, 'c', 'KeyC', 67, 2)

      await waitFor(page, `window.__terminalFailureProbe.samples.some(sample => sample.count === 0)`, 3500)
      const report = await evaluate(page, `(() => {
        const { samples, sockets, alerts, lostFocus, stop } = window.__terminalFailureProbe
        stop()
        return { samples, sockets, alerts, lostFocus }
      })()`)
      assert.deepEqual(report.sockets, [trace, trace])
      assert.equal(report.alerts, 0)
      assert.equal(dialogCount(), 0)
      assert.equal(report.lostFocus, 0)
      assert.ok(report.samples.every(sample => sample.focused))
      assert.deepEqual(report.samples.map(sample => sample.count), [1, 0])
      assert.equal(report.samples[0].message, reason)
      if (reduceMotion) assert.equal(report.samples[0].animation, 'none')
      const durationMs = report.samples[1].at - report.samples[0].at
      assert.ok(durationMs >= 1800 && durationMs <= 2400, `toast 可见时长为 ${durationMs}ms`)
      checks[mode] = {
        durationMs, alertCalls: report.alerts, dialogs: dialogCount(),
        maxVisibleToasts: 1, focusStayedInTerminal: true, terminalInputDelivered: true,
      }
    }

    const failedKeys = await evaluate(page, `Array.from(document.querySelectorAll('.term-item:not(.selected)'), item => item.dataset.termKey)`)
    assert.equal(failedKeys.length, 4)
    assert.equal(await evaluate(page, `document.querySelectorAll('.term-item[title="项目目录不存在"]').length`), 2)
    for (const key of failedKeys) {
      await evaluate(page, `document.querySelector(${JSON.stringify(`[data-term-key="${key}"]`)}).dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`)
      await evaluate(page, `Array.from(document.querySelectorAll('.terminal-context-menu button')).find(button => button.textContent.includes('终止终端')).click()`)
    }
    await waitFor(page, `document.querySelectorAll('.term-item').length === 1`)
    await evaluate(page, `(() => {
      const socket = window.__trackedWebSockets.find(socket =>
        new URL(socket.url).pathname === '/ws' && socket.readyState === WebSocket.OPEN)
      socket.close()
    })()`)
    await waitFor(page, `!!document.querySelector('.term-item.selected i.idle')`)
    assert.equal(await evaluate(page, `document.querySelectorAll('.toast-message').length`), 0)
    await evaluate(page, `(() => {
      const probe = window.__terminalFailureProbe
      probe.sockets = []
      probe.modes.push('session-missing')
      document.querySelector('.add-term').click()
    })()`)
    await waitFor(page, `window.__terminalFailureProbe.sockets.some(trace => trace.at(-1)?.startsWith('close:'))`)
    await waitFor(page, `document.querySelector('.toast-message')?.textContent === '这个终端已结束，请刷新会话列表'`)
    assert.equal(await evaluate(page, `document.querySelectorAll('.term-item').length`), 1)
    assert.equal(await evaluate(page, 'window.__terminalFailureProbe.alerts'), 0)
    assert.equal(dialogCount(), 0)
    assert.deepEqual(
      await evaluate(page, 'window.__terminalFailureProbe.sockets[0]'),
      ['open', 'message:session_missing', 'close:1005:true'],
    )
    await waitFor(page, `document.querySelectorAll('.toast-message').length === 0`)
    await evaluate(page, `document.querySelector('.term-item.selected').click()`)
    await waitFor(page, `document.querySelector('.terminal-status')?.textContent?.includes('PTY 已就绪')`)
    assert.equal(dialogCount(), 0)
    checks.reselectReconnectedExistingTerminal = true
    checks.sessionMissingToast = true
    return checks
  } finally {
    page.cdp.socket.removeEventListener('message', dismissDialog)
    await page.cdp.send('Emulation.setEmulatedMedia', { features: [] })
  }
}

const focusSnapshotExpression = `(() => {
  const el = document.activeElement
  const terminalHost = el?.closest?.('.terminal-host.visible')
  const diffPane = el?.closest?.('.diff-pane')
  const mainPane = el?.closest?.('.main-pane')
  const termPane = el?.closest?.('.term-pane')
  const projectTabs = el?.closest?.('.project-tabs')
  const gitPane = el?.closest?.('.git-pane')
  const modal = el?.closest?.('.settings-modal')
  const menu = el?.closest?.('.terminal-context-menu')
  const region = modal ? 'modal'
    : menu ? 'menu'
    : terminalHost ? 'terminal'
    : diffPane ? 'terminal'
    : mainPane ? 'terminal'
    : termPane ? 'terminalList'
    : projectTabs ? 'project'
    : gitPane ? 'changes'
    : 'other'
  return {
    region,
    tag: el?.tagName || '',
    cls: el?.className || '',
    key: el?.getAttribute?.('data-workspace-focus-key') || '',
    project: el?.closest?.('.project-tab')?.dataset.projectPath || '',
    selectedTerm: document.querySelector('.term-item.selected')?.dataset.termKey || '',
    termCount: document.querySelectorAll('.term-item').length,
    view: document.querySelector('.diff-pane') && getComputedStyle(document.querySelector('.diff-pane')).display !== 'none'
      ? 'diff' : 'terminal',
    insideModal: !!modal,
    insideMenu: !!menu,
  }
})()`

async function activeFocusSnapshot(page) {
  return evaluate(page, focusSnapshotExpression)
}

async function waitFocusRegion(page, region, timeout = 5000) {
  await waitFor(page, `(${focusSnapshotExpression}).region === ${JSON.stringify(region)}`, timeout)
  return activeFocusSnapshot(page)
}

async function openProjectThroughPicker(page, path) {
  await evaluate(page, `(() => {
    const originalFetch = window.fetch.bind(window)
    window.fetch = (input, init) => {
      const rawUrl = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url
      if (new URL(rawUrl, location.href).pathname === '/api/pick-folder') {
        window.fetch = originalFetch
        return Promise.resolve(new Response(JSON.stringify({
          path: ${JSON.stringify(path)},
          authorized: true,
        }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
      }
      return originalFetch(input, init)
    }
    document.querySelector('.open-button').click()
  })()`)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(path)}`)
  await waitFor(page, `document.querySelector('.terminal-status')?.textContent?.includes('PTY 已就绪')`)
}

async function checkKeyboardShortcuts(page) {
  await page.cdp.send('Page.bringToFront')

  await openProjectThroughPicker(page, frontendDir)
  await waitFor(page, `document.querySelectorAll('.project-tab').length === 2
    && document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(frontendDir)}
    && document.querySelector('.term-item.selected')?.dataset.termKey`)
  await evaluate(page, `document.querySelector('.project-tab[data-project-path=${JSON.stringify(workspace)}]')?.click()`)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(workspace)}
    && document.querySelector('.terminal-status')?.textContent?.includes('PTY 已就绪')`)
  await page.cdp.send('Page.bringToFront')
  await evaluate(page, `document.querySelector('.terminal-host.visible .xterm-helper-textarea')?.focus()`)
  await waitFor(page, `!!document.activeElement?.closest?.('.terminal-host.visible')`)
  const initialKey = await evaluate(page, `document.querySelector('.term-item.selected')?.dataset.termKey`)
  assert.ok(initialKey, '快捷键验收需要已选中的终端')
  const initialProjectPath = workspace
  const secondProjectPath = frontendDir
  let inputCount = await evaluate(page, 'window.__myserverTerminalInputs.length')

  await pressChord(page, 'n', 'KeyN', 78, 1)
  await waitFor(page, `document.querySelectorAll('.term-item').length === 2
    && document.querySelector('.term-item.selected')?.dataset.termKey !== ${JSON.stringify(initialKey)}`)
  const createdKey = await evaluate(page, `document.querySelector('.term-item.selected')?.dataset.termKey`)
  assert.ok(createdKey && createdKey !== initialKey, 'Alt+N 应创建并选中新终端')
  await waitFor(page, `document.querySelector('.terminal-status')?.textContent?.includes('PTY 已就绪')`)
  await waitFor(page, `!!document.activeElement?.closest?.('.terminal-host.visible')`)
  assert.equal(await evaluate(page, 'window.__myserverTerminalInputs.length'), inputCount, 'Alt+N 不得写入 PTY')

  await pressChord(page, 'ArrowDown', 'ArrowDown', 40, 2)
  await waitFor(page, `document.querySelector('.term-item.selected')?.dataset.termKey === ${JSON.stringify(initialKey)}`)
  await waitFocusRegion(page, 'terminal')
  assert.equal(await evaluate(page, 'window.__myserverTerminalInputs.length'), inputCount, 'Ctrl+Down 不得写入 PTY')

  await pressChord(page, 'ArrowUp', 'ArrowUp', 38, 2)
  await waitFor(page, `document.querySelector('.term-item.selected')?.dataset.termKey === ${JSON.stringify(createdKey)}`)
  await waitFocusRegion(page, 'terminal')
  assert.equal(await evaluate(page, 'window.__myserverTerminalInputs.length'), inputCount, 'Ctrl+Up 不得写入 PTY')

  // Project switching preserves the logical focus region for all four start regions.
  const projectSwitchTrace = []
  await pressChord(page, 'ArrowRight', 'ArrowRight', 39, 2)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(secondProjectPath)}`)
  let snapshot = await waitFocusRegion(page, 'terminal')
  projectSwitchTrace.push({ start: 'terminal', after: snapshot.region })
  assert.equal(await evaluate(page, 'window.__myserverTerminalInputs.length'), inputCount, 'Ctrl+Right 不得写入 PTY')

  await evaluate(page, `document.querySelector('.term-item.selected')?.focus()`)
  await pressChord(page, 'ArrowLeft', 'ArrowLeft', 37, 2)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(initialProjectPath)}`)
  snapshot = await waitFocusRegion(page, 'terminalList')
  projectSwitchTrace.push({ start: 'terminalList', after: snapshot.region })
  assert.equal(snapshot.selectedTerm, createdKey, '返回项目后应恢复该项目先前选择的终端')

  await evaluate(page, `document.querySelector('.project-tab.active')?.focus()`)
  await pressChord(page, 'ArrowRight', 'ArrowRight', 39, 2)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(secondProjectPath)}`)
  snapshot = await waitFocusRegion(page, 'project')
  projectSwitchTrace.push({ start: 'project', after: snapshot.region })

  await evaluate(page, `document.querySelector('.project-tab.active')?.focus()`)
  await pressChord(page, 'ArrowLeft', 'ArrowLeft', 37, 2)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(initialProjectPath)}`)
  await waitFocusRegion(page, 'project')

  await evaluate(page, `document.querySelector('.git-pane .zone-toggle')?.focus()`)
  await pressChord(page, 'ArrowRight', 'ArrowRight', 39, 2)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(secondProjectPath)}`)
  snapshot = await waitFocusRegion(page, 'changes')
  projectSwitchTrace.push({ start: 'changes', after: snapshot.region })
  await pressChord(page, 'ArrowLeft', 'ArrowLeft', 37, 2)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(initialProjectPath)}`)
  await waitFocusRegion(page, 'changes')
  assert.deepEqual(projectSwitchTrace.map(item => item.after), ['terminal', 'terminalList', 'project', 'changes'])

  // Exact forward and reverse focus-region cycles.
  const forwardTrace = []
  for (const expected of ['terminal', 'terminalList', 'project', 'changes']) {
    await pressChord(page, 'F6', 'F6', 117, 0)
    await waitFocusRegion(page, expected)
    forwardTrace.push(expected)
  }
  const reverseTrace = []
  for (const expected of ['project', 'terminalList', 'terminal', 'changes']) {
    await pressChord(page, 'F6', 'F6', 117, 8)
    await waitFocusRegion(page, expected)
    reverseTrace.push(expected)
  }
  assert.deepEqual(forwardTrace, ['terminal', 'terminalList', 'project', 'changes'])
  assert.deepEqual(reverseTrace, ['project', 'terminalList', 'terminal', 'changes'])

  // Repeating F6 advances exactly one region per repeat; non-repeatable Alt+N ignores repeats.
  await evaluate(page, `document.querySelector('.git-pane .zone-toggle')?.focus()`)
  const f6Base = { key: 'F6', code: 'F6', windowsVirtualKeyCode: 117, nativeVirtualKeyCode: 117, modifiers: 0 }
  await page.cdp.send('Input.dispatchKeyEvent', { ...f6Base, type: 'rawKeyDown', autoRepeat: false })
  await page.cdp.send('Input.dispatchKeyEvent', { ...f6Base, type: 'rawKeyDown', autoRepeat: true })
  await page.cdp.send('Input.dispatchKeyEvent', { ...f6Base, type: 'keyUp' })
  await waitFocusRegion(page, 'terminalList')

  // IME composition never triggers shortcuts and commits exactly one character.
  await pressChord(page, 'F6', 'F6', 117, 8)
  await waitFocusRegion(page, 'terminal')
  await evaluate(page, `document.querySelector('.terminal-host.visible .xterm-helper-textarea')?.focus()`)
  inputCount = await evaluate(page, 'window.__myserverTerminalInputs.length')
  await pressChord(page, 'ArrowUp', 'ArrowUp', 38, 0)
  await waitFor(page, `window.__myserverTerminalInputs.length === ${inputCount + 1}`)
  const bareArrowInput = await evaluate(page, 'window.__myserverTerminalInputs.at(-1)')
  assert.ok(bareArrowInput === '\u001b[A' || bareArrowInput === '\u001bOA', 'Unbound bare arrow must still reach terminal input')
  inputCount += 1
  await evaluate(page, `document.querySelector('.terminal-host.visible .xterm-helper-textarea')?.focus()`)
  await page.cdp.send('Input.imeSetComposition', { text: '中', selectionStart: 1, selectionEnd: 1 })
  await sleep(100)
  assert.equal(await evaluate(page, 'window.__myserverTerminalInputs.length'), inputCount, 'IME composition must not reach PTY')
  await page.cdp.send('Input.insertText', { text: '文' })
  await waitFor(page, `window.__myserverTerminalInputs.length === ${inputCount + 1}`)
  assert.equal(await evaluate(page, 'window.__myserverTerminalInputs.at(-1)'), '文')
  inputCount += 1

  // Empty terminal list keeps all four logical focus stops and reverse traversal.
  await evaluate(page, `document.querySelector('.project-tab[data-project-path=${JSON.stringify(secondProjectPath)}]')?.click()`)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(secondProjectPath)}`)
  await waitFor(page, `document.querySelector('.terminal-status')?.textContent?.includes('PTY 已就绪')`)
  await evaluate(page, `document.querySelector('.terminal-host.visible .xterm-helper-textarea')?.focus()`)
  await pressChord(page, 'q', 'KeyQ', 81, 2)
  await waitFor(page, `document.querySelectorAll('.term-item').length === 0`)
  await evaluate(page, `document.querySelector('.git-pane .zone-toggle')?.focus()`)
  await pressChord(page, 'F6', 'F6', 117, 0)
  const emptyTerminal = await waitFocusRegion(page, 'terminal')
  assert.ok(emptyTerminal.cls.includes('terminal-empty'))
  await pressChord(page, 'F6', 'F6', 117, 0)
  const emptyList = await waitFocusRegion(page, 'terminalList')
  assert.ok(emptyList.cls.includes('term-list'))
  await pressChord(page, 'F6', 'F6', 117, 0)
  await waitFocusRegion(page, 'project')
  await pressChord(page, 'F6', 'F6', 117, 0)
  await waitFocusRegion(page, 'changes')
  await pressChord(page, 'F6', 'F6', 117, 8)
  await waitFocusRegion(page, 'project')
  await pressChord(page, 'F6', 'F6', 117, 8)
  await waitFocusRegion(page, 'terminalList')
  const emptyReverse = await pressChordAndSnapshot(page, 'F6', 'F6', 117, 8)
  assert.equal(emptyReverse.region, 'terminal')
  assert.ok(emptyReverse.cls.includes('terminal-empty'))

  await evaluate(page, `Array.from(document.querySelectorAll('.project-tab'))
    .find(tab => tab.dataset.projectPath === ${JSON.stringify(secondProjectPath)})
    ?.querySelector('.tab-close')?.click()`)
  await waitFor(page, `document.querySelectorAll('.project-tab').length === 1`)

  // Single project + single terminal still visits all four focus regions.
  await evaluate(page, `document.querySelector('[data-term-key="${createdKey}"]')?.click()`)
  await waitFor(page, `document.querySelector('.term-item.selected')?.dataset.termKey === ${JSON.stringify(createdKey)}`)
  await pressChord(page, 'q', 'KeyQ', 81, 2)
  await waitFor(page, `document.querySelectorAll('.term-item').length === 1
    && document.querySelector('.term-item.selected')?.dataset.termKey === ${JSON.stringify(initialKey)}`)
  await evaluate(page, `document.querySelector('.git-pane .zone-toggle')?.focus()`)
  const singleTrace = []
  for (const expected of ['terminal', 'terminalList', 'project', 'changes']) {
    await pressChord(page, 'F6', 'F6', 117, 0)
    await waitFocusRegion(page, expected)
    singleTrace.push(expected)
  }
  assert.deepEqual(singleTrace, ['terminal', 'terminalList', 'project', 'changes'])

  // Terminal context menu takes focus and restores the terminal-list region.
  await evaluate(page, `(() => {
    const item = document.querySelector('.term-item.selected')
    item?.focus()
    const rect = item?.getBoundingClientRect()
    item?.dispatchEvent(new MouseEvent('contextmenu', {
      bubbles: true, cancelable: true, button: 2,
      clientX: rect ? rect.left + 20 : 40,
      clientY: rect ? rect.top + 10 : 40,
    }))
  })()`)
  await waitFor(page, `!!document.querySelector('.terminal-context-menu')`)
  await waitFor(page, `(${focusSnapshotExpression}).insideMenu`)
  await pressChord(page, 'ArrowDown', 'ArrowDown', 40, 0)
  const menuFocus = await activeFocusSnapshot(page)
  assert.ok(menuFocus.insideMenu)
  await pressChord(page, 'Escape', 'Escape', 27, 0)
  await waitFor(page, `!document.querySelector('.terminal-context-menu')`)
  await waitFocusRegion(page, 'terminalList')

  // Settings dialog receives and traps focus, then restores its trigger.
  await evaluate(page, `document.querySelector('.git-pane .zone-toggle')?.focus()`)
  await evaluate(page, `document.querySelector('.settings-button')?.click()`)
  await waitFor(page, `!!document.querySelector('.settings-modal')`)
  await waitFor(page, `document.activeElement?.closest?.('.settings-modal') === document.querySelector('.settings-modal') || !!document.activeElement?.closest?.('.settings-modal')`)
  const modalSnapshot = await activeFocusSnapshot(page)
  assert.equal(modalSnapshot.insideModal, true, '打开设置后焦点必须进入弹窗')
  for (let i = 0; i < 4; i += 1) {
    await pressChord(page, 'Tab', 'Tab', 9, 0)
    assert.equal(await evaluate(page, `!!document.activeElement?.closest?.('.settings-modal')`), true, 'Tab 必须保持在弹窗内')
  }
  await evaluate(page, `document.querySelector('.shortcut-settings-button').click()`)
  await waitFor(page, `!!document.querySelector('.shortcut-settings-view')`)
  assert.equal(await evaluate(page, `document.querySelectorAll('.shortcut-item').length`), 12, '设置页应列出全部 12 个快捷键动作')
  assert.equal(await evaluate(page, `document.querySelectorAll('.shortcut-slot').length`), 24, '每个动作必须保留两个槽位')
  assert.ok((await evaluate(page, `document.querySelector('.workspace')?.getAttribute('aria-keyshortcuts') || ''`)).includes('F6'))
  assert.ok((await evaluate(page, `document.querySelector('.project-tab')?.getAttribute('aria-keyshortcuts') || ''`)).includes('Shift+F6'))

  // Conflict replacement, clearing, reset, persistence, and aria all project from the same config.
  await evaluate(page, `(() => {
    const slot = document.querySelector('.shortcut-slot[data-shortcut-action="focus.next"][data-shortcut-slot="1"]')
    slot.click()
    slot.focus()
  })()`)
  await pressChord(page, 'n', 'KeyN', 78, 1)
  await waitFor(page, `!!document.querySelector('.shortcut-conflict')`)
  await evaluate(page, `document.querySelector('.shortcut-conflict-replace').click()`)
  await waitFor(page, `(() => {
    const config = JSON.parse(localStorage.getItem('myserver.shortcuts.v2') || 'null')
    return config?.actions?.['terminal.new']?.[0] === null
      && config?.actions?.['focus.next']?.[1]?.code === 'KeyN'
      && config?.actions?.['focus.next']?.[1]?.alt === true
  })()`)
  assert.ok((await evaluate(page, `document.querySelector('.workspace')?.getAttribute('aria-keyshortcuts') || ''`)).includes('Alt+N'), 'aria-keyshortcuts 必须反映同源快捷键设置')

  await evaluate(page, `(() => {
    const slot = document.querySelector('.shortcut-slot[data-shortcut-action="focus.next"][data-shortcut-slot="1"]')
    slot.click()
    slot.focus()
  })()`)
  await pressChord(page, 'Backspace', 'Backspace', 8, 0)
  await waitFor(page, `JSON.parse(localStorage.getItem('myserver.shortcuts.v2') || 'null')?.actions?.['focus.next']?.[1] === null`)
  assert.ok(!(await evaluate(page, `document.querySelector('.workspace')?.getAttribute('aria-keyshortcuts') || ''`)).includes('Alt+N'))

  await evaluate(page, `document.querySelector('.shortcut-reset').click()`)
  await waitFor(page, `document.querySelector('.shortcut-reset')?.textContent?.includes('确认恢复默认')`)
  await evaluate(page, `document.querySelector('.shortcut-reset').click()`)
  await waitFor(page, `(() => {
    const config = JSON.parse(localStorage.getItem('myserver.shortcuts.v2') || 'null')
    return config?.version === 2
      && config?.actions?.['terminal.previous']?.[0]?.code === 'ArrowUp'
      && config?.actions?.['project.previous']?.[0]?.code === 'ArrowLeft'
      && config?.actions?.['focus.next']?.[0]?.code === 'F6'
      && config?.actions?.['focus.next']?.[1] === null
      && config?.actions?.['focus.previous']?.[0]?.code === 'F6'
      && config?.actions?.['focus.previous']?.[0]?.shift === true
      && config?.actions?.['terminal.new']?.[0]?.code === 'KeyN'
  })()`)
  const finalFocusAria = await evaluate(page, `document.querySelector('.workspace')?.getAttribute('aria-keyshortcuts') || ''`)
  assert.ok(finalFocusAria.includes('F6') && finalFocusAria.includes('Shift+F6'))
  await evaluate(page, `document.querySelector('.settings-modal .modal-close').click()`)
  await waitFor(page, `!document.querySelector('.settings-modal')`)
  await waitFor(page, `document.activeElement?.classList?.contains('settings-button')`)

  assert.equal(await evaluate(page, 'window.__myserverTerminalInputs.length'), inputCount, '快捷键操作不得产生终端输入')
  await evaluate(page, `document.querySelector('.terminal-host.visible .xterm-helper-textarea')?.focus()`)
  return {
    focusOrder: ['changes', 'terminal', 'terminalList', 'project'],
    forwardTrace: ['changes', 'terminal', 'terminalList', 'project', 'changes'],
    reverseTrace: ['changes', 'project', 'terminalList', 'terminal', 'changes'],
    projectSwitchTrace,
    emptyTerminal: { forward: ['changes', 'terminal(empty)', 'terminalList(empty)', 'project', 'changes'], reverse: true },
    singleProjectTerminal: singleTrace,
    repeatF6: true,
    ordinaryArrowReachedInput: true,
    imeCommittedOnce: true,
    menuFocusRestored: true,
    modalFocusTrappedAndRestored: true,
    shortcutCount: 24,
    conflictReplacement: true,
    clearBinding: true,
    resetDefaults: true,
    ariaUsesSameConfig: true,
    inputLeaked: false,
  }
}

async function pressChordAndSnapshot(page, key, code, virtualKey, modifiers) {
  await pressChord(page, key, code, virtualKey, modifiers)
  await sleep(30)
  return activeFocusSnapshot(page)
}

async function checkDiffFocus(page, diffRepoPath) {
  await page.cdp.send('Page.bringToFront')
  await openProjectThroughPicker(page, diffRepoPath)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(diffRepoPath)}`)
  await waitFor(page, `document.querySelector('.terminal-status')?.textContent?.includes('PTY 已就绪')`)
  await waitFor(page, `document.querySelectorAll('.sc-tree-row').length > 0`, 15_000)
  await evaluate(page, `document.querySelector('.sc-tree-row')?.click()`)
  await waitFor(page, `!!document.querySelector('.diff-pane') && getComputedStyle(document.querySelector('.diff-pane')).display !== 'none'`)
  await waitFor(page, `!!document.querySelector('.diff-back')`)
  await evaluate(page, `document.querySelector('.diff-back')?.focus()`)
  const diffBefore = await activeFocusSnapshot(page)
  assert.equal(diffBefore.view, 'diff')
  assert.equal(diffBefore.region, 'terminal')
  assert.equal(diffBefore.key, 'diff:back')

  await pressChord(page, 'F6', 'F6', 117, 0)
  await waitFocusRegion(page, 'terminalList')
  assert.equal((await activeFocusSnapshot(page)).view, 'diff', 'FocusRegion 离开主内容区不应关闭差异视图')
  await pressChord(page, 'F6', 'F6', 117, 8)
  const returnedToMain = await waitFocusRegion(page, 'terminal')
  assert.equal(returnedToMain.view, 'diff')
  assert.equal(returnedToMain.key, 'diff:back', '差异视图中的 terminal 区域应聚焦安全锚点')

  await pressChord(page, 'ArrowRight', 'ArrowRight', 39, 2)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(workspace)}`)
  const afterProjectSwitch = await waitFocusRegion(page, 'terminal')
  assert.equal(afterProjectSwitch.view, 'terminal', '切换项目必须使失效的差异选择回到终端视图')
  assert.ok(afterProjectSwitch.cls.includes('xterm-helper-textarea'))

  await evaluate(page, `document.querySelector('.project-tab[data-project-path=${JSON.stringify(diffRepoPath)}]')?.click()`)
  await waitFor(page, `document.querySelector('.project-tab.active')?.dataset.projectPath === ${JSON.stringify(diffRepoPath)}`)
  await waitFor(page, `document.querySelectorAll('.sc-tree-row').length > 0`, 15_000)
  await evaluate(page, `document.querySelector('.sc-tree-row')?.click()`)
  await waitFor(page, `!!document.querySelector('.monaco-editor textarea')`, 15_000)
  await sleep(250)
  await evaluate(page, `document.querySelector('.monaco-editor textarea')?.focus()`)
  await waitFor(page, `document.activeElement?.classList?.contains('ime-text-area')`)
  await pressChord(page, 'ArrowRight', 'ArrowRight', 39, 2)
  await sleep(100)
  assert.equal(await evaluate(page, `document.querySelector('.project-tab.active')?.dataset.projectPath`), diffRepoPath, 'Monaco 输入框内的快捷键应被输入目标过滤')

  await evaluate(page, `Array.from(document.querySelectorAll('.project-tab'))
    .find(tab => tab.dataset.projectPath === ${JSON.stringify(diffRepoPath)})
    ?.querySelector('.tab-close')?.click()`)
  await waitFor(page, `document.querySelectorAll('.project-tab').length === 1`)
  return {
    focusRegionIndependentFromView: true,
    terminalRegionFocusesDiffAnchor: true,
    projectSwitchClosesInvalidDiff: true,
    monacoInputBlocksShortcut: true,
  }
}

async function checkGitBatchSelection(page, repo) {
  const git = (...args) => {
    const result = spawnSync('git', ['-C', repo, ...args], { encoding: 'utf8' })
    assert.equal(result.status, 0, result.stderr)
    return result.stdout
  }
  const file = path => `[data-git-group="change"] [data-path="${path}"]`
  const stage = '[data-group-action="stage"]'
  const discard = '[data-group-action="discard"]'
  const click = async (selector, modifiers = 0) => {
    const point = await evaluate(page, `(() => {
      const button = document.querySelector(${JSON.stringify(selector)})
      button.scrollIntoView({ block: 'nearest' })
      const bounds = button.getBoundingClientRect()
      return { x: bounds.x + bounds.width / 2, y: bounds.y + bounds.height / 2 }
    })()`)
    await page.cdp.send('Input.dispatchMouseEvent', { ...point, type: 'mouseMoved', modifiers })
    await page.cdp.send('Input.dispatchMouseEvent', { ...point, type: 'mousePressed', button: 'left', clickCount: 1, modifiers })
    await page.cdp.send('Input.dispatchMouseEvent', { ...point, type: 'mouseReleased', button: 'left', clickCount: 1, modifiers })
  }
  const waitTitle = (selector, title) => waitFor(
    page, `document.querySelector(${JSON.stringify(selector)})?.title === ${JSON.stringify(title)}`,
  )

  await writeFile(join(repo, 'a.txt'), 'include\n')
  git('add', '--intent-to-add', 'a.txt')
  await writeFile(join(repo, 'b.txt'), 'exclude\n')
  await openProjectThroughPicker(page, repo)
  await waitTitle(stage, '暂存全部更改（3）')
  await page.cdp.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 0, y: 0 })
  const alwaysVisible = [discard, ...['stage', 'discard'].map(action => `${file('tracked.txt')} [data-row-action="${action}"]`)]
  await waitFor(page, `${JSON.stringify(alwaysVisible)}.every(selector => {
    const button = document.querySelector(selector)
    return button && Array.from([button, button.parentElement]).every(element => getComputedStyle(element).opacity === '1')
  })`)
  const stageButtons = [stage, ...['tracked.txt', 'a.txt'].map(path => `${file(path)} [data-row-action="stage"]`)]
  const [bulkCenter, ...rowCenters] = await evaluate(page, `${JSON.stringify(stageButtons)}.map(selector => {
    const { left, width } = document.querySelector(selector).querySelector('svg').getBoundingClientRect()
    return left + width / 2
  })`)
  assert.deepEqual(rowCenters, [bulkCenter, bulkCenter], '单文件暂存应与批量暂存同列对齐')
  await click(`${file('a.txt')} .sc-tree-main`)
  await click(`${file('tracked.txt')} .sc-tree-main`, process.platform === 'darwin' ? 4 : 2)
  await waitTitle(stage, '暂存所选更改（2）')
  await click(stage)
  await waitFor(page, `document.querySelector('.sc-action-feedback')?.textContent.includes('已暂存 2 个更改')`)
  assert.equal(git('diff', '--cached', '--name-only'), 'a.txt\ntracked.txt\n')
  assert.equal(await readFile(join(repo, 'b.txt'), 'utf8'), 'exclude\n')

  await writeFile(join(repo, 'c.txt'), 'discard\n')
  await writeFile(join(repo, 'tracked.txt'), 'after stage\n')
  await click('.pane-heading button[title="刷新 Git 状态"]')
  await waitTitle(discard, '丢弃全部更改（3）')
  await click(`${file('c.txt')} .sc-tree-main`)
  await click(`${file('tracked.txt')} .sc-tree-main`, 8)
  await waitTitle(discard, '丢弃所选更改（2）')
  await click(discard)
  await waitFor(page, `document.querySelector('#sc-discard-title')?.textContent === '丢弃所选更改？'`)
  await click('.sc-discard-cancel')
  assert.equal(await readFile(join(repo, 'tracked.txt'), 'utf8'), 'after stage\n')
  await click(discard)
  await click('.sc-discard-confirm')
  await waitFor(page, `document.querySelector('.sc-action-feedback')?.textContent.includes('已丢弃 2 个工作区更改')`)
  assert.equal(git('status', '--short'), 'A  a.txt\nM  tracked.txt\n?? b.txt\n')
  assert.equal(await readFile(join(repo, 'tracked.txt'), 'utf8'), 'after\n')
  assert.equal(await readFile(join(repo, 'b.txt'), 'utf8'), 'exclude\n')

  await evaluate(page, `document.querySelector('.project-tab.active .tab-close')?.click()`)
  await waitFor(page, `document.querySelectorAll('.project-tab').length === 1`)
  return true
}

function readLocalTermsExpression() {
  return `Array.from(document.querySelectorAll('.term-item')).map(item => ({
    key: item.getAttribute('data-term-key'),
    label: item.querySelector('.term-title')?.getAttribute('title') || item.textContent,
    ariaLabel: item.getAttribute('aria-label'),
  }))`
}

function readRemoteOptionsExpression() {
  return `Array.from(document.querySelectorAll('#remote-session-select option')).map(option => ({
    value: option.value,
    label: option.textContent?.trim() || '',
    disabled: option.disabled,
  }))`
}

async function apiSnapshot(page) {
  return evaluate(page, `fetch('/api/remote/sessions', {
    headers: { Authorization: 'Bearer ' + sessionStorage.getItem('myserver.session-token') },
    cache: 'no-store',
  }).then(response => response.json())`)
}

function assertSnapshotShape(snapshot, label) {
  assert.ok(typeof snapshot.epoch === 'string' && snapshot.epoch.length > 0, `${label}: 缺少 epoch`)
  assert.ok(Number.isSafeInteger(snapshot.revision) && snapshot.revision >= 0, `${label}: 缺少 revision`)
  assert.ok(Array.isArray(snapshot.sessions), `${label}: 缺少 sessions`)
  const ids = snapshot.sessions.map(session => session.id)
  assert.equal(new Set(ids).size, ids.length, `${label}: 同一服务端会话 ID 不能重复`)
  for (const session of snapshot.sessions) {
    assert.ok(Number.isSafeInteger(session.revision) && session.revision >= 1, `${label}: 会话缺少 revision`)
  }
}

async function localRename(page, termKey, label) {
  const startedAt = Date.now()
  await evaluate(page, `(() => {
    const item = document.querySelector(${JSON.stringify(`[data-term-key="${termKey}"]`)})
    if (!item) throw new Error('未找到要重命名的终端')
    const rect = item.getBoundingClientRect()
    item.dispatchEvent(new MouseEvent('contextmenu', {
      bubbles: true, cancelable: true, button: 2,
      clientX: rect.left + 20, clientY: rect.top + 10,
    }))
    return true
  })()`)
  await waitFor(page, `!!document.querySelector('.terminal-context-menu')`)
  await evaluate(page, `(() => {
    const button = Array.from(document.querySelectorAll('.terminal-context-menu button'))
      .find(item => item.textContent?.includes('重命名'))
    if (!button) throw new Error('未找到重命名菜单项')
    button.click()
    return true
  })()`)
  await waitFor(page, `!!document.querySelector('.term-rename-input')`)
  await evaluate(page, `(() => {
    const input = document.querySelector('.term-rename-input')
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set
    setter.call(input, ${JSON.stringify(label)})
    input.dispatchEvent(new Event('input', { bubbles: true }))
    input.dispatchEvent(new KeyboardEvent('keydown', {
      key: 'Enter', code: 'Enter', bubbles: true, cancelable: true,
    }))
    return true
  })()`)
  return startedAt
}

async function localSelectAndEnd(page, termKey) {
  const startedAt = Date.now()
  await evaluate(page, `(() => {
    const item = document.querySelector(${JSON.stringify(`[data-term-key="${termKey}"]`)})
    if (!item) throw new Error('未找到要结束的终端')
    item.click()
    return true
  })()`)
  await waitFor(page, `!!document.querySelector('.end-action')`)
  await evaluate(page, `document.querySelector('.end-action').click()`)
  return startedAt
}

async function remoteCreate(page) {
  const startedAt = await evaluate(page, `(() => {
    const select = document.querySelector('#remote-session-select')
    if (!select) throw new Error('远程终端选择器不存在')
    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set
    setter.call(select, '__new')
    const at = Date.now()
    select.dispatchEvent(new Event('change', { bubbles: true }))
    return at
  })()`)
  return startedAt
}

function parseLifecycleFrames(page) {
  return page.cdp.events
    .filter(event => event.method === 'Network.webSocketFrameReceived')
    .map(event => {
      const payload = event.params?.response?.payloadData || ''
      let message
      try { message = JSON.parse(payload) } catch { return null }
      if (!message?.type?.startsWith('session_') && message?.type !== 'ready') return null
      return {
        at: new Date(event.receivedAt ?? Date.now()).toISOString(),
        requestId: event.params.requestId,
        message,
      }
    })
    .filter(Boolean)
}

function parseSentCreateRequest(page) {
  for (const event of [...page.cdp.events].reverse()) {
    if (event.method !== 'Network.webSocketFrameSent') continue
    const payload = event.params?.response?.payloadData || ''
    try {
      const message = JSON.parse(payload)
      if (message.type === 'auth' && typeof message.createRequestId === 'string') return message
    } catch {}
  }
  return null
}

const browserPath = commandPath()
const serverExecutable = join(workspace, 'target/debug', process.platform === 'win32' ? 'myserver.exe' : 'myserver')
if (!skipBuild) {
  run('cargo', ['build', '--bins'], { cwd: workspace })
  run('npm', ['run', 'build'], { cwd: frontendDir })
}
assert.ok(existsSync(serverExecutable), '请先构建 Rust 服务')
assert.ok(existsSync(join(frontendDir, 'dist/index.html')), '请先构建前端')

const localPort = await freePort()
const lanPort = await freePort()
const debugPort = await freePort()
const configDir = await mkdtemp(join(tmpdir(), 'myserver-e2e-config-'))
const profileDir = await mkdtemp(join(tmpdir(), 'myserver-e2e-chrome-'))
const diffFixtureParent = await mkdtemp(join(tmpdir(), 'myserver-e2e-git-'))
const diffFixtureRepo = join(diffFixtureParent, 'focus-diff-repo')
await mkdir(diffFixtureRepo)
await writeFile(join(diffFixtureRepo, 'tracked.txt'), 'before\n')
run('git', ['init', '-q', diffFixtureRepo])
run('git', ['-C', diffFixtureRepo, '-c', 'user.name=E2E', '-c', 'user.email=e2e@example.invalid', 'add', 'tracked.txt'])
run('git', ['-C', diffFixtureRepo, '-c', 'user.name=E2E', '-c', 'user.email=e2e@example.invalid', 'commit', '-q', '-m', 'fixture'])
await writeFile(join(diffFixtureRepo, 'tracked.txt'), 'after\n')
const result = {
  startedAt: new Date().toISOString(),
  environment: { workspace, diffFixtureRepo, localPort, lanPort, browserPath },
  timings: {},
  browserMessages: {},
  snapshots: {},
  checks: {},
}

let server
let chrome
let localToken
try {
  server = spawn(serverExecutable, [
    '--http',
    '--listen', `127.0.0.1:${localPort}`,
    '--web-root', join(frontendDir, 'dist'),
  ], {
    cwd: workspace,
    env: {
      ...process.env,
      MYSERVER_CONFIG_DIR: configDir,
      MYSERVER_LAN_PORT: String(lanPort),
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  const pin = await waitForServer(server)
  await waitHttp(`http://127.0.0.1:${localPort}/`)
  const localSession = await fetch(`http://127.0.0.1:${localPort}/api/local/session`, {
    method: 'POST',
  })
  assert.ok(localSession.ok, '无法创建验收用本机会话令牌')
  localToken = (await localSession.json()).token
  const projectRoot = await fetch(`http://127.0.0.1:${localPort}/api/local/project-roots`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${localToken}`, 'Content-Type': 'application/json' },
    body: JSON.stringify({ path: workspace }),
  })
  assert.ok(projectRoot.ok, '无法授权验收工作目录')
  const diffProjectRoot = await fetch(`http://127.0.0.1:${localPort}/api/local/project-roots`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${localToken}`, 'Content-Type': 'application/json' },
    body: JSON.stringify({ path: diffFixtureParent }),
  })
  assert.ok(diffProjectRoot.ok, '无法授权差异视图夹具目录')

  chrome = spawn(browserPath, [
    '--headless=new',
    '--no-sandbox',
    '--disable-gpu',
    '--disable-dev-shm-usage',
    '--window-size=1440,1000',
    `--remote-debugging-port=${debugPort}`,
    `--user-data-dir=${profileDir}`,
    'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe'] })
  await waitHttp(`http://127.0.0.1:${debugPort}/json/version`)

  const localSeed = `(() => {
    if (location.origin !== ${JSON.stringify(`http://127.0.0.1:${localPort}`)} || location.pathname !== '/') return
    if (sessionStorage.getItem('__e2e_seeded')) return
    sessionStorage.setItem('__e2e_seeded', '1')
    localStorage.setItem('myserver.projects', JSON.stringify([{
      path: ${JSON.stringify(workspace)},
      name: 'myserver',
      terms: [{
        key: 'local-1',
        label: '本机终端',
        fallbackLabel: '终端 1',
        autoLabel: '',
        pinned: true,
      }],
    }]))
    localStorage.setItem('myserver.active-path', ${JSON.stringify(workspace)})
  })()`

  const localTab1 = await newPage(
    debugPort,
    `http://127.0.0.1:${localPort}/`,
    { initScripts: [terminalInputRecorder, trackWebSocketsScript, `(${installTerminalFailureProbe.toString()})()`, localSeed] },
  )
  await waitFor(localTab1, `document.querySelectorAll('.term-item').length === 1`)
  await waitFor(localTab1, `!!sessionStorage.getItem('myserver.session-token')`)
  await waitFor(localTab1, `document.querySelector('.local-state')?.textContent?.includes('PIN')`)
  await waitFor(localTab1, `document.querySelector('.terminal-status')?.textContent?.includes('PTY 已就绪')`)
  await sleep(250)

  await evaluate(localTab1, `(() => {
    const socket = window.__trackedWebSockets.find(socket =>
      new URL(socket.url).pathname === '/ws' && socket.readyState === WebSocket.OPEN)
    socket.send(JSON.stringify({ type: 'input', data: ${JSON.stringify(`echo ${terminalSelectionMarker}\r`)} }))
  })()`)
  await assertTerminalRowRendering(localTab1, '.terminal-host.visible')
  result.checks.localTerminalRowRendering = true

  if (process.platform === 'win32') {
    await localTab1.cdp.send('Page.bringToFront')
    await waitFor(localTab1, 'document.hasFocus()')
    const ready = parseLifecycleFrames(localTab1)
      .map(frame => frame.message)
      .find(message => message.type === 'ready' && message.sessionId === 1)
    assert.equal(ready?.pty?.backend, 'conpty', 'Windows sessions must report the ConPTY backend')
    if (ready.pty.buildNumber !== undefined) {
      assert.ok(Number.isSafeInteger(ready.pty.buildNumber) && ready.pty.buildNumber > 0)
    }
    result.checks.windowsPtyReady = ready.pty

    await localTab1.cdp.send('Browser.grantPermissions', {
      origin: `http://127.0.0.1:${localPort}`,
      permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'],
    })
    await evaluate(localTab1, `document.querySelector('.xterm-helper-textarea')?.focus()`)

    const ctrlVPaste = 'echo MYSERVER_CLIPBOARD_CTRL_V\r'
    await evaluate(localTab1, `navigator.clipboard.writeText(${JSON.stringify(ctrlVPaste)})`)
    let inputCount = await evaluate(localTab1, 'window.__myserverTerminalInputs.length')
    // Match ChromeDriver's edit command for a synthetic Ctrl+V. Chromium runs
    // it only if xterm leaves the key's default action enabled.
    await pressChord(localTab1, 'v', 'KeyV', 86, 2, ['Paste'])
    await waitFor(localTab1, `window.__myserverTerminalInputs.slice(${inputCount}).join('').includes('MYSERVER_CLIPBOARD_CTRL_V')`)
    await waitFor(localTab1, `Array.from(document.querySelectorAll('.xterm-rows > div')).some(row => row.textContent?.includes('MYSERVER_CLIPBOARD_CTRL_V'))`)
    let inputText = await evaluate(localTab1, `window.__myserverTerminalInputs.slice(${inputCount}).join('')`)
    assert.equal(inputText.split('MYSERVER_CLIPBOARD_CTRL_V').length - 1, 1, 'Ctrl+V must paste once')
    assert.ok(!inputText.includes('\x16'), 'Ctrl+V must not send the raw terminal control character')

    inputCount = await evaluate(localTab1, 'window.__myserverTerminalInputs.length')
    await pressChord(localTab1, 'c', 'KeyC', 67, 2)
    await waitFor(localTab1, `window.__myserverTerminalInputs.slice(${inputCount}).join('').includes('\\u0003')`)

    const shiftInsertPaste = 'echo MYSERVER_CLIPBOARD_SHIFT_INSERT\r'
    await evaluate(localTab1, `navigator.clipboard.writeText(${JSON.stringify(shiftInsertPaste)})`)
    inputCount = await evaluate(localTab1, 'window.__myserverTerminalInputs.length')
    await pressChord(localTab1, 'Insert', 'Insert', 45, 8)
    await waitFor(localTab1, `window.__myserverTerminalInputs.slice(${inputCount}).join('').includes('MYSERVER_CLIPBOARD_SHIFT_INSERT')`)
    await waitFor(localTab1, `Array.from(document.querySelectorAll('.xterm-rows > div')).some(row => row.textContent?.includes('MYSERVER_CLIPBOARD_SHIFT_INSERT'))`)
    inputText = await evaluate(localTab1, `window.__myserverTerminalInputs.slice(${inputCount}).join('')`)
    assert.equal(inputText.split('MYSERVER_CLIPBOARD_SHIFT_INSERT').length - 1, 1, 'Shift+Insert must paste once')

    await evaluate(localTab1, "navigator.clipboard.writeText('clipboard-before-copy')")
    await selectTerminalMarker(localTab1, 'MYSERVER_CLIPBOARD_SHIFT_INSERT')
    inputCount = await evaluate(localTab1, 'window.__myserverTerminalInputs.length')
    await pressChord(localTab1, 'Insert', 'Insert', 45, 2)
    await waitFor(localTab1, `navigator.clipboard.readText().then(value => value.includes('MYSERVER_CLIPBOARD_SHIFT_INSERT'))`)
    assert.equal(await evaluate(localTab1, 'window.__myserverTerminalInputs.length'), inputCount, 'Ctrl+Insert must copy without sending terminal input')
    result.checks.windowsTerminalClipboard = ['Ctrl+V', 'Ctrl+C', 'Ctrl+Insert', 'Shift+Insert']
  }
  result.checks.terminalConnectionToasts = await checkTerminalConnectionToasts(localTab1)
  result.checks.keyboardShortcuts = await checkKeyboardShortcuts(localTab1)
  result.checks.diffFocus = await checkDiffFocus(localTab1, diffFixtureRepo)
  result.checks.gitBatchSelection = await checkGitBatchSelection(localTab1, diffFixtureRepo)
  await evaluate(localTab1, `(async () => {
    await fetch('/api/local/projects', {
      method: 'POST',
      headers: { Authorization: 'Bearer ' + sessionStorage.getItem('myserver.session-token'), 'Content-Type': 'application/json' },
      body: JSON.stringify({ projects: [{ path: ${JSON.stringify(workspace)} }], activePath: ${JSON.stringify(workspace)} }),
    })
    const response = await fetch('/api/remote/settings', {
      method: 'PUT',
      headers: { Authorization: 'Bearer ' + sessionStorage.getItem('myserver.session-token'), 'Content-Type': 'application/json' },
      body: JSON.stringify({ enabled: true }),
    })
    if (!response.ok) throw new Error('无法开启测试 LAN 服务')
    return response.json()
  })()`)
  await waitHttp(`http://127.0.0.1:${lanPort}/remote`)
  const initialSnapshot = await apiSnapshot(localTab1)
  assertSnapshotShape(initialSnapshot, 'initial')
  assert.equal(initialSnapshot.sessions.length, 1)
  assert.ok(initialSnapshot.epoch)
  assert.ok(initialSnapshot.revision >= 1)
  result.snapshots.initial = initialSnapshot

  const localTab2 = await newPage(
    debugPort,
    `http://127.0.0.1:${localPort}/`,
    { initScripts: [trackWebSocketsScript] },
  )
  await waitFor(localTab2, `document.querySelectorAll('.term-item').length === 1`)
  await waitFor(localTab2, `!!sessionStorage.getItem('myserver.session-token')`)
  await sleep(250)
  const afterSecondTab = await apiSnapshot(localTab1)
  assertSnapshotShape(afterSecondTab, 'afterSecondTab')
  assert.equal(afterSecondTab.sessions.length, 1, '第二个本机标签页不能创建重复会话')
  result.checks.secondLocalTabReusesServerSession = true

  const phoneUserAgent = 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0 Mobile Safari/537.36'
  const remote = await newPage(
    debugPort,
    `http://127.0.0.1:${lanPort}/remote`,
    { userAgent: phoneUserAgent, initScripts: [trackWebSocketsScript] },
  )
  await waitFor(remote, `!!document.querySelector('#remote-pin-input')`)
  await evaluate(remote, `(() => {
    const input = document.querySelector('#remote-pin-input')
    input.value = ${JSON.stringify(pin)}
    input.dispatchEvent(new Event('input', { bubbles: true }))
    document.querySelector('.remote-pair-form').requestSubmit()
    return true
  })()`)
  await waitFor(remote, `document.querySelector('.remote-pair-state')?.textContent?.includes('已配对')`)
  await waitFor(remote, `!!document.querySelector('#remote-session-select')`)
  await waitFor(remote, `${readRemoteOptionsExpression()}.some(option => option.value === '1')`)
  await evaluate(remote, `(() => {
    const picker = document.querySelector('#remote-session-select')
    picker.value = '1'
    picker.dispatchEvent(new Event('change', { bubbles: true }))
  })()`)
  await assertTerminalRowRendering(remote, '.remote-terminal-host')
  result.checks.remoteTerminalRowRendering = true

  const createStartedAt = await remoteCreate(remote)
  await waitFor(localTab1, `document.querySelectorAll('.term-item').length === 2`)
  await waitFor(localTab2, `document.querySelectorAll('.term-item').length === 2`)
  const createVisibleAt = Date.now()
  const afterRemoteCreate = await apiSnapshot(localTab1)
  assertSnapshotShape(afterRemoteCreate, 'afterRemoteCreate')
  const remoteCreated = afterRemoteCreate.sessions.find(session => session.id !== 1)
  assert.ok(remoteCreated, '远程创建后服务端应出现第二个会话')
  result.timings.remoteCreateToLocalVisibleMs = createVisibleAt - createStartedAt
  result.snapshots.afterRemoteCreate = afterRemoteCreate
  const selectedAfterRemoteCreate = await evaluate(localTab1, `document.querySelector('.term-item.selected')?.getAttribute('data-term-key') || ''`)
  assert.equal(selectedAfterRemoteCreate, 'local-1', '远程创建不应擅自切换本机选中终端')
  result.checks.phoneCreateVisibleWithoutRefresh = {
    selectedTermKey: selectedAfterRemoteCreate,
    localTab1Terms: await evaluate(localTab1, readLocalTermsExpression()),
    localTab2Terms: await evaluate(localTab2, readLocalTermsExpression()),
    remoteOptions: await evaluate(remote, readRemoteOptionsExpression()),
    sessionId: remoteCreated.id,
  }

  const sentCreate = parseSentCreateRequest(remote)
  assert.ok(sentCreate?.createRequestId, '远程 UI 创建必须发送 createRequestId')
  assert.equal(sentCreate.deviceKind, 'phone')
  const duplicateReady = await evaluate(remote, `new Promise((resolveReady, rejectReady) => {
    const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/ws')
    ws.onopen = () => ws.send(JSON.stringify({
      type: 'auth',
      token: sessionStorage.getItem('myserver.session-token'),
      cwd: ${JSON.stringify(workspace)},
      createRequestId: ${JSON.stringify(sentCreate.createRequestId)},
      deviceKind: 'phone',
    }))
    ws.onmessage = event => {
      if (typeof event.data !== 'string') return
      const message = JSON.parse(event.data)
      if (message.type === 'ready') {
        ws.onmessage = null
        setTimeout(() => ws.close(), 0)
        resolveReady(message)
      }
    }
    ws.onerror = () => rejectReady(new Error('duplicate create request ws failed'))
  })`)
  assert.equal(duplicateReady.sessionId, remoteCreated.id, '相同 createRequestId 必须复用同一个服务端会话')
  await sleep(200)
  assert.equal((await apiSnapshot(localTab1)).sessions.length, 2)
  assert.equal(await evaluate(localTab1, `document.querySelectorAll('.term-item').length`), 2)
  const optionsAfterDuplicate = await evaluate(remote, readRemoteOptionsExpression())
  assert.equal(
    optionsAfterDuplicate.filter(option => option.value === String(remoteCreated.id)).length,
    1,
    '重复 createRequestId 不能在选择框中产生重复会话',
  )
  result.checks.duplicateCreateRequestConvergesToSameServerId = {
    requestId: sentCreate.createRequestId,
    sessionId: duplicateReady.sessionId,
  }

  const remoteTermKey = `server-session-${remoteCreated.id}`
  const renamedLabel = '手机终端'
  await localTab1.cdp.send('Page.bringToFront')
  const renameStartedAt = await localRename(localTab1, remoteTermKey, renamedLabel)
  await waitFor(localTab1, `${readLocalTermsExpression()}.some(term => term.label === ${JSON.stringify(renamedLabel)})`)
  await waitFor(localTab2, `${readLocalTermsExpression()}.some(term => term.label === ${JSON.stringify(renamedLabel)})`)
  await waitFor(remote, `${readRemoteOptionsExpression()}.some(option => option.label === ${JSON.stringify(renamedLabel)})`)
  const renameVisibleAt = Date.now()
  const afterRename = await apiSnapshot(localTab1)
  assertSnapshotShape(afterRename, 'afterRename')
  assert.equal(afterRename.sessions.find(session => session.id === remoteCreated.id)?.label, renamedLabel)
  result.timings.renameToRemoteVisibleMs = renameVisibleAt - renameStartedAt
  result.snapshots.afterRename = afterRename
  result.checks.renameVisibleAcrossTabsAndPhone = true

  // 让本机标签页 2 的 /ws/events 真正断开；此时它保留旧集合。
  await localTab2.cdp.send('Network.emulateNetworkConditions', {
    offline: true,
    latency: 0,
    downloadThroughput: 0,
    uploadThroughput: 0,
    connectionType: 'none',
  })
  const closedTab2EventSockets = await evaluate(localTab2, `(() => {
    const sockets = (window.__trackedWebSockets || []).filter(socket => socket.url.endsWith('/ws/events'))
    for (const socket of sockets) socket.close()
    return sockets.length
  })()`)
  assert.ok(closedTab2EventSockets >= 1, '标签页 2 应存在事件 WebSocket')
  await sleep(500)

  // 标签页 2 离线期间：远程创建并改名一个新会话，同时结束原远程会话。
  const offlineCreateStartedAt = await remoteCreate(remote)
  await waitFor(localTab1, `document.querySelectorAll('.term-item').length === 3`)
  const afterOfflineCreate = await apiSnapshot(localTab1)
  assertSnapshotShape(afterOfflineCreate, 'afterOfflineCreate')
  const offlineCreated = afterOfflineCreate.sessions.find(session => session.id !== 1 && session.id !== remoteCreated.id)
  assert.ok(offlineCreated, '离线期间创建的新会话应存在于服务端')
  await waitFor(remote, `${readRemoteOptionsExpression()}.some(option => option.value === ${JSON.stringify(String(offlineCreated.id))})`)
  const offlineTermKey = `server-session-${offlineCreated.id}`
  await localRename(localTab1, offlineTermKey, '离线补齐')
  await waitFor(localTab1, `${readLocalTermsExpression()}.some(term => term.label === '离线补齐')`)
  await waitFor(remote, `${readRemoteOptionsExpression()}.some(option => option.label === '离线补齐')`)

  const endOldStartedAt = await localSelectAndEnd(localTab1, remoteTermKey)
  await waitFor(localTab1, `!document.querySelector(${JSON.stringify(`[data-term-key="${remoteTermKey}"]`)})`)
  await waitFor(remote, `!${readRemoteOptionsExpression()}.some(option => option.value === ${JSON.stringify(String(remoteCreated.id))})`)
  await sleep(100)
  const staleTab2BeforeReconnect = await evaluate(localTab2, readLocalTermsExpression())
  assert.equal(staleTab2BeforeReconnect.length, 2, '离线标签页在重连前应保留旧集合')
  assert.ok(staleTab2BeforeReconnect.some(term => term.key === remoteTermKey), '离线标签页尚未收到结束事件')

  await localTab2.cdp.send('Network.emulateNetworkConditions', {
    offline: false,
    latency: 0,
    downloadThroughput: -1,
    uploadThroughput: -1,
    connectionType: 'wifi',
  })
  await localTab2.cdp.send('Page.bringToFront')
  const reconnectStartedAt = await evaluate(localTab2, `(() => {
    document.dispatchEvent(new Event('visibilitychange'))
    window.dispatchEvent(new Event('online'))
    return Date.now()
  })()`)
  await waitFor(
    localTab2,
    `document.querySelector(${JSON.stringify(`[data-term-key="${offlineTermKey}"]`)}) && !document.querySelector(${JSON.stringify(`[data-term-key="${remoteTermKey}"]`)}) && ${readLocalTermsExpression()}.some(term => term.label === '离线补齐')`,
    15_000,
  )
  const reconnectConvergedAt = Date.now()
  const afterReconnect = await apiSnapshot(localTab1)
  assertSnapshotShape(afterReconnect, 'afterReconnect')
  const tab1AfterReconnect = await evaluate(localTab1, readLocalTermsExpression())
  const tab2AfterReconnect = await evaluate(localTab2, readLocalTermsExpression())
  const identity = terms => terms.map(term => `${term.key}:${term.label}`).sort()
  assert.deepEqual(identity(tab2AfterReconnect), identity(tab1AfterReconnect), '两个本机标签页最终应投影到同一会话集合')
  result.timings.reconnectConvergenceMs = reconnectConvergedAt - reconnectStartedAt
  result.timings.offlineCreateToLocal1VisibleMs = Date.now() - offlineCreateStartedAt
  result.snapshots.afterReconnect = afterReconnect
  result.checks.reconnectFillsAddsAndRemovals = {
    tab2Before: staleTab2BeforeReconnect,
    tab2After: tab2AfterReconnect,
    tab1After: tab1AfterReconnect,
    serverIds: afterReconnect.sessions.map(session => session.id),
  }

  // 最终结束新会话，验证结束操作同步到剩余本机标签页和手机。
  const endOfflineCreatedAt = await localSelectAndEnd(localTab1, offlineTermKey)
  await waitFor(localTab1, `document.querySelectorAll('.term-item').length === 1`)
  await waitFor(localTab2, `document.querySelectorAll('.term-item').length === 1`)
  await waitFor(remote, `!${readRemoteOptionsExpression()}.some(option => option.value === ${JSON.stringify(String(offlineCreated.id))})`)
  const finalEndVisibleAt = Date.now()
  const finalSnapshot = await apiSnapshot(localTab1)
  assertSnapshotShape(finalSnapshot, 'final')
  assert.deepEqual(finalSnapshot.sessions.map(session => session.id), [1])
  assert.equal(await evaluate(localTab1, `document.querySelectorAll('.term-item').length`), 1)
  assert.equal(await evaluate(localTab2, `document.querySelectorAll('.term-item').length`), 1)
  result.timings.endToAllClientsMs = finalEndVisibleAt - endOfflineCreatedAt
  result.snapshots.final = finalSnapshot
  result.checks.endVisibleAcrossAllClients = true
  result.checks.localSessionConnectionToast = await checkLocalSessionConnectionToast(
    debugPort,
    `http://127.0.0.1:${localPort}/`,
  )

  result.browserMessages = {
    localTab1: parseLifecycleFrames(localTab1),
    localTab2: parseLifecycleFrames(localTab2),
    remote: parseLifecycleFrames(remote),
    tab2WebSocketLifecycle: localTab2.cdp.events
      .filter(event => event.method?.startsWith('Network.webSocket'))
      .map(event => ({
        method: event.method,
        at: new Date(event.receivedAt).toISOString(),
        url: event.params?.url,
        requestId: event.params?.requestId,
      })),
  }
  for (const [name, frames] of Object.entries({
    localTab1: result.browserMessages.localTab1,
    localTab2: result.browserMessages.localTab2,
    remote: result.browserMessages.remote,
  })) {
    const types = new Set(frames.map(frame => frame.message.type))
    assert.ok(types.has('session_snapshot'), `${name} 未收到 session_snapshot`)
    assert.ok(types.has('session_upsert'), `${name} 未收到 session_upsert`)
    assert.ok(types.has('session_removed'), `${name} 未收到 session_removed`)
    assert.ok(frames.some(frame => typeof frame.message.revision === 'number'), `${name} 事件缺少 revision`)
  }
  assert.ok(
    result.browserMessages.localTab1.some(frame => frame.message.type === 'session_snapshot' && frame.message.epoch),
    '快照缺少 epoch',
  )
  result.checks.lifecycleFramesObserved = true
  result.finishedAt = new Date().toISOString()

  const json = JSON.stringify(result, null, 2)
  if (outputPath) await writeFile(outputPath, json + '\n', 'utf8')
  console.log(json)
} finally {
  try { chrome?.kill('SIGTERM') } catch {}
  if (server && localToken) {
    try {
      await fetch(`http://127.0.0.1:${localPort}/api/local/shutdown`, {
        method: 'POST',
        headers: { Authorization: `Bearer ${localToken}` },
      })
      await Promise.race([
        new Promise(resolveExit => server.once('exit', resolveExit)),
        sleep(6000),
      ])
    } catch {}
  }
  try { server?.kill('SIGTERM') } catch {}
  await sleep(250)
  await rm(profileDir, { recursive: true, force: true }).catch(() => {})
  await rm(configDir, { recursive: true, force: true }).catch(() => {})
  await rm(diffFixtureParent, { recursive: true, force: true }).catch(() => {})
}
