import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import {
  nextStagedGroupExpanded,
  resolveStagedGroupDisplay,
} from '../src/gitChangesState.ts'

test('空暂存组整组隐藏，不产生伪展开或空状态文案', () => {
  assert.deepEqual(resolveStagedGroupDisplay(0, true), {
    visible: false,
    expanded: false,
    rowsVisible: false,
    showEmptyMessage: false,
  })
  assert.deepEqual(resolveStagedGroupDisplay(0, false), {
    visible: false,
    expanded: false,
    rowsVisible: false,
    showEmptyMessage: false,
  })
})

test('出现暂存文件后本轮组与文件行完整恢复', () => {
  assert.deepEqual(resolveStagedGroupDisplay(3, true), {
    visible: true,
    expanded: true,
    rowsVisible: true,
    showEmptyMessage: false,
  })
  assert.deepEqual(resolveStagedGroupDisplay(3, false), {
    visible: true,
    expanded: false,
    rowsVisible: false,
    showEmptyMessage: false,
  })
})

test('空组消失后重新出现自动展开，非空刷新保留用户折叠偏好', () => {
  assert.equal(nextStagedGroupExpanded(0, 2, false), true)
  assert.equal(nextStagedGroupExpanded(2, 3, false), false)
  assert.equal(nextStagedGroupExpanded(2, 3, true), true)
  assert.equal(nextStagedGroupExpanded(2, 0, false), false)
})

test('GitChanges 模板旧实现中会失败的回归断言', () => {
  const source = readFileSync(new URL('../src/components/GitChanges.vue', import.meta.url), 'utf8')
  assert.doesNotMatch(source, /没有暂存的更改/)
  assert.match(source, /v-if="stagedGroup\.visible"/)
  assert.match(source, /v-if="stagedGroup\.rowsVisible"/)
  assert.match(source, /没有工作区更改/)
})
