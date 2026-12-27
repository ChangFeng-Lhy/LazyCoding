import test from 'node:test'
import assert from 'node:assert/strict'
import {
  normalizePowerShellReadlineRedraw,
  parseWindowsPtyInfo,
} from '../src/terminalDataTransform.ts'

const encode = value => new TextEncoder().encode(value)
const decode = value => new TextDecoder().decode(value)

test('ConPTY metadata is validated before xterm options are set', () => {
  assert.deepEqual(parseWindowsPtyInfo({ backend: 'conpty', buildNumber: 22631 }), {
    backend: 'conpty',
    buildNumber: 22631,
  })
  assert.deepEqual(parseWindowsPtyInfo({ backend: 'conpty', buildNumber: '22631' }), {
    backend: 'conpty',
  })
  assert.equal(parseWindowsPtyInfo({ backend: 'unix' }), undefined)
})

test('PowerShell line-editor redraw restores only ANSI black background to default', () => {
  const input = encode('\x1b[12;4H\x1b[37mPS> test\x1b[40m  ')
  assert.equal(
    decode(normalizePowerShellReadlineRedraw(input, 'powershell-7')),
    '\x1b[12;4H\x1b[37mPS> test\x1b[49m  ',
  )
  assert.equal(
    decode(normalizePowerShellReadlineRedraw(input, 'cmd')),
    decode(input),
  )
})

test('PowerShell redraw normalization leaves multiline and ordinary output unchanged', () => {
  for (const input of [
    '\x1b[37mordinary output\x1b[40m',
    '\x1b[12;4H\x1b[37mPS> test\x1b[40m\n',
    '\x1b[12;4H\x1b[32mPS> test\x1b[40m',
  ]) {
    const bytes = encode(input)
    assert.equal(normalizePowerShellReadlineRedraw(bytes, 'windows-powershell'), bytes)
  }
})
