<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { FitAddon } from '@xterm/addon-fit'
import { Terminal } from '@xterm/xterm'
import { createBurstScheduler, type BurstScheduler } from '../burstScheduler'
import RemoteSourceControl from './RemoteSourceControl.vue'
import {
  clearSessionToken,
  createRemoteAuthMessage,
  createRemoteCreateMessage,
  currentDeviceKind,
  deviceKindLabel,
  fitRemoteTerminalSize,
  readQuickballEnabled,
  readQuickballPosition,
  readSessionToken,
  remoteCloseState,
  remoteMessageEffect,
  remoteProjectsFromSessions,
  remoteSessionProjectPath,
  parseTerminalSize,
  probeRemotePairing,
  PUBLIC_CHALLENGE_LENGTH,
  PIN_LENGTH,
  sanitizePairingCodeInput,
  sendQuickKey,
  shouldUseRemoteDrawer,
  writeQuickballEnabled,
  writeQuickballPosition,
  writeSessionToken,
  type QuickKey,
  type QuickballPosition,
  type RemoteDrawerView,
  type RemotePairingInfo,
  type RemoteProject,
  type RemoteSession,
  type TerminalSize,
} from '../remoteTerminal'
import {
  applySessionRemoved,
  applySessionSnapshot,
  applySessionUpsert,
  createSessionLifecycleState,
  parseSessionLifecycleMessage,
  sessionLifecycleRecords,
  type SessionLifecycleState,
} from '../sessionLifecycle'
import { BRAND_MARK, BRAND_MARK_COLORS, BRAND_MARK_VIEWBOX } from '../brandMark'
import { isCtrlVPaste } from '../terminalClipboard'
import { ensureTerminalFontLoaded, TERMINAL_FONT_FAMILY } from '../terminalFont'
import {
  normalizePowerShellReadlineRedraw,
  parseWindowsPtyInfo,
} from '../terminalDataTransform'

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
const pairingInfo = ref<RemotePairingInfo | null>(null)
const pairingInfoLoading = ref(false)
const publicOffline = computed(() => pairingInfo.value?.offline === true)
const isPublicPairing = computed(() => pairingInfo.value?.endpoint === 'public')
const pairingCodeLength = computed(() => isPublicPairing.value ? PUBLIC_CHALLENGE_LENGTH : PIN_LENGTH)
const secureTransport = location.protocol === 'https:'
const isLanPairing = computed(() => pairingInfo.value?.endpoint === 'lan')
const showLocalCaNote = computed(() => isLanPairing.value && secureTransport && location.port !== '' && location.port !== '443')
const isPortrait = ref(window.matchMedia('(orientation: portrait)').matches)
const usesLeftDrawer = computed(() => shouldUseRemoteDrawer(isPortrait.value, deviceKind))
const keyboardOpen = ref(false)
const quickballEnabled = ref(readQuickballEnabled(localStorage))
const quickballPosition = ref(readQuickballPosition(localStorage))
const quickballOpen = ref(false)
const drawerOpen = ref(false)
const drawerView = ref<RemoteDrawerView>('terminal')
const projects = ref<RemoteProject[]>([])
const remoteSessionLifecycle = ref<SessionLifecycleState>(createSessionLifecycleState())
const sessions = computed<RemoteSession[]>(() => sessionLifecycleRecords(remoteSessionLifecycle.value) as RemoteSession[])
const selectedProjectPath = ref('')
const selectedSessionId = ref<number | null>(null)
const attachedSessionId = ref<number | null>(null)
const creatingSession = ref(false)
const connectionState = ref<'idle' | 'connecting' | 'connected' | 'disconnected' | 'ended'>('idle')
const pairingState = ref<'unpaired' | 'checking' | 'paired' | 'error'>('unpaired')
const PUBLIC_OFFLINE_MESSAGE = '请确保本机电脑已开机、myserver 正在运行，并且已开启公网远程访问，然后重试连接。'
const message = ref('输入电脑本机工作台顶部显示的五位数字 PIN。')
const remoteNotice = ref('')
const refreshing = ref(false)

const terminalHost = ref<HTMLDivElement | null>(null)
const remoteShell = ref<HTMLElement | null>(null)
const drawerButton = ref<HTMLButtonElement | null>(null)
const drawerCloseButton = ref<HTMLButtonElement | null>(null)
const quickballButton = ref<HTMLButtonElement | null>(null)
const firstQuickAction = ref<HTMLButtonElement | null>(null)
const terminal = new Terminal({
  cursorBlink: true,
  fontSize: 14,
  lineHeight: 1.35,
  scrollback: 5000,
  fontFamily: TERMINAL_FONT_FAMILY,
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
let eventsSocket: WebSocket | undefined
let eventsReconnectTimer: number | undefined
let eventsReconnectAttempt = 0
let eventsResyncPending = false
let heartbeatTimer: number | undefined
let visualViewport: VisualViewport | null = null
let orientationMedia: MediaQueryList | undefined
let terminalObserver: ResizeObserver | undefined
let noticeTimer: number | undefined
const visualHeight = ref(window.visualViewport?.height ?? window.innerHeight)
let lastReportedSize: TerminalSize | null = null
let lastSessionSize: TerminalSize | null = null
let pendingConnection: PendingConnection | undefined
let quickballDrag: { pointerId: number; startX: number; startY: number; moved: boolean } | undefined
let suppressQuickballClick = false
let terminalDisposed = false
let windowsPty: ReturnType<typeof parseWindowsPtyInfo>
let shellDialect = ''

const selectedProject = computed(() => projects.value.find(project => project.path === selectedProjectPath.value))
const projectSessions = computed(() => sessions.value.filter(session => remoteSessionProjectPath(session) === selectedProjectPath.value))
const selectedSession = computed(() => projectSessions.value.find(session => session.id === selectedSessionId.value))
const sessionSelectionValue = computed(() => {
  if (creatingSession.value) return '__creating'
  return selectedSessionId.value === null ? '' : String(selectedSessionId.value)
})
const connectionLabel = computed(() => {
  if (publicOffline.value) return '本机电脑未连接'
  if (connectionState.value === 'connecting') return '正在连接'
  if (connectionState.value === 'connected') return '已连接 · 可输入'
  if (connectionState.value === 'disconnected') return '连接中断'
  if (connectionState.value === 'ended') return '终端已结束'
  return pairingState.value === 'paired' ? (projects.value.length ? '选择终端' : '等待项目') : '尚未配对'
})
const statusAnnouncement = computed(() => `${connectionLabel.value}。${message.value}`)
const canUseQuickKeys = computed(() => connectionState.value === 'connected')

watch(pairingState, state => {
  if (state === 'paired') openEventsSocket()
  else {
    drawerOpen.value = false
    closeEventsSocket()
  }
})

function connectionFailureMessage() {
  if (isPublicPairing.value) return '无法连接电脑服务，请检查本机电脑和公网远程访问状态。'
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

function openDrawer() {
  if (!usesLeftDrawer.value || pairingState.value !== 'paired') return
  quickballOpen.value = false
  drawerOpen.value = true
  void nextTick(() => drawerCloseButton.value?.focus())
}

function closeDrawer(restoreFocus = true) {
  if (!drawerOpen.value) return
  drawerOpen.value = false
  if (restoreFocus) void nextTick(() => drawerButton.value?.focus())
}

function toggleDrawer() {
  if (drawerOpen.value) closeDrawer()
  else openDrawer()
}

function selectDrawerView(view: RemoteDrawerView) {
  drawerView.value = view
}

function handleRemoteUnauthorized() {
  if (pairingState.value === 'unpaired') return
  pairingState.value = 'error'
  sessionToken.value = ''
  clearSessionToken(sessionStorage)
  setRemoteError(isPublicPairing.value
    ? '会话令牌已失效，请重新输入 12 位一次性配对码。'
    : '会话令牌已失效，请重新输入五位数字 PIN。')
  closeSocket()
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

function closeEventsSocket() {
  if (eventsReconnectTimer !== undefined) {
    window.clearTimeout(eventsReconnectTimer)
    eventsReconnectTimer = undefined
  }
  eventsResyncPending = false
  const previous = eventsSocket
  eventsSocket = undefined
  if (previous && previous.readyState < WebSocket.CLOSING) previous.close()
}

function handleRemoteAccessDisabled(message: string) {
  pairingState.value = 'unpaired'
  connectionState.value = 'ended'
  creatingSession.value = false
  pendingConnection = undefined
  attachedSessionId.value = null
  sessionToken.value = ''
  clearSessionToken(sessionStorage)
  closeSocket()
  closeEventsSocket()
  setRemoteError(message)
}

function reconcileRemoteSessionCollection() {
  if (selectedSessionId.value !== null
    && !projectSessions.value.some(session => session.id === selectedSessionId.value)) {
    selectedSessionId.value = null
  }
  if (attachedSessionId.value !== null
    && !sessions.value.some(session => session.id === attachedSessionId.value)) {
    connectionState.value = 'ended'
    creatingSession.value = false
    pendingConnection = undefined
    terminal.options.disableStdin = true
    attachedSessionId.value = null
    closeSocket()
    setRemoteError('这个终端已结束。请选择其他终端或新建终端。')
  }
}

function requestRemoteSessionResync() {
  if (pairingState.value !== 'paired' || !sessionToken.value || eventsResyncPending) return
  eventsResyncPending = true
  if (eventsSocket?.readyState === WebSocket.OPEN) {
    eventsSocket.send(JSON.stringify({ type: 'resync' }))
  } else {
    void loadSessions(sessionToken.value, { silent: true })
  }
}

function applyRemoteSessionLifecycle(message: ReturnType<typeof parseSessionLifecycleMessage>) {
  if (!message) return
  let result
  if (message.type === 'session_snapshot') {
    result = applySessionSnapshot(remoteSessionLifecycle.value, message)
    eventsResyncPending = false
  } else if (message.type === 'session_upsert') {
    result = applySessionUpsert(remoteSessionLifecycle.value, message)
  } else {
    result = applySessionRemoved(remoteSessionLifecycle.value, message)
  }
  remoteSessionLifecycle.value = result.state
  reconcileRemoteSessionCollection()
  if (result.needsResync) requestRemoteSessionResync()
  if (message.type === 'session_upsert'
    && !projects.value.some(project => project.path === remoteSessionProjectPath(message.session))) {
    void loadSessions(sessionToken.value, { silent: true })
  }
}

function scheduleEventsReconnect() {
  if (eventsReconnectTimer !== undefined || pairingState.value !== 'paired' || !sessionToken.value) return
  const delay = Math.min(5000, 250 * (2 ** Math.min(eventsReconnectAttempt, 4)))
  eventsReconnectAttempt += 1
  eventsReconnectTimer = window.setTimeout(() => {
    eventsReconnectTimer = undefined
    openEventsSocket()
  }, delay)
}

function resumeEventsSync() {
  if (pairingState.value !== 'paired' || !sessionToken.value || document.hidden) return
  if (eventsSocket?.readyState === WebSocket.OPEN) {
    requestRemoteSessionResync()
    return
  }
  if (eventsReconnectTimer !== undefined) {
    window.clearTimeout(eventsReconnectTimer)
    eventsReconnectTimer = undefined
  }
  eventsReconnectAttempt = 0
  openEventsSocket()
}

function openEventsSocket() {
  if (pairingState.value !== 'paired' || !sessionToken.value) return
  if (eventsSocket && (eventsSocket.readyState === WebSocket.CONNECTING || eventsSocket.readyState === WebSocket.OPEN)) return
  const activeSocket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws/events`)
  eventsSocket = activeSocket
  activeSocket.onopen = () => {
    if (eventsSocket !== activeSocket) return
    activeSocket.send(JSON.stringify({ type: 'auth', token: sessionToken.value }))
  }
  activeSocket.onmessage = event => {
    if (eventsSocket !== activeSocket || typeof event.data !== 'string') return
    let incoming: Record<string, unknown>
    try {
      incoming = JSON.parse(event.data) as Record<string, unknown>
    } catch {
      return
    }
    if (incoming.type === 'ready') {
      eventsReconnectAttempt = 0
      // 重新连接后顺带刷新项目列表；会话集合由紧随其后的版本化快照修复。
      void loadSessions(sessionToken.value, { silent: true })
      return
    }
    if (incoming.type === 'heartbeat') return
    if (incoming.type === 'session_sync_required') {
      requestRemoteSessionResync()
      return
    }
    const lifecycle = parseSessionLifecycleMessage(incoming)
    if (lifecycle) {
      applyRemoteSessionLifecycle(lifecycle)
      return
    }
    // 兼容旧服务端的单字段改名事件；新服务端统一发送 session_upsert。
    if (incoming.type === 'session_renamed') {
      const sessionId = incoming.sessionId
      const label = incoming.label
      if (typeof sessionId !== 'number' || typeof label !== 'string') return
      const current = remoteSessionLifecycle.value.sessions[sessionId]
      if (current) {
        remoteSessionLifecycle.value = {
          ...remoteSessionLifecycle.value,
          sessions: {
            ...remoteSessionLifecycle.value.sessions,
            [sessionId]: { ...current, label },
          },
        }
      } else {
        void loadSessions(sessionToken.value, { silent: true })
      }
      return
    }
    if (incoming.type === 'auth_failed') {
      handleRemoteUnauthorized()
      return
    }
    if (incoming.type === 'lan_disabled') {
      handleRemoteAccessDisabled('电脑已关闭局域网访问，连接已中断。')
      return
    }
    if (incoming.type === 'public_disabled') {
      handleRemoteAccessDisabled('电脑已关闭公网访问，连接已中断。')
    }
  }
  activeSocket.onerror = () => {
    if (eventsSocket === activeSocket) activeSocket.close()
  }
  activeSocket.onclose = () => {
    if (eventsSocket !== activeSocket) return
    eventsSocket = undefined
    eventsResyncPending = false
    scheduleEventsReconnect()
  }
}

function onPinInput(event: Event) {
  pinInput.value = sanitizePairingCodeInput(
    (event.currentTarget as HTMLInputElement).value,
    pairingCodeLength.value,
  )
}

function markPublicOffline() {
  pairingInfo.value = { endpoint: 'public', offline: true }
  pairingState.value = 'unpaired'
  message.value = PUBLIC_OFFLINE_MESSAGE
  clearRemoteNotice()
}

async function loadPairingInfo() {
  if (pairingInfoLoading.value) return
  pairingInfoLoading.value = true
  try {
    const info = await probeRemotePairing(isPublicPairing.value)
    if (terminalDisposed) return
    if (info.offline) {
      markPublicOffline()
      return
    }
    pairingInfo.value = info
    pinInput.value = sanitizePairingCodeInput(pinInput.value, pairingCodeLength.value)
    if (sessionToken.value) {
      pairingState.value = 'checking'
      message.value = '正在验证会话令牌…'
      await loadSessions()
    } else {
      message.value = isPublicPairing.value
        ? '输入电脑本机工作台显示的 12 位一次性配对码。'
        : '输入电脑本机工作台顶部显示的五位数字 PIN。'
    }
  } finally {
    pairingInfoLoading.value = false
  }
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
    if (response.status === 503 && isPublicPairing.value && pairingState.value !== 'paired') {
      markPublicOffline()
      return false
    }
    if (response.status === 401) {
      handleRemoteUnauthorized()
      return false
    }
    if (!response.ok) {
      setRemoteError(`服务返回错误（HTTP ${response.status}）。`)
      return false
    }
    const result = await response.json() as {
      epoch?: unknown
      revision?: unknown
      projects?: RemoteProject[]
      sessions?: RemoteSession[]
    }
    const nextSessions = Array.isArray(result.sessions) ? result.sessions : []
    const snapshot = parseSessionLifecycleMessage({
      type: 'session_snapshot',
      epoch: result.epoch,
      revision: result.revision,
      sessions: nextSessions,
    })
    if (snapshot?.type === 'session_snapshot') {
      remoteSessionLifecycle.value = applySessionSnapshot(remoteSessionLifecycle.value, snapshot).state
      eventsResyncPending = false
    } else {
      const legacyRevision = Math.max(1, remoteSessionLifecycle.value.revision)
      remoteSessionLifecycle.value = {
        ...createSessionLifecycleState(),
        epoch: remoteSessionLifecycle.value.epoch || 'legacy',
        revision: legacyRevision,
        baselineRevision: legacyRevision,
        sessions: Object.fromEntries(nextSessions.map(session => [
          session.id,
          { ...session, revision: session.revision ?? legacyRevision },
        ])),
      }
    }
    const nextProjects = Array.isArray(result.projects) && result.projects.length
      ? result.projects
      : remoteProjectsFromSessions(sessions.value)
    const previousProjectPath = selectedProjectPath.value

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
    reconcileRemoteSessionCollection()
    pairingState.value = 'paired'
    openEventsSocket()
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
  if (pairingInfoLoading.value || publicOffline.value || pairingState.value === 'checking') return
  const submittedPin = sanitizePairingCodeInput(pinInput.value, pairingCodeLength.value)
  if (submittedPin.length !== pairingCodeLength.value) {
    pairingState.value = 'error'
    setRemoteError(isPublicPairing.value
      ? '请输入完整的 12 位一次性配对码。'
      : '请输入电脑本机工作台顶部显示的五位数字 PIN。')
    return
  }
  pairingState.value = 'checking'
  message.value = '正在验证配对码…'
  try {
    const response = await fetch('/api/pair', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(isPublicPairing.value ? { code: submittedPin } : { pin: submittedPin }),
    })
    if (response.status === 503 && isPublicPairing.value) {
      markPublicOffline()
      return
    }
    const body = await response.json().catch(() => null) as { token?: string; error?: string; retryAfterSeconds?: number } | null
    if (response.status === 401) {
      pairingState.value = 'error'
      setRemoteError(isPublicPairing.value
        ? '配对码无效或已过期，请在本机工作台重新生成。'
        : 'PIN 不正确，请检查电脑本机工作台顶部显示的五位数字。')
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
  selectProject(path)
}

function selectDrawerProject(path: string) {
  if (!path || path === selectedProjectPath.value) return
  selectProject(path)
}

function selectProject(path: string) {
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
    closeDrawer(false)
    return
  }
  if (!value) {
    selectedSessionId.value = null
    resetRemoteConnection()
    message.value = defaultSessionMessage()
    clearRemoteNotice()
    closeDrawer(false)
    return
  }
  const sessionId = Number(value)
  if (!Number.isSafeInteger(sessionId) || !projectSessions.value.some(session => session.id === sessionId)) return
  selectDrawerSession(sessionId)
}

function selectDrawerSession(sessionId: number) {
  if (!projectSessions.value.some(session => session.id === sessionId)) return
  selectedSessionId.value = sessionId
  resetRemoteConnection()
  closeDrawer(false)
  connectSelectedSession()
}

function createDrawerSession() {
  createSessionInSelectedProject()
  closeDrawer(false)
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
      terminal.write(normalizePowerShellReadlineRedraw(new Uint8Array(event.data), shellDialect))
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
      windowsPty = parseWindowsPtyInfo(incoming.pty)
      const shell = incoming.shell as { dialect?: unknown } | undefined
      shellDialect = typeof shell?.dialect === 'string' ? shell.dialect : ''
      if (windowsPty) terminal.options.windowsPty = windowsPty
      const readyLifecycle = parseSessionLifecycleMessage({
        type: 'session_upsert',
        epoch: incoming.epoch,
        revision: incoming.revision,
        session: incoming.session,
      })
      if (readyLifecycle) applyRemoteSessionLifecycle(readyLifecycle)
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
      setRemoteError(isPublicPairing.value
        ? '会话令牌已失效，请重新输入 12 位一次性配对码。'
        : '会话令牌已失效，请重新输入五位数字 PIN。')
      closeSocket()
      return
    }
    if (effect === 'lan-disabled') {
      handleRemoteAccessDisabled('电脑已关闭局域网访问，连接已中断。')
      return
    }
    if (effect === 'public-disabled') {
      handleRemoteAccessDisabled('电脑已关闭公网访问，连接已中断。')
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
    lastSessionSize = null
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
  lastSessionSize = null
}

function fitTerminalToViewport() {
  const viewport = parseTerminalSize(fitAddon.proposeDimensions())
  const size = fitRemoteTerminalSize(viewport, lastSessionSize)
  if (!size) return
  if (terminal.cols !== size.cols || terminal.rows !== size.rows) {
    terminal.resize(size.cols, size.rows)
  }
}

function applySessionSize(size: TerminalSize | null) {
  if (!size) return
  lastSessionSize = size
  fitTerminalToViewport()
}

function reportViewport() {
  if (connectionState.value !== 'connected' || socket?.readyState !== WebSocket.OPEN) return
  const size = parseTerminalSize(fitAddon.proposeDimensions())
  if (!size) return
  if (lastReportedSize?.cols === size.cols && lastReportedSize.rows === size.rows) return
  lastReportedSize = size
  socket.send(JSON.stringify({ type: 'resize', cols: size.cols, rows: size.rows }))
}

function updateViewportLayout() {
  fitTerminalToViewport()
  reportViewport()
}

function scheduleViewportReport() {
  resizeScheduler.schedule(updateViewportLayout)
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
  if (drawerOpen.value) {
    const target = event.target
    if (target instanceof Node && !targetIsDrawerSurface(target)) closeDrawer()
  }
  if (!quickballOpen.value) return
  const target = event.target
  if (target instanceof Node && !targetIsQuickballSurface(target)) quickballOpen.value = false
}

function targetIsDrawerSurface(target: Node) {
  return !!document.querySelector('.remote-drawer')?.contains(target)
    || !!document.querySelector('.remote-drawer-trigger')?.contains(target)
}

function targetIsQuickballSurface(target: Node) {
  return !!document.querySelector('.remote-quickball')?.contains(target)
    || !!document.querySelector('.remote-quick-panel')?.contains(target)
}

function handleEscape(event: KeyboardEvent) {
  if (event.key !== 'Escape') return
  if (drawerOpen.value) {
    event.preventDefault()
    event.stopPropagation()
    closeDrawer()
    return
  }
  if (!quickballOpen.value) return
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
  if (!usesLeftDrawer.value) closeDrawer(false)
  void nextTick(scheduleViewportReport)
}

onMounted(() => {
  void loadPairingInfo()
  orientationMedia = window.matchMedia('(orientation: portrait)')
  isPortrait.value = orientationMedia.matches
  orientationMedia.addEventListener('change', updateOrientation)
  terminal.options.disableStdin = true
  terminal.attachCustomKeyEventHandler(event => !(windowsPty && isCtrlVPaste(event)))
  terminal.onData(data => {
    if (connectionState.value === 'connected' && socket?.readyState === WebSocket.OPEN) {
      socket.send(JSON.stringify({ type: 'input', data }))
    }
  })

  visualViewport = window.visualViewport
  terminalObserver = new ResizeObserver(scheduleViewportReport)
  if (terminalHost.value) terminalObserver.observe(terminalHost.value)
  // 页面先挂载；这里只等待终端字体，避免手机端图标先闪成空心矩形。
  void ensureTerminalFontLoaded().then(() => {
    if (terminalDisposed || !terminalHost.value) return
    terminal.loadAddon(fitAddon)
    terminal.open(terminalHost.value)
    if (isTouchDevice) {
      terminal.textarea?.setAttribute('inputmode', 'none')
      terminal.textarea?.addEventListener('blur', handleTextareaBlur)
    }
    fitTerminalToViewport()
    scheduleViewportReport()
  })
  visualViewport?.addEventListener('resize', updateVisualViewport)
  visualViewport?.addEventListener('scroll', updateVisualViewport)
  window.addEventListener('resize', updateVisualViewport)
  document.addEventListener('pointerdown', handleDocumentPointer)
  document.addEventListener('keydown', handleEscape, true)
  document.addEventListener('visibilitychange', resumeEventsSync)
  window.addEventListener('focus', resumeEventsSync)
  window.addEventListener('online', resumeEventsSync)
  window.addEventListener('pagehide', handlePageHide)
  heartbeatTimer = window.setInterval(() => {
    if (socket?.readyState === WebSocket.OPEN) {
      socket.send(JSON.stringify({ type: 'heartbeat' }))
    }
    if (eventsSocket?.readyState === WebSocket.OPEN) {
      eventsSocket.send(JSON.stringify({ type: 'heartbeat' }))
      requestRemoteSessionResync()
    }
  }, 10_000)
  updateVisualViewport()

})

onBeforeUnmount(() => {
  terminalDisposed = true
  if (heartbeatTimer !== undefined) window.clearInterval(heartbeatTimer)
  orientationMedia?.removeEventListener('change', updateOrientation)
  visualViewport?.removeEventListener('resize', updateVisualViewport)
  visualViewport?.removeEventListener('scroll', updateVisualViewport)
  terminalObserver?.disconnect()
  terminal.textarea?.removeEventListener('blur', handleTextareaBlur)
  window.removeEventListener('resize', updateVisualViewport)
  document.removeEventListener('pointerdown', handleDocumentPointer)
  document.removeEventListener('keydown', handleEscape, true)
  document.removeEventListener('visibilitychange', resumeEventsSync)
  window.removeEventListener('focus', resumeEventsSync)
  window.removeEventListener('online', resumeEventsSync)
  window.removeEventListener('pagehide', handlePageHide)
  clearRemoteNotice()
  resizeScheduler.cancel()
  closeEventsSocket()
  closeSocket()
  terminal.dispose()
  document.documentElement.style.removeProperty('--remote-visual-top')
  document.documentElement.style.removeProperty('--remote-visual-height')
  document.documentElement.style.removeProperty('--remote-visual-width')
})

</script>

<template>
  <main ref="remoteShell" class="remote-shell" :class="[isPortrait ? 'remote-portrait' : 'remote-landscape', pairingState === 'paired' ? 'is-paired' : 'is-unpaired', { 'keyboard-open': keyboardOpen, 'drawer-layout': usesLeftDrawer && pairingState === 'paired' }]">
    <p class="visually-hidden" role="status" aria-live="polite" aria-atomic="true">{{ statusAnnouncement }}</p>
    <header class="remote-header">
      <div class="remote-header-row">
        <div class="remote-header-leading">
          <button
            v-if="usesLeftDrawer && pairingState === 'paired'"
            ref="drawerButton"
            class="remote-drawer-trigger"
            type="button"
            aria-label="打开终端与 Git 导航"
            aria-controls="remote-navigation-drawer"
            :aria-expanded="drawerOpen"
            @click="toggleDrawer"
          >
            <span></span><span></span><span></span>
          </button>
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
        </div>
        <div class="remote-header-actions">
          <span v-if="!isPortrait" class="remote-device-badge" :title="`当前设备类型：${deviceLabel}`">{{ deviceLabel }}</span>
          <span class="remote-pair-state" :class="publicOffline ? 'error' : pairingState"><i aria-hidden="true"></i>{{ publicOffline ? '未连接' : pairingState === 'paired' ? (isPortrait ? '已验证' : '已配对') : pairingState === 'checking' ? '验证中' : pairingState === 'error' ? '需重试' : isPublicPairing ? '待配对' : '需 PIN' }}</span>
          <button
            v-if="usesLeftDrawer && pairingState === 'paired'"
            class="remote-keyboard-button remote-header-keyboard"
            :class="{ active: keyboardOpen }"
            type="button"
            :aria-label="keyboardOpen ? '收起软键盘' : '打开软键盘'"
            :aria-pressed="keyboardOpen"
            @pointerdown.prevent
            @click="toggleSoftKeyboard"
          >{{ keyboardOpen ? '收起' : '键盘' }}</button>
          <button
            v-if="!isPortrait"
            class="remote-quickball-switch"
            type="button"
            role="switch"
            :aria-checked="quickballEnabled"
            aria-label="启用快捷按键"
            @click="toggleQuickball"
          >
            <span>快捷按键</span><i aria-hidden="true"></i>
          </button>
        </div>
      </div>
      <label v-if="pairingState === 'paired' && !usesLeftDrawer" class="remote-project-picker" for="remote-project-select">
        <span class="remote-project-label">项目</span>
        <select id="remote-project-select" :value="selectedProjectPath" :title="selectedProject?.path" :disabled="!projects.length" @change="chooseProject">
          <option v-if="!projects.length" value="">电脑工作台尚未打开项目</option>
          <option v-for="project in projects" :key="project.path" :value="project.path">{{ project.name }}</option>
        </select>
      </label>
    </header>

    <Transition name="remote-drawer">
      <div
        v-if="drawerOpen && usesLeftDrawer && pairingState === 'paired'"
        class="remote-drawer-layer"
        @pointerdown.self="closeDrawer()"
      >
        <aside id="remote-navigation-drawer" class="remote-drawer" role="dialog" aria-modal="true" aria-label="远程导航">
          <div class="remote-drawer-heading">
            <div class="remote-drawer-tabs" role="tablist" aria-label="抽屉内容">
              <button
                id="remote-drawer-terminal-tab"
                class="remote-drawer-tab"
                :class="{ active: drawerView === 'terminal' }"
                type="button"
                role="tab"
                :aria-selected="drawerView === 'terminal'"
                aria-controls="remote-drawer-terminal-panel"
                @click="selectDrawerView('terminal')"
              >终端</button>
              <button
                id="remote-drawer-git-tab"
                class="remote-drawer-tab"
                :class="{ active: drawerView === 'git' }"
                type="button"
                role="tab"
                :aria-selected="drawerView === 'git'"
                aria-controls="remote-drawer-git-panel"
                @click="selectDrawerView('git')"
              >Git</button>
            </div>
            <button ref="drawerCloseButton" class="remote-drawer-close" type="button" aria-label="关闭导航" @click="closeDrawer()">×</button>
          </div>

          <div
            v-show="drawerView === 'terminal'"
            id="remote-drawer-terminal-panel"
            class="remote-drawer-body remote-drawer-terminal-panel"
            role="tabpanel"
            aria-labelledby="remote-drawer-terminal-tab"
          >
            <div class="remote-drawer-section">
              <span class="remote-drawer-label">项目</span>
              <div class="remote-drawer-projects" role="listbox" aria-label="项目文件夹">
                <button
                  v-for="project in projects"
                  :key="project.path"
                  class="remote-drawer-project"
                  :class="{ active: project.path === selectedProjectPath }"
                  type="button"
                  role="option"
                  :aria-selected="project.path === selectedProjectPath"
                  :title="project.path"
                  @click="selectDrawerProject(project.path)"
                >
                  <span class="remote-drawer-project-name">{{ project.name }}</span>
                  <span class="remote-drawer-project-path">{{ project.path }}</span>
                </button>
                <p v-if="!projects.length" class="remote-drawer-empty">电脑工作台尚未打开项目文件夹。</p>
              </div>
            </div>

            <div class="remote-drawer-section remote-drawer-sessions">
              <span class="remote-drawer-label">终端</span>
              <button
                v-for="session in projectSessions"
                :key="session.id"
                class="remote-drawer-session"
                :class="{ active: session.id === selectedSessionId }"
                type="button"
                :aria-pressed="session.id === selectedSessionId"
                @click="selectDrawerSession(session.id)"
              >
                <span class="remote-drawer-session-dot" :class="session.id === attachedSessionId ? connectionState : 'online'" aria-hidden="true"></span>
                <span class="remote-drawer-session-copy">
                  <strong>{{ session.label }}</strong>
                  <small v-if="session.id === attachedSessionId && connectionState === 'connected'">当前已连接</small>
                  <small v-else>在线终端</small>
                </span>
              </button>
              <p v-if="selectedProject && !projectSessions.length" class="remote-drawer-empty">这个项目还没有终端。</p>
              <button
                class="remote-drawer-new"
                type="button"
                :disabled="!selectedProject || creatingSession"
                @click="createDrawerSession"
              >
                <span aria-hidden="true">＋</span> 新建终端
              </button>
            </div>

            <div class="remote-drawer-settings">
              <button
                class="remote-quickball-switch"
                type="button"
                role="switch"
                :aria-checked="quickballEnabled"
                aria-label="启用快捷按键"
                @click="toggleQuickball"
              >
                <span>快捷按键</span><i aria-hidden="true"></i>
              </button>
            </div>

            <button class="remote-drawer-refresh" type="button" :disabled="refreshing || creatingSession" @click="loadSessions()">
              {{ refreshing ? '正在刷新…' : '刷新终端列表' }}
            </button>
          </div>

          <div
            v-show="drawerView === 'git'"
            id="remote-drawer-git-panel"
            class="remote-drawer-body remote-drawer-git-panel"
            role="tabpanel"
            aria-labelledby="remote-drawer-git-tab"
          >
            <RemoteSourceControl
              v-if="drawerView === 'git' && selectedProject"
              :key="selectedProject.path"
              :token="sessionToken"
              :project="selectedProject"
              @unauthorized="handleRemoteUnauthorized"
            />
            <p v-else class="remote-drawer-empty">电脑工作台尚未打开项目文件夹。</p>
          </div>
        </aside>
      </div>
    </Transition>

    <section v-if="pairingState !== 'paired'" class="remote-pairing">
      <div class="remote-pairing-copy">
        <h1>{{ publicOffline ? '本机电脑未连接' : isPortrait ? '连上电脑里的终端' : '连接电脑上的终端' }}</h1>
        <p v-if="publicOffline">{{ PUBLIC_OFFLINE_MESSAGE }}</p>
        <p v-else-if="isPublicPairing">输入本机工作台显示的 12 位一次性配对码。配对码 5 分钟后失效。</p>
        <p v-else-if="isPortrait">输入电脑本机工作台顶部显示的五位数字 PIN。PIN 只用于换取本次服务有效的会话令牌。</p>
        <p v-else>五位数字 PIN 显示在电脑本机工作台顶部或设置页中。</p>
      </div>
      <button v-if="publicOffline" class="remote-pair-retry" type="button" :disabled="pairingInfoLoading" @click="loadPairingInfo">
        {{ pairingInfoLoading ? '正在连接…' : '重试连接' }}
      </button>
      <p v-else-if="!pairingInfo || pairingInfoLoading" class="remote-pair-loading" role="status">{{ pairingState === 'checking' ? '正在验证会话令牌…' : '正在读取配对方式…' }}</p>
      <form v-else class="remote-pair-form" @submit.prevent="pair">
        <label for="remote-pin-input">{{ isPublicPairing ? '12 位一次性配对码' : '五位数字 PIN' }}</label>
        <input
          id="remote-pin-input"
          :value="pinInput"
          autocomplete="one-time-code"
          autocapitalize="off"
          spellcheck="false"
          inputmode="numeric"
          :maxlength="pairingCodeLength"
          type="text"
          :placeholder="isPublicPairing ? '输入 12 位数字' : '输入 5 位数字'"
          @input="onPinInput"
        />
        <button type="submit" :disabled="pairingState === 'checking'">{{ pairingState === 'checking' ? '正在验证…' : '连接电脑' }}</button>
      </form>
      <p v-if="pairingState === 'error' && message" class="remote-pair-error">{{ message }}</p>
      <div v-if="showLocalCaNote" class="remote-trust-note">
        <span>当前使用 HTTPS 和 WSS，证书由 myserver 本地 CA 签发。浏览器提示不受信任时，可先继续一次并下载 CA 证书；安装信任后即可无警告连接。</span>
        <a href="/ca.crt" download>下载 CA 证书</a>
      </div>
      <div v-else-if="isLanPairing && !secureTransport" class="remote-trust-note remote-plaintext-note">
        <span>当前使用明文 HTTP / WS。PIN、会话令牌和终端内容不会加密，仅应在可信局域网使用。</span>
      </div>
    </section>

    <section v-else-if="!usesLeftDrawer" class="remote-session-picker">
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
        v-if="isTouchDevice && !isPortrait"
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
        aria-label="快捷按键"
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
