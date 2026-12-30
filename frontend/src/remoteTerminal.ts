import type { Terminal } from '@xterm/xterm'

export const SESSION_TOKEN_KEY = 'myserver.session-token'
export const QUICKBALL_ENABLED_KEY = 'myserver.remote-quickball-enabled'
export const QUICKBALL_POSITION_KEY = 'myserver.remote-quickball-position'
export const PIN_LENGTH = 5
export const PUBLIC_CHALLENGE_LENGTH = 12

export type RemotePairingInfo = { endpoint: 'lan' | 'public'; offline: boolean }

export async function probeRemotePairing(
  knownPublic = false,
  request: typeof fetch = (...args) => fetch(...args),
): Promise<RemotePairingInfo> {
  try {
    const response = await request('/api/pair/info', { cache: 'no-store' })
    if (response.ok) {
      const info = await response.json() as { endpoint?: unknown; codeLength?: unknown } | null
      if (info?.endpoint === 'public' || info?.codeLength === PUBLIC_CHALLENGE_LENGTH) {
        return { endpoint: 'public', offline: info.codeLength !== PUBLIC_CHALLENGE_LENGTH }
      }
      if (!knownPublic && info?.codeLength === PIN_LENGTH) return { endpoint: 'lan', offline: false }
    }
  } catch {
    // 配对 API 断线时，公网服务器仍可独立提供入口标识。
  }
  if (!knownPublic) {
    try {
      const response = await request('/__myserver/relay-info', { cache: 'no-store' })
      if (response.ok) {
        const info = await response.json() as { mode?: unknown } | null
        knownPublic = info?.mode === 'public-remote'
      }
    } catch {
      // 局域网旧版服务没有入口标识，保留五位 PIN 流程。
    }
  }
  return knownPublic ? { endpoint: 'public', offline: true } : { endpoint: 'lan', offline: false }
}

export type QuickKey = 'up' | 'down' | 'left' | 'right' | 'escape' | 'ctrl-c' | 'ctrl-d' | 'tab' | 'enter'
export type RemoteDrawerView = 'terminal' | 'git'

export type StorageReader = Pick<Storage, 'getItem'>
export type StorageWriter = Pick<Storage, 'setItem'>
export type StorageRemover = Pick<Storage, 'removeItem'>
export type RemoteConnectionState = 'idle' | 'connecting' | 'connected' | 'disconnected' | 'ended'
export type QuickballPosition = { edge: 'left' | 'right'; topRatio: number }
export type DeviceKind = 'phone' | 'tablet' | 'computer'
export type TerminalSize = { cols: number; rows: number }
export type RemoteProject = { path: string; name: string; active?: boolean }
export type RemoteSession = {
  id: number
  label: string
  directory: string
  projectPath?: string
  status: 'online'
  revision?: number
  createRequestId?: string
}
export type DeviceDetectionInput = {
  userAgent?: string
  platform?: string
  userAgentData?: { mobile?: boolean; platform?: string }
  maxTouchPoints?: number
}

export const DEVICE_KIND_LABELS: Record<DeviceKind, string> = {
  phone: '手机',
  tablet: '平板',
  computer: '电脑',
}

const DEFAULT_QUICKBALL_POSITION: QuickballPosition = { edge: 'right', topRatio: 1 }

export function detectDeviceKind(input: DeviceDetectionInput): DeviceKind {
  const userAgent = (input.userAgent ?? '').toLowerCase()
  const platform = (input.platform ?? '').toLowerCase()
  const hintPlatform = (input.userAgentData?.platform ?? '').toLowerCase()
  const mobileHint = input.userAgentData?.mobile
  const touchPoints = input.maxTouchPoints ?? 0

  if (userAgent.includes('ipad')) return 'tablet'
  if (
    userAgent.includes('iphone')
    || userAgent.includes('ipod')
    || userAgent.includes('windows phone')
    || userAgent.includes('iemobile')
    || userAgent.includes('blackberry')
  ) return 'phone'

  // iPadOS 桌面模式会把自己伪装成 Macintosh，触控点数是可靠的补充信号。
  if ((hintPlatform === 'macos' || platform === 'macintel' || userAgent.includes('macintosh')) && touchPoints > 1) {
    return 'tablet'
  }

  const android = userAgent.includes('android') || platform.includes('android') || hintPlatform === 'android'
  if (android) {
    if (mobileHint === true || userAgent.includes('mobile') || userAgent.includes('mobi')) return 'phone'
    return 'tablet'
  }
  if (mobileHint === true) return 'phone'
  if (userAgent.includes('mobi')) return 'phone'
  return 'computer'
}

type NavigatorWithUserAgentData = Navigator & {
  userAgentData?: { mobile?: boolean; platform?: string }
}

export function currentDeviceKind(): DeviceKind {
  if (typeof navigator === 'undefined') return 'computer'
  const current = navigator as NavigatorWithUserAgentData
  return detectDeviceKind({
    userAgent: current.userAgent,
    platform: current.platform,
    userAgentData: current.userAgentData,
    maxTouchPoints: current.maxTouchPoints,
  })
}

export function deviceKindLabel(kind: DeviceKind): string {
  return DEVICE_KIND_LABELS[kind]
}

export function shouldUseRemoteDrawer(isPortrait: boolean, kind: DeviceKind): boolean {
  return isPortrait || kind === 'tablet'
}

export function sanitizePinInput(value: string): string {
  return sanitizePairingCodeInput(value, PIN_LENGTH)
}

export function sanitizePairingCodeInput(value: string, length: number): string {
  return value.replace(/\D/g, '').slice(0, length)
}

export function remoteSessionProjectPath(session: RemoteSession): string {
  return session.projectPath || session.directory
}

export function remoteProjectsFromSessions(sessions: RemoteSession[]): RemoteProject[] {
  const seen = new Set<string>()
  const projects: RemoteProject[] = []
  for (const session of sessions) {
    const path = remoteSessionProjectPath(session)
    if (!path || seen.has(path)) continue
    seen.add(path)
    projects.push({ path, name: session.directory || path, active: projects.length === 0 })
  }
  return projects
}

export function applyRemoteSessionLabel(
  sessions: RemoteSession[],
  sessionId: number,
  label: string,
): RemoteSession[] {
  const normalized = label.trim()
  if (!normalized) return sessions
  let changed = false
  const next = sessions.map(session => {
    if (session.id !== sessionId || session.label === normalized) return session
    changed = true
    return { ...session, label: normalized }
  })
  return changed ? next : sessions
}

/**
 * 远程客户端不能用桌面端更大的 PTY 行列数撑破手机/平板容器。
 * 显示尺寸取“本机容器可容纳尺寸”和“共享 PTY 尺寸”的较小值；
 * 服务端仍可保持本机视口优先，不会因此改变桌面端 TUI。
 */
export function fitRemoteTerminalSize(
  viewport: TerminalSize | null,
  session: TerminalSize | null,
): TerminalSize | null {
  if (!viewport) return null
  if (!session) return viewport
  return {
    cols: Math.min(viewport.cols, session.cols),
    rows: Math.min(viewport.rows, session.rows),
  }
}

export function parseTerminalSize(value: unknown): TerminalSize | null {
  if (!value || typeof value !== 'object') return null
  const record = value as { cols?: unknown; rows?: unknown }
  if (typeof record.cols !== 'number' || typeof record.rows !== 'number') return null
  const cols = record.cols
  const rows = record.rows
  if (!Number.isFinite(cols) || !Number.isFinite(rows)) return null
  return {
    cols: Math.max(1, Math.min(500, Math.trunc(cols))),
    rows: Math.max(1, Math.min(200, Math.trunc(rows))),
  }
}

export function readSessionToken(storage: StorageReader): string {
  try {
    return storage.getItem(SESSION_TOKEN_KEY) ?? ''
  } catch {
    return ''
  }
}

export function writeSessionToken(storage: StorageWriter, token: string): void {
  try {
    storage.setItem(SESSION_TOKEN_KEY, token)
  } catch {
    // 当前标签页仍可使用令牌，浏览器存储不可用时不阻断配对。
  }
}

export function clearSessionToken(storage: StorageRemover): void {
  try {
    storage.removeItem(SESSION_TOKEN_KEY)
  } catch {
    // 忽略禁用的浏览器存储。
  }
}

export function readQuickballEnabled(storage: StorageReader): boolean {
  try {
    return storage.getItem(QUICKBALL_ENABLED_KEY) === 'true'
  } catch {
    return false
  }
}

export function writeQuickballEnabled(storage: StorageWriter, enabled: boolean): void {
  try {
    storage.setItem(QUICKBALL_ENABLED_KEY, String(enabled))
  } catch {
    // 浏览器禁用存储时仍保留本次页面的开关状态。
  }
}

export function readQuickballPosition(storage: StorageReader): QuickballPosition {
  try {
    const stored = storage.getItem(QUICKBALL_POSITION_KEY)
    if (!stored) return { ...DEFAULT_QUICKBALL_POSITION }
    const parsed = JSON.parse(stored) as Partial<QuickballPosition>
    return {
      edge: parsed.edge === 'left' ? 'left' : 'right',
      topRatio: typeof parsed.topRatio === 'number' && Number.isFinite(parsed.topRatio)
        ? Math.max(0, Math.min(1, parsed.topRatio))
        : DEFAULT_QUICKBALL_POSITION.topRatio,
    }
  } catch {
    return { ...DEFAULT_QUICKBALL_POSITION }
  }
}

export function writeQuickballPosition(storage: StorageWriter, position: QuickballPosition): void {
  try {
    storage.setItem(QUICKBALL_POSITION_KEY, JSON.stringify({
      edge: position.edge === 'left' ? 'left' : 'right',
      topRatio: Math.max(0, Math.min(1, position.topRatio)),
    }))
  } catch {
    // 球的位置仍在当前页面生效，存储不可用时回退为默认位置。
  }
}

export function quickKeyData(key: QuickKey, applicationCursorKeysMode: boolean): string {
  switch (key) {
    case 'up': return applicationCursorKeysMode ? '\u001bOA' : '\u001b[A'
    case 'down': return applicationCursorKeysMode ? '\u001bOB' : '\u001b[B'
    case 'right': return applicationCursorKeysMode ? '\u001bOC' : '\u001b[C'
    case 'left': return applicationCursorKeysMode ? '\u001bOD' : '\u001b[D'
    case 'escape': return '\u001b'
    case 'ctrl-c': return '\u0003'
    case 'ctrl-d': return '\u0004'
    case 'tab': return '\t'
    case 'enter': return '\r'
  }
}

export function sendQuickKey(terminal: Pick<Terminal, 'input' | 'modes'>, key: QuickKey): void {
  terminal.input(quickKeyData(key, terminal.modes.applicationCursorKeysMode), false)
}

export function createRemoteAuthMessage(
  token: string,
  sessionId: number,
  deviceKind: DeviceKind = 'computer',
) {
  return { type: 'auth', token, sessionId, deviceKind }
}

export function createRemoteCreateMessage(
  token: string,
  cwd: string,
  createRequestId: string,
  deviceKind: DeviceKind = 'computer',
) {
  return { type: 'auth', token, cwd, createRequestId, deviceKind }
}

export function remoteMessageEffect(message: Record<string, unknown>, selectedSessionId: number | null) {
  if (message.type === 'ready') {
    return selectedSessionId === null || message.sessionId === selectedSessionId
      ? 'ready' as const
      : 'session-mismatch' as const
  }
  if (message.type === 'session_missing' || message.type === 'exited' || message.type === 'ended') {
    return 'session-ended' as const
  }
  if (message.type === 'auth_failed') return 'auth-failed' as const
  if (message.type === 'lan_disabled') return 'lan-disabled' as const
  if (message.type === 'public_disabled') return 'public-disabled' as const
  if (message.type === 'input_rejected' || message.type === 'resize_rejected') return 'rejected' as const
  return 'other' as const
}

export function remoteCloseState(state: RemoteConnectionState): RemoteConnectionState {
  return state === 'connected' || state === 'connecting' ? 'disconnected' : state
}
