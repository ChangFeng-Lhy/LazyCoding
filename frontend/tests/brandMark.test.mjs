import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import {
  BRAND_MARK,
  BRAND_MARK_COLORS,
  BRAND_MARK_VIEWBOX,
  brandMarkSvg,
} from '../src/brandMark.ts'

test('brand mark is the reduced 24-grid hexagram of the sun sigil', () => {
  assert.equal(BRAND_MARK_VIEWBOX, '0 0 24 24')
  const svg = brandMarkSvg()
  assert.match(svg, /viewBox="0 0 24 24"/)
  assert.ok(svg.includes(BRAND_MARK.starUp))
  assert.ok(svg.includes(BRAND_MARK.starDown))
  assert.ok(svg.includes(`r="${BRAND_MARK.outerRadius}"`))
  assert.ok(svg.includes(`stroke="${BRAND_MARK_COLORS.amber}"`))
  assert.ok(svg.includes(`stroke="${BRAND_MARK_COLORS.crimson}"`))
  assert.doesNotMatch(svg, /<rect/)
})

test('favicon uses the same geometry on a dark rounded tile', () => {
  const svg = brandMarkSvg({ favicon: true })
  assert.ok(svg.startsWith('<svg'))
  assert.ok(svg.includes(`<rect width="24" height="24" rx="5" fill="${BRAND_MARK_COLORS.dark}"/>`))
  assert.ok(svg.includes(BRAND_MARK.starUp))
  assert.ok(svg.includes(BRAND_MARK.starDown))
  assert.ok(svg.includes(`r="${BRAND_MARK.coreRadius}"`))
})

test('topbar brand slot and index.html both reference the mark', () => {
  const app = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8')
  assert.ok(app.includes('class="brand-mark" aria-hidden="true"'))
  assert.ok(app.includes('BRAND_MARK.starUp'))
  assert.ok(!app.includes('<span class="brand-mark">⌘</span>'))
  const html = readFileSync(new URL('../index.html', import.meta.url), 'utf8')
  assert.ok(html.includes('rel="icon" type="image/svg+xml" href="/favicon.svg"'))
})
