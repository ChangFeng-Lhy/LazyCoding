import test from 'node:test'
import assert from 'node:assert/strict'
import { insertionIndexAtY, moveItemToInsertion } from '../src/termOrder.ts'

const keys = items => items.map(item => item.key)
const items = ['a', 'b', 'c', 'd'].map(key => ({ key }))

test('moving down inserts after the target and uses the post-removal index', () => {
  assert.deepEqual(keys(moveItemToInsertion(items, 0, 3)), ['b', 'c', 'a', 'd'])
  assert.deepEqual(keys(moveItemToInsertion(items, 1, 4)), ['a', 'c', 'd', 'b'])
})

test('moving up inserts before the target', () => {
  assert.deepEqual(keys(moveItemToInsertion(items, 3, 0)), ['d', 'a', 'b', 'c'])
  assert.deepEqual(keys(moveItemToInsertion(items, 2, 1)), ['a', 'c', 'b', 'd'])
})

test('insertion points that only reproduce the current order are no-ops', () => {
  assert.deepEqual(keys(moveItemToInsertion(items, 1, 1)), ['a', 'b', 'c', 'd'])
  assert.deepEqual(keys(moveItemToInsertion(items, 1, 2)), ['a', 'b', 'c', 'd'])
  assert.deepEqual(keys(moveItemToInsertion(items, 0, 0)), ['a', 'b', 'c', 'd'])
})

test('out of range sources are ignored and insertion points clamp to the list', () => {
  assert.deepEqual(keys(moveItemToInsertion(items, -1, 2)), ['a', 'b', 'c', 'd'])
  assert.deepEqual(keys(moveItemToInsertion(items, 9, 2)), ['a', 'b', 'c', 'd'])
  assert.deepEqual(keys(moveItemToInsertion(items, 0, -10)), ['a', 'b', 'c', 'd'])
  assert.deepEqual(keys(moveItemToInsertion(items, 0, 99)), ['b', 'c', 'd', 'a'])
})

test('pointer position chooses the insertion line at row midpoints', () => {
  const rects = [
    { top: 0, height: 50 },
    { top: 50, height: 50 },
    { top: 100, height: 50 },
  ]
  assert.equal(insertionIndexAtY(rects, 10), 0)
  assert.equal(insertionIndexAtY(rects, 24), 0)
  assert.equal(insertionIndexAtY(rects, 26), 1)
  assert.equal(insertionIndexAtY(rects, 75), 2)
  assert.equal(insertionIndexAtY(rects, 200), 3)
})
