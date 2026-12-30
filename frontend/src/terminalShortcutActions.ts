export type IndexedShortcutTerm = { key: string }

export function adjacentIndex(length: number, current: number, direction: -1 | 1): number {
  if (!Number.isInteger(length) || length <= 0) return -1
  if (!Number.isInteger(current) || current < 0 || current >= length) {
    return direction > 0 ? 0 : length - 1
  }
  return (current + direction + length) % length
}

export function nextTermKeyAfterRemoval(
  terms: readonly IndexedShortcutTerm[],
  removedKey: string,
  splitKey = '',
): string | undefined {
  const removedIndex = terms.findIndex(term => term.key === removedKey)
  if (removedIndex < 0) return undefined

  if (splitKey && splitKey !== removedKey && terms.some(term => term.key === splitKey)) {
    return splitKey
  }

  const remainingKeys = terms.filter(term => term.key !== removedKey).map(term => term.key)
  return remainingKeys[removedIndex] ?? remainingKeys[removedIndex - 1]
}
