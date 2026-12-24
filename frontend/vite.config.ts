import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'

const backendPort = process.env.MYSERVER_BACKEND_PORT || '3000'

export default defineConfig({
  plugins: [vue()],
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
