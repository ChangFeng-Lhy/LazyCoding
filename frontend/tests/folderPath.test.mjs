import test from 'node:test'
import assert from 'node:assert/strict'
import {
  fallbackHomeLabel,
  isHomePlaceholder,
  pickerStartPath,
  sanitizeDefaultFolder,
} from '../src/folderPath.ts'

test('fallback home label follows the server/client operating system', () => {
  assert.equal(fallbackHomeLabel('Mozilla/5.0 (Windows NT 10.0; Win64; x64)'), '%USERPROFILE%')
  assert.equal(fallbackHomeLabel('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)'), '$HOME')
  assert.equal(fallbackHomeLabel('Mozilla/5.0 (X11; Linux x86_64)'), '$HOME')
})

test('home placeholders are never sent to the native folder picker', () => {
  for (const value of ['$HOME', '$HOME/', '%USERPROFILE%', '%HOME%', '~']) {
    assert.equal(isHomePlaceholder(value), true)
    assert.equal(pickerStartPath(value), null)
  }
  assert.equal(pickerStartPath('C:\\Users\\lihy\\project'), 'C:\\Users\\lihy\\project')
  assert.equal(pickerStartPath('/Users/lihy/project'), '/Users/lihy/project')
})

test('stale placeholder values in local storage are discarded', () => {
  assert.equal(sanitizeDefaultFolder('$HOME'), '')
  assert.equal(sanitizeDefaultFolder('%USERPROFILE%'), '')
  assert.equal(sanitizeDefaultFolder('C:\\Users\\lihy\\project'), 'C:\\Users\\lihy\\project')
  assert.equal(sanitizeDefaultFolder('/Users/lihy/project'), '/Users/lihy/project')
})
