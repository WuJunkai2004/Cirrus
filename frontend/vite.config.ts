import vue from '@vitejs/plugin-vue'
import tailwindcss from '@tailwindcss/vite'
import { defineConfig } from 'vite'
import { VitePWA } from 'vite-plugin-pwa'

// 开发后端地址；可用 CIRRUS_API_TARGET 环境变量切到 mock server（scripts/mock-server.mjs, 13901）
const apiTarget = process.env.CIRRUS_API_TARGET ?? 'http://127.0.0.1:13900'

export default defineConfig({
  // 嵌入 exe 后以相对路径加载资源
  base: './',
  plugins: [
    vue(),
    tailwindcss(),
    VitePWA({
      registerType: 'autoUpdate',
      // 注册由 src/composables/useAppUpdate.ts 通过 virtual:pwa-register 接管，
      // 不再向 index.html 注入 registerSW.js
      injectRegister: null,
      includeAssets: ['favicon.svg'],
      manifest: {
        name: 'Cirrus',
        short_name: 'Cirrus',
        description: '第三方中国移动云盘（139）桌面级 Web 客户端：文件浏览、上传下载、同步与预览。',
        lang: 'zh-CN',
        dir: 'ltr',
        theme_color: '#6865c6',
        background_color: '#f6f6f9',
        display: 'standalone',
        display_override: ['window-controls-overlay'],
        start_url: '.',
        icons: [
          { src: 'pwa-192x192.png', sizes: '192x192', type: 'image/png' },
          { src: 'pwa-512x512.png', sizes: '512x512', type: 'image/png' },
          { src: 'maskable-512x512.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
        ],
      },
      workbox: {
        navigateFallback: 'index.html',
        globPatterns: ['**/*.{js,css,html,svg,png,ico,woff2}'],
        cleanupOutdatedCaches: true,
      },
      devOptions: { enabled: false },
    }),
  ],
  server: {
    host: '127.0.0.1',
    port: 5173,
    proxy: {
      '/api': {
        target: apiTarget,
        changeOrigin: true,
        // 后端会校验请求来源（防 DNS 重绑定 / CSRF）：浏览器发来的 Origin
        // 是本开发服务器（http://127.0.0.1:5173），转发前改写成代理目标，
        // 否则非 GET 请求会被后端判为跨站写而拒绝。
        configure: (proxy) => {
          proxy.on('proxyReq', (proxyReq) => {
            proxyReq.setHeader('origin', apiTarget)
          })
        },
      },
    },
  },
})
