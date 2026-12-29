import test from 'node:test'
import assert from 'node:assert/strict'
import { insertionIndexAtX } from '../src/projectTabOrder.ts'
import { moveItemToInsertion } from '../src/termOrder.ts'

test('pointer position chooses the horizontal insertion point at tab midpoints', () => {
  const rects = [
    { left: 0, width: 100 },
    { left: 103, width: 100 },
    { left: 206, width: 100 },
  ]
  assert.equal(insertionIndexAtX(rects, 10), 0)
  assert.equal(insertionIndexAtX(rects, 49), 0)
  assert.equal(insertionIndexAtX(rects, 51), 1)
  assert.equal(insertionIndexAtX(rects, 152), 1)
  assert.equal(insertionIndexAtX(rects, 154), 2)
  assert.equal(insertionIndexAtX(rects, 255), 2)
  assert.equal(insertionIndexAtX(rects, 257), 3)
  assert.equal(insertionIndexAtX(rects, 999), 3)
})

test('horizontal insertion reorders project tabs without changing their identity', () => {
  const projects = ['a', 'b', 'c']
  const rects = [
    { left: 0, width: 100 },
    { left: 103, width: 100 },
    { left: 206, width: 100 },
  ]
  const insertion = insertionIndexAtX(rects, 260)
  assert.deepEqual(moveItemToInsertion(projects, 0, insertion), ['b', 'c', 'a'])
})
