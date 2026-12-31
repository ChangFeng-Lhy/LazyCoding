import type { GitBulkAction, GitFile, GitFileAction } from './gitTypes'

export type GitFileMutation = { action: GitFileAction; file: GitFile }
export type GitFileBatchMutation = { action: GitBulkAction; files: GitFile[] }
export type WorktreeMutation = GitFileMutation | GitFileBatchMutation

export const gitActionLabels: Record<GitFileAction, string> = {
  discard: '撤销更改',
  stage: '暂存更改',
  ignore: '加入 ignore',
  unstage: '取消暂存',
}

export const gitBatchActionLabels: Record<GitBulkAction, string> = {
  discard: '批量丢弃更改',
  stage: '批量暂存更改',
  unstage: '批量取消暂存',
}

export function gitBatchSuccessMessage(action: GitBulkAction, count: number) {
  switch (action) {
    case 'stage': return `已暂存 ${count} 个更改`
    case 'unstage': return `已取消暂存 ${count} 个更改`
    case 'discard': return `已丢弃 ${count} 个工作区更改`
  }
}

export function selectionKey(file: GitFile) {
  return `${file.staged ? 'staged' : 'change'}:${file.path}`
}

export function worktreeFiles(staged: GitFile[], changes: GitFile[]) {
  return [
    ...staged.map(file => ({ ...file, staged: true })),
    ...changes.map(file => ({ ...file, staged: false })),
  ]
}

export function inlineRowActions(file: GitFile | undefined, group: 'staged' | 'change'): GitBulkAction[] {
  if (!file?.actions?.length) return []
  const available = new Set(file.actions)
  const actions: GitBulkAction[] = group === 'staged' ? ['unstage'] : ['stage', 'discard']
  return actions.filter(action => available.has(action))
}

export function mutationAffectsSelection(mutation: WorktreeMutation, current: GitFile) {
  if ('file' in mutation) return selectionKey(current) === selectionKey(mutation.file)
  return mutation.files.some(file =>
    selectionKey(file) === selectionKey(current)
    || (file.path === current.path && !!file.staged === !!current.staged),
  )
}

export function resolveWorktreeSelection(
  files: GitFile[],
  current: GitFile,
  mutation?: WorktreeMutation,
) {
  if (mutation) {
    const file = 'file' in mutation
      ? (selectionKey(current) === selectionKey(mutation.file) ? mutation.file : undefined)
      : mutation.files.find(candidate => selectionKey(candidate) === selectionKey(current))
    if (!file) {
      return files.find(candidate => selectionKey(candidate) === selectionKey(current))
        ?? files.find(candidate => candidate.path === current.path)
    }
    const { action } = mutation
    if (action === 'stage' || action === 'unstage') {
      const moved = files.find(candidate => candidate.path === file.path && !!candidate.staged === (action === 'stage'))
      if (moved) return moved
    }
    return files.find(candidate => candidate.path === file.path)
      ?? (action === 'unstage' ? files.find(candidate => candidate.path === file.origPath) : undefined)
  }
  return files.find(file => selectionKey(file) === selectionKey(current))
    ?? files.find(file => file.path === current.path)
}

export function clampMenuPosition(x: number, y: number, width: number, height: number, viewportWidth: number, viewportHeight: number) {
  const margin = 6
  return {
    x: Math.max(margin, Math.min(x, viewportWidth - width - margin)),
    y: Math.max(margin, Math.min(y, viewportHeight - height - margin)),
  }
}

export type StagedGroupDisplay = {
  empty: boolean
  expanded: boolean
  rowsVisible: boolean
  showEmptyMessage: boolean
}

/**
 * 空暂存组保留“0”标题，但必须折叠且不渲染任何空内容。
 * 非空时由用户折叠状态决定文件行是否显示。
 */
export function resolveStagedGroupDisplay(stagedCount: number, requestedExpanded: boolean): StagedGroupDisplay {
  const hasStaged = stagedCount > 0
  const expanded = hasStaged && requestedExpanded
  return {
    empty: !hasStaged,
    expanded,
    rowsVisible: expanded,
    showEmptyMessage: false,
  }
}
