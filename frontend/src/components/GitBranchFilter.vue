<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import type { GitRef, GitRefs, HistoryFilter } from '../gitTypes'
import {
  availableRefNames,
  historyFilterLabel,
  shortRefName,
} from '../historyFilter'

const props = defineProps<{
  refs: GitRefs
  modelValue: HistoryFilter
}>()

const emit = defineEmits<{
  (e: 'update:modelValue', value: HistoryFilter): void
}>()

const open = ref(false)
const search = ref('')
const tagsOpen = ref(false)
const button = ref<HTMLButtonElement | null>(null)
const popover = ref<HTMLElement | null>(null)
const searchInput = ref<HTMLInputElement | null>(null)
const position = ref({ left: '0px', top: '0px', width: '280px' })

const label = computed(() => historyFilterLabel(props.modelValue, props.refs))
const selectedSet = computed(() => new Set(
  props.modelValue.mode === 'custom' ? props.modelValue.refs : [],
))
const selectedTagCount = computed(() => (
  props.modelValue.mode === 'custom'
    ? props.modelValue.refs.filter(ref => ref.startsWith('refs/tags/')).length
    : 0
))
const searchTerm = computed(() => search.value.trim().toLowerCase())
const missingRefs = computed(() => {
  if (props.modelValue.mode !== 'custom') return []
  const available = availableRefNames(props.refs)
  return props.modelValue.refs.filter(ref => !available.has(ref))
})

function matches(ref: GitRef) {
  if (!searchTerm.value) return true
  return ref.name.toLowerCase().includes(searchTerm.value)
    || ref.fullName.toLowerCase().includes(searchTerm.value)
}

const filteredLocal = computed(() => props.refs.local.filter(matches))
const filteredRemote = computed(() => props.refs.remote.filter(matches))
const filteredTags = computed(() => props.refs.tags.filter(matches))
const showTags = computed(() => (
  tagsOpen.value || !!searchTerm.value || selectedTagCount.value > 0
))

function emitFilter(value: HistoryFilter) {
  emit('update:modelValue', value)
}

function selectMode(mode: 'current' | 'all') {
  emitFilter({ ...props.modelValue, mode, refs: [] })
}

function clearSelection() {
  emitFilter({ ...props.modelValue, mode: 'custom', refs: [] })
}

function toggleRef(ref: GitRef) {
  const current = props.modelValue.mode === 'custom' ? props.modelValue.refs : []
  const exists = current.includes(ref.fullName)
  const refs = exists
    ? current.filter(item => item !== ref.fullName)
    : [...current, ref.fullName]
  emitFilter({ ...props.modelValue, mode: 'custom', refs })
}

function toggleFirstParent() {
  emitFilter({ ...props.modelValue, firstParent: !props.modelValue.firstParent })
}

function openPopover() {
  const rect = button.value?.getBoundingClientRect()
  if (!rect) return
  const width = Math.min(300, Math.max(160, window.innerWidth - 16))
  const left = Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8))
  const estimatedHeight = 380
  const top = rect.bottom + 4 + estimatedHeight > window.innerHeight - 8
    ? Math.max(8, rect.top - estimatedHeight - 4)
    : rect.bottom + 4
  position.value = {
    left: `${left}px`,
    top: `${top}px`,
    width: `${width}px`,
  }
  tagsOpen.value = props.modelValue.mode === 'custom'
    && props.modelValue.refs.some(ref => ref.startsWith('refs/tags/'))
  open.value = true
  void nextTick(() => searchInput.value?.focus())
}

function close() {
  if (!open.value) return
  open.value = false
  search.value = ''
}

function closeAndFocus() {
  close()
  button.value?.focus()
}

function toggleOpen() {
  if (open.value) close()
  else openPopover()
}

function onPointerDown(event: PointerEvent) {
  if (!open.value) return
  const target = event.target as Node | null
  if (!target) return
  if (button.value?.contains(target) || popover.value?.contains(target)) return
  close()
}

function onResize() {
  if (open.value) close()
}

onMounted(() => {
  document.addEventListener('pointerdown', onPointerDown, true)
  window.addEventListener('resize', onResize)
})

onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', onPointerDown, true)
  window.removeEventListener('resize', onResize)
})

function refTitle(ref: GitRef) {
  return `${ref.name}\n${ref.fullName}`
}

function missingLabel(ref: string) {
  return shortRefName(ref)
}
</script>

<template>
  <div class="history-filter">
    <button
      ref="button"
      class="history-filter-trigger"
      :class="{ open }"
      type="button"
      title="选择提交图要显示的引用"
      aria-haspopup="dialog"
      :aria-expanded="open"
      @click="toggleOpen"
    >
      <span class="history-filter-icon" aria-hidden="true">⎇</span>
      <span class="history-filter-label">{{ label }}</span>
      <span class="history-filter-caret" aria-hidden="true">▾</span>
    </button>

    <Teleport to="body">
      <div
        v-if="open"
        ref="popover"
        class="history-filter-popover"
        :style="position"
        role="dialog"
        aria-label="选择提交图分支"
        @keydown.esc.stop.prevent="closeAndFocus"
      >
        <div class="history-filter-head">
          <input
            ref="searchInput"
            v-model="search"
            class="history-filter-search"
            type="search"
            placeholder="搜索分支或 tag"
            aria-label="搜索分支或 tag"
          />
        </div>

        <div class="history-filter-presets">
          <button
            type="button"
            :class="{ active: modelValue.mode === 'current' }"
            @click="selectMode('current')"
          >当前分支</button>
          <button
            type="button"
            :class="{ active: modelValue.mode === 'all' }"
            @click="selectMode('all')"
          >全部分支</button>
          <button
            type="button"
            :class="{ active: modelValue.mode === 'custom' && !modelValue.refs.length }"
            @click="clearSelection"
          >清空</button>
        </div>

        <div v-if="missingRefs.length" class="history-filter-missing">
          已忽略 {{ missingRefs.length }} 个不存在的引用：{{ missingRefs.map(missingLabel).join('、') }}
        </div>

        <div class="history-filter-list">
          <section v-if="filteredLocal.length" class="history-filter-group">
            <h4>本地分支 <span>{{ filteredLocal.length }}</span></h4>
            <label
              v-for="ref in filteredLocal"
              :key="ref.fullName"
              class="history-filter-option"
              :class="{ selected: selectedSet.has(ref.fullName) }"
              :title="refTitle(ref)"
            >
              <input
                type="checkbox"
                :checked="selectedSet.has(ref.fullName)"
                @change="toggleRef(ref)"
              />
              <span class="history-filter-name">{{ ref.name }}</span>
              <span v-if="ref.current" class="history-filter-badge">HEAD</span>
            </label>
          </section>

          <section v-if="filteredRemote.length" class="history-filter-group">
            <h4>远程分支 <span>{{ filteredRemote.length }}</span></h4>
            <label
              v-for="ref in filteredRemote"
              :key="ref.fullName"
              class="history-filter-option"
              :class="{ selected: selectedSet.has(ref.fullName) }"
              :title="refTitle(ref)"
            >
              <input
                type="checkbox"
                :checked="selectedSet.has(ref.fullName)"
                @change="toggleRef(ref)"
              />
              <span class="history-filter-name">{{ ref.name }}</span>
            </label>
          </section>

          <section v-if="filteredTags.length" class="history-filter-group">
            <button
              type="button"
              class="history-filter-group-toggle"
              :aria-expanded="showTags"
              @click="tagsOpen = !tagsOpen"
            >
              <span class="history-filter-chevron" :class="{ open: showTags }">›</span>
              <span>tag</span>
              <span class="history-filter-group-count">{{ filteredTags.length }}</span>
              <span v-if="selectedTagCount" class="history-filter-selected-count">
                {{ selectedTagCount }} 已选
              </span>
            </button>
            <div v-if="showTags" class="history-filter-options">
              <label
                v-for="ref in filteredTags"
                :key="ref.fullName"
                class="history-filter-option"
                :class="{ selected: selectedSet.has(ref.fullName) }"
                :title="refTitle(ref)"
              >
                <input
                  type="checkbox"
                  :checked="selectedSet.has(ref.fullName)"
                  @change="toggleRef(ref)"
                />
                <span class="history-filter-name">{{ ref.name }}</span>
              </label>
            </div>
          </section>

          <div
            v-if="!filteredLocal.length && !filteredRemote.length && !filteredTags.length"
            class="history-filter-empty"
          >
            没有匹配的引用
          </div>
        </div>

        <footer class="history-filter-foot">
          <label class="history-filter-first-parent">
            <input
              type="checkbox"
              :checked="modelValue.firstParent"
              @change="toggleFirstParent"
            />
            <span>仅第一父提交</span>
          </label>
          <p>合并提交只显示主线；侧分支父提交会被隐藏。</p>
        </footer>
      </div>
    </Teleport>
  </div>
</template>
