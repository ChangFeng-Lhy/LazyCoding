<script setup lang="ts">
import { computed } from 'vue'
import {
  commitRefGlyph,
  readableRefTextColor,
  type ColoredCommitRef,
} from '../commitRefs'

const props = defineProps<{
  marker: ColoredCommitRef
}>()

const glyph = computed(() => commitRefGlyph(props.marker.kind))
const textColor = computed(() => readableRefTextColor(props.marker.color))
</script>

<template>
  <span
    class="commit-ref-capsule"
    :style="{ backgroundColor: marker.color, color: textColor }"
    :title="marker.name"
    :data-ref-kind="marker.kind"
  >
    <span class="commit-ref-glyph" aria-hidden="true">{{ glyph }}</span>
    <span class="commit-ref-name">{{ marker.name }}</span>
  </span>
</template>
