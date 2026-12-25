import type { GitRef, GitRefKind, GitRefs, HistoryFilter, HistoryMode } from './gitTypes'

export const DEFAULT_HISTORY_FILTER: HistoryFilter = {
  mode: 'current',
  refs: [],
  firstParent: false,
}

export function normalizeHistoryFilter(value: unknown): HistoryFilter {
  if (!value || typeof value !== 'object') return { ...DEFAULT_HISTORY_FILTER, refs: [] }
  const item = value as Partial<HistoryFilter>
  const mode: HistoryMode = item.mode === 'all' || item.mode === 'custom' ? item.mode : 'current'
  const refs = Array.isArray(item.refs)
    ? [...new Set(item.refs.filter((ref): ref is string => typeof ref === 'string' && ref.length > 0))]
    : []
  return {
    mode,
    refs: mode === 'custom' ? refs : [],
    firstParent: item.firstParent === true,
  }
}

export function parseHistoryFilters(raw: string | null): Record<string, HistoryFilter> {
  if (!raw) return {}
  try {
    const parsed = JSON.parse(raw) as unknown
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {}
    const result: Record<string, HistoryFilter> = {}
    for (const [path, value] of Object.entries(parsed)) {
      if (path) result[path] = normalizeHistoryFilter(value)
    }
    return result
  } catch {
    return {}
  }
}

export function normalizeGitRefs(value: unknown): GitRefs {
  const source = value && typeof value === 'object' ? value as Partial<Record<keyof GitRefs, unknown>> : {}
  const parse = (list: unknown, kind: GitRefKind): GitRef[] => {
    if (!Array.isArray(list)) return []
    return list.flatMap(item => {
      if (!item || typeof item !== 'object') return []
      const entry = item as Record<string, unknown>
      const name = typeof entry.name === 'string' ? entry.name : ''
      const fullName = typeof entry.fullName === 'string' ? entry.fullName : ''
      if (!name || !fullName) return []
      return [{
        name,
        fullName,
        kind,
        current: entry.current === true,
      }]
    })
  }
  return {
    local: parse(source.local, 'branch'),
    remote: parse(source.remote, 'remote'),
    tags: parse(source.tags, 'tag'),
  }
}

export function availableRefNames(refs: GitRefs): Set<string> {
  return new Set([...refs.local, ...refs.remote, ...refs.tags].map(ref => ref.fullName))
}

export function pruneHistoryFilter(filter: HistoryFilter, refs: GitRefs): HistoryFilter {
  if (filter.mode !== 'custom') return filter
  const available = availableRefNames(refs)
  const next = filter.refs.filter(ref => available.has(ref))
  if (next.length === filter.refs.length) return filter
  return { ...filter, refs: next }
}

export function historyQueryParams(filter: HistoryFilter, skip: number, limit: number): URLSearchParams {
  const params = new URLSearchParams({
    skip: String(skip),
    limit: String(limit),
  })
  if (filter.mode === 'current') {
    params.set('scope', 'current')
  } else if (filter.mode === 'all') {
    params.set('scope', 'branches')
  } else {
    params.set('scope', 'custom')
    for (const ref of filter.refs) params.append('ref', ref)
  }
  if (filter.firstParent) params.set('firstParent', '1')
  return params
}

export function shortRefName(fullName: string) {
  if (fullName.startsWith('refs/heads/')) return fullName.slice('refs/heads/'.length)
  if (fullName.startsWith('refs/remotes/')) return fullName.slice('refs/remotes/'.length)
  if (fullName.startsWith('refs/tags/')) return fullName.slice('refs/tags/'.length)
  return fullName
}

export function historyFilterLabel(filter: HistoryFilter, refs: GitRefs): string {
  if (filter.mode === 'current') return '当前分支'
  if (filter.mode === 'all') return '全部分支'
  if (!filter.refs.length) return '未选择'
  if (filter.refs.length > 1) return `已选 ${filter.refs.length}`
  const selected = filter.refs[0]!
  const known = [...refs.local, ...refs.remote, ...refs.tags].find(ref => ref.fullName === selected)
  return known?.name ?? shortRefName(selected)
}
