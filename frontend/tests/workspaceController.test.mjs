import test from 'node:test'
import assert from 'node:assert/strict'
import { nextTick } from 'vue'
import { WorkspaceController } from '../src/workspaceController.ts'
import { createInitialWorkspaceState } from '../src/workspaceModel.ts'

const entities = {
  projectIds: ['p1', 'p2'],
  terminalIdsByProject: {
    p1: ['t1', 't2'],
    p2: ['t3'],
  },
}

test('workspace controller routes transitions through one state and coalesces pending focus to the latest target', async () => {
  const focuses = []
  const connections = []
  const controller = new WorkspaceController(
    createInitialWorkspaceState({
      projectIds: entities.projectIds,
      terminalIdsByProject: entities.terminalIdsByProject,
    }),
    () => entities,
    {
      focusTarget(target) {
        focuses.push(target.key)
        return true
      },
      connectTerminal(projectId, terminalId) {
        connections.push(`${projectId}:${terminalId}`)
      },
    },
  )

  controller.dispatch({ type: 'focus/move', direction: 1 })
  controller.dispatch({ type: 'focus/move', direction: 1 })
  await nextTick()
  await Promise.resolve()
  await nextTick()

  assert.equal(controller.state.value.focus.region, 'project')
  assert.equal(focuses.at(-1), 'project:p1')
  assert.equal(focuses.length, 1, 'only the latest queued focus command should run')

  controller.dispatch({ type: 'project/step', direction: 1 })
  await nextTick()
  assert.equal(controller.state.value.currentProjectId, 'p2')
  assert.equal(controller.state.value.focus.region, 'project')
  assert.equal(connections.at(-1), 'p2:t3')
  assert.equal(focuses.at(-1), 'project:p2')
})

test('workspace controller keeps one current project, terminal, view, and focus transition atomic', () => {
  const controller = new WorkspaceController(
    createInitialWorkspaceState({
      projectIds: entities.projectIds,
      terminalIdsByProject: entities.terminalIdsByProject,
    }),
    () => entities,
    { focusTarget: () => true },
  )
  const transition = controller.dispatch({ type: 'project/step', direction: 1 })
  assert.equal(transition.state.currentProjectId, 'p2')
  assert.equal(transition.state.currentTerminalByProject.p2, 't3')
  assert.equal(transition.state.focus.region, 'terminal')
  assert.equal(transition.state.currentView, 'terminal')
})
