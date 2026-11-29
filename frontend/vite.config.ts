import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import { resolve } from 'path'
import pkg from './package.json'

export default defineConfig({
  plugins: [vue()],
  define: {
    __APP_VERSION__: JSON.stringify(`v${pkg.version}`),
  },
  resolve: {
    alias: {
      '@': resolve(__dirname, 'src'),
    },
  },
  server: {
    port: 5173,
    proxy: {
      '/reader3': {
        target: 'http://127.0.0.1:7777',
        changeOrigin: true,
      },
    },
  },
  build: {
    outDir: 'dist',
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes('/src/utils/chinese.js')) {
            return 'chinese-convert'
          }
          if (id.includes('node_modules/vue') || id.includes('node_modules/pinia') || id.includes('node_modules/vue-router')) {
            return 'vendor-core'
          }
          if (id.includes('node_modules/axios')) {
            return 'vendor-http'
          }
          // 大型可选依赖（播放器/压缩包）只被动态 import 使用，归入 vendor-misc 会被
          // 首屏 modulepreload 无条件下载。排除它们，让 Rollup 随动态 import 拆成独立懒加载块。
          if (
            id.includes('node_modules/hls.js') ||
            id.includes('node_modules/artplayer') ||
            id.includes('node_modules/fflate')
          ) {
            return undefined
          }
          if (id.includes('node_modules')) {
            return 'vendor-misc'
          }
        },
      },
    },
  },
})
