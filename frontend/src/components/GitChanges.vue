<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import FileIcon from './FileIcon.vue'
import type { GitFile } from '../gitTypes'
import { resolveStagedGroupDisplay } from '../gitChangesState'

const props = defineProps<{
  changes: GitFile[]
  staged: GitFile[]
  selectedKey: string
  loading: boolean
  error: string
  noRepo: boolean
  flat: boolean
  projectPath?: string
}>()

const emit = defineEmits<{
  (e: 'select', file: GitFile): void
  (e: 'navigate', direction: 'prev' | 'next'): void
  (e: 'refresh'): void
}>()

type TreeFile = {
  kind: 'file'
  key: string
  name: string
  path: string
  file: GitFile
}

type TreeFolder = {
  kind: 'folder'
  key: string
  name: string
  path: string
  children: TreeEntry[]
  fileCount: number
}

type TreeEntry = TreeFile | TreeFolder
type VisibleRow = {
  kind: 'file' | 'folder'
  key: string
  depth: number
  name: string
  path: string
  file?: GitFile
  folder?: TreeFolder
}

const allFiles = computed<GitFile[]>(() => [
  ...props.staged.map(file => ({ ...file, staged: true })),
  ...props.changes.map(file => ({ ...file, staged: false })),
])
const total = computed(() => allFiles.value.length)
const selectedIndex = computed(() => allFiles.value.findIndex(file => fileKey(file) === props.selectedKey))
const positionText = computed(() =>
  allFiles.value.length ? `${Math.max(selectedIndex.value + 1, 0)}/${allFiles.value.length}` : '0/0',
)
const stagedExpanded = ref(true)
const changesExpanded = ref(true)
const collapsedDirs = ref<Set<string>>(new Set())
const copyState = ref('')

function buildTree(files: GitFile[], group: 'staged' | 'change'): TreeEntry[] {
  type MutableFolder = {
    kind: 'folder'
    key: string
    name: string
    path: string
    childMap: Map<string, TreeFile | MutableFolder>
  }
  const root: MutableFolder = {
    kind: 'folder',
    key: `${group}:`,
    name: '',
    path: '',
    childMap: new Map(),
  }

  for (const file of files) {
    const segments = file.path.split('/').filter(Boolean)
    if (!segments.length) continue
    let parent = root
    segments.forEach((segment, index) => {
      const last = index === segments.length - 1
      const path = segments.slice(0, index + 1).join('/')
      const key = `${group}:${last ? 'f' : 'd'}:${path}`
      if (last) {
        const leaf: TreeFile = { kind: 'file', key, name: segment, path: file.path, file }
        parent.childMap.set(segment, leaf)
        return
      }
      let folder = parent.childMap.get(segment)
      if (!folder || folder.kind !== 'folder') {
        folder = { kind: 'folder', key, name: segment, path, childMap: new Map() }
        parent.childMap.set(segment, folder)
      }
      parent = folder as MutableFolder
    })
  }

  function finalize(folder: MutableFolder): TreeEntry[] {
    const entries: TreeEntry[] = []
    for (const entry of folder.childMap.values()) {
      if (entry.kind === 'file') {
        entries.push(entry)
        continue
      }
      const children = finalize(entry)
      const fileCount = children.reduce((count, child) => count + (child.kind === 'file' ? 1 : child.fileCount), 0)
      entries.push({
        kind: 'folder',
        key: entry.key,
        name: entry.name,
        path: entry.path,
        children,
        fileCount,
      })
    }
    return entries.sort((left, right) => {
      if (left.kind !== right.kind) return left.kind === 'folder' ? -1 : 1
      return left.name.localeCompare(right.name, 'zh-CN')
    })
  }

  return finalize(root)
}

const stagedTree = computed(() => buildTree(props.staged, 'staged'))
const changesTree = computed(() => buildTree(props.changes, 'change'))

function flatRows(files: GitFile[], group: 'staged' | 'change'): VisibleRow[] {
  return files
    .map(file => ({ ...file, staged: group === 'staged' }))
    .sort((left, right) => left.path.localeCompare(right.path, 'zh-CN'))
    .map(file => ({
      kind: 'file' as const,
      key: `${group}:f:${file.path}`,
      depth: 0,
      name: file.path.slice(file.path.lastIndexOf('/') + 1),
      path: file.path,
      file,
    }))
}

function flattenTree(entries: TreeEntry[], depth = 0, rows: VisibleRow[] = []): VisibleRow[] {
  for (const entry of entries) {
    if (entry.kind === 'file') {
      rows.push({ kind: 'file', key: entry.key, depth, name: entry.name, path: entry.path, file: entry.file })
      continue
    }
    rows.push({ kind: 'folder', key: entry.key, depth, name: entry.name, path: entry.path, folder: entry })
    if (!collapsedDirs.value.has(entry.key)) flattenTree(entry.children, depth + 1, rows)
  }
  return rows
}

const stagedRows = computed(() => props.flat ? flatRows(props.staged, 'staged') : flattenTree(stagedTree.value))
const changesRows = computed(() => props.flat ? flatRows(props.changes, 'change') : flattenTree(changesTree.value))
const stagedGroup = computed(() => resolveStagedGroupDisplay(props.staged.length, stagedExpanded.value))
const rootEl = ref<HTMLElement | null>(null)

watch(() => props.staged.length, async (next, previous) => {
  if (previous <= 0 || next > 0) return

  const active = document.activeElement as HTMLElement | null
  if (!active?.closest('[data-git-group="staged"]')) return
  const focusedPath = active.closest<HTMLElement>('.sc-tree-row')?.dataset.path

  await nextTick()
  const currentFocus = document.activeElement
  if (currentFocus && currentFocus !== document.body && currentFocus !== document.documentElement) return

  const root = rootEl.value
  if (!root) return
  let target: HTMLElement | null = null
  if (focusedPath) {
    target = [...root.querySelectorAll<HTMLElement>('[data-git-group="change"] .sc-tree-row')]
      .find(row => row.dataset.path === focusedPath) ?? null
  }
  target ??= root.querySelector<HTMLElement>('[data-git-group="change"] .sc-group-head')
  target ??= document.querySelector<HTMLElement>('.pane-heading button[title="刷新 Git 状态"]')
  target?.focus()
})

function toggleStagedGroup() {
  if (stagedGroup.value.empty) return
  stagedExpanded.value = !stagedExpanded.value
}

function fileKey(file: GitFile) {
  return `${file.staged ? 'staged' : 'change'}:${file.path}`
}

function toggleFolder(key: string) {
  const next = new Set(collapsedDirs.value)
  if (next.has(key)) next.delete(key)
  else next.add(key)
  collapsedDirs.value = next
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

function fileDir(path: string) {
  const slash = path.lastIndexOf('/')
  return slash > 0 ? path.slice(0, slash) : ''
}

async function copyDiagnostics() {
  const text = [
    `路径: ${props.projectPath ?? '(未知)'}`,
    `错误: ${props.error}`,
    `时间: ${new Date().toISOString()}`,
  ].join('\n')
  try {
    await navigator.clipboard.writeText(text)
    copyState.value = '已复制'
    window.setTimeout(() => { copyState.value = '' }, 1600)
  } catch {
    copyState.value = '复制失败'
  }
}
</script>

<template>
  <div ref="rootEl" class="sc-body">
    <div v-if="error" class="sc-error-state" role="alert">
      <div class="sc-error-icon">!</div>
      <strong>无法读取 Git 状态</strong>
      <p>{{ error }}</p>
      <code v-if="projectPath" :title="projectPath">{{ projectPath }}</code>
      <div class="sc-error-actions">
        <button type="button" @click="emit('refresh')">重试</button>
        <button type="button" class="secondary" @click="copyDiagnostics">{{ copyState || '复制诊断' }}</button>
      </div>
    </div>

    <div v-else-if="loading && !total" class="sc-state" role="status">
      <span class="sc-spinner"></span>
      <span>正在读取 Git 状态…</span>
    </div>

    <template v-else>
      <div class="sc-nav">
        <button class="sc-step" :disabled="!total" title="上一个变更 (Alt+↑)" @click="emit('navigate', 'prev')">↑</button>
        <button class="sc-step" :disabled="!total" title="下一个变更 (Alt+↓)" @click="emit('navigate', 'next')">↓</button>
        <span class="sc-position" :title="`当前第 ${positionText} 个变更文件`">{{ positionText }}</span>
        <span v-if="loading" class="sc-spinner compact" aria-hidden="true"></span>
        <span class="sc-total">{{ total ? `${total} 个变更` : '无变更' }}</span>
      </div>

      <div v-if="noRepo" class="sc-state">
        <strong>不是 Git 仓库</strong>
        <p>此文件夹尚未初始化 Git 仓库</p>
      </div>
      <div v-else-if="!total && !loading" class="sc-state">
        <strong>工作区干净</strong>
        <p>没有可显示的变更</p>
      </div>
      <div v-else class="sc-groups" :class="{ under: loading }">
        <section class="sc-group" data-git-group="staged">
          <button class="sc-group-head" type="button" :aria-expanded="stagedGroup.expanded" :aria-disabled="stagedGroup.empty ? 'true' : undefined" @click="toggleStagedGroup">
            <span class="sc-chevron" :class="{ open: stagedGroup.expanded }">›</span>
            <span class="sc-group-title">暂存的更改</span>
            <span class="sc-group-count">{{ staged.length }}</span>
          </button>
          <div v-if="stagedGroup.rowsVisible" class="sc-tree">
            <button
              v-for="row in stagedRows"
              :key="row.key"
              class="sc-tree-row"
              :class="{ folder: row.kind === 'folder', flat, selected: row.file && selectedKey === fileKey(row.file) }"
              :style="{ paddingLeft: `${7 + row.depth * 12}px` }"
              :data-path="row.path"
              type="button"
              :title="row.file ? fileTitle(row.file) : row.path"
              @click="row.kind === 'folder' ? toggleFolder(row.key) : row.file && emit('select', { ...row.file, staged: true })"
            >
              <template v-if="row.kind === 'folder'">
                <span class="sc-chevron small" :class="{ open: !collapsedDirs.has(row.key) }">›</span>
                <FileIcon :folder="row.name" :expanded="!collapsedDirs.has(row.key)" />
                <span class="sc-name">{{ row.name }}</span>
                <span class="sc-folder-count">{{ row.folder?.fileCount }}</span>
              </template>
              <template v-else-if="row.file">
                <span v-if="!flat" class="sc-chevron small" aria-hidden="true"></span>
                <FileIcon :path="row.path" />
                <span v-if="flat" class="sc-file-copy">
                  <span class="sc-file-name">{{ row.name }}</span>
                  <span v-if="fileDir(row.path)" class="sc-file-dir">{{ fileDir(row.path) }}</span>
                </span>
                <span v-else class="sc-name">{{ row.name }}</span>
                <span class="sc-glyph" :class="row.file.status" :title="statusText(row.file)">{{ glyph(row.file) }}</span>
              </template>
            </button>
          </div>
        </section>

        <section class="sc-group" data-git-group="change">
          <button class="sc-group-head" type="button" :aria-expanded="changesExpanded" @click="changesExpanded = !changesExpanded">
            <span class="sc-chevron" :class="{ open: changesExpanded }">›</span>
            <span class="sc-group-title">更改</span>
            <span class="sc-group-count">{{ changes.length }}</span>
          </button>
          <div v-if="changesExpanded && changesRows.length" class="sc-tree">
            <button
              v-for="row in changesRows"
              :key="row.key"
              class="sc-tree-row"
              :class="{ folder: row.kind === 'folder', flat, selected: row.file && selectedKey === fileKey(row.file) }"
              :style="{ paddingLeft: `${7 + row.depth * 12}px` }"
              :data-path="row.path"
              type="button"
              :title="row.file ? fileTitle(row.file) : row.path"
              @click="row.kind === 'folder' ? toggleFolder(row.key) : row.file && emit('select', { ...row.file, staged: false })"
            >
              <template v-if="row.kind === 'folder'">
                <span class="sc-chevron small" :class="{ open: !collapsedDirs.has(row.key) }">›</span>
                <FileIcon :folder="row.name" :expanded="!collapsedDirs.has(row.key)" />
                <span class="sc-name">{{ row.name }}</span>
                <span class="sc-folder-count">{{ row.folder?.fileCount }}</span>
              </template>
              <template v-else-if="row.file">
                <span v-if="!flat" class="sc-chevron small" aria-hidden="true"></span>
                <FileIcon :path="row.path" />
                <span v-if="flat" class="sc-file-copy">
                  <span class="sc-file-name">{{ row.name }}</span>
                  <span v-if="fileDir(row.path)" class="sc-file-dir">{{ fileDir(row.path) }}</span>
                </span>
                <span v-else class="sc-name">{{ row.name }}</span>
                <span class="sc-glyph" :class="row.file.status" :title="statusText(row.file)">{{ glyph(row.file) }}</span>
              </template>
            </button>
          </div>
          <p v-else-if="!changes.length" class="sc-group-empty">没有工作区更改</p>
        </section>
      </div>
    </template>
  </div>
</template>
