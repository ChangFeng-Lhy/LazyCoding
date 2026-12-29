import { shallowReadonly, shallowRef } from 'vue'

type Notice = { key: string; message: string }

export function createNotify() {
  const current = shallowRef<Notice | null>(null)
  let timer: ReturnType<typeof setTimeout> | undefined
  let disposed = false

  function dispose() {
    disposed = true
    clearTimeout(timer)
    timer = undefined
    current.value = null
  }

  function notify(key: string, message: string) {
    if (disposed) return
    if (current.value?.key === key) {
      if (current.value.message !== message) current.value = { key, message }
      return
    }

    clearTimeout(timer)
    const expiration = setTimeout(() => {
      if (timer !== expiration) return
      timer = undefined
      current.value = null
    }, 2_000)
    timer = expiration
    current.value = { key, message }
  }

  return { current: shallowReadonly(current), notify, dispose }
}
