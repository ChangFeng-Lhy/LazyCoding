<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue'
import FileIcon from './FileIcon.vue'
import { createBurstScheduler } from '../burstScheduler'
import type { CommitDetailState, CommitFile, TimelineCommit } from '../gitTypes'
import {
  buildHistoryGraph,
  graphNodeIndex,
  renderGraphPlaceholder,
  renderHistoryGraph,
  type GraphPlaceholder,
  type HistoryGraphModel,
  type RenderedGraph,
} from '../gitGraph'

const HISTORY_SCROLL_LOAD_DELAY_MS = 120
const HISTORY_SCROLL_BOTTOM_THRESHOLD_PX = 24

const props = defineProps<{
  commits: TimelineCommit[]
  loading: boolean
  loadingMore: boolean
  error: string
  hasMore: boolean
  expanded: Record<string, boolean>
  details: Record<string, CommitDetailState>
  selectedKey: string
  firstParent: boolean
  emptyHint: string
}>()

const emit = defineEmits<{
  (e: 'toggle', commit: TimelineCommit): void
  (e: 'select-file', commit: TimelineCommit, file: CommitFile): void
  (e: 'load-more'): void
  (e: 'refresh'): void
}>()

const listRef = ref<HTMLDivElement | null>(null)
const loadMoreScheduler = createBurstScheduler(HISTORY_SCROLL_LOAD_DELAY_MS)

function maybeLoadMore() {
  const list = listRef.value
  if (!list || !props.hasMore || props.loading || props.loadingMore) return
  const distanceToBottom = list.scrollHeight - list.scrollTop - list.clientHeight
  if (distanceToBottom <= HISTORY_SCROLL_BOTTOM_THRESHOLD_PX) emit('load-more')
}

function onHistoryScroll() {
  loadMoreScheduler.schedule(maybeLoadMore)
}

onBeforeUnmount(() => loadMoreScheduler.cancel())

type HistoryRow = {
  model: HistoryGraphModel
  graph: RenderedGraph
  childPlaceholder: GraphPlaceholder
  childOffset: number
}

const rows = computed<HistoryRow[]>(() => {
  const models = buildHistoryGraph(props.commits, { firstParent: props.firstParent })
  return models.map(model => {
    const graph = renderHistoryGraph(model)
    const childPlaceholder = renderGraphPlaceholder(model.outputSwimlanes, graphNodeIndex(model))
    return {
      model,
      graph,
      childPlaceholder,
      childOffset: Math.max(16, childPlaceholder.width - 8),
    }
  })
})

function commitTitle(commit: TimelineCommit, hiddenParentCount = 0) {
  const parts = [
    `${commit.short} · ${commit.subject}`,
    `${commit.author} <${commit.email}>`,
    commit.date,
  ]
  if (hiddenParentCount > 0) {
    parts.push('', `仅第一父提交：已隐藏 ${hiddenParentCount} 个侧分支父提交`)
  }
  if (commit.body?.trim()) parts.push('', commit.body.trim())
  return parts.join('\n')
}

function refGlyph(kind: string) {
  if (kind === 'tag') return '⚑'
  if (kind === 'remote') return '⌁'
  return '⎇'
}

function refTextColor(background: string) {
  const match = /^#([0-9a-f]{6})$/i.exec(background)
  if (!match) return '#fff'
  const value = Number.parseInt(match[1]!, 16)
  const red = (value >> 16) & 255
  const green = (value >> 8) & 255
  const blue = value & 255
  const luminance = (0.299 * red + 0.587 * green + 0.114 * blue) / 255
  return luminance > 0.62 ? '#171b1d' : '#fff'
}

function splitPath(path: string) {
  const index = path.lastIndexOf('/')
  return index < 0
    ? { name: path, dir: '' }
    : { name: path.slice(index + 1), dir: path.slice(0, index + 1) }
}

function fileGlyph(status: string) {
  const value = status.charAt(0).toUpperCase()
  if (value === 'A' || value === 'D' || value === 'R' || value === 'C') return value
  return 'M'
}

function fileStatusClass(status: string) {
  switch (status.charAt(0).toUpperCase()) {
    case 'A': return 'added'
    case 'D': return 'deleted'
    case 'R': case 'C': return 'renamed'
    default: return 'modified'
  }
}

function fileStatusLabel(status: string) {
  switch (status.charAt(0).toUpperCase()) {
    case 'A': return '新增'
    case 'D': return '删除'
    case 'R': case 'C': return '重命名'
    default: return '修改'
  }
}

function detailFor(hash: string) {
  return props.details[hash]
}

function detailFiles(hash: string): CommitFile[] {
  return props.details[hash]?.data?.files ?? []
}

function onCommitKeydown(event: KeyboardEvent, commit: TimelineCommit) {
  if (event.key !== 'Enter' && event.key !== ' ') return
  event.preventDefault()
  emit('toggle', commit)
}
</script>

<template>
  <div class="history-body">
    <div v-if="error" class="history-state error" role="alert">
      <strong>无法读取提交历史</strong>
      <p>{{ error }}</p>
      <button type="button" @click="emit('refresh')">重试</button>
    </div>
    <div v-else-if="loading && !commits.length" class="history-state" role="status">
      <span class="sc-spinner"></span>
      <span>正在读取提交历史…</span>
    </div>
    <div v-else-if="!commits.length" class="history-state">
      <strong>暂无提交记录</strong>
      <p>{{ emptyHint || '当前分支还没有可显示的历史' }}</p>
    </div>

    <div v-else ref="listRef" class="history-list" :class="{ under: loading }" @scroll.passive="onHistoryScroll">
      <template v-for="row in rows" :key="row.model.commit.hash">
        <div
          class="history-row"
          :class="{ expanded: expanded[row.model.commit.hash], current: row.model.kind === 'head' }"
          role="button"
          tabindex="0"
          :title="commitTitle(row.model.commit, row.model.hiddenParentCount)"
          :aria-expanded="!!expanded[row.model.commit.hash]"
          @click="emit('toggle', row.model.commit)"
          @keydown="onCommitKeydown($event, row.model.commit)"
        >
          <span class="history-graph" :style="{ width: `${row.graph.width}px` }">
            <svg :width="row.graph.width" :height="row.graph.height" :viewBox="`0 0 ${row.graph.width} ${row.graph.height}`" aria-hidden="true">
              <path
                v-for="(line, index) in row.graph.paths"
                :key="`p-${index}`"
                :d="line.d"
                fill="none"
                :stroke="line.color"
                :stroke-width="line.strokeWidth"
                stroke-linecap="round"
              />
              <circle
                v-for="(node, index) in row.graph.circles"
                :key="`c-${index}`"
                :cx="node.cx"
                :cy="node.cy"
                :r="node.r"
                :stroke-width="node.strokeWidth"
                :fill="node.fill ?? 'none'"
                :class="`graph-circle ${node.kind}`"
                :stroke-dasharray="node.dashed ? '4,2' : undefined"
              />
            </svg>
          </span>
          <span class="history-chevron" :class="{ open: expanded[row.model.commit.hash] }">›</span>
          <span class="history-label">
            <span class="history-subject">{{ row.model.commit.subject }}</span>
            <span v-if="!row.model.refs.length" class="history-author">{{ row.model.commit.author }}</span>
          </span>
          <span v-if="row.model.refs.length" class="history-refs">
            <span
              v-for="ref in row.model.refs.slice(0, 2)"
              :key="`${ref.kind}:${ref.name}`"
              class="history-ref"
              :style="{ backgroundColor: ref.color, color: refTextColor(ref.color) }"
            >
              <span>{{ refGlyph(ref.kind) }}</span>{{ ref.name }}
            </span>
            <span v-if="row.model.refs.length > 2" class="history-ref-more">+{{ row.model.refs.length - 2 }}</span>
          </span>
        </div>

        <template v-if="expanded[row.model.commit.hash]">
          <div
            v-if="detailFor(row.model.commit.hash)?.loading"
            class="history-child-row loading"
            :style="{ paddingLeft: `${row.childOffset}px` }"
          >
            <span class="sc-spinner compact"></span>正在加载文件变更…
          </div>
          <div
            v-else-if="detailFor(row.model.commit.hash)?.error"
            class="history-child-row error"
            :style="{ paddingLeft: `${row.childOffset}px` }"
          >
            {{ detailFor(row.model.commit.hash)?.error }}
          </div>
          <div
            v-else-if="detailFor(row.model.commit.hash)?.data && !detailFiles(row.model.commit.hash).length"
            class="history-child-row"
            :style="{ paddingLeft: `${row.childOffset}px` }"
          >
            此提交没有文件变更
          </div>
          <button
            v-for="file in detailFiles(row.model.commit.hash)"
            :key="file.path"
            class="history-child-row file"
            :class="{ selected: selectedKey === `commit:${row.model.commit.hash}:${file.path}` }"
            type="button"
            :title="file.oldPath ? `${file.oldPath} → ${file.path}` : file.path"
            @click.stop="emit('select-file', row.model.commit, file)"
          >
            <span class="history-child-graph" :style="{ width: `${row.childPlaceholder.width}px` }">
              <svg :width="row.childPlaceholder.width" :height="row.childPlaceholder.height" :viewBox="`0 0 ${row.childPlaceholder.width} ${row.childPlaceholder.height}`" aria-hidden="true">
                <path
                  v-for="(line, index) in row.childPlaceholder.paths"
                  :key="`cp-${index}`"
                  :d="line.d"
                  fill="none"
                  :stroke="line.color"
                  :stroke-width="line.strokeWidth"
                  stroke-linecap="round"
                />
              </svg>
            </span>
            <FileIcon :path="file.path" :size="15" />
            <span class="history-file-copy">
              <span class="history-file-name">{{ splitPath(file.path).name }}</span>
              <span v-if="splitPath(file.path).dir" class="history-file-dir">{{ splitPath(file.path).dir }}</span>
            </span>
            <span class="history-file-glyph" :class="fileStatusClass(file.status)" :title="fileStatusLabel(file.status)">{{ fileGlyph(file.status) }}</span>
          </button>
        </template>
      </template>

      <div v-if="hasMore" class="history-load-more" role="status" aria-live="polite">
        <span v-if="loadingMore" class="sc-spinner compact"></span>
        {{ loadingMore ? '正在加载…' : '继续向下滚动加载' }}
      </div>
    </div>
  </div>
</template>
