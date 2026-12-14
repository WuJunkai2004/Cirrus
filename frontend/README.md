# Cirrus Frontend

第三方中国移动云盘（139）Web 客户端前端：Vue 3 + TypeScript + Vite + Tailwind CSS v4 + daisyUI 5 + PWA。

## 启动

```bash
npm install

# 开发（代理 /api → 127.0.0.1:13900 真实后端）
npm run dev

# 开发（连 mock 后端，无真实后端时使用）
npm run mock            # 窗口 1：mock API @ 127.0.0.1:13901
# 窗口 2（Git Bash）：
CIRRUS_API_TARGET=http://127.0.0.1:13901 npm run dev

# 生产构建（vue-tsc 类型检查 + vite build，产物 dist/ 由 rust-embed 嵌入 exe）
npm run build

# 无头浏览器验证（需 mock + dev server 已启动，自动截图 verify-*.png）
npm run verify

# 重新生成 PWA 图标（手写 PNG 编码，无第三方图像依赖）
npm run icons
```

## 结构

```
src/
├── api/            # REST 封装（client/auth/files/downloads/uploads/transfers/sync/system/media/sse）
├── stores/         # pinia：tabs(标签+PaneTree 分屏树)、transfer(SSE)、auth、settings、dialogs、context、toast、ui
├── composables/    # useTitlebarArea（window-controls-overlay 几何）
├── utils/          # path/format/dnd(拖拽递归)/menu(右键菜单项)/
├── components/
│   ├── titlebar/   # 自绘标题栏 = 标签条（WCO 拖拽区、中键关闭、拖拽重排）
│   ├── sidebar/    # 快捷栏（可折叠 220↔56px，底部登录状态卡）
│   ├── explorer/   # FileView/网格/列表/面包屑/分屏树/懒加载缩略图
│   ├── transfer/   # 右下角玻璃 dock（胶囊条 + 任务列表）
│   ├── dialogs/    # 重命名/确认/目录选择器/预览/本地上传确认 + DialogHost
│   ├── views/      # 主页/设置/同步/传输 整页视图
│   └── common/     # 玻璃模态/右键菜单/下拉/Toast
└── assets/styles/  # 玻璃拟态 token（daisyUI light/dark 主题 + blur 全局可调）
```

## 玻璃 token

- `--app-blur`：全局模糊强度（设置页 0~39px 滑杆，存 localStorage，默认 10px）
- `.glass`：`bg-base-100/80 + blur(var(--app-blur))`；`.glass-strong`：`blur(20px) saturate(180%)`（dock/右键菜单/模态）
- 高光阴影 `--glass-shadow`（暗色下 inset 白光减半）；缓动 `cubic-bezier(0.32,0.72,0,1)`
- 主题：`data-theme` + 跟随系统 `prefers-color-scheme`（auto 默认），同步 meta theme-color

## PWA

- `vite-plugin-pwa`，autoUpdate；manifest 含 `display_override: ["window-controls-overlay"]`、192/512 + maskable 图标（`scripts/gen-icons.mjs` 生成）
- workbox `navigateFallback: index.html`；离线时 API 失败有全局 toast 提示
