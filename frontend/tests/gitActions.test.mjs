import assert from 'node:assert/strict'
import test from 'node:test'
import { effectScope, ref } from 'vue'
import { clampMenuPosition, resolveWorktreeSelection, worktreeFiles } from '../src/gitChangesState.ts'
import { useGitFileActions } from '../src/useGitFileActions.ts'

const change = (path, code = '??', origPath = null) => ({ path, code, origPath })

test('变更在分组间移动时重新选择对应行，保留其他选中项', () => {
  const [index, working] = worktreeFiles([change('notes', 'MM')], [change('notes', 'MM')])
  const both = [index, working]
  assert.equal(resolveWorktreeSelection(both, working, { action: 'stage', file: working }), index)
  assert.equal(resolveWorktreeSelection(both, index, { action: 'unstage', file: index }), working)
  assert.equal(resolveWorktreeSelection(both, index, { action: 'discard', file: working }), index)
  assert.equal(resolveWorktreeSelection([index], working, { action: 'discard', file: working }), index)
})

test('撤销后清除消失的选择，取消暂存重命名后可选中原路径', () => {
  const [rename] = worktreeFiles([change('new', 'R.', 'old')], [])
  const [deleted] = worktreeFiles([], [change('old', '.D')])
  assert.equal(resolveWorktreeSelection([deleted], rename, { action: 'unstage', file: rename }), deleted)
  assert.equal(resolveWorktreeSelection([], deleted, { action: 'discard', file: deleted }), undefined)
})

test('菜单位置限制在窗口边界内', () => {
  assert.deepEqual(clampMenuPosition(20, 30, 150, 90, 500, 500), { x: 20, y: 30 })
  assert.deepEqual(clampMenuPosition(499, 498, 150, 90, 500, 500), { x: 344, y: 404 })
  assert.deepEqual(clampMenuPosition(-8, 2, 150, 90, 120, 80), { x: 6, y: 6 })
})

test('发送同一个认证操作请求，刷新期间阻止重复提交', async t => {
  let reply
  let finishRefresh
  const refresh = t.mock.fn(() => new Promise(resolve => { finishRefresh = resolve }))
  const fetch = t.mock.method(globalThis, 'fetch', () => new Promise(resolve => { reply = resolve }))
  const scope = effectScope()
  t.after(() => scope.stop())
  const git = scope.run(() => useGitFileActions({ path: () => '/repo with spaces', token: () => 'token', refresh }))
  const mutation = { action: 'unstage', file: change('nested/new file', 'RM', 'old file') }
  const pending = git.run(mutation)
  await git.run(mutation)
  const [[url, options]] = fetch.mock.calls.map(call => call.arguments)
  assert.equal(fetch.mock.callCount(), 1)
  assert.equal(new URL(url, 'http://localhost').searchParams.get('path'), '/repo with spaces')
  assert.equal(options.headers.Authorization, 'Bearer token')
  assert.equal(options.method, 'POST')
  assert.deepEqual(JSON.parse(options.body), {
    action: 'unstage', file: 'nested/new file', code: 'RM', origPath: 'old file',
  })
  reply(new Response('{"ok":true}'))
  await Promise.resolve()
  assert.equal(git.busy.value, true)
  assert.deepEqual(refresh.mock.calls[0].arguments, ['/repo with spaces', mutation])
  finishRefresh()
  await pending
  assert.equal(git.busy.value, false)
  assert.deepEqual(git.feedback.value, { path: mutation.file.path, message: '取消暂存成功', error: false })
})

test('服务器拒绝失效操作时显示错误并刷新；切换项目清除反馈', async t => {
  const path = ref('/one')
  const refresh = t.mock.fn(async () => {})
  t.mock.method(globalThis, 'fetch', async () => new Response('{"error":"状态已变化"}', { status: 409 }))
  const scope = effectScope()
  t.after(() => scope.stop())
  const git = scope.run(() => useGitFileActions({ path: () => path.value, token: () => 'token', refresh }))
  await git.run({ action: 'discard', file: change('file') })
  assert.equal(git.feedback.value?.message, '撤销更改失败：状态已变化')
  assert.deepEqual(refresh.mock.calls[0].arguments, ['/one'])
  path.value = '/two'
  assert.equal(git.feedback.value, null)
  assert.equal(git.busy.value, false)
})

test('401 调用重新鉴权回调，操作反馈在 6 秒后自动清理', async t => {
  const onUnauthorized = t.mock.fn()
  const refresh = t.mock.fn(async () => {})
  t.mock.timers.enable({ apis: ['setTimeout'] })
  t.mock.method(globalThis, 'fetch', async () => new Response('{"error":"令牌无效"}', { status: 401 }))
  const scope = effectScope()
  t.after(() => scope.stop())
  const git = scope.run(() => useGitFileActions({
    path: () => '/repo',
    token: () => 'stale',
    refresh,
    onUnauthorized,
  }))
  await git.run({ action: 'stage', file: change('file') })
  assert.equal(onUnauthorized.mock.callCount(), 1)
  assert.equal(git.feedback.value?.error, true)
  t.mock.timers.tick(6000)
  assert.equal(git.feedback.value, null)
})
