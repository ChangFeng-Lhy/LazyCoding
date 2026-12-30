import { nextTick, shallowRef, type Ref } from 'vue'
import {
  reduceWorkspace,
  resolveWorkspaceFocusTarget,
  type WorkspaceAction,
  type WorkspaceCommand,
  type WorkspaceEntities,
  type WorkspaceFocusTarget,
  type WorkspaceState,
  type WorkspaceTransition,
} from './workspaceModel.ts'

export type WorkspaceEffects = {
  focusTarget(target: WorkspaceFocusTarget): boolean | Promise<boolean>
  connectTerminal?(projectId: string, terminalId: string): void
  fitTerminal?(projectId: string, terminalId: string): void
  revealProject?(projectId: string): void
  revealTerminal?(projectId: string, terminalId: string): void
}

export class WorkspaceController {
  readonly state: Ref<WorkspaceState>
  private focusRevision = 0
  private readonly entities: () => WorkspaceEntities
  private readonly effects: WorkspaceEffects

  constructor(
    initial: WorkspaceState,
    entities: () => WorkspaceEntities,
    effects: WorkspaceEffects,
  ) {
    this.state = shallowRef(initial)
    this.entities = entities
    this.effects = effects
  }

  dispatch(action: WorkspaceAction): WorkspaceTransition {
    const transition = reduceWorkspace(this.state.value, action, this.entities())
    this.state.value = transition.state
    this.executeCommands(transition.commands)
    return transition
  }

  async focusCurrent(): Promise<boolean> {
    const revision = ++this.focusRevision
    const target = resolveWorkspaceFocusTarget(this.state.value, this.entities())
    const focused = await this.effects.focusTarget(target)
    return revision === this.focusRevision && focused
  }

  private executeCommands(commands: readonly WorkspaceCommand[]) {
    let focus: WorkspaceFocusTarget | null = null
    const deferred: WorkspaceCommand[] = []
    for (const command of commands) {
      if (command.type === 'connectTerminal') {
        this.effects.connectTerminal?.(command.projectId, command.terminalId)
      } else if (command.type === 'focus') {
        focus = command.target
      } else {
        deferred.push(command)
      }
    }
    const revision = focus ? ++this.focusRevision : 0
    void nextTick().then(async () => {
      for (const command of deferred) {
        switch (command.type) {
          case 'fitTerminal':
            this.effects.fitTerminal?.(command.projectId, command.terminalId)
            break
          case 'revealProject':
            this.effects.revealProject?.(command.projectId)
            break
          case 'revealTerminal':
            this.effects.revealTerminal?.(command.projectId, command.terminalId)
            break
        }
      }
      if (!focus || revision !== this.focusRevision) return
      await this.effects.focusTarget(focus)
      // If the target is still mounting (for example a newly created xterm),
      // components call focusCurrent() once their focus handle is registered.
    })
  }
}
