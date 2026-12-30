import { computed, onScopeDispose, ref, watch } from 'vue'
import { gitActionLabels, type GitFileMutation } from './gitChangesState.ts'

type GitActionOptions = {
  path: () => string | undefined
  token: () => string
  refresh: (path: string, mutation?: GitFileMutation) => Promise<void>
  onUnauthorized?: () => void
}

export function useGitFileActions(options: GitActionOptions) {
  const pending = ref<{ path: string; token: string } | null>(null)
  const busy = computed(() => pending.value !== null)
  const busyPath = computed(() => pending.value?.token === options.token() ? pending.value?.path : undefined)
  const feedback = ref<{ path: string; message: string; error: boolean } | null>(null)
  let disposed = false
  let feedbackTimer: ReturnType<typeof setTimeout> | undefined

  function clearFeedbackTimer() {
    if (feedbackTimer === undefined) return
    clearTimeout(feedbackTimer)
    feedbackTimer = undefined
  }

  function clearFeedback() {
    clearFeedbackTimer()
    feedback.value = null
  }

  function showFeedback(value: { path: string; message: string; error: boolean }) {
    clearFeedbackTimer()
    feedback.value = value
    feedbackTimer = setTimeout(() => {
      feedbackTimer = undefined
      feedback.value = null
    }, 6000)
  }

  onScopeDispose(() => {
    disposed = true
    clearFeedbackTimer()
  })
  watch([options.path, options.token], clearFeedback, { flush: 'sync' })

  async function run(mutation: GitFileMutation) {
    const path = options.path()
    const token = options.token()
    if (busy.value || !path || !token) return
    const { action, file } = mutation
    const label = gitActionLabels[action]
    const stillVisible = () => !disposed && options.token() === token && options.path() === path
    pending.value = { path, token }
    clearFeedback()

    try {
      const response = await fetch(`/api/git/action?${new URLSearchParams({ path })}`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({ action, file: file.path, code: file.code, origPath: file.origPath }),
      })
      if (response.status === 401 && stillVisible()) options.onUnauthorized?.()
      if (!response.ok) {
        const body = await response.json().catch(() => null) as { error?: string } | null
        throw new Error(body?.error ?? `HTTP ${response.status}`)
      }
      if (!disposed && options.token() === token) await options.refresh(path, mutation)
      if (stillVisible()) showFeedback({ path: file.path, message: `${label}成功`, error: false })
    } catch (error) {
      if (stillVisible()) {
        showFeedback({
          path: file.path,
          message: `${label}失败：${(error as Error).message}`,
          error: true,
        })
      }
      if (!disposed && options.token() === token) await options.refresh(path)
    } finally {
      pending.value = null
    }
  }

  return { busy, busyPath, feedback, run }
}
