export function fallbackHomeLabel(userAgent: string) {
  return /Windows/i.test(userAgent) ? '%USERPROFILE%' : '$HOME'
}

export function isHomePlaceholder(value: string) {
  const normalized = value.trim().replace(/[\\/]+$/, '').toUpperCase()
  return normalized === '~'
    || normalized === '$HOME'
    || normalized === '%USERPROFILE%'
    || normalized === '%HOME%'
}

export function sanitizeDefaultFolder(value: string | null | undefined) {
  if (!value || isHomePlaceholder(value)) return ''
  return value
}

export function pickerStartPath(value: string) {
  return value && !isHomePlaceholder(value) ? value : null
}
