export type WindowsPtyInfo = {
  backend: 'conpty'
  buildNumber?: number
}

export function parseWindowsPtyInfo(value: unknown): WindowsPtyInfo | undefined {
  if (!value || typeof value !== 'object') return undefined
  const record = value as { backend?: unknown; buildNumber?: unknown }
  if (record.backend !== 'conpty') return undefined
  return {
    backend: 'conpty',
    ...(typeof record.buildNumber === 'number' && Number.isSafeInteger(record.buildNumber)
      ? { buildNumber: record.buildNumber }
      : {}),
  }
}

function containsAnsiSequence(data: Uint8Array, pattern: RegExp) {
  const ascii = String.fromCharCode(...data)
  return pattern.test(ascii)
}

export function normalizePowerShellReadlineRedraw(data: Uint8Array, shellDialect: unknown) {
  if (shellDialect !== 'windows-powershell' && shellDialect !== 'powershell-7') return data
  if (data.includes(0x0a)) return data
  if (!containsAnsiSequence(data, /\x1b\[\d+;\d+H/)) return data
  if (!containsAnsiSequence(data, /\x1b\[(?:\d+;)*37(?:;\d+)*m/)) return data
  if (!containsAnsiSequence(data, /\x1b\[(?:\d+;)*40(?:;\d+)*m/)) return data

  const ascii = String.fromCharCode(...data)
  const normalized = ascii.replace(/\x1b\[([\d;]*)m/g, (sequence, parameters: string) => {
    const next = parameters.split(';').map(parameter => parameter === '40' ? '49' : parameter)
    return next.some((parameter, index) => parameter !== parameters.split(';')[index])
      ? `\x1b[${next.join(';')}m`
      : sequence
  })
  return Uint8Array.from(normalized, character => character.charCodeAt(0))
}
