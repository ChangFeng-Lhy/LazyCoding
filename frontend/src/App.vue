<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { FitAddon } from '@xterm/addon-fit'
import { Terminal } from '@xterm/xterm'
import GitChanges from './components/GitChanges.vue'
import GitHistory from './components/GitHistory.vue'
import DiffPanel, { type DiffPayload } from './components/DiffPanel.vue'
import TermTitle from './components/TermTitle.vue'
import { BRAND_MARK, BRAND_MARK_COLORS, BRAND_MARK_VIEWBOX } from './brandMark'
import {
  DEFAULT_GLASS_BLUR,
  DEFAULT_GLASS_TRANSPARENCY,
  MAX_GLASS_BLUR,
  MAX_GLASS_TRANSPARENCY,
  MIN_GLASS_BLUR,
  MIN_GLASS_TRANSPARENCY,
  WALLPAPER_ACCEPT,
  glassVariables,
  loadStoredWallpaper,
  normalizeGlassBlur,
  normalizeGlassTransparency,
  removeStoredWallpaper,
  storeWallpaper,
  terminalTheme,
  wallpaperValidationError,
} from './wallpaper'
import { terminalClipboardAction } from './terminalClipboard'
import { createBurstScheduler, type BurstScheduler } from './burstScheduler'
import {
  DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH,
  MAX_TERMINAL_TITLE_DISPLAY_LENGTH,
  MIN_TERMINAL_TITLE_DISPLAY_LENGTH,
  normalizeTerminalTitleDisplayLength,
  restoreSavedTermTitle,
  sanitizeTerminalTitle,
  type PersistedTermTitle,
} from './terminalTitle'
import type {
  CommitDetail,
  CommitDetailState,
  CommitFile,
  GitFile,
  HistoryScope,
  TimelineCommit,
} from './gitTypes'

type Folder = { name: string; path: string }
type SavedProject = { path: string; name: string; terms?: PersistedTermTitle[] }
type Project = {
  path: string
  name: string
  files: GitFile[]
  staged: GitFile[]
  root: string | null
  branch: string | null
  hasHead: boolean
  gitLoaded: boolean
  gitLoading: boolean
  gitError: string
  gitNoRepo: boolean
  gitFetchedAt: number
  timeline: TimelineCommit[]
  timelineLoaded: boolean
  timelineLoading: boolean
  timelineLoadingMore: boolean
  timelineError: string
  timelineHasMore: boolean
}
type Term = {
  key: string
  label: string
  fallbackLabel: string
  autoLabel: string
  pinned: boolean
  path: string
  id?: number
  terminal?: Terminal
  fit?: FitAddon
  socket?: WebSocket
  status: 'idle' | 'connecting' | 'connected' | 'ended'
  host?: HTMLDivElement
  observer?: ResizeObserver
  fitScheduler?: BurstScheduler
  pendingOutput?: Uint8Array[]
}
type Selection = {
  key: string
  file: GitFile
  commitHash?: string
  commitTitle?: string
  commitSubtitle?: string
}
type RequestRecord = { seq: number; controller: AbortController }
type TermMenu = { x: number; y: number; path: string; key: string }
type RenameTarget = { path: string; key: string }

const TOKEN_KEY = 'myserver.pairing-code'
const PROJECTS_KEY = 'myserver.projects'
const ACTIVE_PATH_KEY = 'myserver.active-path'
const DEFAULT_PATH_KEY = 'myserver.default-folder'
const GIT_PANE_WIDTH_KEY = 'myserver.git-pane-width'
const CHANGES_RATIO_KEY = 'myserver.changes-ratio'
const HISTORY_SCOPE_KEY = 'myserver.history-scope'
const TERMINAL_TITLE_DISPLAY_LENGTH_KEY = 'myserver.terminal-title-display-length'
const WALLPAPER_TRANSPARENCY_KEY = 'myserver.wallpaper-transparency'
const WALLPAPER_BLUR_KEY = 'myserver.wallpaper-blur'
const REQUIRE_PAIRING = false
const TERMINAL_FIT_DELAY_MS = 80
const TERMINAL_TITLE_SAVE_DELAY_MS = 200
const saveScheduler = createBurstScheduler(TERMINAL_TITLE_SAVE_DELAY_MS)

function clamp(value: number, minimum: number, maximum: number) {
  return Math.min(maximum, Math.max(minimum, value))
}

function readTerminalTitleDisplayLength() {
  const saved = localStorage.getItem(TERMINAL_TITLE_DISPLAY_LENGTH_KEY)
  return saved === null
    ? DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH
    : normalizeTerminalTitleDisplayLength(saved)
}

function readGlassTransparency() {
  const saved = localStorage.getItem(WALLPAPER_TRANSPARENCY_KEY)
  return saved === null ? DEFAULT_GLASS_TRANSPARENCY : normalizeGlassTransparency(saved)
}

function readGlassBlur() {
  const saved = localStorage.getItem(WALLPAPER_BLUR_KEY)
  return saved === null ? DEFAULT_GLASS_BLUR : normalizeGlassBlur(saved)
}

function readSavedProjects(): SavedProject[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(PROJECTS_KEY) ?? '[]') as unknown
    if (!Array.isArray(parsed)) return []
    return parsed.filter((item): item is SavedProject =>
      !!item && typeof item === 'object'
      && typeof (item as SavedProject).path === 'string'
      && typeof (item as SavedProject).name === 'string')
  } catch {
    return []
  }
}

function createProject(path: string, name: string): Project {
  return {
    path,
    name,
    files: [],
    staged: [],
    root: null,
    branch: null,
    hasHead: false,
    gitLoaded: false,
    gitLoading: false,
    gitError: '',
    gitNoRepo: false,
    gitFetchedAt: 0,
    timeline: [],
    timelineLoaded: false,
    timelineLoading: false,
    timelineLoadingMore: false,
    timelineError: '',
    timelineHasMore: false,
  }
}

const savedProjects = readSavedProjects()
const code = ref(sessionStorage.getItem(TOKEN_KEY) ?? '')
const defaultFolder = ref(localStorage.getItem(DEFAULT_PATH_KEY) ?? '')
const projects = ref<Project[]>(savedProjects.map(project => createProject(project.path, project.name)))
const savedActivePath = localStorage.getItem(ACTIVE_PATH_KEY) ?? ''
const activePath = ref(
  projects.value.some(project => project.path === savedActivePath)
    ? savedActivePath
    : projects.value[0]?.path ?? '',
)
const terms = ref<Record<string, Term[]>>(Object.fromEntries(savedProjects.map(project => [
  project.path,
  (project.terms ?? []).map((term, index) => {
    const restored = restoreSavedTermTitle(term, index)
    return {
      key: term.key,
      label: restored.label,
      fallbackLabel: restored.fallbackLabel,
      autoLabel: restored.autoLabel,
      pinned: restored.pinned,
      path: project.path,
      id: term.id,
      status: 'idle' as const,
    }
  }),
])))
const activeTerm = ref('')
const lastTerms = ref<Record<string, string>>({})
const splitTermKeys = ref<Record<string, string>>({})
const termMenu = ref<TermMenu | null>(null)
const renamingTerm = ref<RenameTarget | null>(null)
const renameValue = ref('')
const renameInput = ref<HTMLInputElement | null>(null)
const picker = ref(false)
const folderPath = ref('')
const folders = ref<Folder[]>([])
const folderParent = ref<string | null>(null)
const folderError = ref('')
const settings = ref(false)
const settingsPath = ref('')
const settingsFolders = ref<Folder[]>([])
const settingsParent = ref<string | null>(null)
const settingsError = ref('')
const wallpaperUrl = ref('')
const wallpaperName = ref('')
const wallpaperError = ref('')
const wallpaperBusy = ref(false)
const wallpaperInput = ref<HTMLInputElement | null>(null)
const wallpaperTransparency = ref(readGlassTransparency())
const wallpaperBlur = ref(readGlassBlur())
const termTitleDisplayLength = ref(readTerminalTitleDisplayLength())
const termTitleDisplayLengthDraft = ref(String(termTitleDisplayLength.value))

const mainView = ref<'terminal' | 'diff'>('terminal')
const selection = ref<Selection | null>(null)
const diffData = ref<DiffPayload | null>(null)
const diffLoading = ref(false)
const diffError = ref('')
const expandedCommits = ref<Record<string, boolean>>({})
const commitDetails = ref<Record<string, CommitDetailState>>({})

const savedWidth = Number(localStorage.getItem(GIT_PANE_WIDTH_KEY) ?? 280)
const gitPaneWidth = ref(clamp(Number.isFinite(savedWidth) ? savedWidth : 280, 220, 420))
const savedRatio = Number(localStorage.getItem(CHANGES_RATIO_KEY) ?? 45)
const changesRatio = ref(clamp(Number.isFinite(savedRatio) ? savedRatio : 45, 18, 72))
const changesCollapsed = ref(false)
const historyCollapsed = ref(false)
const draggingResizer = ref<'' | 'git' | 'stack'>('')
const historyScope = ref<HistoryScope>(localStorage.getItem(HISTORY_SCOPE_KEY) === 'all' ? 'all' : 'current')

let refreshTimer: number | undefined
let wallpaperRevision = 0
let diffRequest = 0
let requestCounter = 0
const gitRequests = new Map<string, RequestRecord>()
const timelineRequests = new Map<string, RequestRecord>()
const commitRequests = new Map<string, RequestRecord>()

const hasWallpaper = computed(() => !!wallpaperUrl.value)
const glassStyle = computed(() => glassVariables(wallpaperTransparency.value, wallpaperBlur.value))
const activeProject = computed(() => projects.value.find(project => project.path === activePath.value))
const activeGitProject = computed(() => activeProject.value)
const currentTerms = computed(() => terms.value[activePath.value] ?? [])
const selectedTerm = computed(() => currentTerms.value.find(term => term.key === activeTerm.value))
const activeSplitTermKey = computed(() => splitTermKeys.value[activePath.value] ?? '')
const selectedSplitTerm = computed(() => currentTerms.value.find(term => term.key === activeSplitTermKey.value))
const contextTerm = computed(() => {
  const menu = termMenu.value
  if (!menu) return undefined
  return (terms.value[menu.path] ?? []).find(term => term.key === menu.key)
})
const connected = computed(() => selectedTerm.value?.status === 'connected')
const gitFiles = computed(() => activeGitProject.value?.files ?? [])
const stagedFiles = computed(() => activeGitProject.value?.staged ?? [])
const gitLoading = computed(() => activeGitProject.value?.gitLoading ?? false)
const totalChanges = computed(() => gitFiles.value.length + stagedFiles.value.length)
const timeline = computed(() => activeGitProject.value?.timeline ?? [])
const historyError = computed(() => {
  const project = activeGitProject.value
  if (!project) return ''
  if (project.timelineError) return project.timelineError
  if (project.gitNoRepo) return '当前文件夹不是 Git 仓库'
  if (project.gitError) return 'Git 仓库读取失败，暂时无法加载提交历史'
  return ''
})
const workspaceStyle = computed(() => ({ '--git-pane-width': `${gitPaneWidth.value}px` }))
const stackStyle = computed(() => ({ '--changes-ratio': `${changesRatio.value}%` }))

function api(path: string, signal?: AbortSignal) {
  return fetch(path, { headers: { 'x-pairing-code': code.value }, signal })
}

function isAbortError(error: unknown) {
  return error instanceof DOMException && error.name === 'AbortError'
}

async function apiErrorText(response: Response) {
  const body = await response.json().catch(() => null) as { error?: string } | null
  const message = body?.error ?? `HTTP ${response.status}`
  return message.includes('HTTP ') ? message : `${message}（HTTP ${response.status}）`
}

function persist() {
  localStorage.setItem(PROJECTS_KEY, JSON.stringify(projects.value.map(project => ({
    path: project.path,
    name: project.name,
    terms: (terms.value[project.path] ?? []).map(term => ({
      key: term.key,
      label: term.label,
      id: term.id,
      fallbackLabel: term.fallbackLabel,
      autoLabel: term.autoLabel,
      pinned: term.pinned,
    })),
  }))))
  if (activePath.value) localStorage.setItem(ACTIVE_PATH_KEY, activePath.value)
  else localStorage.removeItem(ACTIVE_PATH_KEY)
}

function save() {
  saveScheduler.cancel()
  persist()
}

function saveSoon() {
  saveScheduler.schedule(persist)
}

async function refreshGit(project: Project, showLoading = false) {
  gitRequests.get(project.path)?.controller.abort()
  const controller = new AbortController()
  const seq = ++requestCounter
  gitRequests.set(project.path, { seq, controller })
  if (showLoading || !project.gitLoaded) project.gitLoading = true

  try {
    const response = await api(`/api/git?path=${encodeURIComponent(project.path)}`, controller.signal)
    if (seq !== gitRequests.get(project.path)?.seq) return
    if (!response.ok) throw new Error(await apiErrorText(response))
    const data = await response.json() as Record<string, unknown>
    if (seq !== gitRequests.get(project.path)?.seq) return

    const previousBranch = project.branch
    project.files = Array.isArray(data.changes) ? data.changes as GitFile[] : []
    project.staged = Array.isArray(data.staged) ? data.staged as GitFile[] : []
    project.root = typeof data.root === 'string' ? data.root : null
    project.branch = typeof data.branch === 'string' ? data.branch : null
    project.hasHead = !!data.hasHead
    project.gitNoRepo = data.isRepo === false
    project.gitError = ''
    project.gitFetchedAt = Date.now()
    project.gitLoaded = true

    if (previousBranch && previousBranch !== project.branch) {
      project.timeline = []
      project.timelineLoaded = false
      expandedCommits.value = {}
      commitDetails.value = {}
      abortCommitRequests()
    }

    if (activePath.value === project.path) {
      void refreshTimeline(project, false, project.timelineLoaded)
      await reconcileSelection()
    }
  } catch (error) {
    if (isAbortError(error) || seq !== gitRequests.get(project.path)?.seq) return
    project.gitError = (error as Error).message || '无法读取 Git 状态'
    project.gitNoRepo = false
    project.gitLoaded = true
  } finally {
    if (seq === gitRequests.get(project.path)?.seq) {
      project.gitLoading = false
      gitRequests.delete(project.path)
    }
  }
}

async function refreshTimeline(project: Project, loadMore = false, silent = false) {
  if (activePath.value !== project.path || !project.gitLoaded) return
  if (project.gitNoRepo || !project.hasHead) {
    project.timeline = []
    project.timelineHasMore = false
    project.timelineLoaded = true
    project.timelineError = ''
    return
  }

  const previous = timelineRequests.get(project.path)
  if (loadMore) {
    if (project.timelineLoading || project.timelineLoadingMore) return
  } else {
    previous?.controller.abort()
  }

  const controller = new AbortController()
  const seq = ++requestCounter
  timelineRequests.set(project.path, { seq, controller })
  if (loadMore) project.timelineLoadingMore = true
  else project.timelineLoading = !silent

  try {
    const skip = loadMore ? project.timeline.length : 0
    const params = new URLSearchParams({
      path: project.path,
      skip: String(skip),
      limit: '50',
      scope: historyScope.value,
    })
    if (historyScope.value === 'current' && project.branch) params.set('branch', project.branch)

    const response = await api(`/api/timeline?${params.toString()}`, controller.signal)
    if (seq !== timelineRequests.get(project.path)?.seq) return
    if (!response.ok) throw new Error(await apiErrorText(response))
    const data = await response.json() as { commits?: TimelineCommit[]; hasMore?: boolean }
    if (seq !== timelineRequests.get(project.path)?.seq) return

    const commits = Array.isArray(data.commits) ? data.commits : []
    if (loadMore) {
      const known = new Set(project.timeline.map(commit => commit.hash))
      project.timeline = [...project.timeline, ...commits.filter(commit => !known.has(commit.hash))]
    } else {
      project.timeline = commits
    }
    project.timelineHasMore = !!data.hasMore
    project.timelineLoaded = true
    project.timelineError = ''
  } catch (error) {
    if (isAbortError(error) || seq !== timelineRequests.get(project.path)?.seq) return
    project.timelineError = (error as Error).message || '无法读取提交历史'
    project.timelineLoaded = true
  } finally {
    if (seq === timelineRequests.get(project.path)?.seq) {
      project.timelineLoading = false
      project.timelineLoadingMore = false
      timelineRequests.delete(project.path)
    }
  }
}

async function reconcileSelection() {
  const project = activeGitProject.value
  const current = selection.value
  if (!project || !current || current.commitHash || mainView.value !== 'diff') return
  const all = [
    ...project.staged.map(file => ({ ...file, staged: true })),
    ...project.files.map(file => ({ ...file, staged: false })),
  ]
  const exists = all.find(file => selectionKey(file) === current.key)
    ?? all.find(file => file.path === current.file.path)
  if (!exists) {
    diffData.value = null
    diffLoading.value = false
    diffError.value = '该文件已不在当前变更列表中（可能已提交、还原或移出仓库）'
    return
  }
  selection.value = { ...current, key: selectionKey(exists), file: exists }
  await loadWorktreeDiff(exists)
}

function loadCommitDetail(project: Project, commit: TimelineCommit) {
  commitRequests.get(commit.hash)?.controller.abort()
  const previous = commitDetails.value[commit.hash]
  const controller = new AbortController()
  const seq = ++requestCounter
  commitRequests.set(commit.hash, { seq, controller })
  commitDetails.value = {
    ...commitDetails.value,
    [commit.hash]: { loading: true, error: '', data: previous?.data ?? null },
  }

  void (async () => {
    try {
      const params = new URLSearchParams({ path: project.path, hash: commit.hash })
      const response = await api(`/api/commit?${params.toString()}`, controller.signal)
      if (seq !== commitRequests.get(commit.hash)?.seq) return
      if (!response.ok) throw new Error(await apiErrorText(response))
      const detail = await response.json() as CommitDetail
      if (seq !== commitRequests.get(commit.hash)?.seq || activePath.value !== project.path) return
      commitDetails.value = {
        ...commitDetails.value,
        [commit.hash]: { loading: false, error: '', data: detail },
      }
    } catch (error) {
      if (isAbortError(error) || seq !== commitRequests.get(commit.hash)?.seq) return
      commitDetails.value = {
        ...commitDetails.value,
        [commit.hash]: {
          loading: false,
          error: (error as Error).message || '无法读取提交详情',
          data: previous?.data ?? null,
        },
      }
    } finally {
      if (seq === commitRequests.get(commit.hash)?.seq) commitRequests.delete(commit.hash)
    }
  })()
}

function toggleCommit(commit: TimelineCommit) {
  const project = activeGitProject.value
  if (!project) return
  if (expandedCommits.value[commit.hash]) {
    const next = { ...expandedCommits.value }
    delete next[commit.hash]
    expandedCommits.value = next
    return
  }
  expandedCommits.value = { ...expandedCommits.value, [commit.hash]: true }
  if (!commitDetails.value[commit.hash]?.data) loadCommitDetail(project, commit)
}

function onScopeChange(event: Event) {
  const value = (event.target as HTMLSelectElement).value === 'all' ? 'all' : 'current'
  historyScope.value = value
  localStorage.setItem(HISTORY_SCOPE_KEY, value)
  expandedCommits.value = {}
  commitDetails.value = {}
  abortCommitRequests()
  const project = activeGitProject.value
  if (project) void refreshTimeline(project, false, false)
}

function refreshActive(showLoading = true) {
  const project = activeGitProject.value
  if (!project) return
  void refreshGit(project, showLoading)
}

function refreshHistory() {
  const project = activeGitProject.value
  if (!project) return
  if (project.gitError || project.gitNoRepo) {
    void refreshGit(project, true)
    return
  }
  void refreshTimeline(project, false, false)
}

function loadMoreHistory() {
  const project = activeGitProject.value
  if (project) void refreshTimeline(project, true, false)
}

function selectionKey(file: GitFile) {
  return `${file.staged ? 'staged' : 'change'}:${file.path}`
}

function findSelectionByDirection(direction: 'prev' | 'next') {
  const project = activeGitProject.value
  if (!project) return null
  const all = [
    ...project.staged.map(file => ({ ...file, staged: true })),
    ...project.files.map(file => ({ ...file, staged: false })),
  ]
  if (!all.length) return null
  const current = all.findIndex(file => selectionKey(file) === selection.value?.key)
  if (current < 0) return all[direction === 'next' ? 0 : all.length - 1]!
  const next = (current + (direction === 'next' ? 1 : -1) + all.length) % all.length
  return all[next]!
}

function navigateChange(direction: 'prev' | 'next') {
  const next = findSelectionByDirection(direction)
  if (next) void selectWorktreeFile(next)
}

async function loadWorktreeDiff(file: GitFile) {
  const project = activeGitProject.value
  if (!project) return
  const request = ++diffRequest
  diffLoading.value = true
  diffError.value = ''
  diffData.value = null
  mainView.value = 'diff'
  try {
    const scope = file.staged ? 'staged' : 'unstaged'
    const params = new URLSearchParams({ path: project.path, file: file.path, scope })
    if (file.origPath) params.set('oldPath', file.origPath)
    const response = await api(`/api/git/diff?${params.toString()}`)
    const body = await response.json().catch(() => null)
    if (request !== diffRequest) return
    if (!response.ok) throw new Error(body?.error ?? `HTTP ${response.status}`)
    diffData.value = body as DiffPayload
  } catch (error) {
    if (request !== diffRequest) return
    diffError.value = (error as Error).message || '无法加载差异'
  } finally {
    if (request === diffRequest) diffLoading.value = false
  }
}

async function selectWorktreeFile(file: GitFile) {
  const normalized = { ...file, staged: !!file.staged }
  selection.value = { key: selectionKey(normalized), file: normalized }
  await loadWorktreeDiff(normalized)
}

function commitStatusToStatus(status: string) {
  switch (status.charAt(0)) {
    case 'A': return 'added'
    case 'D': return 'deleted'
    case 'R': case 'C': return 'renamed'
    default: return 'modified'
  }
}

async function selectCommitFile(commit: TimelineCommit, file: CommitFile) {
  const project = activeGitProject.value
  if (!project) return
  const normalized: GitFile = {
    path: file.path,
    status: commitStatusToStatus(file.status),
    label: file.label,
    code: file.status,
    staged: false,
    origPath: file.oldPath ?? null,
  }
  selection.value = {
    key: `commit:${commit.hash}:${file.path}`,
    file: normalized,
    commitHash: commit.hash,
    commitTitle: `${commit.short} · ${commit.subject}`,
    commitSubtitle: `${commit.author} · ${commit.date}`,
  }
  const request = ++diffRequest
  diffLoading.value = true
  diffError.value = ''
  diffData.value = null
  mainView.value = 'diff'
  try {
    const params = new URLSearchParams({ path: project.path, file: file.path, hash: commit.hash })
    if (file.oldPath) params.set('oldPath', file.oldPath)
    const response = await api(`/api/commit/file?${params.toString()}`)
    const body = await response.json().catch(() => null)
    if (request !== diffRequest) return
    if (!response.ok) throw new Error(body?.error ?? `HTTP ${response.status}`)
    diffData.value = body as DiffPayload
  } catch (error) {
    if (request !== diffRequest) return
    diffError.value = (error as Error).message || '无法加载提交文件差异'
  } finally {
    if (request === diffRequest) diffLoading.value = false
  }
}

function retryDiff() {
  if (!selection.value) return
  if (selection.value.commitHash) {
    const hash = selection.value.commitHash
    const commit = timeline.value.find(item => item.hash === hash)
    const file = commitDetails.value[hash]?.data?.files.find(item => item.path === selection.value!.file.path)
    if (commit && file) void selectCommitFile(commit, file)
  } else {
    void selectWorktreeFile(selection.value.file)
  }
}

function closeDiff() {
  mainView.value = 'terminal'
}

function abortCommitRequests() {
  for (const record of commitRequests.values()) record.controller.abort()
  commitRequests.clear()
}

function abortProjectRequests(path: string) {
  gitRequests.get(path)?.controller.abort()
  timelineRequests.get(path)?.controller.abort()
  gitRequests.delete(path)
  timelineRequests.delete(path)
}

function addProject() {
  const existing = projects.value.find(project => project.path === folderPath.value)
  if (existing) {
    activePath.value = existing.path
    picker.value = false
    void refreshGit(existing, false)
    return
  }
  const path = folderPath.value
  const name = path.split('/').filter(Boolean).slice(-1)[0] ?? '项目'
  const project = createProject(path, name)
  projects.value.push(project)
  terms.value[path] = []
  activePath.value = path
  lastTerms.value[path] = ''
  picker.value = false
  save()
  void refreshGit(project, false)
  void newTerm()
}

function closeProject(path: string) {
  abortProjectRequests(path)
  for (const term of terms.value[path] ?? []) dispose(term, true)
  clearSplitTerm(path)
  if (termMenu.value?.path === path) closeTermMenu()
  if (renamingTerm.value?.path === path) cancelRename()
  projects.value = projects.value.filter(project => project.path !== path)
  delete terms.value[path]
  if (activePath.value === path) {
    activePath.value = projects.value[0]?.path ?? ''
    selection.value = null
    diffData.value = null
    mainView.value = 'terminal'
  }
  save()
}

async function browse(path = '') {
  if (REQUIRE_PAIRING && !code.value) {
    folderError.value = '请先输入服务配对码'
    return
  }
  try {
    const url = path ? `/api/folders?path=${encodeURIComponent(path)}` : '/api/folders'
    const response = await api(url)
    if (!response.ok) throw new Error(await apiErrorText(response))
    const data = await response.json()
    folderPath.value = data.path
    folderParent.value = data.parent
    folders.value = data.entries
    folderError.value = ''
  } catch (error) {
    folderError.value = (error as Error).message || '无法读取此目录'
  }
}

async function browseSettings(path = '') {
  try {
    const url = path ? `/api/folders?path=${encodeURIComponent(path)}` : '/api/folders'
    const response = await api(url)
    if (!response.ok) throw new Error(await apiErrorText(response))
    const data = await response.json()
    settingsPath.value = data.path
    settingsParent.value = data.parent
    settingsFolders.value = data.entries
    settingsError.value = ''
  } catch (error) {
    settingsError.value = (error as Error).message || '无法读取此目录'
  }
}

async function openPicker() {
  picker.value = true
  await browse(defaultFolder.value)
}

async function openSettings() {
  settings.value = true
  settingsPath.value = defaultFolder.value || ''
  termTitleDisplayLengthDraft.value = String(termTitleDisplayLength.value)
  await browseSettings(defaultFolder.value)
}

function setTermTitleDisplayLength(value: number) {
  const limit = normalizeTerminalTitleDisplayLength(value)
  termTitleDisplayLength.value = limit
  localStorage.setItem(TERMINAL_TITLE_DISPLAY_LENGTH_KEY, String(limit))
}

function onTermTitleDisplayLengthInput(event: Event) {
  const raw = (event.target as HTMLInputElement).value
  termTitleDisplayLengthDraft.value = raw
  if (!raw.trim()) return
  const parsed = Number(raw)
  if (Number.isFinite(parsed)) setTermTitleDisplayLength(parsed)
}

function commitTermTitleDisplayLength() {
  const raw = termTitleDisplayLengthDraft.value.trim()
  const parsed = Number(raw)
  const limit = raw && Number.isFinite(parsed)
    ? normalizeTerminalTitleDisplayLength(parsed)
    : termTitleDisplayLength.value
  termTitleDisplayLengthDraft.value = String(limit)
  setTermTitleDisplayLength(limit)
}

function saveDefaultFolder(path: string) {
  defaultFolder.value = path
  if (path) localStorage.setItem(DEFAULT_PATH_KEY, path)
  else localStorage.removeItem(DEFAULT_PATH_KEY)
  settings.value = false
}

function pickDefaultHere() {
  if (settingsPath.value) saveDefaultFolder(settingsPath.value)
}

function wallpaperErrorMessage(error: unknown, fallback: string) {
  return error instanceof Error && error.message ? error.message : fallback
}

function setWallpaperObjectUrl(blob: Blob | null, name: string) {
  const nextUrl = blob ? URL.createObjectURL(blob) : ''
  const previousUrl = wallpaperUrl.value
  wallpaperUrl.value = nextUrl
  wallpaperName.value = name
  if (previousUrl) URL.revokeObjectURL(previousUrl)
}

async function restoreWallpaper() {
  const revision = wallpaperRevision
  try {
    const stored = await loadStoredWallpaper()
    if (revision !== wallpaperRevision || !stored) return
    setWallpaperObjectUrl(stored.blob, stored.name)
    wallpaperError.value = ''
  } catch (error) {
    if (revision === wallpaperRevision) {
      wallpaperError.value = wallpaperErrorMessage(error, '读取壁纸失败')
    }
  }
}

function openWallpaperPicker() {
  if (wallpaperBusy.value) return
  wallpaperInput.value?.click()
}

function setGlassTransparency(value: number) {
  const normalized = normalizeGlassTransparency(value)
  wallpaperTransparency.value = normalized
  localStorage.setItem(WALLPAPER_TRANSPARENCY_KEY, String(normalized))
}

function onGlassTransparencyInput(event: Event) {
  setGlassTransparency(Number((event.target as HTMLInputElement).value))
}

function setGlassBlur(value: number) {
  const normalized = normalizeGlassBlur(value)
  wallpaperBlur.value = normalized
  localStorage.setItem(WALLPAPER_BLUR_KEY, String(normalized))
}

function onGlassBlurInput(event: Event) {
  setGlassBlur(Number((event.target as HTMLInputElement).value))
}

async function onWallpaperFileChange(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  const validation = wallpaperValidationError(file)
  if (validation) {
    wallpaperError.value = validation
    return
  }
  wallpaperBusy.value = true
  try {
    const stored = await storeWallpaper(file)
    wallpaperRevision += 1
    setWallpaperObjectUrl(stored.blob, stored.name)
    wallpaperError.value = ''
  } catch (error) {
    wallpaperError.value = wallpaperErrorMessage(error, '保存壁纸失败')
  } finally {
    wallpaperBusy.value = false
  }
}

async function clearWallpaper() {
  if (wallpaperBusy.value) return
  wallpaperBusy.value = true
  try {
    await removeStoredWallpaper()
    wallpaperRevision += 1
    setWallpaperObjectUrl(null, '')
    wallpaperError.value = ''
  } catch (error) {
    wallpaperError.value = wallpaperErrorMessage(error, '移除壁纸失败')
  } finally {
    wallpaperBusy.value = false
  }
}

function applyTerminalTheme() {
  const theme = terminalTheme(hasWallpaper.value)
  for (const list of Object.values(terms.value)) {
    for (const term of list) {
      if (term.terminal) term.terminal.options.theme = theme
    }
  }
}

function terminalStatusText(status: Term['status']) {
  return status === 'connected' ? '运行中' : status === 'connecting' ? '正在连接' : '已结束'
}

function termKey() {
  return `${Date.now()}-${Math.random().toString(16).slice(2, 7)}`
}

function createTerm(path = activePath.value) {
  if (!path) return
  const list = terms.value[path] ??= []
  const fallbackLabel = `终端 ${list.length + 1}`
  const term: Term = {
    key: termKey(),
    label: fallbackLabel,
    fallbackLabel,
    autoLabel: '',
    pinned: false,
    path,
    status: 'idle',
  }
  list.push(term)
  save()
  return list[list.length - 1]
}

async function newTerm() {
  const term = createTerm()
  if (!term) return
  activeTerm.value = term.key
  await nextTick()
  connect(term)
}

function setSplitTerm(path: string, key: string) {
  splitTermKeys.value = { ...splitTermKeys.value, [path]: key }
}

function clearSplitTerm(path: string) {
  if (!splitTermKeys.value[path]) return
  const next = { ...splitTermKeys.value }
  delete next[path]
  splitTermKeys.value = next
}

function activateTerm(term: Term) {
  if (term.path !== activePath.value) return
  const splitKey = splitTermKeys.value[term.path]
  if (splitKey === term.key) {
    const previous = activeTerm.value
    activeTerm.value = term.key
    if (previous && previous !== term.key) setSplitTerm(term.path, previous)
    else clearSplitTerm(term.path)
    return
  }
  if (activeTerm.value !== term.key) activeTerm.value = term.key
}

async function selectTerm(term: Term) {
  activateTerm(term)
  await nextTick()
  if (term.terminal && term.host) {
    fitTerminal(term)
    term.terminal.focus()
  } else {
    connect(term)
  }
}

async function splitTerm(term: Term) {
  if (!term || term.path !== activePath.value || splitTermKeys.value[term.path]) return
  activateTerm(term)
  if (term.status === 'idle') connect(term)
  const split = createTerm(term.path)
  if (!split) return
  setSplitTerm(term.path, split.key)
  await nextTick()
  connect(split)
  fitTerminal(term)
  fitTerminal(split)
}

async function unsplitTerm(path = activePath.value) {
  clearSplitTerm(path)
  await nextTick()
  if (path === activePath.value) fitTerminal(selectedTerm.value)
}

function onTerminalFocus(term: Term) {
  if (term.path !== activePath.value || activeTerm.value === term.key) return
  activateTerm(term)
}

function isTermVisible(term: Term) {
  return term.path === activePath.value
    && (activeTerm.value === term.key || activeSplitTermKey.value === term.key)
}

function applyTerminalTitle(term: Term, rawTitle: string) {
  const autoLabel = sanitizeTerminalTitle(rawTitle)
  if (!autoLabel || autoLabel === term.autoLabel) return
  term.autoLabel = autoLabel
  if (!term.pinned) term.label = autoLabel
  saveSoon()
}

function connect(term: Term) {
  if (term.status === 'connecting' || term.status === 'connected') return
  if (!(terms.value[term.path] ?? []).some(item => item.key === term.key)) return
  const cwd = term.path
  term.terminal?.reset()
  term.status = 'connecting'
  const socket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`)
  term.socket = socket
  socket.binaryType = 'arraybuffer'
  socket.onopen = () => socket.send(JSON.stringify({ type: 'auth', token: code.value, cwd, sessionId: term.id }))
  socket.onmessage = async event => {
    if (typeof event.data === 'string') {
      const message = JSON.parse(event.data)
      if (message.type === 'ready') {
        term.id = message.sessionId
        term.status = 'connected'
        save()
        try { sessionStorage.setItem(TOKEN_KEY, code.value) } catch {}
        await nextTick()
        mountTerminal(term)
      } else if (message.type === 'ended' || message.type === 'exited') {
        removeTerm(term, false)
      } else if (message.type === 'error') {
        if (term.id !== undefined) {
          term.id = undefined
          term.status = 'idle'
          socket.close()
          window.setTimeout(() => connect(term), 0)
        } else {
          term.status = 'ended'
          alert(message.message ?? '连接失败')
        }
      } else if (message.type === 'auth_failed') {
        term.status = 'ended'
        alert('配对码不正确，请检查服务启动时显示的配对码。')
      }
    } else {
      const chunk = new Uint8Array(event.data)
      if (term.terminal) term.terminal.write(chunk)
      else (term.pendingOutput ??= []).push(chunk)
    }
  }
  socket.onclose = () => {
    if (term.status === 'connected') term.status = 'idle'
  }
}

function mountTerminal(term: Term) {
  if (!term.host || term.terminal) return
  const terminal = new Terminal({
    cursorBlink: true,
    fontSize: 14,
    lineHeight: 1.35,
    scrollback: 5000,
    allowTransparency: true,
    fontFamily: '"JetBrainsMono Nerd Font Mono", "JetBrainsMono Nerd Font", "JetBrains Mono", "Cascadia Code", monospace',
    theme: terminalTheme(hasWallpaper.value),
  })
  const fit = new FitAddon()
  terminal.loadAddon(fit)
  terminal.open(term.host)
  terminal.attachCustomKeyEventHandler(event => {
    const action = terminalClipboardAction(event, terminal.hasSelection())
    if (!action) return true
    event.preventDefault()
    event.stopPropagation()
    if (action === 'copy') void copyTerminalSelection(term)
    else void pasteTerminalClipboard(term)
    return false
  })
  terminal.onData(data => send(term, { type: 'input', data }))
  terminal.onResize(({ cols, rows }) => send(term, { type: 'resize', cols, rows }))
  terminal.onTitleChange(title => applyTerminalTitle(term, title))
  term.terminal = terminal
  term.fit = fit
  const pendingOutput = term.pendingOutput
  term.pendingOutput = undefined
  if (pendingOutput) for (const chunk of pendingOutput) terminal.write(chunk)
  term.fitScheduler = createBurstScheduler(TERMINAL_FIT_DELAY_MS)
  term.observer = new ResizeObserver(() => {
    term.fitScheduler?.schedule(() => fitTerminal(term))
  })
  term.observer.observe(term.host)
  fitTerminal(term)
  send(term, { type: 'resize', cols: terminal.cols, rows: terminal.rows })
  if (activeTerm.value === term.key) terminal.focus()
}

async function copyTerminalSelection(term: Term) {
  const terminal = term.terminal
  if (!terminal?.hasSelection() || !navigator.clipboard?.writeText) return false
  const text = terminal.getSelection()
  if (!text) return false
  try {
    await navigator.clipboard.writeText(text)
    if (term.terminal === terminal) terminal.clearSelection()
    return true
  } catch {
    return false
  }
}

async function pasteTerminalClipboard(term: Term) {
  const terminal = term.terminal
  if (!terminal || !navigator.clipboard?.readText) return false
  try {
    const text = await navigator.clipboard.readText()
    if (term.terminal !== terminal) return false
    terminal.paste(text)
    terminal.focus()
    return true
  } catch {
    return false
  }
}

function send(term: Term, data: object) {
  if (term.socket?.readyState === WebSocket.OPEN) term.socket.send(JSON.stringify(data))
}

function fitTerminal(term: Term | undefined) {
  // 只调整当前可见终端；拖动分隔条时延迟到松手后一次完成，避免连续触发 SIGWINCH。
  if (!term?.terminal || !isTermVisible(term) || draggingResizer.value === 'git') return
  if (!term.host?.clientWidth || !term.host.clientHeight) return
  term.fit?.fit()
}

function fitVisibleTerminals() {
  fitTerminal(selectedTerm.value)
  fitTerminal(selectedSplitTerm.value)
}

function dispose(term: Term, end: boolean) {
  if (end) send(term, { type: 'end' })
  term.observer?.disconnect()
  term.fitScheduler?.cancel()
  term.fitScheduler = undefined
  term.terminal?.dispose()
  term.terminal = undefined
  term.fit = undefined
  term.pendingOutput = undefined
  term.socket?.close()
  term.socket = undefined
}

function removeTerm(term: Term, end: boolean) {
  const path = term.path
  const list = terms.value[path] ?? []
  if (!list.some(item => item.key === term.key)) return
  const splitKey = splitTermKeys.value[path]
  dispose(term, end)
  term.status = 'ended'
  const remaining = list.filter(item => item.key !== term.key)
  terms.value[path] = remaining
  if (splitKey === term.key) clearSplitTerm(path)
  if (path === activePath.value && activeTerm.value === term.key) {
    if (splitKey && splitKey !== term.key && remaining.some(item => item.key === splitKey)) {
      activeTerm.value = splitKey
      clearSplitTerm(path)
    } else {
      activeTerm.value = remaining[0]?.key ?? ''
    }
  }
  save()
}

function endTerm(term: Term) {
  removeTerm(term, true)
}

function openTermMenu(event: MouseEvent, term: Term) {
  event.preventDefault()
  event.stopPropagation()
  const menuWidth = 190
  const menuHeight = term.pinned ? 254 : 222
  termMenu.value = {
    x: Math.max(8, Math.min(event.clientX, window.innerWidth - menuWidth - 8)),
    y: Math.max(8, Math.min(event.clientY, window.innerHeight - menuHeight - 8)),
    path: term.path,
    key: term.key,
  }
}

function closeTermMenu() {
  termMenu.value = null
}

async function copyMenuTerm() {
  const term = contextTerm.value
  closeTermMenu()
  if (!term) return
  await copyTerminalSelection(term)
  term.terminal?.focus()
}

async function pasteMenuTerm() {
  const term = contextTerm.value
  closeTermMenu()
  if (!term) return
  await pasteTerminalClipboard(term)
}

function terminateMenuTerm() {
  const term = contextTerm.value
  closeTermMenu()
  if (term) endTerm(term)
}

async function splitMenuTerm() {
  const term = contextTerm.value
  closeTermMenu()
  if (term) await splitTerm(term)
}

async function unsplitMenuTerm() {
  const path = termMenu.value?.path ?? activePath.value
  closeTermMenu()
  await unsplitTerm(path)
}

async function renameMenuTerm() {
  const term = contextTerm.value
  closeTermMenu()
  if (term) await startRename(term)
}

function restoreAutomaticTitleMenuTerm() {
  const term = contextTerm.value
  closeTermMenu()
  if (!term?.pinned) return
  term.pinned = false
  term.label = term.autoLabel || term.fallbackLabel
  save()
}

async function startRename(term: Term) {
  renamingTerm.value = { path: term.path, key: term.key }
  renameValue.value = term.label
  await nextTick()
  renameInput.value?.focus()
  renameInput.value?.select()
}

function commitRename() {
  const target = renamingTerm.value
  if (!target) return
  const term = (terms.value[target.path] ?? []).find(item => item.key === target.key)
  const label = sanitizeTerminalTitle(renameValue.value)
  if (term && label) {
    term.label = label
    term.pinned = true
    save()
  }
  renamingTerm.value = null
}

function cancelRename() {
  renamingTerm.value = null
}

function setRenameInput(element: unknown) {
  renameInput.value = element instanceof HTMLInputElement ? element : null
}

function startGitResize(event: PointerEvent) {
  if (event.button !== 0) return
  event.preventDefault()
  draggingResizer.value = 'git'
  const startX = event.clientX
  const startWidth = gitPaneWidth.value
  const maximum = Math.max(240, Math.min(460, window.innerWidth * 0.46))
  let frame: number | undefined
  let clientX = startX
  const commit = () => {
    frame = undefined
    gitPaneWidth.value = Math.round(clamp(startWidth + clientX - startX, 220, maximum))
  }
  const move = (moveEvent: PointerEvent) => {
    clientX = moveEvent.clientX
    if (frame === undefined) frame = window.requestAnimationFrame(commit)
  }
  const finish = () => {
    if (frame !== undefined) {
      window.cancelAnimationFrame(frame)
      commit()
    }
    draggingResizer.value = ''
    localStorage.setItem(GIT_PANE_WIDTH_KEY, String(gitPaneWidth.value))
    window.removeEventListener('pointermove', move)
    window.removeEventListener('pointerup', finish)
    window.removeEventListener('pointercancel', finish)
    void nextTick().then(fitVisibleTerminals)
  }
  window.addEventListener('pointermove', move)
  window.addEventListener('pointerup', finish)
  window.addEventListener('pointercancel', finish)
}

function startStackResize(event: PointerEvent) {
  if (event.button !== 0 || changesCollapsed.value || historyCollapsed.value) return
  event.preventDefault()
  const stack = (event.currentTarget as HTMLElement).closest('.sc-stack') as HTMLElement | null
  if (!stack) return
  const height = stack.getBoundingClientRect().height
  if (!height) return
  draggingResizer.value = 'stack'
  const startY = event.clientY
  const startRatio = changesRatio.value
  const move = (moveEvent: PointerEvent) => {
    changesRatio.value = Math.round(clamp(startRatio + ((moveEvent.clientY - startY) / height) * 100, 18, 72))
  }
  const finish = () => {
    draggingResizer.value = ''
    localStorage.setItem(CHANGES_RATIO_KEY, String(changesRatio.value))
    window.removeEventListener('pointermove', move)
    window.removeEventListener('pointerup', finish)
    window.removeEventListener('pointercancel', finish)
  }
  window.addEventListener('pointermove', move)
  window.addEventListener('pointerup', finish)
  window.addEventListener('pointercancel', finish)
}

function resetStackRatio() {
  changesCollapsed.value = false
  historyCollapsed.value = false
  changesRatio.value = 45
  localStorage.setItem(CHANGES_RATIO_KEY, '45')
}

function refreshWhenVisible() {
  if (document.hidden) {
    save()
    return
  }
  refreshActive(false)
}

function saveBeforeLeave() {
  save()
}

// 切换终端时保持后台 WebSocket 连接。Codex 等全屏 TUI 依赖持续输出增量，
// 断线后只重放截断的历史无法还原静态区域，输入框会消失。
watch(activePath, async path => {
  closeTermMenu()
  cancelRename()
  activeTerm.value = lastTerms.value[path] ?? (terms.value[path] ?? [])[0]?.key ?? ''
  selection.value = null
  diffData.value = null
  diffError.value = ''
  mainView.value = 'terminal'
  expandedCommits.value = {}
  commitDetails.value = {}
  abortCommitRequests()
  if (path) localStorage.setItem(ACTIVE_PATH_KEY, path)
  else localStorage.removeItem(ACTIVE_PATH_KEY)
  const project = activeGitProject.value
  if (project) void refreshGit(project, false)
  await nextTick()
  const term = selectedTerm.value
  if (term) {
    if (term.status === 'idle') connect(term)
    else fitTerminal(term)
  }
  fitTerminal(selectedSplitTerm.value)
})

watch(activeTerm, async key => {
  if (activePath.value && key) lastTerms.value[activePath.value] = key
  await nextTick()
  const term = selectedTerm.value
  if (term) {
    if (term.status === 'idle') connect(term)
    fitTerminal(term)
  }
  fitTerminal(selectedSplitTerm.value)
})

watch(activeSplitTermKey, async () => {
  await nextTick()
  fitTerminal(selectedTerm.value)
  fitTerminal(selectedSplitTerm.value)
})

watch(hasWallpaper, () => applyTerminalTheme())

watch(mainView, async view => {
  if (view !== 'terminal') return
  await nextTick()
  fitTerminal(selectedTerm.value)
  fitTerminal(selectedSplitTerm.value)
})

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && termMenu.value) {
    closeTermMenu()
    return
  }
  if (!event.altKey || event.ctrlKey || event.metaKey) return
  if (event.key === 'ArrowUp') {
    event.preventDefault()
    navigateChange('prev')
  } else if (event.key === 'ArrowDown') {
    event.preventDefault()
    navigateChange('next')
  } else if (event.key === 'ArrowLeft' && mainView.value === 'diff') {
    event.preventDefault()
    closeDiff()
  }
}

function cleanup() {
  clearInterval(refreshTimer)
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('focus', refreshWhenVisible)
  window.removeEventListener('pagehide', saveBeforeLeave)
  document.removeEventListener('visibilitychange', refreshWhenVisible)
  for (const record of gitRequests.values()) record.controller.abort()
  for (const record of timelineRequests.values()) record.controller.abort()
  abortCommitRequests()
  save()
  wallpaperRevision += 1
  if (wallpaperUrl.value) URL.revokeObjectURL(wallpaperUrl.value)
  for (const list of Object.values(terms.value)) for (const term of list) dispose(term, false)
}

onBeforeUnmount(cleanup)

for (const project of projects.value) void refreshGit(project, false)
if (activePath.value) {
  const restored = terms.value[activePath.value] ?? []
  if (restored.length) activeTerm.value = restored[0]!.key
  else terms.value[activePath.value] = []
}

onMounted(() => {
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('focus', refreshWhenVisible)
  window.addEventListener('pagehide', saveBeforeLeave)
  document.addEventListener('visibilitychange', refreshWhenVisible)
  void restoreWallpaper()
  if (selectedTerm.value) connect(selectedTerm.value)
})

refreshTimer = window.setInterval(() => {
  const project = activeGitProject.value
  if (project && !document.hidden) void refreshGit(project, false)
}, 30_000)
</script>

<template>
  <div v-if="hasWallpaper" class="app-wallpaper" aria-hidden="true">
    <img :src="wallpaperUrl" alt="" draggable="false" />
  </div>
  <main class="app-shell" :class="{ 'wallpaper-mode': hasWallpaper }" :style="glassStyle">
    <header class="topbar"><div class="brand"><span class="brand-mark" aria-hidden="true"><svg :viewBox="BRAND_MARK_VIEWBOX" focusable="false"><g fill="none" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" :r="BRAND_MARK.outerRadius" :stroke="BRAND_MARK_COLORS.amber" stroke-width="1.25" /><polygon :points="BRAND_MARK.starUp" :stroke="BRAND_MARK_COLORS.crimson" stroke-width="1.35" /><polygon :points="BRAND_MARK.starDown" :stroke="BRAND_MARK_COLORS.crimson" stroke-width="1.35" /><circle cx="12" cy="12" :r="BRAND_MARK.coreRadius" :stroke="BRAND_MARK_COLORS.amber" stroke-width="1" /></g></svg></span><span>本机工作台</span></div><div class="project-tabs"><button v-for="p in projects" :key="p.path" class="project-tab" :class="{active:activePath===p.path}" @click="activePath=p.path"><span class="folder-icon">▰</span>{{p.name}}<span class="tab-close" @click.stop="closeProject(p.path)">×</span></button><button class="open-button" @click="openPicker"><b>＋</b> 打开文件夹</button></div><div class="local-state"><i></i>仅本机</div><button class="settings-button" title="设置" @click="openSettings">⚙</button></header>
    <section v-if="activeProject" class="workspace" :class="{hasDiff:mainView==='diff'}" :style="workspaceStyle"><aside class="git-pane">
      <div class="pane-heading">
        <span>源代码管理</span>
        <span class="count">{{ totalChanges }}</span>
        <button title="刷新 Git 状态" @click="refreshActive(true)">↻</button>
      </div>
      <div class="repo-name">
        <span class="branch-icon">⎇</span>
        <span>{{ activeGitProject?.branch || activeProject.name }}</span>
        <small v-if="gitLoading" class="sync-dot"></small>
      </div>
      <div class="sc-stack" :class="{ 'history-collapsed': historyCollapsed }" :style="stackStyle">
        <section class="sc-zone sc-changes-zone" :class="{ collapsed: changesCollapsed }">
          <header class="sc-zone-head">
            <button class="zone-toggle" type="button" :aria-expanded="!changesCollapsed" aria-label="展开或收起更改" @click="changesCollapsed = !changesCollapsed">
              <span class="zone-chevron" :class="{ collapsed: changesCollapsed }">›</span>
            </button>
            <span class="zone-title">更改</span>
            <span class="zone-count">{{ totalChanges }}</span>
            <span class="zone-spacer"></span>
          </header>
          <GitChanges
            :changes="gitFiles"
            :staged="stagedFiles"
            :selected-key="selection?.key ?? ''"
            :loading="gitLoading"
            :error="activeGitProject?.gitError ?? ''"
            :no-repo="!!activeGitProject?.gitNoRepo"
            :project-path="activeProject.path"
            @select="selectWorktreeFile"
            @navigate="navigateChange"
            @refresh="refreshActive(true)"
          />
        </section>
        <div class="sc-splitter" :class="{ dragging: draggingResizer === 'stack' }" title="拖动调整更改与提交图高度，双击恢复默认" @pointerdown="startStackResize" @dblclick="resetStackRatio"></div>
        <section class="sc-zone sc-history-zone" :class="{ collapsed: historyCollapsed }">
          <header class="sc-zone-head">
            <button class="zone-toggle" type="button" :aria-expanded="!historyCollapsed" aria-label="展开或收起提交图" @click="historyCollapsed = !historyCollapsed">
              <span class="zone-chevron" :class="{ collapsed: historyCollapsed }">›</span>
            </button>
            <span class="zone-title">提交图</span>
            <span class="zone-count">{{ timeline.length }}</span>
            <span class="zone-spacer"></span>
            <select class="history-scope-select" :value="historyScope" title="提交图范围" aria-label="提交图范围" @change="onScopeChange">
              <option value="current">当前分支</option>
              <option value="all">所有分支</option>
            </select>
            <button class="zone-action" type="button" title="刷新提交历史" @click="refreshHistory">↻</button>
          </header>
          <GitHistory
            :commits="timeline"
            :loading="activeGitProject?.timelineLoading ?? false"
            :loading-more="activeGitProject?.timelineLoadingMore ?? false"
            :error="historyError"
            :has-more="!!activeGitProject?.timelineHasMore"
            :expanded="expandedCommits"
            :details="commitDetails"
            :selected-key="selection?.key ?? ''"
            @toggle="toggleCommit"
            @select-file="selectCommitFile"
            @load-more="loadMoreHistory"
            @refresh="refreshHistory"
          />
        </section>
      </div>
      <div class="git-resizer" :class="{ dragging: draggingResizer === 'git' }" title="拖动调整源代码管理宽度" @pointerdown="startGitResize"></div>
    </aside>
      <section class="main-pane"><div class="main-tabs"><button class="main-tab" :class="{active:mainView==='terminal'}" @click="mainView='terminal'"><span>›_</span> 终端</button><button v-if="selection" class="main-tab diff-tab" :class="{active:mainView==='diff'}" @click="mainView='diff'"><span>↔</span><span class="main-tab-name" :title="selection.file.path">{{selection.file.path}}</span><i class="tab-x" @click.stop="closeDiff()">×</i></button></div>
        <div class="terminal-pane" v-show="mainView==='terminal'"><div class="terminal-toolbar"><div class="crumb"><span>{{activeProject.name}}</span><span class="slash">/</span><span class="path-text">{{activeProject.path}}</span></div><div class="terminal-actions"><span class="connection" :class="{online:connected}"><i></i>{{connected?'已连接':'未连接'}}</span><button v-if="selectedTerm" class="end-action" @click="endTerm(selectedTerm!)">结束终端</button></div></div><div class="terminal-hosts" :class="{ split: !!activeSplitTermKey }"><div v-for="t in Object.values(terms).flat()" :key="t.key" :ref="el=>t.host=el as HTMLDivElement" class="terminal-host" :class="{ visible: isTermVisible(t), 'primary-pane': activeTerm===t.key }" :style="{ order: activeTerm===t.key ? 0 : 1 }" @focusin="onTerminalFocus(t)" @contextmenu.prevent.stop="openTermMenu($event,t)"></div><div v-if="!currentTerms.length" class="terminal-empty"><span class="prompt">›_</span><h2>从终端开始</h2><p>在 <code>{{activeProject.path}}</code> 中运行 Codex、Git 或其他本机命令。</p><button @click="newTerm">＋ 新建终端</button></div></div><div class="terminal-status"><span><i></i>{{selectedTerm?.status==='connected'?'PTY 已就绪':selectedTerm?.status==='connecting'?'正在连接…':'等待终端'}}</span><span>{{selectedTerm?.label??'无活动终端'}}</span></div></div>
        <DiffPanel v-show="mainView==='diff'" :diff="diffData" :loading="diffLoading" :error="diffError" :title="selection?.commitHash ? selection.file.path : selection?.file.path" :subtitle="selection?.commitHash ? `${selection.commitTitle} · ${selection.commitSubtitle}` : selection?.file.origPath ? `${selection.file.origPath} → ${selection.file.path}` : undefined" @back="closeDiff" @retry="retryDiff" />
      </section>
      <aside class="term-pane"><div class="pane-heading"><span>终端</span><button class="add-term" title="新建终端" @click="newTerm">＋</button></div><div class="term-list"><div v-for="(t,index) in currentTerms" :key="t.key" class="term-item" :class="{selected:activeTerm===t.key, 'split-pane':activeSplitTermKey===t.key}" role="button" tabindex="0" :aria-label="`${t.label}，${terminalStatusText(t.status)}，第 ${index+1} 个终端`" @click="selectTerm(t)" @keydown.enter.prevent="selectTerm(t)" @keydown.space.prevent="selectTerm(t)" @contextmenu.prevent.stop="openTermMenu($event,t)"><span class="terminal-icon">›_</span><span class="term-copy"><input v-if="renamingTerm?.path===t.path && renamingTerm?.key===t.key" :ref="setRenameInput" v-model="renameValue" class="term-rename-input" aria-label="终端名称" @click.stop @contextmenu.stop @keydown.enter.stop.prevent="commitRename" @keydown.esc.stop.prevent="cancelRename" @blur="commitRename" /><template v-else><TermTitle :label="t.label" :max-graphemes="termTitleDisplayLength" /><small>{{terminalStatusText(t.status)}}</small></template></span><i :class="t.status"></i><span class="term-number">{{String(index+1).padStart(2,'0')}}</span></div></div><button class="new-term-row" @click="newTerm"><span>＋</span> 新建终端</button><div class="term-note"><span class="note-dot"></span>每个终端独立运行<br><span class="note-indent">切换项目不会结束进程</span></div></aside>
    </section>
    <section v-else class="no-project"><div class="welcome-mark">⌘</div><h1>先打开一个文件夹</h1><p>选择本机项目目录。终端将在该目录中启动，Git 变更也会显示在工作区。</p><button class="primary" @click="openPicker">打开文件夹</button><div class="home-hint">可浏览 <code>$HOME</code> 及其子目录</div><template v-if="REQUIRE_PAIRING"><label class="home-code-label" for="home-code">服务配对码</label><input id="home-code" v-model="code" class="home-code" type="password" placeholder="粘贴服务启动时显示的配对码"></template></section>
    <div v-if="picker" class="modal-backdrop" @click.self="picker=false"><section class="folder-modal"><header><div><h2>打开文件夹</h2><p>选择一个本机项目目录</p></div><button class="modal-close" @click="picker=false">×</button></header><div v-if="REQUIRE_PAIRING&&!code" class="pairing-row"><label for="pairing-code">服务配对码</label><input id="pairing-code" v-model="code" type="password" placeholder="粘贴 Rust 服务启动时显示的配对码" @change="browse()"></div><div class="folder-path"><span>⌂</span><code>{{folderPath||'$HOME'}}</code><button v-if="folderParent" @click="browse(folderParent)">↑ 上级</button></div><div class="folder-list"><button v-for="f in folders" :key="f.path" class="folder-entry" :class="{selected:folderPath===f.path}" @dblclick="browse(f.path)" @click="folderPath=f.path"><span>▰</span>{{f.name}}<b>›</b></button><div v-if="!folders.length" class="folder-empty">此目录没有可浏览的子文件夹</div></div><p v-if="folderError" class="folder-error">{{folderError}}</p><footer><span>仅限 $HOME 内的目录</span><button class="primary" :disabled="!folderPath" @click="addProject">打开此文件夹</button></footer></section></div>
    <div v-if="settings" class="modal-backdrop" @click.self="settings=false"><section class="folder-modal"><header><div><h2>设置</h2><p>终端显示、毛玻璃与默认文件夹</p></div><button class="modal-close" @click="settings=false">×</button></header><div class="setting-row"><div class="setting-copy"><label for="terminal-title-display-length">终端标题最多显示</label><p id="terminal-title-display-hint">终端列表左侧名称的最大字符数，超出部分隐藏</p></div><div class="setting-number"><input id="terminal-title-display-length" :value="termTitleDisplayLengthDraft" type="number" :min="MIN_TERMINAL_TITLE_DISPLAY_LENGTH" :max="MAX_TERMINAL_TITLE_DISPLAY_LENGTH" step="1" inputmode="numeric" aria-describedby="terminal-title-display-hint" @input="onTermTitleDisplayLengthInput" @blur="commitTermTitleDisplayLength" @keydown.enter.stop.prevent="commitTermTitleDisplayLength" /><span>个字符</span></div></div><div class="setting-row wallpaper-row"><div class="setting-copy"><span class="setting-label">终端壁纸</span><p>选择本机图片后，终端与各侧边栏会变成半透明毛玻璃；图片仅保存在当前浏览器。</p><div class="wallpaper-actions"><button type="button" class="wallpaper-pick" :disabled="wallpaperBusy" @click="openWallpaperPicker">{{ wallpaperBusy ? '处理中…' : hasWallpaper ? '更换壁纸' : '选择壁纸' }}</button><button v-if="hasWallpaper" type="button" class="wallpaper-remove" :disabled="wallpaperBusy" @click="clearWallpaper">移除</button></div><p v-if="wallpaperError" class="wallpaper-error" role="alert">{{ wallpaperError }}</p></div><div class="wallpaper-preview" :class="{ 'has-image': hasWallpaper }" :title="wallpaperName || '未选择壁纸'"><img v-if="hasWallpaper" :src="wallpaperUrl" alt="当前壁纸预览" /><span v-else>未选择</span></div><input ref="wallpaperInput" type="file" :accept="WALLPAPER_ACCEPT" hidden @change="onWallpaperFileChange" /></div><div class="setting-row glass-row"><div class="setting-copy"><label for="wallpaper-transparency">遮罩透明度</label><p id="wallpaper-transparency-hint">越高壁纸越明显，过高可能影响文字可读性</p></div><div class="glass-slider"><input id="wallpaper-transparency" type="range" :min="MIN_GLASS_TRANSPARENCY" :max="MAX_GLASS_TRANSPARENCY" step="1" :value="wallpaperTransparency" aria-describedby="wallpaper-transparency-hint" @input="onGlassTransparencyInput" /><output for="wallpaper-transparency">{{ wallpaperTransparency }}%</output></div></div><div class="setting-row glass-row"><div class="setting-copy"><label for="wallpaper-blur">高斯模糊</label><p id="wallpaper-blur-hint">面板背景的高斯模糊半径，数值越大越朦胧</p></div><div class="glass-slider"><input id="wallpaper-blur" type="range" :min="MIN_GLASS_BLUR" :max="MAX_GLASS_BLUR" step="1" :value="wallpaperBlur" aria-describedby="wallpaper-blur-hint" @input="onGlassBlurInput" /><output for="wallpaper-blur">{{ wallpaperBlur }} px</output></div></div><div class="folder-path"><span>⌂</span><code>{{settingsPath||'$HOME'}}</code><button v-if="settingsParent" @click="browseSettings(settingsParent)">↑ 上级</button></div><div class="folder-list"><button v-for="f in settingsFolders" :key="f.path" class="folder-entry" :class="{selected:settingsPath===f.path}" @dblclick="browseSettings(f.path)" @click="settingsPath=f.path"><span>▰</span>{{f.name}}<b>›</b></button><div v-if="!settingsFolders.length" class="folder-empty">此目录没有可浏览的子文件夹</div></div><p v-if="settingsError" class="folder-error">{{settingsError}}</p><footer><button class="link-button" @click="saveDefaultFolder('')">恢复为 $HOME</button><span class="settings-hint">{{defaultFolder?'当前默认：'+defaultFolder:'未设置，使用 $HOME'}}</span><button class="primary" :disabled="!settingsPath" @click="pickDefaultHere">设为默认文件夹</button></footer></section></div>
    <footer class="app-foot"><span><i></i>本地 PTY · WebSocket</span><span>命令在你的机器上运行</span></footer>
  </main>
  <Teleport to="body">
    <template v-if="termMenu">
      <div class="terminal-context-backdrop" @pointerdown="closeTermMenu" @contextmenu.prevent="closeTermMenu"></div>
      <div class="terminal-context-menu" :style="{ left: `${termMenu.x}px`, top: `${termMenu.y}px` }" role="menu" @contextmenu.prevent>
        <button type="button" role="menuitem" :disabled="!contextTerm?.terminal?.hasSelection()" @click="copyMenuTerm"><span class="menu-icon">⧉</span>复制<span class="menu-shortcut">Ctrl/Cmd+C</span></button>
        <button type="button" role="menuitem" @click="pasteMenuTerm"><span class="menu-icon">⇩</span>粘贴<span class="menu-shortcut">Shift+Insert</span></button>
        <div class="menu-separator"></div>
        <button type="button" role="menuitem" @click="terminateMenuTerm"><span class="menu-icon">×</span>终止终端</button>
        <button type="button" role="menuitem" :disabled="!!splitTermKeys[termMenu.path]" @click="splitMenuTerm"><span class="menu-icon">◫</span>拆分终端</button>
        <button type="button" role="menuitem" :disabled="!splitTermKeys[termMenu.path]" @click="unsplitMenuTerm"><span class="menu-icon">▣</span>取消拆分终端</button>
        <div class="menu-separator"></div>
        <button type="button" role="menuitem" @click="renameMenuTerm"><span class="menu-icon">✎</span>重命名</button>
        <button v-if="contextTerm?.pinned" type="button" role="menuitem" @click="restoreAutomaticTitleMenuTerm"><span class="menu-icon">↺</span>恢复自动标题</button>
      </div>
    </template>
  </Teleport>
</template>
