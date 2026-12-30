<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import DiffPanel, { type DiffPayload } from './DiffPanel.vue'
import GitBranchFilter from './GitBranchFilter.vue'
import GitChanges from './GitChanges.vue'
import {
  mutationAffectsSelection,
  resolveWorktreeSelection,
  selectionKey,
  worktreeFiles,
  type WorktreeMutation,
} from '../gitChangesState'
import { useGitFileActions } from '../useGitFileActions'
import GitHistory from './GitHistory.vue'
import type {
  CommitDetail,
  CommitDetailState,
  CommitFile,
  GitFile,
  GitRefs,
  HistoryFilter,
  TimelineCommit,
} from '../gitTypes'
import {
  DEFAULT_HISTORY_FILTER,
  historyQueryParams,
  normalizeGitRefs,
  pruneHistoryFilter,
} from '../historyFilter'
import type { RemoteProject } from '../remoteTerminal'

type Selection = {
  key: string
  file: GitFile
  commitHash?: string
  commitTitle?: string
  commitSubtitle?: string
}

type RequestRecord = { seq: number; controller: AbortController }

const TIMELINE_PAGE_SIZE = 50

const props = defineProps<{
  token: string
  project: RemoteProject
}>()

const emit = defineEmits<{
  (e: 'unauthorized'): void
}>()

const files = ref<GitFile[]>([])
const staged = ref<GitFile[]>([])
const branch = ref<string | null>(null)
const headHash = ref<string | null>(null)
const refs = ref<GitRefs>({ local: [], remote: [], tags: [] })
const hasHead = ref(false)
const gitLoaded = ref(false)
const gitLoading = ref(false)
const gitError = ref('')
const gitNoRepo = ref(false)

const timeline = ref<TimelineCommit[]>([])
const timelineLoaded = ref(false)
const timelineLoading = ref(false)
const timelineLoadingMore = ref(false)
const timelineError = ref('')
const timelineHasMore = ref(false)
const historyFilter = ref<HistoryFilter>({ ...DEFAULT_HISTORY_FILTER, refs: [] })
const expandedCommits = ref<Record<string, boolean>>({})
const commitDetails = ref<Record<string, CommitDetailState>>({})

const changesCollapsed = ref(false)
const historyCollapsed = ref(false)
const selection = ref<Selection | null>(null)
const view = ref<'source' | 'diff'>('source')
const diffData = ref<DiffPayload | null>(null)
const diffLoading = ref(false)
const diffError = ref('')
const {
  busy: gitActionBusy,
  busyPath: gitActionPath,
  feedback: gitActionFeedback,
  run: runGitAction,
  runBatch: runGitBatchAction,
} = useGitFileActions({
  path: () => props.project.path,
  token: () => props.token,
  async refresh(path, mutation) {
    if (props.project.path === path) await refreshGit(false, { mutation })
  },
  onUnauthorized: () => emit('unauthorized'),
})

let requestCounter = 0
let diffRequest = 0
let gitRequest: RequestRecord | undefined
let timelineRequest: RequestRecord | undefined
const commitRequests = new Map<string, RequestRecord>()

const totalChanges = computed(() => files.value.length + staged.value.length)
const selectedKey = computed(() => selection.value?.key ?? '')
const historyEmptyHint = computed(() => {
  if (historyFilter.value.mode === 'custom' && !historyFilter.value.refs.length) {
    return '请选择至少一个分支或 tag'
  }
  if (historyFilter.value.mode === 'all') return '所有分支都没有可显示的历史'
  return ''
})

function authHeaders() {
  return { Authorization: `Bearer ${props.token}` }
}

function api(path: string, signal?: AbortSignal) {
  return fetch(path, {
    headers: authHeaders(),
    cache: 'no-store',
    signal,
  })
}

function isAbortError(error: unknown) {
  return error instanceof DOMException && error.name === 'AbortError'
}

async function apiErrorText(response: Response) {
  const body = await response.json().catch(() => null) as { error?: string } | null
  const message = body?.error ?? `HTTP ${response.status}`
  return message.includes('HTTP ') ? message : `${message}（HTTP ${response.status}）`
}

function rejectUnauthorized(response: Response) {
  if (response.status !== 401) return false
  emit('unauthorized')
  return true
}

function abortCommitRequests() {
  for (const record of commitRequests.values()) record.controller.abort()
  commitRequests.clear()
}

function abortRequests() {
  gitRequest?.controller.abort()
  timelineRequest?.controller.abort()
  gitRequest = undefined
  timelineRequest = undefined
  abortCommitRequests()
  diffRequest += 1
}

function clearHistory() {
  timeline.value = []
  timelineLoaded.value = false
  timelineLoading.value = false
  timelineLoadingMore.value = false
  timelineHasMore.value = false
  timelineError.value = ''
  expandedCommits.value = {}
  commitDetails.value = {}
  abortCommitRequests()
}

function resetForProject() {
  abortRequests()
  files.value = []
  staged.value = []
  branch.value = null
  headHash.value = null
  refs.value = { local: [], remote: [], tags: [] }
  hasHead.value = false
  gitLoaded.value = false
  gitLoading.value = false
  gitError.value = ''
  gitNoRepo.value = false
  historyFilter.value = { ...DEFAULT_HISTORY_FILTER, refs: [] }
  changesCollapsed.value = false
  historyCollapsed.value = false
  selection.value = null
  view.value = 'source'
  diffData.value = null
  diffLoading.value = false
  diffError.value = ''
  clearHistory()
}

function sameFilter(left: HistoryFilter, right: HistoryFilter) {
  return left.mode === right.mode
    && left.firstParent === right.firstParent
    && left.refs.length === right.refs.length
    && left.refs.every((ref, index) => ref === right.refs[index])
}

async function refreshGit(showLoading = false, actionRefresh?: { mutation?: WorktreeMutation }) {
  if (!props.project.path || (!actionRefresh && gitActionPath.value === props.project.path)) return
  gitRequest?.controller.abort()
  const controller = new AbortController()
  const seq = ++requestCounter
  gitRequest = { seq, controller }
  if (showLoading || !gitLoaded.value) gitLoading.value = true

  try {
    const response = await api(`/api/git?path=${encodeURIComponent(props.project.path)}`, controller.signal)
    if (seq !== gitRequest?.seq) return
    if (rejectUnauthorized(response)) return
    if (!response.ok) throw new Error(await apiErrorText(response))
    const data = await response.json() as Record<string, unknown>
    if (seq !== gitRequest?.seq) return

    const previousBranch = branch.value
    const previousHead = headHash.value
    files.value = Array.isArray(data.changes) ? data.changes as GitFile[] : []
    staged.value = Array.isArray(data.staged) ? data.staged as GitFile[] : []
    branch.value = typeof data.branch === 'string' ? data.branch : null
    headHash.value = typeof data.headHash === 'string' ? data.headHash : null
    refs.value = normalizeGitRefs(data.refs)
    hasHead.value = !!data.hasHead
    gitNoRepo.value = data.isRepo === false
    gitError.value = ''
    gitLoaded.value = true

    const hasListedRefs = refs.value.local.length > 0
      || refs.value.remote.length > 0
      || refs.value.tags.length > 0
    if (!gitNoRepo.value && hasListedRefs) {
      const pruned = pruneHistoryFilter(historyFilter.value, refs.value)
      if (!sameFilter(historyFilter.value, pruned)) {
        historyFilter.value = pruned
        clearHistory()
      }
    }

    if (previousBranch && previousBranch !== branch.value) clearHistory()
    const headChanged = previousHead !== headHash.value
    const timelineRefresh = refreshTimeline(false, timelineLoaded.value && !headChanged)
    await reconcileSelection(actionRefresh?.mutation)
    await timelineRefresh
  } catch (error) {
    if (isAbortError(error) || seq !== gitRequest?.seq) return
    gitError.value = (error as Error).message || '无法读取 Git 状态'
    gitNoRepo.value = false
    gitLoaded.value = true
  } finally {
    if (seq === gitRequest?.seq) {
      gitLoading.value = false
      gitRequest = undefined
    }
  }
}

async function refreshTimeline(loadMore = false, silent = false) {
  if (!gitLoaded.value) return
  if (gitNoRepo.value || !hasHead.value) {
    timeline.value = []
    timelineHasMore.value = false
    timelineLoaded.value = true
    timelineError.value = ''
    timelineLoading.value = false
    timelineLoadingMore.value = false
    return
  }

  if (loadMore) {
    if (timelineLoading.value || timelineLoadingMore.value) return
  } else {
    timelineRequest?.controller.abort()
  }

  const controller = new AbortController()
  const seq = ++requestCounter
  timelineRequest = { seq, controller }
  if (loadMore) timelineLoadingMore.value = true
  else timelineLoading.value = !silent

  try {
    const skip = loadMore ? timeline.value.length : 0
    const params = historyQueryParams(historyFilter.value, skip, TIMELINE_PAGE_SIZE)
    params.set('path', props.project.path)
    const response = await api(`/api/timeline?${params.toString()}`, controller.signal)
    if (seq !== timelineRequest?.seq) return
    if (rejectUnauthorized(response)) return
    if (!response.ok) throw new Error(await apiErrorText(response))
    const data = await response.json() as {
      commits?: TimelineCommit[]
      hasMore?: boolean
      ignoredRefs?: string[]
    }
    if (seq !== timelineRequest?.seq) return

    const ignored = Array.isArray(data.ignoredRefs)
      ? data.ignoredRefs.filter((ref): ref is string => typeof ref === 'string')
      : []
    if (ignored.length && historyFilter.value.mode === 'custom') {
      const nextRefs = historyFilter.value.refs.filter(ref => !ignored.includes(ref))
      if (nextRefs.length !== historyFilter.value.refs.length) {
        historyFilter.value = { ...historyFilter.value, refs: nextRefs }
      }
    }

    const commits = Array.isArray(data.commits) ? data.commits : []
    if (loadMore) {
      const known = new Set(timeline.value.map(commit => commit.hash))
      timeline.value = [...timeline.value, ...commits.filter(commit => !known.has(commit.hash))]
    } else {
      timeline.value = commits
    }
    timelineHasMore.value = !!data.hasMore
    timelineLoaded.value = true
    timelineError.value = ''
  } catch (error) {
    if (isAbortError(error) || seq !== timelineRequest?.seq) return
    timelineError.value = (error as Error).message || '无法读取提交历史'
    timelineLoaded.value = true
  } finally {
    if (seq === timelineRequest?.seq) {
      timelineLoading.value = false
      timelineLoadingMore.value = false
      timelineRequest = undefined
    }
  }
}

function setHistoryFilter(value: HistoryFilter) {
  historyFilter.value = value
  clearHistory()
  void refreshTimeline(false, false)
}

function refreshHistory() {
  if (!gitLoaded.value || gitError.value || gitNoRepo.value) {
    void refreshGit(true)
    return
  }
  void refreshTimeline(false, false)
}

function loadMoreHistory() {
  void refreshTimeline(true, false)
}

function loadCommitDetail(commit: TimelineCommit) {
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
      const params = new URLSearchParams({ path: props.project.path, hash: commit.hash })
      const response = await api(`/api/commit?${params.toString()}`, controller.signal)
      if (seq !== commitRequests.get(commit.hash)?.seq) return
      if (rejectUnauthorized(response)) return
      if (!response.ok) throw new Error(await apiErrorText(response))
      const detail = await response.json() as CommitDetail
      if (seq !== commitRequests.get(commit.hash)?.seq) return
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
  if (expandedCommits.value[commit.hash]) {
    const next = { ...expandedCommits.value }
    delete next[commit.hash]
    expandedCommits.value = next
    return
  }
  expandedCommits.value = { ...expandedCommits.value, [commit.hash]: true }
  if (!commitDetails.value[commit.hash]?.data) loadCommitDetail(commit)
}

async function reconcileSelection(mutation?: WorktreeMutation) {
  const current = selection.value
  const diffOpen = view.value === 'diff'
  if (!current || current.commitHash || (!diffOpen && !mutation)) return
  const target = mutation && mutationAffectsSelection(mutation, current.file) ? mutation : undefined
  const exists = resolveWorktreeSelection(worktreeFiles(staged.value, files.value), current.file, target)
  if (!exists) {
    if (target) selection.value = null
    if (diffOpen) {
      diffRequest += 1
      diffData.value = null
      diffLoading.value = false
      diffError.value = '该文件已不在当前变更列表中（可能已提交、还原或移出仓库）'
      if (target) closeDiff()
    }
    return
  }
  selection.value = { ...current, key: selectionKey(exists), file: exists }
  if (diffOpen) await loadWorktreeDiff(exists)
}

async function loadWorktreeDiff(file: GitFile) {
  const request = ++diffRequest
  diffLoading.value = true
  diffError.value = ''
  diffData.value = null
  view.value = 'diff'
  try {
    const scope = file.staged ? 'staged' : 'unstaged'
    const params = new URLSearchParams({ path: props.project.path, file: file.path, scope })
    if (file.origPath) params.set('oldPath', file.origPath)
    const response = await api(`/api/git/diff?${params.toString()}`)
    if (rejectUnauthorized(response)) return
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

function navigateChange(direction: 'prev' | 'next') {
  const all = worktreeFiles(staged.value, files.value)
  if (!all.length) return
  const current = all.findIndex(file => selectionKey(file) === selection.value?.key)
  if (current < 0) {
    void selectWorktreeFile(all[direction === 'next' ? 0 : all.length - 1]!)
    return
  }
  const next = (current + (direction === 'next' ? 1 : -1) + all.length) % all.length
  void selectWorktreeFile(all[next]!)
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
  view.value = 'diff'
  try {
    const params = new URLSearchParams({ path: props.project.path, file: file.path, hash: commit.hash })
    if (file.oldPath) params.set('oldPath', file.oldPath)
    const response = await api(`/api/commit/file?${params.toString()}`)
    if (rejectUnauthorized(response)) return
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
    const commit = timeline.value.find(item => item.hash === selection.value!.commitHash)
    const file = commitDetails.value[selection.value.commitHash]?.data?.files
      .find(item => item.path === selection.value!.file.path)
    if (commit && file) void selectCommitFile(commit, file)
    return
  }
  void loadWorktreeDiff(selection.value.file)
}

function closeDiff() {
  view.value = 'source'
}

watch(
  () => [props.project.path, props.token] as const,
  () => {
    resetForProject()
    void refreshGit(true)
  },
  { immediate: true },
)

onBeforeUnmount(abortRequests)
</script>

<template>
  <div class="remote-scm">
    <DiffPanel
      v-if="view === 'diff'"
      class="remote-scm-diff"
      :diff="diffData"
      :loading="diffLoading"
      :error="diffError"
      :title="selection?.commitHash ? selection.file.path : selection?.file.path"
      :subtitle="selection?.commitHash ? `${selection.commitTitle} · ${selection.commitSubtitle}` : selection?.file.origPath ? `${selection.file.origPath} → ${selection.file.path}` : undefined"
      back-label="返回源代码管理"
      @back="closeDiff"
      @retry="retryDiff"
    />

    <template v-else>
      <header class="remote-scm-heading">
        <span>源代码管理</span>
        <span class="remote-scm-count">{{ totalChanges }}</span>
        <button type="button" title="刷新 Git 状态" aria-label="刷新 Git 状态" @click="refreshGit(true)">↻</button>
      </header>
      <div class="remote-scm-repo">
        <span class="branch-icon" aria-hidden="true">⎇</span>
        <span :title="project.path">{{ branch || project.name }}</span>
        <small v-if="gitLoading" class="sync-dot" aria-hidden="true"></small>
      </div>
      <div class="sc-stack remote-scm-stack" :class="{ 'history-collapsed': historyCollapsed }">
        <section class="sc-zone sc-changes-zone" :class="{ collapsed: changesCollapsed }">
          <header class="sc-zone-head">
            <button
              class="zone-toggle"
              type="button"
              :aria-expanded="!changesCollapsed"
              aria-label="展开或收起更改"
              @click="changesCollapsed = !changesCollapsed"
            >
              <span class="zone-chevron" :class="{ collapsed: changesCollapsed }">›</span>
            </button>
            <span class="zone-title">更改</span>
            <span class="zone-count">{{ totalChanges }}</span>
            <span class="zone-spacer"></span>
          </header>
          <GitChanges
            :changes="files"
            :staged="staged"
            :flat="false"
            :selected-key="selectedKey"
            :loading="gitLoading"
            :error="gitError"
            :no-repo="gitNoRepo"
            :project-path="project.path"
            :action-busy="gitActionBusy"
            :action-feedback="gitActionFeedback"
            :run-action="runGitAction"
            :run-batch="runGitBatchAction"
            @select="selectWorktreeFile"
            @navigate="navigateChange"
            @refresh="refreshGit(true)"
          />
        </section>
        <div class="sc-splitter" aria-hidden="true"></div>
        <section class="sc-zone sc-history-zone" :class="{ collapsed: historyCollapsed }">
          <header class="sc-zone-head">
            <button
              class="zone-toggle"
              type="button"
              :aria-expanded="!historyCollapsed"
              aria-label="展开或收起提交图"
              @click="historyCollapsed = !historyCollapsed"
            >
              <span class="zone-chevron" :class="{ collapsed: historyCollapsed }">›</span>
            </button>
            <span class="zone-title">提交图</span>
            <span class="zone-count">{{ timeline.length }}</span>
            <span class="zone-spacer"></span>
            <GitBranchFilter
              :refs="refs"
              :model-value="historyFilter"
              @update:model-value="setHistoryFilter"
            />
            <button class="zone-action" type="button" title="刷新提交历史" aria-label="刷新提交历史" @click="refreshHistory">↻</button>
          </header>
          <GitHistory
            :commits="timeline"
            :loading="timelineLoading"
            :loading-more="timelineLoadingMore"
            :error="timelineError"
            :has-more="timelineHasMore"
            :expanded="expandedCommits"
            :details="commitDetails"
            :selected-key="selectedKey"
            :first-parent="historyFilter.firstParent"
            :empty-hint="historyEmptyHint"
            @toggle="toggleCommit"
            @select-file="selectCommitFile"
            @load-more="loadMoreHistory"
            @refresh="refreshHistory"
          />
        </section>
      </div>
    </template>
  </div>
</template>
