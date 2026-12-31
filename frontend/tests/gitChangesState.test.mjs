import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolveStagedGroupDisplay } from '../src/gitChangesState.ts'

test('空暂存组保留 0 标题但强制折叠且不产生空文案', () => {
  assert.deepEqual(resolveStagedGroupDisplay(0, true), {
    empty: true,
    expanded: false,
    rowsVisible: false,
    showEmptyMessage: false,
  })
  assert.deepEqual(resolveStagedGroupDisplay(0, false), {
    empty: true,
    expanded: false,
    rowsVisible: false,
    showEmptyMessage: false,
  })
})

test('出现暂存文件后按用户展开状态完整恢复文件行', () => {
  assert.deepEqual(resolveStagedGroupDisplay(3, true), {
    empty: false,
    expanded: true,
    rowsVisible: true,
    showEmptyMessage: false,
  })
  assert.deepEqual(resolveStagedGroupDisplay(3, false), {
    empty: false,
    expanded: false,
    rowsVisible: false,
    showEmptyMessage: false,
  })
})

test('空组标题保持折叠，展开操作只在有暂存文件时生效', () => {
  const source = readFileSync(new URL('../src/components/GitChanges.vue', import.meta.url), 'utf8')
  assert.match(source, /if \(stagedGroup\.value\.empty\) return/)
  assert.match(source, /:aria-expanded="stagedGroup\.expanded"/)
  assert.match(source, /:aria-disabled="stagedGroup\.empty \? 'true' : undefined"/)
})

test('GitChanges 模板旧实现中会失败的回归断言', () => {
  const source = readFileSync(new URL('../src/components/GitChanges.vue', import.meta.url), 'utf8')
  assert.doesNotMatch(source, /没有暂存的更改/)
  assert.doesNotMatch(source, /v-if="stagedGroup\.visible"/)
  assert.match(source, /v-if="stagedGroup\.rowsVisible"/)
  assert.match(source, /没有工作区更改/)
})

test('分组标题按可用动作提供暂存、取消暂存和丢弃入口', () => {
  const source = readFileSync(new URL('../src/components/GitChanges.vue', import.meta.url), 'utf8')
  assert.match(source, /v-if="staged\.length" class="sc-group-actions"/)
  assert.match(source, /v-if="changes\.length" class="sc-group-actions"/)
  assert.match(source, /data-group-action="unstage"/)
  assert.match(source, /data-group-action="stage"/)
  assert.match(source, /data-group-action="discard"/)
  assert.match(source, /:aria-disabled="!changesStageFiles\.length \|\| actionBusy"/)
  assert.match(source, /sc-discard-modal/)
})

test('文件行把打开文件与行内动作拆成独立按钮，并复用丢弃确认框', () => {
  const source = readFileSync(new URL('../src/components/GitChanges.vue', import.meta.url), 'utf8')
  assert.match(source, /class="sc-tree-main"/)
  assert.match(source, /class="sc-row-actions"/)
  assert.match(source, /data-row-action="action"/)
  assert.match(source, /inlineRowActions\(row\.file, 'staged'\)/)
  assert.match(source, /inlineRowActions\(row\.file, 'change'\)/)
  assert.match(source, /丢弃此文件的更改？/)
  assert.match(source, /mode: 'single'/)
  assert.match(source, /<div\s+v-for="row in stagedRows"/)
  assert.match(source, /<div\s+v-for="row in changesRows"/)
})
