export type StagedGroupDisplay = {
  visible: boolean
  expanded: boolean
  rowsVisible: boolean
  showEmptyMessage: boolean
}

/**
 * 暂存组只在确有暂存文件时存在；空组不保留标题、空文案或伪展开状态。
 * 用户曾手动折叠时，普通非空刷新仍保留折叠偏好。
 */
export function resolveStagedGroupDisplay(stagedCount: number, requestedExpanded: boolean): StagedGroupDisplay {
  const hasStaged = stagedCount > 0
  const expanded = hasStaged && requestedExpanded
  return {
    visible: hasStaged,
    expanded,
    rowsVisible: expanded,
    showEmptyMessage: false,
  }
}

/** 暂存组从不可见（0）重新获得文件时自动展开，避免恢复后的分组仍隐藏内容。 */
export function nextStagedGroupExpanded(previousCount: number, nextCount: number, currentExpanded: boolean) {
  if (previousCount === 0 && nextCount > 0) return true
  return currentExpanded
}
