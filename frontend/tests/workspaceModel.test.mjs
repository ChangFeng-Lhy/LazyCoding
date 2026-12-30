import test from 'node:test'
import assert from 'node:assert/strict'
import {
  WORKSPACE_FOCUS_ORDER,
  createInitialWorkspaceState,
  nextFocusRegion,
  reduceWorkspace,
  resolveWorkspaceFocusTarget,
} from '../src/workspaceModel.ts'

const entities = {
  projectIds: ['p1', 'p2'],
  terminalIdsByProject: {
    p1: ['t1', 't2'],
    p2: ['t3'],
  },
}

const state = () => createInitialWorkspaceState({
  projectIds: entities.projectIds,
  terminalIdsByProject: entities.terminalIdsByProject,
})

const focusOf = (transition, nextEntities = entities) => {
  const command = transition.commands.find(command => command.type === 'focus')
  return command?.target ?? resolveWorkspaceFocusTarget(transition.state, nextEntities)
}

test('focus cycle is exact in both directions and covers one project/terminal', () => {
  assert.deepEqual([...WORKSPACE_FOCUS_ORDER], ['changes', 'terminal', 'terminalList', 'project'])
  assert.equal(nextFocusRegion('changes', 1), 'terminal')
  assert.equal(nextFocusRegion('terminal', 1), 'terminalList')
  assert.equal(nextFocusRegion('terminalList', 1), 'project')
  assert.equal(nextFocusRegion('project', 1), 'changes')
  assert.equal(nextFocusRegion('changes', -1), 'project')
  assert.equal(nextFocusRegion('project', -1), 'terminalList')
  assert.equal(nextFocusRegion('terminalList', -1), 'terminal')
  assert.equal(nextFocusRegion('terminal', -1), 'changes')

  let current = { ...state(), currentProjectId: 'p2', focus: { region: 'changes', anchorKey: '' } }
  const singleEntities = {
    projectIds: ['p2'],
    terminalIdsByProject: { p2: ['t3'] },
  }
  const regions = []
  for (let i = 0; i < 5; i += 1) {
    const transition = reduceWorkspace(current, { type: 'focus/move', direction: 1 }, singleEntities)
    current = transition.state
    regions.push(current.focus.region)
  }
  assert.deepEqual(regions, ['terminal', 'terminalList', 'project', 'changes', 'terminal'])
})

test('empty terminal regions remain explicit focus stops', () => {
  const current = { ...state(), focus: { region: 'changes', anchorKey: '' } }
  const emptyEntities = {
    projectIds: ['p1'],
    terminalIdsByProject: { p1: [] },
  }
  const terminal = reduceWorkspace(current, { type: 'focus/move', direction: 1 }, emptyEntities)
  assert.deepEqual(focusOf(terminal, emptyEntities), {
    key: 'terminal:empty',
    region: 'terminal',
    kind: 'terminal-empty',
  })
  const list = reduceWorkspace(terminal.state, { type: 'focus/move', direction: 1 }, emptyEntities)
  assert.deepEqual(focusOf(list, emptyEntities), {
    key: 'terminal-list:empty',
    region: 'terminalList',
    kind: 'terminal-list-empty',
  })
})

test('project switching preserves focus region and terminal selection per project', () => {
  let current = {
    ...state(),
    currentTerminalByProject: { p1: 't2', p2: 't3' },
    focus: { region: 'terminalList', anchorKey: 'terminal-list:p1:t2' },
  }
  const toP2 = reduceWorkspace(current, { type: 'project/step', direction: 1 }, entities)
  assert.equal(toP2.state.currentProjectId, 'p2')
  assert.equal(toP2.state.focus.region, 'terminalList')
  assert.equal(toP2.state.currentTerminalByProject.p2, 't3')
  assert.deepEqual(focusOf(toP2), {
    key: 'terminal-list:p2:t3',
    region: 'terminalList',
    kind: 'terminal-list-item',
  })

  const back = reduceWorkspace(toP2.state, { type: 'project/step', direction: -1 }, entities)
  assert.equal(back.state.currentProjectId, 'p1')
  assert.equal(back.state.currentTerminalByProject.p1, 't2')
  assert.equal(back.state.focus.region, 'terminalList')
})

test('single project/terminal switch is a selection no-op but consumes cleanly', () => {
  const singleEntities = {
    projectIds: ['p1'],
    terminalIdsByProject: { p1: ['t1'] },
  }
  const current = {
    ...state(),
    focus: { region: 'changes', anchorKey: 'changes:zone-toggle' },
  }
  assert.deepEqual(
    reduceWorkspace(current, { type: 'project/step', direction: 1 }, singleEntities),
    { state: current, commands: [] },
  )
  assert.deepEqual(
    reduceWorkspace(current, { type: 'terminal/step', direction: 1 }, singleEntities),
    { state: current, commands: [] },
  )
})

test('terminal removal chooses deterministic neighbor and preserves region', () => {
  const current = {
    ...state(),
    currentTerminalByProject: { p1: 't1', p2: 't3' },
    focus: { region: 'terminalList', anchorKey: 'terminal-list:p1:t1' },
  }
  const remaining = {
    projectIds: ['p1', 'p2'],
    terminalIdsByProject: { p1: ['t2'], p2: ['t3'] },
  }
  const transition = reduceWorkspace(current, {
    type: 'terminal/removed',
    projectId: 'p1',
    terminalId: 't1',
    previousTerminalIds: ['t1', 't2'],
  }, remaining)
  assert.equal(transition.state.currentTerminalByProject.p1, 't2')
  assert.equal(transition.state.focus.region, 'terminalList')
  assert.deepEqual(focusOf(transition, remaining), {
    key: 'terminal-list:p1:t2',
    region: 'terminalList',
    kind: 'terminal-list-item',
  })

  const splitFallback = reduceWorkspace(current, {
    type: 'terminal/removed',
    projectId: 'p1',
    terminalId: 't1',
    previousTerminalIds: ['t1', 't2'],
    splitKey: 't2',
  }, remaining)
  assert.equal(splitFallback.state.currentTerminalByProject.p1, 't2')
})

test('current view is independent from focus region and project switch invalidates diff', () => {
  const selection = {
    projectId: 'p1',
    key: 'change:file.txt',
    file: { path: 'file.txt', status: 'modified' },
  }
  const current = {
    ...state(),
    focus: { region: 'terminal', anchorKey: '' },
  }
  const opened = reduceWorkspace(current, { type: 'view/openDiff', selection }, entities)
  assert.equal(opened.state.currentView, 'diff')
  assert.equal(opened.state.focus.region, 'terminal')
  assert.deepEqual(focusOf(opened), {
    key: 'diff:back',
    region: 'terminal',
    kind: 'diff',
  })

  const closed = reduceWorkspace(opened.state, { type: 'view/closeDiff' }, entities)
  assert.equal(closed.state.currentView, 'terminal')
  assert.equal(closed.state.diffSelection?.key, 'change:file.txt')
  assert.equal(focusOf(closed).kind, 'terminal-input')

  const switched = reduceWorkspace(opened.state, { type: 'project/step', direction: 1 }, entities)
  assert.equal(switched.state.currentView, 'terminal')
  assert.equal(switched.state.diffSelection, null)
  assert.equal(switched.state.focus.region, 'terminal')
})

test('overlay owns focus and restores the logical workspace region on close', () => {
  const current = {
    ...state(),
    focus: { region: 'project', anchorKey: 'project:p1' },
  }
  const opened = reduceWorkspace(current, {
    type: 'overlay/open',
    kind: 'settings',
    targetKey: 'overlay:settings-close',
  }, entities)
  assert.equal(opened.state.overlay?.kind, 'settings')
  assert.deepEqual(opened.commands.find(command => command.type === 'focus')?.target, {
    key: 'overlay:settings-close',
    region: 'overlay',
    kind: 'overlay',
  })
  const changed = reduceWorkspace(opened.state, {
    type: 'overlay/change',
    kind: 'shortcuts',
    targetKey: 'overlay:shortcuts-back',
  }, entities)
  assert.equal(changed.state.overlay?.returnFocus.region, 'project')
  const closed = reduceWorkspace(changed.state, { type: 'overlay/close' }, entities)
  assert.equal(closed.state.overlay, null)
  assert.equal(closed.state.focus.region, 'project')
  assert.equal(focusOf(closed).key, 'project:p1')

  const triggerOpened = reduceWorkspace(current, {
    type: 'overlay/open',
    kind: 'settings',
    targetKey: 'overlay:settings-close',
    returnTarget: { key: 'overlay:trigger-settings', region: 'overlay', kind: 'overlay' },
  }, entities)
  const triggerClosed = reduceWorkspace(triggerOpened.state, { type: 'overlay/close' }, entities)
  assert.deepEqual(triggerClosed.commands.find(command => command.type === 'focus')?.target, {
    key: 'overlay:trigger-settings',
    region: 'overlay',
    kind: 'overlay',
  })

  const noRestore = reduceWorkspace(opened.state, {
    type: 'overlay/close',
    restoreFocus: false,
  }, entities)
  assert.deepEqual(noRestore.commands, [])
})
