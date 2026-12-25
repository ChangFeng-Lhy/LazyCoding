import test from 'node:test'
import assert from 'node:assert/strict'
import { createBurstScheduler } from '../src/burstScheduler.ts'

function fakeTimers() {
  let nextHandle = 0
  const tasks = new Map()
  return {
    tasks,
    schedule(task) {
      const handle = ++nextHandle
      tasks.set(handle, task)
      return handle
    },
    cancel(handle) {
      tasks.delete(handle)
    },
    fireAll() {
      const pending = [...tasks.values()]
      tasks.clear()
      for (const task of pending) task()
    },
  }
}

test('a burst of resize notifications runs only the latest fit', () => {
  const timers = fakeTimers()
  const calls = []
  const scheduler = createBurstScheduler(25, timers.schedule, timers.cancel)

  scheduler.schedule(() => calls.push('first'))
  scheduler.schedule(() => calls.push('second'))
  scheduler.schedule(() => calls.push('latest'))
  assert.equal(timers.tasks.size, 1)
  timers.fireAll()

  assert.deepEqual(calls, ['latest'])
})

test('flush applies a pending fit immediately and cancel drops it', () => {
  const timers = fakeTimers()
  const calls = []
  const scheduler = createBurstScheduler(1000, timers.schedule, timers.cancel)

  scheduler.schedule(() => calls.push('flush'))
  scheduler.flush()
  scheduler.flush()
  assert.deepEqual(calls, ['flush'])
  assert.equal(timers.tasks.size, 0)

  scheduler.schedule(() => calls.push('cancel'))
  scheduler.cancel()
  scheduler.flush()
  assert.deepEqual(calls, ['flush'])
})
