import type { GitFile } from './gitTypes'
import { adjacentIndex, nextTermKeyAfterRemoval } from './terminalShortcutActions.ts'

export const WORKSPACE_FOCUS_ORDER = [
  'changes',
  'terminal',
  'terminalList',
  'project',
] as const

export type FocusRegion = (typeof WORKSPACE_FOCUS_ORDER)[number]
export type WorkspaceView = 'terminal' | 'diff'
export type WorkspaceOverlayKind = 'settings' | 'lan-connect' | 'shortcuts' | 'terminal-menu'

export type WorkspaceFocus = {
  region: FocusRegion
  anchorKey: string
}

export type WorkspaceOverlay = {
  kind: WorkspaceOverlayKind
  anchorKey: string
  returnFocus: WorkspaceFocus
  returnTarget?: WorkspaceFocusTarget
}

export type WorkspaceDiffSelection = {
  projectId: string
  key: string
  file: GitFile
  commitHash?: string
  commitTitle?: string
  commitSubtitle?: string
}

export type WorkspaceState = {
  currentProjectId: string
  currentTerminalByProject: Readonly<Record<string, string>>
  currentView: WorkspaceView
  diffSelection: WorkspaceDiffSelection | null
  focus: WorkspaceFocus
  overlay: WorkspaceOverlay | null
}

export type WorkspaceEntities = {
  projectIds: readonly string[]
  terminalIdsByProject: Readonly<Record<string, readonly string[]>>
}

export type WorkspaceFocusTargetKind =
  | 'project'
  | 'changes'
  | 'terminal-input'
  | 'terminal-empty'
  | 'terminal-list-item'
  | 'terminal-list-empty'
  | 'diff'
  | 'overlay'

export type WorkspaceFocusTarget = {
  key: string
  region: FocusRegion | 'overlay'
  kind: WorkspaceFocusTargetKind
}

export type WorkspaceCommand =
  | { type: 'connectTerminal'; projectId: string; terminalId: string }
  | { type: 'fitTerminal'; projectId: string; terminalId: string }
  | { type: 'revealProject'; projectId: string }
  | { type: 'revealTerminal'; projectId: string; terminalId: string }
  | { type: 'focus'; target: WorkspaceFocusTarget }

export type WorkspaceAction =
  | { type: 'project/select'; projectId: string; cause: 'pointer' | 'shortcut' | 'open' | 'restore' }
  | { type: 'project/step'; direction: -1 | 1 }
  | { type: 'project/removed'; projectId: string; remainingProjectIds: readonly string[] }
  | { type: 'terminal/select'; projectId: string; terminalId: string; cause: 'pointer' | 'keyboard' | 'focus' | 'restore' }
  | { type: 'terminal/step'; direction: -1 | 1 }
  | { type: 'terminal/created'; projectId: string; terminalId: string }
  | {
      type: 'terminal/removed'
      projectId: string
      terminalId: string
      previousTerminalIds: readonly string[]
      splitKey?: string
    }
  | { type: 'view/openDiff'; selection: WorkspaceDiffSelection }
  | { type: 'view/updateDiffSelection'; selection: WorkspaceDiffSelection }
  | { type: 'view/clearDiffSelection' }
  | { type: 'view/closeDiff' }
  | { type: 'focus/move'; direction: -1 | 1 }
  | { type: 'focus/set'; target: WorkspaceFocusTarget }
  | { type: 'overlay/open'; kind: WorkspaceOverlayKind; targetKey: string; returnTarget?: WorkspaceFocusTarget }
  | { type: 'overlay/change'; kind: WorkspaceOverlayKind; targetKey: string }
  | { type: 'overlay/close'; restoreFocus?: boolean }

export type WorkspaceTransition = {
  state: WorkspaceState
  commands: readonly WorkspaceCommand[]
}

export function createInitialWorkspaceState(input: {
  projectIds: readonly string[]
  terminalIdsByProject: Readonly<Record<string, readonly string[]>>
  savedProjectId?: string
}): WorkspaceState {
  const currentProjectId = input.savedProjectId && input.projectIds.includes(input.savedProjectId)
    ? input.savedProjectId
    : input.projectIds[0] ?? ''
  const currentTerminalByProject: Record<string, string> = {}
  for (const projectId of input.projectIds) {
    currentTerminalByProject[projectId] = input.terminalIdsByProject[projectId]?.[0] ?? ''
  }
  return {
    currentProjectId,
    currentTerminalByProject,
    currentView: 'terminal',
    diffSelection: null,
    focus: {
      region: currentProjectId ? 'terminal' : 'project',
      anchorKey: '',
    },
    overlay: null,
  }
}

export function nextFocusRegion(current: FocusRegion, direction: -1 | 1): FocusRegion {
  const currentIndex = WORKSPACE_FOCUS_ORDER.indexOf(current)
  return WORKSPACE_FOCUS_ORDER[
    adjacentIndex(WORKSPACE_FOCUS_ORDER.length, currentIndex, direction)
  ]!
}

function terminalIds(entities: WorkspaceEntities, projectId: string): readonly string[] {
  return entities.terminalIdsByProject[projectId] ?? []
}

function selectedTerminalId(
  state: WorkspaceState,
  entities: WorkspaceEntities,
  projectId = state.currentProjectId,
): string {
  const ids = terminalIds(entities, projectId)
  const selected = state.currentTerminalByProject[projectId] ?? ''
  return ids.includes(selected) ? selected : ids[0] ?? ''
}

function normalizedTerminalMap(
  state: WorkspaceState,
  entities: WorkspaceEntities,
): Readonly<Record<string, string>> {
  const next: Record<string, string> = {}
  for (const projectId of entities.projectIds) {
    next[projectId] = selectedTerminalId(state, entities, projectId)
  }
  return next
}

export function resolveWorkspaceFocusTarget(
  state: WorkspaceState,
  entities: WorkspaceEntities,
): WorkspaceFocusTarget {
  if (state.overlay) {
    return {
      key: state.overlay.anchorKey,
      region: 'overlay',
      kind: 'overlay',
    }
  }

  if (!state.currentProjectId || !entities.projectIds.includes(state.currentProjectId)) {
    return {
      key: state.focus.region === 'project' ? 'project:open' : 'project:open',
      region: 'project',
      kind: 'project',
    }
  }

  switch (state.focus.region) {
    case 'project':
      return {
        key: `project:${state.currentProjectId}`,
        region: 'project',
        kind: 'project',
      }
    case 'changes':
      return {
        key: state.focus.anchorKey.startsWith('changes:')
          ? state.focus.anchorKey
          : 'changes:zone-toggle',
        region: 'changes',
        kind: 'changes',
      }
    case 'terminal': {
      if (state.currentView === 'diff' && state.diffSelection) {
        return {
          key: 'diff:back',
          region: 'terminal',
          kind: 'diff',
        }
      }
      const terminalId = selectedTerminalId(state, entities)
      if (!terminalId) {
        return {
          key: 'terminal:empty',
          region: 'terminal',
          kind: 'terminal-empty',
        }
      }
      return {
        key: `terminal-input:${terminalId}`,
        region: 'terminal',
        kind: 'terminal-input',
      }
    }
    case 'terminalList': {
      const terminalId = selectedTerminalId(state, entities)
      if (!terminalId) {
        return {
          key: 'terminal-list:empty',
          region: 'terminalList',
          kind: 'terminal-list-empty',
        }
      }
      return {
        key: `terminal-list:${state.currentProjectId}:${terminalId}`,
        region: 'terminalList',
        kind: 'terminal-list-item',
      }
    }
  }
}

function withFocusCommand(
  state: WorkspaceState,
  entities: WorkspaceEntities,
  commands: WorkspaceCommand[] = [],
  focus = true,
): WorkspaceTransition {
  const nextCommands = [...commands]
  if (focus && !state.overlay) {
    nextCommands.push({ type: 'focus', target: resolveWorkspaceFocusTarget(state, entities) })
  }
  return { state, commands: nextCommands }
}

function terminalCommands(projectId: string, terminalId: string): WorkspaceCommand[] {
  if (!terminalId) return []
  return [
    { type: 'connectTerminal', projectId, terminalId },
    { type: 'fitTerminal', projectId, terminalId },
    { type: 'revealTerminal', projectId, terminalId },
  ]
}

function selectProject(
  state: WorkspaceState,
  projectId: string,
  entities: WorkspaceEntities,
): WorkspaceTransition {
  if (!projectId || !entities.projectIds.includes(projectId)) return { state, commands: [] }
  const terminalId = selectedTerminalId(state, entities, projectId)
  const changed = projectId !== state.currentProjectId
  if (!changed) {
    return { state, commands: [] }
  }
  const nextState: WorkspaceState = {
    ...state,
    currentProjectId: projectId,
    currentTerminalByProject: {
      ...normalizedTerminalMap(state, entities),
      [projectId]: terminalId,
    },
    currentView: 'terminal',
    diffSelection: null,
    focus: {
      region: state.focus.region,
      anchorKey: '',
    },
  }
  const commands: WorkspaceCommand[] = [
    { type: 'revealProject', projectId },
    ...terminalCommands(projectId, terminalId),
  ]
  return withFocusCommand(nextState, entities, commands)
}

function selectTerminal(
  state: WorkspaceState,
  projectId: string,
  terminalId: string,
  entities: WorkspaceEntities,
  cause: 'pointer' | 'keyboard' | 'focus' | 'restore',
): WorkspaceTransition {
  const ids = terminalIds(entities, projectId)
  if (!ids.includes(terminalId) || projectId !== state.currentProjectId) {
    return { state, commands: [] }
  }
  const focusRegion = cause === 'focus' || cause === 'restore'
    ? 'terminal'
    : cause === 'pointer' || cause === 'keyboard'
      ? 'terminal'
      : state.focus.region
  const changed = state.currentTerminalByProject[projectId] !== terminalId
    || state.currentView !== 'terminal'
    || state.focus.region !== focusRegion
  if (!changed) return { state, commands: [] }
  const nextState: WorkspaceState = {
    ...state,
    currentTerminalByProject: {
      ...normalizedTerminalMap(state, entities),
      [projectId]: terminalId,
    },
    currentView: 'terminal',
    focus: {
      region: focusRegion,
      anchorKey: '',
    },
  }
  return withFocusCommand(nextState, entities, terminalCommands(projectId, terminalId))
}

export function reduceWorkspace(
  state: WorkspaceState,
  action: WorkspaceAction,
  entities: WorkspaceEntities,
): WorkspaceTransition {
  const normalizedMap = normalizedTerminalMap(state, entities)

  switch (action.type) {
    case 'project/select':
      return selectProject(state, action.projectId, entities)

    case 'project/step': {
      const index = entities.projectIds.indexOf(state.currentProjectId)
      const targetId = entities.projectIds[
        adjacentIndex(entities.projectIds.length, index, action.direction)
      ]
      if (!targetId || targetId === state.currentProjectId) return { state, commands: [] }
      return selectProject(state, targetId, entities)
    }

    case 'project/removed': {
      const remaining = action.remainingProjectIds
      const removedCurrent = state.currentProjectId === action.projectId
        || !remaining.includes(state.currentProjectId)
      const currentProjectId = removedCurrent
        ? remaining[0] ?? ''
        : state.currentProjectId
      const nextMap = { ...normalizedMap }
      delete nextMap[action.projectId]
      const nextState: WorkspaceState = {
        ...state,
        currentProjectId,
        currentTerminalByProject: nextMap,
        currentView: removedCurrent ? 'terminal' : state.currentView,
        diffSelection: removedCurrent ? null : state.diffSelection,
        focus: {
          region: state.focus.region,
          anchorKey: '',
        },
      }
      const commands: WorkspaceCommand[] = []
      if (currentProjectId) {
        commands.push(
          { type: 'revealProject', projectId: currentProjectId },
          ...terminalCommands(currentProjectId, selectedTerminalId(nextState, entities)),
        )
      }
      return withFocusCommand(nextState, entities, commands)
    }

    case 'terminal/select':
      return selectTerminal(state, action.projectId, action.terminalId, entities, action.cause)

    case 'terminal/step': {
      const ids = terminalIds(entities, state.currentProjectId)
      if (!ids.length) return { state, commands: [] }
      const current = ids.indexOf(selectedTerminalId(state, entities))
      const targetId = ids[adjacentIndex(ids.length, current, action.direction)]
      if (!targetId) return { state, commands: [] }
      const unchanged = state.currentTerminalByProject[state.currentProjectId] === targetId
        && state.currentView === 'terminal'
      if (unchanged) return { state, commands: [] }
      const nextState: WorkspaceState = {
        ...state,
        currentTerminalByProject: {
          ...normalizedMap,
          [state.currentProjectId]: targetId,
        },
        currentView: 'terminal',
      }
      return withFocusCommand(nextState, entities, terminalCommands(state.currentProjectId, targetId))
    }

    case 'terminal/created': {
      if (action.projectId !== state.currentProjectId) return { state, commands: [] }
      const nextState: WorkspaceState = {
        ...state,
        currentTerminalByProject: {
          ...normalizedMap,
          [action.projectId]: action.terminalId,
        },
        currentView: 'terminal',
        focus: {
          region: 'terminal',
          anchorKey: '',
        },
      }
      return withFocusCommand(
        nextState,
        entities,
        terminalCommands(action.projectId, action.terminalId),
      )
    }

    case 'terminal/removed': {
      const remainingIds = terminalIds(entities, action.projectId)
      const trackedTerminalId = state.currentTerminalByProject[action.projectId] ?? ''
      const wasSelected = trackedTerminalId === action.terminalId
      const fallback = wasSelected
        ? nextTermKeyAfterRemoval(
            action.previousTerminalIds.map(key => ({ key })),
            action.terminalId,
            action.splitKey,
          ) ?? remainingIds[0] ?? ''
        : normalizedMap[action.projectId] ?? ''
      const nextState: WorkspaceState = {
        ...state,
        currentTerminalByProject: {
          ...normalizedMap,
          [action.projectId]: fallback,
        },
      }
      const currentAffected = action.projectId === state.currentProjectId && wasSelected
      const commands = currentAffected && fallback
        ? terminalCommands(action.projectId, fallback)
        : []
      return withFocusCommand(nextState, entities, commands, currentAffected)
    }

    case 'view/openDiff': {
      if (action.selection.projectId !== state.currentProjectId) return { state, commands: [] }
      const nextState: WorkspaceState = {
        ...state,
        currentView: 'diff',
        diffSelection: action.selection,
      }
      return withFocusCommand(nextState, entities)
    }

    case 'view/updateDiffSelection': {
      if (!state.diffSelection
        || action.selection.projectId !== state.currentProjectId
        || state.diffSelection.projectId !== state.currentProjectId) return { state, commands: [] }
      return {
        state: { ...state, diffSelection: action.selection },
        commands: [],
      }
    }

    case 'view/clearDiffSelection':
      return {
        state: { ...state, diffSelection: null },
        commands: [],
      }

    case 'view/closeDiff': {
      if (state.currentView === 'terminal') return { state, commands: [] }
      const nextState: WorkspaceState = { ...state, currentView: 'terminal' }
      return withFocusCommand(nextState, entities)
    }

    case 'focus/move': {
      if (state.overlay) return { state, commands: [] }
      const region = nextFocusRegion(state.focus.region, action.direction)
      const nextState: WorkspaceState = {
        ...state,
        focus: { region, anchorKey: '' },
      }
      return withFocusCommand(nextState, entities)
    }

    case 'focus/set': {
      if (state.overlay) {
        if (action.target.region !== 'overlay') return { state, commands: [] }
        return {
          state: {
            ...state,
            overlay: { ...state.overlay, anchorKey: action.target.key },
          },
          commands: [],
        }
      }
      if (action.target.region === 'overlay') return { state, commands: [] }
      if (state.focus.region === action.target.region
        && state.focus.anchorKey === action.target.key) return { state, commands: [] }
      return {
        state: {
          ...state,
          focus: {
            region: action.target.region,
            anchorKey: action.target.key,
          },
        },
        commands: [],
      }
    }

    case 'overlay/open': {
      const returnFocus = state.overlay?.returnFocus ?? state.focus
      const overlay: WorkspaceOverlay = {
        kind: action.kind,
        anchorKey: action.targetKey,
        returnFocus,
        ...(action.returnTarget ? { returnTarget: action.returnTarget } : {}),
      }
      const nextState: WorkspaceState = { ...state, overlay }
      return {
        state: nextState,
        commands: [{
          type: 'focus',
          target: { key: action.targetKey, region: 'overlay', kind: 'overlay' },
        }],
      }
    }

    case 'overlay/change': {
      if (!state.overlay) return { state, commands: [] }
      const nextState: WorkspaceState = {
        ...state,
        overlay: {
          ...state.overlay,
          kind: action.kind,
          anchorKey: action.targetKey,
        },
      }
      return {
        state: nextState,
        commands: [{
          type: 'focus',
          target: { key: action.targetKey, region: 'overlay', kind: 'overlay' },
        }],
      }
    }

    case 'overlay/close': {
      if (!state.overlay) return { state, commands: [] }
      const nextState: WorkspaceState = {
        ...state,
        overlay: null,
        focus: state.overlay.returnFocus,
      }
      if (action.restoreFocus === false) {
        return { state: nextState, commands: [] }
      }
      if (state.overlay.returnTarget) {
        return {
          state: nextState,
          commands: [{ type: 'focus', target: state.overlay.returnTarget }],
        }
      }
      return withFocusCommand(nextState, entities)
    }
  }
}
