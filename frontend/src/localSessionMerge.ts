import type { LifecycleSession, SessionLabelSource, SessionRecord } from './sessionLifecycle'

export type MergeableLocalTerm = {
  key: string
  path: string
  label: string
  id?: number
  createRequestId?: string
  serverRevision?: number
  pinned?: boolean
  autoLabel?: string
  pendingLabel?: string
}

export type LocalSessionPlan = {
  removals: Array<{ path: string; key: string; reason: 'ended' | 'duplicate' }>
  binds: Array<{ path: string; key: string; sessionId: number; label: string; createRequestId?: string; revision?: number }>
  updates: Array<{ path: string; key: string; label: string; revision?: number; source?: SessionLabelSource }>
  revisions: Array<{ path: string; key: string; revision: number }>
  additions: Array<{ key: string; path: string; session: LifecycleSession }>
}

function sessionPath(session: Pick<SessionRecord, 'projectPath' | 'directory'>) {
  return session.projectPath || session.directory
}

export function hasLocalSessionPlanChanges(plan: LocalSessionPlan) {
  return plan.removals.length > 0
    || plan.binds.length > 0
    || plan.updates.length > 0
    || plan.revisions.length > 0
    || plan.additions.length > 0
}

export function planLocalSessionSync(
  termsByPath: Record<string, MergeableLocalTerm[]>,
  openProjectPaths: string[],
  serverSessions: SessionRecord[],
  collectionReady: boolean,
  collectionRevision = 0,
): LocalSessionPlan {
  const plan: LocalSessionPlan = { removals: [], binds: [], updates: [], revisions: [], additions: [] }
  const sessions = new Map<number, SessionRecord>()
  for (const session of [...serverSessions].sort((left, right) => left.id - right.id)) {
    if (!sessions.has(session.id)) sessions.set(session.id, session)
  }
  const openProjects = new Set(openProjectPaths)
  const matchedSessions = new Set<number>()
  const claimedRequestIds = new Set<string>()
  const keptSessionIds = new Set<number>()
  const usedKeys = new Set<string>()
  for (const terms of Object.values(termsByPath)) {
    for (const term of terms) usedKeys.add(term.key)
  }

  for (const path of openProjectPaths) {
    for (const term of termsByPath[path] ?? []) {
      if (term.id !== undefined) {
        const session = sessions.get(term.id)
        if (!session) {
          // `/ws ready` 可能比先前发出的空快照更新；已知修订号更高时不能误删刚创建的终端。
          const knownRevision = term.serverRevision
          if (collectionReady && (knownRevision === undefined || knownRevision <= collectionRevision)) {
            plan.removals.push({ path, key: term.key, reason: 'ended' })
          }
          continue
        }
        if (keptSessionIds.has(term.id)) {
          plan.removals.push({ path, key: term.key, reason: 'duplicate' })
          continue
        }
        keptSessionIds.add(term.id)
        matchedSessions.add(term.id)
        const sessionRevision = session.revision
        if (term.serverRevision !== undefined && sessionRevision !== undefined) {
          if (sessionRevision < term.serverRevision) continue
          if (sessionRevision === term.serverRevision) {
            // 同一修订号不可能携带不同的权威名称；保留本地尚未同步的自动标题。
            continue
          }
        }
        if (term.pendingLabel !== undefined && term.pendingLabel !== session.label) {
          // 本地名称请求尚未确认时，旧快照不能把显示名回退到服务端旧值。
          if (sessionRevision !== undefined) {
            plan.revisions.push({ path, key: term.key, revision: sessionRevision })
          }
          continue
        }
        if (session.label === term.label) {
          const sourceNeedsUpdate = (session.labelSource === 'manual' && term.pinned !== true)
            || (session.labelSource === 'auto' && term.pinned === true)
          if (sourceNeedsUpdate) {
            plan.updates.push({
              path,
              key: term.key,
              label: session.label,
              ...(sessionRevision !== undefined ? { revision: sessionRevision } : {}),
              source: session.labelSource,
            })
          } else if (sessionRevision !== undefined) {
            plan.revisions.push({ path, key: term.key, revision: sessionRevision })
          }
          continue
        }
        const hasLocalAutomaticTitle = term.pinned !== true
          && typeof term.autoLabel === 'string'
          && term.autoLabel.length > 0
          && term.label === term.autoLabel
        if (session.labelSource === undefined
          && hasLocalAutomaticTitle
          && session.label !== term.autoLabel) {
          // 旧服务端没有来源字段时，不能用无法判定的服务端名称覆盖本地自动标题。
          if (sessionRevision !== undefined) {
            plan.revisions.push({ path, key: term.key, revision: sessionRevision })
          }
          continue
        }
        plan.updates.push({
          path,
          key: term.key,
          label: session.label,
          ...(sessionRevision !== undefined ? { revision: sessionRevision } : {}),
          ...(session.labelSource ? { source: session.labelSource } : {}),
        })
        continue
      }

      const requestId = term.createRequestId
      if (!requestId) continue
      if (claimedRequestIds.has(requestId)) {
        if (collectionReady) plan.removals.push({ path, key: term.key, reason: 'duplicate' })
        continue
      }
      const matching = [...sessions.values()].find(session => (
        !matchedSessions.has(session.id) && session.createRequestId === requestId
      ))
      if (!matching) continue
      claimedRequestIds.add(requestId)
      keptSessionIds.add(matching.id)
      matchedSessions.add(matching.id)
      plan.binds.push({
        path,
        key: term.key,
        sessionId: matching.id,
        label: matching.label,
        ...(matching.createRequestId ? { createRequestId: matching.createRequestId } : {}),
        ...(matching.revision !== undefined ? { revision: matching.revision } : {}),
      })
    }
  }

  for (const session of [...sessions.values()].sort((left, right) => left.id - right.id)) {
    if (matchedSessions.has(session.id)) continue
    const path = sessionPath(session)
    if (!openProjects.has(path)) continue
    let key = `server-session-${session.id}`
    let suffix = 2
    while (usedKeys.has(key)) {
      key = `server-session-${session.id}-${suffix}`
      suffix += 1
    }
    usedKeys.add(key)
    matchedSessions.add(session.id)
    plan.additions.push({ key, path, session: { ...session, revision: session.revision ?? 0 } })
  }

  return plan
}
