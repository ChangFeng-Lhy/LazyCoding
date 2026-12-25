import vue from '@vitejs/plugin-vue'
import { defineConfig, type Plugin } from 'vite'
import { brandMarkSvg } from './src/brandMark'

const backendPort = process.env.MYSERVER_BACKEND_PORT || '3000'

// favicon 与顶栏品牌符号共用 src/brandMark.ts 的几何，不单独维护静态副本。
function brandMarkFavicon(): Plugin {
  const svg = brandMarkSvg({ favicon: true })
  return {
    name: 'brand-mark-favicon',
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        if (req.url?.split('?')[0] === '/favicon.svg') {
          res.setHeader('Content-Type', 'image/svg+xml')
          res.end(svg)
          return
        }
        next()
      })
    },
    generateBundle() {
      this.emitFile({ type: 'asset', fileName: 'favicon.svg', source: svg })
    },
  }
}

export default defineConfig({
  plugins: [vue(), brandMarkFavicon()],
  server: {
    host: '127.0.0.1',
    port: 8888,
    strictPort: true,
    proxy: {
      '/ws': {
        target: `ws://127.0.0.1:${backendPort}`,
        ws: true,
      },
      '/api': {
        target: `http://127.0.0.1:${backendPort}`,
      },
    },
  },
})
