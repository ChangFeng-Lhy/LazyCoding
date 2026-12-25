<script setup lang="ts">
import { computed } from 'vue'
import { fileIconUrl, folderIconUrl } from '../fileIcons'

const props = defineProps<{
  path?: string
  folder?: string
  expanded?: boolean
  size?: number
}>()

const source = computed(() =>
  props.folder !== undefined
    ? folderIconUrl(props.folder, !!props.expanded)
    : fileIconUrl(props.path ?? ''),
)
const dimension = computed(() => props.size ?? 16)
</script>

<template>
  <img
    class="file-type-icon"
    :src="source"
    :width="dimension"
    :height="dimension"
    alt=""
    aria-hidden="true"
    draggable="false"
  />
</template>

<style scoped>
.file-type-icon {
  flex: none;
  display: block;
  object-fit: contain;
  user-select: none;
}
</style>
