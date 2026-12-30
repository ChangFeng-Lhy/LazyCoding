<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { FitAddon } from '@xterm/addon-fit'
import { Terminal } from '@xterm/xterm'
import * as QRCode from 'qrcode'
import GitChanges from './components/GitChanges.vue'
import {
  mutationAffectsSelection,
  resolveWorktreeSelection,
  selectionKey,
  worktreeFiles,
  type WorktreeMutation,
} from './gitChangesState'
import { useGitFileActions } from './useGitFileActions'
import GitHistory from './components/GitHistory.vue'
import GitBranchFilter from './components/GitBranchFilter.vue'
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
import { isCtrlVPaste, terminalClipboardAction } from './terminalClipboard'
import {
  normalizePowerShellReadlineRedraw,
  parseWindowsPtyInfo,
  type WindowsPtyInfo,
} from './terminalDataTransform'
import {
  copyText,
  normalizeConnectedDevices,
  normalizeLanAddresses,
  visibleConnectedDevices,
} from './lanAccess'
import { createBurstScheduler, type BurstScheduler } from './burstScheduler'
import { createNotify } from './notify'
import {
  applyAutomaticTerminalTitle,
  applyServerTerminalTitle,
  DEFAULT_TERMINAL_TITLE_DISPLAY_LENGTH,
  MAX_TERMINAL_TITLE_DISPLAY_LENGTH,
  MIN_TERMINAL_TITLE_DISPLAY_LENGTH,
  normalizeTerminalTitleDisplayLength,
  restoreAutomaticTerminalTitle,
  restoreSavedTermTitle,
  sanitizeTerminalTitle,
  type PersistedTermTitle,
} from './terminalTitle'
import { insertionIndexAtY, moveItemToInsertion } from './termOrder'
import { insertionIndexAtX } from './projectTabOrder'
import {
  DEFAULT_TERM_LIST_RATIO,
  MIN_TERM_LIST_RATIO,
  dragEdgeScrollVelocity,
  normalizeTermListRatio,
  termListRatioLimit,
} from './termPaneLayout'
import {
  APP_TERMINAL_FONT_FAMILY,
  DEFAULT_TERMINAL_FONT_SIZE,
  MAX_TERMINAL_FONT_SIZE,
  MIN_TERMINAL_FONT_SIZE,
  normalizeTerminalFontSize,
  terminalListFontSize,
} from './terminalFont'
import type {
  CommitDetail,
  CommitDetailState,
  CommitFile,
  GitFile,
  GitRefs,
  HistoryFilter,
  TimelineCommit,
} from './gitTypes'
import {
  DEFAULT_HISTORY_FILTER,
  historyQueryParams,
  normalizeGitRefs,
  parseHistoryFilters,
  pruneHistoryFilter,
} from './historyFilter'
import {
  fallbackHomeLabel,
  pickerStartPath,
  sanitizeDefaultFolder,
} from './folderPath'
import {
  clearSessionToken,
  currentDeviceKind,
  parseTerminalSize,
  readSessionToken,
  writeSessionToken,
  type TerminalSize,
} from './remoteTerminal'
import {
  applySessionRemoved,
  applySessionSnapshot,
  applySessionUpsert,
  createSessionLifecycleState,
  parseSessionLifecycleMessage,
  sessionLifecycleRecords,
  type SessionLabelSource,
  type SessionLifecycleState,
} from './sessionLifecycle'
import {
  hasLocalSessionPlanChanges,
  planLocalSessionSync,
  type MergeableLocalTerm,
} from './localSessionMerge'
import {
  LEGACY_SHORTCUTS_STORAGE_KEY,
  SHORTCUT_ACTIONS,
  SHORTCUT_SLOTS,
  SHORTCUTS_STORAGE_KEY,
  assignShortcutBinding,
  captureShortcutChord,
  chordDisplayParts,
  clearShortcutBinding,
  countShortcutBindings,
  createDefaultShortcutConfig,
  findShortcutConflict,
  findShortcutMatch,
  formatChord,
  getShortcutActionDefinition,
  parseShortcutConfig,
  replaceShortcutBinding,
  serializeShortcutConfig,
  toAriaKeyshortcuts,
  type KeyChord,
  type ShortcutBindingRef,
  type ShortcutSlotIndex,
  type ShortcutActionId,
} from './shortcuts'
import { adjacentIndex, nextTermKeyAfterRemoval } from './terminalShortcutActions'
import { WorkspaceController } from './workspaceController'
import {
  createInitialWorkspaceState,
  type FocusRegion,
  type WorkspaceDiffSelection,
  type WorkspaceEntities,
  type WorkspaceFocusTarget,
} from './workspaceModel'

type SavedProject = { path: string; name: string; terms?: PersistedTermTitle[] }
type Project = {
  path: string
  name: string
  files: GitFile[]
  staged: GitFile[]
  root: string | null
  branch: string | null
  headHash: string | null
  refs: GitRefs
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
  createRequestId?: string
  serverRevision?: number
  terminal?: Terminal
  fit?: FitAddon
  socket?: WebSocket
  status: 'idle' | 'connecting' | 'connected' | 'ended'
  connectionError?: string
  host?: HTMLDivElement
  observer?: ResizeObserver
  fitScheduler?: BurstScheduler
  pendingOutput?: Uint8Array[]
  sessionSize?: TerminalSize
  reportedSize?: TerminalSize
  windowsPty?: WindowsPtyInfo
  shellDialect?: string
}
type Selection = WorkspaceDiffSelection

type RequestRecord = { seq: number; controller: AbortController }
type RemoteServiceInfo = {
  lanEnabled: boolean
  listenAddress: string
  port: number
  localPort: number
  lanPort: number
  urls: Array<{ interface: string; url: string }>
  firewallCommand?: string
  connectedDevices?: Array<{ kind?: string; label?: string; address?: string }>
  transport: string
  certificateUrl: string
  certificateFingerprint: string
  homePath?: string
  homeLabel?: string
  pin?: string
  caTrustAvailable?: boolean
}
type LocalShellChoice = {
  id: string
  dialect: string
  program: string
  display: string
}
type LocalShellInfo = {
  selected: string | null
  selectionAvailable: boolean
  shells: LocalShellChoice[]
}
type PublicAccessInfo = {
  enabled: boolean
  connected?: boolean
  address: string
  pairingChallenge?: string
  challengeExpiresInSeconds?: number
}
type TermMenu = { x: number; y: number; path: string; key: string }
type RenameTarget = { path: string; key: string }
type TermDrag = { path: string; key: string; from: number; insertion: number }
type ProjectDrag = { path: string; from: number; insertion: number }
type SettingsView = 'settings' | 'lan-connect' | 'shortcuts'
type ShortcutTarget = { actionId: ShortcutActionId; slotIndex: ShortcutSlotIndex }
type ShortcutConflictPrompt = ShortcutTarget & {
  chord: KeyChord
  conflict: ShortcutBindingRef
}
const TOKEN_KEY = 'myserver.session-token'
const PUBLIC_REMOTE_PORT = 3397
const TERMINAL_CONNECTION_FAILURE = '终端连接失败'
const PROJECTS_KEY = 'myserver.projects'
const ACTIVE_PATH_KEY = 'myserver.active-path'
const DEFAULT_PATH_KEY = 'myserver.default-folder'
const GIT_PANE_WIDTH_KEY = 'myserver.git-pane-width'
const TERM_PANE_WIDTH_KEY = 'myserver.term-pane-width'
const TERM_LIST_RATIO_KEY = 'myserver.term-list-ratio'
const CHANGES_RATIO_KEY = 'myserver.changes-ratio'
const HISTORY_FILTER_KEY = 'myserver.history-filters'
const LEGACY_HISTORY_SCOPE_KEY = 'myserver.history-scope'
const TERMINAL_TITLE_DISPLAY_LENGTH_KEY = 'myserver.terminal-title-display-length'
const TERMINAL_FONT_SIZE_KEY = 'myserver.terminal-font-size'
const FLAT_CHANGES_KEY = 'myserver.flat-changes'
const WALLPAPER_TRANSPARENCY_KEY = 'myserver.wallpaper-transparency'
const WALLPAPER_BLUR_KEY = 'myserver.wallpaper-blur'
const TERMINAL_FIT_DELAY_MS = 80
const TERMINAL_TITLE_SAVE_DELAY_MS = 200
const TIMELINE_PAGE_SIZE = 50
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

function readTerminalFontSize() {
  const saved = localStorage.getItem(TERMINAL_FONT_SIZE_KEY)
  return saved === null ? DEFAULT_TERMINAL_FONT_SIZE : normalizeTerminalFontSize(saved)
}

function readTermListRatio() {
  const saved = localStorage.getItem(TERM_LIST_RATIO_KEY)
  return saved === null ? DEFAULT_TERM_LIST_RATIO : normalizeTermListRatio(saved)
}

function readFlatChanges() {
  return localStorage.getItem(FLAT_CHANGES_KEY) === 'true'
}

function readShortcutConfig() {
  const stored = localStorage.getItem(SHORTCUTS_STORAGE_KEY)
  if (stored !== null) return parseShortcutConfig(stored)
  const legacy = localStorage.getItem(LEGACY_SHORTCUTS_STORAGE_KEY)
  if (legacy === null) return parseShortcutConfig(null)
  const migrated = parseShortcutConfig(legacy)
  localStorage.setItem(SHORTCUTS_STORAGE_KEY, serializeShortcutConfig(migrated))
  localStorage.removeItem(LEGACY_SHORTCUTS_STORAGE_KEY)
  return migrated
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

function readDefaultFolder() {
  return sanitizeDefaultFolder(localStorage.getItem(DEFAULT_PATH_KEY))
}

function readHistoryFilters(paths: string[]): Record<string, HistoryFilter> {
  const raw = localStorage.getItem(HISTORY_FILTER_KEY)
  const stored = parseHistoryFilters(raw)
  const legacyAll = raw === null && localStorage.getItem(LEGACY_HISTORY_SCOPE_KEY) === 'all'
  const result: Record<string, HistoryFilter> = {}
  for (const path of paths) {
    const fallback: HistoryFilter = {
      ...DEFAULT_HISTORY_FILTER,
      refs: [],
      mode: legacyAll ? 'all' : 'current',
    }
    result[path] = stored[path] ?? fallback
  }
  if (raw === null && legacyAll) localStorage.removeItem(LEGACY_HISTORY_SCOPE_KEY)
  return result
}

function createProject(path: string, name: string): Project {
  return {
    path,
    name,
    files: [],
    staged: [],
    root: null,
    branch: null,
    headHash: null,
    refs: { local: [], remote: [], tags: [] },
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
const clientDeviceKind = currentDeviceKind()
const authToken = ref(readSessionToken(sessionStorage))
const sessionReady = ref(false)
const sessionError = ref('')
const localSessionConnecting = ref(false)
const { current: toast, notify, dispose: disposeNotify } = createNotify()
const remoteServiceInfo = ref<RemoteServiceInfo | null>(null)
const caTrustBusy = ref(false)
const caTrustMessage = ref('')
const localShellInfo = ref<LocalShellInfo | null>(null)
const shellChanging = ref(false)
const shellError = ref('')
const publicAccessInfo = ref<PublicAccessInfo | null>(null)
let publicAccessReadId = 0
const lanSwitching = ref(false)
const lanError = ref('')
const publicAddressDraft = ref('')
const publicConfigDirty = ref(false)
const publicSwitching = ref(false)
const publicAccessError = ref('')
const selectedRemoteUrl = ref('')
const remoteQrDataUrl = ref('')
const remoteQrError = ref('')
const remoteCopyState = ref<'idle' | 'copied' | 'failed'>('idle')
const firewallCopyState = ref<'idle' | 'copied' | 'failed'>('idle')
const settingsButton = ref<HTMLButtonElement | null>(null)
const settingsModal = ref<HTMLElement | null>(null)
const diffPanel = ref<InstanceType<typeof DiffPanel> | null>(null)
const settingsBackButton = ref<HTMLButtonElement | null>(null)
const showQrButton = ref<HTMLButtonElement | null>(null)
const shortcutManagerButton = ref<HTMLButtonElement | null>(null)
const shortcutConfig = ref(readShortcutConfig())
const recordingShortcut = ref<ShortcutTarget | null>(null)
const shortcutConflictPrompt = ref<ShortcutConflictPrompt | null>(null)
const shortcutMessage = ref('')
const shortcutMessageError = ref(false)
const shortcutResetConfirming = ref(false)
const defaultFolder = ref(readDefaultFolder())
const manualPathDraft = ref('')
const manualPathBusy = ref(false)
const projects = ref<Project[]>(savedProjects.map(project => createProject(project.path, project.name)))
const projectTabsElement = ref<HTMLDivElement | null>(null)
const historyFilters = ref<Record<string, HistoryFilter>>(readHistoryFilters(savedProjects.map(project => project.path)))
const emptyRefs: GitRefs = { local: [], remote: [], tags: [] }
const savedActivePath = localStorage.getItem(ACTIVE_PATH_KEY) ?? ''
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
      createRequestId: term.createRequestId ?? (term.id === undefined ? termKey() : undefined),
      serverRevision: term.serverRevision,
      status: 'idle' as const,
    }
  }),
])))
const workspaceFocusElements = new Map<string, HTMLElement>()
const workspace = new WorkspaceController(
  createInitialWorkspaceState({
    projectIds: projects.value.map(project => project.path),
    terminalIdsByProject: Object.fromEntries(projects.value.map(project => [
      project.path,
      (terms.value[project.path] ?? []).map(term => term.key),
    ])),
    savedProjectId: savedActivePath,
  }),
  workspaceEntities,
  {
    focusTarget: target => focusWorkspaceTarget(target),
    connectTerminal: (path, key) => {
      const term = (terms.value[path] ?? []).find(item => item.key === key)
      if (term) connect(term)
    },
    fitTerminal: (path, key) => {
      fitTerminal((terms.value[path] ?? []).find(item => item.key === key))
    },
    revealProject: path => revealProjectTab(path),
    revealTerminal: (_path, key) => revealTermItem(key),
  },
)
const activePath = computed(() => workspace.state.value.currentProjectId)
const activeTerm = computed(() => {
  const path = activePath.value
  const list = terms.value[path] ?? []
  const stored = workspace.state.value.currentTerminalByProject[path] ?? ''
  return list.some(term => term.key === stored) ? stored : list[0]?.key ?? ''
})
const mainView = computed(() => workspace.state.value.currentView)
const selection = computed(() => workspace.state.value.diffSelection)
const settings = computed(() => {
  const kind = workspace.state.value.overlay?.kind
  return kind === 'settings' || kind === 'lan-connect' || kind === 'shortcuts'
})
const settingsView = computed<SettingsView>(() => {
  const kind = workspace.state.value.overlay?.kind
  if (kind === 'lan-connect') return 'lan-connect'
  if (kind === 'shortcuts') return 'shortcuts'
  return 'settings'
})
const splitTermKeys = ref<Record<string, string>>({})
const termMenu = ref<TermMenu | null>(null)
const renamingTerm = ref<RenameTarget | null>(null)
const renameValue = ref('')
const projectDrag = ref<ProjectDrag | null>(null)
const projectOrderAnnouncement = ref('')
const termDrag = ref<TermDrag | null>(null)
const termOrderAnnouncement = ref('')
const renameInput = ref<HTMLInputElement | null>(null)
const folderBusy = ref(false)
const folderError = ref('')
const flatChanges = ref(readFlatChanges())
const wallpaperUrl = ref('')
const wallpaperName = ref('')
const wallpaperError = ref('')
const wallpaperBusy = ref(false)
const wallpaperInput = ref<HTMLInputElement | null>(null)
const wallpaperTransparency = ref(readGlassTransparency())
const wallpaperBlur = ref(readGlassBlur())
const termTitleDisplayLength = ref(readTerminalTitleDisplayLength())
const termTitleDisplayLengthDraft = ref(String(termTitleDisplayLength.value))
const terminalFontSize = ref(readTerminalFontSize())
const terminalFontSizeDraft = ref(String(terminalFontSize.value))

const diffData = ref<DiffPayload | null>(null)
const diffLoading = ref(false)
const diffError = ref('')
const expandedCommits = ref<Record<string, boolean>>({})
const commitDetails = ref<Record<string, CommitDetailState>>({})

const savedWidth = Number(localStorage.getItem(GIT_PANE_WIDTH_KEY) ?? 280)
const gitPaneWidth = ref(clamp(Number.isFinite(savedWidth) ? savedWidth : 280, 220, 420))
const savedTermPaneWidth = Number(localStorage.getItem(TERM_PANE_WIDTH_KEY) ?? 220)
const termPaneWidth = ref(clamp(Number.isFinite(savedTermPaneWidth) ? savedTermPaneWidth : 220, 160, 420))
const savedRatio = Number(localStorage.getItem(CHANGES_RATIO_KEY) ?? 45)
const changesRatio = ref(clamp(Number.isFinite(savedRatio) ? savedRatio : 45, 18, 72))
const changesCollapsed = ref(false)
const historyCollapsed = ref(false)
const draggingResizer = ref<'' | 'git' | 'term' | 'term-stack' | 'stack'>('')
const termListElement = ref<HTMLDivElement | null>(null)
const termListRatio = ref(readTermListRatio())

let refreshTimer: number | undefined
let headProbeTimer: number | undefined
let heartbeatTimer: number | undefined
let headProbeInFlight = false
let wallpaperRevision = 0
let diffRequest = 0
let requestCounter = 0
let projectDragScrollFrame: number | undefined
let projectDragPointerX = 0
let termDragScrollFrame: number | undefined
let termDragPointerY = 0
let projectSyncTimer: number | undefined
type SessionNameSyncState = {
  desired: string
  desiredSource: SessionLabelSource
  lastSent: string
  lastSentSource: SessionLabelSource | ''
  inFlight: boolean
  retry: number
  timer?: number
}
const SESSION_NAME_RETRY_DELAYS = [300, 1000, 3000]
const sessionNameSyncStates = new Map<number, SessionNameSyncState>()
let localSessionLifecycle: SessionLifecycleState = createSessionLifecycleState()
let localSessionCollectionReady = false
let localSessionEventsSocket: WebSocket | undefined
let localSessionEventsReconnectTimer: number | undefined
let localSessionEventsReconnectAttempt = 0
let localSessionResyncTimer: number | undefined
let localSessionResyncPending = false
let localSessionResyncFallbackTimer: number | undefined
let localSessionReacquiring = false
let settingsPollTimer: number | undefined
let remoteUrlCopiedTimer: number | undefined
let firewallCommandCopiedTimer: number | undefined
let shortcutResetTimer: number | undefined
const endingTermKeys = new Set<string>()
const gitRequests = new Map<string, RequestRecord>()
const timelineRequests = new Map<string, RequestRecord>()
const commitRequests = new Map<string, RequestRecord>()

const shortcutGroups = [
  { id: 'terminal', label: '终端', actions: SHORTCUT_ACTIONS.filter(action => action.group === 'terminal') },
  { id: 'project', label: '项目', actions: SHORTCUT_ACTIONS.filter(action => action.group === 'project') },
  { id: 'workspace', label: '工作区', actions: SHORTCUT_ACTIONS.filter(action => action.group === 'workspace') },
] as const

const hasWallpaper = computed(() => !!wallpaperUrl.value)
const shortcutBindingCount = computed(() => countShortcutBindings(shortcutConfig.value))
const terminalSwitchAriaShortcuts = computed(() => toAriaKeyshortcuts([
  ...shortcutConfig.value.actions['terminal.previous'],
  ...shortcutConfig.value.actions['terminal.next'],
]))
const projectSwitchAriaShortcuts = computed(() => toAriaKeyshortcuts([
  ...shortcutConfig.value.actions['project.previous'],
  ...shortcutConfig.value.actions['project.next'],
]))
const focusNavigationAriaShortcuts = computed(() => toAriaKeyshortcuts([
  ...shortcutConfig.value.actions['focus.next'],
  ...shortcutConfig.value.actions['focus.previous'],
]))
const projectTabAriaShortcuts = computed(() => [
  projectSwitchAriaShortcuts.value,
  focusNavigationAriaShortcuts.value,
].filter(Boolean).join(' '))
const terminalItemAriaShortcuts = computed(() => [
  terminalSwitchAriaShortcuts.value,
  focusNavigationAriaShortcuts.value,
].filter(Boolean).join(' '))
const glassStyle = computed(() => glassVariables(wallpaperTransparency.value, wallpaperBlur.value))
const terminalFontStyle = computed(() => ({
  '--terminal-list-font-size': `${terminalListFontSize(terminalFontSize.value)}px`,
}))
const activeProject = computed(() => projects.value.find(project => project.path === activePath.value))
const activeGitProject = computed(() => activeProject.value)
const {
  busy: gitActionBusy,
  busyPath: gitActionPath,
  feedback: gitActionFeedback,
  run: runGitAction,
  runBatch: runGitBatchAction,
} = useGitFileActions({
  path: () => activeGitProject.value?.path,
  token: () => authToken.value,
  async refresh(path, mutation) {
    const project = projects.value.find(project => project.path === path)
    if (project) await refreshGit(project, false, { mutation })
  },
  onUnauthorized: () => { void reacquireLocalSessionAccess() },
})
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
const historyFilter = computed<HistoryFilter>(() => (
  historyFilters.value[activePath.value] ?? DEFAULT_HISTORY_FILTER
))
const historyError = computed(() => {
  const project = activeGitProject.value
  if (!project) return ''
  if (project.timelineError) return project.timelineError
  if (project.gitNoRepo) return '当前文件夹不是 Git 仓库'
  if (project.gitError) return 'Git 仓库读取失败，暂时无法加载提交历史'
  return ''
})
const homeLabel = computed(() => (
  remoteServiceInfo.value?.homeLabel || fallbackHomeLabel(navigator.userAgent)
))
const defaultFolderLabel = computed(() => (
  defaultFolder.value || remoteServiceInfo.value?.homePath || homeLabel.value
))
const workspaceStyle = computed(() => ({
  '--git-pane-width': `${gitPaneWidth.value}px`,
  '--term-pane-width': `${termPaneWidth.value}px`,
}))
const stackStyle = computed(() => ({ '--changes-ratio': `${changesRatio.value}%` }))
const termStackStyle = computed(() => ({ '--term-list-ratio': `${termListRatio.value}%` }))
const lanUsesHttps = computed(() => remoteServiceInfo.value?.transport.startsWith('HTTPS') ?? false)
const lanProtocol = computed(() => lanUsesHttps.value ? 'HTTPS' : 'HTTP')
const remoteAddresses = computed(() => normalizeLanAddresses(remoteServiceInfo.value?.urls))
const activeRemoteAddress = computed(() => (
  remoteAddresses.value.find(address => address.url === selectedRemoteUrl.value)
  ?? remoteAddresses.value[0]
  ?? null
))
const connectedLanDevices = computed(() => normalizeConnectedDevices(remoteServiceInfo.value?.connectedDevices))
const visibleLanDevices = computed(() => visibleConnectedDevices(connectedLanDevices.value, 3))
function isIpv4Literal(value: string) {
  const parts = value.split('.')
  return parts.length === 4
    && parts.every(part => /^\d{1,3}$/.test(part) && Number(part) <= 255)
}
const publicRemoteOrigin = computed(() => {
  const address = publicAccessInfo.value?.address?.trim()
  if (!address) return ''
  return isIpv4Literal(address)
    ? `https://${address}:${PUBLIC_REMOTE_PORT}`
    : `https://${address}`
})

function authHeaders(token = authToken.value, json = false) {
  const headers: Record<string, string> = { Authorization: `Bearer ${token}` }
  if (json) headers['Content-Type'] = 'application/json'
  return headers
}

function api(path: string, signal?: AbortSignal) {
  return fetch(path, { headers: authHeaders(), signal })
}

async function verifySessionToken(value: string) {
  try {
    const response = await fetch('/api/remote/settings', {
      headers: authHeaders(value),
      cache: 'no-store',
    })
    if (!response.ok) return false
    remoteServiceInfo.value = await response.json() as RemoteServiceInfo
    return true
  } catch {
    return false
  }
}

async function initializeSession() {
  if (localSessionConnecting.value) return
  localSessionConnecting.value = true
  try {
    if (authToken.value && await verifySessionToken(authToken.value)) {
      sessionReady.value = true
    } else {
      authToken.value = ''
      clearSessionToken(sessionStorage)
      try {
        const response = await fetch('/api/local/session', {
          method: 'POST',
          cache: 'no-store',
        })
        if (response.status === 403) {
          sessionError.value = ''
          window.location.replace('/remote')
          return
        }
        if (!response.ok) throw new Error(await apiErrorText(response))
        const body = await response.json().catch(() => null) as { token?: string } | null
        if (typeof body?.token !== 'string') throw new Error('本机服务未返回会话令牌')
        authToken.value = body.token
        writeSessionToken(sessionStorage, body.token)
        sessionReady.value = true
      } catch (error) {
        const reason = error instanceof Error && error.message
          ? error.message
          : '请检查本机服务状态。'
        sessionError.value = `无法连接本机服务：${reason}`
        return
      }
    }

    sessionError.value = ''
    save()
    for (const list of Object.values(terms.value)) {
      for (const term of list) {
        if (term.id !== undefined) {
          syncSessionName(term.id, term.label, term.pinned ? 'manual' : 'auto', 0)
        }
      }
    }
    openLocalSessionEventsSocket()
    void refreshLocalSessionSnapshot()
    void loadRemoteServiceInfo()
    for (const project of projects.value) void refreshGit(project, false)
    if (selectedTerm.value) connect(selectedTerm.value)
  } finally {
    localSessionConnecting.value = false
  }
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
      createRequestId: term.createRequestId,
      serverRevision: term.serverRevision,
      fallbackLabel: term.fallbackLabel,
      autoLabel: term.autoLabel,
      pinned: term.pinned,
    })),
  }))))
  if (activePath.value) localStorage.setItem(ACTIVE_PATH_KEY, activePath.value)
  else localStorage.removeItem(ACTIVE_PATH_KEY)
  scheduleProjectSync()
}

function syncOpenProjects() {
  if (!sessionReady.value || !authToken.value) return
  void fetch('/api/local/projects', {
    method: 'POST',
    headers: authHeaders(authToken.value, true),
    body: JSON.stringify({
      projects: projects.value.map(project => ({ path: project.path })),
      activePath: activePath.value || undefined,
    }),
  }).catch(() => {
    // 项目同步失败不影响本机工作台；远程刷新时会再取一次当前项目列表。
  })
}

function scheduleProjectSync() {
  window.clearTimeout(projectSyncTimer)
  projectSyncTimer = window.setTimeout(() => {
    projectSyncTimer = undefined
    syncOpenProjects()
  }, 180)
}

function cancelSessionNameSync(sessionId: number) {
  const state = sessionNameSyncStates.get(sessionId)
  if (!state) return
  if (state.timer !== undefined) window.clearTimeout(state.timer)
  sessionNameSyncStates.delete(sessionId)
}

function scheduleSessionNameSync(sessionId: number, state: SessionNameSyncState, delay: number) {
  if (state.timer !== undefined) window.clearTimeout(state.timer)
  state.timer = window.setTimeout(() => {
    state.timer = undefined
    void flushSessionNameSync(sessionId)
  }, delay)
}

async function flushSessionNameSync(sessionId: number) {
  const state = sessionNameSyncStates.get(sessionId)
  if (!state
    || state.inFlight
    || (state.lastSent === state.desired && state.lastSentSource === state.desiredSource)) return
  if (!sessionReady.value || !authToken.value) {
    scheduleSessionNameSync(sessionId, state, SESSION_NAME_RETRY_DELAYS[0]!)
    return
  }
  const label = state.desired
  const labelSource = state.desiredSource
  state.inFlight = true
  try {
    const response = await fetch('/api/local/sessions/name', {
      method: 'POST',
      headers: authHeaders(authToken.value, true),
      body: JSON.stringify({ sessionId, label, labelSource }),
    })
    if (response.status === 404) {
      cancelSessionNameSync(sessionId)
      return
    }
    if (!response.ok) throw new Error(`HTTP ${response.status}`)
    const body = await response.json().catch(() => null) as { revision?: unknown } | null
    const responseRevision = body?.revision
    if (typeof responseRevision === 'number' && Number.isSafeInteger(responseRevision)) {
      for (const list of Object.values(terms.value)) {
        const term = list.find(item => item.id === sessionId)
        if (!term) continue
        const nextRevision = Math.max(term.serverRevision ?? 0, responseRevision)
        if (nextRevision !== term.serverRevision) {
          term.serverRevision = nextRevision
          saveSoon()
        }
        break
      }
    }
    state.lastSent = label
    state.lastSentSource = labelSource
    state.retry = 0
  } catch {
    if (sessionNameSyncStates.get(sessionId) !== state) return
    const retryIndex = Math.min(state.retry, SESSION_NAME_RETRY_DELAYS.length - 1)
    state.retry += 1
    scheduleSessionNameSync(sessionId, state, SESSION_NAME_RETRY_DELAYS[retryIndex]!)
  } finally {
    state.inFlight = false
    if (sessionNameSyncStates.get(sessionId) === state
      && (state.lastSent !== state.desired || state.lastSentSource !== state.desiredSource)
      && state.timer === undefined) {
      scheduleSessionNameSync(sessionId, state, 0)
    }
  }
}

function syncSessionName(
  sessionId: number,
  label: string,
  source: SessionLabelSource,
  delay = 180,
  force = false,
) {
  const normalized = sanitizeTerminalTitle(label)
  if (!sessionId || !normalized) {
    cancelSessionNameSync(sessionId)
    return
  }
  let state = sessionNameSyncStates.get(sessionId)
  if (!state) {
    state = {
      desired: normalized,
      desiredSource: source,
      lastSent: '',
      lastSentSource: '',
      inFlight: false,
      retry: 0,
    }
    sessionNameSyncStates.set(sessionId, state)
  }
  state.desired = normalized
  state.desiredSource = source
  if (state.inFlight
    || (!force && state.lastSent === normalized && state.lastSentSource === source)) return
  scheduleSessionNameSync(sessionId, state, delay)
}

function pendingSessionNameSync(sessionId: number) {
  const state = sessionNameSyncStates.get(sessionId)
  if (!state) return undefined
  if (!state.inFlight
    && state.timer === undefined
    && state.lastSent === state.desired
    && state.lastSentSource === state.desiredSource) return undefined
  return { pendingLabel: state.desired }
}

function reconcileLocalSessionTerms() {
  if (!localSessionCollectionReady) return
  const mergeableTerms: Record<string, MergeableLocalTerm[]> = Object.fromEntries(
    Object.entries(terms.value).map(([path, list]) => [
      path,
      list.map(term => ({
        key: term.key,
        path: term.path,
        label: term.label,
        ...(term.id !== undefined ? { id: term.id } : {}),
        ...(term.createRequestId ? { createRequestId: term.createRequestId } : {}),
        ...(term.serverRevision !== undefined ? { serverRevision: term.serverRevision } : {}),
        pinned: term.pinned,
        autoLabel: term.autoLabel,
        ...(term.id !== undefined ? pendingSessionNameSync(term.id) ?? {} : {}),
      })),
    ]),
  )
  const plan = planLocalSessionSync(
    mergeableTerms,
    projects.value.map(project => project.path),
    sessionLifecycleRecords(localSessionLifecycle),
    localSessionCollectionReady,
    localSessionLifecycle.revision,
  )
  if (!hasLocalSessionPlanChanges(plan)) return

  let changed = false
  for (const removal of plan.removals) {
    const term = (terms.value[removal.path] ?? []).find(item => item.key === removal.key)
    if (!term) continue
    removeTerm(term, false)
    changed = true
  }
  for (const bind of plan.binds) {
    const term = (terms.value[bind.path] ?? []).find(item => item.key === bind.key)
    if (!term || term.id === bind.sessionId) continue
    term.id = bind.sessionId
    if (bind.createRequestId) term.createRequestId = bind.createRequestId
    if (bind.revision !== undefined) term.serverRevision = bind.revision
    changed = true
  }
  for (const revision of plan.revisions) {
    const term = (terms.value[revision.path] ?? []).find(item => item.key === revision.key)
    if (!term || (term.serverRevision !== undefined && revision.revision <= term.serverRevision)) continue
    term.serverRevision = revision.revision
    changed = true
  }
  for (const update of plan.updates) {
    const term = (terms.value[update.path] ?? []).find(item => item.key === update.key)
    if (!term) continue
    if (update.revision !== undefined
      && (term.serverRevision === undefined || update.revision > term.serverRevision)) {
      term.serverRevision = update.revision
      changed = true
    }
    const transition = applyServerTerminalTitle(term, update)
    if (transition.changed) {
      Object.assign(term, transition.state)
      changed = true
    }
    if (transition.syncManual && term.id !== undefined) {
      syncSessionName(term.id, term.label, 'manual', 0, true)
    }
  }
  for (const addition of plan.additions) {
    const list = terms.value[addition.path] ??= []
    const session = addition.session
    list.push({
      key: addition.key,
      label: session.label,
      fallbackLabel: session.label,
      autoLabel: '',
      pinned: session.labelSource === 'manual',
      path: addition.path,
      id: session.id,
      createRequestId: session.createRequestId,
      serverRevision: session.revision,
      status: 'idle',
    })
    changed = true
  }
  if (changed) saveSoon()
}

function clearLocalSessionResyncFallback() {
  if (localSessionResyncFallbackTimer !== undefined) {
    window.clearTimeout(localSessionResyncFallbackTimer)
    localSessionResyncFallbackTimer = undefined
  }
}

function requestLocalSessionResync() {
  if (!sessionReady.value || !authToken.value || localSessionResyncPending) return
  localSessionResyncPending = true
  if (localSessionEventsSocket?.readyState === WebSocket.OPEN) {
    localSessionEventsSocket.send(JSON.stringify({ type: 'resync' }))
  } else {
    void refreshLocalSessionSnapshot()
  }
  clearLocalSessionResyncFallback()
  localSessionResyncFallbackTimer = window.setTimeout(() => {
    localSessionResyncFallbackTimer = undefined
    if (!localSessionResyncPending) return
    localSessionResyncPending = false
    void refreshLocalSessionSnapshot()
  }, 1500)
}

function applyLocalSessionLifecycleMessage(message: ReturnType<typeof parseSessionLifecycleMessage>) {
  if (!message) return
  let result
  if (message.type === 'session_snapshot') {
    result = applySessionSnapshot(localSessionLifecycle, message)
    localSessionCollectionReady = true
    localSessionResyncPending = false
    clearLocalSessionResyncFallback()
  } else if (message.type === 'session_upsert') {
    result = applySessionUpsert(localSessionLifecycle, message)
  } else {
    result = applySessionRemoved(localSessionLifecycle, message)
  }
  localSessionLifecycle = result.state
  reconcileLocalSessionTerms()
  if (result.needsResync) requestLocalSessionResync()
}

async function refreshLocalSessionSnapshot() {
  if (!sessionReady.value || !authToken.value) return false
  try {
    const response = await fetch('/api/remote/sessions', {
      headers: authHeaders(authToken.value),
      cache: 'no-store',
    })
    if (response.status === 401) {
      if (!localSessionReacquiring) {
        localSessionReacquiring = true
        closeLocalSessionEventsSocket()
        sessionReady.value = false
        authToken.value = ''
        clearSessionToken(sessionStorage)
        try { await initializeSession() } finally { localSessionReacquiring = false }
      }
      return false
    }
    if (!response.ok) return false
    const body = await response.json() as {
      epoch?: unknown
      revision?: unknown
      sessions?: unknown
    }
    const message = parseSessionLifecycleMessage({
      type: 'session_snapshot',
      epoch: body.epoch,
      revision: body.revision,
      sessions: Array.isArray(body.sessions) ? body.sessions : [],
    })
    if (!message || message.type !== 'session_snapshot') return false
    localSessionCollectionReady = true
    localSessionResyncPending = false
    clearLocalSessionResyncFallback()
    localSessionLifecycle = applySessionSnapshot(localSessionLifecycle, message).state
    reconcileLocalSessionTerms()
    return true
  } catch {
    localSessionResyncPending = false
    return false
  }
}

function closeLocalSessionEventsSocket() {
  if (localSessionEventsReconnectTimer !== undefined) {
    window.clearTimeout(localSessionEventsReconnectTimer)
    localSessionEventsReconnectTimer = undefined
  }
  const previous = localSessionEventsSocket
  localSessionEventsSocket = undefined
  if (previous && previous.readyState < WebSocket.CLOSING) previous.close()
}

function scheduleLocalSessionEventsReconnect() {
  if (localSessionEventsReconnectTimer !== undefined
    || !sessionReady.value
    || !authToken.value) return
  const delay = Math.min(5000, 250 * (2 ** Math.min(localSessionEventsReconnectAttempt, 4)))
  localSessionEventsReconnectAttempt += 1
  localSessionEventsReconnectTimer = window.setTimeout(() => {
    localSessionEventsReconnectTimer = undefined
    openLocalSessionEventsSocket()
  }, delay)
}

async function reacquireLocalSessionAccess() {
  if (localSessionReacquiring) return
  localSessionReacquiring = true
  closeLocalSessionEventsSocket()
  sessionReady.value = false
  authToken.value = ''
  clearSessionToken(sessionStorage)
  try {
    await initializeSession()
  } finally {
    localSessionReacquiring = false
  }
}

function openLocalSessionEventsSocket() {
  if (!sessionReady.value || !authToken.value) return
  if (localSessionEventsSocket
    && (localSessionEventsSocket.readyState === WebSocket.CONNECTING
      || localSessionEventsSocket.readyState === WebSocket.OPEN)) return

  const activeSocket = new WebSocket(
    `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws/events`,
  )
  localSessionEventsSocket = activeSocket
  activeSocket.onopen = () => {
    if (localSessionEventsSocket !== activeSocket) return
    activeSocket.send(JSON.stringify({
      type: 'auth',
      token: authToken.value,
      deviceKind: clientDeviceKind,
    }))
  }
  activeSocket.onmessage = event => {
    if (localSessionEventsSocket !== activeSocket || typeof event.data !== 'string') return
    let incoming: unknown
    try {
      incoming = JSON.parse(event.data)
    } catch {
      return
    }
    if (!incoming || typeof incoming !== 'object') return
    const record = incoming as Record<string, unknown>
    if (record.type === 'ready') {
      localSessionEventsReconnectAttempt = 0
      return
    }
    if (record.type === 'heartbeat') return
    if (record.type === 'auth_failed') {
      void reacquireLocalSessionAccess()
      return
    }
    if (record.type === 'session_sync_required') {
      requestLocalSessionResync()
      return
    }
    const message = parseSessionLifecycleMessage(incoming)
    if (message) applyLocalSessionLifecycleMessage(message)
  }
  activeSocket.onerror = () => {
    if (localSessionEventsSocket === activeSocket) activeSocket.close()
  }
  activeSocket.onclose = () => {
    if (localSessionEventsSocket !== activeSocket) return
    localSessionEventsSocket = undefined
    scheduleLocalSessionEventsReconnect()
  }
}

function resumeLocalSessionSync() {
  if (!sessionReady.value || !authToken.value || document.hidden) return
  if (localSessionEventsSocket?.readyState === WebSocket.OPEN) {
    requestLocalSessionResync()
    return
  }
  if (localSessionEventsReconnectTimer !== undefined) {
    window.clearTimeout(localSessionEventsReconnectTimer)
    localSessionEventsReconnectTimer = undefined
  }
  localSessionEventsReconnectAttempt = 0
  openLocalSessionEventsSocket()
}

function save() {
  saveScheduler.cancel()
  persist()
}

function saveSoon() {
  saveScheduler.schedule(persist)
}

function persistHistoryFilters() {
  localStorage.setItem(HISTORY_FILTER_KEY, JSON.stringify(historyFilters.value))
}

function ensureHistoryFilter(path: string) {
  if (!path || historyFilters.value[path]) return
  historyFilters.value = {
    ...historyFilters.value,
    [path]: { ...DEFAULT_HISTORY_FILTER, refs: [] },
  }
  persistHistoryFilters()
}

function filterFor(project: Project): HistoryFilter {
  return historyFilters.value[project.path] ?? DEFAULT_HISTORY_FILTER
}

function sameFilter(left: HistoryFilter, right: HistoryFilter) {
  return left.mode === right.mode
    && left.firstParent === right.firstParent
    && left.refs.length === right.refs.length
    && left.refs.every((ref, index) => ref === right.refs[index])
}

function setHistoryFilter(value: HistoryFilter) {
  const path = activePath.value
  if (!path) return
  const current = historyFilters.value[path] ?? DEFAULT_HISTORY_FILTER
  if (sameFilter(current, value)) return
  historyFilters.value = { ...historyFilters.value, [path]: value }
  persistHistoryFilters()
  const project = activeGitProject.value
  if (!project) return
  project.timeline = []
  project.timelineLoaded = false
  project.timelineHasMore = false
  project.timelineError = ''
  expandedCommits.value = {}
  commitDetails.value = {}
  abortCommitRequests()
  void refreshTimeline(project, false, false)
}

const historyEmptyHint = computed(() => {
  const filter = historyFilter.value
  if (filter.mode === 'custom' && !filter.refs.length) return '请选择至少一个分支或 tag'
  if (filter.mode === 'all') return '所有分支都没有可显示的历史'
  return ''
})

async function refreshGit(project: Project, showLoading = false, actionRefresh?: { mutation?: WorktreeMutation }) {
  if (!actionRefresh && gitActionPath.value === project.path) return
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
    const previousHead = project.headHash
    project.files = Array.isArray(data.changes) ? data.changes as GitFile[] : []
    project.staged = Array.isArray(data.staged) ? data.staged as GitFile[] : []
    project.root = typeof data.root === 'string' ? data.root : null
    project.branch = typeof data.branch === 'string' ? data.branch : null
    project.headHash = typeof data.headHash === 'string' ? data.headHash : null
    project.refs = normalizeGitRefs(data.refs)
    project.hasHead = !!data.hasHead
    project.gitNoRepo = data.isRepo === false
    project.gitError = ''
    project.gitFetchedAt = Date.now()
    project.gitLoaded = true
    ensureHistoryFilter(project.path)

    const hasListedRefs = project.refs.local.length > 0
      || project.refs.remote.length > 0
      || project.refs.tags.length > 0
    if (!project.gitNoRepo && hasListedRefs) {
      // 引用列表为空也可能是一次临时读取失败，此时先不删除用户选择；
      // 真正失效的引用会在时间线响应里通过 ignoredRefs 清理。
      const filter = filterFor(project)
      const pruned = pruneHistoryFilter(filter, project.refs)
      if (!sameFilter(filter, pruned)) {
        historyFilters.value = { ...historyFilters.value, [project.path]: pruned }
        persistHistoryFilters()
        if (activePath.value === project.path) {
          project.timeline = []
          project.timelineLoaded = false
          project.timelineHasMore = false
          expandedCommits.value = {}
          commitDetails.value = {}
          abortCommitRequests()
        }
      }
    }

    if (previousBranch && previousBranch !== project.branch) {
      project.timeline = []
      project.timelineLoaded = false
      expandedCommits.value = {}
      commitDetails.value = {}
      abortCommitRequests()
    }

    if (activePath.value === project.path) {
      const headChanged = previousHead !== project.headHash
      void refreshTimeline(project, false, project.timelineLoaded && !headChanged)
      await reconcileSelection(actionRefresh?.mutation)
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
    const filter = filterFor(project)
    const params = historyQueryParams(filter, skip, TIMELINE_PAGE_SIZE)
    params.set('path', project.path)

    const response = await api(`/api/timeline?${params.toString()}`, controller.signal)
    if (seq !== timelineRequests.get(project.path)?.seq) return
    if (!response.ok) throw new Error(await apiErrorText(response))
    const data = await response.json() as {
      commits?: TimelineCommit[]
      hasMore?: boolean
      ignoredRefs?: string[]
    }
    if (seq !== timelineRequests.get(project.path)?.seq) return

    const ignored = Array.isArray(data.ignoredRefs)
      ? data.ignoredRefs.filter((ref): ref is string => typeof ref === 'string')
      : []
    if (ignored.length) {
      const currentFilter = historyFilters.value[project.path]
      if (currentFilter && currentFilter.mode === 'custom') {
        const nextRefs = currentFilter.refs.filter(ref => !ignored.includes(ref))
        if (nextRefs.length !== currentFilter.refs.length) {
          historyFilters.value = {
            ...historyFilters.value,
            [project.path]: { ...currentFilter, refs: nextRefs },
          }
          persistHistoryFilters()
        }
      }
    }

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

async function reconcileSelection(mutation?: WorktreeMutation) {
  const project = activeGitProject.value
  const current = selection.value
  const diffOpen = mainView.value === 'diff'
  if (!project || !current || current.commitHash || (!diffOpen && !mutation)) return
  const target = mutation && mutationAffectsSelection(mutation, current.file) ? mutation : undefined
  const exists = resolveWorktreeSelection(worktreeFiles(project.staged, project.files), current.file, target)
  if (!exists) {
    if (target) workspace.dispatch({ type: 'view/clearDiffSelection' })
    if (diffOpen) {
      diffRequest += 1
      diffData.value = null
      diffLoading.value = false
      diffError.value = '该文件已不在当前变更列表中（可能已提交、还原或移出仓库）'
      if (target) closeDiff()
    }
    return
  }
  workspace.dispatch({
    type: 'view/updateDiffSelection',
    selection: { ...current, key: selectionKey(exists), file: exists },
  })
  if (diffOpen) await loadWorktreeDiff(exists)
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

function findSelectionByDirection(direction: 'prev' | 'next') {
  const project = activeGitProject.value
  if (!project) return null
  const all = worktreeFiles(project.staged, project.files)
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
  const project = activeGitProject.value
  if (!project) return
  const normalized = { ...file, staged: !!file.staged }
  workspace.dispatch({
    type: 'view/openDiff',
    selection: {
      projectId: project.path,
      key: selectionKey(normalized),
      file: normalized,
    },
  })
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
  workspace.dispatch({
    type: 'view/openDiff',
    selection: {
      projectId: project.path,
      key: `commit:${commit.hash}:${file.path}`,
      file: normalized,
      commitHash: commit.hash,
      commitTitle: `${commit.short} · ${commit.subject}`,
      commitSubtitle: `${commit.author} · ${commit.date}`,
    },
  })
  const request = ++diffRequest
  diffLoading.value = true
  diffError.value = ''
  diffData.value = null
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
  workspace.dispatch({ type: 'view/closeDiff' })
}

function showTerminalView() {
  workspace.dispatch({ type: 'view/closeDiff' })
}

function showDiffView() {
  const current = selection.value
  if (current) workspace.dispatch({ type: 'view/openDiff', selection: current })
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

function selectProject(path: string, cause: 'pointer' | 'shortcut' | 'open' | 'restore' = 'pointer') {
  if (!path) return
  workspace.dispatch({ type: 'project/select', projectId: path, cause })
}

function addProject(path: string) {
  if (!path) return
  const existing = projects.value.find(project => project.path === path)
  if (existing) {
    ensureHistoryFilter(existing.path)
    selectProject(existing.path, 'open')
    void refreshGit(existing, false)
    return
  }
  const name = path.split(/[\\/]/).filter(Boolean).slice(-1)[0] ?? '项目'
  const project = createProject(path, name)
  projects.value.push(project)
  ensureHistoryFilter(path)
  terms.value[path] = []
  selectProject(path, 'open')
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
  workspace.dispatch({
    type: 'project/removed',
    projectId: path,
    remainingProjectIds: projects.value.map(project => project.path),
  })
  if (selection.value) {
    diffData.value = null
  }
  save()
}

function revealProjectTab(path: string) {
  const list = projectTabsElement.value
  if (!list || list.clientWidth === 0) return
  const tab = Array.from(list.querySelectorAll<HTMLElement>('.project-tab'))
    .find(element => element.dataset.projectPath === path)
  if (!tab) return
  const listRect = list.getBoundingClientRect()
  const tabRect = tab.getBoundingClientRect()
  let next = list.scrollLeft
  if (tabRect.left < listRect.left) {
    next += tabRect.left - listRect.left
  } else if (tabRect.right > listRect.right) {
    next += tabRect.right - listRect.right
  }
  if (next !== list.scrollLeft) list.scrollLeft = Math.max(0, next)
}

function projectDropClass(index: number) {
  const drag = projectDrag.value
  if (!drag) return ''
  if (drag.insertion === drag.from || drag.insertion === drag.from + 1) return ''
  if (drag.insertion === index) return 'drop-before'
  if (drag.insertion === projects.value.length && index === projects.value.length - 1) return 'drop-after'
  return ''
}

function updateProjectDropInsertion(list: HTMLElement, clientX: number) {
  const drag = projectDrag.value
  if (!drag) return
  const rects = Array.from(list.querySelectorAll<HTMLElement>('.project-tab'), tab => {
    const rect = tab.getBoundingClientRect()
    return { left: rect.left, width: rect.width }
  })
  drag.insertion = insertionIndexAtX(rects, clientX)
}

function stopProjectDragAutoScroll() {
  if (projectDragScrollFrame === undefined) return
  window.cancelAnimationFrame(projectDragScrollFrame)
  projectDragScrollFrame = undefined
}

function runProjectDragAutoScroll() {
  projectDragScrollFrame = undefined
  const drag = projectDrag.value
  const list = projectTabsElement.value
  if (!drag || !list) return
  const rect = list.getBoundingClientRect()
  const velocity = dragEdgeScrollVelocity(projectDragPointerX, rect.left, rect.right)
  if (!velocity) return
  const maxScroll = Math.max(0, list.scrollWidth - list.clientWidth)
  const previous = list.scrollLeft
  const next = clamp(previous + velocity, 0, maxScroll)
  if (next === previous) return
  list.scrollLeft = next
  updateProjectDropInsertion(list, projectDragPointerX)
  projectDragScrollFrame = window.requestAnimationFrame(runProjectDragAutoScroll)
}

function scheduleProjectDragAutoScroll() {
  if (projectDragScrollFrame !== undefined) return
  projectDragScrollFrame = window.requestAnimationFrame(runProjectDragAutoScroll)
}

function startProjectDrag(event: DragEvent, project: Project) {
  const target = event.target instanceof Element ? event.target : null
  if (target?.closest('.tab-close')) {
    event.preventDefault()
    return
  }
  const from = projects.value.findIndex(item => item.path === project.path)
  if (from < 0) {
    event.preventDefault()
    return
  }
  stopProjectDragAutoScroll()
  projectDragPointerX = event.clientX
  projectDrag.value = { path: project.path, from, insertion: from }
  if (event.dataTransfer) {
    event.dataTransfer.effectAllowed = 'move'
    event.dataTransfer.setData('application/x-myserver-project', project.path)
  }
}

function onProjectListDragOver(event: DragEvent) {
  const drag = projectDrag.value
  if (!drag) return
  event.preventDefault()
  if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
  const list = event.currentTarget as HTMLElement
  updateProjectDropInsertion(list, event.clientX)
  projectDragPointerX = event.clientX
  const rect = list.getBoundingClientRect()
  if (dragEdgeScrollVelocity(event.clientX, rect.left, rect.right) !== 0) scheduleProjectDragAutoScroll()
  else stopProjectDragAutoScroll()
}

function onProjectListDragLeave(event: DragEvent) {
  const list = event.currentTarget as HTMLElement
  const related = event.relatedTarget
  if (related instanceof Node && list.contains(related)) return
  stopProjectDragAutoScroll()
  if (projectDrag.value) projectDrag.value.insertion = projectDrag.value.from
}

function reorderProject(path: string, insertion: number) {
  const from = projects.value.findIndex(project => project.path === path)
  if (from < 0) return false
  const next = moveItemToInsertion(projects.value, from, insertion)
  if (next.every((project, index) => project === projects.value[index])) return false
  projects.value = next
  const moved = next.find(project => project.path === path)
  const position = next.findIndex(project => project.path === path) + 1
  projectOrderAnnouncement.value = `${moved?.name ?? '文件夹'} 已移动到第 ${position} 位`
  save()
  return true
}

async function onProjectListDrop(event: DragEvent) {
  const drag = projectDrag.value
  if (!drag) return
  event.preventDefault()
  stopProjectDragAutoScroll()
  projectDrag.value = null
  reorderProject(drag.path, drag.insertion)
  await nextTick()
  revealProjectTab(drag.path)
}

function endProjectDrag() {
  stopProjectDragAutoScroll()
  projectDrag.value = null
}

let folderErrorTimer: number | undefined

function showFolderError(message: string) {
  folderError.value = message
  window.clearTimeout(folderErrorTimer)
  folderErrorTimer = window.setTimeout(() => {
    if (folderError.value === message) folderError.value = ''
  }, 8000)
}

async function chooseFolder(start: string) {
  if (folderBusy.value) return null
  folderBusy.value = true
  folderError.value = ''
  try {
    const response = await fetch('/api/pick-folder', {
      method: 'POST',
      headers: authHeaders(authToken.value, true),
      body: JSON.stringify({ path: pickerStartPath(start) }),
    })
    if (response.status === 204) return null
    if (!response.ok) throw new Error(await apiErrorText(response))
    const data = await response.json() as { path?: string; authorized?: boolean }
    if (!data.path) throw new Error('系统未返回文件夹路径')
    return { path: data.path, authorized: data.authorized === true }
  } catch (error) {
    showFolderError((error as Error).message || '无法打开系统文件夹选择器')
    return null
  } finally {
    folderBusy.value = false
  }
}

async function openPicker() {
  const selected = await chooseFolder(defaultFolder.value)
  if (!selected || !await authorizeProjectPath(selected.path, selected.authorized)) return
  addProject(selected.path)
}

async function authorizeProjectPath(path: string, authorized: boolean) {
  if (authorized) return true
  if (!window.confirm(`“${path}” 位于当前项目目录之外。允许 myserver 在此文件夹及其子目录中打开项目吗？`)) {
    return false
  }
  try {
    const response = await fetch('/api/local/project-roots', {
      method: 'POST',
      headers: authHeaders(authToken.value, true),
      body: JSON.stringify({ path }),
    })
    if (!response.ok) throw new Error(await apiErrorText(response))
    return true
  } catch (error) {
    showFolderError((error as Error).message || '无法授权项目目录')
    return false
  }
}

async function openManualPath() {
  const path = manualPathDraft.value.trim()
  if (!path || manualPathBusy.value) return
  manualPathBusy.value = true
  try {
    const response = await fetch('/api/local/project-path/resolve', {
      method: 'POST',
      headers: authHeaders(authToken.value, true),
      body: JSON.stringify({ path }),
    })
    if (!response.ok) throw new Error(await apiErrorText(response))
    const result = await response.json() as { path?: string; authorized?: boolean }
    if (!result.path) throw new Error('服务没有返回有效的项目路径')
    if (await authorizeProjectPath(result.path, result.authorized === true)) {
      folderError.value = ''
      addProject(result.path)
    }
  } catch (error) {
    showFolderError((error as Error).message || '无法解析该项目路径')
  } finally {
    manualPathBusy.value = false
  }
}

function clearRemoteCopyFeedback() {
  window.clearTimeout(remoteUrlCopiedTimer)
  remoteUrlCopiedTimer = undefined
  remoteCopyState.value = 'idle'
  window.clearTimeout(firewallCommandCopiedTimer)
  firewallCommandCopiedTimer = undefined
  firewallCopyState.value = 'idle'
}

function setShortcutMessage(message: string, error = false) {
  shortcutMessage.value = message
  shortcutMessageError.value = error
}

function clearShortcutResetConfirmation() {
  window.clearTimeout(shortcutResetTimer)
  shortcutResetTimer = undefined
  shortcutResetConfirming.value = false
}

function cancelShortcutRecording(clearMessage = true) {
  recordingShortcut.value = null
  if (clearMessage) setShortcutMessage('')
}

function resetShortcutInteractionState() {
  recordingShortcut.value = null
  shortcutConflictPrompt.value = null
  clearShortcutResetConfirmation()
  setShortcutMessage('')
}

function shortcutChord(actionId: ShortcutActionId, slotIndex: ShortcutSlotIndex) {
  return shortcutConfig.value.actions[actionId][slotIndex]
}

function shortcutDisplayParts(actionId: ShortcutActionId, slotIndex: ShortcutSlotIndex) {
  const value = shortcutChord(actionId, slotIndex)
  return value ? chordDisplayParts(value) : []
}

function isShortcutRecording(actionId: ShortcutActionId, slotIndex: ShortcutSlotIndex) {
  const target = recordingShortcut.value
  return target?.actionId === actionId && target.slotIndex === slotIndex
}

function shortcutSlotAria(actionId: ShortcutActionId, slotIndex: ShortcutSlotIndex) {
  const action = getShortcutActionDefinition(actionId)
  const value = shortcutChord(actionId, slotIndex)
  const status = isShortcutRecording(actionId, slotIndex)
    ? '正在录制'
    : value
      ? `当前 ${formatChord(value)}`
      : '未设置'
  return `${action.label}，快捷键 ${slotIndex + 1}，${status}。按下以修改`
}

function shortcutAria(actionId: ShortcutActionId) {
  return toAriaKeyshortcuts(shortcutConfig.value.actions[actionId])
}

function shortcutActionTitle(base: string, actionId: ShortcutActionId) {
  const values = shortcutConfig.value.actions[actionId].filter((value): value is KeyChord => !!value)
  return values.length ? `${base}（${values.map(formatChord).join(' / ')}）` : base
}

function shortcutConflictDescription(prompt: ShortcutConflictPrompt) {
  const action = getShortcutActionDefinition(prompt.conflict.actionId)
  return `“${formatChord(prompt.chord)}” 已用于“${action.label}”的槽位 ${prompt.conflict.slotIndex + 1}。`
}

function focusShortcutSlot(target: ShortcutTarget) {
  void nextTick(() => {
    const element = Array.from(document.querySelectorAll<HTMLElement>('.shortcut-slot'))
      .find(item => item.dataset.shortcutAction === target.actionId
        && item.dataset.shortcutSlot === String(target.slotIndex))
    element?.focus()
  })
}

function beginShortcutRecording(actionId: ShortcutActionId, slotIndex: ShortcutSlotIndex) {
  clearShortcutResetConfirmation()
  shortcutConflictPrompt.value = null
  recordingShortcut.value = { actionId, slotIndex }
  const action = getShortcutActionDefinition(actionId)
  const value = shortcutChord(actionId, slotIndex)
  setShortcutMessage(
    value
      ? `正在录制“${action.label}”槽位 ${slotIndex + 1}。按 Esc 取消，按 Backspace 清空。`
      : `正在录制“${action.label}”槽位 ${slotIndex + 1}。按 Esc 取消。`,
  )
}

function clearShortcutSlot(target: ShortcutTarget) {
  const action = getShortcutActionDefinition(target.actionId)
  shortcutConfig.value = clearShortcutBinding(
    shortcutConfig.value,
    target.actionId,
    target.slotIndex,
  )
  recordingShortcut.value = null
  shortcutConflictPrompt.value = null
  setShortcutMessage(`已清空“${action.label}”的槽位 ${target.slotIndex + 1}。`)
}

function handleShortcutRecordingKey(event: KeyboardEvent, target: ShortcutTarget) {
  const hasPrimaryModifier = event.ctrlKey || event.altKey || event.metaKey
  if (event.key === 'Tab' && !hasPrimaryModifier) {
    recordingShortcut.value = null
    shortcutConflictPrompt.value = null
    setShortcutMessage('')
    return
  }

  event.preventDefault()
  event.stopPropagation()
  event.stopImmediatePropagation()

  if (event.isComposing || event.keyCode === 229) {
    setShortcutMessage('请先结束输入法组合，再录制快捷键。', true)
    return
  }
  if (event.key === 'Escape') {
    recordingShortcut.value = null
    setShortcutMessage('已取消修改。')
    return
  }

  const clearKey = event.code === 'Backspace' || event.code === 'Delete'
    || event.key === 'Backspace' || event.key === 'Delete'
  if (clearKey && !hasPrimaryModifier) {
    clearShortcutSlot(target)
    return
  }
  if (event.repeat) return

  const captured = captureShortcutChord(event)
  if (captured.kind === 'modifier') {
    setShortcutMessage('继续按下字母、数字、方向键或功能键。')
    return
  }
  if (captured.kind === 'invalid') {
    setShortcutMessage(captured.reason, true)
    return
  }

  const chord = captured.chord
  const conflict = findShortcutConflict(
    shortcutConfig.value,
    target.actionId,
    target.slotIndex,
    chord,
  )
  if (conflict) {
    if (conflict.actionId === target.actionId) {
      setShortcutMessage(
        `“${formatChord(chord)}” 已用于这个动作的槽位 ${conflict.slotIndex + 1}，请换一个组合键。`,
        true,
      )
      return
    }
    recordingShortcut.value = null
    shortcutConflictPrompt.value = { ...target, chord, conflict }
    setShortcutMessage('检测到快捷键冲突，请选择替换或取消。')
    return
  }

  const action = getShortcutActionDefinition(target.actionId)
  shortcutConfig.value = assignShortcutBinding(
    shortcutConfig.value,
    target.actionId,
    target.slotIndex,
    chord,
  )
  recordingShortcut.value = null
  setShortcutMessage(
    `已保存“${action.label}”的槽位 ${target.slotIndex + 1}：${formatChord(chord)}。`,
  )
}

function replacePromptedShortcut() {
  const prompt = shortcutConflictPrompt.value
  if (!prompt) return
  const action = getShortcutActionDefinition(prompt.actionId)
  shortcutConfig.value = replaceShortcutBinding(
    shortcutConfig.value,
    prompt.actionId,
    prompt.slotIndex,
    prompt.chord,
    prompt.conflict,
  )
  shortcutConflictPrompt.value = null
  setShortcutMessage(
    `已用“${formatChord(prompt.chord)}”替换“${action.label}”的槽位 ${prompt.slotIndex + 1}。`,
  )
  focusShortcutSlot({ actionId: prompt.actionId, slotIndex: prompt.slotIndex })
}

function cancelPromptedShortcut() {
  const prompt = shortcutConflictPrompt.value
  shortcutConflictPrompt.value = null
  setShortcutMessage('未更改快捷键。')
  if (prompt) focusShortcutSlot({ actionId: prompt.actionId, slotIndex: prompt.slotIndex })
}

function requestShortcutReset() {
  if (!shortcutResetConfirming.value) {
    shortcutResetConfirming.value = true
    window.clearTimeout(shortcutResetTimer)
    shortcutResetTimer = window.setTimeout(() => {
      if (!shortcutResetConfirming.value) return
      shortcutResetConfirming.value = false
      shortcutResetTimer = undefined
      setShortcutMessage('')
    }, 4_000)
    setShortcutMessage('再次点击“确认恢复默认”以重置全部快捷键。')
    return
  }
  clearShortcutResetConfirmation()
  recordingShortcut.value = null
  shortcutConflictPrompt.value = null
  shortcutConfig.value = createDefaultShortcutConfig()
  setShortcutMessage('已恢复默认快捷键。')
}

function onShortcutViewClickCapture(event: MouseEvent) {
  const target = event.target
  if (!(target instanceof Element)) return
  if (!target.closest('.shortcut-reset')) clearShortcutResetConfirmation()
  if (target.closest('.shortcut-slot, .shortcut-conflict')) return
  if (recordingShortcut.value) cancelShortcutRecording()
}

function closeSettings() {
  resetShortcutInteractionState()
  workspace.dispatch({ type: 'overlay/close' })
}

function scrollSettingsToTop() {
  void nextTick(() => settingsModal.value?.scrollTo({ top: 0 }))
}

function openSettings() {
  terminalFontSizeDraft.value = String(terminalFontSize.value)
  termTitleDisplayLengthDraft.value = String(termTitleDisplayLength.value)
  resetShortcutInteractionState()
  clearRemoteCopyFeedback()
  workspace.dispatch({
    type: 'overlay/open',
    kind: 'settings',
    targetKey: 'overlay:settings-close',
    returnTarget: {
      key: 'overlay:trigger-settings',
      region: 'overlay',
      kind: 'overlay',
    },
  })
  scrollSettingsToTop()
  void loadRemoteServiceInfo()
  void loadPublicAccessInfo()
  void loadLocalShells()
}

function openShortcutSettings() {
  resetShortcutInteractionState()
  workspace.dispatch({
    type: 'overlay/change',
    kind: 'shortcuts',
    targetKey: 'overlay:active-back',
  })
  scrollSettingsToTop()
}

async function loadLocalShells() {
  try {
    const response = await api('/api/local/shells')
    if (response.ok) localShellInfo.value = await response.json() as LocalShellInfo
  } catch {
    shellError.value = '无法读取终端 shell 选项。'
  }
}

async function updateLocalShell(event: Event) {
  const id = (event.currentTarget as HTMLSelectElement).value
  if (!id || shellChanging.value) return
  shellChanging.value = true
  shellError.value = ''
  try {
    const response = await fetch('/api/local/shells', {
      method: 'PUT',
      headers: authHeaders(authToken.value, true),
      body: JSON.stringify({ id }),
    })
    if (!response.ok) throw new Error(await apiErrorText(response))
    localShellInfo.value = await response.json() as LocalShellInfo
  } catch (error) {
    shellError.value = (error as Error).message || '无法保存默认 shell。'
  } finally {
    shellChanging.value = false
  }
}

async function loadRemoteServiceInfo() {
  try {
    const response = await api('/api/remote/info')
    if (!response.ok) return
    remoteServiceInfo.value = await response.json() as RemoteServiceInfo
  } catch {
    // 设置页轮询偶发失败时保留上一次可用状态，避免界面闪烁。
  }
}

async function trustLocalCa() {
  if (caTrustBusy.value || !window.confirm('将 myserver 本地 CA 添加到此 Windows 用户的受信任根证书存储区？')) return
  caTrustBusy.value = true
  caTrustMessage.value = ''
  try {
    const response = await fetch('/api/local/ca/trust', {
      method: 'POST',
      headers: authHeaders(authToken.value, true),
    })
    if (!response.ok) throw new Error(await apiErrorText(response))
    caTrustMessage.value = '本机当前用户证书存储已信任此 CA。'
  } catch (error) {
    caTrustMessage.value = (error as Error).message || '无法信任本地 CA。'
  } finally {
    caTrustBusy.value = false
  }
}

async function loadPublicAccessInfo() {
  if (publicSwitching.value) return
  const readId = ++publicAccessReadId
  try {
    const response = await fetch('/api/public/access', {
      headers: authHeaders(),
      cache: 'no-store',
    })
    if (!response.ok) return
    const info = await response.json() as PublicAccessInfo
    if (readId !== publicAccessReadId) return
    publicAccessInfo.value = info
    if (!publicConfigDirty.value) {
      publicAddressDraft.value = info.address
    }
  } catch {
    // 保留上次读取到的设置状态。
  }
}

function stopSettingsPolling() {
  clearInterval(settingsPollTimer)
  settingsPollTimer = undefined
}

watch(
  shortcutConfig,
  config => {
    localStorage.setItem(SHORTCUTS_STORAGE_KEY, serializeShortcutConfig(config))
    localStorage.removeItem(LEGACY_SHORTCUTS_STORAGE_KEY)
  },
  { deep: true },
)

watch(settings, open => {
  stopSettingsPolling()
  if (!open) {
    resetShortcutInteractionState()
    publicConfigDirty.value = false
    clearRemoteCopyFeedback()
    return
  }
  settingsPollTimer = window.setInterval(() => {
    if (!document.hidden) {
      void loadRemoteServiceInfo()
      void loadPublicAccessInfo()
    }
  }, 3_000)
})

watch(remoteAddresses, addresses => {
  if (!addresses.some(address => address.url === selectedRemoteUrl.value)) {
    selectedRemoteUrl.value = addresses[0]?.url ?? ''
  }
})

watch(
  [settingsView, () => activeRemoteAddress.value?.url ?? ''],
  async ([view, url], _, onCleanup) => {
    let cancelled = false
    onCleanup(() => { cancelled = true })
    if (view !== 'lan-connect' || !url) {
      remoteQrDataUrl.value = ''
      remoteQrError.value = ''
      return
    }
    remoteQrDataUrl.value = ''
    remoteQrError.value = ''
    try {
      const dataUrl = await QRCode.toDataURL(url, {
        errorCorrectionLevel: 'M',
        margin: 2,
        width: 480,
        color: {
          dark: '#14201bff',
          light: '#f4f6f1ff',
        },
      })
      if (!cancelled) remoteQrDataUrl.value = dataUrl
    } catch {
      if (!cancelled) remoteQrError.value = '无法生成二维码，请复制上方链接地址。'
    }
  },
  { immediate: true },
)

function openLanConnect() {
  if (!activeRemoteAddress.value) return
  clearRemoteCopyFeedback()
  workspace.dispatch({
    type: 'overlay/change',
    kind: 'lan-connect',
    targetKey: 'overlay:active-back',
  })
  scrollSettingsToTop()
}

function backToSettings() {
  const previousView = settingsView.value
  resetShortcutInteractionState()
  clearRemoteCopyFeedback()
  workspace.dispatch({
    type: 'overlay/change',
    kind: 'settings',
    targetKey: previousView === 'shortcuts'
      ? 'overlay:shortcut-manager'
      : 'overlay:show-qr',
  })
  scrollSettingsToTop()
}

function selectRemoteUrl(event: Event) {
  const url = (event.currentTarget as HTMLSelectElement).value
  if (!url || url === selectedRemoteUrl.value) return
  selectedRemoteUrl.value = url
  clearRemoteCopyFeedback()
}

async function copyRemoteUrl() {
  const url = activeRemoteAddress.value?.url
  if (!url) return
  const copied = await copyText(url)
  remoteCopyState.value = copied ? 'copied' : 'failed'
  window.clearTimeout(remoteUrlCopiedTimer)
  remoteUrlCopiedTimer = window.setTimeout(() => {
    remoteCopyState.value = 'idle'
  }, 1_800)
}

async function copyFirewallCommand() {
  const command = remoteServiceInfo.value?.firewallCommand
  if (!command) return
  const copied = await copyText(command)
  firewallCopyState.value = copied ? 'copied' : 'failed'
  window.clearTimeout(firewallCommandCopiedTimer)
  firewallCommandCopiedTimer = window.setTimeout(() => {
    firewallCopyState.value = 'idle'
  }, 1_800)
}

async function toggleLanAccess() {
  if (!remoteServiceInfo.value || lanSwitching.value) return
  const enabled = !remoteServiceInfo.value.lanEnabled
  lanSwitching.value = true
  lanError.value = ''
  try {
    const response = await fetch('/api/remote/settings', {
      method: 'PUT',
      headers: authHeaders(authToken.value, true),
      body: JSON.stringify({ enabled }),
    })
    const body = await response.json().catch(() => null) as (RemoteServiceInfo & { error?: string }) | null
    if (!response.ok || !body) {
      throw new Error(body?.error || `无法更新局域网访问设置（HTTP ${response.status}）`)
    }
    remoteServiceInfo.value = body
    if (!body.lanEnabled) {
      workspace.dispatch({
        type: 'overlay/change',
        kind: 'settings',
        targetKey: 'overlay:settings-close',
      })
    }
  } catch (error) {
    lanError.value = (error as Error).message || '无法更新局域网访问设置'
  } finally {
    lanSwitching.value = false
  }
}

async function updatePublicAccess(enabled = publicAccessInfo.value?.enabled ?? false) {
  if (!publicAccessInfo.value || publicSwitching.value) return
  publicAccessReadId += 1
  publicSwitching.value = true
  publicAccessError.value = ''
  try {
    const address = publicAddressDraft.value.trim()
    if (enabled && !address) throw new Error('请填写公网域名或 IPv4 地址。')
    const response = await fetch('/api/public/access', {
      method: 'PUT',
      headers: authHeaders(authToken.value, true),
      body: JSON.stringify({ enabled, address }),
      cache: 'no-store',
    })
    const body = await response.json().catch(() => null) as (PublicAccessInfo & { error?: string }) | null
    if (!response.ok || !body) {
      throw new Error(body?.error || `无法更新公网访问设置（HTTP ${response.status}）`)
    }
    publicAccessInfo.value = body
    publicAddressDraft.value = body.address
    publicConfigDirty.value = false
  } catch (error) {
    publicAccessError.value = error instanceof Error && error.message
      ? error.message
      : '无法更新公网访问设置'
  } finally {
    publicSwitching.value = false
  }
}

async function rotatePublicChallenge() {
  if (!publicAccessInfo.value?.enabled || publicSwitching.value) return
  publicAccessReadId += 1
  publicSwitching.value = true
  publicAccessError.value = ''
  try {
    const response = await fetch('/api/public/access/challenge', {
      method: 'POST',
      headers: authHeaders(),
      cache: 'no-store',
    })
    if (!response.ok) throw new Error(await apiErrorText(response))
    publicAccessInfo.value = await response.json() as PublicAccessInfo
  } catch (error) {
    publicAccessError.value = error instanceof Error && error.message
      ? error.message
      : '无法生成公网配对码'
  } finally {
    publicSwitching.value = false
  }
}

function toggleFlatChanges() {
  flatChanges.value = !flatChanges.value
  localStorage.setItem(FLAT_CHANGES_KEY, String(flatChanges.value))
}

function setTerminalFontSize(value: number) {
  const size = normalizeTerminalFontSize(value)
  terminalFontSize.value = size
  localStorage.setItem(TERMINAL_FONT_SIZE_KEY, String(size))
  for (const list of Object.values(terms.value)) {
    for (const term of list) {
      if (term.terminal) term.terminal.options.fontSize = size
    }
  }
  fitVisibleTerminals()
}

function onTerminalFontSizeInput(event: Event) {
  const raw = (event.target as HTMLInputElement).value
  terminalFontSizeDraft.value = raw
  if (!raw.trim()) return
  const parsed = Number(raw)
  if (Number.isFinite(parsed)) setTerminalFontSize(parsed)
}

function commitTerminalFontSize() {
  const raw = terminalFontSizeDraft.value.trim()
  const parsed = Number(raw)
  const size = raw && Number.isFinite(parsed)
    ? normalizeTerminalFontSize(parsed)
    : terminalFontSize.value
  terminalFontSizeDraft.value = String(size)
  setTerminalFontSize(size)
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
}

async function pickDefaultFolder() {
  const selected = await chooseFolder(defaultFolder.value)
  if (!selected || !await authorizeProjectPath(selected.path, selected.authorized)) return
  saveDefaultFolder(selected.path)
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
  if (status === 'connected') return '运行中'
  if (status === 'connecting') return '正在连接'
  if (status === 'idle') return '等待连接'
  return '已结束'
}

function termKey() {
  return `${Date.now()}-${Math.random().toString(16).slice(2, 7)}`
}

function termDropClass(index: number) {
  const drag = termDrag.value
  if (!drag || drag.path !== activePath.value) return ''
  if (drag.insertion === drag.from || drag.insertion === drag.from + 1) return ''
  if (drag.insertion === index) return 'drop-before'
  if (drag.insertion === currentTerms.value.length && index === currentTerms.value.length - 1) return 'drop-after'
  return ''
}

function revealTermItem(key: string) {
  if (!key) return
  const list = termListElement.value
  if (!list || list.clientHeight === 0) return
  const item = Array.from(list.querySelectorAll<HTMLElement>('.term-item'))
    .find(element => element.dataset.termKey === key)
  if (!item) return
  const listRect = list.getBoundingClientRect()
  const itemRect = item.getBoundingClientRect()
  const listStyle = window.getComputedStyle(list)
  const insetTop = Number.parseFloat(listStyle.paddingTop) || 0
  const insetBottom = Number.parseFloat(listStyle.paddingBottom) || 0
  let next = list.scrollTop
  if (itemRect.top < listRect.top + insetTop) {
    next += itemRect.top - listRect.top - insetTop
  } else if (itemRect.bottom > listRect.bottom - insetBottom) {
    next += itemRect.bottom - listRect.bottom + insetBottom
  }
  if (next !== list.scrollTop) list.scrollTop = Math.max(0, next)
}

function updateTermDropInsertion(list: HTMLElement, clientY: number) {
  const drag = termDrag.value
  if (!drag || drag.path !== activePath.value) return
  const rects = Array.from(list.querySelectorAll<HTMLElement>('.term-item'), item => {
    const rect = item.getBoundingClientRect()
    return { top: rect.top, height: rect.height }
  })
  drag.insertion = insertionIndexAtY(rects, clientY)
}

function stopTermDragAutoScroll() {
  if (termDragScrollFrame === undefined) return
  window.cancelAnimationFrame(termDragScrollFrame)
  termDragScrollFrame = undefined
}

function runTermDragAutoScroll() {
  termDragScrollFrame = undefined
  const drag = termDrag.value
  const list = termListElement.value
  if (!drag || drag.path !== activePath.value || !list) return
  const rect = list.getBoundingClientRect()
  const velocity = dragEdgeScrollVelocity(termDragPointerY, rect.top, rect.bottom)
  if (!velocity) return
  const maxScroll = Math.max(0, list.scrollHeight - list.clientHeight)
  const previous = list.scrollTop
  const next = clamp(previous + velocity, 0, maxScroll)
  if (next === previous) return
  list.scrollTop = next
  updateTermDropInsertion(list, termDragPointerY)
  termDragScrollFrame = window.requestAnimationFrame(runTermDragAutoScroll)
}

function scheduleTermDragAutoScroll() {
  if (termDragScrollFrame !== undefined) return
  termDragScrollFrame = window.requestAnimationFrame(runTermDragAutoScroll)
}

function startTermDrag(event: DragEvent, term: Term) {
  if (renamingTerm.value?.path === term.path && renamingTerm.value?.key === term.key) {
    event.preventDefault()
    return
  }
  const list = terms.value[term.path] ?? []
  const from = list.findIndex(item => item.key === term.key)
  if (from < 0) {
    event.preventDefault()
    return
  }
  stopTermDragAutoScroll()
  termDragPointerY = event.clientY
  termDrag.value = { path: term.path, key: term.key, from, insertion: from }
  closeTermMenu()
  if (event.dataTransfer) {
    event.dataTransfer.effectAllowed = 'move'
    event.dataTransfer.setData('text/plain', term.key)
  }
}

function onTermListDragOver(event: DragEvent) {
  const drag = termDrag.value
  if (!drag || drag.path !== activePath.value) return
  event.preventDefault()
  if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
  const list = event.currentTarget as HTMLElement
  updateTermDropInsertion(list, event.clientY)
  termDragPointerY = event.clientY
  const rect = list.getBoundingClientRect()
  if (dragEdgeScrollVelocity(event.clientY, rect.top, rect.bottom) !== 0) scheduleTermDragAutoScroll()
  else stopTermDragAutoScroll()
}

function onTermListDragLeave(event: DragEvent) {
  const list = event.currentTarget as HTMLElement
  const related = event.relatedTarget
  if (related instanceof Node && list.contains(related)) return
  stopTermDragAutoScroll()
}

function reorderTerm(path: string, key: string, insertion: number) {
  const list = terms.value[path]
  if (!list) return false
  const from = list.findIndex(item => item.key === key)
  if (from < 0) return false
  const next = moveItemToInsertion(list, from, insertion)
  if (next.every((item, index) => item === list[index])) return false
  terms.value[path] = next
  const moved = next.find(item => item.key === key)
  const position = next.findIndex(item => item.key === key) + 1
  termOrderAnnouncement.value = `${moved?.label ?? '终端'} 已移动到第 ${position} 位`
  save()
  return true
}

async function moveTermByKeyboard(term: Term, delta: -1 | 1) {
  const list = terms.value[term.path] ?? []
  const from = list.findIndex(item => item.key === term.key)
  if (from < 0) return
  const target = from + delta
  if (target < 0 || target >= list.length) return
  if (!reorderTerm(term.path, term.key, delta < 0 ? from - 1 : from + 2)) return
  await nextTick()
  revealTermItem(term.key)
  await workspace.focusCurrent()
}

async function onTermListDrop(event: DragEvent) {
  const drag = termDrag.value
  if (!drag) return
  event.preventDefault()
  stopTermDragAutoScroll()
  termDrag.value = null
  if (drag.path !== activePath.value) return
  reorderTerm(drag.path, drag.key, drag.insertion)
  await nextTick()
  revealTermItem(drag.key)
}

function endTermDrag() {
  stopTermDragAutoScroll()
  termDrag.value = null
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
    createRequestId: termKey(),
    status: 'idle',
  }
  list.push(term)
  save()
  return list[list.length - 1]
}

async function newTerm() {
  const path = activePath.value
  if (!path) return
  const term = createTerm(path)
  if (!term) return
  workspace.dispatch({
    type: 'terminal/created',
    projectId: path,
    terminalId: term.key,
  })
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

function activateTerm(term: Term, cause: 'pointer' | 'keyboard' | 'focus' | 'restore' = 'restore') {
  if (term.path !== activePath.value) return
  const splitKey = splitTermKeys.value[term.path]
  const previous = activeTerm.value
  if (splitKey === term.key) {
    if (previous && previous !== term.key) setSplitTerm(term.path, previous)
    else clearSplitTerm(term.path)
  }
  workspace.dispatch({
    type: 'terminal/select',
    projectId: term.path,
    terminalId: term.key,
    cause,
  })
}

function selectTerm(term: Term, cause: 'pointer' | 'keyboard' | 'focus' = 'pointer') {
  activateTerm(term, cause)
}

function switchShortcutTerminal(direction: -1 | 1) {
  workspace.dispatch({ type: 'terminal/step', direction })
}

function switchShortcutProject(direction: -1 | 1) {
  workspace.dispatch({ type: 'project/step', direction })
}

async function moveSelectedTerm(direction: -1 | 1) {
  const term = selectedTerm.value
  if (!term) return
  await moveTermByKeyboard(term, direction)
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
  if (term.path !== activePath.value) return
  activateTerm(term, 'focus')
}

function isTermVisible(term: Term) {
  return term.path === activePath.value
    && (activeTerm.value === term.key || activeSplitTermKey.value === term.key)
}

function applyTerminalTitle(term: Term, rawTitle: string) {
  const transition = applyAutomaticTerminalTitle(term, rawTitle)
  if (!transition.changed) return
  Object.assign(term, transition.state)
  if (transition.labelChanged && !term.pinned && term.id !== undefined) {
    syncSessionName(term.id, term.label, 'auto')
  }
  saveSoon()
}

function connect(term: Term) {
  if (!sessionReady.value || term.status === 'connecting' || term.status === 'connected') return
  if (!(terms.value[term.path] ?? []).some(item => item.key === term.key)) return
  const cwd = term.path
  term.terminal?.reset()
  term.reportedSize = undefined
  term.connectionError = undefined
  term.status = 'connecting'
  const socket = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`)
  term.socket = socket
  socket.binaryType = 'arraybuffer'
  socket.onopen = () => socket.send(JSON.stringify({
    type: 'auth',
    token: authToken.value,
    cwd,
    sessionId: term.id,
    createRequestId: term.id === undefined ? term.createRequestId : undefined,
    deviceKind: clientDeviceKind,
  }))
  socket.onmessage = async event => {
    if (term.socket !== socket) return
    if (typeof event.data === 'string') {
      const message = JSON.parse(event.data)
      if (message.type === 'ready') {
        term.windowsPty = parseWindowsPtyInfo(message.pty)
        const shell = message.shell as { dialect?: unknown } | undefined
        term.shellDialect = typeof shell?.dialect === 'string' ? shell.dialect : undefined
        if (term.terminal && term.windowsPty) {
          term.terminal.options.windowsPty = term.windowsPty
        }
        if (message.session && typeof message.revision === 'number' && Number.isSafeInteger(message.revision)) {
          const lifecycle = parseSessionLifecycleMessage({
            type: 'session_upsert',
            epoch: message.epoch,
            revision: message.revision,
            session: message.session,
          })
          if (lifecycle) applyLocalSessionLifecycleMessage(lifecycle)
        }
        term.id = message.sessionId
        if (typeof message.revision === 'number' && Number.isSafeInteger(message.revision)) {
          term.serverRevision = Math.max(term.serverRevision ?? 0, message.revision)
        }
        term.status = 'connected'
        const size = parseTerminalSize(message.size)
        if (size) term.sessionSize = size
        syncSessionName(message.sessionId, term.label, term.pinned ? 'manual' : 'auto')
        save()
        await nextTick()
        if (term.terminal) {
          if (size) term.terminal.resize(size.cols, size.rows)
          term.terminal.options.disableStdin = false
          fitTerminal(term)
        } else {
          mountTerminal(term)
        }
      } else if (message.type === 'size') {
        const size = parseTerminalSize(message)
        if (size) {
          term.sessionSize = size
          term.terminal?.resize(size.cols, size.rows)
        }
      } else if (message.type === 'session_missing') {
        notify(
          `terminal-connection:missing:${term.id ?? term.createRequestId}`,
          message.message ?? '这个终端已结束，请从终端列表重新选择。',
        )
        removeTerm(term, false)
      } else if (message.type === 'input_rejected' || message.type === 'resize_rejected') {
        // 写入或调整尺寸失败通常意味着会话已经结束，等待服务端的结束消息收尾。
      } else if (message.type === 'ended' || message.type === 'exited') {
        removeTerm(term, false)
      } else if (message.type === 'error') {
        const wasConnecting = term.status === 'connecting'
        term.status = 'ended'
        if (wasConnecting) {
          const reason = typeof message.message === 'string' && message.message
            ? message.message
            : TERMINAL_CONNECTION_FAILURE
          term.connectionError = reason
          notify(`terminal-connection:server:${reason}`, reason)
        } else {
          alert(message.message ?? '连接失败')
        }
      } else if (message.type === 'auth_failed') {
        term.status = 'ended'
        alert('本机会话已失效，请刷新页面重新连接。')
      }
    } else {
      const chunk = normalizePowerShellReadlineRedraw(
        new Uint8Array(event.data),
        term.shellDialect,
      )
      if (term.terminal) term.terminal.write(chunk)
      else (term.pendingOutput ??= []).push(chunk)
    }
  }
  socket.onclose = () => {
    if (term.socket !== socket) return
    term.socket = undefined
    term.reportedSize = undefined
    // 握手失败也会触发 close。收到服务端错误后状态已结束，无需再提示。
    if (term.status === 'connecting') {
      term.status = 'idle'
      notify('terminal-connection:transport', TERMINAL_CONNECTION_FAILURE)
    } else if (term.status === 'connected') {
      term.status = 'idle'
    }
  }
}

function mountTerminal(term: Term) {
  if (!term.host || term.terminal) return
  const terminal = new Terminal({
    cols: term.sessionSize?.cols ?? 80,
    rows: term.sessionSize?.rows ?? 24,
    cursorBlink: true,
    fontSize: terminalFontSize.value,
    lineHeight: 1.35,
    scrollback: 5000,
    allowTransparency: true,
    fontFamily: APP_TERMINAL_FONT_FAMILY,
    theme: terminalTheme(hasWallpaper.value),
  })
  const fit = new FitAddon()
  terminal.loadAddon(fit)
  terminal.open(term.host)
  if (term.windowsPty) terminal.options.windowsPty = term.windowsPty
  terminal.attachCustomKeyEventHandler(event => {
    // Keep the browser's paste event and let xterm handle it once.
    if (term.windowsPty && isCtrlVPaste(event)) return false
    const action = terminalClipboardAction(event, terminal.hasSelection())
    if (!action) return true
    event.preventDefault()
    event.stopPropagation()
    if (action === 'copy') void copyTerminalSelection(term)
    else void pasteTerminalClipboard(term)
    return false
  })
  terminal.options.disableStdin = term.status !== 'connected'
  terminal.onData(data => {
    if (term.status === 'connected') send(term, { type: 'input', data })
  })
  terminal.onTitleChange(title => applyTerminalTitle(term, title))
  term.terminal = terminal
  term.fit = fit
  registerWorkspaceFocusElement(`terminal-input:${term.key}`, terminal.textarea ?? null)
  const pendingOutput = term.pendingOutput
  term.pendingOutput = undefined
  if (pendingOutput) for (const chunk of pendingOutput) terminal.write(chunk)
  term.fitScheduler = createBurstScheduler(TERMINAL_FIT_DELAY_MS)
  term.observer = new ResizeObserver(() => {
    term.fitScheduler?.schedule(() => fitTerminal(term))
  })
  term.observer.observe(term.host)
  fitTerminal(term)
  term.fitScheduler.cancel()
  if (shouldFocusTerminalInput(term)) void workspace.focusCurrent()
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
    void workspace.focusCurrent()
    return true
  } catch {
    return false
  }
}

function send(term: Term, data: object) {
  if (term.socket?.readyState === WebSocket.OPEN) term.socket.send(JSON.stringify(data))
}

function reportTermViewport(term: Term | undefined) {
  if (!term?.terminal || term.status !== 'connected') return
  // 只上报当前可见终端；拖动分隔条时延迟到松手后一次完成，避免连续触发 SIGWINCH。
  if (!isTermVisible(term) || draggingResizer.value === 'git' || draggingResizer.value === 'term') return
  if (!term.host?.clientWidth || !term.host.clientHeight) return
  const size = parseTerminalSize(term.fit?.proposeDimensions())
  if (!size) return
  if (term.reportedSize?.cols === size.cols && term.reportedSize.rows === size.rows) return
  term.reportedSize = size
  send(term, { type: 'resize', cols: size.cols, rows: size.rows })
}

function fitTerminal(term: Term | undefined) {
  if (!term?.terminal) return
  // 已连接终端上报容器尺寸，由服务端广播所有连接共享的 PTY 尺寸，避免多端 TUI 错位。
  if (term.status === 'connected') {
    reportTermViewport(term)
    return
  }
  if (!isTermVisible(term) || draggingResizer.value === 'git' || draggingResizer.value === 'term') return
  if (!term.host?.clientWidth || !term.host.clientHeight) return
  term.fit?.fit()
}

function fitVisibleTerminals() {
  fitTerminal(selectedTerm.value)
  fitTerminal(selectedSplitTerm.value)
}

async function requestServerSessionEnd(sessionId: number) {
  if (!sessionReady.value || !authToken.value) return false
  try {
    const response = await fetch('/api/local/sessions/end', {
      method: 'POST',
      headers: authHeaders(authToken.value, true),
      body: JSON.stringify({ sessionId }),
    })
    return response.ok || response.status === 404
  } catch {
    return false
  }
}

function dispose(term: Term, end: boolean) {
  if (end) {
    if (term.id !== undefined) void requestServerSessionEnd(term.id)
    else send(term, { type: 'end' })
    if (term.id !== undefined) cancelSessionNameSync(term.id)
  }
  term.observer?.disconnect()
  term.fitScheduler?.cancel()
  term.fitScheduler = undefined
  registerWorkspaceFocusElement(`terminal-input:${term.key}`, null)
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
  if (term.id !== undefined) cancelSessionNameSync(term.id)
  const splitKey = splitTermKeys.value[path]
  const previousTerminalIds = list.map(item => item.key)
  dispose(term, end)
  term.status = 'ended'
  const remaining = list.filter(item => item.key !== term.key)
  terms.value[path] = remaining
  if (splitKey === term.key) clearSplitTerm(path)
  workspace.dispatch({
    type: 'terminal/removed',
    projectId: path,
    terminalId: term.key,
    previousTerminalIds,
    ...(splitKey ? { splitKey } : {}),
  })
  if (splitKey && splitKey !== term.key && activeTerm.value === splitKey) clearSplitTerm(path)
  save()
}

async function endTerm(term: Term): Promise<boolean> {
  if (endingTermKeys.has(term.key)) return false
  endingTermKeys.add(term.key)
  try {
    if (term.id === undefined) {
      removeTerm(term, false)
      return true
    }
    const ended = await requestServerSessionEnd(term.id)
    if (ended) {
      removeTerm(term, false)
      return true
    }
    notify('terminal-end:failed', '无法结束终端，请检查本机服务连接后重试。')
    return false
  } finally {
    endingTermKeys.delete(term.key)
  }
}

async function closeSelectedTermByShortcut() {
  const term = selectedTerm.value
  if (!term || endingTermKeys.has(term.key)) return
  await endTerm(term)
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
  workspace.dispatch({
    type: 'overlay/open',
    kind: 'terminal-menu',
    targetKey: 'overlay:term-menu-first',
  })
}

function closeTermMenu(restoreFocus = true) {
  if (!termMenu.value) return
  termMenu.value = null
  if (workspace.state.value.overlay?.kind === 'terminal-menu') {
    workspace.dispatch({ type: 'overlay/close', restoreFocus })
  }
}

async function copyMenuTerm() {
  const term = contextTerm.value
  closeTermMenu(false)
  if (!term) return
  await copyTerminalSelection(term)
  void workspace.focusCurrent()
}

async function pasteMenuTerm() {
  const term = contextTerm.value
  closeTermMenu(false)
  if (!term) return
  await pasteTerminalClipboard(term)
}

function terminateMenuTerm() {
  const term = contextTerm.value
  closeTermMenu()
  if (term) void endTerm(term)
}

async function splitMenuTerm() {
  const term = contextTerm.value
  closeTermMenu(false)
  if (term) await splitTerm(term)
}

async function unsplitMenuTerm() {
  const path = termMenu.value?.path ?? activePath.value
  closeTermMenu()
  await unsplitTerm(path)
}

async function renameMenuTerm() {
  const term = contextTerm.value
  closeTermMenu(false)
  if (term) await startRename(term)
}

function restoreAutomaticTitleMenuTerm() {
  const term = contextTerm.value
  closeTermMenu()
  if (!term?.pinned) return
  const transition = restoreAutomaticTerminalTitle(term)
  if (!transition.changed) return
  Object.assign(term, transition.state)
  if (term.id !== undefined) syncSessionName(term.id, term.label, 'auto')
  save()
}

async function startRename(term: Term) {
  renamingTerm.value = { path: term.path, key: term.key }
  renameValue.value = term.label
  await nextTick()
  renameInput.value?.focus()
  renameInput.value?.select()
}

function commitRename(restoreFocus = false) {
  const target = renamingTerm.value
  if (!target) return
  const term = (terms.value[target.path] ?? []).find(item => item.key === target.key)
  const label = sanitizeTerminalTitle(renameValue.value)
  if (term && label) {
    term.label = label
    term.pinned = true
    if (term.id !== undefined) syncSessionName(term.id, term.label, 'manual')
    save()
  }
  renamingTerm.value = null
  if (restoreFocus) void workspace.focusCurrent()
}

function cancelRename(restoreFocus = false) {
  renamingTerm.value = null
  if (restoreFocus) void workspace.focusCurrent()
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

function startTermResize(event: PointerEvent) {
  if (event.button !== 0) return
  event.preventDefault()
  draggingResizer.value = 'term'
  const startX = event.clientX
  const pane = (event.currentTarget as HTMLElement).closest('.term-pane')
  const startWidth = pane?.getBoundingClientRect().width || termPaneWidth.value
  const maximum = Math.max(240, Math.min(460, window.innerWidth * 0.46))
  let frame: number | undefined
  let clientX = startX
  const commit = () => {
    frame = undefined
    termPaneWidth.value = Math.round(clamp(startWidth + startX - clientX, 160, maximum))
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
    localStorage.setItem(TERM_PANE_WIDTH_KEY, String(termPaneWidth.value))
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

function startTermStackResize(event: PointerEvent) {
  if (event.button !== 0) return
  event.preventDefault()
  const splitter = event.currentTarget as HTMLElement
  const stack = splitter.closest('.term-stack') as HTMLElement | null
  if (!stack) return
  const stackRect = stack.getBoundingClientRect()
  if (!stackRect.height) return
  const splitterHeight = splitter.getBoundingClientRect().height || 5
  const viewportHeight = window.visualViewport?.height || window.innerHeight
  const maximum = termListRatioLimit(stackRect.top, stackRect.height, splitterHeight, viewportHeight)
  draggingResizer.value = 'term-stack'
  const startY = event.clientY
  const startRatio = termListRatio.value
  const move = (moveEvent: PointerEvent) => {
    const desired = startRatio + ((moveEvent.clientY - startY) / stackRect.height) * 100
    termListRatio.value = Math.round(clamp(desired, MIN_TERM_LIST_RATIO, maximum))
  }
  const finish = () => {
    draggingResizer.value = ''
    localStorage.setItem(TERM_LIST_RATIO_KEY, String(termListRatio.value))
    window.removeEventListener('pointermove', move)
    window.removeEventListener('pointerup', finish)
    window.removeEventListener('pointercancel', finish)
  }
  window.addEventListener('pointermove', move)
  window.addEventListener('pointerup', finish)
  window.addEventListener('pointercancel', finish)
}

function resetTermStackRatio() {
  termListRatio.value = DEFAULT_TERM_LIST_RATIO
  localStorage.setItem(TERM_LIST_RATIO_KEY, String(DEFAULT_TERM_LIST_RATIO))
}

async function probeActiveHead() {
  if (!sessionReady.value) return
  const project = activeGitProject.value
  if (!project || document.hidden || project.gitNoRepo || !project.gitLoaded) return
  if (headProbeInFlight) return
  headProbeInFlight = true
  try {
    const response = await api(`/api/head?path=${encodeURIComponent(project.path)}`)
    if (!response.ok || activePath.value !== project.path) return
    const data = await response.json() as { hash?: string | null; branch?: string | null }
    const hash = typeof data.hash === 'string' ? data.hash : null
    const branch = typeof data.branch === 'string' ? data.branch : null
    if (hash !== project.headHash || branch !== project.branch) {
      await refreshGit(project, false)
    }
  } catch {
    // 轻量探测失败时保持现状，30 秒完整刷新会兜底。
  } finally {
    headProbeInFlight = false
  }
}

function refreshWhenVisible() {
  if (!sessionReady.value) {
    if (sessionError.value && !document.hidden) void initializeSession()
    return
  }
  if (document.hidden) {
    save()
    return
  }
  resumeLocalSessionSync()
  refreshActive(false)
}

function handleBrowserOnline() {
  if (!sessionReady.value) {
    if (sessionError.value) void initializeSession()
    return
  }
  resumeLocalSessionSync()
}

function saveBeforeLeave() {
  save()
}

// 切换终端时保持后台 WebSocket 连接。Codex 等全屏 TUI 依赖持续输出增量，
// 断线后只重放截断的历史无法还原静态区域，输入框会消失。
watch(activePath, async path => {
  closeTermMenu()
  cancelRename()
  ensureHistoryFilter(path)
  diffData.value = null
  diffError.value = ''
  expandedCommits.value = {}
  commitDetails.value = {}
  abortCommitRequests()
  if (path) localStorage.setItem(ACTIVE_PATH_KEY, path)
  else localStorage.removeItem(ACTIVE_PATH_KEY)
  scheduleProjectSync()
  const project = activeGitProject.value
  if (project) void refreshGit(project, false)
  await nextTick()
  if (activeTerm.value) revealTermItem(activeTerm.value)
  fitVisibleTerminals()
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

function workspaceEntities(): WorkspaceEntities {
  return {
    projectIds: projects.value.map(project => project.path),
    terminalIdsByProject: Object.fromEntries(projects.value.map(project => [
      project.path,
      (terms.value[project.path] ?? []).map(term => term.key),
    ])),
  }
}

function registerWorkspaceFocusElement(key: string, element: unknown) {
  if (element instanceof HTMLElement) workspaceFocusElements.set(key, element)
  else workspaceFocusElements.delete(key)
}

function setSettingsButton(element: unknown) {
  settingsButton.value = element instanceof HTMLButtonElement ? element : null
  registerWorkspaceFocusElement('overlay:trigger-settings', element)
}

function setSettingsBackButton(element: unknown) {
  settingsBackButton.value = element instanceof HTMLButtonElement ? element : null
  registerWorkspaceFocusElement('overlay:active-back', element)
}

function setSettingsCloseButton(element: unknown) {
  registerWorkspaceFocusElement('overlay:settings-close', element)
}

function setSettingsModal(element: unknown) {
  settingsModal.value = element instanceof HTMLElement ? element : null
  registerWorkspaceFocusElement('overlay:settings-dialog', element)
}

function setShortcutManagerButton(element: unknown) {
  shortcutManagerButton.value = element instanceof HTMLButtonElement ? element : null
  registerWorkspaceFocusElement('overlay:shortcut-manager', element)
}

function setShowQrButton(element: unknown) {
  showQrButton.value = element instanceof HTMLButtonElement ? element : null
  registerWorkspaceFocusElement('overlay:show-qr', element)
}

function setTermListElement(element: unknown) {
  termListElement.value = element instanceof HTMLDivElement ? element : null
  registerWorkspaceFocusElement('terminal-list:empty', element)
}

function setTermMenuElement(element: unknown) {
  registerWorkspaceFocusElement('overlay:term-menu', element)
}

function setTermMenuFirstItem(element: unknown) {
  registerWorkspaceFocusElement('overlay:term-menu-first', element)
}

function focusableModalElements(): HTMLElement[] {
  const modal = settingsModal.value
  if (!modal) return []
  return Array.from(modal.querySelectorAll<HTMLElement>(
    'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex]:not([tabindex="-1"])',
  )).filter(isFocusableAndVisible)
}

function onSettingsModalKeydown(event: KeyboardEvent) {
  if (event.key !== 'Tab') return
  const elements = focusableModalElements()
  if (!elements.length) {
    event.preventDefault()
    settingsModal.value?.focus()
    return
  }
  const first = elements[0]!
  const last = elements[elements.length - 1]!
  const active = document.activeElement
  if (event.shiftKey && (active === first || !settingsModal.value?.contains(active))) {
    event.preventDefault()
    last.focus()
  } else if (!event.shiftKey && (active === last || !settingsModal.value?.contains(active))) {
    event.preventDefault()
    first.focus()
  }
}

function onTermMenuKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    closeTermMenu()
    return
  }
  if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return
  const menu = workspaceFocusElements.get('overlay:term-menu')
  if (!menu) return
  const items = Array.from(menu.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'))
  if (!items.length) return
  event.preventDefault()
  const current = items.indexOf(document.activeElement as HTMLButtonElement)
  let next = 0
  if (event.key === 'ArrowDown') next = (current + 1 + items.length) % items.length
  else if (event.key === 'ArrowUp') next = (current - 1 + items.length) % items.length
  else if (event.key === 'End') next = items.length - 1
  items[next]?.focus()
}

function isFocusableAndVisible(element: HTMLElement | null): element is HTMLElement {
  return !!element
    && element.isConnected
    && !(element as HTMLButtonElement).disabled
    && element.getClientRects().length > 0
}

function focusElement(element: HTMLElement | null): boolean {
  if (!isFocusableAndVisible(element)) return false
  element.focus({ preventScroll: true })
  return document.activeElement === element
}

function registerFocusEvent(event: FocusEvent): HTMLElement | null {
  const target = event.target
  if (!(target instanceof HTMLElement)) return null
  const keyed = target.closest<HTMLElement>('[data-workspace-focus-key]')
  if (keyed?.dataset.workspaceFocusKey) {
    registerWorkspaceFocusElement(keyed.dataset.workspaceFocusKey, keyed)
    return keyed
  }
  return null
}

function parseFocusRegion(value: string | undefined): FocusRegion | null {
  if (value === 'changes' || value === 'terminal' || value === 'terminalList' || value === 'project') {
    return value
  }
  return null
}

function defaultFocusKey(region: FocusRegion): string {
  if (region === 'project') {
    return activePath.value ? `project:${activePath.value}` : 'project:open'
  }
  if (region === 'changes') return 'changes:zone-toggle'
  if (region === 'terminal') return 'terminal:input'
  return activePath.value
    ? `terminal-list:${activePath.value}:${activeTerm.value}`
    : 'terminal-list:empty'
}

function onWorkspaceFocusIn(event: FocusEvent) {
  if (workspace.state.value.overlay || settings.value) return
  const target = event.target
  if (!(target instanceof HTMLElement)) return
  const regionElement = target.closest<HTMLElement>('[data-workspace-focus-region]')
  const region = parseFocusRegion(regionElement?.dataset.workspaceFocusRegion)
  if (!region) return
  const keyed = registerFocusEvent(event)
  const key = keyed?.dataset.workspaceFocusKey || defaultFocusKey(region)
  workspace.dispatch({
    type: 'focus/set',
    target: {
      key,
      region,
      kind: region === 'project'
        ? 'project'
        : region === 'terminalList'
          ? 'terminal-list-item'
          : region === 'terminal'
            ? 'terminal-input'
            : 'changes',
    },
  })
}

async function focusWorkspaceTarget(target: WorkspaceFocusTarget): Promise<boolean> {
  await nextTick()
  let element = workspaceFocusElements.get(target.key) ?? null
  if (target.kind === 'terminal-input' && !element) {
    const keyed = workspaceFocusElements.get(target.key)
    element = keyed ?? null
  }
  if (target.kind === 'diff' && !isFocusableAndVisible(element)) {
    if (diffPanel.value?.focusPrimary()) return true
  }
  if (target.kind === 'terminal-input' && !isFocusableAndVisible(element)) {
    const term = (terms.value[activePath.value] ?? []).find(item => item.key === activeTerm.value)
    element = term?.terminal?.textarea ?? null
  }
  if (target.kind === 'terminal-list-item' && !isFocusableAndVisible(element)) {
    const fallback = activePath.value
      ? workspaceFocusElements.get(`terminal-list:${activePath.value}:${activeTerm.value}`)
      : null
    element = fallback ?? null
  }
  if (target.key === 'overlay:term-menu-first' && !isFocusableAndVisible(element)) {
    const menu = workspaceFocusElements.get('overlay:term-menu')
    element = menu?.querySelector<HTMLElement>('[role="menuitem"]:not(:disabled)') ?? null
  }
  if (target.kind === 'overlay' && !isFocusableAndVisible(element)) {
    element = settingsModal.value
  }
  if (!isFocusableAndVisible(element) && target.region === 'changes') {
    element = workspaceFocusElements.get('changes:zone-toggle') ?? null
  }
  if (!isFocusableAndVisible(element) && target.region === 'project') {
    element = workspaceFocusElements.get(`project:${activePath.value}`)
      ?? workspaceFocusElements.get('project:open')
      ?? null
  }
  return focusElement(element)
}

function shouldFocusTerminalInput(term: Term): boolean {
  const state = workspace.state.value
  return !state.overlay
    && state.focus.region === 'terminal'
    && state.currentView === 'terminal'
    && state.currentProjectId === term.path
    && state.currentTerminalByProject[term.path] === term.key
}


function shortcutInputBlocked(target: EventTarget | null) {
  if (!(target instanceof Element)) return false
  if (target.closest('.terminal-host')) return false
  if (target.closest('[role="menu"], [role="dialog"]')) return true
  return !!target.closest(
    'input, textarea, select, [contenteditable=""], [contenteditable="true"], [role="textbox"]',
  )
}

function executeShortcutAction(actionId: ShortcutActionId) {
  switch (actionId) {
    case 'terminal.previous':
      void switchShortcutTerminal(-1)
      break
    case 'terminal.next':
      void switchShortcutTerminal(1)
      break
    case 'project.previous':
      void switchShortcutProject(-1)
      break
    case 'project.next':
      void switchShortcutProject(1)
      break
    case 'terminal.new':
      void newTerm()
      break
    case 'terminal.close':
      void closeSelectedTermByShortcut()
      break
    case 'focus.next':
      workspace.dispatch({ type: 'focus/move', direction: 1 })
      break
    case 'focus.previous':
      workspace.dispatch({ type: 'focus/move', direction: -1 })
      break
    case 'terminal.moveUp':
      void moveSelectedTerm(-1)
      break
    case 'terminal.moveDown':
      void moveSelectedTerm(1)
      break
    case 'change.previous':
      navigateChange('prev')
      break
    case 'change.next':
      navigateChange('next')
      break
  }
}

function onShortcutKeydownCapture(event: KeyboardEvent) {
  const recording = recordingShortcut.value
  if (recording) {
    handleShortcutRecordingKey(event, recording)
    return
  }
  if (settings.value
    || shortcutConflictPrompt.value
    || termMenu.value
    || renamingTerm.value
    || folderBusy.value) return
  if (event.defaultPrevented
    || event.isComposing
    || event.keyCode === 229
    || shortcutInputBlocked(event.target)) return

  const match = findShortcutMatch(shortcutConfig.value, event)
  if (!match) return
  const action = getShortcutActionDefinition(match.actionId)
  event.preventDefault()
  event.stopPropagation()
  event.stopImmediatePropagation()
  if (event.repeat && !action.repeatable) return
  executeShortcutAction(match.actionId)
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && settings.value) {
    event.preventDefault()
    if (shortcutConflictPrompt.value) {
      cancelPromptedShortcut()
      return
    }
    if (shortcutResetConfirming.value) {
      clearShortcutResetConfirmation()
      setShortcutMessage('')
      return
    }
    if (settingsView.value !== 'settings') void backToSettings()
    else closeSettings()
    return
  }
  if (event.key === 'Escape' && termMenu.value) {
    closeTermMenu()
    return
  }
  if (event.altKey
    && !event.ctrlKey
    && !event.metaKey
    && event.key === 'ArrowLeft'
    && mainView.value === 'diff') {
    event.preventDefault()
    closeDiff()
  }
}

function cleanup() {
  disposeNotify()
  clearInterval(refreshTimer)
  clearInterval(headProbeTimer)
  clearInterval(heartbeatTimer)
  clearInterval(localSessionResyncTimer)
  clearLocalSessionResyncFallback()
  stopSettingsPolling()
  closeLocalSessionEventsSocket()
  window.clearTimeout(remoteUrlCopiedTimer)
  window.clearTimeout(firewallCommandCopiedTimer)
  window.clearTimeout(projectSyncTimer)
  window.clearTimeout(shortcutResetTimer)
  endingTermKeys.clear()
  for (const state of sessionNameSyncStates.values()) {
    if (state.timer !== undefined) window.clearTimeout(state.timer)
  }
  sessionNameSyncStates.clear()
  stopProjectDragAutoScroll()
  stopTermDragAutoScroll()
  window.removeEventListener('keydown', onShortcutKeydownCapture, true)
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('focus', refreshWhenVisible)
  window.removeEventListener('pagehide', saveBeforeLeave)
  window.removeEventListener('online', handleBrowserOnline)
  document.removeEventListener('focusin', onWorkspaceFocusIn, true)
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

onMounted(async () => {
  window.addEventListener('keydown', onShortcutKeydownCapture, true)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('focus', refreshWhenVisible)
  window.addEventListener('pagehide', saveBeforeLeave)
  window.addEventListener('online', handleBrowserOnline)
  document.addEventListener('focusin', onWorkspaceFocusIn, true)
  document.addEventListener('visibilitychange', refreshWhenVisible)
  headProbeTimer = window.setInterval(probeActiveHead, 2_000)
  localSessionResyncTimer = window.setInterval(() => {
    if (sessionReady.value && !document.hidden) requestLocalSessionResync()
  }, 10_000)
  heartbeatTimer = window.setInterval(() => {
    for (const list of Object.values(terms.value)) {
      for (const term of list) {
        if (term.socket?.readyState === WebSocket.OPEN) {
          term.socket.send(JSON.stringify({ type: 'heartbeat' }))
        }
      }
    }
  }, 10_000)
  void restoreWallpaper()
  await initializeSession()
})

refreshTimer = window.setInterval(() => {
  if (!sessionReady.value) return
  const project = activeGitProject.value
  if (project && !document.hidden) void refreshGit(project, false)
}, 30_000)
</script>

<template>
  <div v-if="hasWallpaper" class="app-wallpaper" aria-hidden="true">
    <img :src="wallpaperUrl" alt="" draggable="false" />
  </div>
  <main class="app-shell" :class="{ 'wallpaper-mode': hasWallpaper }" :style="[glassStyle, terminalFontStyle]">
    <header class="topbar">
      <div class="brand">
        <span class="brand-mark" aria-hidden="true"><svg :viewBox="BRAND_MARK_VIEWBOX" focusable="false"><g fill="none" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" :r="BRAND_MARK.outerRadius" :stroke="BRAND_MARK_COLORS.amber" stroke-width="1.25" /><polygon :points="BRAND_MARK.starUp" :stroke="BRAND_MARK_COLORS.crimson" stroke-width="1.35" /><polygon :points="BRAND_MARK.starDown" :stroke="BRAND_MARK_COLORS.crimson" stroke-width="1.35" /><circle cx="12" cy="12" :r="BRAND_MARK.coreRadius" :stroke="BRAND_MARK_COLORS.amber" stroke-width="1" /></g></svg></span>
        <span>本机工作台</span>
      </div>
      <div
        ref="projectTabsElement"
        class="project-tabs"
        data-workspace-focus-region="project"
        :aria-label="'项目'"
        :aria-keyshortcuts="focusNavigationAriaShortcuts"
        @dragenter="onProjectListDragOver"
        @dragover="onProjectListDragOver"
        @dragleave="onProjectListDragLeave"
        @drop="onProjectListDrop"
      >
        <button
          v-for="(p, index) in projects"
          :key="p.path"
          type="button"
          class="project-tab"
          :class="[{ active: activePath === p.path, dragging: projectDrag?.path === p.path }, projectDropClass(index)]"
          draggable="true"
          :data-project-path="p.path"
          :data-workspace-focus-key="`project:${p.path}`"
          :ref="el => registerWorkspaceFocusElement(`project:${p.path}`, el)"
          :aria-current="activePath === p.path ? 'page' : undefined"
          :aria-keyshortcuts="projectTabAriaShortcuts"
          @click="selectProject(p.path, 'pointer')"
          @dragstart="startProjectDrag($event, p)"
          @dragend="endProjectDrag"
        >
          <span class="folder-icon" aria-hidden="true">▰</span>
          {{ p.name }}
          <span class="tab-close" draggable="false" @click.stop="closeProject(p.path)">×</span>
        </button>
        <button class="open-button" type="button" data-workspace-focus-key="project:open" :ref="el => registerWorkspaceFocusElement('project:open', el)" :disabled="folderBusy" :title="folderBusy ? '选择中…' : '打开文件夹'" :aria-label="folderBusy ? '选择中…' : '打开文件夹'" :aria-busy="folderBusy" @click="openPicker"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="M3.5 7.5A1.5 1.5 0 0 1 5 6h4l2 2h8a1.5 1.5 0 0 1 1.5 1.5v8A1.5 1.5 0 0 1 19 19H5a1.5 1.5 0 0 1-1.5-1.5z" /><path d="M12 11v5M9.5 13.5h5" /></svg></button>
      </div>
      <p class="visually-hidden" aria-live="polite" aria-atomic="true">{{ projectOrderAnnouncement }}</p>
      <div class="local-state"><i></i>{{ remoteServiceInfo?.lanEnabled ? '局域网监听' : '仅本机' }}<span v-if="remoteServiceInfo?.pin" class="local-pin" title="远程终端配对 PIN">PIN <code>{{ remoteServiceInfo.pin }}</code></span></div>
      <button :ref="setSettingsButton" class="settings-button" title="设置" aria-label="打开设置" @click="openSettings">⚙</button>
    </header>
    <section v-if="activeProject" class="workspace" :class="{hasDiff:mainView==='diff'}" :style="workspaceStyle" :aria-keyshortcuts="focusNavigationAriaShortcuts"><aside class="git-pane" data-workspace-focus-region="changes">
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
            <button class="zone-toggle" type="button" data-workspace-focus-key="changes:zone-toggle" :ref="el => registerWorkspaceFocusElement('changes:zone-toggle', el)" :aria-expanded="!changesCollapsed" aria-label="展开或收起更改" @click="changesCollapsed = !changesCollapsed">
              <span class="zone-chevron" :class="{ collapsed: changesCollapsed }">›</span>
            </button>
            <span class="zone-title">更改</span>
            <span class="zone-count">{{ totalChanges }}</span>
            <span class="zone-spacer"></span>
          </header>
          <GitChanges
            :changes="gitFiles"
            :staged="stagedFiles"
            :flat="flatChanges"
            :selected-key="selection?.key ?? ''"
            :loading="gitLoading"
            :error="activeGitProject?.gitError ?? ''"
            :no-repo="!!activeGitProject?.gitNoRepo"
            :project-path="activeProject.path"
            :action-busy="gitActionBusy"
            :action-feedback="gitActionFeedback"
            :run-action="runGitAction"
            :run-batch="runGitBatchAction"
            @select="selectWorktreeFile"
            @navigate="navigateChange"
            @refresh="refreshActive(true)"
          />
        </section>
        <div class="sc-splitter" :class="{ dragging: draggingResizer === 'stack' }" title="拖动调整更改与提交图高度，双击恢复默认" @pointerdown="startStackResize" @dblclick="resetStackRatio"></div>
        <section class="sc-zone sc-history-zone" :class="{ collapsed: historyCollapsed }">
          <header class="sc-zone-head">
            <button class="zone-toggle" type="button" data-workspace-focus-key="changes:history-toggle" :aria-expanded="!historyCollapsed" aria-label="展开或收起提交图" @click="historyCollapsed = !historyCollapsed">
              <span class="zone-chevron" :class="{ collapsed: historyCollapsed }">›</span>
            </button>
            <span class="zone-title">提交图</span>
            <span class="zone-count">{{ timeline.length }}</span>
            <span class="zone-spacer"></span>
            <GitBranchFilter
              :refs="activeGitProject?.refs ?? emptyRefs"
              :model-value="historyFilter"
              @update:model-value="setHistoryFilter"
            />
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
            :first-parent="historyFilter.firstParent"
            :empty-hint="historyEmptyHint"
            @toggle="toggleCommit"
            @select-file="selectCommitFile"
            @load-more="loadMoreHistory"
            @refresh="refreshHistory"
          />
        </section>
      </div>
      <div class="git-resizer" :class="{ dragging: draggingResizer === 'git' }" title="拖动调整源代码管理宽度" @pointerdown="startGitResize"></div>
    </aside>
      <section class="main-pane" data-workspace-focus-region="terminal"><div class="main-tabs"><button class="main-tab" data-workspace-focus-key="terminal:tab" :class="{active:mainView==='terminal'}" @click="showTerminalView"><span>›_</span> 终端</button><button v-if="selection" class="main-tab diff-tab" data-workspace-focus-key="diff:tab" :class="{active:mainView==='diff'}" @click="showDiffView"><span>↔</span><span class="main-tab-name" :title="selection?.file.path">{{selection.file.path}}</span><i class="tab-x" @click.stop="closeDiff()">×</i></button><div v-if="mainView==='terminal'" class="terminal-actions"><span class="connection" :class="{online:connected}"><i></i>{{connected?'已连接':'未连接'}}</span><button v-if="selectedTerm" class="end-action" :title="shortcutActionTitle('结束终端', 'terminal.close')" :aria-keyshortcuts="shortcutAria('terminal.close')" @click="endTerm(selectedTerm!)">结束终端</button></div></div>
        <div class="terminal-pane" v-show="mainView==='terminal'">
          <div class="terminal-hosts" :class="{ split: !!activeSplitTermKey }"><div v-for="t in Object.values(terms).flat()" :key="t.key" :ref="el=>t.host=el as HTMLDivElement" class="terminal-host" :class="{ visible: isTermVisible(t), 'primary-pane': activeTerm===t.key }" :style="{ order: activeTerm===t.key ? 0 : 1 }" @focusin="onTerminalFocus(t)" @contextmenu.prevent.stop="openTermMenu($event,t)"></div><div v-if="!currentTerms.length" class="terminal-empty" tabindex="-1" role="region" aria-label="当前项目没有终端" data-workspace-focus-key="terminal:empty" :ref="el => registerWorkspaceFocusElement('terminal:empty', el)"><span class="prompt">›_</span><h2>从终端开始</h2><p>在 <code>{{activeProject.path}}</code> 中运行 Codex、Git 或其他本机命令。</p><button :title="shortcutActionTitle('新建终端', 'terminal.new')" :aria-keyshortcuts="shortcutAria('terminal.new')" @click="newTerm">＋ 新建终端</button></div></div>
          <div class="terminal-status">
            <span class="terminal-status-detail">
              <i></i>
              <span v-if="selectedTerm?.connectionError" class="terminal-status-error" :title="selectedTerm.connectionError">{{ selectedTerm.connectionError }}</span>
              <template v-else>{{ selectedTerm?.status === 'connected' ? 'PTY 已就绪' : selectedTerm?.status === 'connecting' ? '正在连接…' : '等待终端' }}</template>
            </span>
            <span>{{ selectedTerm?.label ?? '无活动终端' }}</span>
          </div>
        </div>
        <DiffPanel ref="diffPanel" v-show="mainView==='diff'" :diff="diffData" :loading="diffLoading" :error="diffError" :title="selection?.commitHash ? selection.file.path : selection?.file.path" :subtitle="selection?.commitHash ? `${selection.commitTitle} · ${selection.commitSubtitle}` : selection?.file.origPath ? `${selection.file.origPath} → ${selection.file.path}` : undefined" @back="closeDiff" @retry="retryDiff" />
      </section>
      <aside class="term-pane" data-workspace-focus-region="terminalList">
        <div class="pane-heading">
          <span>终端</span>
          <button class="add-term" :title="shortcutActionTitle('新建终端', 'terminal.new')" :aria-label="shortcutActionTitle('新建终端', 'terminal.new')" :aria-keyshortcuts="shortcutAria('terminal.new')" @click="newTerm">＋</button>
        </div>
        <p class="visually-hidden" aria-live="polite" aria-atomic="true">{{ termOrderAnnouncement }}</p>
        <div class="term-stack" :style="termStackStyle">
          <div :ref="setTermListElement" class="term-list" tabindex="-1" :aria-label="currentTerms.length ? '终端列表' : '当前项目没有终端'" data-workspace-focus-key="terminal-list:empty" :class="{ 'term-dragging': !!termDrag }" @dragenter="onTermListDragOver" @dragover="onTermListDragOver" @dragleave="onTermListDragLeave" @drop="onTermListDrop">
            <div
              v-for="(t,index) in currentTerms"
              :key="t.key"
              class="term-item"
              :class="[{selected:activeTerm===t.key, 'split-pane':activeSplitTermKey===t.key, dragging:termDrag?.key===t.key, renaming:renamingTerm?.path===t.path && renamingTerm?.key===t.key}, termDropClass(index)]"
              role="button"
              tabindex="0"
              :draggable="!(renamingTerm?.path===t.path && renamingTerm?.key===t.key)"
              :aria-label="`${t.label}，${t.connectionError ?? terminalStatusText(t.status)}，第 ${index+1} 个终端`"
              :title="t.connectionError"
              :data-term-key="t.key"
              :data-workspace-focus-key="`terminal-list:${activePath}:${t.key}`"
              :ref="el => registerWorkspaceFocusElement(`terminal-list:${activePath}:${t.key}`, el)"
              :aria-current="activeTerm === t.key ? 'true' : undefined"
              :aria-keyshortcuts="terminalItemAriaShortcuts"
              @click="selectTerm(t, 'pointer')"
              @keydown.enter.prevent="selectTerm(t, 'keyboard')"
              @keydown.space.prevent="selectTerm(t, 'keyboard')"
              @contextmenu.prevent.stop="openTermMenu($event,t)"
              @dragstart="startTermDrag($event, t)"
              @dragend="endTermDrag"
            >
              <span class="terminal-icon">›_</span>
              <span class="term-copy">
                <input
                  v-if="renamingTerm?.path===t.path && renamingTerm?.key===t.key"
                  :ref="setRenameInput"
                  v-model="renameValue"
                  class="term-rename-input"
                  aria-label="终端名称"
                  @click.stop
                  @contextmenu.stop
                  @keydown.enter.stop.prevent="commitRename(true)"
                  @keydown.esc.stop.prevent="cancelRename(true)"
                  @blur="commitRename(false)"
                />
                <TermTitle v-else :key="terminalFontSize" :label="t.label" :max-graphemes="termTitleDisplayLength" />
              </span>
              <span class="term-grip" title="拖动调整顺序" aria-hidden="true">⠿</span>
              <i :class="t.status"></i>
              <span class="term-number">{{String(index+1).padStart(2,'0')}}</span>
            </div>
          </div>
          <div class="term-splitter" :class="{ dragging: draggingResizer === 'term-stack' }" title="拖动调整终端列表与新建终端区域高度，双击恢复默认" @pointerdown="startTermStackResize" @dblclick="resetTermStackRatio"></div>
          <section class="term-create-zone" aria-label="新建终端">
            <button class="new-term-row" data-workspace-focus-key="terminal-list:new" :title="shortcutActionTitle('新建终端', 'terminal.new')" :aria-keyshortcuts="shortcutAria('terminal.new')" @click="newTerm"><span>＋</span> 新建终端</button>
            <div class="term-note">
              <span class="note-dot"></span>每个终端独立运行<br>
              <span class="note-indent">切换项目不会结束进程</span>
            </div>
          </section>
        </div>
        <div class="term-resizer" :class="{ dragging: draggingResizer === 'term' }" title="拖动调整终端列表宽度" @pointerdown="startTermResize"></div>
      </aside>
    </section>
    <section v-else class="no-project"><div class="welcome-mark">⌘</div><h1>先打开一个文件夹</h1><p>选择本机项目目录。终端将在该目录中启动，Git 变更也会显示在工作区。</p><button class="primary" :disabled="folderBusy" @click="openPicker">{{ folderBusy ? '正在等待系统选择…' : '打开文件夹' }}</button><div class="home-hint">默认从 <code>{{ homeLabel }}</code> 开始。其他目录可在本机明确授权。</div></section>
    <div v-if="settings" class="modal-backdrop" @click.self="closeSettings">
      <section :ref="setSettingsModal" class="folder-modal settings-modal" tabindex="-1" @keydown="onSettingsModalKeydown" :class="{ 'is-lan-share-view': settingsView === 'lan-connect', 'is-shortcuts-view': settingsView === 'shortcuts' }" role="dialog" aria-modal="true" aria-labelledby="settings-dialog-title">
        <header v-if="settingsView === 'settings'" class="settings-header">
          <h2 id="settings-dialog-title">设置</h2>
          <button :ref="setSettingsCloseButton" class="modal-close" type="button" data-workspace-focus-key="overlay:settings-close" aria-label="关闭设置" @click="closeSettings">×</button>
        </header>
        <header v-else class="settings-header settings-subview-header">
          <button :ref="setSettingsBackButton" class="settings-back-button" type="button" data-workspace-focus-key="overlay:active-back" aria-label="返回设置" title="返回设置" @click="backToSettings">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="M14.5 5.5 8 12l6.5 6.5" /></svg>
          </button>
          <h2 id="settings-dialog-title">{{ settingsView === 'lan-connect' ? '连接新设备' : '键盘快捷键' }}</h2>
          <button :ref="setSettingsCloseButton" class="modal-close" type="button" data-workspace-focus-key="overlay:settings-close" aria-label="关闭设置" @click="closeSettings">×</button>
        </header>

        <div v-if="settingsView === 'lan-connect'" class="lan-share-view">
          <template v-if="remoteServiceInfo?.lanEnabled">
            <template v-if="activeRemoteAddress">
              <div class="lan-link-row">
                <span class="lan-link-label">链接地址</span>
                <a class="lan-link-url" :href="activeRemoteAddress.url" :title="activeRemoteAddress.url" target="_blank" rel="noopener noreferrer">{{ activeRemoteAddress.url }}</a>
                <button
                  class="lan-copy-button"
                  :class="remoteCopyState"
                  type="button"
                  :aria-label="remoteCopyState === 'copied' ? '链接地址已复制' : remoteCopyState === 'failed' ? '复制失败' : '复制链接地址'"
                  @click="copyRemoteUrl"
                >{{ remoteCopyState === 'copied' ? '已复制' : remoteCopyState === 'failed' ? '复制失败' : '复制' }}</button>
              </div>

              <div v-if="remoteServiceInfo.firewallCommand" class="lan-firewall-guidance">
                <p>Windows 设备无法连接时，可在管理员 PowerShell 中运行此命令放行 TCP {{ remoteServiceInfo.lanPort }}。</p>
                <div class="lan-firewall-command">
                  <code>{{ remoteServiceInfo.firewallCommand }}</code>
                  <button
                    class="lan-copy-button"
                    :class="firewallCopyState"
                    type="button"
                    :aria-label="firewallCopyState === 'copied' ? '防火墙命令已复制' : firewallCopyState === 'failed' ? '复制失败' : '复制防火墙命令'"
                    @click="copyFirewallCommand"
                  >{{ firewallCopyState === 'copied' ? '已复制' : firewallCopyState === 'failed' ? '复制失败' : '复制命令' }}</button>
                </div>
              </div>

              <label v-if="remoteAddresses.length > 1" class="lan-network-row" for="lan-network-select">
                <span>网络地址</span>
                <select id="lan-network-select" :value="activeRemoteAddress.url" @change="selectRemoteUrl">
                  <option v-for="(address, index) in remoteAddresses" :key="address.url" :value="address.url">{{ address.interface || `网络 ${index + 1}` }}</option>
                </select>
              </label>

              <div class="lan-qr-row">
                <div class="lan-qr-frame" :class="{ loading: !remoteQrDataUrl && !remoteQrError, failed: !!remoteQrError }">
                  <img v-if="remoteQrDataUrl" :src="remoteQrDataUrl" :alt="`打开 ${activeRemoteAddress.url} 的二维码`" width="220" height="220" />
                  <span v-else-if="remoteQrError">{{ remoteQrError }}</span>
                  <span v-else>正在生成二维码…</span>
                </div>
                <p>用手机或平板扫码打开远程终端，然后在设备上输入配对 PIN。</p>
              </div>

              <div class="lan-share-meta">
                <span v-if="remoteServiceInfo.pin" class="lan-share-pin">配对 PIN <code>{{ remoteServiceInfo.pin }}</code></span>
                <a v-if="lanUsesHttps && remoteServiceInfo.certificateUrl" :href="remoteServiceInfo.certificateUrl" download>下载 CA 证书</a>
                <button v-if="lanUsesHttps && remoteServiceInfo.certificateUrl && remoteServiceInfo.caTrustAvailable" type="button" class="ca-trust-button" :disabled="caTrustBusy" @click="trustLocalCa">{{ caTrustBusy ? '正在安装…' : '在本机信任 CA' }}</button>
              </div>
              <p v-if="caTrustMessage" class="lan-share-note" role="status">{{ caTrustMessage }}</p>
              <p v-if="lanUsesHttps" class="lan-share-note">首次访问时，远程设备需要安装并信任本地 CA 证书；配对 PIN 仅用于换取本次服务有效的会话令牌。</p>
              <p v-else class="lan-share-note warning">当前使用明文 HTTP / WS，PIN、会话令牌和终端内容不会加密，仅应在可信局域网使用。</p>
            </template>
            <div v-else class="lan-share-empty">
              <strong>未找到可用的局域网地址</strong>
              <span>请确认电脑已连接 Wi-Fi 或以太网，然后返回设置重试。</span>
            </div>
          </template>
          <div v-else class="lan-share-empty">
            <strong>{{ remoteServiceInfo ? '局域网访问已关闭' : '正在读取局域网访问状态…' }}</strong>
            <span v-if="remoteServiceInfo">返回设置重新开启后，即可生成连接二维码。</span>
          </div>
        </div>

        <div
          v-else-if="settingsView === 'shortcuts'"
          class="shortcut-settings-view"
          @click.capture="onShortcutViewClickCapture"
        >
          <div class="shortcut-intro">
            <p id="shortcut-help">点击任一键位槽，然后按下包含 Ctrl、Alt 或 Meta 的组合键，或直接按 F1–F24。每个动作的两个槽位会同时生效。</p>
            <p class="shortcut-reservation-note">浏览器或系统保留的组合键可能无法被网页截获；Ctrl+Q、F6 及 Shift+F6 的实际行为取决于当前浏览器和操作系统，可为同一动作设置第二个槽位作为替代。</p>
          </div>

          <p class="shortcut-message" :class="{ error: shortcutMessageError }" role="status" aria-live="polite">{{ shortcutMessage || ' ' }}</p>

          <section
            v-for="group in shortcutGroups"
            :key="group.id"
            class="shortcut-group"
            :aria-labelledby="`shortcut-group-${group.id}`"
          >
            <h3 :id="`shortcut-group-${group.id}`" class="shortcut-group-title">{{ group.label }}</h3>
            <ul class="shortcut-list">
              <li v-for="action in group.actions" :key="action.id" class="shortcut-item">
                <div class="shortcut-row">
                  <div class="shortcut-copy">
                    <strong>{{ action.label }}</strong>
                    <span>{{ action.description }}</span>
                  </div>
                  <div class="shortcut-slots" role="group" :aria-label="`${action.label}快捷键`">
                    <button
                      v-for="slotIndex in SHORTCUT_SLOTS"
                      :key="`${action.id}:${slotIndex}`"
                      type="button"
                      class="shortcut-slot"
                      :class="{ recording: isShortcutRecording(action.id, slotIndex) }"
                      :aria-label="shortcutSlotAria(action.id, slotIndex)"
                      aria-describedby="shortcut-help"
                      :data-shortcut-action="action.id"
                      :data-shortcut-slot="slotIndex"
                      @click="beginShortcutRecording(action.id, slotIndex)"
                      @keydown.enter.stop.prevent="beginShortcutRecording(action.id, slotIndex)"
                      @keydown.space.stop.prevent="beginShortcutRecording(action.id, slotIndex)"
                    >
                      <template v-if="isShortcutRecording(action.id, slotIndex)">
                        <span class="shortcut-recording-dot" aria-hidden="true"></span>
                        <span>请按组合键…</span>
                      </template>
                      <template v-else-if="shortcutChord(action.id, slotIndex)">
                        <template
                          v-for="(part, partIndex) in shortcutDisplayParts(action.id, slotIndex)"
                          :key="`${part}:${partIndex}`"
                        >
                          <span v-if="partIndex > 0" class="shortcut-plus" aria-hidden="true">+</span>
                          <kbd class="shortcut-key">{{ part }}</kbd>
                        </template>
                      </template>
                      <span v-else class="shortcut-empty">未设置</span>
                    </button>
                  </div>
                </div>

                <div
                  v-if="shortcutConflictPrompt?.actionId === action.id"
                  class="shortcut-conflict"
                  role="alert"
                >
                  <p>{{ shortcutConflictDescription(shortcutConflictPrompt) }} 替换后，对方的槽位会被清空。</p>
                  <div class="shortcut-conflict-actions">
                    <button type="button" class="shortcut-conflict-replace" @click="replacePromptedShortcut">替换</button>
                    <button type="button" class="shortcut-conflict-cancel" @click="cancelPromptedShortcut">取消</button>
                  </div>
                </div>
              </li>
            </ul>
          </section>

          <div class="shortcut-settings-footer">
            <span>{{ shortcutBindingCount }} 个组合键已绑定</span>
            <button
              type="button"
              class="shortcut-reset"
              :class="{ confirming: shortcutResetConfirming }"
              @click="requestShortcutReset"
            >{{ shortcutResetConfirming ? '确认恢复默认' : '恢复默认' }}</button>
          </div>
        </div>

        <div v-else class="settings-content">
          <div class="setting-row default-folder-row">
            <div class="default-folder-copy">
              <span class="setting-label">默认文件夹</span>
              <code class="default-folder-path" :class="{ 'is-overflowing': defaultFolderLabel.length > 7 }" :title="defaultFolderLabel">{{ defaultFolderLabel }}</code>
            </div>
            <div class="default-folder-actions">
              <button type="button" class="default-folder-pick" :disabled="folderBusy" @click="pickDefaultFolder">{{ folderBusy ? '等待选择…' : '选择文件夹…' }}</button>
            </div>
          </div>

          <div class="setting-row lan-access-row" :class="{ open: remoteServiceInfo?.lanEnabled }">
            <div class="setting-copy">
              <span id="lan-access-label" class="setting-label">局域网访问</span>
            </div>
            <div class="lan-switch-wrap">
              <span v-if="lanSwitching" class="lan-switch-status" aria-live="polite">正在更新 {{ lanProtocol }}</span>
              <button
                type="button"
                class="setting-switch"
                :class="{ on: remoteServiceInfo?.lanEnabled }"
                role="switch"
                :aria-checked="remoteServiceInfo?.lanEnabled === true"
                aria-labelledby="lan-access-label"
                aria-controls="lan-access-panel"
                :disabled="lanSwitching || !remoteServiceInfo"
                @click="toggleLanAccess"
              ><span aria-hidden="true"></span></button>
            </div>
          </div>

          <Transition name="lan-disclosure">
            <div v-if="remoteServiceInfo?.lanEnabled" id="lan-access-panel" class="lan-disclosure-shell" role="region" aria-labelledby="lan-access-label">
              <section class="lan-disclosure">
                <div class="lan-connected-devices" aria-live="polite">
                  <span class="lan-panel-label">已连接设备 <b>{{ connectedLanDevices.length }}</b></span>
                  <div v-if="visibleLanDevices.visible.length" class="lan-device-list">
                    <span v-for="device in visibleLanDevices.visible" :key="`${device.kind}:${device.address}`" class="lan-device-chip" :title="`${device.label} ${device.address}`">
                      <i aria-hidden="true"></i>
                      <span>{{ device.label }}</span>
                      <code>{{ device.address }}</code>
                    </span>
                    <span v-if="visibleLanDevices.hidden" class="lan-device-more">+{{ visibleLanDevices.hidden }}</span>
                  </div>
                  <span v-else class="lan-device-empty">暂无已连接设备</span>
                </div>
                <button :ref="setShowQrButton" class="lan-show-qr-button" type="button" :disabled="!activeRemoteAddress" :title="activeRemoteAddress ? '显示连接二维码和链接地址' : '未找到可用局域网地址'" @click="openLanConnect">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><rect x="4" y="4" width="6" height="6" /><rect x="14" y="4" width="6" height="6" /><rect x="4" y="14" width="6" height="6" /><path d="M14 14h2v2h-2zM18 14h2v2h-2zM14 18h2v2h-2zM18 18h2v2h-2z" /></svg>
                  <span>显示二维码</span>
                </button>
              </section>
            </div>
          </Transition>

          <p v-if="lanError" class="lan-access-error" role="alert">{{ lanError }}</p>

          <section class="public-access-section" aria-labelledby="public-access-label">
            <div class="setting-row public-access-row">
              <div class="setting-copy">
                <span id="public-access-label" class="setting-label">公网远程访问</span>
              </div>
              <div class="lan-switch-wrap">
                <span v-if="publicSwitching" class="lan-switch-status" aria-live="polite">正在更新</span>
                <button
                  type="button"
                  class="setting-switch"
                  :class="{ on: publicAccessInfo?.enabled }"
                  role="switch"
                  :aria-checked="publicAccessInfo?.enabled === true"
                  aria-labelledby="public-access-label"
                  :disabled="publicSwitching || !publicAccessInfo"
                  @click="updatePublicAccess(!publicAccessInfo?.enabled)"
                ><span aria-hidden="true"></span></button>
              </div>
            </div>

            <div class="public-access-panel">
              <p class="public-access-copy">开启后，本机主动连接公网服务器。其他设备可通过下方链接连接本机终端，须输入公网一次性配对码。</p>
              <label class="public-access-field" for="public-address-input">
                <span>公网地址</span>
                <input
                  id="public-address-input"
                  :value="publicAddressDraft"
                  type="text"
                  inputmode="url"
                  autocomplete="off"
                  spellcheck="false"
                  placeholder="服务器域名或 IPv4"
                  @input="publicAddressDraft = ($event.target as HTMLInputElement).value; publicConfigDirty = true"
                />
              </label>
              <p class="public-access-upstream">使用 IPv4 时通过 <code>3397</code> 端口访问；域名链接使用标准 HTTPS。公网服务器需提供覆盖该地址的 HTTPS 证书。</p>
              <div v-if="publicAccessInfo?.enabled && publicRemoteOrigin" class="public-access-link">
                <span>公网远程终端</span>
                <a :href="`${publicRemoteOrigin}/remote`" target="_blank" rel="noopener noreferrer">{{ publicRemoteOrigin }}/remote</a>
                <small>{{ publicAccessInfo.connected ? '本机已连接' : '等待本机连接' }}</small>
              </div>
              <div v-if="publicAccessInfo?.enabled" class="public-access-challenge">
                <div>
                  <span>公网一次性配对码</span>
                  <code v-if="publicAccessInfo.pairingChallenge">{{ publicAccessInfo.pairingChallenge }}</code>
                  <small v-else>暂无有效配对码</small>
                  <small v-if="publicAccessInfo.pairingChallenge && publicAccessInfo.challengeExpiresInSeconds != null">剩余 {{ publicAccessInfo.challengeExpiresInSeconds }} 秒，成功配对后失效</small>
                </div>
                <button type="button" :disabled="publicSwitching" @click="rotatePublicChallenge">重新生成</button>
              </div>
              <p v-if="publicAccessError" class="lan-access-error" role="alert">{{ publicAccessError }}</p>
              <button
                v-if="publicAccessInfo?.enabled && publicConfigDirty"
                class="public-access-apply"
                type="button"
                :disabled="publicSwitching"
                @click="updatePublicAccess(true)"
              >应用公网设置</button>
            </div>
          </section>

          <div class="setting-row">
            <div class="setting-copy"><span id="flat-changes-label" class="setting-label">平铺显示更改</span></div>
            <button type="button" class="setting-switch" :class="{ on: flatChanges }" role="switch" :aria-checked="flatChanges" aria-labelledby="flat-changes-label" @click="toggleFlatChanges"><span aria-hidden="true"></span></button>
          </div>

          <div class="setting-row">
            <div class="setting-copy"><label for="terminal-font-size">终端字体大小</label></div>
            <div class="setting-number">
              <input id="terminal-font-size" :value="terminalFontSizeDraft" type="number" :min="MIN_TERMINAL_FONT_SIZE" :max="MAX_TERMINAL_FONT_SIZE" step="1" inputmode="numeric" @input="onTerminalFontSizeInput" @blur="commitTerminalFontSize" @keydown.enter.stop.prevent="commitTerminalFontSize" />
              <span>px</span>
            </div>
          </div>

          <div class="setting-row">
            <div class="setting-copy"><label for="terminal-title-display-length">终端标题最多显示</label></div>
            <div class="setting-number">
              <input id="terminal-title-display-length" :value="termTitleDisplayLengthDraft" type="number" :min="MIN_TERMINAL_TITLE_DISPLAY_LENGTH" :max="MAX_TERMINAL_TITLE_DISPLAY_LENGTH" step="1" inputmode="numeric" @input="onTermTitleDisplayLengthInput" @blur="commitTermTitleDisplayLength" @keydown.enter.stop.prevent="commitTermTitleDisplayLength" />
              <span>个字符</span>
            </div>
          </div>

          <div class="setting-row shortcut-setting-row">
            <div class="setting-copy">
              <span class="setting-label">键盘快捷键</span>
              <p>已绑定 {{ shortcutBindingCount }} 个组合键，每个动作最多两个</p>
            </div>
            <button :ref="setShortcutManagerButton" type="button" class="shortcut-settings-button" @click="openShortcutSettings">管理</button>
          </div>

          <div class="setting-row wallpaper-row">
            <div class="setting-copy">
              <span class="setting-label">终端壁纸</span>
              <div class="wallpaper-actions">
                <button type="button" class="wallpaper-pick" :disabled="wallpaperBusy" @click="openWallpaperPicker">{{ wallpaperBusy ? '处理中…' : hasWallpaper ? '更换壁纸' : '选择壁纸' }}</button>
                <button v-if="hasWallpaper" type="button" class="wallpaper-remove" :disabled="wallpaperBusy" @click="clearWallpaper">移除</button>
              </div>
              <p v-if="wallpaperError" class="wallpaper-error" role="alert">{{ wallpaperError }}</p>
            </div>
            <div class="wallpaper-preview" :class="{ 'has-image': hasWallpaper }" :title="wallpaperName || '未选择壁纸'">
              <img v-if="hasWallpaper" :src="wallpaperUrl" alt="当前壁纸预览" />
              <span v-else>未选择</span>
            </div>
            <input ref="wallpaperInput" type="file" :accept="WALLPAPER_ACCEPT" hidden @change="onWallpaperFileChange" />
          </div>

          <div class="setting-row glass-row">
            <div class="setting-copy"><label for="wallpaper-transparency">遮罩透明度</label></div>
            <div class="glass-slider"><input id="wallpaper-transparency" type="range" :min="MIN_GLASS_TRANSPARENCY" :max="MAX_GLASS_TRANSPARENCY" step="1" :value="wallpaperTransparency" @input="onGlassTransparencyInput" /><output for="wallpaper-transparency">{{ wallpaperTransparency }}%</output></div>
          </div>

          <div class="setting-row glass-row">
            <div class="setting-copy"><label for="wallpaper-blur">高斯模糊</label></div>
            <div class="glass-slider"><input id="wallpaper-blur" type="range" :min="MIN_GLASS_BLUR" :max="MAX_GLASS_BLUR" step="1" :value="wallpaperBlur" @input="onGlassBlurInput" /><output for="wallpaper-blur">{{ wallpaperBlur }} px</output></div>
          </div>

          <div class="setting-row shell-setting-row">
            <div class="setting-copy"><label for="default-shell">默认终端 shell</label></div>
            <select id="default-shell" :value="localShellInfo?.selected ?? ''" :disabled="shellChanging || !localShellInfo" @change="updateLocalShell">
              <option v-if="localShellInfo && !localShellInfo.selectionAvailable && localShellInfo.selected" :value="localShellInfo.selected" disabled>已保存的 shell 不可用</option>
              <option v-for="shell in localShellInfo?.shells ?? []" :key="shell.id" :value="shell.id">{{ shell.display }}</option>
            </select>
            <p v-if="localShellInfo && !localShellInfo.selectionAvailable" class="shell-setting-error" role="status">上次选择的 shell 当前不可用，新终端使用自动探测结果。</p>
            <p v-if="shellError" class="shell-setting-error" role="alert">{{ shellError }}</p>
          </div>

        </div>
      </section>
    </div>
    <div v-if="folderError" class="folder-pick-error" role="alert">
      <p>{{ folderError }}</p>
      <form class="manual-project-path" @submit.prevent="openManualPath">
        <input v-model="manualPathDraft" aria-label="手动输入项目路径" placeholder="输入 Windows、UNC 或本机项目路径" autocomplete="off" />
        <button type="submit" :disabled="manualPathBusy || !manualPathDraft.trim()">{{ manualPathBusy ? '打开中…' : '打开路径' }}</button>
      </form>
    </div>
    <footer class="app-foot"><span><i></i>本地 PTY · WebSocket</span><span>命令在你的机器上运行</span></footer>
  </main>
  <div class="toast-host" role="status" aria-live="polite" aria-atomic="true">
    <div v-if="sessionError" class="toast-message toast-message-action">
      <span class="toast-copy">{{ sessionError }}</span>
      <button class="toast-action" type="button" :disabled="localSessionConnecting" @click="initializeSession">{{ localSessionConnecting ? '连接中…' : '重试' }}</button>
    </div>
    <div v-else-if="toast" class="toast-message">{{ toast.message }}</div>
  </div>
  <Teleport to="body">
    <template v-if="termMenu">
      <div class="terminal-context-backdrop" @pointerdown="closeTermMenu()" @contextmenu.prevent="closeTermMenu()"></div>
      <div :ref="setTermMenuElement" class="terminal-context-menu" tabindex="-1" :style="{ left: `${termMenu.x}px`, top: `${termMenu.y}px` }" role="menu" aria-label="终端操作" @keydown="onTermMenuKeydown" @contextmenu.prevent>
        <button :ref="setTermMenuFirstItem" type="button" role="menuitem" data-workspace-focus-key="overlay:term-menu-first" :disabled="!contextTerm?.terminal?.hasSelection()" @click="copyMenuTerm"><span class="menu-icon">⧉</span>复制<span class="menu-shortcut">Ctrl/Cmd+C</span></button>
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

<style scoped>
.toast-host {
  position: fixed;
  z-index: 96;
  inset-block-start: max(16px, env(safe-area-inset-top));
  inset-inline: 0;
  margin-inline: auto;
  inline-size: fit-content;
  max-inline-size: min(440px, calc(100% - 32px));
  pointer-events: none;
}

.toast-message {
  padding: 9px 14px;
  border: 1px solid var(--line);
  border-radius: var(--radius-control);
  background: var(--panel);
  color: var(--text);
  box-shadow: 0 4px 14px #0006;
  font-size: 13px;
  line-height: 1.5;
  overflow-wrap: anywhere;
}

.toast-message-action {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 9px 10px 9px 14px;
  pointer-events: auto;
}

.toast-copy {
  min-inline-size: 0;
}

.toast-action {
  flex: none;
  min-height: 30px;
  padding: 0 10px;
  border: 1px solid #e2ad4f66;
  border-radius: var(--radius-row);
  background: #e2ad4f18;
  color: var(--amber);
  font: inherit;
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}

.toast-action:hover:not(:disabled) {
  border-color: #e2ad4f99;
  background: #e2ad4f26;
}

.toast-action:focus-visible {
  outline: 2px solid var(--amber);
  outline-offset: 2px;
}

.toast-action:disabled {
  opacity: .6;
  cursor: default;
}

.terminal-status-detail {
  min-inline-size: 0;
}

.terminal-status-error {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

@media (prefers-reduced-motion: no-preference) {
  .toast-message {
    animation: toast-appear 120ms ease-out;
  }

  @keyframes toast-appear {
    from { opacity: .65; }
  }
}
</style>
