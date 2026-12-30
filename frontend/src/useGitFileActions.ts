import { computed, onScopeDispose, ref, watch } from 'vue'
import {
  gitActionLabels,
  gitBatchActionLabels,
  gitBatchSuccessMessage,
  type GitFileBatchMutation,
  type GitFileMutation,
  type WorktreeMutation,
} from './gitChangesState.ts'

export type GitActionFeedback = { path?: string; message: string; error: boolean }

type GitActionOptions = {
  path: () => string | undefined
  token: () => string
  refresh: (path: string, mutation?: WorktreeMutation) => Promise<void>
  onUnauthorized?: () => void
}

export function useGitFileActions(options: GitActionOptions) {
  const pending = ref<{ path: string; token: string; refreshing: boolean } | null>(null)
  const busy = computed(() => pending.value !== null)
  const busyPath = computed(() => (
    pending.value && !pending.value.refreshing && pending.value.token === options.token()
      ? pending.value.path
      : undefined
  ))
  const feedback = ref<GitActionFeedback | null>(null)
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

  function showFeedback(value: GitActionFeedback) {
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
    pending.value = { path, token, refreshing: false }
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
      if (!disposed && options.token() === token && pending.value) {
        pending.value = { ...pending.value, refreshing: true }
      }
      if (!disposed && options.token() === token) {
        try {
          await options.refresh(path)
        } catch {
          // 操作失败反馈已经显示；刷新失败时保留反馈，等待下一次常规刷新。
        }
      }
    } finally {
      pending.value = null
    }
  }

  async function runBatch(mutation: GitFileBatchMutation) {
    const path = options.path()
    const token = options.token()
    if (busy.value || !path || !token || !mutation.files.length) return
    const { action, files } = mutation
    const label = gitBatchActionLabels[action]
    const stillVisible = () => !disposed && options.token() === token && options.path() === path
    pending.value = { path, token, refreshing: false }
    clearFeedback()

    try {
      const response = await fetch(`/api/git/actions?${new URLSearchParams({ path })}`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({
          action,
          files: files.map(file => ({
            file: file.path,
            code: file.code,
            origPath: file.origPath,
          })),
        }),
      })
      if (response.status === 401 && stillVisible()) options.onUnauthorized?.()
      if (!response.ok) {
        const body = await response.json().catch(() => null) as {
          error?: string
          applied?: number
          failedPath?: string
        } | null
        let detail = body?.error ?? `HTTP ${response.status}`
        if (typeof body?.applied === 'number' && body.applied > 0) {
          detail += `；已完成 ${body.applied} 个，失败文件：${body.failedPath ?? '未知'}`
        }
        throw new Error(detail)
      }
      if (!disposed && options.token() === token) await options.refresh(path, mutation)
      if (stillVisible()) showFeedback({
        message: gitBatchSuccessMessage(action, files.length),
        error: false,
      })
    } catch (error) {
      if (stillVisible()) {
        showFeedback({
          message: `${label}失败：${(error as Error).message}`,
          error: true,
        })
      }
      if (!disposed && options.token() === token && pending.value) {
        pending.value = { ...pending.value, refreshing: true }
      }
      if (!disposed && options.token() === token) {
        try {
          await options.refresh(path)
        } catch {
          // 操作失败反馈已经显示；刷新失败时保留反馈，等待下一次常规刷新。
        }
      }
    } finally {
      pending.value = null
    }
  }

  return { busy, busyPath, feedback, run, runBatch }
}
