import type { Terminal } from '@xterm/xterm'

export const SESSION_TOKEN_KEY = 'myserver.session-token'
export const QUICKBALL_ENABLED_KEY = 'myserver.remote-quickball-enabled'
export const QUICKBALL_POSITION_KEY = 'myserver.remote-quickball-position'
export const PIN_LENGTH = 5

export type QuickKey = 'up' | 'down' | 'left' | 'right' | 'escape' | 'ctrl-c' | 'ctrl-d' | 'tab' | 'enter'

export type StorageReader = Pick<Storage, 'getItem'>
export type StorageWriter = Pick<Storage, 'setItem'>
export type StorageRemover = Pick<Storage, 'removeItem'>
export type RemoteConnectionState = 'idle' | 'connecting' | 'connected' | 'disconnected' | 'ended'
export type QuickballPosition = { edge: 'left' | 'right'; topRatio: number }

const DEFAULT_QUICKBALL_POSITION: QuickballPosition = { edge: 'right', topRatio: 1 }

export function sanitizePinInput(value: string): string {
  return value.replace(/\D/g, '').slice(0, PIN_LENGTH)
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

export function createRemoteAuthMessage(token: string, sessionId: number) {
  return { type: 'auth', token, sessionId }
}

export function remoteMessageEffect(message: Record<string, unknown>, selectedSessionId: number | null) {
  if (message.type === 'ready') {
    return message.sessionId === selectedSessionId ? 'ready' as const : 'session-mismatch' as const
  }
  if (message.type === 'session_missing' || message.type === 'exited' || message.type === 'ended') {
    return 'session-ended' as const
  }
  if (message.type === 'auth_failed') return 'auth-failed' as const
  if (message.type === 'lan_disabled') return 'lan-disabled' as const
  if (message.type === 'input_rejected' || message.type === 'resize_rejected') return 'control-rejected' as const
  return 'other' as const
}

export function remoteCloseState(state: RemoteConnectionState): RemoteConnectionState {
  return state === 'connected' || state === 'connecting' ? 'disconnected' : state
}
