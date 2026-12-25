export type InsertionRect = { top: number; height: number }

export function moveItemToInsertion<T>(items: readonly T[], from: number, insertion: number): T[] {
  if (from < 0 || from >= items.length) return [...items]
  const target = Math.min(items.length, Math.max(0, Math.round(insertion)))
  const next = [...items]
  const [item] = next.splice(from, 1)
  const index = target > from ? target - 1 : target
  next.splice(index, 0, item)
  return next
}

export function insertionIndexAtY(rects: readonly InsertionRect[], y: number): number {
  for (let index = 0; index < rects.length; index += 1) {
    const rect = rects[index]
    if (y < rect.top + rect.height / 2) return index
  }
  return rects.length
}
