export const SHORTCUT_CONFIG_VERSION = 2
export const SHORTCUTS_STORAGE_KEY = 'myserver.shortcuts.v2'
export const LEGACY_SHORTCUTS_STORAGE_KEY = 'myserver.shortcuts.v1'
export const SHORTCUT_SLOTS = [0, 1] as const

export type ShortcutSlotIndex = 0 | 1
export type ShortcutActionId =
  | 'terminal.previous'
  | 'terminal.next'
  | 'project.previous'
  | 'project.next'
  | 'terminal.new'
  | 'terminal.close'
  | 'focus.next'
  | 'focus.previous'
  | 'terminal.moveUp'
  | 'terminal.moveDown'
  | 'change.previous'
  | 'change.next'

export type KeyChord = {
  code: string
  label: string
  ctrl: boolean
  alt: boolean
  shift: boolean
  meta: boolean
}

export type ShortcutSlots = [KeyChord | null, KeyChord | null]
export type ShortcutBindings = Record<ShortcutActionId, ShortcutSlots>
export type ShortcutConfig = {
  version: typeof SHORTCUT_CONFIG_VERSION
  actions: ShortcutBindings
}

export type ShortcutActionDefinition = {
  id: ShortcutActionId
  group: 'terminal' | 'project' | 'workspace'
  label: string
  description: string
  repeatable: boolean
}

export type ShortcutKeyboardInput = {
  code?: string
  key?: string
  ctrlKey?: boolean
  altKey?: boolean
  shiftKey?: boolean
  metaKey?: boolean
  isComposing?: boolean
  keyCode?: number
}

export type ShortcutCaptureResult =
  | { kind: 'modifier' }
  | { kind: 'invalid'; reason: string }
  | { kind: 'chord'; chord: KeyChord }

export type ShortcutBindingRef = {
  actionId: ShortcutActionId
  slotIndex: ShortcutSlotIndex
}

export type ShortcutMatch = ShortcutBindingRef & {
  chord: KeyChord
}

export const SHORTCUT_ACTIONS: readonly ShortcutActionDefinition[] = [
  {
    id: 'terminal.previous',
    group: 'terminal',
    label: '上一个终端',
    description: '在当前项目的终端列表内向上循环选择',
    repeatable: true,
  },
  {
    id: 'terminal.next',
    group: 'terminal',
    label: '下一个终端',
    description: '在当前项目的终端列表内向下循环选择',
    repeatable: true,
  },
  {
    id: 'project.previous',
    group: 'project',
    label: '上一个项目',
    description: '在当前打开的项目标签之间向左循环切换',
    repeatable: true,
  },
  {
    id: 'project.next',
    group: 'project',
    label: '下一个项目',
    description: '在当前打开的项目标签之间向右循环切换',
    repeatable: true,
  },
  {
    id: 'terminal.new',
    group: 'terminal',
    label: '新建终端',
    description: '创建终端并自动切到终端视图',
    repeatable: false,
  },
  {
    id: 'terminal.close',
    group: 'terminal',
    label: '退出当前终端',
    description: '结束当前选中的终端会话',
    repeatable: false,
  },
  {
    id: 'terminal.moveUp',
    group: 'terminal',
    label: '终端上移',
    description: '把当前终端在列表中上移一位',
    repeatable: false,
  },
  {
    id: 'terminal.moveDown',
    group: 'terminal',
    label: '终端下移',
    description: '把当前终端在列表中下移一位',
    repeatable: false,
  },
  {
    id: 'focus.next',
    group: 'workspace',
    label: '下一个焦点区域',
    description: '按“更改 → 终端 → 终端列表 → 项目”循环移动焦点',
    repeatable: true,
  },
  {
    id: 'focus.previous',
    group: 'workspace',
    label: '上一个焦点区域',
    description: '按“项目 → 终端列表 → 终端 → 更改”反向循环移动焦点',
    repeatable: true,
  },
  {
    id: 'change.previous',
    group: 'workspace',
    label: '上一个更改',
    description: '在源代码管理中打开上一个更改文件',
    repeatable: true,
  },
  {
    id: 'change.next',
    group: 'workspace',
    label: '下一个更改',
    description: '在源代码管理中打开下一个更改文件',
    repeatable: true,
  },
]

const ACTION_BY_ID = Object.fromEntries(
  SHORTCUT_ACTIONS.map(action => [action.id, action]),
) as Record<ShortcutActionId, ShortcutActionDefinition>

const MODIFIER_CODES = new Set([
  'AltLeft',
  'AltRight',
  'ControlLeft',
  'ControlRight',
  'MetaLeft',
  'MetaRight',
  'OSLeft',
  'OSRight',
  'ShiftLeft',
  'ShiftRight',
  'SuperLeft',
  'SuperRight',
])

const MODIFIER_KEYS = new Set(['Alt', 'AltGraph', 'Control', 'Meta', 'Shift', 'OS', 'Super'])

const KEY_LABELS: Record<string, string> = {
  ArrowUp: '↑',
  ArrowDown: '↓',
  ArrowLeft: '←',
  ArrowRight: '→',
  Backquote: '`',
  Backslash: '\\',
  Backspace: 'Backspace',
  BracketLeft: '[',
  BracketRight: ']',
  CapsLock: 'CapsLock',
  Comma: ',',
  Delete: 'Delete',
  End: 'End',
  Enter: 'Enter',
  Equal: '=',
  Escape: 'Esc',
  Home: 'Home',
  Insert: 'Insert',
  IntlBackslash: '\\',
  Minus: '-',
  PageDown: 'PageDown',
  PageUp: 'PageUp',
  Period: '.',
  Quote: "'",
  Semicolon: ';',
  Slash: '/',
  Space: 'Space',
  Tab: 'Tab',
}

const ARIA_KEY_VALUES: Record<string, string> = {
  ArrowUp: 'ArrowUp',
  ArrowDown: 'ArrowDown',
  ArrowLeft: 'ArrowLeft',
  ArrowRight: 'ArrowRight',
  Backquote: '`',
  Backslash: '\\',
  Backspace: 'Backspace',
  BracketLeft: '[',
  BracketRight: ']',
  Comma: ',',
  Delete: 'Delete',
  End: 'End',
  Enter: 'Enter',
  Equal: '=',
  Escape: 'Escape',
  Home: 'Home',
  Insert: 'Insert',
  Minus: '-',
  PageDown: 'PageDown',
  PageUp: 'PageUp',
  Period: '.',
  Quote: "'",
  Semicolon: ';',
  Slash: '/',
  Space: 'Space',
  Tab: 'Tab',
}

function chord(
  code: string,
  label: string,
  modifiers: Partial<Pick<KeyChord, 'ctrl' | 'alt' | 'shift' | 'meta'>> = {},
): KeyChord {
  return {
    code,
    label,
    ctrl: modifiers.ctrl === true,
    alt: modifiers.alt === true,
    shift: modifiers.shift === true,
    meta: modifiers.meta === true,
  }
}

const LEGACY_TERMINAL_SWITCH_DEFAULTS: Partial<Record<ShortcutActionId, ShortcutSlots>> = {
  'terminal.previous': [
    chord('ArrowUp', '↑', { alt: true }),
    chord('ArrowLeft', '←', { ctrl: true }),
  ],
  'terminal.next': [
    chord('ArrowDown', '↓', { alt: true }),
    chord('ArrowRight', '→', { ctrl: true }),
  ],
}

const LEGACY_FOCUS_TOGGLE_DEFAULT: ShortcutSlots = [
  chord('KeyF', 'F', { ctrl: true }),
  null,
]

function slotsEqual(left: ShortcutSlots, right: ShortcutSlots): boolean {
  return (left[0] === null && right[0] === null || chordsEqual(left[0], right[0]))
    && (left[1] === null && right[1] === null || chordsEqual(left[1], right[1]))
}

function normalizedSlots(value: unknown): ShortcutSlots | null {
  if (!Array.isArray(value) || value.length !== 2) return null
  return [normalizeStoredChord(value[0]), normalizeStoredChord(value[1])]
}

export function createDefaultShortcutConfig(): ShortcutConfig {
  return {
    version: SHORTCUT_CONFIG_VERSION,
    actions: {
      'terminal.previous': [
        chord('ArrowUp', '↑', { ctrl: true }),
        null,
      ],
      'terminal.next': [
        chord('ArrowDown', '↓', { ctrl: true }),
        null,
      ],
      'project.previous': [
        chord('ArrowLeft', '←', { ctrl: true }),
        null,
      ],
      'project.next': [
        chord('ArrowRight', '→', { ctrl: true }),
        null,
      ],
      'terminal.new': [
        chord('KeyN', 'N', { alt: true }),
        null,
      ],
      'terminal.close': [
        chord('KeyQ', 'Q', { ctrl: true }),
        null,
      ],
      'terminal.moveUp': [
        chord('ArrowUp', '↑', { alt: true, shift: true }),
        null,
      ],
      'terminal.moveDown': [
        chord('ArrowDown', '↓', { alt: true, shift: true }),
        null,
      ],
      'focus.next': [
        chord('F6', 'F6'),
        null,
      ],
      'focus.previous': [
        chord('F6', 'F6', { shift: true }),
        null,
      ],
      'change.previous': [null, null],
      'change.next': [null, null],
    },
  }
}

export function getShortcutActionDefinition(actionId: ShortcutActionId): ShortcutActionDefinition {
  return ACTION_BY_ID[actionId]
}

export function isModifierKeyCode(code: string | undefined, key?: string): boolean {
  return (!!code && MODIFIER_CODES.has(code)) || (!!key && MODIFIER_KEYS.has(key))
}

export function labelFromKeyCode(code: string): string {
  if (KEY_LABELS[code]) return KEY_LABELS[code]
  if (code.startsWith('Key') && code.length === 4) return code.slice(3).toUpperCase()
  if (code.startsWith('Digit') && code.length === 6) return code.slice(5)
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code
  if (code.startsWith('Numpad')) {
    const suffix = code.slice(6)
    if (/^[0-9]$/.test(suffix)) return suffix
    if (suffix === 'Decimal') return '.'
    if (suffix === 'Add') return '+'
    if (suffix === 'Subtract') return '-'
    if (suffix === 'Multiply') return '×'
    if (suffix === 'Divide') return '/'
    if (suffix === 'Enter') return 'Enter'
  }
  return code
}

function eventKeyLabel(code: string, key?: string): string {
  if (KEY_LABELS[code]) return KEY_LABELS[code]
  const trimmed = key?.trim() ?? ''
  if (trimmed
    && trimmed.length <= 12
    && trimmed !== 'Unidentified'
    && trimmed !== 'Dead'
    && trimmed !== 'Process'
    && !MODIFIER_KEYS.has(trimmed)) {
    return trimmed.length === 1 ? trimmed.toUpperCase() : trimmed
  }
  return labelFromKeyCode(code)
}

export function captureShortcutChord(event: ShortcutKeyboardInput): ShortcutCaptureResult {
  const code = event.code?.trim() ?? ''
  if (isModifierKeyCode(code, event.key)) return { kind: 'modifier' }
  if (!code) return { kind: 'invalid', reason: '无法识别这个按键，请换一个组合键。' }
  const primaryModifier = event.ctrlKey === true || event.altKey === true || event.metaKey === true
  const standaloneFunctionKey = /^F([1-9]|1[0-9]|2[0-4])$/.test(code)
  if (!primaryModifier && !standaloneFunctionKey) {
    return { kind: 'invalid', reason: '组合键至少需要 Ctrl、Alt 或 Meta；F1–F24 可直接使用。' }
  }
  return {
    kind: 'chord',
    chord: {
      code,
      label: eventKeyLabel(code, event.key),
      ctrl: event.ctrlKey === true,
      alt: event.altKey === true,
      shift: event.shiftKey === true,
      meta: event.metaKey === true,
    },
  }
}

export function chordKey(value: KeyChord): string {
  return [
    value.ctrl ? 'ctrl' : '',
    value.alt ? 'alt' : '',
    value.shift ? 'shift' : '',
    value.meta ? 'meta' : '',
    value.code,
  ].filter(Boolean).join('+')
}

export function chordsEqual(left: KeyChord | null | undefined, right: KeyChord | null | undefined): boolean {
  return !!left && !!right && chordKey(left) === chordKey(right)
}

export function chordDisplayParts(value: KeyChord): string[] {
  const parts: string[] = []
  if (value.ctrl) parts.push('Ctrl')
  if (value.alt) parts.push('Alt')
  if (value.shift) parts.push('Shift')
  if (value.meta) parts.push('Meta')
  parts.push(value.label)
  return parts
}

export function formatChord(value: KeyChord | null | undefined): string {
  return value ? chordDisplayParts(value).join('+') : ''
}

function ariaKeyValue(code: string): string {
  if (code.startsWith('Key') && code.length === 4) return code.slice(3).toUpperCase()
  if (code.startsWith('Digit') && code.length === 6) return code.slice(5)
  if (code.startsWith('Numpad') && code.length === 7 && /^[0-9]$/.test(code.slice(6))) return code.slice(6)
  return ARIA_KEY_VALUES[code] ?? code
}

export function toAriaKeyShortcut(value: KeyChord): string {
  const parts: string[] = []
  if (value.ctrl) parts.push('Control')
  if (value.alt) parts.push('Alt')
  if (value.shift) parts.push('Shift')
  if (value.meta) parts.push('Meta')
  parts.push(ariaKeyValue(value.code))
  return parts.join('+')
}

export function toAriaKeyshortcuts(values: readonly (KeyChord | null | undefined)[]): string {
  return values.filter((value): value is KeyChord => !!value).map(toAriaKeyShortcut).join(' ')
}

export function findShortcutMatch(
  config: ShortcutConfig,
  event: ShortcutKeyboardInput,
): ShortcutMatch | null {
  if (event.isComposing || event.keyCode === 229) return null
  const captured = captureShortcutChord(event)
  if (captured.kind !== 'chord') return null
  for (const action of SHORTCUT_ACTIONS) {
    const slots = config.actions[action.id]
    for (const slotIndex of SHORTCUT_SLOTS) {
      if (chordsEqual(slots[slotIndex], captured.chord)) {
        return { actionId: action.id, slotIndex, chord: captured.chord }
      }
    }
  }
  return null
}

export function findShortcutConflict(
  config: ShortcutConfig,
  actionId: ShortcutActionId,
  slotIndex: ShortcutSlotIndex,
  value: KeyChord,
): ShortcutBindingRef | null {
  for (const action of SHORTCUT_ACTIONS) {
    const slots = config.actions[action.id]
    for (const candidateSlot of SHORTCUT_SLOTS) {
      if (action.id === actionId && candidateSlot === slotIndex) continue
      if (chordsEqual(slots[candidateSlot], value)) {
        return { actionId: action.id, slotIndex: candidateSlot }
      }
    }
  }
  return null
}

function cloneShortcutConfig(config: ShortcutConfig): ShortcutConfig {
  const actions = {} as ShortcutBindings
  for (const action of SHORTCUT_ACTIONS) {
    const slots = config.actions[action.id]
    actions[action.id] = [
      slots[0] ? { ...slots[0] } : null,
      slots[1] ? { ...slots[1] } : null,
    ]
  }
  return { version: SHORTCUT_CONFIG_VERSION, actions }
}

export function assignShortcutBinding(
  config: ShortcutConfig,
  actionId: ShortcutActionId,
  slotIndex: ShortcutSlotIndex,
  value: KeyChord | null,
): ShortcutConfig {
  const next = cloneShortcutConfig(config)
  next.actions[actionId][slotIndex] = value ? { ...value } : null
  return next
}

export function clearShortcutBinding(
  config: ShortcutConfig,
  actionId: ShortcutActionId,
  slotIndex: ShortcutSlotIndex,
): ShortcutConfig {
  return assignShortcutBinding(config, actionId, slotIndex, null)
}

export function replaceShortcutBinding(
  config: ShortcutConfig,
  actionId: ShortcutActionId,
  slotIndex: ShortcutSlotIndex,
  value: KeyChord,
  conflict: ShortcutBindingRef,
): ShortcutConfig {
  const next = cloneShortcutConfig(config)
  if (conflict.actionId !== actionId || conflict.slotIndex !== slotIndex) {
    next.actions[conflict.actionId][conflict.slotIndex] = null
  }
  next.actions[actionId][slotIndex] = { ...value }
  return next
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}

function normalizeStoredChord(value: unknown): KeyChord | null {
  if (value === null) return null
  if (!isRecord(value)) return null
  const code = typeof value.code === 'string' ? value.code.trim() : ''
  if (!/^[A-Za-z][A-Za-z0-9]*$/.test(code)) return null
  const ctrl = value.ctrl === true
  const alt = value.alt === true
  const shift = value.shift === true
  const meta = value.meta === true
  const standaloneFunctionKey = /^F([1-9]|1[0-9]|2[0-4])$/.test(code)
  if (!ctrl && !alt && !meta && !standaloneFunctionKey) return null
  const rawLabel = typeof value.label === 'string' ? value.label.trim() : ''
  return {
    code,
    label: rawLabel && rawLabel.length <= 16 ? rawLabel : labelFromKeyCode(code),
    ctrl,
    alt,
    shift,
    meta,
  }
}

export function normalizeStoredShortcutConfig(value: unknown): ShortcutConfig {
  const defaults = createDefaultShortcutConfig()
  if (!isRecord(value) || !isRecord(value.actions)) return defaults
  const sourceVersion = value.version
  if (sourceVersion !== 1 && sourceVersion !== SHORTCUT_CONFIG_VERSION) return defaults
  const storedActions = value.actions as Record<string, unknown>

  const legacyFocusToggle = sourceVersion === 1
    ? normalizedSlots(storedActions['focus.toggle'])
    : null
  const migratedFocusNext = legacyFocusToggle
    && !slotsEqual(legacyFocusToggle, LEGACY_FOCUS_TOGGLE_DEFAULT)
    ? legacyFocusToggle
    : null

  const actions = {} as ShortcutBindings
  for (const action of SHORTCUT_ACTIONS) {
    const stored = storedActions[action.id]
    let slots: ShortcutSlots
    if (action.id === 'focus.next' && sourceVersion === 1) {
      slots = migratedFocusNext
        ? migratedFocusNext.map(slot => slot ? { ...slot } : null) as ShortcutSlots
        : defaults.actions[action.id].map(slot => slot ? { ...slot } : null) as ShortcutSlots
    } else {
      slots = normalizedSlots(stored)
        ?? defaults.actions[action.id].map(slot => slot ? { ...slot } : null) as ShortcutSlots
    }
    const legacy = LEGACY_TERMINAL_SWITCH_DEFAULTS[action.id]
    if (sourceVersion === 1
      && legacy
      && chordsEqual(slots[0], legacy[0])
      && chordsEqual(slots[1], legacy[1])) {
      slots = defaults.actions[action.id].map(slot => slot ? { ...slot } : null) as ShortcutSlots
    }
    actions[action.id] = slots
  }

  const seen = new Set<string>()
  for (const action of SHORTCUT_ACTIONS) {
    for (const slotIndex of SHORTCUT_SLOTS) {
      const valueAtSlot = actions[action.id][slotIndex]
      if (!valueAtSlot) continue
      const key = chordKey(valueAtSlot)
      if (seen.has(key)) {
        actions[action.id][slotIndex] = null
      } else {
        seen.add(key)
      }
    }
  }

  return { version: SHORTCUT_CONFIG_VERSION, actions }
}

export function parseShortcutConfig(raw: string | null): ShortcutConfig {
  if (!raw) return createDefaultShortcutConfig()
  try {
    return normalizeStoredShortcutConfig(JSON.parse(raw) as unknown)
  } catch {
    return createDefaultShortcutConfig()
  }
}

export function serializeShortcutConfig(config: ShortcutConfig): string {
  return JSON.stringify(normalizeStoredShortcutConfig(config))
}

export function countShortcutBindings(config: ShortcutConfig): number {
  let count = 0
  for (const action of SHORTCUT_ACTIONS) {
    for (const slotIndex of SHORTCUT_SLOTS) {
      if (config.actions[action.id][slotIndex]) count += 1
    }
  }
  return count
}
