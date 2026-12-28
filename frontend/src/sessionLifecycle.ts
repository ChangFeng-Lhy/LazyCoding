export type SessionLabelSource = 'auto' | 'manual'

export type SessionRecord = {
  id: number
  label: string
  labelSource?: SessionLabelSource
  directory: string
  projectPath?: string
  status: 'online'
  revision?: number
  createRequestId?: string
}

export type LifecycleSession = SessionRecord & { revision: number }

export type SessionSnapshotMessage = {
  type: 'session_snapshot'
  epoch: string
  revision: number
  sessions: SessionRecord[]
}

export type SessionUpsertMessage = {
  type: 'session_upsert'
  epoch: string
  revision: number
  session: SessionRecord
}

export type SessionRemovedMessage = {
  type: 'session_removed'
  epoch: string
  revision: number
  sessionId: number
}

export type SessionLifecycleMessage =
  | SessionSnapshotMessage
  | SessionUpsertMessage
  | SessionRemovedMessage

export type SessionLifecycleState = {
  epoch: string
  revision: number
  baselineRevision: number
  sessions: Record<number, LifecycleSession>
  removedRevisions: Record<number, number>
}

export type SessionLifecycleApplyResult = {
  state: SessionLifecycleState
  changed: boolean
  removedIds: number[]
  needsResync: boolean
}

export function createSessionLifecycleState(): SessionLifecycleState {
  return {
    epoch: '',
    revision: 0,
    baselineRevision: 0,
    sessions: {},
    removedRevisions: {},
  }
}

function safeRevision(value: unknown): number | null {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : null
}

function safeSessionId(value: unknown): number | null {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0 ? value : null
}

function normalizeSession(value: unknown, fallbackRevision: number): LifecycleSession | null {
  if (!value || typeof value !== 'object') return null
  const record = value as Record<string, unknown>
  const id = safeSessionId(record.id)
  if (id === null || typeof record.label !== 'string' || record.status !== 'online') return null
  const directory = typeof record.directory === 'string' && record.directory
    ? record.directory
    : record.label
  const projectPath = typeof record.projectPath === 'string' && record.projectPath ? record.projectPath : undefined
  const revision = safeRevision(record.revision) ?? fallbackRevision
  const createRequestId = typeof record.createRequestId === 'string' && record.createRequestId
    ? record.createRequestId
    : undefined
  const labelSource = record.labelSource === 'auto' || record.labelSource === 'manual'
    ? record.labelSource
    : undefined
  return {
    id,
    label: record.label,
    ...(labelSource ? { labelSource } : {}),
    directory,
    projectPath,
    status: 'online',
    revision,
    ...(createRequestId ? { createRequestId } : {}),
  }
}

function sameLifecycleSession(left: LifecycleSession | undefined, right: LifecycleSession | undefined) {
  if (!left || !right) return left === right
  return left.id === right.id
    && left.label === right.label
    && left.labelSource === right.labelSource
    && left.directory === right.directory
    && left.projectPath === right.projectPath
    && left.revision === right.revision
    && left.createRequestId === right.createRequestId
}

function sameSessionMaps(
  left: Record<number, LifecycleSession>,
  right: Record<number, LifecycleSession>,
) {
  const leftKeys = Object.keys(left)
  const rightKeys = Object.keys(right)
  if (leftKeys.length !== rightKeys.length) return false
  for (const key of leftKeys) {
    if (!sameLifecycleSession(left[Number(key)], right[Number(key)])) return false
  }
  return true
}

function sortedSessionIds(sessions: Record<number, LifecycleSession>) {
  return Object.keys(sessions).map(Number).sort((left, right) => left - right)
}

export function sessionLifecycleRecords(state: SessionLifecycleState): LifecycleSession[] {
  return sortedSessionIds(state.sessions).map(id => state.sessions[id]!)
}

export function sessionLifecycleRecord(state: SessionLifecycleState, id: number) {
  return state.sessions[id]
}

export function sessionProjectPath(session: Pick<SessionRecord, 'projectPath' | 'directory'>) {
  return session.projectPath || session.directory
}

export function parseSessionLifecycleMessage(value: unknown): SessionLifecycleMessage | null {
  if (!value || typeof value !== 'object') return null
  const record = value as Record<string, unknown>
  const revision = safeRevision(record.revision)
  const epoch = typeof record.epoch === 'string' ? record.epoch : ''
  if (revision === null) return null

  if (record.type === 'session_snapshot') {
    if (!Array.isArray(record.sessions)) return null
    const sessions = record.sessions
      .map(item => normalizeSession(item, revision))
      .filter((item): item is LifecycleSession => item !== null)
    return { type: 'session_snapshot', epoch, revision, sessions }
  }
  if (record.type === 'session_upsert') {
    const session = normalizeSession(record.session, revision)
    if (!session) return null
    return { type: 'session_upsert', epoch, revision, session }
  }
  if (record.type === 'session_removed') {
    const sessionId = safeSessionId(record.sessionId)
    if (sessionId === null) return null
    return { type: 'session_removed', epoch, revision, sessionId }
  }
  return null
}

export function applySessionSnapshot(
  state: SessionLifecycleState,
  snapshot: SessionSnapshotMessage,
): SessionLifecycleApplyResult {
  const revision = safeRevision(snapshot.revision)
  if (revision === null) {
    return { state, changed: false, removedIds: [], needsResync: true }
  }

  let base = state
  if (snapshot.epoch && state.epoch && snapshot.epoch !== state.epoch) {
    base = { ...createSessionLifecycleState(), epoch: snapshot.epoch }
  } else if (snapshot.epoch && !state.epoch) {
    base = { ...state, epoch: snapshot.epoch }
  }

  const incoming = new Map<number, LifecycleSession>()
  for (const raw of snapshot.sessions) {
    const session = normalizeSession(raw, revision)
    if (!session) continue
    const existing = incoming.get(session.id)
    if (!existing || session.revision >= existing.revision) incoming.set(session.id, session)
  }

  const removedRevisions = { ...base.removedRevisions }
  const next: Record<number, LifecycleSession> = {}
  for (const id of sortedSessionIds(base.sessions)) {
    const current = base.sessions[id]!
    if (!incoming.has(id) && current.revision > revision) {
      next[id] = current
    }
  }

  for (const [id, session] of incoming) {
    const tombstone = removedRevisions[id] ?? 0
    const current = base.sessions[id]
    if (tombstone > revision) continue
    if (current && current.revision > revision) {
      next[id] = current
      continue
    }
    next[id] = session
    if (tombstone <= session.revision) delete removedRevisions[id]
  }

  const removedIds: number[] = []
  for (const id of sortedSessionIds(base.sessions)) {
    if (incoming.has(id)) continue
    const current = base.sessions[id]!
    if (current.revision > revision) continue
    if (next[id]) delete next[id]
    if (base.sessions[id] && !next[id]) removedIds.push(id)
    removedRevisions[id] = Math.max(removedRevisions[id] ?? 0, revision)
  }

  const baselineRevision = Math.max(base.baselineRevision, revision)
  const changed = !sameSessionMaps(base.sessions, next)
    || base.epoch !== snapshot.epoch
    || base.revision !== Math.max(base.revision, revision)
    || base.baselineRevision !== baselineRevision
    || Object.keys(base.removedRevisions).length !== Object.keys(removedRevisions).length

  return {
    state: {
      epoch: base.epoch,
      revision: Math.max(base.revision, revision),
      baselineRevision,
      sessions: next,
      removedRevisions,
    },
    changed,
    removedIds,
    needsResync: false,
  }
}

export function applySessionUpsert(
  state: SessionLifecycleState,
  message: SessionUpsertMessage,
): SessionLifecycleApplyResult {
  const revision = safeRevision(message.revision)
  if (revision === null) {
    return { state, changed: false, removedIds: [], needsResync: true }
  }
  if (message.epoch && state.epoch && message.epoch !== state.epoch) {
    return { state, changed: false, removedIds: [], needsResync: true }
  }

  const session = normalizeSession(message.session, revision)
  if (!session) {
    return { state, changed: false, removedIds: [], needsResync: true }
  }
  const nextSession = { ...session, revision }
  const existing = state.sessions[nextSession.id]
  const tombstone = state.removedRevisions[nextSession.id] ?? 0
  const gap = revision > state.revision + 1

  if (tombstone >= revision || (existing && existing.revision >= revision)) {
    return { state, changed: false, removedIds: [], needsResync: gap }
  }
  // 快照已经覆盖该修订号且明确不含此会话时，不能再被迟到的旧 upsert 复活。
  if (!existing && revision <= state.baselineRevision) {
    return { state, changed: false, removedIds: [], needsResync: false }
  }

  const sessions = { ...state.sessions, [nextSession.id]: nextSession }
  const removedRevisions = { ...state.removedRevisions }
  if ((removedRevisions[nextSession.id] ?? 0) <= revision) delete removedRevisions[nextSession.id]

  return {
    state: {
      epoch: message.epoch || state.epoch,
      revision: Math.max(state.revision, revision),
      baselineRevision: state.baselineRevision,
      sessions,
      removedRevisions,
    },
    changed: true,
    removedIds: [],
    needsResync: gap,
  }
}

export function applySessionRemoved(
  state: SessionLifecycleState,
  message: SessionRemovedMessage,
): SessionLifecycleApplyResult {
  const revision = safeRevision(message.revision)
  const sessionId = safeSessionId(message.sessionId)
  if (revision === null || sessionId === null) {
    return { state, changed: false, removedIds: [], needsResync: true }
  }
  if (message.epoch && state.epoch && message.epoch !== state.epoch) {
    return { state, changed: false, removedIds: [], needsResync: true }
  }

  const existing = state.sessions[sessionId]
  const tombstone = state.removedRevisions[sessionId] ?? 0
  const gap = revision > state.revision + 1
  if (revision <= tombstone || (existing && existing.revision > revision)) {
    return { state, changed: false, removedIds: [], needsResync: gap }
  }
  if (!existing && revision <= state.baselineRevision) {
    return { state, changed: false, removedIds: [], needsResync: false }
  }

  const sessions = { ...state.sessions }
  delete sessions[sessionId]
  return {
    state: {
      epoch: message.epoch || state.epoch,
      revision: Math.max(state.revision, revision),
      baselineRevision: state.baselineRevision,
      sessions,
      removedRevisions: {
        ...state.removedRevisions,
        [sessionId]: Math.max(tombstone, revision),
      },
    },
    changed: !!existing,
    removedIds: existing ? [sessionId] : [],
    needsResync: gap,
  }
}
