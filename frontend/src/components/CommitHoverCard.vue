<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import CommitRefCapsule from './CommitRefCapsule.vue'
import type { ColoredCommitRef } from '../commitRefs'
import type { TimelineCommit } from '../gitTypes'
import {
  commitFileCountLabel,
  commitCardHashes,
  commitCardIdentity,
  commitStatsAriaLabel,
  computeCommitCardPosition,
  isAnchorVisible,
  viewportRelativeRect,
} from '../commitHoverCard'
import { copyText } from '../lanAccess'

const props = defineProps<{
  commit: TimelineCommit
  refs: ColoredCommitRef[]
  anchor: HTMLElement
  tooltipId: string
}>()

const emit = defineEmits<{
  (e: 'pointerenter'): void
  (e: 'pointerleave'): void
  (e: 'dismiss'): void
}>()

const cardRef = ref<HTMLElement | null>(null)
const ready = ref(false)
const placement = ref<'top' | 'bottom' | 'left' | 'right'>('bottom')
type CopyState = 'idle' | 'copied' | 'failed'
const copyState = ref<CopyState>('idle')
const COPY_FEEDBACK_MS = 1600

const identity = computed(() => commitCardIdentity(props.commit))
const hashes = computed(() => commitCardHashes(props.commit))
const stats = computed(() => props.commit.stats ?? null)
const statsError = computed(() => !stats.value)
const copyFeedback = computed(() => {
  if (copyState.value === 'copied') return '已复制完整 OID'
  if (copyState.value === 'failed') return '复制失败'
  return ''
})
const authorInitial = computed(() => {
  const first = Array.from(identity.value.name.trim())[0]
  return first ? first.toLocaleUpperCase() : '?'
})

let positionFrame = 0
let anchorObserver: ResizeObserver | undefined
let copyResetTimer: ReturnType<typeof setTimeout> | undefined
let disposed = false

function clearCopyResetTimer() {
  if (copyResetTimer !== undefined) {
    clearTimeout(copyResetTimer)
    copyResetTimer = undefined
  }
}

async function copyFullOid(event: MouseEvent) {
  event.preventDefault()
  event.stopPropagation()
  const fullOid = hashes.value.full
  let copied = false
  try {
    copied = await copyText(fullOid)
  } catch {
    copied = false
  }
  if (disposed || hashes.value.full !== fullOid) return
  copyState.value = copied ? 'copied' : 'failed'
  clearCopyResetTimer()
  copyResetTimer = setTimeout(() => {
    copyState.value = 'idle'
    copyResetTimer = undefined
  }, COPY_FEEDBACK_MS)
}

function measureAndPosition() {
  if (positionFrame) {
    window.cancelAnimationFrame(positionFrame)
    positionFrame = 0
  }
  if (disposed) return
  const card = cardRef.value
  const anchor = props.anchor
  if (!card || !anchor || !anchor.isConnected) return

  const visualViewport = window.visualViewport
  const viewport = visualViewport
    ? {
        left: visualViewport.offsetLeft,
        top: visualViewport.offsetTop,
        width: visualViewport.width,
        height: visualViewport.height,
      }
    : { left: 0, top: 0, width: window.innerWidth, height: window.innerHeight }
  const viewportWidth = viewport.width
  const viewportHeight = viewport.height
  const anchorRect = anchor.getBoundingClientRect()
  const visualAnchor = viewportRelativeRect(anchorRect, viewport)
  if (!isAnchorVisible(visualAnchor, viewportWidth, viewportHeight)) {
    emit('dismiss')
    return
  }

  card.style.maxWidth = `${Math.max(0, viewportWidth - 16)}px`
  const body = card.querySelector<HTMLElement>('.commit-card-body')
  const bodyScrollTop = body?.scrollTop ?? 0
  // 先取消高度约束，取得正文完整排布后的自然高度，再决定翻转和内部滚动高度。
  card.style.maxHeight = 'none'
  const measuredWidth = card.getBoundingClientRect().width
  const naturalHeight = Math.ceil(card.getBoundingClientRect().height)
  const position = computeCommitCardPosition({
    anchor: visualAnchor,
    cardWidth: measuredWidth,
    naturalHeight,
    viewportWidth,
    viewportHeight,
    preferSide: true,
  })

  card.style.left = `${position.left + viewport.left}px`
  card.style.top = `${position.top + viewport.top}px`
  card.style.maxHeight = `${position.maxHeight}px`
  if (body && bodyScrollTop) body.scrollTop = bodyScrollTop
  card.dataset.placement = position.placement
  placement.value = position.placement
  ready.value = true
}

function schedulePosition() {
  if (disposed || positionFrame) return
  positionFrame = window.requestAnimationFrame(measureAndPosition)
}

function observeAnchor(anchor: HTMLElement | null) {
  anchorObserver?.disconnect()
  if (!anchor || typeof ResizeObserver === 'undefined') return
  anchorObserver ??= new ResizeObserver(schedulePosition)
  anchorObserver.observe(anchor)
}

function onViewportScroll(event: Event) {
  // 卡片正文自身滚动时不能再反复放宽 max-height，否则 scrollTop 会被重置。
  if (event.target instanceof Node && cardRef.value?.contains(event.target)) return
  schedulePosition()
}

onMounted(async () => {
  await nextTick()
  if (disposed) return
  measureAndPosition()
  observeAnchor(props.anchor)
  window.addEventListener('resize', schedulePosition)
  window.addEventListener('scroll', onViewportScroll, true)
  window.visualViewport?.addEventListener('resize', schedulePosition)
  window.visualViewport?.addEventListener('scroll', schedulePosition)
  void document.fonts?.ready.then(schedulePosition)
})

watch(
  () => [props.commit, props.anchor] as const,
  async ([commit], previous) => {
    const previousCommit = previous?.[0]
    if (previousCommit && previousCommit.hash !== commit.hash) {
      clearCopyResetTimer()
      copyState.value = 'idle'
      await nextTick()
      if (disposed) return
      const body = cardRef.value?.querySelector<HTMLElement>('.commit-card-body')
      if (body) body.scrollTop = 0
    }
    observeAnchor(props.anchor)
    measureAndPosition()
  },
  { flush: 'post' },
)

watch(copyState, async () => {
  await nextTick()
  schedulePosition()
})

onBeforeUnmount(() => {
  disposed = true
  if (positionFrame) window.cancelAnimationFrame(positionFrame)
  clearCopyResetTimer()
  anchorObserver?.disconnect()
  window.removeEventListener('resize', schedulePosition)
  window.removeEventListener('scroll', onViewportScroll, true)
  window.visualViewport?.removeEventListener('resize', schedulePosition)
  window.visualViewport?.removeEventListener('scroll', schedulePosition)
})
</script>

<template>
  <Teleport to="body">
    <article
      :id="tooltipId"
      ref="cardRef"
      class="commit-hover-card"
      :class="{ ready }"
      role="tooltip"
      :data-placement="placement"
      :data-hash="hashes.full"
      @pointerenter="emit('pointerenter')"
      @pointerleave="emit('pointerleave')"
    >
      <header class="commit-card-head">
        <span class="commit-card-avatar" aria-hidden="true">{{ authorInitial }}</span>
        <div class="commit-card-who">
          <div class="commit-card-person">
            <span class="commit-card-role">{{ identity.label }}</span>
            <span class="commit-card-author">{{ identity.name || '未知作者' }}</span>
          </div>
          <time class="commit-card-time" :datetime="identity.date || undefined">
            {{ identity.formattedDate || '时间未知' }}
          </time>
        </div>
      </header>

      <div class="commit-card-body">
        <p class="commit-card-subject">{{ commit.subject || '（无提交说明）' }}</p>
        <p v-if="commit.body?.trim()" class="commit-card-message">{{ commit.body }}</p>
      </div>

      <footer class="commit-card-foot">
        <div class="commit-card-summary">
          <code
            v-if="hashes.showShort"
            class="commit-card-hash"
            :aria-label="hashes.ariaLabel"
            @click="copyFullOid"
            @mousedown.prevent
          >{{ hashes.short }}</code>
          <span
            v-if="copyFeedback"
            class="commit-card-copy-status"
            :class="{ failed: copyState === 'failed' }"
            role="status"
            aria-live="polite"
            aria-atomic="true"
          >{{ copyFeedback }}</span>
          <template v-if="stats">
            <span v-if="hashes.showShort" class="commit-card-sep" aria-hidden="true">·</span>
            <span class="commit-card-stats" aria-hidden="true">
              <span>{{ commitFileCountLabel(stats.files) }}</span>
              <span class="commit-card-sep">·</span>
              <span class="commit-card-added">+{{ stats.insertions }}</span>
              <span class="commit-card-deleted">-{{ stats.deletions }}</span>
            </span>
            <span class="visually-hidden">{{ commitStatsAriaLabel(stats) }}</span>
          </template>
          <template v-else-if="statsError">
            <span v-if="hashes.showShort" class="commit-card-sep" aria-hidden="true">·</span>
            <span class="commit-card-stats-state error">diff 统计不可用</span>
          </template>
        </div>

        <div v-if="refs.length" class="commit-card-refs">
          <CommitRefCapsule
            v-for="marker in refs"
            :key="`${marker.kind}:${marker.name}`"
            :marker="marker"
          />
        </div>
      </footer>
    </article>
  </Teleport>
</template>
