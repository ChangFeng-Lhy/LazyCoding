<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { FitAddon } from '@xterm/addon-fit'
import { Terminal } from '@xterm/xterm'
import { createBurstScheduler, type BurstScheduler } from '../burstScheduler'
import {
  clearSessionToken,
  createRemoteAuthMessage,
  currentDeviceKind,
  deviceKindLabel,
  readQuickballEnabled,
  readQuickballPosition,
  readSessionToken,
  remoteCloseState,
  remoteMessageEffect,
  sanitizePinInput,
  sendQuickKey,
  writeQuickballEnabled,
  writeQuickballPosition,
  writeSessionToken,
  type QuickKey,
  type QuickballPosition,
} from '../remoteTerminal'
import { BRAND_MARK, BRAND_MARK_COLORS, BRAND_MARK_VIEWBOX } from '../brandMark'

type RemoteSession = {
  id: number
  label: string
  directory: string
  status: 'online'
}

type ControlMessage = {
  ownerName?: string | null
  youControl?: boolean
  requestPending?: boolean
  pendingName?: string | null
  pendingConnectionId?: number | null
}

const QUICK_ACTIONS: Array<{ key: QuickKey; label: string; name: string }> = [
  { key: 'up', label: '↑', name: '上方向键' },
  { key: 'left', label: '←', name: '左方向键' },
  { key: 'down', label: '↓', name: '下方向键' },
  { key: 'right', label: '→', name: '右方向键' },
  { key: 'escape', label: 'Esc', name: 'Escape' },
  { key: 'ctrl-c', label: 'Ctrl+C', name: 'Ctrl+C，中断当前命令' },
  { key: 'ctrl-d', label: 'Ctrl+D', name: 'Ctrl+D，发送 EOF' },
  { key: 'tab', label: 'Tab', name: 'Tab' },
  { key: 'enter', label: 'Enter', name: 'Enter' },
]

const deviceKind = currentDeviceKind()
const deviceLabel = deviceKindLabel(deviceKind)
const sessionToken = ref(readSessionToken(sessionStorage))
const pinInput = ref('')
const secureTransport = location.protocol === 'https:'
const isPortrait = ref(window.matchMedia('(orientation: portrait)').matches)
const quickballEnabled = ref(readQuickballEnabled(localStorage))
const quickballPosition = ref(readQuickballPosition(localStorage))
const quickballOpen = ref(false)
const sessions = ref<RemoteSession[]>([])
const selectedSessionId = ref<number | null>(null)
const attachedSessionId = ref<number | null>(null)
const connectionState = ref<'idle' | 'connecting' | 'connected' | 'disconnected' | 'ended'>('idle')
const canControl = ref(false)
const controllerName = ref('')
const controlPending = ref(false)
const pairingState = ref<'unpaired' | 'checking' | 'paired' | 'error'>('unpaired')
const message = ref('输入电脑本机工作台顶部显示的五位数字 PIN。')
const refreshing = ref(false)
const statusHeight = ref(50)

const terminalHost = ref<HTMLDivElement | null>(null)
const remoteShell = ref<HTMLElement | null>(null)
const remoteStatus = ref<HTMLElement | null>(null)
const quickballButton = ref<HTMLButtonElement | null>(null)
const firstQuickAction = ref<HTMLButtonElement | null>(null)
const terminal = new Terminal({
  cursorBlink: true,
  fontSize: 14,
  lineHeight: 1.35,
  scrollback: 5000,
  fontFamily: '"JetBrains Mono", "Cascadia Code", "SFMono-Regular", Consolas, monospace',
  theme: {
    background: '#101519',
    foreground: '#e4e9e7',
    cursor: '#e2ad4f',
    selectionBackground: '#46534f',
  },
})
const fitAddon = new FitAddon()
const resizeScheduler: BurstScheduler = createBurstScheduler(120)
let socket: WebSocket | undefined
let heartbeatTimer: number | undefined
let visualViewport: VisualViewport | null = null
let orientationMedia: MediaQueryList | undefined
let statusObserver: ResizeObserver | undefined
const visualHeight = ref(window.visualViewport?.height ?? window.innerHeight)
let lastControlRequestId: number | null = null
let quickballDrag: { pointerId: number; startX: number; startY: number; moved: boolean } | undefined
let suppressQuickballClick = false

const selectedSession = computed(() => sessions.value.find(session => session.id === selectedSessionId.value))
const connectionLabel = computed(() => {
  if (connectionState.value === 'connecting') return '正在连接'
  if (connectionState.value === 'connected') return canControl.value ? '已连接 · 可输入' : `已连接 · ${controllerName.value || '只读'}`
  if (connectionState.value === 'disconnected') return '连接中断'
  if (connectionState.value === 'ended') return '终端已结束'
  return pairingState.value === 'paired' ? '选择在线终端' : '尚未配对'
})
const canUseQuickKeys = computed(() => connectionState.value === 'connected' && canControl.value)

function connectionFailureMessage() {
  return secureTransport
    ? '无法连接电脑服务，请检查 HTTPS 证书、局域网和电脑状态。'
    : '无法连接电脑服务，请检查局域网和电脑状态。'
}
const quickballTop = computed(() => {
  const minimum = 58
  const maximum = Math.max(minimum, visualHeight.value - statusHeight.value - 64)
  return minimum + (maximum - minimum) * quickballPosition.value.topRatio
})
const quickballStyle = computed(() => {
  const horizontal = {
    left: quickballPosition.value.edge === 'left' ? 'max(12px, env(safe-area-inset-left))' : 'auto',
    right: quickballPosition.value.edge === 'right' ? 'max(12px, env(safe-area-inset-right))' : 'auto',
  }
  if (isPortrait.value) {
    return {
      ...horizontal,
      top: 'auto',
      bottom: `calc(${statusHeight.value + 12}px + env(safe-area-inset-bottom))`,
    }
  }
  return { ...horizontal, top: `${quickballTop.value}px` }
})
const quickPanelStyle = computed(() => {
  if (isPortrait.value) {
    return {
      left: 'max(12px, env(safe-area-inset-left))',
      right: 'max(12px, env(safe-area-inset-right))',
      top: 'auto',
      bottom: `calc(${statusHeight.value + 72}px + env(safe-area-inset-bottom))`,
      maxHeight: `${Math.max(144, visualHeight.value - statusHeight.value - 132)}px`,
    }
  }
  const opensUpward = quickballTop.value > visualHeight.value / 2
  const availableHeight = opensUpward
    ? quickballTop.value - 112
    : visualHeight.value - statusHeight.value - quickballTop.value - 68
  const style: Record<string, string> = {
    left: quickballPosition.value.edge === 'left' ? 'max(12px, env(safe-area-inset-left))' : 'auto',
    right: quickballPosition.value.edge === 'right' ? 'max(12px, env(safe-area-inset-right))' : 'auto',
    maxHeight: `${Math.max(64, Math.min(320, availableHeight))}px`,
    top: 'auto',
    bottom: 'auto',
  }
  if (opensUpward) {
    style.bottom = `${Math.max(8, visualHeight.value - quickballTop.value + 8)}px`
  } else {
    style.top = `${quickballTop.value + 60}px`
  }
  return style
})

function apiHeaders(token = sessionToken.value) {
  return { Authorization: `Bearer ${token}` }
}

function onPinInput(event: Event) {
  pinInput.value = sanitizePinInput((event.currentTarget as HTMLInputElement).value)
}

async function loadSessions(token = sessionToken.value) {
  refreshing.value = true
  try {
    const response = await fetch('/api/remote/sessions', { headers: apiHeaders(token), cache: 'no-store' })
    if (response.status === 401) {
      pairingState.value = 'error'
      sessionToken.value = ''
      clearSessionToken(sessionStorage)
      message.value = '会话令牌已失效，请重新输入五位数字 PIN。'
      return false
    }
    if (!response.ok) {
      message.value = `服务返回错误（HTTP ${response.status}）。`
      return false
    }
    const result = await response.json() as { sessions?: RemoteSession[] }
    sessions.value = Array.isArray(result.sessions) ? result.sessions : []
    if (attachedSessionId.value !== null && !sessions.value.some(session => session.id === attachedSessionId.value)) {
      connectionState.value = 'ended'
      canControl.value = false
      controllerName.value = ''
      attachedSessionId.value = null
      closeSocket()
      message.value = '这个终端已结束。请从在线列表选择其他终端。'
    }
    pairingState.value = 'paired'
    message.value = sessions.value.length ? '选择电脑上正在运行的终端。' : '目前没有在线终端。请先在电脑工作台打开一个终端。'
    return true
  } catch {
    pairingState.value = 'error'
    message.value = connectionFailureMessage()
    return false
  } finally {
    refreshing.value = false
  }
}

async function pair() {
  const submittedPin = sanitizePinInput(pinInput.value)
  if (submittedPin.length !== 5) {
    message.value = '请输入电脑本机工作台顶部显示的五位数字 PIN。'
    return
  }
  pairingState.value = 'checking'
  message.value = '正在验证 PIN…'
  try {
    const response = await fetch('/api/pair', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ pin: submittedPin }),
    })
    const body = await response.json().catch(() => null) as { token?: string; error?: string; retryAfterSeconds?: number } | null
    if (response.status === 401) {
      pairingState.value = 'error'
      message.value = 'PIN 不正确，请检查电脑本机工作台顶部显示的五位数字。'
      return
    }
    if (response.status === 429) {
      pairingState.value = 'error'
      message.value = body?.retryAfterSeconds
        ? `尝试次数过多，请在 ${body.retryAfterSeconds} 秒后重试。`
        : (body?.error || '尝试次数过多，请稍后重试。')
      return
    }
    if (!response.ok || typeof body?.token !== 'string') {
      pairingState.value = 'error'
      message.value = body?.error || `服务返回错误（HTTP ${response.status}）。`
      return
    }
    sessionToken.value = body.token
    writeSessionToken(sessionStorage, body.token)
    pinInput.value = ''
    if (await loadSessions(body.token)) {
      message.value = sessions.value.length ? '已连接电脑服务。' : '已连接，但电脑上没有在线终端。'
    }
  } catch {
    pairingState.value = 'error'
    message.value = connectionFailureMessage()
  }
}

function chooseSession(event: Event) {
  const value = (event.currentTarget as HTMLSelectElement).value
  selectedSessionId.value = value ? Number(value) : null
  if (attachedSessionId.value !== selectedSessionId.value) {
    closeSocket()
    attachedSessionId.value = null
    connectionState.value = 'idle'
    canControl.value = false
    controllerName.value = ''
    terminal.reset()
    message.value = selectedSession.value
      ? `准备连接 ${selectedSession.value.label}。`
      : '选择电脑上正在运行的终端。'
  }
}

function connectSelectedSession() {
  if (!sessionToken.value || selectedSessionId.value === null || !selectedSession.value) return
  if (socket && (socket.readyState === WebSocket.CONNECTING || socket.readyState === WebSocket.OPEN)) return

  const sessionId = selectedSessionId.value
  terminal.reset()
  canControl.value = false
  controlPending.value = false
  connectionState.value = 'connecting'
  message.value = `正在附加 ${selectedSession.value.label}…`
  const activeSocket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`)
  socket = activeSocket
  activeSocket.binaryType = 'arraybuffer'
  activeSocket.onopen = () => {
    if (socket !== activeSocket) return
    activeSocket.send(JSON.stringify(createRemoteAuthMessage(sessionToken.value, sessionId, deviceKind)))
  }
  activeSocket.onmessage = event => {
    if (socket !== activeSocket) return
    if (typeof event.data !== 'string') {
      terminal.write(new Uint8Array(event.data))
      return
    }
    let incoming: Record<string, unknown>
    try {
      incoming = JSON.parse(event.data) as Record<string, unknown>
    } catch {
      message.value = '电脑服务发送了无法识别的响应。'
      return
    }
    const effect = remoteMessageEffect(incoming, sessionId)
    if (effect === 'ready') {
      if (incoming.sessionId !== selectedSessionId.value) {
        connectionState.value = 'ended'
        message.value = '服务附加到了不同的终端，请刷新在线列表。'
        activeSocket.close()
        return
      }
      attachedSessionId.value = selectedSessionId.value
      connectionState.value = 'connected'
      applyControlState(incoming.control as ControlMessage | undefined)
      terminal.focus()
      scheduleOwnedResize()
      message.value = canControl.value ? '终端已连接，可以输入命令。' : `终端已连接，当前由${controllerName.value || '其他设备'}控制。`
      return
    }
    if (effect === 'session-mismatch') {
      connectionState.value = 'ended'
      message.value = '服务附加到了不同的终端，请刷新在线列表。'
      activeSocket.close()
      return
    }
    if (incoming.type === 'control_state') {
      const wasController = canControl.value
      applyControlState(incoming as ControlMessage)
      if (!wasController && canControl.value) scheduleOwnedResize()
      message.value = controlPending.value
        ? '已申请控制权，等待当前设备确认。'
        : canControl.value
          ? '已取得控制权，可以输入命令。'
          : `终端正在由${controllerName.value || '其他设备'}控制。`
      return
    }
    if (incoming.type === 'control_denied') {
      controlPending.value = false
      message.value = '当前设备暂未交出控制权。'
      return
    }
    if (effect === 'session-ended') {
      connectionState.value = 'ended'
      canControl.value = false
      attachedSessionId.value = null
      message.value = typeof incoming.message === 'string' ? incoming.message : '这个终端已结束。'
      closeSocket()
      void loadSessions()
      return
    }
    if (effect === 'auth-failed') {
      pairingState.value = 'error'
      connectionState.value = 'idle'
      sessionToken.value = ''
      clearSessionToken(sessionStorage)
      message.value = '会话令牌已失效，请重新输入五位数字 PIN。'
      closeSocket()
      return
    }
    if (effect === 'lan-disabled') {
      pairingState.value = 'unpaired'
      connectionState.value = 'ended'
      canControl.value = false
      attachedSessionId.value = null
      sessionToken.value = ''
      clearSessionToken(sessionStorage)
      message.value = '电脑已关闭局域网访问，连接已中断。'
      closeSocket()
      return
    }
    if (effect === 'control-rejected') {
      canControl.value = false
      message.value = '控制权已变化，请申请控制后继续。'
    }
  }
  activeSocket.onclose = () => {
    if (socket !== activeSocket) return
    socket = undefined
    canControl.value = false
    controlPending.value = false
    const nextState = remoteCloseState(connectionState.value)
    if (nextState === 'disconnected') {
      connectionState.value = nextState
      message.value = '连接中断。重新连接只会附加到所选终端，不会重复发送输入。'
    }
  }
  activeSocket.onerror = () => {
    if (socket === activeSocket) message.value = connectionFailureMessage()
  }
}

function applyControlState(control?: ControlMessage, activeSocket = socket) {
  if (!control) return
  canControl.value = control.youControl === true
  controllerName.value = control.ownerName ?? ''
  controlPending.value = control.requestPending === true
  terminal.options.disableStdin = !canControl.value
  const requesterId = control.pendingConnectionId
  if (!requesterId) {
    lastControlRequestId = null
    return
  }
  if (canControl.value && lastControlRequestId !== requesterId && activeSocket?.readyState === WebSocket.OPEN) {
    lastControlRequestId = requesterId
    const approved = window.confirm(`${control.pendingName || '另一台设备'}请求接管终端输入和窗口尺寸。允许切换控制权吗？`)
    activeSocket.send(JSON.stringify({ type: 'control_response', requesterId, approved }))
  }
}

function requestControl() {
  if (socket?.readyState !== WebSocket.OPEN || canControl.value || controlPending.value) return
  socket.send(JSON.stringify({ type: 'request_control' }))
  controlPending.value = true
  message.value = '已申请控制权，等待当前设备确认。'
}

function closeSocket() {
  const previousSocket = socket
  socket = undefined
  if (previousSocket && previousSocket.readyState < WebSocket.CLOSING) previousSocket.close()
  resizeScheduler.cancel()
}

function sendResize() {
  if (!canControl.value || socket?.readyState !== WebSocket.OPEN) return
  socket.send(JSON.stringify({ type: 'resize', cols: terminal.cols, rows: terminal.rows }))
}

function scheduleOwnedResize() {
  if (!canControl.value) return
  fitAddon.fit()
  resizeScheduler.schedule(sendResize)
}

function toggleQuickball() {
  quickballEnabled.value = !quickballEnabled.value
  writeQuickballEnabled(localStorage, quickballEnabled.value)
  quickballOpen.value = false
}

function toggleQuickballPanel() {
  if (suppressQuickballClick) return
  quickballOpen.value = !quickballOpen.value
  if (quickballOpen.value) {
    void nextTick(() => firstQuickAction.value?.focus())
  } else {
    quickballButton.value?.focus()
  }
}

function sendShortcut(key: QuickKey) {
  if (!canUseQuickKeys.value) return
  sendQuickKey(terminal, key)
  terminal.focus()
}

function updateVisualViewport() {
  const viewport = visualViewport
  const root = document.documentElement
  visualHeight.value = viewport?.height ?? window.innerHeight
  updateStatusHeight()
  root.style.setProperty('--remote-visual-top', `${viewport?.offsetTop ?? 0}px`)
  root.style.setProperty('--remote-visual-height', `${viewport?.height ?? window.innerHeight}px`)
  root.style.setProperty('--remote-visual-width', `${viewport?.width ?? window.innerWidth}px`)
}

function updateStatusHeight() {
  statusHeight.value = remoteStatus.value?.getBoundingClientRect().height ?? 50
}

function beginQuickballDrag(event: PointerEvent) {
  if (event.pointerType === 'mouse' && event.button !== 0) return
  const button = event.currentTarget as HTMLButtonElement
  button.setPointerCapture(event.pointerId)
  quickballDrag = { pointerId: event.pointerId, startX: event.clientX, startY: event.clientY, moved: false }
}

function moveQuickball(event: PointerEvent) {
  if (!quickballDrag || quickballDrag.pointerId !== event.pointerId) return
  if (!quickballDrag.moved && Math.hypot(event.clientX - quickballDrag.startX, event.clientY - quickballDrag.startY) < 8) return
  quickballDrag.moved = true
  if (isPortrait.value) {
    quickballPosition.value = {
      edge: event.clientX < window.innerWidth / 2 ? 'left' : 'right',
      topRatio: 1,
    }
    return
  }
  const rootTop = remoteShell.value?.getBoundingClientRect().top ?? 0
  const maximum = Math.max(58, visualHeight.value - statusHeight.value - 64)
  const top = Math.min(maximum, Math.max(58, event.clientY - rootTop - 26))
  const position: QuickballPosition = {
    edge: event.clientX < window.innerWidth / 2 ? 'left' : 'right',
    topRatio: maximum === 58 ? 1 : (top - 58) / (maximum - 58),
  }
  quickballPosition.value = position
}

function finishQuickballDrag(event: PointerEvent) {
  if (!quickballDrag || quickballDrag.pointerId !== event.pointerId) return
  const moved = quickballDrag.moved
  quickballDrag = undefined
  if (!moved) return
  writeQuickballPosition(localStorage, quickballPosition.value)
  suppressQuickballClick = true
  window.setTimeout(() => {
    suppressQuickballClick = false
  }, 0)
}

function handleDocumentPointer(event: PointerEvent) {
  if (!quickballOpen.value) return
  const target = event.target
  if (target instanceof Node && !targetIsQuickballSurface(target)) quickballOpen.value = false
}

function targetIsQuickballSurface(target: Node) {
  return !!document.querySelector('.remote-quickball')?.contains(target)
    || !!document.querySelector('.remote-quick-panel')?.contains(target)
}

function handleEscape(event: KeyboardEvent) {
  if (event.key !== 'Escape' || !quickballOpen.value) return
  event.preventDefault()
  event.stopPropagation()
  quickballOpen.value = false
  void nextTick(() => quickballButton.value?.focus())
}

function handlePageHide() {
  if (!socket) return
  closeSocket()
  canControl.value = false
  controlPending.value = false
  if (connectionState.value === 'connected' || connectionState.value === 'connecting') {
    connectionState.value = 'disconnected'
    message.value = '页面离开后已释放控制权。重新连接只会附加到所选终端。'
  }
}

function updateOrientation(event: MediaQueryListEvent | MediaQueryList) {
  isPortrait.value = event.matches
  void nextTick(() => {
    fitAddon.fit()
    if (canControl.value) resizeScheduler.schedule(sendResize)
  })
}

onMounted(() => {
  orientationMedia = window.matchMedia('(orientation: portrait)')
  isPortrait.value = orientationMedia.matches
  orientationMedia.addEventListener('change', updateOrientation)
  terminal.loadAddon(fitAddon)
  if (terminalHost.value) terminal.open(terminalHost.value)
  terminal.options.disableStdin = true
  terminal.onData(data => {
    if (canControl.value && socket?.readyState === WebSocket.OPEN) {
      socket.send(JSON.stringify({ type: 'input', data }))
    }
  })
  terminal.onResize(() => resizeScheduler.schedule(sendResize))

  visualViewport = window.visualViewport
  statusObserver = new ResizeObserver(updateStatusHeight)
  if (remoteStatus.value) statusObserver.observe(remoteStatus.value)
  visualViewport?.addEventListener('resize', updateVisualViewport)
  visualViewport?.addEventListener('scroll', updateVisualViewport)
  window.addEventListener('resize', updateVisualViewport)
  document.addEventListener('pointerdown', handleDocumentPointer)
  document.addEventListener('keydown', handleEscape, true)
  window.addEventListener('pagehide', handlePageHide)
  heartbeatTimer = window.setInterval(() => {
    if (socket?.readyState === WebSocket.OPEN) {
      socket.send(JSON.stringify({ type: 'heartbeat' }))
    }
  }, 10_000)
  updateVisualViewport()

  if (sessionToken.value) {
    pairingState.value = 'checking'
    message.value = '正在验证会话令牌…'
    void loadSessions()
  }
})

onBeforeUnmount(() => {
  if (heartbeatTimer !== undefined) window.clearInterval(heartbeatTimer)
  orientationMedia?.removeEventListener('change', updateOrientation)
  visualViewport?.removeEventListener('resize', updateVisualViewport)
  visualViewport?.removeEventListener('scroll', updateVisualViewport)
  statusObserver?.disconnect()
  window.removeEventListener('resize', updateVisualViewport)
  document.removeEventListener('pointerdown', handleDocumentPointer)
  document.removeEventListener('keydown', handleEscape, true)
  window.removeEventListener('pagehide', handlePageHide)
  resizeScheduler.cancel()
  closeSocket()
  terminal.dispose()
  document.documentElement.style.removeProperty('--remote-visual-top')
  document.documentElement.style.removeProperty('--remote-visual-height')
  document.documentElement.style.removeProperty('--remote-visual-width')
})

</script>

<template>
  <main ref="remoteShell" class="remote-shell" :class="[isPortrait ? 'remote-portrait' : 'remote-landscape', pairingState === 'paired' ? 'is-paired' : 'is-unpaired']">
    <header class="remote-header">
      <div class="remote-brand">
        <span v-if="isPortrait" class="remote-portrait-brand-mark" aria-hidden="true">
          <svg :viewBox="BRAND_MARK_VIEWBOX" focusable="false">
            <g fill="none" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="12" cy="12" :r="BRAND_MARK.outerRadius" :stroke="BRAND_MARK_COLORS.amber" stroke-width="1.25" />
              <polygon :points="BRAND_MARK.starUp" :stroke="BRAND_MARK_COLORS.crimson" stroke-width="1.35" />
              <polygon :points="BRAND_MARK.starDown" :stroke="BRAND_MARK_COLORS.crimson" stroke-width="1.35" />
              <circle cx="12" cy="12" :r="BRAND_MARK.coreRadius" :stroke="BRAND_MARK_COLORS.amber" stroke-width="1" />
            </g>
          </svg>
        </span>
        <span v-else class="remote-brand-mark" aria-hidden="true">›_</span>
        <span>远程终端</span>
      </div>
      <div class="remote-header-actions">
        <span v-if="isPortrait" class="remote-https-badge" :class="{ secure: secureTransport }"><i aria-hidden="true"></i>{{ secureTransport ? 'HTTPS' : 'HTTP' }}</span>
        <span v-if="!isPortrait" class="remote-device-badge" :title="`当前设备类型：${deviceLabel}`">{{ deviceLabel }}</span>
        <span class="remote-pair-state" :class="pairingState"><i aria-hidden="true"></i>{{ pairingState === 'paired' ? (isPortrait ? '已验证' : '已配对') : pairingState === 'checking' ? '验证中' : pairingState === 'error' ? '需重试' : '需 PIN' }}</span>
        <button
          v-if="pairingState === 'paired' || !isPortrait"
          class="remote-quickball-switch"
          type="button"
          role="switch"
          :aria-checked="quickballEnabled"
          aria-label="启用快捷球"
          @click="toggleQuickball"
        >
          <span>快捷球</span><i aria-hidden="true"></i>
        </button>
      </div>
    </header>

    <section v-if="pairingState !== 'paired'" class="remote-pairing">
      <div class="remote-pairing-copy">
        <h1>{{ isPortrait ? '连上电脑里的终端' : '连接电脑上的终端' }}</h1>
        <p v-if="isPortrait">输入电脑本机工作台顶部显示的五位数字 PIN。PIN 只用于换取本次服务有效的会话令牌。</p>
        <p v-else>五位数字 PIN 显示在电脑本机工作台顶部或设置页中。</p>
      </div>
      <form class="remote-pair-form" @submit.prevent="pair">
        <label for="remote-pin-input">五位数字 PIN</label>
        <input
          id="remote-pin-input"
          :value="pinInput"
          autocomplete="one-time-code"
          autocapitalize="off"
          spellcheck="false"
          inputmode="numeric"
          maxlength="5"
          type="text"
          placeholder="输入 5 位数字"
          @input="onPinInput"
        />
        <button type="submit" :disabled="pairingState === 'checking'">{{ pairingState === 'checking' ? '正在验证…' : '连接电脑' }}</button>
      </form>
      <div v-if="secureTransport" class="remote-trust-note">
        <span>浏览器提示证书不受信任时，可先继续一次并下载本地 CA 证书；安装信任后即可无警告连接。</span>
        <a href="/ca.crt" download>下载 CA 证书</a>
      </div>
      <div v-else class="remote-trust-note remote-plaintext-note">
        <span>当前使用明文 HTTP / WS。PIN、会话令牌和终端内容不会加密，仅应在可信局域网使用。</span>
      </div>
    </section>

    <section v-else class="remote-session-picker">
      <label class="remote-session-select-wrap" for="remote-session-select">
        <span class="remote-session-label">{{ isPortrait ? '在线终端' : '终端' }}</span>
        <select id="remote-session-select" :value="selectedSessionId ?? ''" @change="chooseSession">
          <option value="">选择在线终端</option>
          <option v-for="session in sessions" :key="session.id" :value="session.id">
            {{ session.label }} · {{ session.directory }}
          </option>
        </select>
      </label>
      <button
        v-if="connectionState === 'disconnected' || connectionState === 'ended' || connectionState === 'idle'"
        class="remote-connect-button"
        type="button"
        :disabled="selectedSessionId === null || !selectedSession || connectionState === 'ended'"
        @click="connectSelectedSession"
      >
        {{ connectionState === 'disconnected' ? '重新连接' : '连接' }}
      </button>
      <button v-else class="remote-connect-button secondary" type="button" :disabled="connectionState === 'connecting'" @click="closeSocket(); attachedSessionId = null; connectionState = 'idle'; connectSelectedSession()">
        {{ connectionState === 'connecting' ? '连接中…' : '切换终端' }}
      </button>
      <button class="remote-refresh-button" type="button" :disabled="refreshing" aria-label="刷新在线终端" @click="loadSessions()">{{ refreshing ? '…' : '↻' }}</button>
    </section>

    <section class="remote-terminal-frame" :class="`state-${connectionState}`">
      <div ref="terminalHost" class="remote-terminal-host" :aria-label="selectedSession ? `${selectedSession.label}终端输出` : '终端输出'" />
      <div v-if="connectionState !== 'connected' && pairingState === 'paired'" class="remote-terminal-placeholder">
        <span aria-hidden="true">›_</span>
        <p>{{ sessions.length ? (connectionState === 'ended' ? '会话已结束' : '选择终端后连接') : '电脑上没有在线终端' }}</p>
      </div>
    </section>

    <footer ref="remoteStatus" class="remote-status" aria-live="polite" aria-atomic="true">
      <span class="remote-connection-dot" :class="connectionState" aria-hidden="true"></span>
      <span class="remote-connection-label">{{ connectionLabel }}</span>
      <span v-if="connectionState === 'connected' && !canControl" class="remote-control-action">
        <button type="button" :disabled="controlPending" @click="requestControl">{{ controlPending ? '等待确认' : '申请控制' }}</button>
      </span>
      <span class="remote-status-message">{{ message }}</span>
      <span class="remote-transport-note" :class="{ secure: secureTransport }">{{ secureTransport ? 'HTTPS / WSS 已加密' : 'HTTP / WS 明文传输' }}</span>
    </footer>

    <template v-if="quickballEnabled && pairingState === 'paired'">
      <section
        v-if="quickballOpen"
        id="remote-quick-panel"
        class="remote-quick-panel"
        :class="{ unavailable: !canUseQuickKeys, 'portrait-thumb-deck': isPortrait }"
        :style="quickPanelStyle"
        role="group"
        aria-label="终端快捷键"
      >
        <div class="remote-quick-panel-heading">
          <span>{{ isPortrait ? '拇指键区' : '快捷键' }}</span>
          <span v-if="!canUseQuickKeys">{{ connectionState === 'connected' ? '当前只读' : '先连接终端' }}</span>
        </div>
        <div v-if="isPortrait" class="remote-portrait-thumb-grid" role="group" aria-label="终端快捷键">
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Escape" @click="sendShortcut('escape')">Esc</button>
          <button ref="firstQuickAction" type="button" :disabled="!canUseQuickKeys" aria-label="上方向键" @click="sendShortcut('up')">↑</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Tab" @click="sendShortcut('tab')">Tab</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="左方向键" @click="sendShortcut('left')">←</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="下方向键" @click="sendShortcut('down')">↓</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="右方向键" @click="sendShortcut('right')">→</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Ctrl+C，中断当前命令" @click="sendShortcut('ctrl-c')">Ctrl+C</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Ctrl+D，发送 EOF" @click="sendShortcut('ctrl-d')">Ctrl+D</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Enter" @click="sendShortcut('enter')">Enter</button>
        </div>
        <template v-else>
          <div class="remote-quick-direction-grid" role="group" aria-label="方向键">
            <span class="remote-quick-empty" aria-hidden="true"></span>
            <button ref="firstQuickAction" type="button" :disabled="!canUseQuickKeys" aria-label="上方向键" @click="sendShortcut('up')">↑</button>
            <span class="remote-quick-empty" aria-hidden="true"></span>
            <button type="button" :disabled="!canUseQuickKeys" aria-label="左方向键" @click="sendShortcut('left')">←</button>
            <button type="button" :disabled="!canUseQuickKeys" aria-label="下方向键" @click="sendShortcut('down')">↓</button>
            <button type="button" :disabled="!canUseQuickKeys" aria-label="右方向键" @click="sendShortcut('right')">→</button>
          </div>
          <div class="remote-quick-control-grid" role="group" aria-label="控制键">
            <button v-for="action in QUICK_ACTIONS.slice(4)" :key="action.key" type="button" :disabled="!canUseQuickKeys" :aria-label="action.name" @click="sendShortcut(action.key)">
              {{ action.label }}
            </button>
          </div>
        </template>
      </section>
      <button
        ref="quickballButton"
        class="remote-quickball"
        type="button"
        aria-label="快捷球"
        aria-controls="remote-quick-panel"
        :aria-expanded="quickballOpen"
        :style="quickballStyle"
        @pointerdown.prevent="beginQuickballDrag"
        @pointermove="moveQuickball"
        @pointerup="finishQuickballDrag"
        @pointercancel="finishQuickballDrag"
        @click="toggleQuickballPanel"
      >
        <span aria-hidden="true">{{ quickballOpen ? '×' : '⌘' }}</span>
      </button>
    </template>
  </main>
</template>
