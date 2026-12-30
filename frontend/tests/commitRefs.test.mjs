import test from 'node:test'
import assert from 'node:assert/strict'
import {
  HEAD_REF_COLOR,
  REMOTE_REF_COLOR,
  TAG_REF_COLOR,
  commitRefGlyph,
  compareCommitRefs,
  explicitCommitRefColor,
  readableRefTextColor,
} from '../src/commitRefs.ts'

test('commit ref markers keep semantic colors and ordering for the graph and hover card', () => {
  assert.equal(explicitCommitRefColor({ kind: 'head', name: 'main' }), HEAD_REF_COLOR)
  assert.equal(explicitCommitRefColor({ kind: 'remote', name: 'origin/main' }), REMOTE_REF_COLOR)
  assert.equal(explicitCommitRefColor({ kind: 'tag', name: 'v1.0' }), TAG_REF_COLOR)
  assert.equal(explicitCommitRefColor({ kind: 'branch', name: 'feature' }), undefined)

  const refs = [
    { kind: 'branch', name: 'zeta', color: '#FFB000' },
    { kind: 'tag', name: 'v1.0', color: TAG_REF_COLOR },
    { kind: 'remote', name: 'origin/main', color: REMOTE_REF_COLOR },
    { kind: 'head', name: 'main', color: HEAD_REF_COLOR },
    { kind: 'branch', name: 'alpha', color: '#DC267F' },
  ].sort(compareCommitRefs)

  assert.deepEqual(refs.map(ref => `${ref.kind}:${ref.name}`), [
    'head:main',
    'remote:origin/main',
    'tag:v1.0',
    'branch:alpha',
    'branch:zeta',
  ])
})

test('commit ref capsules choose a readable glyph and foreground color', () => {
  assert.equal(commitRefGlyph('head'), '⎇')
  assert.equal(commitRefGlyph('branch'), '⎇')
  assert.equal(commitRefGlyph('remote'), '⌁')
  assert.equal(commitRefGlyph('tag'), '⚑')
  assert.equal(readableRefTextColor('#f6f2df'), '#171b1d')
  assert.equal(readableRefTextColor('#59A4F9'), '#fff')
  assert.equal(readableRefTextColor('not-a-color'), '#fff')
})
