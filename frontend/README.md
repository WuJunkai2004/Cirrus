# Cirrus Frontend

Vue 3 + TypeScript + Vite + Tailwind CSS v4 + daisyUI 5 + vite-plugin-pwa 的 PWA 前端，构建产物 `dist/` 由后端 rust-embed 嵌入单 exe。项目与代码约定见根目录 `AGENTS.md`。

## 常用命令

```bash
npm install

npm run dev          # Vite dev server（5173），/api 代理到 127.0.0.1:13900
npm run build        # 类型闸门 + vue-tsc 类型检查 + vite build → dist/
npm run check:types  # 类型严格化闸门（build 与 verify 的第一步，见根 AGENTS.md「类型闸门」）
npm run check:types:selftest  # 闸门的变异自测（改 scripts/check-types.mjs 后必跑）
npm run gen:api        # 改了 Rust 的接口之后跑：重新生成 src/api/contract.generated.ts 与 contract.schema.json
npm run gen:api:check  # 只校验生成物是否最新（verify 的第一步；cargo test 里也有一道）
npm run mock         # 无真实后端时用：mock API @ 127.0.0.1:13901
npm run mock:probe   # mock 对契约的全面体检（改 scripts/mock-server.mjs 或改接口之后跑；自己起临时实例）
#   窗口 2（Git Bash）：
#   CIRRUS_API_TARGET=http://127.0.0.1:13901 npm run dev
npm run verify       # 无头浏览器冒烟（需 mock + dev 已启动）
npm run icons        # 重新渲染 PWA / 托盘的全部图标（改 logo 只改 scripts/render-icons.mjs）

npm run format       # Prettier 格式化（配置在 .prettierrc）
npm run format:check # 只检查不改
```

冒烟需要 mock（13901）和指向它的 dev（5173）同时在线；「远程会话」「账号会话」两节另需各自独立的 mock + dev（用 `CIRRUS_VITE_HOST` 分开依赖缓存），起法见 `scripts/verify-regressions-remote.mjs` 文件头；地址用 `CIRRUS_VERIFY_BASE` / `CIRRUS_VERIFY_REMOTE_BASE` / `CIRRUS_VERIFY_ACCOUNT_BASE` / `CIRRUS_VERIFY_ACCOUNT_DELETE_BASE` 指定，不设则对应节跳过。

`scripts/diag-*.mjs` 是针对真实后端的一次性诊断脚本，不是回归测试；对接真实账号的脚本会写云盘（只落在自建的 `/cirrus-test/`），跑之前先看根 `AGENTS.md`「验证与测试」一节。

## 结构

```
src/
├── api/              # REST 封装 + SSE（统一走 client.ts 的 http）
│   │                 #   接口类型从 api/types.ts 拿：它只重导出 Rust 生成的 contract.generated.ts
│   │                 #   （加几个从生成类型派生的意图类型），不手写任何接口形态；两个生成物不要手改
├── stores/           # pinia：tabs（标签页 + 分屏树）、transfer、session、auth、settings、
│   │                 #   dirs、gallery、syncTasks、dialogs、context、labels、pins、clip、toast、ui
├── composables/      # useTitlebarArea（窗口控件几何）、useAppUpdate（PWA 自更新）等
├── utils/            # path / format / dnd（拖拽递归）/ menu（右键菜单项）/ remote 等
├── workers/          # 后台 Web Worker（上传登记前算 SHA-256 的 hashWorker）
├── components/
│   ├── titlebar/     # 标签条（WCO 标题栏、多标签、拖拽重排）
│   ├── sidebar/      # 导航窗格（页面入口 + 固定文件夹）
│   ├── explorer/     # FileView / 网格 / 列表 / 面包屑 / 分屏树 / 懒加载缩略图
│   ├── transfer/     # 右下角玻璃 dock（任务列表 + 进度）
│   ├── dialogs/      # 弹窗（栈式，见 stores/dialogs.ts）+ DialogHost
│   ├── views/        # 文件 / 图片 / 传输 / 同步 / 回收站 / 设置 整页视图
│   ├── sync/         # 同步任务卡片 / 编辑器 / 计划预览
│   ├── settings/     # 设置页面板（网络 / WebDAV / 账号…）
│   └── common/       # 玻璃模态 / 右键菜单 / 下拉 / Toast
└── assets/styles/    # daisyUI 自定义主题 + Tailwind v4 @theme / 玻璃拟态 token（main.css）
```

外壳布局、弹窗栈、会话身份与权限显隐、样式类（`.cirrus-glass*`，不要用 `.glass`）等约定见根 `AGENTS.md`「前端约定」一节。
