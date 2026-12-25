import test from 'node:test'
import assert from 'node:assert/strict'
import {
  DEFAULT_GLASS_BLUR,
  DEFAULT_GLASS_TRANSPARENCY,
  MAX_GLASS_BLUR,
  MAX_GLASS_TRANSPARENCY,
  MAX_WALLPAPER_BYTES,
  MIN_GLASS_BLUR,
  MIN_GLASS_TRANSPARENCY,
  glassVariables,
  normalizeGlassBlur,
  normalizeGlassTransparency,
  terminalTheme,
  wallpaperValidationError,
} from '../src/wallpaper.ts'

test('wallpaper validation accepts supported raster image types', () => {
  for (const type of ['image/jpeg', 'image/png', 'image/webp', 'image/avif', 'image/gif']) {
    assert.equal(wallpaperValidationError({ type, size: 1024 }), '')
  }
  assert.equal(wallpaperValidationError({ type: 'IMAGE/WEBP', size: 1024 }), '')
})

test('wallpaper validation rejects empty, oversized, and unsupported files', () => {
  assert.equal(wallpaperValidationError({ type: 'image/png', size: 0 }), '图片文件为空')
  assert.match(
    wallpaperValidationError({ type: 'image/png', size: MAX_WALLPAPER_BYTES + 1 }),
    /20 MB/,
  )
  assert.match(wallpaperValidationError({ type: 'image/svg+xml', size: 1024 }), /仅支持/)
  assert.match(wallpaperValidationError({ type: '', size: 1024 }), /仅支持/)
})

test('terminal theme becomes transparent only when wallpaper mode is active', () => {
  assert.deepEqual(terminalTheme(false), {
    background: '#101519',
    foreground: '#e7ebe7',
    cursor: '#e2ad4f',
    selectionBackground: '#40505a',
  })
  assert.deepEqual(terminalTheme(true), {
    background: '#00000000',
    foreground: '#e7ebe7',
    cursor: '#e2ad4f',
    selectionBackground: '#40505ab8',
  })
})

test('glass controls clamp to supported ranges and fall back to defaults', () => {
  assert.equal(normalizeGlassTransparency(undefined), DEFAULT_GLASS_TRANSPARENCY)
  assert.equal(normalizeGlassTransparency(''), DEFAULT_GLASS_TRANSPARENCY)
  assert.equal(normalizeGlassTransparency('bad'), DEFAULT_GLASS_TRANSPARENCY)
  assert.equal(normalizeGlassTransparency(-10), MIN_GLASS_TRANSPARENCY)
  assert.equal(normalizeGlassTransparency(99), MAX_GLASS_TRANSPARENCY)
  assert.equal(normalizeGlassTransparency('33.6'), 34)

  assert.equal(normalizeGlassBlur(undefined), DEFAULT_GLASS_BLUR)
  assert.equal(normalizeGlassBlur('bad'), DEFAULT_GLASS_BLUR)
  assert.equal(normalizeGlassBlur(-2), MIN_GLASS_BLUR)
  assert.equal(normalizeGlassBlur(99), MAX_GLASS_BLUR)
  assert.equal(normalizeGlassBlur('22.4'), 22)
})

test('glass variables derive scrim, fallback, and blur values from settings', () => {
  assert.deepEqual(glassVariables(34, 18), {
    '--glass-alpha': '0.66',
    '--glass-fallback-alpha': '0.86',
    '--glass-chrome-alpha': '0.28',
    '--glass-blur': '18px',
  })
  assert.deepEqual(glassVariables(70, 0), {
    '--glass-alpha': '0.30',
    '--glass-fallback-alpha': '0.86',
    '--glass-chrome-alpha': '0.16',
    '--glass-blur': '0px',
  })
  assert.deepEqual(glassVariables(0, 40), {
    '--glass-alpha': '1.00',
    '--glass-fallback-alpha': '1.00',
    '--glass-chrome-alpha': '0.42',
    '--glass-blur': '40px',
  })
})
