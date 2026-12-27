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
