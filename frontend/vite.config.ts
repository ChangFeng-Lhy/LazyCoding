import { existsSync, readFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { join } from 'node:path'
import vue from '@vitejs/plugin-vue'
import { defineConfig, type Plugin } from 'vite'
import { brandMarkSvg } from './src/brandMark'

const backendPort = process.env.MYSERVER_BACKEND_PORT || '3000'
const envFlag = (name: string) => ['1', 'true', 'yes', 'on'].includes((process.env[name] || '').toLowerCase())
// 本机开发默认 HTTP / WS，避免自签证书每次都要在浏览器里点击“继续”。
// 只有显式设置 MYSERVER_HTTPS=1（且未强制 MYSERVER_HTTP=1）时才启用 HTTPS。
const httpsEnabled = envFlag('MYSERVER_HTTPS') && !envFlag('MYSERVER_HTTP')
const proxyTarget = `${httpsEnabled ? 'https' : 'http'}://127.0.0.1:${backendPort}`
const wsProxyTarget = `${httpsEnabled ? 'wss' : 'ws'}://127.0.0.1:${backendPort}`

function configDir() {
  if (process.env.MYSERVER_CONFIG_DIR) return process.env.MYSERVER_CONFIG_DIR
  if (process.platform === 'win32') {
    return join(process.env.LOCALAPPDATA || join(homedir(), 'AppData', 'Local'), 'myserver')
  }
  if (process.platform === 'darwin') {
    return join(homedir(), 'Library', 'Application Support', 'myserver')
  }
  return join(process.env.XDG_CONFIG_HOME || join(homedir(), '.config'), 'myserver')
}

function devTls() {
  const identity = join(configDir(), 'identity')
  const certPath = join(identity, 'server-cert.pem')
  const keyPath = join(identity, 'server-key.pem')
  if (!existsSync(certPath) || !existsSync(keyPath)) {
    throw new Error(
      `未找到 HTTPS 开发证书：${certPath}。请先启动一次 Rust 服务生成证书，或设置 MYSERVER_CONFIG_DIR。`,
    )
  }
  return {
    cert: readFileSync(certPath),
    key: readFileSync(keyPath),
  }
}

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

export default defineConfig(({ command }) => ({
  plugins: [vue(), brandMarkFavicon()],
  server: {
    host: '127.0.0.1',
    port: 8888,
    strictPort: true,
    https: command === 'serve' && httpsEnabled ? devTls() : undefined,
    proxy: {
      '/ws': {
        target: wsProxyTarget,
        ws: true,
        secure: false,
      },
      '/api': {
        target: proxyTarget,
        secure: false,
      },
      '/ca.crt': {
        target: proxyTarget,
        secure: false,
      },
    },
  },
}))
