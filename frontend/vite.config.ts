import vue from '@vitejs/plugin-vue'
import tailwindcss from '@tailwindcss/vite'
import { defineConfig } from 'vite'
import { VitePWA } from 'vite-plugin-pwa'

// 开发后端地址；可用 CIRRUS_API_TARGET 环境变量切到 mock server（scripts/mock-server.mjs, 13901）
const apiTarget = process.env.CIRRUS_API_TARGET ?? 'http://127.0.0.1:13900'
// dev 服务器绑定的地址；默认回环。冒烟的「远程会话隐藏本机入口」一节要用第二个 dev 服务器
// 模拟「非本机来源」，以 CIRRUS_VITE_HOST=127.0.0.2 启动（回环别名，不暴露到局域网）。
const host = process.env.CIRRUS_VITE_HOST ?? '127.0.0.1'

export default defineConfig({
  // 嵌入 exe 后以相对路径加载资源
  base: './',
  // 两个 dev 服务器若共用同一个依赖预优化缓存目录会互相覆盖——浏览器加载到两份 pinia，
  // 首屏直接起不来（"no active Pinia"）。默认按 host 分开；并行的多个 dev 用同一个 host 时
  // （如多个 git worktree 各起一个 localhost 的 dev）以 CIRRUS_VITE_CACHE_DIR 再分开。
  cacheDir:
    process.env.CIRRUS_VITE_CACHE_DIR ?? (host === '127.0.0.1' ? 'node_modules/.vite' : `node_modules/.vite-${host}`),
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
        // WebDAV 挂在主服务的 /dav 路径下，SW 不能把直接打开 /dav 的导航回成 index.html。
        // /api 同理：对接口的导航（如隐藏 iframe 里的下载地址）永远该到服务端，不能被应用外壳接管——
        // 被接管时浏览器拿到一份 index.html、下载悄悄落空（出过）。
        // denylist 正则匹配的是「路径 + 查询串」（如 /dav/a/b、/dav?x=1），不是完整 URL；
        // 前缀后面必须是 / 、? 或结尾，避免误伤 /davx、/apix 这类路径。
        navigateFallbackDenylist: [/^\/dav(?:[/?]|$)/, /^\/api(?:[/?]|$)/],
        globPatterns: ['**/*.{js,css,html,svg,png,ico,woff2}'],
        cleanupOutdatedCaches: true,
      },
      devOptions: { enabled: false },
    }),
  ],
  server: {
    host,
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
