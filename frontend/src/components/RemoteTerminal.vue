<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { FitAddon } from '@xterm/addon-fit'
import { Terminal } from '@xterm/xterm'
import { createBurstScheduler, type BurstScheduler } from '../burstScheduler'
import {
  clearSessionToken,
  createRemoteAuthMessage,
  createRemoteCreateMessage,
  currentDeviceKind,
  deviceKindLabel,
  readQuickballEnabled,
  readQuickballPosition,
  readSessionToken,
  remoteCloseState,
  remoteMessageEffect,
  remoteProjectsFromSessions,
  remoteSessionProjectPath,
  parseTerminalSize,
  sanitizePinInput,
  sendQuickKey,
  writeQuickballEnabled,
  writeQuickballPosition,
  writeSessionToken,
  type QuickKey,
  type QuickballPosition,
  type RemoteProject,
  type RemoteSession,
  type TerminalSize,
} from '../remoteTerminal'
import { BRAND_MARK, BRAND_MARK_COLORS, BRAND_MARK_VIEWBOX } from '../brandMark'

type PendingConnection =
  | { kind: 'attach'; sessionId: number }
  | { kind: 'create'; cwd: string }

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
const isTouchDevice = window.matchMedia('(pointer: coarse)').matches || navigator.maxTouchPoints > 0
const sessionToken = ref(readSessionToken(sessionStorage))
const pinInput = ref('')
const secureTransport = location.protocol === 'https:'
const isPortrait = ref(window.matchMedia('(orientation: portrait)').matches)
const keyboardOpen = ref(false)
const quickballEnabled = ref(readQuickballEnabled(localStorage))
const quickballPosition = ref(readQuickballPosition(localStorage))
const quickballOpen = ref(false)
const projects = ref<RemoteProject[]>([])
const sessions = ref<RemoteSession[]>([])
const selectedProjectPath = ref('')
const selectedSessionId = ref<number | null>(null)
const attachedSessionId = ref<number | null>(null)
const creatingSession = ref(false)
const connectionState = ref<'idle' | 'connecting' | 'connected' | 'disconnected' | 'ended'>('idle')
const pairingState = ref<'unpaired' | 'checking' | 'paired' | 'error'>('unpaired')
const message = ref('输入电脑本机工作台顶部显示的五位数字 PIN。')
const remoteNotice = ref('')
const refreshing = ref(false)

const terminalHost = ref<HTMLDivElement | null>(null)
const remoteShell = ref<HTMLElement | null>(null)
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
let terminalObserver: ResizeObserver | undefined
let noticeTimer: number | undefined
const visualHeight = ref(window.visualViewport?.height ?? window.innerHeight)
let lastReportedSize: TerminalSize | null = null
let pendingConnection: PendingConnection | undefined
let quickballDrag: { pointerId: number; startX: number; startY: number; moved: boolean } | undefined
let suppressQuickballClick = false

const selectedProject = computed(() => projects.value.find(project => project.path === selectedProjectPath.value))
const projectSessions = computed(() => sessions.value.filter(session => remoteSessionProjectPath(session) === selectedProjectPath.value))
const selectedSession = computed(() => projectSessions.value.find(session => session.id === selectedSessionId.value))
const sessionSelectionValue = computed(() => {
  if (creatingSession.value) return '__creating'
  return selectedSessionId.value === null ? '' : String(selectedSessionId.value)
})
const connectionLabel = computed(() => {
  if (connectionState.value === 'connecting') return '正在连接'
  if (connectionState.value === 'connected') return '已连接 · 可输入'
  if (connectionState.value === 'disconnected') return '连接中断'
  if (connectionState.value === 'ended') return '终端已结束'
  return pairingState.value === 'paired' ? (projects.value.length ? '选择终端' : '等待项目') : '尚未配对'
})
const statusAnnouncement = computed(() => `${connectionLabel.value}。${message.value}`)
const canUseQuickKeys = computed(() => connectionState.value === 'connected')

function connectionFailureMessage() {
  return secureTransport
    ? '无法连接电脑服务，请检查 HTTPS 证书、局域网和电脑状态。'
    : '无法连接电脑服务，请检查局域网和电脑状态。'
}

function clearRemoteNotice() {
  if (noticeTimer !== undefined) {
    window.clearTimeout(noticeTimer)
    noticeTimer = undefined
  }
  remoteNotice.value = ''
}

function showRemoteNotice(text: string) {
  remoteNotice.value = text
  if (noticeTimer !== undefined) window.clearTimeout(noticeTimer)
  noticeTimer = window.setTimeout(() => {
    remoteNotice.value = ''
    noticeTimer = undefined
  }, 5000)
}

function setRemoteError(text: string) {
  message.value = text
  showRemoteNotice(text)
}

const quickballTop = computed(() => {
  const minimum = 58
  const maximum = Math.max(minimum, visualHeight.value - 64)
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
      bottom: 'calc(12px + var(--remote-bottom-inset, env(safe-area-inset-bottom, 0px)))',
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
      bottom: 'calc(72px + var(--remote-bottom-inset, env(safe-area-inset-bottom, 0px)))',
      maxHeight: `${Math.max(144, visualHeight.value - 132)}px`,
    }
  }
  const opensUpward = quickballTop.value > visualHeight.value / 2
  const availableHeight = opensUpward
    ? quickballTop.value - 112
    : visualHeight.value - quickballTop.value - 68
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

function defaultSessionMessage() {
  if (!projects.value.length) return '电脑工作台还没有打开项目文件夹，请先在电脑上打开一个项目。'
  if (!projectSessions.value.length) return `${selectedProject.value?.name || '当前项目'} 中还没有终端，请选择“新建终端”。`
  return '选择终端或新建终端。'
}

async function loadSessions(token = sessionToken.value, options: { silent?: boolean } = {}) {
  refreshing.value = true
  try {
    const response = await fetch('/api/remote/sessions', { headers: apiHeaders(token), cache: 'no-store' })
    if (response.status === 401) {
      pairingState.value = 'error'
      sessionToken.value = ''
      clearSessionToken(sessionStorage)
      setRemoteError('会话令牌已失效，请重新输入五位数字 PIN。')
      return false
    }
    if (!response.ok) {
      setRemoteError(`服务返回错误（HTTP ${response.status}）。`)
      return false
    }
    const result = await response.json() as { projects?: RemoteProject[]; sessions?: RemoteSession[] }
    const nextSessions = Array.isArray(result.sessions) ? result.sessions : []
    const nextProjects = Array.isArray(result.projects) && result.projects.length
      ? result.projects
      : remoteProjectsFromSessions(nextSessions)
    const previousProjectPath = selectedProjectPath.value

    sessions.value = nextSessions
    projects.value = nextProjects
    if (!nextProjects.some(project => project.path === selectedProjectPath.value)) {
      selectedProjectPath.value = nextProjects.find(project => project.active)?.path ?? nextProjects[0]?.path ?? ''
    }
    if (previousProjectPath && previousProjectPath !== selectedProjectPath.value) {
      closeSocket()
      pendingConnection = undefined
      creatingSession.value = false
      attachedSessionId.value = null
      selectedSessionId.value = null
      connectionState.value = 'idle'
      terminal.options.disableStdin = true
      terminal.reset()
    }
    if (selectedSessionId.value !== null && !projectSessions.value.some(session => session.id === selectedSessionId.value)) {
      selectedSessionId.value = null
    }
    if (attachedSessionId.value !== null && !sessions.value.some(session => session.id === attachedSessionId.value)) {
      connectionState.value = 'ended'
      creatingSession.value = false
      pendingConnection = undefined
      terminal.options.disableStdin = true
      attachedSessionId.value = null
      closeSocket()
      setRemoteError('这个终端已结束。请选择其他终端或新建终端。')
    }
    pairingState.value = 'paired'
    if (!options.silent && connectionState.value === 'idle') message.value = defaultSessionMessage()
    if (connectionState.value !== 'ended') clearRemoteNotice()
    return true
  } catch {
    pairingState.value = 'error'
    setRemoteError(connectionFailureMessage())
    return false
  } finally {
    refreshing.value = false
  }
}

async function pair() {
  const submittedPin = sanitizePinInput(pinInput.value)
  if (submittedPin.length !== 5) {
    pairingState.value = 'error'
    setRemoteError('请输入电脑本机工作台顶部显示的五位数字 PIN。')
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
      setRemoteError('PIN 不正确，请检查电脑本机工作台顶部显示的五位数字。')
      return
    }
    if (response.status === 429) {
      pairingState.value = 'error'
      setRemoteError(body?.retryAfterSeconds
        ? `尝试次数过多，请在 ${body.retryAfterSeconds} 秒后重试。`
        : (body?.error || '尝试次数过多，请稍后重试。'))
      return
    }
    if (!response.ok || typeof body?.token !== 'string') {
      pairingState.value = 'error'
      setRemoteError(body?.error || `服务返回错误（HTTP ${response.status}）。`)
      return
    }
    sessionToken.value = body.token
    writeSessionToken(sessionStorage, body.token)
    pinInput.value = ''
    if (await loadSessions(body.token)) {
      message.value = projects.value.length ? defaultSessionMessage() : '已连接，但电脑上还没有打开项目文件夹。'
      clearRemoteNotice()
    }
  } catch {
    pairingState.value = 'error'
    setRemoteError(connectionFailureMessage())
  }
}

function resetRemoteConnection() {
  closeSocket()
  pendingConnection = undefined
  creatingSession.value = false
  attachedSessionId.value = null
  connectionState.value = 'idle'
  terminal.options.disableStdin = true
  terminal.reset()
}

function chooseProject(event: Event) {
  const path = (event.currentTarget as HTMLSelectElement).value
  if (!path || path === selectedProjectPath.value) return
  selectedProjectPath.value = path
  selectedSessionId.value = null
  resetRemoteConnection()
  message.value = defaultSessionMessage()
  clearRemoteNotice()
}

function createRequestId() {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') return crypto.randomUUID()
  return `remote-${Date.now()}-${Math.random().toString(36).slice(2)}`
}

function chooseSession(event: Event) {
  const value = (event.currentTarget as HTMLSelectElement).value
  if (value === '__creating') return
  if (value === '__new') {
    createSessionInSelectedProject()
    return
  }
  if (!value) {
    selectedSessionId.value = null
    resetRemoteConnection()
    message.value = defaultSessionMessage()
    clearRemoteNotice()
    return
  }
  const sessionId = Number(value)
  if (!Number.isSafeInteger(sessionId) || !projectSessions.value.some(session => session.id === sessionId)) return
  selectedSessionId.value = sessionId
  resetRemoteConnection()
  connectSelectedSession()
}

function createSessionInSelectedProject() {
  const project = selectedProject.value
  if (!sessionToken.value || !project) return
  selectedSessionId.value = null
  resetRemoteConnection()
  creatingSession.value = true
  pendingConnection = { kind: 'create', cwd: project.path }
  openConnection(
    pendingConnection,
    createRemoteCreateMessage(sessionToken.value, project.path, createRequestId(), deviceKind),
    `正在 ${project.name} 中新建终端…`,
  )
}

function connectSelectedSession() {
  const session = selectedSession.value
  if (!sessionToken.value || selectedSessionId.value === null || !session) return
  if (socket && (socket.readyState === WebSocket.CONNECTING || socket.readyState === WebSocket.OPEN)) return

  const target: PendingConnection = { kind: 'attach', sessionId: session.id }
  pendingConnection = target
  openConnection(
    target,
    createRemoteAuthMessage(sessionToken.value, session.id, deviceKind),
    `正在附加 ${session.label}…`,
  )
}

function openConnection(target: PendingConnection, authMessage: Record<string, unknown>, statusMessage: string) {
  closeSocket()
  pendingConnection = target
  terminal.reset()
  lastReportedSize = null
  connectionState.value = 'connecting'
  terminal.options.disableStdin = true
  message.value = statusMessage
  clearRemoteNotice()
  const activeSocket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`)
  socket = activeSocket
  activeSocket.binaryType = 'arraybuffer'
  activeSocket.onopen = () => {
    if (socket !== activeSocket) return
    activeSocket.send(JSON.stringify(authMessage))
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
      setRemoteError('电脑服务发送了无法识别的响应。')
      return
    }
    const effect = remoteMessageEffect(incoming, target.kind === 'attach' ? target.sessionId : null)
    if (effect === 'ready') {
      const readySessionId = typeof incoming.sessionId === 'number' ? incoming.sessionId : Number.NaN
      if (!Number.isSafeInteger(readySessionId)) {
        connectionState.value = 'ended'
        creatingSession.value = false
        setRemoteError('服务没有返回有效的终端编号。')
        closeSocket()
        return
      }
      if (target.kind === 'attach' && readySessionId !== target.sessionId) {
        connectionState.value = 'ended'
        creatingSession.value = false
        setRemoteError('服务附加到了不同的终端，请刷新在线列表。')
        activeSocket.close()
        return
      }
      if (target.kind === 'create') {
        selectedSessionId.value = readySessionId
        const project = projects.value.find(item => item.path === target.cwd)
        if (!sessions.value.some(session => session.id === readySessionId)) {
          sessions.value = [...sessions.value, {
            id: readySessionId,
            label: `终端 #${readySessionId}`,
            directory: project?.name ?? target.cwd,
            projectPath: target.cwd,
            status: 'online',
          }]
        }
      }
      creatingSession.value = false
      pendingConnection = undefined
      attachedSessionId.value = readySessionId
      connectionState.value = 'connected'
      terminal.options.disableStdin = false
      applySessionSize(parseTerminalSize(incoming.size))
      if (!isTouchDevice) terminal.focus()
      reportViewport()
      scheduleViewportReport()
      message.value = '终端已连接，可以直接输入命令。'
      clearRemoteNotice()
      if (target.kind === 'create') void loadSessions(sessionToken.value, { silent: true })
      return
    }
    if (incoming.type === 'size') {
      applySessionSize(parseTerminalSize(incoming))
      return
    }
    if (effect === 'session-mismatch') {
      connectionState.value = 'ended'
      creatingSession.value = false
      pendingConnection = undefined
      setRemoteError('服务附加到了不同的终端，请刷新在线列表。')
      activeSocket.close()
      return
    }
    if (incoming.type === 'error') {
      connectionState.value = 'idle'
      creatingSession.value = false
      pendingConnection = undefined
      attachedSessionId.value = null
      terminal.options.disableStdin = true
      setRemoteError(typeof incoming.message === 'string' ? incoming.message : '无法连接终端。')
      closeSocket()
      return
    }
    if (effect === 'session-ended') {
      connectionState.value = 'ended'
      creatingSession.value = false
      pendingConnection = undefined
      attachedSessionId.value = null
      selectedSessionId.value = null
      setRemoteError(typeof incoming.message === 'string' ? incoming.message : '这个终端已结束。')
      closeSocket()
      void loadSessions(sessionToken.value, { silent: true })
      return
    }
    if (effect === 'auth-failed') {
      pairingState.value = 'error'
      connectionState.value = 'idle'
      creatingSession.value = false
      pendingConnection = undefined
      sessionToken.value = ''
      clearSessionToken(sessionStorage)
      setRemoteError('会话令牌已失效，请重新输入五位数字 PIN。')
      closeSocket()
      return
    }
    if (effect === 'lan-disabled') {
      pairingState.value = 'unpaired'
      connectionState.value = 'ended'
      creatingSession.value = false
      pendingConnection = undefined
      attachedSessionId.value = null
      sessionToken.value = ''
      clearSessionToken(sessionStorage)
      setRemoteError('电脑已关闭局域网访问，连接已中断。')
      closeSocket()
      return
    }
    if (effect === 'rejected') {
      setRemoteError('输入未能送达，终端可能已结束。')
    }
  }
  activeSocket.onclose = () => {
    if (socket !== activeSocket) return
    socket = undefined
    pendingConnection = undefined
    creatingSession.value = false
    lastReportedSize = null
    terminal.options.disableStdin = true
    const nextState = remoteCloseState(connectionState.value)
    if (nextState === 'disconnected') {
      connectionState.value = nextState
      setRemoteError(selectedSession.value
        ? '连接中断。重新连接只会附加到所选终端，不会重复发送输入。'
        : '新建终端时连接中断，请重新选择“新建终端”。')
    }
  }
  activeSocket.onerror = () => {
    if (socket === activeSocket) setRemoteError(connectionFailureMessage())
  }
}

function closeSocket() {
  const previousSocket = socket
  socket = undefined
  if (previousSocket && previousSocket.readyState < WebSocket.CLOSING) previousSocket.close()
  resizeScheduler.cancel()
  lastReportedSize = null
}

function applySessionSize(size: TerminalSize | null) {
  if (!size) return
  terminal.resize(size.cols, size.rows)
}

function reportViewport() {
  if (connectionState.value !== 'connected' || socket?.readyState !== WebSocket.OPEN) return
  const size = parseTerminalSize(fitAddon.proposeDimensions())
  if (!size) return
  if (lastReportedSize?.cols === size.cols && lastReportedSize.rows === size.rows) return
  lastReportedSize = size
  socket.send(JSON.stringify({ type: 'resize', cols: size.cols, rows: size.rows }))
}

function scheduleViewportReport() {
  resizeScheduler.schedule(reportViewport)
}

function toggleQuickball() {
  quickballEnabled.value = !quickballEnabled.value
  writeQuickballEnabled(localStorage, quickballEnabled.value)
  quickballOpen.value = false
}

function toggleQuickballPanel() {
  if (suppressQuickballClick) return
  quickballOpen.value = !quickballOpen.value
  if (isTouchDevice) return
  if (quickballOpen.value) {
    void nextTick(() => firstQuickAction.value?.focus())
  } else {
    quickballButton.value?.focus()
  }
}

function sendShortcut(key: QuickKey) {
  if (!canUseQuickKeys.value) return
  sendQuickKey(terminal, key)
  if (!isTouchDevice) terminal.focus()
}

function handleTextareaBlur() {
  keyboardOpen.value = false
  if (isTouchDevice) terminal.textarea?.setAttribute('inputmode', 'none')
}

function openSoftKeyboard() {
  const textarea = terminal.textarea
  if (!textarea) return
  textarea.blur()
  textarea.setAttribute('inputmode', 'text')
  keyboardOpen.value = true
  terminal.focus()
}

function closeSoftKeyboard() {
  keyboardOpen.value = false
  terminal.blur()
  terminal.textarea?.setAttribute('inputmode', 'none')
}

function toggleSoftKeyboard() {
  if (keyboardOpen.value) closeSoftKeyboard()
  else openSoftKeyboard()
}

function updateVisualViewport() {
  const viewport = visualViewport
  const root = document.documentElement
  visualHeight.value = viewport?.height ?? window.innerHeight
  root.style.setProperty('--remote-visual-top', `${viewport?.offsetTop ?? 0}px`)
  root.style.setProperty('--remote-visual-height', `${viewport?.height ?? window.innerHeight}px`)
  root.style.setProperty('--remote-visual-width', `${viewport?.width ?? window.innerWidth}px`)
  scheduleViewportReport()
  void nextTick(scheduleViewportReport)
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
  const maximum = Math.max(58, visualHeight.value - 64)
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
  if (connectionState.value === 'connected' || connectionState.value === 'connecting') {
    connectionState.value = 'disconnected'
    setRemoteError('页面离开后连接已断开。重新连接只会附加到所选终端。')
  }
}

function updateOrientation(event: MediaQueryListEvent | MediaQueryList) {
  isPortrait.value = event.matches
  void nextTick(scheduleViewportReport)
}

onMounted(() => {
  orientationMedia = window.matchMedia('(orientation: portrait)')
  isPortrait.value = orientationMedia.matches
  orientationMedia.addEventListener('change', updateOrientation)
  terminal.loadAddon(fitAddon)
  if (terminalHost.value) terminal.open(terminalHost.value)
  if (isTouchDevice) {
    terminal.textarea?.setAttribute('inputmode', 'none')
    terminal.textarea?.addEventListener('blur', handleTextareaBlur)
  }
  terminal.options.disableStdin = true
  terminal.onData(data => {
    if (connectionState.value === 'connected' && socket?.readyState === WebSocket.OPEN) {
      socket.send(JSON.stringify({ type: 'input', data }))
    }
  })

  visualViewport = window.visualViewport
  terminalObserver = new ResizeObserver(scheduleViewportReport)
  if (terminalHost.value) terminalObserver.observe(terminalHost.value)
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
  terminalObserver?.disconnect()
  terminal.textarea?.removeEventListener('blur', handleTextareaBlur)
  window.removeEventListener('resize', updateVisualViewport)
  document.removeEventListener('pointerdown', handleDocumentPointer)
  document.removeEventListener('keydown', handleEscape, true)
  window.removeEventListener('pagehide', handlePageHide)
  clearRemoteNotice()
  resizeScheduler.cancel()
  closeSocket()
  terminal.dispose()
  document.documentElement.style.removeProperty('--remote-visual-top')
  document.documentElement.style.removeProperty('--remote-visual-height')
  document.documentElement.style.removeProperty('--remote-visual-width')
})

</script>

<template>
  <main ref="remoteShell" class="remote-shell" :class="[isPortrait ? 'remote-portrait' : 'remote-landscape', pairingState === 'paired' ? 'is-paired' : 'is-unpaired', { 'keyboard-open': keyboardOpen }]">
    <p class="visually-hidden" role="status" aria-live="polite" aria-atomic="true">{{ statusAnnouncement }}</p>
    <header class="remote-header">
      <div class="remote-header-row">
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
      </div>
      <label v-if="pairingState === 'paired'" class="remote-project-picker" for="remote-project-select">
        <span class="remote-project-label">项目</span>
        <select id="remote-project-select" :value="selectedProjectPath" :title="selectedProject?.path" :disabled="!projects.length" @change="chooseProject">
          <option v-if="!projects.length" value="">电脑工作台尚未打开项目</option>
          <option v-for="project in projects" :key="project.path" :value="project.path">{{ project.name }}</option>
        </select>
      </label>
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
      <p v-if="pairingState === 'error' && message" class="remote-pair-error">{{ message }}</p>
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
        <span class="remote-session-label">终端</span>
        <select id="remote-session-select" :value="sessionSelectionValue" :disabled="creatingSession" @change="chooseSession">
          <option value="" disabled>{{ !projects.length ? '等待打开项目' : projectSessions.length ? '选择终端' : '暂无终端' }}</option>
          <option v-if="creatingSession" value="__creating">正在新建终端…</option>
          <option v-for="session in projectSessions" :key="session.id" :value="String(session.id)">{{ session.label }}</option>
          <option value="__new" :disabled="!selectedProject">＋ 新建终端</option>
        </select>
      </label>
      <button
        v-if="connectionState === 'disconnected' && selectedSession"
        class="remote-connect-button"
        type="button"
        @click="connectSelectedSession"
      >
        重新连接
      </button>
      <button
        v-if="isTouchDevice"
        class="remote-keyboard-button"
        :class="{ active: keyboardOpen }"
        type="button"
        :aria-label="keyboardOpen ? '收起软键盘' : '打开软键盘'"
        :aria-pressed="keyboardOpen"
        @pointerdown.prevent
        @click="toggleSoftKeyboard"
      >{{ keyboardOpen ? '收起' : '键盘' }}</button>
      <button class="remote-refresh-button" type="button" :disabled="refreshing || creatingSession" aria-label="刷新终端列表" @click="loadSessions()">{{ refreshing ? '…' : '↻' }}</button>
    </section>

    <section class="remote-terminal-frame" :class="`state-${connectionState}`">
      <div ref="terminalHost" class="remote-terminal-host" :aria-label="creatingSession ? '正在新建终端' : selectedSession ? `${selectedSession.label}终端输出` : '终端输出'" />
      <div v-if="connectionState !== 'connected' && pairingState === 'paired'" class="remote-terminal-placeholder">
        <span aria-hidden="true">›_</span>
        <p v-if="!projects.length">请先在电脑工作台打开项目文件夹</p>
        <p v-else-if="creatingSession">正在新建终端…</p>
        <p v-else-if="connectionState === 'ended'">会话已结束，请选择其他终端</p>
        <p v-else-if="projectSessions.length">选择终端后连接</p>
        <p v-else>这个项目还没有终端，请新建终端</p>
      </div>
      <Transition name="remote-notice">
        <p v-if="remoteNotice" class="remote-notice" aria-hidden="true">{{ remoteNotice }}</p>
      </Transition>
    </section>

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
          <span v-if="!canUseQuickKeys">先连接终端</span>
        </div>
        <div v-if="isPortrait" class="remote-portrait-thumb-grid" role="group" aria-label="终端快捷键">
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Escape" @pointerdown.prevent @click="sendShortcut('escape')">Esc</button>
          <button ref="firstQuickAction" type="button" :disabled="!canUseQuickKeys" aria-label="上方向键" @pointerdown.prevent @click="sendShortcut('up')">↑</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Tab" @pointerdown.prevent @click="sendShortcut('tab')">Tab</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="左方向键" @pointerdown.prevent @click="sendShortcut('left')">←</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="下方向键" @pointerdown.prevent @click="sendShortcut('down')">↓</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="右方向键" @pointerdown.prevent @click="sendShortcut('right')">→</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Ctrl+C，中断当前命令" @pointerdown.prevent @click="sendShortcut('ctrl-c')">Ctrl+C</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Ctrl+D，发送 EOF" @pointerdown.prevent @click="sendShortcut('ctrl-d')">Ctrl+D</button>
          <button type="button" :disabled="!canUseQuickKeys" aria-label="Enter" @pointerdown.prevent @click="sendShortcut('enter')">Enter</button>
        </div>
        <template v-else>
          <div class="remote-quick-direction-grid" role="group" aria-label="方向键">
            <span class="remote-quick-empty" aria-hidden="true"></span>
            <button ref="firstQuickAction" type="button" :disabled="!canUseQuickKeys" aria-label="上方向键" @pointerdown.prevent @click="sendShortcut('up')">↑</button>
            <span class="remote-quick-empty" aria-hidden="true"></span>
            <button type="button" :disabled="!canUseQuickKeys" aria-label="左方向键" @pointerdown.prevent @click="sendShortcut('left')">←</button>
            <button type="button" :disabled="!canUseQuickKeys" aria-label="下方向键" @pointerdown.prevent @click="sendShortcut('down')">↓</button>
            <button type="button" :disabled="!canUseQuickKeys" aria-label="右方向键" @pointerdown.prevent @click="sendShortcut('right')">→</button>
          </div>
          <div class="remote-quick-control-grid" role="group" aria-label="控制键">
            <button v-for="action in QUICK_ACTIONS.slice(4)" :key="action.key" type="button" :disabled="!canUseQuickKeys" :aria-label="action.name" @pointerdown.prevent @click="sendShortcut(action.key)">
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
