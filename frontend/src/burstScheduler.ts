export type BurstScheduler = {
  schedule(task: () => void): void
  flush(): void
  cancel(): void
}

type TimerHandle = ReturnType<typeof setTimeout>

export function createBurstScheduler(
  delayMs: number,
  scheduleTimer: (task: () => void, delay: number) => TimerHandle = setTimeout,
  cancelTimer: (handle: TimerHandle) => void = clearTimeout,
): BurstScheduler {
  let timer: TimerHandle | undefined
  let pending: (() => void) | undefined

  const clear = () => {
    if (timer === undefined) return
    cancelTimer(timer)
    timer = undefined
  }

  const run = () => {
    clear()
    const task = pending
    pending = undefined
    task?.()
  }

  return {
    schedule(task) {
      pending = task
      clear()
      timer = scheduleTimer(run, delayMs)
    },
    flush: run,
    cancel() {
      clear()
      pending = undefined
    },
  }
}
