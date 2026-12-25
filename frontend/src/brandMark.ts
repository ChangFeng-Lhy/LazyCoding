// 六角·日法阵的小尺寸重绘：把 240 坐标的五层法阵降维成 24 栅格里的
// 外环 + 六芒 + 核心环，供顶栏品牌符号与浏览器标签页 favicon 共用。
export const BRAND_MARK_VIEWBOX = '0 0 24 24'

export const BRAND_MARK_COLORS = {
  amber: '#e2ad4f',
  crimson: '#c25a4c',
  dark: '#1a2125',
} as const

export const BRAND_MARK = {
  outerRadius: 10.2,
  starUp: '12,3.6 19.27,16.2 4.73,16.2',
  starDown: '12,20.4 4.73,7.8 19.27,7.8',
  coreRadius: 2.1,
} as const

export function brandMarkSvg(options: { favicon?: boolean } = {}): string {
  const background = options.favicon
    ? `<rect width="24" height="24" rx="5" fill="${BRAND_MARK_COLORS.dark}"/>`
    : ''
  return [
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${BRAND_MARK_VIEWBOX}" width="24" height="24">`,
    background,
    '<g fill="none" stroke-linecap="round" stroke-linejoin="round">',
    `<circle cx="12" cy="12" r="${BRAND_MARK.outerRadius}" stroke="${BRAND_MARK_COLORS.amber}" stroke-width="1.25"/>`,
    `<polygon points="${BRAND_MARK.starUp}" stroke="${BRAND_MARK_COLORS.crimson}" stroke-width="1.35"/>`,
    `<polygon points="${BRAND_MARK.starDown}" stroke="${BRAND_MARK_COLORS.crimson}" stroke-width="1.35"/>`,
    `<circle cx="12" cy="12" r="${BRAND_MARK.coreRadius}" stroke="${BRAND_MARK_COLORS.amber}" stroke-width="1"/>`,
    '</g></svg>',
  ].join('')
}
