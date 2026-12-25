import test from 'node:test'
import assert from 'node:assert/strict'
import {
  GRAPH_COLORS,
  SWIMLANE_HEIGHT,
  SWIMLANE_WIDTH,
  buildHistoryGraph,
  graphNodeIndex,
  renderGraphPlaceholder,
  renderHistoryGraph,
} from '../src/gitGraph.ts'

const commit = (hash, parents, refs = []) => ({
  hash,
  short: hash.slice(0, 7),
  subject: `commit ${hash}`,
  author: 'tester',
  email: 'tester@example.com',
  date: '2026-01-01T00:00:00Z',
  parents,
  refs,
})

test('linear history keeps one continuous swimlane', () => {
  const models = buildHistoryGraph([
    commit('c', ['b'], [{ kind: 'head', name: 'main' }]),
    commit('b', ['a']),
    commit('a', []),
  ])

  assert.equal(models.length, 3)
  assert.equal(models[0].kind, 'head')
  assert.deepEqual(models[0].inputSwimlanes, [])
  assert.deepEqual(models[0].outputSwimlanes.map(node => node.id), ['b'])
  assert.deepEqual(models[1].inputSwimlanes.map(node => node.id), ['b'])
  assert.deepEqual(models[1].outputSwimlanes.map(node => node.id), ['a'])
  assert.deepEqual(models[2].outputSwimlanes, [])
  assert.equal(models[0].outputSwimlanes[0].color, '#59A4F9')
  assert.equal(renderHistoryGraph(models[0]).width, SWIMLANE_WIDTH * 2)
})

test('merge commits retain both parents and allocate the next lane color', () => {
  const models = buildHistoryGraph([
    commit('m', ['a', 'b'], [{ kind: 'head', name: 'main' }]),
    commit('b', ['base'], [{ kind: 'branch', name: 'feature' }]),
    commit('a', ['base']),
    commit('base', []),
  ])

  assert.deepEqual(models[0].outputSwimlanes.map(node => node.id), ['a', 'b'])
  assert.equal(models[0].outputSwimlanes[0].color, '#59A4F9')
  assert.equal(models[0].outputSwimlanes[1].color, GRAPH_COLORS[0])
  const rendered = renderHistoryGraph(models[0])
  assert.equal(rendered.width, SWIMLANE_WIDTH * 3)
  assert.equal(rendered.height, SWIMLANE_HEIGHT)
  assert.equal(rendered.circles.length, 2)
  assert.equal(rendered.circles[0].kind, 'head-outer')
  assert.ok(rendered.paths.some(path => path.d.includes(' A 11 11 ')))
})

test('converged lanes collapse instead of leaving ghost columns', () => {
  const models = buildHistoryGraph([
    commit('m', ['a', 'b'], [{ kind: 'head', name: 'main' }]),
    commit('b', ['base']),
    commit('a', ['base']),
    commit('base', []),
  ])

  const base = models.find(model => model.commit.hash === 'base')
  assert.ok(base)
  assert.deepEqual(base.outputSwimlanes, [])
  assert.ok(base.inputSwimlanes.length <= 2)
})

test('placeholder keeps the parent commit lane count and highlights the node lane', () => {
  const models = buildHistoryGraph([
    commit('m', ['a', 'b'], [{ kind: 'head', name: 'main' }]),
    commit('b', ['a']),
    commit('a', []),
  ])
  const placeholder = renderGraphPlaceholder(models[0].outputSwimlanes, graphNodeIndex(models[0]))
  assert.equal(placeholder.width, SWIMLANE_WIDTH * 3)
  assert.equal(placeholder.paths.length, 2)
  assert.equal(placeholder.paths[0].strokeWidth, 3)
  assert.equal(placeholder.paths[1].strokeWidth, 1)
})

test('first-parent graph hides side-branch lanes but keeps merge markers', () => {
  const models = buildHistoryGraph([
    commit('m', ['a', 'b'], [{ kind: 'head', name: 'main' }]),
    commit('a', ['base']),
    commit('base', []),
  ], { firstParent: true })

  assert.equal(models.length, 3)
  assert.deepEqual(models[0].graphParents, ['a'])
  assert.equal(models[0].hiddenParentCount, 1)
  assert.deepEqual(models[0].outputSwimlanes.map(node => node.id), ['a'])
  assert.equal(models[0].hiddenParentCount, models[0].commit.parents.length - models[0].graphParents.length)

  const rendered = renderHistoryGraph(models[0])
  assert.equal(rendered.width, SWIMLANE_WIDTH * 2)
  assert.equal(rendered.circles.length, 3)
  assert.equal(rendered.circles[0].kind, 'head-outer')
  assert.equal(rendered.circles[2].kind, 'hidden-parent')
  assert.ok(!rendered.paths.some(path => path.d.includes('b')))
  assert.equal(models[1].hiddenParentCount, 0)

  // 第二父提交即便出现在列表中，也不与前一个 merge 产生连通路径。
  const withSideBranch = buildHistoryGraph([
    commit('m', ['a', 'b'], [{ kind: 'head', name: 'main' }]),
    commit('b', ['base']),
  ], { firstParent: true })
  assert.deepEqual(withSideBranch[0].outputSwimlanes.map(node => node.id), ['a'])
  assert.equal(withSideBranch[1].inputSwimlanes.some(node => node.id === 'b'), false)
})
