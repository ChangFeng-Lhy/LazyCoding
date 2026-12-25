import test from 'node:test'
import assert from 'node:assert/strict'
import {
  DEFAULT_TERM_LIST_RATIO,
  MAX_TERM_LIST_RATIO,
  MIN_TERM_LIST_RATIO,
  TERM_DRAG_MAX_SPEED_PX,
  dragEdgeScrollVelocity,
  normalizeTermListRatio,
  termListRatioLimit,
} from '../src/termPaneLayout.ts'

test('terminal list ratio uses the same bounded scale as the source-control stack', () => {
  assert.equal(normalizeTermListRatio(DEFAULT_TERM_LIST_RATIO), 55)
  assert.equal(normalizeTermListRatio(5), MIN_TERM_LIST_RATIO)
  assert.equal(normalizeTermListRatio(99), MAX_TERM_LIST_RATIO)
  assert.equal(normalizeTermListRatio('60.4'), 60)
  assert.equal(normalizeTermListRatio('not-a-number'), DEFAULT_TERM_LIST_RATIO)
})

test('the splitter cannot move the new-terminal section below two thirds of the viewport', () => {
  assert.equal(termListRatioLimit(116, 735, 5, 900), 65)
  assert.equal(termListRatioLimit(116, 315, 5, 480), 63)
  assert.equal(termListRatioLimit(116, 735, 5, 0), MAX_TERM_LIST_RATIO)
})

test('drag auto-scroll accelerates within the top and bottom edge zones', () => {
  const top = 100
  const bottom = 400
  assert.equal(dragEdgeScrollVelocity(250, top, bottom), 0)
  assert.equal(dragEdgeScrollVelocity(129, top, bottom), 0)
  assert.equal(dragEdgeScrollVelocity(127, top, bottom), -1)
  assert.ok(dragEdgeScrollVelocity(114, top, bottom) < 0)
  assert.equal(dragEdgeScrollVelocity(80, top, bottom), -TERM_DRAG_MAX_SPEED_PX)
  assert.equal(dragEdgeScrollVelocity(373, top, bottom), 1)
  assert.ok(dragEdgeScrollVelocity(386, top, bottom) > 0)
  assert.equal(dragEdgeScrollVelocity(430, top, bottom), TERM_DRAG_MAX_SPEED_PX)
})

test('drag auto-scroll stays inactive for degenerate list geometry', () => {
  assert.equal(dragEdgeScrollVelocity(10, 10, 10), 0)
  assert.equal(dragEdgeScrollVelocity(10, 20, 10), 0)
  assert.equal(dragEdgeScrollVelocity(Number.NaN, 0, 100), 0)
})
