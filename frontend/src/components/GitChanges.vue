<script setup lang="ts">
import { computed, ref } from 'vue'

export type GitFile = {
  path: string
  status: string
  label?: string
  code: string
  staged?: boolean
  origPath?: string | null
}

const props = defineProps<{
  changes: GitFile[]
  staged: GitFile[]
  selectedKey: string
  loading: boolean
  error: string
  noRepo: boolean
}>()

const emit = defineEmits<{
  (e: 'select', file: GitFile): void
  (e: 'navigate', direction: 'prev' | 'next'): void
  (e: 'refresh'): void
}>()

const allFiles = computed<GitFile[]>(() => [
  ...props.staged.map(file => ({ ...file, staged: true })),
  ...props.changes.map(file => ({ ...file, staged: false })),
])
const selectedIndex = computed(() => allFiles.value.findIndex(file => fileKey(file) === props.selectedKey))
const positionText = computed(() =>
  allFiles.value.length ? `${Math.max(selectedIndex.value + 1, 0)}/${allFiles.value.length}` : '0/0',
)
const total = computed(() => allFiles.value.length)
const stagedExpanded = ref(true)
const changesExpanded = ref(true)

function fileKey(file: GitFile) {
  return `${file.staged ? 'staged' : 'change'}:${file.path}`
}
function glyph(file: GitFile) {
  switch (file.status) {
    case 'added': return 'A'
    case 'deleted': return 'D'
    case 'renamed': return 'R'
    case 'untracked': return 'U'
    case 'conflicted': return '!'
    default: return 'M'
  }
}
function statusText(file: GitFile) {
  const fallback: Record<string, string> = {
    added: '新增',
    deleted: '删除',
    renamed: '重命名',
    untracked: '未跟踪',
    conflicted: '冲突',
    modified: '修改',
  }
  return file.label ?? fallback[file.status] ?? '修改'
}
function fileTitle(file: GitFile) {
  return file.origPath && file.origPath !== file.path ? `${file.origPath} → ${file.path}` : file.path
}
function splitPath(path: string) {
  const index = path.lastIndexOf('/')
  return index < 0
    ? { name: path, dir: '' }
    : { name: path.slice(index + 1), dir: path.slice(0, index + 1) }
}
</script>

<template>
  <div class="sc-body">
    <div v-if="error" class="sc-msg error" role="alert">
      <strong>无法读取 Git 状态</strong>
      <p :title="error">{{ error }}</p>
      <button type="button" @click="emit('refresh')">重试</button>
    </div>
    <div v-else-if="loading && !total" class="sc-msg loading" role="status"><span class="sc-spinner"></span>正在读取 Git 状态…</div>
    <div class="sc-nav">
      <button class="sc-step" :disabled="!total" title="上一个变更 (Alt+↑)" @click="emit('navigate', 'prev')">↑</button>
      <button class="sc-step" :disabled="!total" title="下一个变更 (Alt+↓)" @click="emit('navigate', 'next')">↓</button>
      <span class="sc-position" :title="`当前第 ${positionText} 个变更文件`">{{ positionText }}</span>
      <span class="sc-total">{{ total ? `${total} 个变更` : '无变更' }}</span>
    </div>

    <div v-if="total" class="sc-groups" :class="{ under: loading }">
      <section class="sc-group">
        <header class="sc-group-head">
          <button class="sc-group-toggle" type="button" :aria-expanded="stagedExpanded" :aria-label="`${stagedExpanded ? '收起' : '展开'}暂存的更改`" @click="stagedExpanded = !stagedExpanded">{{ stagedExpanded ? '⌄' : '›' }}</button>
          <span class="sc-group-title">暂存的更改</span>
          <span class="sc-group-count">{{ staged.length }}</span>
        </header>
        <div v-if="stagedExpanded && staged.length" class="sc-list">
          <button
            v-for="file in staged"
            :key="'s:' + file.path"
            class="sc-file enter"
            :class="{ selected: selectedKey === 'staged:' + file.path }"
            :title="fileTitle(file)"
            @click="emit('select', { ...file, staged: true })"
          >
            <span class="sc-glyph" :class="file.status">{{ glyph(file) }}</span>
            <span class="sc-copy">
              <span class="sc-name" :title="file.path">{{ splitPath(file.path).name }}</span>
              <span v-if="splitPath(file.path).dir" class="sc-dir" :title="file.path">{{ splitPath(file.path).dir }}</span>
            </span>
            <span class="sc-badge" :class="file.status">{{ statusText(file) }}</span>
          </button>
        </div>
        <p v-else-if="!staged.length" class="sc-group-empty">没有暂存的更改</p>
      </section>

      <section class="sc-group">
        <header class="sc-group-head">
          <button class="sc-group-toggle" type="button" :aria-expanded="changesExpanded" :aria-label="`${changesExpanded ? '收起' : '展开'}更改`" @click="changesExpanded = !changesExpanded">{{ changesExpanded ? '⌄' : '›' }}</button>
          <span class="sc-group-title">更改</span>
          <span class="sc-group-count">{{ changes.length }}</span>
        </header>
        <div v-if="changesExpanded && changes.length" class="sc-list">
          <button
            v-for="file in changes"
            :key="'c:' + file.path"
            class="sc-file enter"
            :class="{ selected: selectedKey === 'change:' + file.path }"
            :title="fileTitle(file)"
            @click="emit('select', { ...file, staged: false })"
          >
            <span class="sc-glyph" :class="file.status">{{ glyph(file) }}</span>
            <span class="sc-copy">
              <span class="sc-name" :title="file.path">{{ splitPath(file.path).name }}</span>
              <span v-if="splitPath(file.path).dir" class="sc-dir" :title="file.path">{{ splitPath(file.path).dir }}</span>
            </span>
            <span class="sc-badge" :class="file.status">{{ statusText(file) }}</span>
          </button>
        </div>
        <p v-else-if="!changes.length" class="sc-group-empty">没有工作区更改</p>
      </section>
    </div>

    <div v-else-if="noRepo" class="empty-git compact-empty">
      <strong>不是 Git 仓库</strong>
      <p>此文件夹尚未初始化 Git 仓库</p>
    </div>
    <div v-else-if="!total && !loading" class="empty-git compact-empty" role="status">
      <strong>工作区干净</strong>
      <p>没有可显示的变更</p>
    </div>
  </div>
</template>
