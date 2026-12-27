<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { loadMonaco, languageForPath } from '../monacoLoader'
import { TERMINAL_FONT_FAMILY } from '../terminalFont'

type Monaco = Awaited<ReturnType<typeof loadMonaco>>
type DiffEditor = ReturnType<Monaco['editor']['createDiffEditor']>
type TextModel = ReturnType<Monaco['editor']['createModel']>

const props = defineProps<{
  path: string
  oldPath?: string
  oldLabel: string
  newLabel: string
  oldText: string
  newText: string
  binary: boolean
  oldSize?: number | null
  newSize?: number | null
  oldMissing?: boolean
  newMissing?: boolean
  empty?: boolean
  tooLarge?: boolean
  unreadableEncoding?: boolean
}>()
const emit = defineEmits<{ (e: 'mounted'): void }>()

const host = ref<HTMLDivElement | null>(null)
const failure = ref('')
const ready = ref(false)
let monaco: Monaco | null = null
let editor: DiffEditor | null = null
let oldModel: TextModel | null = null
let newModel: TextModel | null = null
let observer: ResizeObserver | null = null
let disposed = false

const DARK_THEME = 'myserver-diff-dark'

function defineTheme(m: Monaco) {
  m.editor.defineTheme(DARK_THEME, {
    base: 'vs-dark',
    inherit: true,
    rules: [
      { token: 'comment', foreground: '6f7c80', fontStyle: 'italic' },
      { token: 'keyword', foreground: 'e2ad4f' },
      { token: 'string', foreground: '78c69a' },
      { token: 'number', foreground: 'dc8175' },
      { token: 'type', foreground: '7fb3d5' },
      { token: 'function', foreground: 'd7c27b' },
    ],
    colors: {
      'editor.background': '#13191d',
      'editor.foreground': '#e4e9e7',
      'editorLineNumber.foreground': '#5c6a6e',
      'editorLineNumber.activeForeground': '#a8b3b1',
      'editorGutter.background': '#13191d',
      'editor.selectionBackground': '#40505a66',
      'editor.inactiveSelectionBackground': '#40505a33',
      'editor.lineHighlightBackground': '#1e262b',
      'editorCursor.foreground': '#e2ad4f',
      'diffEditor.insertedTextBackground': '#78c69a22',
      'diffEditor.removedTextBackground': '#dc817522',
      'diffEditor.insertedLineBackground': '#23412f',
      'diffEditor.removedLineBackground': '#442725',
      'diffEditorGutter.insertedLineBackground': '#2b4d37',
      'diffEditorGutter.removedLineBackground': '#552d2b',
      'diffEditor.unchangedRegionBackground': '#1a2226',
      'scrollbarSlider.background': '#45515866',
      'scrollbarSlider.hoverBackground': '#59676d88',
      'scrollbarSlider.activeBackground': '#6d7c8388',
      'editorOverviewRuler.border': '#00000000',
    },
  })
}

function editorOptions(sideBySide: boolean) {
  return {
    theme: DARK_THEME,
    readOnly: true,
    originalEditable: false,
    renderSideBySide: sideBySide,
    useInlineViewWhenSpaceIsLimited: true,
    renderSideBySideInlineBreakpoint: 760,
    automaticLayout: false,
    renderOverviewRuler: false,
    renderIndicators: true,
    renderMarginRevertIcon: false,
    diffWordWrap: 'off' as const,
    minimap: { enabled: false },
    fontFamily: TERMINAL_FONT_FAMILY,
    fontSize: 12,
    lineHeight: 19,
    scrollBeyondLastLine: false,
    smoothScrolling: true,
    folding: false,
    lineNumbersMinChars: 3,
    glyphMargin: false,
    scrollbar: {
      verticalScrollbarSize: 9,
      horizontalScrollbarSize: 9,
      useShadows: false,
    },
    diffAlgorithm: 'advanced' as const,
    renderWhitespace: 'selection' as const,
    padding: { top: 8, bottom: 12 },
    fixedOverflowWidgets: true,
  }
}

function disposeModels() {
  oldModel?.dispose()
  newModel?.dispose()
  oldModel = null
  newModel = null
}

function showPlaceholder() {
  disposeModels()
  editor?.setModel(null)
}

function updateModels() {
  if (!editor || !monaco || disposed) return
  if (props.binary || props.tooLarge || props.empty) {
    showPlaceholder()
    return
  }
  const language = languageForPath(props.path)
  const oldUri = monaco.Uri.parse(`inmemory://diff/${encodeURIComponent(props.oldPath || props.path)}?old`)
  const newUri = monaco.Uri.parse(`inmemory://diff/${encodeURIComponent(props.path)}?new`)
  disposeModels()
  oldModel = monaco.editor.createModel(props.oldText, language, oldUri)
  newModel = monaco.editor.createModel(props.newText, language, newUri)
  editor.setModel({ original: oldModel, modified: newModel })
}

function fit() {
  if (!editor || !host.value) return
  editor.layout({ width: host.value.clientWidth, height: host.value.clientHeight })
}

onMounted(async () => {
  try {
    monaco = await loadMonaco()
    if (disposed || !host.value) return
    defineTheme(monaco)
    const sideBySide = host.value.clientWidth >= 760
    editor = monaco.editor.createDiffEditor(host.value, editorOptions(sideBySide))
    ready.value = true
    updateModels()
    fit()
    editor.layout()
    observer = new ResizeObserver(() => fit())
    observer.observe(host.value)
    emit('mounted')
  } catch (error) {
    failure.value = `差异编辑器加载失败：${(error as Error).message}`
  }
})

watch(
  () => [props.path, props.oldPath, props.oldText, props.newText, props.binary, props.tooLarge, props.empty],
  () => {
    updateModels()
    fit()
  }
)

onBeforeUnmount(() => {
  disposed = true
  observer?.disconnect()
  observer = null
  disposeModels()
  editor?.dispose()
  editor = null
})
</script>

<template>
  <div class="diff-view">
    <div class="diff-labels">
      <span class="side-label old" :title="oldPath || path">{{ oldLabel }}<em v-if="oldPath && oldPath !== path"> · {{ oldPath }}</em></span>
      <span class="side-label new" :title="path">{{ newLabel }}<em> · {{ path }}</em></span>
    </div>
    <div v-if="failure" class="diff-state error">{{ failure }}</div>
    <div v-else-if="binary" class="diff-state">
      <span class="state-symbol">◈</span>
      <strong>无法作为文本比较</strong>
      <p>这是一个二进制文件，不做差异渲染。</p>
      <p class="meta">
        <span>原版本：{{ oldMissing ? '不存在' : oldSize != null ? `${oldSize} 字节` : '—' }}</span>
        <span>新版本：{{ newMissing ? '不存在' : newSize != null ? `${newSize} 字节` : '—' }}</span>
      </p>
    </div>
    <div v-else-if="tooLarge" class="diff-state">
      <span class="state-symbol">⚠</span>
      <strong>文件过大，无法比较</strong>
      <p>单侧内容超过 512 KiB，已跳过文本差异。</p>
    </div>
    <div v-else-if="empty" class="diff-state">
      <span class="state-symbol">≡</span>
      <strong>没有差异</strong>
      <p>该文件在此范围内没有可显示的文本变化。</p>
    </div>
    <div v-else-if="unreadableEncoding" class="diff-state">
      <span class="state-symbol">⚠</span>
      <strong>内容无法按 UTF-8 解码</strong>
      <p>为避免显示乱码，该文件以纯文本方式展示或跳过。</p>
    </div>
    <div v-show="!binary && !tooLarge && !empty && !failure && !unreadableEncoding" ref="host" class="diff-host" :class="{ ready }"></div>
  </div>
</template>
