export const MAX_WALLPAPER_BYTES = 20 * 1024 * 1024
export const WALLPAPER_ACCEPT = 'image/png,image/jpeg,image/webp,image/avif,image/gif'

export const DEFAULT_GLASS_TRANSPARENCY = 34
export const MIN_GLASS_TRANSPARENCY = 0
export const MAX_GLASS_TRANSPARENCY = 70
export const DEFAULT_GLASS_BLUR = 18
export const MIN_GLASS_BLUR = 0
export const MAX_GLASS_BLUR = 40

const SUPPORTED_WALLPAPER_TYPES = new Set([
  'image/png',
  'image/jpeg',
  'image/webp',
  'image/avif',
  'image/gif',
])

const DB_NAME = 'myserver-wallpaper'
const DB_VERSION = 1
const STORE_NAME = 'assets'
const ACTIVE_WALLPAPER_KEY = 'active'

export type WallpaperFileInfo = {
  name?: string
  type: string
  size: number
}

export type StoredWallpaper = {
  blob: Blob
  name: string
  type: string
  updatedAt: number
}

export type TerminalTheme = {
  background: string
  foreground: string
  cursor: string
  selectionBackground: string
}

export type GlassStyle = {
  '--glass-alpha': string
  '--glass-fallback-alpha': string
  '--glass-chrome-alpha': string
  '--glass-blur': string
}

function normalizeInteger(value: unknown, fallback: number, minimum: number, maximum: number) {
  if (value === '' || value === null || value === undefined) return fallback
  const parsed = Number(value)
  if (!Number.isFinite(parsed)) return fallback
  return Math.round(Math.min(maximum, Math.max(minimum, parsed)))
}

export function normalizeGlassTransparency(value: unknown): number {
  return normalizeInteger(
    value,
    DEFAULT_GLASS_TRANSPARENCY,
    MIN_GLASS_TRANSPARENCY,
    MAX_GLASS_TRANSPARENCY,
  )
}

export function normalizeGlassBlur(value: unknown): number {
  return normalizeInteger(value, DEFAULT_GLASS_BLUR, MIN_GLASS_BLUR, MAX_GLASS_BLUR)
}

export function glassVariables(transparency: unknown, blur: unknown): GlassStyle {
  const normalizedTransparency = normalizeGlassTransparency(transparency)
  const normalizedBlur = normalizeGlassBlur(blur)
  const alpha = 1 - normalizedTransparency / 100
  return {
    '--glass-alpha': alpha.toFixed(2),
    '--glass-fallback-alpha': Math.max(alpha, 0.86).toFixed(2),
    '--glass-chrome-alpha': Math.max(0.16, alpha * 0.42).toFixed(2),
    '--glass-blur': `${normalizedBlur}px`,
  }
}

export function wallpaperValidationError(file: WallpaperFileInfo): string {
  if (file.size <= 0) return '图片文件为空'
  if (!SUPPORTED_WALLPAPER_TYPES.has(file.type.toLowerCase())) {
    return '仅支持 JPG、PNG、WebP、AVIF 或 GIF 图片'
  }
  if (file.size > MAX_WALLPAPER_BYTES) {
    return `图片不能超过 ${MAX_WALLPAPER_BYTES / 1024 / 1024} MB`
  }
  return ''
}

export function terminalTheme(wallpaperEnabled: boolean): TerminalTheme {
  return {
    background: wallpaperEnabled ? '#00000000' : '#101519',
    foreground: '#e7ebe7',
    cursor: '#e2ad4f',
    selectionBackground: wallpaperEnabled ? '#40505ab8' : '#40505a',
  }
}

function openWallpaperDatabase(): Promise<IDBDatabase> {
  if (typeof indexedDB === 'undefined') {
    return Promise.reject(new Error('当前浏览器不支持本地壁纸存储'))
  }
  return new Promise((resolve, reject) => {
    let request: IDBOpenDBRequest
    try {
      request = indexedDB.open(DB_NAME, DB_VERSION)
    } catch (error) {
      reject(error instanceof Error ? error : new Error('无法打开本地壁纸存储'))
      return
    }
    request.onupgradeneeded = () => {
      const database = request.result
      if (!database.objectStoreNames.contains(STORE_NAME)) {
        database.createObjectStore(STORE_NAME)
      }
    }
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => reject(request.error ?? new Error('无法打开本地壁纸存储'))
    request.onblocked = () => reject(new Error('本地壁纸存储正被其他页面占用'))
  })
}

export async function loadStoredWallpaper(): Promise<StoredWallpaper | null> {
  const database = await openWallpaperDatabase()
  try {
    return await new Promise((resolve, reject) => {
      const transaction = database.transaction(STORE_NAME, 'readonly')
      const request = transaction.objectStore(STORE_NAME).get(ACTIVE_WALLPAPER_KEY)
      request.onsuccess = () => {
        const value = request.result as Partial<StoredWallpaper> | undefined
        if (!value || !(value.blob instanceof Blob)) {
          resolve(null)
          return
        }
        resolve({
          blob: value.blob,
          name: typeof value.name === 'string' && value.name ? value.name : '当前壁纸',
          type: typeof value.type === 'string' ? value.type : value.blob.type,
          updatedAt: typeof value.updatedAt === 'number' ? value.updatedAt : 0,
        })
      }
      request.onerror = () => reject(request.error ?? new Error('读取壁纸失败'))
    })
  } finally {
    database.close()
  }
}

export async function storeWallpaper(file: File): Promise<StoredWallpaper> {
  const record: StoredWallpaper = {
    blob: file,
    name: file.name || '当前壁纸',
    type: file.type,
    updatedAt: Date.now(),
  }
  const database = await openWallpaperDatabase()
  try {
    await new Promise<void>((resolve, reject) => {
      const transaction = database.transaction(STORE_NAME, 'readwrite')
      transaction.objectStore(STORE_NAME).put(record, ACTIVE_WALLPAPER_KEY)
      transaction.oncomplete = () => resolve()
      transaction.onerror = () => reject(transaction.error ?? new Error('保存壁纸失败'))
      transaction.onabort = () => reject(transaction.error ?? new Error('保存壁纸被取消'))
    })
    return record
  } finally {
    database.close()
  }
}

export async function removeStoredWallpaper(): Promise<void> {
  const database = await openWallpaperDatabase()
  try {
    await new Promise<void>((resolve, reject) => {
      const transaction = database.transaction(STORE_NAME, 'readwrite')
      transaction.objectStore(STORE_NAME).delete(ACTIVE_WALLPAPER_KEY)
      transaction.oncomplete = () => resolve()
      transaction.onerror = () => reject(transaction.error ?? new Error('移除壁纸失败'))
      transaction.onabort = () => reject(transaction.error ?? new Error('移除壁纸被取消'))
    })
  } finally {
    database.close()
  }
}
