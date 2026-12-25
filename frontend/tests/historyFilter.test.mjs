import test from 'node:test'
import assert from 'node:assert/strict'
import {
  DEFAULT_HISTORY_FILTER,
  availableRefNames,
  historyFilterLabel,
  historyQueryParams,
  normalizeGitRefs,
  normalizeHistoryFilter,
  parseHistoryFilters,
  pruneHistoryFilter,
  shortRefName,
} from '../src/historyFilter.ts'

const refs = normalizeGitRefs({
  local: [
    { name: 'main', fullName: 'refs/heads/main', current: true },
    { name: 'feature', fullName: 'refs/heads/feature' },
  ],
  remote: [
    { name: 'origin/main', fullName: 'refs/remotes/origin/main' },
  ],
  tags: [
    { name: 'v1.0', fullName: 'refs/tags/v1.0' },
  ],
})

test('normalizeHistoryFilter keeps valid modes and dedupes custom refs', () => {
  assert.deepEqual(normalizeHistoryFilter(null), { ...DEFAULT_HISTORY_FILTER, refs: [] })
  assert.deepEqual(normalizeHistoryFilter({
    mode: 'custom',
    refs: ['refs/heads/main', 'refs/heads/main', 42, ''],
    firstParent: true,
  }), {
    mode: 'custom',
    refs: ['refs/heads/main'],
    firstParent: true,
  })
  assert.deepEqual(normalizeHistoryFilter({ mode: 'all', refs: ['refs/heads/main'] }), {
    mode: 'all',
    refs: [],
    firstParent: false,
  })
  assert.equal(normalizeHistoryFilter({ mode: 'bogus' }).mode, 'current')
})

test('parseHistoryFilters tolerates corrupt storage and normalizes each repo', () => {
  assert.deepEqual(parseHistoryFilters(null), {})
  assert.deepEqual(parseHistoryFilters('{bad'), {})
  assert.deepEqual(parseHistoryFilters('[]'), {})
  const parsed = parseHistoryFilters(JSON.stringify({
    '/repo': { mode: 'custom', refs: ['refs/heads/main', 'refs/heads/main'], firstParent: true },
    '/other': { mode: 'all' },
  }))
  assert.deepEqual(parsed['/repo'], {
    mode: 'custom',
    refs: ['refs/heads/main'],
    firstParent: true,
  })
  assert.deepEqual(parsed['/other'], { mode: 'all', refs: [], firstParent: false })
})

test('normalizeGitRefs assigns kinds and drops malformed entries', () => {
  assert.deepEqual(refs.local.map(ref => ref.fullName), ['refs/heads/main', 'refs/heads/feature'])
  assert.equal(refs.local[0].kind, 'branch')
  assert.equal(refs.local[0].current, true)
  assert.equal(refs.remote[0].kind, 'remote')
  assert.equal(refs.tags[0].kind, 'tag')
  assert.deepEqual(normalizeGitRefs({ local: [{ name: 'x' }, null, { name: 'y', fullName: 'refs/heads/y' }] }).local.map(ref => ref.name), ['y'])
  assert.deepEqual(normalizeGitRefs(undefined), { local: [], remote: [], tags: [] })
})

test('pruneHistoryFilter removes deleted refs only in custom mode', () => {
  const available = availableRefNames(refs)
  assert.ok(available.has('refs/heads/main'))
  assert.ok(available.has('refs/tags/v1.0'))

  assert.deepEqual(pruneHistoryFilter({ mode: 'current', refs: ['refs/heads/gone'], firstParent: false }, refs), {
    mode: 'current',
    refs: ['refs/heads/gone'],
    firstParent: false,
  })
  assert.deepEqual(pruneHistoryFilter({
    mode: 'custom',
    refs: ['refs/heads/main', 'refs/heads/gone', 'refs/tags/v1.0'],
    firstParent: true,
  }, refs), {
    mode: 'custom',
    refs: ['refs/heads/main', 'refs/tags/v1.0'],
    firstParent: true,
  })
})

test('historyQueryParams maps modes to backend scopes and repeats ref params', () => {
  const current = historyQueryParams({ mode: 'current', refs: [], firstParent: false }, 0, 50)
  assert.equal(current.get('scope'), 'current')
  assert.equal(current.get('skip'), '0')
  assert.equal(current.get('limit'), '50')
  assert.equal(current.has('ref'), false)
  assert.equal(current.has('firstParent'), false)

  const all = historyQueryParams({ mode: 'all', refs: ['ignored'], firstParent: true }, 50, 50)
  assert.equal(all.get('scope'), 'branches')
  assert.equal(all.has('ref'), false)
  assert.equal(all.get('firstParent'), '1')

  const custom = historyQueryParams({
    mode: 'custom',
    refs: ['refs/heads/main', 'refs/remotes/origin/main'],
    firstParent: false,
  }, 0, 50)
  assert.equal(custom.get('scope'), 'custom')
  assert.deepEqual(custom.getAll('ref'), ['refs/heads/main', 'refs/remotes/origin/main'])
})

test('historyFilterLabel and shortRefName produce compact labels', () => {
  assert.equal(historyFilterLabel({ mode: 'current', refs: [], firstParent: false }, refs), '当前分支')
  assert.equal(historyFilterLabel({ mode: 'all', refs: [], firstParent: false }, refs), '全部分支')
  assert.equal(historyFilterLabel({ mode: 'custom', refs: [], firstParent: false }, refs), '未选择')
  assert.equal(historyFilterLabel({
    mode: 'custom', refs: ['refs/heads/feature'], firstParent: false,
  }, refs), 'feature')
  assert.equal(historyFilterLabel({
    mode: 'custom', refs: ['refs/heads/main', 'refs/tags/v1.0'], firstParent: false,
  }, refs), '已选 2')
  assert.equal(historyFilterLabel({
    mode: 'custom', refs: ['refs/heads/gone'], firstParent: false,
  }, refs), 'gone')

  assert.equal(shortRefName('refs/heads/main'), 'main')
  assert.equal(shortRefName('refs/remotes/origin/main'), 'origin/main')
  assert.equal(shortRefName('refs/tags/v1.0'), 'v1.0')
  assert.equal(shortRefName('HEAD'), 'HEAD')
})
