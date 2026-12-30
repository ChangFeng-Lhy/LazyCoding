<script setup lang="ts">
import { ref, watch } from 'vue'
import DiffViewer from './DiffViewer.vue'

export type DiffPayload = {
  path: string
  oldPath: string
  scope: string
  oldLabel: string
  newLabel: string
  oldText: string | null
  newText: string | null
  binary: boolean
  oldSize: number | null
  newSize: number | null
  oldMissing: boolean
  newMissing: boolean
  unreadableEncoding?: boolean
  hash?: string
  error?: string | null
  tooLarge?: boolean
}

const props = defineProps<{
  diff: DiffPayload | null
  loading: boolean
  error: string
  title?: string
  subtitle?: string
  path?: string
  backLabel?: string
}>()

const emit = defineEmits<{ (e: 'back'): void; (e: 'retry'): void }>()

const backButton = ref<HTMLButtonElement | null>(null)
const swiping = ref(false)

defineExpose({
  focusPrimary() {
    if (!backButton.value || !backButton.value.getClientRects().length) return false
    backButton.value.focus({ preventScroll: true })
    return document.activeElement === backButton.value
  },
})

watch(
  () => props.diff,
  () => {
    swiping.value = true
    window.setTimeout(() => {
      swiping.value = false
    }, 180)
  },
)
</script>

<template>
  <section class="diff-pane" data-workspace-focus-region="terminal">
    <header class="diff-header">
      <button ref="backButton" class="diff-back" data-workspace-focus-key="diff:back" :title="backLabel || '返回终端'" :aria-label="backLabel || '返回终端'" @click="emit('back')">←</button>
      <div class="diff-titles">
        <strong :title="title || path || ''">{{ title || path || '差异' }}</strong>
        <span v-if="subtitle" :title="subtitle">{{ subtitle }}</span>
      </div>
      <span v-if="diff" class="diff-scope">{{ diff.scope === 'staged' ? '暂存的更改' : diff.scope === 'commit' ? '提交差异' : '工作区更改' }}</span>
    </header>

    <div v-if="loading" class="diff-state loading" role="status">
      <span class="sc-spinner"></span>
      <strong>正在加载差异…</strong>
    </div>
    <div v-else-if="error" class="diff-state error" role="alert">
      <span class="state-symbol">!</span>
      <strong>无法加载差异</strong>
      <p :title="error">{{ error }}</p>
      <button class="diff-retry" type="button" @click="emit('retry')">重试</button>
    </div>
    <div v-else-if="!diff" class="diff-state empty-state">
      <strong>选择一个文件查看差异</strong>
      <p>在左侧“源代码管理”中点击变更文件。</p>
    </div>
    <div v-else-if="diff.error" class="diff-state error">
      <span class="state-symbol">!</span>
      <strong>无法显示差异</strong>
      <p>{{ diff.error }}</p>
    </div>
    <DiffViewer
      v-else
      :class="{ swap: swiping }"
      :path="diff.path"
      :old-path="diff.oldPath"
      :old-label="diff.oldLabel || '原始版本'"
      :new-label="diff.newLabel || '工作区'"
      :old-text="diff.oldText ?? ''"
      :new-text="diff.newText ?? ''"
      :binary="diff.binary"
      :old-size="diff.oldSize"
      :new-size="diff.newSize"
      :old-missing="diff.oldMissing"
      :new-missing="diff.newMissing"
      :empty="!diff.binary && (diff.oldText ?? '') === (diff.newText ?? '')"
      :too-large="!!diff.tooLarge"
      :unreadable-encoding="!!diff.unreadableEncoding"
    />
  </section>
</template>
