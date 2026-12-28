import test from 'node:test'
import assert from 'node:assert/strict'
import {
  applySessionRemoved,
  applySessionSnapshot,
  applySessionUpsert,
  createSessionLifecycleState,
  parseSessionLifecycleMessage,
  sessionLifecycleRecords,
} from '../src/sessionLifecycle.ts'
import { planLocalSessionSync } from '../src/localSessionMerge.ts'
import { applyServerTerminalTitle } from '../src/terminalTitle.ts'

const session = (id, label = `终端 #${id}`, revision = 1, extra = {}) => ({
  id,
  label,
  directory: 'myserver',
  projectPath: '/home/me/myserver',
  status: 'online',
  revision,
  ...extra,
})

const snapshot = (revision, sessions, epoch = 'epoch-1') => ({
  type: 'session_snapshot',
  epoch,
  revision,
  sessions,
})

const upsert = (revision, value, epoch = 'epoch-1') => ({
  type: 'session_upsert',
  epoch,
  revision,
  session: value,
})

const removed = (revision, sessionId, epoch = 'epoch-1') => ({
  type: 'session_removed',
  epoch,
  revision,
  sessionId,
})

test('snapshot and deltas converge idempotently across duplicates and stale updates', () => {
  let state = applySessionSnapshot(
    createSessionLifecycleState(),
    snapshot(5, [session(7, '旧名字', 5)]),
  ).state
  state = applySessionUpsert(state, upsert(6, session(7, '中间名字', 6))).state
  assert.equal(sessionLifecycleRecords(state)[0].label, '中间名字')

  const duplicate = applySessionUpsert(state, upsert(6, session(7, '重复旧事件', 6)))
  assert.equal(duplicate.changed, false)
  state = duplicate.state

  state = applySessionUpsert(state, upsert(7, session(7, '新名字', 7))).state
  const stale = applySessionUpsert(state, upsert(6, session(7, '迟到旧名字', 6)))
  assert.equal(stale.changed, false)
  assert.equal(sessionLifecycleRecords(stale.state)[0].label, '新名字')

  state = applySessionRemoved(stale.state, removed(8, 7)).state
  assert.deepEqual(sessionLifecycleRecords(state), [])

  // 结束事件之后迟到的同一 upsert 不能把会话复活成幽灵项。
  const resurrect = applySessionUpsert(state, upsert(7, session(7, '幽灵', 7)))
  assert.equal(resurrect.changed, false)
  assert.deepEqual(sessionLifecycleRecords(resurrect.state), [])
})

test('out-of-order removal for a known session is still applied', () => {
  let state = applySessionSnapshot(
    createSessionLifecycleState(),
    snapshot(10, [session(1, 'A', 10), session(2, 'B', 10)]),
  ).state
  // 先收到不相关会话的修订 12，再收到修订 11 的结束事件。
  state = applySessionUpsert(state, upsert(12, session(2, 'B2', 12))).state
  const removal = applySessionRemoved(state, removed(11, 1))
  assert.equal(removal.changed, true)
  assert.deepEqual(sessionLifecycleRecords(removal.state).map(item => item.id), [2])
})

test('a revision gap requests resync and a later snapshot repairs the missing event', () => {
  let state = applySessionSnapshot(
    createSessionLifecycleState(),
    snapshot(10, [session(1, 'A', 10)]),
  ).state
  const gap = applySessionUpsert(state, upsert(12, session(2, 'B', 12)))
  assert.equal(gap.needsResync, true)
  state = gap.state
  assert.deepEqual(sessionLifecycleRecords(state).map(item => item.id), [1, 2])

  const repair = applySessionSnapshot(state, snapshot(12, [session(1, 'A', 10), session(2, 'B', 12)]))
  assert.equal(repair.needsResync, false)
  assert.deepEqual(sessionLifecycleRecords(repair.state).map(item => item.id), [1, 2])
  assert.equal(repair.state.revision, 12)
})

test('an older snapshot response never removes newer delta sessions', () => {
  let state = applySessionSnapshot(
    createSessionLifecycleState(),
    snapshot(5, [session(1, 'A', 5)]),
  ).state
  state = applySessionUpsert(state, upsert(6, session(2, 'B', 6))).state
  state = applySessionUpsert(state, upsert(7, session(1, 'A2', 7))).state

  const staleSnapshot = applySessionSnapshot(
    state,
    snapshot(5, [session(1, 'A-old', 5)]),
  ).state
  assert.deepEqual(sessionLifecycleRecords(staleSnapshot).map(item => item.id), [1, 2])
  assert.equal(sessionLifecycleRecords(staleSnapshot)[0].label, 'A2')
  assert.equal(staleSnapshot.revision, 7)
})

test('an epoch change resets state after a server process restart', () => {
  let state = applySessionSnapshot(
    createSessionLifecycleState(),
    snapshot(20, [session(9, '旧进程', 20)], 'epoch-old'),
  ).state
  const restarted = applySessionSnapshot(
    state,
    snapshot(1, [session(1, '新进程', 1)], 'epoch-new'),
  )
  assert.equal(restarted.state.epoch, 'epoch-new')
  assert.equal(restarted.state.revision, 1)
  assert.deepEqual(sessionLifecycleRecords(restarted.state).map(item => item.id), [1])
})

test('message parser rejects malformed lifecycle payloads', () => {
  assert.equal(parseSessionLifecycleMessage({ type: 'session_snapshot', revision: -1, sessions: [] }), null)
  assert.equal(parseSessionLifecycleMessage({ type: 'session_upsert', revision: 1, session: { id: 'x' } }), null)
  assert.equal(parseSessionLifecycleMessage({ type: 'session_removed', revision: 1, sessionId: 1.5 }), null)
  assert.deepEqual(
    parseSessionLifecycleMessage({ type: 'session_removed', epoch: 'e', revision: 3, sessionId: 4 }),
    { type: 'session_removed', epoch: 'e', revision: 3, sessionId: 4 },
  )
  const parsed = parseSessionLifecycleMessage({
    type: 'session_upsert',
    epoch: 'e',
    revision: 2,
    session: session(1, '手动名称', 2, { labelSource: 'manual' }),
  })
  assert.equal(parsed?.type, 'session_upsert')
  assert.equal(parsed.session.labelSource, 'manual')
})

const localTerm = (overrides = {}) => ({
  key: 'local-1',
  path: '/home/me/myserver',
  label: '终端 1',
  createRequestId: 'create-1',
  ...overrides,
})

test('local workbench adds remote-created sessions and binds local create placeholders by request id', () => {
  const remote = session(2, '终端 #2', 2, { createRequestId: 'remote-create' })
  const first = planLocalSessionSync({}, ['/home/me/myserver'], [remote], true)
  assert.equal(first.additions.length, 1)
  assert.equal(first.additions[0].key, 'server-session-2')

  const duplicate = planLocalSessionSync(
    { '/home/me/myserver': [{ key: 'server-session-2', path: '/home/me/myserver', label: '终端 #2', id: 2 }] },
    ['/home/me/myserver'],
    [remote, remote],
    true,
  )
  assert.equal(duplicate.additions.length, 0)
  assert.equal(duplicate.removals.length, 0)

  const localCreated = session(3, '终端 #3', 3, { createRequestId: 'create-1' })
  const bind = planLocalSessionSync(
    { '/home/me/myserver': [localTerm()] },
    ['/home/me/myserver'],
    [localCreated],
    true,
  )
  assert.equal(bind.additions.length, 0)
  assert.deepEqual(bind.binds, [{
    path: '/home/me/myserver',
    key: 'local-1',
    sessionId: 3,
    label: '终端 #3',
    createRequestId: 'create-1',
    revision: 3,
  }])
})

test('local workbench updates names and removes ended or duplicate server-id terms', () => {
  const terms = {
    '/home/me/myserver': [
      { key: 'a', path: '/home/me/myserver', label: '旧名字', id: 4 },
      { key: 'b', path: '/home/me/myserver', label: '重复', id: 4 },
      { key: 'c', path: '/home/me/myserver', label: '幽灵', id: 9 },
      { key: 'pending', path: '/home/me/myserver', label: '正在连接', createRequestId: 'pending-1' },
    ],
  }
  const plan = planLocalSessionSync(
    terms,
    ['/home/me/myserver'],
    [session(4, '新名字', 8)],
    true,
  )
  assert.deepEqual(plan.updates, [{ path: '/home/me/myserver', key: 'a', label: '新名字', revision: 8 }])
  assert.deepEqual(plan.removals, [
    { path: '/home/me/myserver', key: 'b', reason: 'duplicate' },
    { path: '/home/me/myserver', key: 'c', reason: 'ended' },
  ])
  // 尚未拿到服务端 ID 的创建占位项必须保留，避免创建过程中闪退或重复创建。
  assert.equal(plan.removals.some(item => item.key === 'pending'), false)
})

test('two local tabs converge to the same id-keyed set after snapshots, renames and ends', () => {
  const tabs = [
    { '/home/me/myserver': [{ key: 'tab-a', path: '/home/me/myserver', label: '本机', id: 1 }] },
    { '/home/me/myserver': [{ key: 'tab-b', path: '/home/me/myserver', label: '本机', id: 1 }] },
  ]
  const snapshots = [
    [session(1, '本机', 1), session(2, '终端 #2', 2)],
    [session(1, '本机', 1), session(2, '重命名', 3)],
  ]
  for (const snapshotSessions of snapshots) {
    for (const tab of tabs) {
      const plan = planLocalSessionSync(tab, ['/home/me/myserver'], snapshotSessions, true)
      for (const removal of plan.removals) {
        tab['/home/me/myserver'] = tab['/home/me/myserver'].filter(term => term.key !== removal.key)
      }
      for (const update of plan.updates) {
        const term = tab['/home/me/myserver'].find(item => item.key === update.key)
        if (term) term.label = update.label
      }
      for (const addition of plan.additions) {
        tab['/home/me/myserver'].push({
          key: addition.key,
          path: addition.path,
          label: addition.session.label,
          id: addition.session.id,
        })
      }
    }
  }
  for (const tab of tabs) {
    assert.deepEqual(
      tab['/home/me/myserver'].map(term => [term.id, term.label]),
      [[1, '本机'], [2, '重命名']],
    )
  }
})

test('a fresh /ws ready revision cannot be removed or downgraded by an older snapshot response', () => {
  const terms = {
    '/home/me/myserver': [{
      key: 'local-1',
      path: '/home/me/myserver',
      label: '正在创建',
      id: 5,
      serverRevision: 6,
    }],
  }
  const staleEmpty = planLocalSessionSync(terms, ['/home/me/myserver'], [], true, 5)
  assert.equal(staleEmpty.removals.length, 0, '修订 5 的空快照不能删除修订 6 已知的终端')

  const staleName = planLocalSessionSync(
    terms,
    ['/home/me/myserver'],
    [session(5, '旧名字', 5)],
    true,
    5,
  )
  assert.equal(staleName.updates.length, 0, '更旧的会话修订不能覆盖 ready 已知名称')

  const authoritativeEnd = planLocalSessionSync(terms, ['/home/me/myserver'], [], true, 6)
  assert.deepEqual(authoritativeEnd.removals, [{
    path: '/home/me/myserver',
    key: 'local-1',
    reason: 'ended',
  }])
})

test('stale snapshots cannot overwrite or pin a local automatic title', () => {
  const path = '/home/me/myserver'
  const terms = {
    [path]: [{
      key: 'auto-1',
      path,
      label: 'Codex 项目',
      id: 7,
      serverRevision: 1,
      pendingLabel: 'Codex 项目',
    }],
  }
  const sameRevision = planLocalSessionSync(
    terms,
    [path],
    [session(7, '终端 #7', 1, { labelSource: 'auto' })],
    true,
    1,
  )
  assert.equal(sameRevision.updates.length, 0)
  assert.equal(sameRevision.revisions.length, 0)

  const pendingHigherRevision = planLocalSessionSync(
    terms,
    [path],
    [session(7, '终端 #7', 2, { labelSource: 'auto' })],
    true,
    2,
  )
  assert.equal(pendingHigherRevision.updates.length, 0)
  assert.deepEqual(pendingHigherRevision.revisions, [{
    path,
    key: 'auto-1',
    revision: 2,
  }])

  const legacySnapshot = planLocalSessionSync(
    {
      [path]: [{
        key: 'auto-1',
        path,
        label: 'Codex 项目',
        autoLabel: 'Codex 项目',
        pinned: false,
        id: 7,
        serverRevision: 1,
      }],
    },
    [path],
    [session(7, '终端 #7', 2)],
    true,
    2,
  )
  assert.equal(legacySnapshot.updates.length, 0)
  assert.deepEqual(legacySnapshot.revisions, [{ path, key: 'auto-1', revision: 2 }])
})

test('server confirmation of the same automatic title advances revision without rollback', () => {
  const path = '/home/me/myserver'
  const plan = planLocalSessionSync(
    {
      [path]: [{
        key: 'auto-1',
        path,
        label: 'Codex 项目',
        id: 7,
        serverRevision: 1,
      }],
    },
    [path],
    [session(7, 'Codex 项目', 2, { labelSource: 'auto' })],
    true,
    2,
  )
  assert.equal(plan.updates.length, 0)
  assert.deepEqual(plan.revisions, [{ path, key: 'auto-1', revision: 2 }])
})

test('multi-tab name sync preserves automatic state and propagates explicit manual state', () => {
  const path = '/home/me/myserver'
  const automaticTerm = {
    key: 'auto-1',
    path,
    label: '旧自动标题',
    autoLabel: '旧自动标题',
    fallbackLabel: '终端 1',
    pinned: false,
    id: 7,
    serverRevision: 1,
  }
  const automaticPlan = planLocalSessionSync(
    { [path]: [automaticTerm] },
    [path],
    [session(7, '新自动标题', 2, { labelSource: 'auto' })],
    true,
    2,
  )
  assert.deepEqual(automaticPlan.updates, [{
    path,
    key: 'auto-1',
    label: '新自动标题',
    revision: 2,
    source: 'auto',
  }])
  const automaticTransition = applyServerTerminalTitle(automaticTerm, automaticPlan.updates[0])
  assert.equal(automaticTransition.state.label, '新自动标题')
  assert.equal(automaticTransition.state.pinned, false)

  const manualPlan = planLocalSessionSync(
    { [path]: [automaticTerm] },
    [path],
    [session(7, '手动名称', 3, { labelSource: 'manual' })],
    true,
    3,
  )
  assert.deepEqual(manualPlan.updates, [{
    path,
    key: 'auto-1',
    label: '手动名称',
    revision: 3,
    source: 'manual',
  }])
  const manualTransition = applyServerTerminalTitle(automaticTerm, manualPlan.updates[0])
  assert.equal(manualTransition.state.label, '手动名称')
  assert.equal(manualTransition.state.pinned, true)

  const sameLabelManualPlan = planLocalSessionSync(
    {
      [path]: [{
        ...automaticTerm,
        label: '手动名称',
        autoLabel: '手动名称',
        pinned: false,
        serverRevision: 3,
      }],
    },
    [path],
    [session(7, '手动名称', 4, { labelSource: 'manual' })],
    true,
    4,
  )
  assert.deepEqual(sameLabelManualPlan.updates, [{
    path,
    key: 'auto-1',
    label: '手动名称',
    revision: 4,
    source: 'manual',
  }])
  const sameLabelManualTransition = applyServerTerminalTitle(
    { ...automaticTerm, label: '手动名称', autoLabel: '手动名称', pinned: false },
    sameLabelManualPlan.updates[0],
  )
  assert.equal(sameLabelManualTransition.state.pinned, true)
})
