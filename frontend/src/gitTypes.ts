export type GitFileAction = 'discard' | 'stage' | 'ignore' | 'unstage'
export type GitBulkAction = Exclude<GitFileAction, 'ignore'>

export type GitFile = {
  path: string
  status: string
  label?: string
  code: string
  staged?: boolean
  origPath?: string | null
  actions?: GitFileAction[]
}

export type TimelineRef = {
  kind: 'head' | 'branch' | 'remote' | 'tag' | string
  name: string
}

export type TimelineCommit = {
  hash: string
  short: string
  subject: string
  body?: string
  author: string
  email: string
  date: string
  authorDate?: string
  committer?: string
  committerDate?: string
  parents: string[]
  refs: TimelineRef[]
  stats?: CommitStats
}

export type CommitFile = {
  path: string
  oldPath?: string | null
  status: string
  label?: string
  added: string
  deleted: string
}

export type CommitDetail = {
  hash: string
  short: string
  subject: string
  body: string
  author: string
  email: string
  date: string
  authorDate?: string
  committer?: string
  committerDate?: string
  parents: string[]
  files: CommitFile[]
}

export type CommitDetailState = {
  loading: boolean
  error: string
  data: CommitDetail | null
}

/** 与后端同一次 Git numstat 解析得到的聚合统计。 */
export type CommitStats = {
  files: number
  insertions: number
  deletions: number
  binaryFiles: number
}

export type GitRefKind = 'branch' | 'remote' | 'tag'

export type GitRef = {
  name: string
  fullName: string
  kind: GitRefKind
  current: boolean
}

export type GitRefs = {
  local: GitRef[]
  remote: GitRef[]
  tags: GitRef[]
}

export type HistoryMode = 'current' | 'all' | 'custom'

export type HistoryFilter = {
  mode: HistoryMode
  /** 自定义模式下选中的完整引用名，例如 refs/heads/main。 */
  refs: string[]
  firstParent: boolean
}
