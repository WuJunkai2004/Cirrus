# Cirrus — 第三方中国移动云盘（139）Web 客户端

Rust 后端 + PWA 前端的本地第三方 139 云盘客户端。**仅监听 127.0.0.1**（安全上下文，浏览器剪贴板/文件粘贴可用）。

## 目录结构

```
Cirrus/
├── Cargo.toml              # workspace
├── DESIGN.md
├── crates/
│   └── cirrus/             # 主程序（bin + lib）
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs     # 启动、端口、打开浏览器
│           ├── config.rs   # 凭据与设置持久化
│           ├── state.rs    # AppState（cloud139 client、SSE 广播）
│           ├── api/        # REST API 模块（按域拆文件）
│           └── events.rs   # SSE 事件（传输进度）
└── frontend/               # Vue3 + Vite + TS + Tailwind v4 + daisyUI5
    ├── vite.config.ts      # dev 代理 /api → 127.0.0.1
    ├── src/
    │   ├── main.ts / App.vue
    │   ├── assets/styles/  # 玻璃拟态 token（见下）
    │   ├── api/            # 后端 API 封装
    │   ├── stores/         # pinia
    │   ├── components/
    │   │   ├── titlebar/   # 自绘标题栏 + 标签页条
    │   │   ├── sidebar/    # 快捷跳转侧栏
    │   │   ├── explorer/   # 文件浏览（pane、网格/列表、右键菜单、面包屑）
    │   │   ├── transfer/   # 传输管理浮窗
    │   │   └── dialogs/    # 重命名/移动/分享/预览等
    │   └── views/          # 设置、回收站等整页视图
    └── public/             # 图标、manifest 图标
```

构建产物：`frontend/dist` 由 rust-embed 嵌入二进制，单 exe。开发时 Vite dev server 代理 `/api`。

## 后端（crates/cirrus）

- axum + tokio，绑定 `127.0.0.1:13900`（占用则顺延端口或随机，启动时打印 URL）。
- 依赖 `cloud139`（git = "https://github.com/Cnotech/cloud139"）作为库调用，封装为**安全的 REST API**（全部 `/api/*`，JSON）。
- 上传流：浏览器 → POST multipart → 后端流式转发 139；进度通过 SSE `GET /api/events` 推送（transfer_id, bytes, total, status）。
- 下载：`GET /api/files/download?id=` → 302 到 139 直链（或代理流式）。缩略图代理 `/api/thumb`。
- 本地路径上传：`POST /api/upload/local {path}` —— 因为只跑在本机，允许后端直接读本地文件上传（单用户可信模型），UI 需显式确认。
- 凭据持久化到 `%APPDATA%/cirrus/`（dirs crate），不在 URL/日志中泄漏 token。
- 错误统一 `{ code, message }` JSON，HTTP 状态码正确。

## 前端设计规范（Win11 Explorer × zashboard 玻璃风）

### 玻璃 token（源自 zashboard 调研，必须遵守）
- 透明度体系（基于 `--color-base-content`）：边框 `8%`；列表 hover `3%`、active `5%`；分隔线 `8%`；次要文字 `40~60%`。
- 卡面 `bg-base-100/70~90` + `backdrop-filter: blur(10px)`（全局可调，关键面板 `blur(20px) saturate(180%)`）。
- 高光阴影：`box-shadow: 0 4px 16px rgb(0 0 0 / .06), inset 0 1px 0 rgb(255 255 255 / .35), inset 0 0 0 1px rgb(255 255 255 / .06)`。
- 圆角阶梯：控件 `0.625rem`、卡片 `1rem`、dock `1.5rem`、胶囊 `full`。
- 缓动：`cubic-bezier(0.32, 0.72, 0, 1)`，0.2~0.35s；支持 `prefers-reduced-motion`。
- 明暗主题：daisyUI 多主题 + `data-theme` 切换，跟随系统。

### 布局（自上而下）
1. **自绘标题栏**（`display_override: ["window-controls-overlay"]`）：用 `env(titlebar-area-*)` / `navigator.windowControlsOverlay` 让出右上原生窗口按钮区；标签页条嵌在标题栏内（同 Win11 Explorer：标题栏即标签条）。
2. **标签页**：顶部多标签（新建/关闭/切换/拖拽重排），每标签是一个"页面"。**标签页可分屏**：pane 布局为二叉树（水平/垂直分割、可递归任意分割、分隔条可拖、可关闭子 pane、标签可拖入分屏）。根布局为 `tab → paneTree(leaf = FileView)`。
3. **左侧固定快捷栏**：个人云/家庭云切换、主页、图片、视频、文档、音乐、最近、分享、回收站、设置；可折叠为图标模式。
4. **FileView（每个 pane）**：面包屑导航、工具条（新建文件夹/上传/下载/视图切换 网格|列表/排序/搜索框）、多选（点击/Ctrl/Shift/框选）、右键上下文菜单（打开、下载、分享、重命名、移动、复制、删除、属性）、双击进入/预览、拖放上传、**Ctrl+V 粘贴上传**（文件对象或本地路径文本）。
5. **传输浮窗**：右下角 dock 玻璃浮窗，SSE 驱动进度条，可暂停任务列表视图。
6. **预览**：图片/视频/音频/文本模态预览。

### PWA 要求
- manifest：`display: standalone`、`display_override: ["window-controls-overlay"]`、图标 192/512 + maskable、`theme_color`、`file_handlers`（可选）。
- vite-plugin-pwa：precache app shell、`navigateFallback`、离线回退页；处理 `windowControlsOverlay` 几何变化事件。
- `start_url` 指向主页。

## API 契约（REST，/api 前缀，JSON；已按 cloud139 实际能力修订）

cloud139 v4.2.1 实际能力：**仅个人云**；一切操作基于**云端路径**（无文件 ID）；上传需本地文件路径（后端落临时盘再转发）；下载落盘（任务式）；无 搜索/分享/相册/最近/家庭云/回收站还原/配额。凭据 = 浏览器 Cookie `authorization` 值 + refresh_token 自动续期（调用方负责持久化）。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | /api/auth/status | `{logged_in, account, token_expire_time, refresh_due}` |
| POST | /api/auth/login | `{token}`，接受原始 authorization 值或完整 Cookie 串（后端解析出 authorization） |
| POST | /api/auth/logout | 清除凭据 |
| GET | /api/files/list | `?path=/{page}/{page_size}` → `{path,total,items:[{name,kind,size,modified,content_hash}]}` |
| POST | /api/files/mkdir | `{path}`（mkdir_all 语义） |
| POST | /api/files/rename | `{source, target_name, force?}` |
| POST | /api/files/move | `{sources:[], target_dir}` |
| POST | /api/files/copy | `{sources:[], target_dir, allow_file_conflict?}` |
| POST | /api/files/delete | `{path, recursive?}`（移入回收站） |
| POST | /api/downloads | `{remote_path}` → `{task_id}`；文件→临时盘，目录→递归下载后打包 zip |
| GET | /api/downloads/{id} | 流式下发（Content-Disposition），带 Range 支持缓存预览 |
| DELETE | /api/downloads/{id} | 取消/清理 |
| POST | /api/upload | multipart：字段 `path`(远程目录)/`force` + 文件 parts；先落临时盘再后台 cloud.upload |
| POST | /api/upload/local | `{local_path, remote_dir, force?}` 后端直读本机文件上传（需 UI 确认） |
| GET | /api/transfers | 任务列表（active/finished） |
| DELETE | /api/transfers/{id} | 取消任务 |
| GET | /api/events | SSE：transfer 事件 `{id,kind,name,total,processed,confirmed,status,error}`（≥250ms 节流） |
| POST | /api/sync/plan | `{source:{type:local|cloud,path}, dest:{...}, options}` → plan（存 state，返回 plan_id + actions） |
| POST | /api/sync/execute | `{plan_id}` → 后台任务执行，SSE 进度 |
| GET | /api/preview | `?path=`：图片/媒体文件下载到缓存后带 Range 服务（视频拖动） |
| GET | /api/thumb | `?path=`：图片缩略图（下载缓存 + 缩放，可开关） |
| GET | /api/system/info | 版本/端口/缓存目录/凭据状态 |
| POST | /api/system/clear-cache | 清空临时缓存目录 |

后端细节要求：
- `cloud139` 以 **git 依赖 + 锁定 rev（main HEAD，含 v4.2.1 后的上传修复）** 引入。
- 每次操作前检查 `is_token_refresh_due()` → `refresh_token_if_due()` → 原子持久化（tokio Mutex 单飞防并发续期）。
- 进度桥接：`Cloud139::with_progress` 工厂 → 每任务独立 `TransferProgress` 实现 → 更新任务注册表 + tokio broadcast → SSE。
- `ClientError` → JSON `{code, message}` + 正确 HTTP 状态码；凭据 token 绝不进日志/响应。
- rust-embed 嵌入 `frontend/dist`；dist 不存在时给占位保证编译通过。
- tracing 日志 + `tower-http` trace。
