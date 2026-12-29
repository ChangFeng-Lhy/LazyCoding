export type HorizontalRect = { left: number; width: number }

export function insertionIndexAtX(rects: readonly HorizontalRect[], x: number): number {
  for (let index = 0; index < rects.length; index += 1) {
    const rect = rects[index]
    if (x < rect.left + rect.width / 2) return index
  }
  return rects.length
}
