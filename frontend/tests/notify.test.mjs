import assert from 'node:assert/strict'
import test from 'node:test'
import { createNotify } from '../src/notify.ts'

test('a notice clears after exactly 2 seconds', ({ mock }) => {
  mock.timers.enable({ apis: ['setTimeout'] })
  const notices = createNotify()
  notices.notify('terminal-connection', '终端连接失败')
  mock.timers.tick(1999)
  assert.equal(notices.current.value.message, '终端连接失败')
  mock.timers.tick(1)
  assert.equal(notices.current.value, null)
})

test('a repeated key keeps one notice and its original deadline', ({ mock }) => {
  mock.timers.enable({ apis: ['setTimeout'] })
  const notices = createNotify()
  notices.notify('same-key', '原始原因')
  const first = notices.current.value
  mock.timers.tick(1500)
  notices.notify('same-key', '原始原因')
  assert.equal(notices.current.value, first)
  notices.notify('same-key', '补充原因')
  assert.deepEqual(notices.current.value, { key: 'same-key', message: '补充原因' })
  mock.timers.tick(499)
  assert.equal(notices.current.value.message, '补充原因')
  mock.timers.tick(1)
  assert.equal(notices.current.value, null)
})

test('a burst of different keys leaves only the latest notice and never replays earlier ones', ({ mock }) => {
  mock.timers.enable({ apis: ['setTimeout'] })
  const notices = createNotify()
  notices.notify('first', '目录不存在')
  notices.notify('second', '无法启动 shell')
  notices.notify('latest', '终端连接失败')
  assert.deepEqual(notices.current.value, { key: 'latest', message: '终端连接失败' })
  mock.timers.tick(2000)
  assert.equal(notices.current.value, null)
  mock.timers.tick(4000)
  assert.equal(notices.current.value, null)
})

test('a replaced notice cannot clear a newer one at the previous deadline', ({ mock }) => {
  mock.timers.enable({ apis: ['setTimeout'] })
  const notices = createNotify()
  notices.notify('first', '项目目录不存在')
  mock.timers.tick(1500)
  notices.notify('second', '终端连接失败')
  mock.timers.tick(500)
  assert.equal(notices.current.value.key, 'second')
  mock.timers.tick(1499)
  assert.equal(notices.current.value.key, 'second')
  mock.timers.tick(1)
  assert.equal(notices.current.value, null)
})

test('dispose clears the scheduled notice and ignores late notifications', ({ mock }) => {
  mock.timers.enable({ apis: ['setTimeout'] })
  const cancelTimer = mock.method(globalThis, 'clearTimeout')
  const notices = createNotify()
  notices.notify('terminal-connection', '终端连接失败')
  notices.dispose()
  assert.equal(notices.current.value, null)
  assert.equal(cancelTimer.mock.calls.filter(call => call.arguments[0] !== undefined).length, 1)
  notices.notify('late', '迟到的连接结果')
  assert.equal(notices.current.value, null)
  mock.timers.tick(2000)
  assert.equal(notices.current.value, null)
})
