import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import {
  COMMIT_CARD_HASH_CHOICE,
  COMMIT_CARD_IDENTITY,
  computeCommitCardPosition,
  commitCardHashes,
  commitCardIdentity,
  commitStatsAriaLabel,
  commitStatsLabel,
  commitFileCountLabel,
  createCommitHoverController,
  formatCommitDate,
  isAnchorVisible,
  viewportRelativeRect,
} from '../src/commitHoverCard.ts'

const rect = (left, top, width, height) => ({
  left,
  top,
  right: left + width,
  bottom: top + height,
  width,
  height,
})


function fakeHoverScheduler() {
  let nextHandle = 0
  const timers = new Map()
  const frames = new Map()
  return {
    timers,
    frames,
    setTimeout(task, delayMs) {
      const handle = ++nextHandle
      timers.set(handle, { task, delayMs })
      return handle
    },
    clearTimeout(handle) {
      timers.delete(handle)
    },
    requestFrame(task) {
      const handle = ++nextHandle
      frames.set(handle, task)
      return handle
    },
    cancelFrame(handle) {
      frames.delete(handle)
    },
    fireTimers() {
      const pending = [...timers.values()]
      timers.clear()
      for (const entry of pending) entry.task()
    },
    fireFrames() {
      const pending = [...frames.values()]
      frames.clear()
      for (const task of pending) task()
    },
  }
}

function hoverHarness() {
  const scheduler = fakeHoverScheduler()
  const shown = []
  const hidden = []
  const controller = createCommitHoverController({
    scheduler,
    onShow: target => shown.push(target),
    onHide: () => hidden.push(true),
  })
  return { scheduler, shown, hidden, controller }
}

const hoverAnchor = () => ({ isConnected: true })
const hoverCommit = hash => ({ hash })

test('commit card uses an explicit author/author-date product choice by default', () => {
  assert.equal(COMMIT_CARD_IDENTITY, 'author')
  const commit = {
    author: 'Author Name',
    authorDate: '2026-12-27T08:30:00Z',
    date: '2026-12-27T08:30:00Z',
    committer: 'Committer Name',
    committerDate: '2026-12-27T09:45:00Z',
  }
  const author = commitCardIdentity(commit, 'author', 'zh-CN', 'UTC')
  assert.equal(author.label, '作者')
  assert.equal(author.name, 'Author Name')
  assert.equal(author.date, '2026-12-27T08:30:00Z')
  assert.match(author.formattedDate, /2026/)
  assert.match(author.formattedDate, /08:30/)

  const committer = commitCardIdentity(commit, 'committer', 'zh-CN', 'UTC')
  assert.equal(committer.label, '提交者')
  assert.equal(committer.name, 'Committer Name')
  assert.equal(committer.date, '2026-12-27T09:45:00Z')
  assert.match(committer.formattedDate, /09:45/)
})

test('commit time is localized to the viewer timezone and invalid values remain readable', () => {
  const utc = formatCommitDate('2026-12-27T08:30:00Z', 'zh-CN', 'UTC')
  const shanghai = formatCommitDate('2026-12-27T08:30:00Z', 'zh-CN', 'Asia/Shanghai')
  assert.match(utc, /08:30/)
  assert.match(shanghai, /16:30/)
  assert.equal(formatCommitDate('not-a-date', 'zh-CN', 'UTC'), 'not-a-date')
  assert.equal(formatCommitDate('', 'zh-CN', 'UTC'), '')
})

test('commit card defaults to the unique short hash while copy still targets the full OID', () => {
  assert.equal(COMMIT_CARD_HASH_CHOICE, 'short')
  const commit = { hash: '0123456789abcdef0123456789abcdef01234567', short: '0123456' }
  const preferred = commitCardHashes(commit)
  assert.equal(preferred.showShort, true)
  assert.equal(preferred.showFull, false)
  assert.match(preferred.ariaLabel, /唯一短哈希 0123456/)
  assert.equal(preferred.full, '0123456789abcdef0123456789abcdef01234567')

  const shortOnly = commitCardHashes(commit, 'short')
  assert.equal(shortOnly.showShort, true)
  assert.equal(shortOnly.showFull, false)
  const both = commitCardHashes(commit, 'both')
  assert.equal(both.showShort, true)
  assert.equal(both.showFull, true)
  const fullOnly = commitCardHashes(commit, 'full')
  assert.equal(fullOnly.showShort, false)
  assert.equal(fullOnly.showFull, true)
})

test('positioning anchors below, flips above, and shifts horizontally inside the viewport', () => {
  const anchor = rect(100, 200, 200, 24)
  const below = computeCommitCardPosition({
    anchor,
    cardWidth: 360,
    naturalHeight: 180,
    viewportWidth: 900,
    viewportHeight: 650,
  })
  assert.equal(below.placement, 'bottom')
  assert.equal(below.left, 20)
  assert.equal(below.top, 232)
  assert.equal(below.maxHeight, 180)
  assert.ok(below.left >= 8 && below.left + 360 <= 892)
  assert.ok(below.top + below.maxHeight <= 642)

  const bottomAnchor = rect(100, 600, 200, 24)
  const above = computeCommitCardPosition({
    anchor: bottomAnchor,
    cardWidth: 360,
    naturalHeight: 180,
    viewportWidth: 900,
    viewportHeight: 650,
  })
  assert.equal(above.placement, 'top')
  assert.equal(above.top, 412)
  assert.equal(above.top + above.maxHeight, 592)
  assert.ok(above.top + above.maxHeight < bottomAnchor.top)

  const leftEdge = computeCommitCardPosition({
    anchor: rect(0, 20, 80, 24),
    cardWidth: 360,
    naturalHeight: 140,
    viewportWidth: 900,
    viewportHeight: 650,
  })
  assert.equal(leftEdge.left, 8)

  const rightEdge = computeCommitCardPosition({
    anchor: rect(860, 20, 40, 24),
    cardWidth: 360,
    naturalHeight: 140,
    viewportWidth: 900,
    viewportHeight: 650,
  })
  assert.equal(rightEdge.left, 532)
  assert.equal(rightEdge.left + 360, 892)
})

test('desktop placement prefers the right side, flips left, and clamps vertically', () => {
  const right = computeCommitCardPosition({
    anchor: rect(100, 300, 200, 24),
    cardWidth: 360,
    naturalHeight: 180,
    viewportWidth: 900,
    viewportHeight: 650,
    preferSide: true,
  })
  assert.equal(right.placement, 'right')
  assert.equal(right.left, 308)
  assert.equal(right.top, 222)

  const left = computeCommitCardPosition({
    anchor: rect(600, 300, 280, 24),
    cardWidth: 360,
    naturalHeight: 180,
    viewportWidth: 900,
    viewportHeight: 650,
    preferSide: true,
  })
  assert.equal(left.placement, 'left')
  assert.equal(left.left, 232)

  const topClamped = computeCommitCardPosition({
    anchor: rect(100, 0, 200, 24),
    cardWidth: 360,
    naturalHeight: 180,
    viewportWidth: 900,
    viewportHeight: 650,
    preferSide: true,
  })
  assert.equal(topClamped.placement, 'right')
  assert.equal(topClamped.top, 8)
  assert.ok(topClamped.top + topClamped.maxHeight <= 642)

  const fallback = computeCommitCardPosition({
    anchor: rect(20, 130, 660, 24),
    cardWidth: 360,
    naturalHeight: 180,
    viewportWidth: 720,
    viewportHeight: 300,
    preferSide: true,
  })
  assert.equal(fallback.placement, 'bottom')
  assert.ok(fallback.left >= 8 && fallback.left + 360 <= 712)
  assert.ok(fallback.top >= 8 && fallback.top + fallback.maxHeight <= 292)
})

test('positioning stays fully visible when neither side has the natural height', () => {
  const anchor = rect(20, 130, 280, 24)
  const tight = computeCommitCardPosition({
    anchor,
    cardWidth: 304,
    naturalHeight: 300,
    viewportWidth: 320,
    viewportHeight: 300,
  })
  assert.equal(tight.placement, 'bottom')
  assert.equal(tight.top, 162)
  assert.equal(tight.maxHeight, 130)
  assert.ok(tight.top >= 8 && tight.top + tight.maxHeight <= 292)
  assert.ok(tight.left >= 8 && tight.left + 304 <= 312)

  const veryShort = computeCommitCardPosition({
    anchor: rect(0, 42, 100, 24),
    cardWidth: 304,
    naturalHeight: 200,
    viewportWidth: 320,
    viewportHeight: 100,
  })
  assert.ok(veryShort.top >= 8)
  assert.ok(veryShort.top + veryShort.maxHeight <= 92)
  assert.ok(veryShort.left >= 8 && veryShort.left + 304 <= 312)
})

test('anchor visibility rejects rows scrolled outside the viewport', () => {
  assert.equal(isAnchorVisible(rect(0, 100, 200, 24), 900, 650), true)
  assert.equal(isAnchorVisible(rect(0, -30, 200, 24), 900, 650), false)
  assert.equal(isAnchorVisible(rect(0, 650, 200, 24), 900, 650), false)
  assert.equal(isAnchorVisible(rect(-210, 100, 200, 24), 900, 650), false)
})

test('visual viewport zoom and pan coordinates are converted back to fixed layout coordinates', () => {
  const layoutAnchor = rect(180, 320, 180, 22)
  const viewport = { left: 130, top: 130, width: 200, height: 300 }
  const relative = viewportRelativeRect(layoutAnchor, viewport)
  assert.deepEqual(relative, rect(50, 190, 180, 22))
  const position = computeCommitCardPosition({
    anchor: relative,
    cardWidth: 184,
    naturalHeight: 180,
    viewportWidth: viewport.width,
    viewportHeight: viewport.height,
  })
  assert.equal(position.placement, 'top')
  assert.ok(position.left >= 8 && position.left + 184 <= 192)
  assert.ok(position.top >= 8 && position.top + position.maxHeight <= 292)
  assert.ok(position.left + viewport.left >= viewport.left + 8)
  assert.ok(position.top + viewport.top >= viewport.top + 8)
})

test('first hover waits for the intent delay before opening', () => {
  const { scheduler, shown, controller } = hoverHarness()
  const anchor = hoverAnchor()

  controller.enter(hoverCommit('a'), anchor)
  assert.equal(shown.length, 0)
  assert.equal(scheduler.timers.size, 1)
  assert.equal([...scheduler.timers.values()][0].delayMs, 100)

  scheduler.fireTimers()
  assert.equal(shown.length, 1)
  assert.equal(shown[0].commit.hash, 'a')
  assert.equal(shown[0].anchor, anchor)
})

test('an open card coalesces rapid row changes into one next-frame update', () => {
  const { scheduler, shown, controller } = hoverHarness()
  controller.enter(hoverCommit('a'), hoverAnchor())
  scheduler.fireTimers()

  const b = hoverAnchor()
  const c = hoverAnchor()
  const d = hoverAnchor()
  controller.enter(hoverCommit('b'), b)
  controller.enter(hoverCommit('c'), c)
  controller.enter(hoverCommit('d'), d)

  assert.equal(scheduler.timers.size, 0)
  assert.equal(scheduler.frames.size, 1)
  assert.equal(shown.length, 1)

  scheduler.fireFrames()
  assert.equal(shown.length, 2)
  assert.equal(shown[1].commit.hash, 'd')
  assert.equal(shown[1].anchor, d)
})

test('leaving the previous row after entering a new row does not schedule a close', () => {
  const { scheduler, shown, controller } = hoverHarness()
  const a = hoverAnchor()
  controller.enter(hoverCommit('a'), a)
  scheduler.fireTimers()

  const b = hoverAnchor()
  controller.enter(hoverCommit('b'), b)
  controller.leave(a)

  assert.equal(scheduler.timers.size, 0)
  scheduler.fireFrames()
  assert.equal(shown.length, 2)
  assert.equal(shown[1].commit.hash, 'b')
})

test('returning to the active row cancels a pending switch', () => {
  const { scheduler, shown, controller } = hoverHarness()
  const a = hoverAnchor()
  controller.enter(hoverCommit('a'), a)
  scheduler.fireTimers()

  controller.enter(hoverCommit('b'), hoverAnchor())
  controller.enter(hoverCommit('a'), a)

  assert.equal(scheduler.frames.size, 0)
  scheduler.fireFrames()
  assert.equal(shown.length, 1)
})

test('leaving a pending row before the frame does not show a stale target', () => {
  const { scheduler, shown, hidden, controller } = hoverHarness()
  controller.enter(hoverCommit('a'), hoverAnchor())
  scheduler.fireTimers()

  const b = hoverAnchor()
  controller.enter(hoverCommit('b'), b)
  controller.leave(b)
  scheduler.fireFrames()

  assert.equal(shown.length, 1)
  assert.equal(hidden.length, 0)
  assert.equal(scheduler.timers.size, 1)

  scheduler.fireTimers()
  assert.equal(hidden.length, 1)
})

test('moving from a pending row into the card applies that row and keeps the card open', () => {
  const { scheduler, shown, controller } = hoverHarness()
  controller.enter(hoverCommit('a'), hoverAnchor())
  scheduler.fireTimers()

  const b = hoverAnchor()
  controller.enter(hoverCommit('b'), b)
  controller.leave(b)
  controller.cardEnter()

  assert.equal(scheduler.timers.size, 0)
  scheduler.fireFrames()
  assert.equal(shown.length, 2)
  assert.equal(shown[1].commit.hash, 'b')
})

test('re-entering during the close delay switches immediately instead of waiting again', () => {
  const { scheduler, shown, controller } = hoverHarness()
  const a = hoverAnchor()
  controller.enter(hoverCommit('a'), a)
  scheduler.fireTimers()

  controller.leave(a)
  assert.equal(scheduler.timers.size, 1)

  const b = hoverAnchor()
  controller.enter(hoverCommit('b'), b)
  assert.equal(scheduler.timers.size, 0)
  assert.equal(scheduler.frames.size, 1)

  scheduler.fireFrames()
  assert.equal(shown.length, 2)
  assert.equal(shown[1].commit.hash, 'b')
})

test('keyboard focus opens immediately, blur closes after the delay, and dispose cancels pending work', () => {
  const { scheduler, shown, hidden, controller } = hoverHarness()
  const anchor = hoverAnchor()

  controller.focus(hoverCommit('a'), anchor)
  assert.equal(shown.length, 1)
  assert.equal(scheduler.timers.size, 0)

  controller.blur(anchor)
  assert.equal(scheduler.timers.size, 1)
  scheduler.fireTimers()
  assert.equal(hidden.length, 1)

  controller.enter(hoverCommit('b'), hoverAnchor())
  controller.dispose()
  assert.equal(scheduler.timers.size, 0)
  scheduler.fireTimers()
  assert.equal(shown.length, 1)
})

test('dismiss closes an open card immediately and cancels pending work', () => {
  const { scheduler, shown, hidden, controller } = hoverHarness()
  controller.focus(hoverCommit('a'), hoverAnchor())
  controller.enter(hoverCommit('b'), hoverAnchor())
  controller.dismiss()

  assert.equal(shown.length, 1)
  assert.equal(hidden.length, 1)
  assert.equal(scheduler.timers.size, 0)
  assert.equal(scheduler.frames.size, 0)
})

test('stats labels keep file grammar, line deltas, and binary accessibility explicit', () => {
  const stats = { files: 2, insertions: 2, deletions: 1, binaryFiles: 1 }
  assert.equal(commitStatsLabel(stats), '2 files · +2 -1')
  assert.equal(commitStatsLabel({ ...stats, files: 1 }), '1 file · +2 -1')
  assert.match(commitStatsAriaLabel(stats), /2 个文件/)
  assert.match(commitStatsAriaLabel(stats), /1 个二进制文件/)
})

test('hover card component contract keeps expansion and diff handlers while replacing native title', () => {
  const history = readFileSync(new URL('../src/components/GitHistory.vue', import.meta.url), 'utf8')
  const card = readFileSync(new URL('../src/components/CommitHoverCard.vue', import.meta.url), 'utf8')
  const capsule = readFileSync(new URL('../src/components/CommitRefCapsule.vue', import.meta.url), 'utf8')
  const app = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8')
  const surfaces = readFileSync(new URL('../src/styles/_surfaces.scss', import.meta.url), 'utf8')

  assert.doesNotMatch(history, /:title="commitTitle/)
  assert.doesNotMatch(history, /function commitTitle/)
  assert.match(history, /@click="onCommitClick\(row\.model\.commit\)"/)
  assert.match(history, /function onCommitClick\(commit: TimelineCommit\) \{[\s\S]*?emit\('toggle', commit\)/)
  assert.match(history, /emit\('select-file', row\.model\.commit, file\)/)
  assert.match(history, /:aria-describedby="activeCommit\?\.hash === row\.model\.commit\.hash \? tooltipId : undefined"/)
  assert.match(history, /@focus="onCommitFocus/)
  assert.match(history, /event\.pointerType !== 'mouse'/)
  assert.match(history, /event\.key !== 'Escape'/)
  assert.match(history, /createCommitHoverController/)
  assert.match(history, /<CommitRefCapsule/)
  assert.match(history, /:refs="activeRefs"/)
  assert.doesNotMatch(history, /:key="activeCommit\.hash"/)
  assert.doesNotMatch(history, /commit\/stats/)
  assert.match(card, /<Teleport to="body">/)
  assert.match(card, /role="tooltip"/)
  assert.doesNotMatch(card, /v-html/)
  assert.match(card, /commit-card-message/)
  assert.match(card, /props\.commit\.stats/)
  assert.match(card, /import \{ copyText \} from '\.\.\/lanAccess'/)
  assert.match(card, /@click="copyFullOid"/)
  assert.match(card, /@mousedown\.prevent/)
  assert.match(card, /已复制完整 OID/)
  assert.match(card, /复制失败/)
  assert.match(card, /role="status"/)
  assert.match(card, /aria-live="polite"/)
  assert.doesNotMatch(card, /role="button"/)
  assert.doesNotMatch(card, /tabindex=/)
  assert.doesNotMatch(app, /commit\/stats/)
  assert.match(card, /<CommitRefCapsule/)
  assert.match(card, /v-for="marker in refs"/)
  assert.match(card, /class="commit-card-refs"/)
  assert.doesNotMatch(card, /commit-card-oid-line|commit-card-full-oid/)
  assert.match(capsule, /class="commit-ref-capsule"/)
  assert.match(capsule, /commitRefGlyph/)
  assert.match(capsule, /readableRefTextColor/)
  assert.match(card, /watch\(\s*\(\) => \[props\.commit, props\.anchor\]/)
  assert.match(card, /observeAnchor\(props\.anchor\)/)
  assert.match(surfaces, /\.commit-hover-card/)
  assert.match(surfaces, /\.commit-card-refs/)
  assert.doesNotMatch(surfaces, /commit-card-full-oid/)
  assert.match(surfaces, /corner-shape: superellipse\(2\)/)
  assert.match(surfaces, /@include design\.continuous-shape/)
})
