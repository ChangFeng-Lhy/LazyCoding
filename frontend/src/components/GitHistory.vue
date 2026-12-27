<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import CommitHoverCard from './CommitHoverCard.vue'
import FileIcon from './FileIcon.vue'
import { createBurstScheduler } from '../burstScheduler'
import {
  HOVER_CARD_CLOSE_DELAY_MS,
  HOVER_CARD_OPEN_DELAY_MS,
  nextCommitTooltipId,
} from '../commitHoverCard'
import type {
  CommitDetailState,
  CommitFile,
  TimelineCommit,
} from '../gitTypes'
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
const tooltipId = nextCommitTooltipId()
const activeCommit = ref<TimelineCommit | null>(null)
const activeAnchor = ref<HTMLElement | null>(null)
let hoverAnchor: HTMLElement | null = null
let focusVisibleAnchor: HTMLElement | null = null
let cardHovered = false
let openTimer: ReturnType<typeof setTimeout> | undefined
let closeTimer: ReturnType<typeof setTimeout> | undefined

function maybeLoadMore() {
  const list = listRef.value
  if (!list || !props.hasMore || props.loading || props.loadingMore) return
  const distanceToBottom = list.scrollHeight - list.scrollTop - list.clientHeight
  if (distanceToBottom <= HISTORY_SCROLL_BOTTOM_THRESHOLD_PX) emit('load-more')
}

function onHistoryScroll() {
  loadMoreScheduler.schedule(maybeLoadMore)
}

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

function clearOpenTimer() {
  if (openTimer !== undefined) {
    clearTimeout(openTimer)
    openTimer = undefined
  }
}

function clearCloseTimer() {
  if (closeTimer !== undefined) {
    clearTimeout(closeTimer)
    closeTimer = undefined
  }
}

function showTooltip(commit: TimelineCommit, anchor: HTMLElement) {
  clearCloseTimer()
  activeCommit.value = commit
  activeAnchor.value = anchor
}

function openTooltip(commit: TimelineCommit, anchor: HTMLElement, immediate = false) {
  if (!anchor.isConnected) return
  if (activeCommit.value?.hash === commit.hash && activeAnchor.value === anchor) return
  clearOpenTimer()
  clearCloseTimer()
  if (immediate) {
    showTooltip(commit, anchor)
    return
  }
  openTimer = setTimeout(() => {
    openTimer = undefined
    showTooltip(commit, anchor)
  }, HOVER_CARD_OPEN_DELAY_MS)
}

function closeTooltipNow() {
  clearOpenTimer()
  clearCloseTimer()
  cardHovered = false
  hoverAnchor = null
  focusVisibleAnchor = null
  activeCommit.value = null
  activeAnchor.value = null
}

function shouldKeepTooltipOpen() {
  return cardHovered
    || (focusVisibleAnchor !== null && focusVisibleAnchor === activeAnchor.value)
    || (hoverAnchor !== null && hoverAnchor === activeAnchor.value)
}

function scheduleClose() {
  clearOpenTimer()
  clearCloseTimer()
  closeTimer = setTimeout(() => {
    closeTimer = undefined
    if (!shouldKeepTooltipOpen()) {
      activeCommit.value = null
      activeAnchor.value = null
    }
  }, HOVER_CARD_CLOSE_DELAY_MS)
}

function onCommitPointerEnter(event: PointerEvent, commit: TimelineCommit) {
  // 触摸端不显示 hover card，保留点击展开/文件列表作为降级路径。
  if (event.pointerType !== 'mouse') return
  const anchor = event.currentTarget as HTMLElement
  hoverAnchor = anchor
  openTooltip(commit, anchor)
}

function onCommitPointerLeave(event: PointerEvent) {
  if (event.pointerType !== 'mouse') return
  if (hoverAnchor === event.currentTarget) hoverAnchor = null
  scheduleClose()
}

function onCommitFocus(event: FocusEvent, commit: TimelineCommit) {
  const anchor = event.currentTarget as HTMLElement
  // 鼠标点击也会让带 tabindex 的行获得焦点；仅在键盘焦点可见时展示 tooltip。
  if (!anchor.matches(':focus-visible')) return
  focusVisibleAnchor = anchor
  openTooltip(commit, anchor, true)
}

function onCommitBlur(event: FocusEvent) {
  if (focusVisibleAnchor === event.currentTarget) focusVisibleAnchor = null
  scheduleClose()
}

function onCardPointerEnter() {
  cardHovered = true
  clearCloseTimer()
}

function onCardPointerLeave() {
  cardHovered = false
  scheduleClose()
}

function onWindowKeydown(event: KeyboardEvent) {
  if (event.key !== 'Escape' || !activeCommit.value) return
  event.preventDefault()
  event.stopPropagation()
  closeTooltipNow()
}

function onCommitKeydown(event: KeyboardEvent, commit: TimelineCommit) {
  if (event.key !== 'Enter' && event.key !== ' ') return
  event.preventDefault()
  // 展开行会立即在其下方插入文件列表；先收起浮层，避免文件行被卡片遮挡。
  closeTooltipNow()
  emit('toggle', commit)
}

function onCommitClick(commit: TimelineCommit) {
  closeTooltipNow()
  emit('toggle', commit)
}

onMounted(() => {
  window.addEventListener('keydown', onWindowKeydown)
})

onBeforeUnmount(() => {
  loadMoreScheduler.cancel()
  clearOpenTimer()
  clearCloseTimer()
  window.removeEventListener('keydown', onWindowKeydown)
})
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
          :aria-expanded="!!expanded[row.model.commit.hash]"
          :aria-describedby="activeCommit?.hash === row.model.commit.hash ? tooltipId : undefined"
          @click="onCommitClick(row.model.commit)"
          @pointerenter="onCommitPointerEnter($event, row.model.commit)"
          @pointerleave="onCommitPointerLeave"
          @focus="onCommitFocus($event, row.model.commit)"
          @blur="onCommitBlur"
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

    <CommitHoverCard
      v-if="activeCommit && activeAnchor"
      :key="activeCommit.hash"
      :commit="activeCommit"
      :anchor="activeAnchor"
      :tooltip-id="tooltipId"
      @pointerenter="onCardPointerEnter"
      @pointerleave="onCardPointerLeave"
      @dismiss="closeTooltipNow"
    />
  </div>
</template>
