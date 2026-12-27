import type { DeviceKind } from './remoteTerminal'

export type LanAddress = {
  interface: string
  url: string
}

export type ConnectedLanDevice = {
  kind: DeviceKind
  label: string
  address: string
}

const DEVICE_LABELS: Record<DeviceKind, string> = {
  phone: '手机',
  tablet: '平板',
  computer: '电脑',
}

function deviceKind(value: unknown): DeviceKind {
  return value === 'phone' || value === 'tablet' ? value : 'computer'
}

function isPrivateIpv4(value: string) {
  const parts = value.split('.')
  if (parts.length !== 4 || parts.some(part => !/^\d{1,3}$/.test(part))) return false
  const octets = parts.map(Number)
  if (octets.some(octet => octet < 0 || octet > 255)) return false
  return octets[0] === 10
    || (octets[0] === 172 && octets[1] >= 16 && octets[1] <= 31)
    || (octets[0] === 192 && octets[1] === 168)
}

export function normalizeLanAddresses(value: unknown): LanAddress[] {
  if (!Array.isArray(value)) return []
  const seen = new Set<string>()
  const addresses: LanAddress[] = []
  for (const item of value) {
    if (!item || typeof item !== 'object') continue
    const record = item as { interface?: unknown; url?: unknown }
    if (typeof record.url !== 'string' || seen.has(record.url)) continue
    let parsed: URL
    try {
      parsed = new URL(record.url)
    } catch {
      continue
    }
    if (!['http:', 'https:'].includes(parsed.protocol)
      || parsed.username
      || parsed.password
      || !isPrivateIpv4(parsed.hostname)) continue
    seen.add(record.url)
    addresses.push({
      interface: typeof record.interface === 'string' ? record.interface : '',
      url: record.url,
    })
  }
  return addresses
}

export function normalizeConnectedDevices(value: unknown): ConnectedLanDevice[] {
  if (!Array.isArray(value)) return []
  const seen = new Set<string>()
  const devices: ConnectedLanDevice[] = []
  for (const item of value) {
    if (!item || typeof item !== 'object') continue
    const record = item as { kind?: unknown; address?: unknown }
    if (typeof record.address !== 'string' || !isPrivateIpv4(record.address.trim())) continue
    const kind = deviceKind(record.kind)
    const address = record.address.trim()
    const key = `${kind}:${address}`
    if (seen.has(key)) continue
    seen.add(key)
    devices.push({ kind, label: DEVICE_LABELS[kind], address })
  }
  return devices
}

export function visibleConnectedDevices(devices: ConnectedLanDevice[], limit = 3) {
  const safeLimit = Math.max(0, Math.trunc(limit))
  return {
    visible: devices.slice(0, safeLimit),
    hidden: Math.max(0, devices.length - safeLimit),
  }
}

function legacyCopyText(value: string, target: Pick<Document, 'activeElement' | 'body' | 'createElement' | 'execCommand'>): boolean {
  const textarea = target.createElement('textarea')
  textarea.value = value
  textarea.setAttribute('readonly', '')
  textarea.style.position = 'fixed'
  textarea.style.opacity = '0'
  textarea.style.pointerEvents = 'none'
  const previousFocus = target.activeElement as HTMLElement | null
  target.body?.appendChild(textarea)
  try {
    textarea.focus()
    textarea.select()
    return target.execCommand('copy')
  } catch {
    return false
  } finally {
    textarea.remove()
    previousFocus?.focus?.()
  }
}

export async function copyText(
  value: string,
  target: Pick<Document, 'activeElement' | 'body' | 'createElement' | 'execCommand'> = document,
  clipboard?: Pick<Clipboard, 'writeText'> | null,
): Promise<boolean> {
  const clipboardTarget = clipboard === undefined ? globalThis.navigator?.clipboard : clipboard
  let modernCopy: Promise<boolean> | null = null
  if (clipboardTarget?.writeText) {
    try {
      modernCopy = clipboardTarget.writeText(value).then(() => true, () => false)
    } catch {
      modernCopy = null
    }
  }
  const fallbackCopied = legacyCopyText(value, target)
  if (fallbackCopied) return true
  if (!modernCopy) return false
  return Promise.race([
    modernCopy,
    new Promise<boolean>(resolve => setTimeout(() => resolve(false), 350)),
  ])
}
