import type { GitFile, GitFileAction } from './gitTypes'

export type GitFileMutation = { action: GitFileAction; file: GitFile }

export const gitActionLabels: Record<GitFileAction, string> = {
  discard: '撤销更改',
  stage: '暂存更改',
  ignore: '加入 ignore',
  unstage: '取消暂存',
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

export function resolveWorktreeSelection(
  files: GitFile[],
  current: GitFile,
  mutation?: GitFileMutation,
) {
  if (mutation && selectionKey(current) === selectionKey(mutation.file)) {
    const { action, file } = mutation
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
