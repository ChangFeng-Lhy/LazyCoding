<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import FileIcon from './FileIcon.vue'
import type { GitBulkAction, GitFile, GitFileAction } from '../gitTypes'
import {
  clampMenuPosition,
  gitActionLabels,
  inlineRowActions,
  resolveStagedGroupDisplay,
  resolveWorktreeSelection,
  selectionKey as fileKey,
  worktreeFiles,
  type GitFileBatchMutation,
  type GitFileMutation,
} from '../gitChangesState'

const props = defineProps<{
  changes: GitFile[]
  staged: GitFile[]
  selectedKey: string
  loading: boolean
  error: string
  noRepo: boolean
  flat: boolean
  projectPath?: string
  actionBusy: boolean
  actionFeedback: { path?: string; message: string; error: boolean } | null
  runAction: (mutation: GitFileMutation) => Promise<void>
  runBatch: (mutation: GitFileBatchMutation) => Promise<void>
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

const allFiles = computed(() => worktreeFiles(props.staged, props.changes))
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
        const leaf: TreeFile = { kind: 'file', key, name: segment, path: file.path, file: { ...file, staged: group === 'staged' } }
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
const batchSelection = shallowRef(new Set<string>())
let batchAnchor: string | undefined

function batchScope(staged: boolean) {
  const group = allFiles.value.filter(file => file.staged === staged)
  const selected = group.filter(file => batchSelection.value.has(fileKey(file)))
  return { files: selected.length ? selected : group, selected: selected.length > 0 }
}

function rowActionTitle(action: GitBulkAction) {
  switch (action) {
    case 'stage': return '暂存此文件'
    case 'unstage': return '取消暂存此文件'
    case 'discard': return '丢弃此文件的工作区更改'
  }
}

function rowActionAriaLabel(action: GitBulkAction, file: GitFile) {
  return `${rowActionTitle(action)}：${file.path}`
}

function actionIconPaths(action: GitBulkAction) {
  switch (action) {
    case 'stage': return ['M8 3v10M3 8h10']
    case 'unstage': return ['M3 8h10']
    case 'discard': return [
      'M4.2 5.3h5.3a3.1 3.1 0 0 1 0 6.2H5.2',
      'm6.2 2.9-2.5 2.4 2.5 2.5',
    ]
  }
}

function selectForBatch(file: GitFile, range: boolean) {
  const key = fileKey(file)
  const rows = file.staged ? stagedRows.value : changesRows.value
  const keys = rows.flatMap(row => row.file ? [fileKey(row.file)] : [])
  const anchorIndex = keys.indexOf(batchAnchor ?? '')
  const index = keys.indexOf(key)
  if (range && anchorIndex >= 0) {
    batchSelection.value = new Set(keys.slice(Math.min(index, anchorIndex), Math.max(index, anchorIndex) + 1))
    return
  }

  const next = new Set(batchSelection.value)
  if (!next.size && anchorIndex >= 0 && batchAnchor !== key) next.add(keys[anchorIndex])
  if (!next.delete(key)) next.add(key)
  batchSelection.value = next
  batchAnchor = key
}

function onRowClick(row: VisibleRow, event: MouseEvent) {
  if (row.kind === 'folder') {
    toggleFolder(row.key)
  } else if (row.file) {
    if (event.shiftKey || event.ctrlKey || event.metaKey) {
      selectForBatch(row.file, event.shiftKey)
      return
    }
    batchSelection.value = new Set()
    batchAnchor = fileKey(row.file)
    emit('select', row.file)
  }
}

const stagedBatchScope = computed(() => batchScope(true))
const changesBatchScope = computed(() => batchScope(false))
const stagedUnstageFiles = computed(() => stagedBatchScope.value.files.filter(file => file.actions?.includes('unstage')))
const changesStageFiles = computed(() => changesBatchScope.value.files.filter(file => file.actions?.includes('stage')))
const changesDiscardFiles = computed(() => changesBatchScope.value.files.filter(file => file.actions?.includes('discard')))

function bulkActionTitle(label: string, eligibleCount: number, totalCount: number, emptyReason: string) {
  if (!eligibleCount) return emptyReason
  return eligibleCount < totalCount
    ? `${label}（${eligibleCount}/${totalCount}）`
    : `${label}（${eligibleCount}）`
}

const stagedUnstageTitle = computed(() => bulkActionTitle(
  stagedBatchScope.value.selected ? '取消暂存所选更改' : '取消暂存全部更改',
  stagedUnstageFiles.value.length,
  stagedBatchScope.value.files.length,
  '没有可取消暂存的文件',
))
const changesStageTitle = computed(() => bulkActionTitle(
  changesBatchScope.value.selected ? '暂存所选更改' : '暂存全部更改',
  changesStageFiles.value.length,
  changesBatchScope.value.files.length,
  '没有可暂存的更改',
))
const changesDiscardTitle = computed(() => bulkActionTitle(
  changesBatchScope.value.selected ? '丢弃所选更改' : '丢弃全部更改',
  changesDiscardFiles.value.length,
  changesBatchScope.value.files.length,
  '没有可丢弃的工作区更改',
))

const selectedForBatchCount = computed(() => allFiles.value.filter(file => batchSelection.value.has(fileKey(file))).length)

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
    const row = [...root.querySelectorAll<HTMLElement>('[data-git-group="change"] .sc-tree-row')]
      .find(candidate => candidate.dataset.path === focusedPath)
    target = row?.querySelector<HTMLElement>('.sc-tree-main') ?? null
  }
  target ??= root.querySelector<HTMLElement>('[data-git-group="change"] .sc-group-toggle')
  target ??= document.querySelector<HTMLElement>('.pane-heading button[title="刷新 Git 状态"]')
  target?.focus()
})

function toggleStagedGroup() {
  if (stagedGroup.value.empty) return
  stagedExpanded.value = !stagedExpanded.value
}

type DiscardConfirmation =
  | { mode: 'bulk'; files: GitFile[]; selected: boolean }
  | { mode: 'single'; files: [GitFile] }

const discardConfirmation = shallowRef<DiscardConfirmation | null>(null)
const discardTitle = computed(() => {
  const pending = discardConfirmation.value
  if (pending?.mode !== 'bulk') return '丢弃此文件的更改'
  return pending.selected ? '丢弃所选更改' : '丢弃全部更改'
})
const discardDialogEl = ref<HTMLElement | null>(null)
const discardCancelButton = ref<HTMLButtonElement | null>(null)
let discardTrigger: HTMLElement | null = null

async function showDiscardConfirmation(
  value: DiscardConfirmation,
  trigger: HTMLElement | null,
) {
  if (props.actionBusy || !value.files.length) return
  discardTrigger = trigger
  discardConfirmation.value = value
  await nextTick()
  discardCancelButton.value?.focus({ preventScroll: true })
}

async function openDiscardDialog(event: MouseEvent) {
  await showDiscardConfirmation({
    mode: 'bulk',
    files: changesDiscardFiles.value.map(file => ({ ...file })),
    selected: changesBatchScope.value.selected,
  }, event.currentTarget as HTMLElement)
}

async function openSingleDiscardDialog(file: GitFile, trigger: HTMLElement) {
  await showDiscardConfirmation({
    mode: 'single',
    files: [{ ...file }],
  }, trigger)
}

function closeDiscardDialog(restoreFocus = true) {
  const trigger = discardTrigger
  discardConfirmation.value = null
  discardTrigger = null
  if (restoreFocus) void nextTick(() => {
    if (trigger?.isConnected && trigger.getAttribute('aria-disabled') !== 'true') {
      trigger.focus({ preventScroll: true })
    }
  })
}

function onDiscardDialogKey(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    closeDiscardDialog(true)
    return
  }
  if (event.key !== 'Tab') return
  const dialog = discardDialogEl.value
  const controls = dialog
    ? [...dialog.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')]
    : []
  if (!controls.length) {
    event.preventDefault()
    dialog?.focus({ preventScroll: true })
    return
  }
  const first = controls[0]!
  const last = controls[controls.length - 1]!
  const active = document.activeElement
  if (event.shiftKey && (active === first || !dialog?.contains(active))) {
    event.preventDefault()
    last.focus()
  } else if (!event.shiftKey && (active === last || !dialog?.contains(active))) {
    event.preventDefault()
    first.focus()
  }
}

function findRowByKey(root: HTMLElement, key: string) {
  return [...root.querySelectorAll<HTMLElement>('[data-git-file-key]')]
    .find(element => element.dataset.gitFileKey === key) ?? null
}

function findRowByPath(root: HTMLElement, path: string) {
  const row = [...root.querySelectorAll<HTMLElement>('.sc-tree-row[data-path]')]
    .find(element => element.dataset.path === path)
  return row?.querySelector<HTMLElement>('.sc-tree-main') ?? null
}

function focusBulkFallback(root: HTMLElement, group: 'staged' | 'change') {
  return root.querySelector<HTMLElement>(`[data-git-group="${group}"] .sc-group-toggle`)
    ?? root.querySelector<HTMLElement>('.sc-state[tabindex], .sc-error-actions button')
    ?? root.querySelector<HTMLElement>('.sc-nav')
}

async function runBulkAction(
  action: GitBulkAction,
  group: 'staged' | 'change',
  files: GitFile[],
  trigger: HTMLElement | null,
) {
  if (props.actionBusy || !files.length) return
  const project = props.projectPath
  const previousFiles = allFiles.value
  const selectedIndexBefore = selectedIndex.value
  const selectedFile = previousFiles[selectedIndexBefore]
  const mutation: GitFileBatchMutation = {
    action,
    files: files.map(file => ({ ...file, staged: group === 'staged' })),
  }

  await props.runBatch(mutation)
  await nextTick()
  const root = rootEl.value
  if (!root || props.projectPath !== project) return
  const active = document.activeElement
  if (trigger?.isConnected && trigger.getAttribute('aria-disabled') !== 'true' && active === trigger) return

  let target = props.selectedKey ? findRowByKey(root, props.selectedKey) : null
  if (!target && selectedFile) {
    const remainingPaths = new Set(allFiles.value.map(file => file.path))
    const next = previousFiles.slice(selectedIndexBefore + 1).find(file => remainingPaths.has(file.path))
      ?? previousFiles.slice(0, selectedIndexBefore).reverse().find(file => remainingPaths.has(file.path))
    target = next ? findRowByPath(root, next.path) : findRowByPath(root, selectedFile.path)
  }
  target ??= focusBulkFallback(root, group)
  target?.focus({ preventScroll: true })
}

function onGroupAction(
  action: 'stage' | 'unstage',
  group: 'staged' | 'change',
  event: MouseEvent,
) {
  const files = action === 'stage' ? changesStageFiles.value : stagedUnstageFiles.value
  void runBulkAction(action, group, files, event.currentTarget as HTMLElement)
}

async function runSingleAction(action: GitFileAction, file: GitFile, trigger: HTMLElement | null) {
  if (props.actionBusy) return
  const project = props.projectPath
  const mutation = { action, file }
  await props.runAction(mutation)
  await nextTick()
  const root = rootEl.value
  if (!root || props.projectPath !== project) return
  const active = document.activeElement
  if (trigger?.isConnected && trigger.getAttribute('aria-disabled') !== 'true' && active === trigger) return

  const replacement = resolveWorktreeSelection(allFiles.value, file, mutation)
  const target = (replacement ? findRowByKey(root, fileKey(replacement)) : null)
    ?? focusBulkFallback(root, action === 'unstage' ? 'staged' : 'change')
  target?.focus({ preventScroll: true })
}

function onRowAction(action: GitBulkAction, file: GitFile, event: MouseEvent) {
  const trigger = event.currentTarget as HTMLElement
  if (action === 'discard') {
    void openSingleDiscardDialog(file, trigger)
    return
  }
  void runSingleAction(action, file, trigger)
}

async function confirmDiscard() {
  const pending = discardConfirmation.value
  if (!pending) return
  const trigger = discardTrigger
  discardConfirmation.value = null
  discardTrigger = null
  if (pending.mode === 'bulk') {
    await runBulkAction('discard', 'change', pending.files, trigger)
  } else {
    await runSingleAction('discard', pending.files[0], trigger)
  }
}

const menu = shallowRef<{ file: GitFile; trigger: HTMLElement } | null>(null)
const menuEl = ref<HTMLElement | null>(null)
const menuPosition = ref({ x: 0, y: 0 })
const activeAction = ref(0)

function focusAction(index: number) {
  const items = menuEl.value?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')
  if (!items?.length) return
  activeAction.value = (index + items.length) % items.length
  items[activeAction.value]?.focus()
}

async function openMenu(event: MouseEvent | KeyboardEvent, file?: GitFile) {
  if (!file?.actions?.length) return
  event.preventDefault()
  if (props.actionBusy) return
  const trigger = event.currentTarget as HTMLElement
  const bounds = trigger.getBoundingClientRect()
  const pointer = event instanceof MouseEvent && (event.clientX !== 0 || event.clientY !== 0)
  const x = pointer ? event.clientX : bounds.left
  const y = pointer ? event.clientY : bounds.bottom
  const context = { file, trigger }
  menu.value = context
  menuPosition.value = { x, y }
  await nextTick()
  if (menu.value !== context || !menuEl.value) return
  const { width, height } = menuEl.value.getBoundingClientRect()
  menuPosition.value = clampMenuPosition(x, y, width, height, document.documentElement.clientWidth, document.documentElement.clientHeight)
  await nextTick()
  if (menu.value === context) focusAction(0)
}

function onRowKey(event: KeyboardEvent, file?: GitFile) {
  if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
    void openMenu(event, file)
  } else if (file && event.code === 'Space' && (event.ctrlKey || event.metaKey || event.shiftKey)) {
    event.preventDefault()
    if (!event.repeat) selectForBatch(file, event.shiftKey)
  }
}

function closeMenu(restoreFocus = false) {
  const trigger = menu.value?.trigger
  menu.value = null
  if (restoreFocus) trigger?.focus({ preventScroll: true })
}

function onMenuKey(event: KeyboardEvent) {
  switch (event.key) {
    case 'Escape':
      closeMenu(true)
      break
    case 'Tab':
      closeMenu(true)
      return
    case 'ArrowDown':
      focusAction(activeAction.value + 1)
      break
    case 'ArrowUp':
      focusAction(activeAction.value - 1)
      break
    case 'Home':
      focusAction(0)
      break
    case 'End':
      focusAction(-1)
      break
    default:
      return
  }
  event.preventDefault()
  event.stopPropagation()
}

function onMenuFocusOut(event: FocusEvent) {
  if (!menuEl.value?.contains(event.relatedTarget as Node | null)) closeMenu()
}

function onOutsidePointer(event: PointerEvent) {
  if (menu.value && !menuEl.value?.contains(event.target as Node)) closeMenu()
}

function onScroll(event: Event) {
  if (menu.value && event.target !== menuEl.value) closeMenu(true)
}

function onWindowBlur() {
  closeMenu()
}

function onResize() {
  closeMenu(true)
}

async function invokeAction(action: GitFileAction) {
  const context = menu.value
  if (!context || props.actionBusy) return
  closeMenu(true)
  if (action === 'discard') {
    await openSingleDiscardDialog(context.file, context.trigger)
    return
  }
  await runSingleAction(action, context.file, context.trigger)
}

watch([allFiles, () => props.projectPath, () => props.error, () => props.flat], ([files, path, error, flat], [, previousPath, , previousFlat]) => {
  const context = menu.value
  if (!context) return
  const current = files.find(file => fileKey(file) === fileKey(context.file))
  if (path !== previousPath || flat !== previousFlat || error || !current
    || current.code !== context.file.code || current.origPath !== context.file.origPath
    || current.actions?.join() !== context.file.actions?.join()) closeMenu(!error && path === previousPath)
})

watch(() => props.projectPath, () => {
  batchSelection.value = new Set()
  batchAnchor = undefined
  if (discardConfirmation.value) closeDiscardDialog(false)
})

watch(allFiles, files => {
  const keys = new Set(files.map(fileKey))
  batchSelection.value = new Set([...batchSelection.value].filter(key => keys.has(key)))
  if (batchAnchor && !keys.has(batchAnchor)) batchAnchor = undefined
})

watch(() => props.changes, changes => {
  if (!discardConfirmation.value) return
  const current = new Set(changes.map(file => file.path))
  if (!discardConfirmation.value.files.every(file => current.has(file.path))) {
    closeDiscardDialog(true)
  }
})

onMounted(() => {
  document.addEventListener('pointerdown', onOutsidePointer, true)
  window.addEventListener('scroll', onScroll, true)
  window.addEventListener('blur', onWindowBlur)
  window.addEventListener('resize', onResize)
})

onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', onOutsidePointer, true)
  window.removeEventListener('scroll', onScroll, true)
  window.removeEventListener('blur', onWindowBlur)
  window.removeEventListener('resize', onResize)
})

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
  <div ref="rootEl" class="sc-body" data-workspace-focus-region="changes">
    <div v-if="actionBusy" class="sc-action-feedback" role="status">正在更新 Git 更改…</div>
    <div v-else-if="actionFeedback" class="sc-action-feedback" :class="{ failed: actionFeedback.error }"
      :role="actionFeedback.error ? 'alert' : 'status'" :title="actionFeedback.path">
      {{ actionFeedback.message }}<template v-if="actionFeedback.path"> · {{ actionFeedback.path }}</template>
    </div>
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
      <div class="sc-nav" tabindex="-1" aria-label="变更文件导航" data-workspace-focus-key="changes:nav">
        <button class="sc-step" :disabled="!total" title="上一个变更 (Alt+↑)" @click="emit('navigate', 'prev')">↑</button>
        <button class="sc-step" :disabled="!total" title="下一个变更 (Alt+↓)" @click="emit('navigate', 'next')">↓</button>
        <span class="sc-position" :title="`当前第 ${positionText} 个变更文件`">{{ positionText }}</span>
        <span v-if="loading" class="sc-spinner compact" aria-hidden="true"></span>
        <span class="sc-total">{{ selectedForBatchCount ? `已选 ${selectedForBatchCount} 个` : total ? `${total} 个变更` : '无变更' }}</span>
      </div>

      <div v-if="noRepo" class="sc-state" tabindex="-1">
        <strong>不是 Git 仓库</strong>
        <p>此文件夹尚未初始化 Git 仓库</p>
      </div>
      <div v-else-if="!total && !loading" class="sc-state" tabindex="-1">
        <strong>工作区干净</strong>
        <p>没有可显示的变更</p>
      </div>
      <div v-else class="sc-groups" :class="{ under: loading }">
        <section class="sc-group" data-git-group="staged">
          <div class="sc-group-head">
            <button class="sc-group-toggle" type="button" data-workspace-focus-key="changes:group:staged" :aria-expanded="stagedGroup.expanded" :aria-disabled="stagedGroup.empty ? 'true' : undefined" @click="toggleStagedGroup">
              <span class="sc-chevron" :class="{ open: stagedGroup.expanded }">›</span>
              <span class="sc-group-title">暂存的更改</span>
              <span class="sc-group-count">{{ staged.length }}</span>
            </button>
            <div v-if="staged.length" class="sc-group-actions" role="group" aria-label="暂存更改操作">
              <button
                class="sc-group-action"
                type="button"
                data-group-action="unstage"
                :aria-disabled="!stagedUnstageFiles.length || actionBusy"
                :title="stagedUnstageTitle"
                :aria-label="stagedUnstageTitle"
                @click="onGroupAction('unstage', 'staged', $event)"
              >
                <svg class="sc-group-action-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true" focusable="false">
                  <path d="M3 8h10" />
                </svg>
              </button>
            </div>
          </div>
          <div v-if="stagedGroup.rowsVisible" class="sc-tree">
            <div
              v-for="row in stagedRows"
              :key="row.key"
              class="sc-tree-row"
              :class="{ folder: row.kind === 'folder', flat, selected: row.file && selectedKey === fileKey(row.file), 'batch-selected': row.file && batchSelection.has(fileKey(row.file)) }"
              :style="{ paddingLeft: `${7 + row.depth * 12}px` }"
              :data-path="row.path"
              @click="onRowClick(row, $event)"
            >
              <button
                class="sc-tree-main"
                type="button"
                :data-workspace-focus-key="`changes:row:${row.key}`"
                :data-git-file-key="row.file ? fileKey(row.file) : undefined"
                :aria-haspopup="row.file?.actions?.length ? 'menu' : undefined"
                :aria-keyshortcuts="row.file ? 'Control+Space Meta+Space Shift+Space Shift+F10' : undefined"
                :aria-pressed="row.file ? batchSelection.has(fileKey(row.file)) : undefined"
                :aria-expanded="row.file?.actions?.length ? menu?.trigger.dataset.gitFileKey === fileKey(row.file) : undefined"
                @contextmenu="openMenu($event, row.file)"
                @keydown="onRowKey($event, row.file)"
                :title="row.file ? fileTitle(row.file) : row.path"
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
              <div
                v-if="row.file && inlineRowActions(row.file, 'staged').length"
                class="sc-row-actions"
                role="group"
                :aria-label="`${row.file.path} 操作`"
                @click.stop
              >
                <button
                  v-for="action in inlineRowActions(row.file, 'staged')"
                  :key="action"
                  class="sc-row-action"
                  type="button"
                  :data-row-action="action"
                  :aria-disabled="actionBusy"
                  :title="rowActionTitle(action)"
                  :aria-label="rowActionAriaLabel(action, row.file)"
                  @click.stop="onRowAction(action, row.file, $event)"
                >
                  <svg class="sc-group-action-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
                    <path v-for="(path, index) in actionIconPaths(action)" :key="index" :d="path" />
                  </svg>
                </button>
              </div>
            </div>
          </div>
        </section>

        <section class="sc-group" data-git-group="change">
          <div class="sc-group-head">
            <button class="sc-group-toggle" type="button" data-workspace-focus-key="changes:group:change" :aria-expanded="changesExpanded" @click="changesExpanded = !changesExpanded">
              <span class="sc-chevron" :class="{ open: changesExpanded }">›</span>
              <span class="sc-group-title">更改</span>
              <span class="sc-group-count">{{ changes.length }}</span>
            </button>
            <div v-if="changes.length" class="sc-group-actions" role="group" aria-label="工作区更改操作">
              <button
                class="sc-group-action"
                type="button"
                data-group-action="stage"
                :aria-disabled="!changesStageFiles.length || actionBusy"
                :title="changesStageTitle"
                :aria-label="changesStageTitle"
                @click="onGroupAction('stage', 'change', $event)"
              >
                <svg class="sc-group-action-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true" focusable="false">
                  <path d="M8 3v10M3 8h10" />
                </svg>
              </button>
              <button
                class="sc-group-action discard"
                type="button"
                data-group-action="discard"
                :aria-disabled="!changesDiscardFiles.length || actionBusy"
                :title="changesDiscardTitle"
                :aria-label="changesDiscardTitle"
                @click="openDiscardDialog"
              >
                <svg class="sc-group-action-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
                  <path d="M4.2 5.3h5.3a3.1 3.1 0 0 1 0 6.2H5.2" />
                  <path d="m6.2 2.9-2.5 2.4 2.5 2.5" />
                </svg>
              </button>
            </div>
          </div>
          <div v-if="changesExpanded && changesRows.length" class="sc-tree">
            <div
              v-for="row in changesRows"
              :key="row.key"
              class="sc-tree-row"
              :class="{ folder: row.kind === 'folder', flat, selected: row.file && selectedKey === fileKey(row.file), 'batch-selected': row.file && batchSelection.has(fileKey(row.file)) }"
              :style="{ paddingLeft: `${7 + row.depth * 12}px` }"
              :data-path="row.path"
              @click="onRowClick(row, $event)"
            >
              <button
                class="sc-tree-main"
                type="button"
                :data-workspace-focus-key="`changes:row:${row.key}`"
                :data-git-file-key="row.file ? fileKey(row.file) : undefined"
                :aria-haspopup="row.file?.actions?.length ? 'menu' : undefined"
                :aria-keyshortcuts="row.file ? 'Control+Space Meta+Space Shift+Space Shift+F10' : undefined"
                :aria-pressed="row.file ? batchSelection.has(fileKey(row.file)) : undefined"
                :aria-expanded="row.file?.actions?.length ? menu?.trigger.dataset.gitFileKey === fileKey(row.file) : undefined"
                @contextmenu="openMenu($event, row.file)"
                @keydown="onRowKey($event, row.file)"
                :title="row.file ? fileTitle(row.file) : row.path"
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
              <div
                v-if="row.file && inlineRowActions(row.file, 'change').length"
                class="sc-row-actions"
                role="group"
                :aria-label="`${row.file.path} 操作`"
                @click.stop
              >
                <button
                  v-for="action in inlineRowActions(row.file, 'change')"
                  :key="action"
                  class="sc-row-action"
                  :class="{ discard: action === 'discard' }"
                  type="button"
                  :data-row-action="action"
                  :aria-disabled="actionBusy"
                  :title="rowActionTitle(action)"
                  :aria-label="rowActionAriaLabel(action, row.file)"
                  @click.stop="onRowAction(action, row.file, $event)"
                >
                  <svg class="sc-group-action-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
                    <path v-for="(path, index) in actionIconPaths(action)" :key="index" :d="path" />
                  </svg>
                </button>
              </div>
            </div>
          </div>
          <p v-else-if="!changes.length" class="sc-group-empty">没有工作区更改</p>
        </section>
      </div>
    </template>

    <Teleport to="body">
      <div v-if="menu" ref="menuEl" class="sc-file-menu" role="menu" :aria-label="fileTitle(menu.file)"
        :style="{ left: `${menuPosition.x}px`, top: `${menuPosition.y}px` }"
        @keydown="onMenuKey" @focusout="onMenuFocusOut" @contextmenu.prevent>
        <button v-for="(action, index) in menu.file.actions" :key="action" type="button" role="menuitem"
          :class="{ danger: action === 'discard' }" :tabindex="index === activeAction ? 0 : -1"
          @focus="activeAction = index" @click="invokeAction(action)">
          {{ gitActionLabels[action] }}
        </button>
      </div>
    </Teleport>

    <Teleport to="body">
      <div v-if="discardConfirmation" class="modal-backdrop sc-discard-backdrop" @click.self="closeDiscardDialog(true)">
        <section ref="discardDialogEl" class="folder-modal sc-discard-modal" role="dialog" aria-modal="true"
          aria-labelledby="sc-discard-title" aria-describedby="sc-discard-description" tabindex="-1"
          @keydown="onDiscardDialogKey">
          <header>
            <div>
              <h2 id="sc-discard-title">{{ discardTitle }}？</h2>
              <p>{{ discardConfirmation.mode === 'bulk' ? '只影响“更改”分组中的工作区内容' : '只影响该文件的工作区内容' }}</p>
            </div>
          </header>
          <div id="sc-discard-description" class="sc-discard-copy">
            <p v-if="discardConfirmation.mode === 'bulk'">
              将永久丢弃 <strong>{{ discardConfirmation.files.length }}</strong> 个文件的工作区更改。已暂存的内容不会受影响。
            </p>
            <p v-else>
              将永久丢弃 <code class="sc-discard-path" :title="fileTitle(discardConfirmation.files[0])">{{ fileTitle(discardConfirmation.files[0]) }}</code> 的工作区更改。已暂存的内容不会受影响。
            </p>
            <p class="sc-discard-warning">此操作无法撤销。</p>
          </div>
          <footer>
            <button ref="discardCancelButton" class="sc-discard-cancel" type="button" @click="closeDiscardDialog(true)">取消</button>
            <button class="sc-discard-confirm" type="button" @click="confirmDiscard">
              {{ discardConfirmation.mode === 'bulk' ? (discardConfirmation.selected ? '丢弃所选' : '丢弃全部') : '丢弃更改' }}
            </button>
          </footer>
        </section>
      </div>
    </Teleport>
  </div>
</template>
