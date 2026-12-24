export type GitFile = {
  path: string
  status: string
  label?: string
  code: string
  staged?: boolean
  origPath?: string | null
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
  parents: string[]
  refs: TimelineRef[]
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
  parents: string[]
  files: CommitFile[]
}

export type CommitDetailState = {
  loading: boolean
  error: string
  data: CommitDetail | null
}

export type HistoryScope = 'current' | 'all'
