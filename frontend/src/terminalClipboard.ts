export type TerminalClipboardAction = 'copy' | 'paste' | null

type ClipboardKeyEvent = Pick<
  KeyboardEvent,
  'type' | 'code' | 'key' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey'
>

function matchesKey(event: ClipboardKeyEvent, code: string, key: string) {
  return event.code === code || event.key.toLowerCase() === key
}

export function isCtrlVPaste(event: ClipboardKeyEvent) {
  return event.type === 'keydown' && event.ctrlKey && !event.metaKey
    && !event.altKey && !event.shiftKey && matchesKey(event, 'KeyV', 'v')
}

export function terminalClipboardAction(event: ClipboardKeyEvent, hasSelection: boolean): TerminalClipboardAction {
  if (event.type !== 'keydown' || event.altKey) return null

  const primaryModifier = event.ctrlKey || event.metaKey
  if (primaryModifier && !event.shiftKey && matchesKey(event, 'KeyC', 'c')) {
    return hasSelection ? 'copy' : null
  }
  if (primaryModifier && !event.shiftKey && matchesKey(event, 'Insert', 'insert')) {
    return 'copy'
  }
  if (!primaryModifier && event.shiftKey && matchesKey(event, 'Insert', 'insert')) {
    return 'paste'
  }
  return null
}
