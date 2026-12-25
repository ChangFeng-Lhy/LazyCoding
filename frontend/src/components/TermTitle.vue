<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  fitTerminalTitleToWidth,
  limitTerminalTitleDisplay,
} from '../terminalTitle'

const props = defineProps<{
  label: string
  maxGraphemes: number
}>()

const host = ref<HTMLElement | null>(null)
const measureHost = ref<HTMLElement | null>(null)
const displayLabel = ref(limitTerminalTitleDisplay(props.label, props.maxGraphemes))
let resizeObserver: ResizeObserver | undefined
let disposed = false

function updateDisplay() {
  if (disposed) return
  const hostElement = host.value
  const measureElement = measureHost.value
  if (!hostElement || !measureElement) return
  const availableWidth = hostElement.getBoundingClientRect().width
  if (availableWidth <= 0) {
    displayLabel.value = limitTerminalTitleDisplay(props.label, props.maxGraphemes)
    return
  }
  displayLabel.value = fitTerminalTitleToWidth(
    props.label,
    props.maxGraphemes,
    availableWidth,
    text => {
      measureElement.textContent = text
      return measureElement.getBoundingClientRect().width
    },
  )
}

watch(
  [() => props.label, () => props.maxGraphemes],
  async () => {
    displayLabel.value = limitTerminalTitleDisplay(props.label, props.maxGraphemes)
    await nextTick()
    updateDisplay()
  },
  { immediate: true },
)

onMounted(() => {
  updateDisplay()
  if (host.value) {
    resizeObserver = new ResizeObserver(updateDisplay)
    resizeObserver.observe(host.value)
  }
  document.fonts?.ready.then(updateDisplay)
})

onBeforeUnmount(() => {
  disposed = true
  resizeObserver?.disconnect()
  resizeObserver = undefined
})
</script>

<template>
  <strong ref="host" class="term-title" :title="label">
    <span ref="measureHost" class="term-title-measure" aria-hidden="true"></span>
    <span class="term-title-value" aria-hidden="true">{{ displayLabel }}</span>
  </strong>
</template>
