# Cirrus — 第三方中国移动云盘（139）Web 客户端

本地运行的 139 云盘网页客户端：**Rust 后端**（[Cnotech/cloud139](https://github.com/Cnotech/cloud139)）+ **PWA 前端**（Win11 资源管理器交互 × zashboard 玻璃拟态视觉）。

- 仅监听 `127.0.0.1`（安全上下文，浏览器剪贴板粘贴上传可用），数据不出本机
- 单 exe 交付（前端产物经 rust-embed 嵌入）
- 多标签页 + 任意递归分屏（左右/上下对开）、拖拽重排
- 完整 PWA：`display_override: ["window-controls-overlay"]`（安装后标题栏与窗口控件融合，同 Win11 Explorer）、离线回退、可安装

## 快速开始

### 获取 Token

1. 浏览器登录 [yun.139.com](https://yun.139.com)
2. F12 → Network → 任一请求 → Request Headers，复制 `authorization` 的值（`Basic xxx` 整串即可）；或从 Cookie 里复制 `authorization=` 的值
3. 启动 Cirrus 后在登录引导卡里粘贴

> Token 过期前 7 天会自动用 refresh_token 续期（凭据存于 `%APPDATA%\cirrus`）。

### 构建与运行

```bash
# 前置：rustc ≥ 1.88（edition 2024）、Node ≥ 18
npm --prefix frontend install
npm --prefix frontend run build     # 产物 frontend/dist
cargo build --release               # 单 exe：target/release/cirrus.exe
./target/release/cirrus.exe         # 默认 http://127.0.0.1:13900（占用自动 +1）
./target/release/cirrus.exe --open  # 启动后自动打开浏览器
```

### 开发模式

```bash
cargo run -p cirrus                 # 后端（嵌入的是上次构建的前端）
npm --prefix frontend run dev       # Vite dev server，/api 代理到 13900
# 无后端联调：npm --prefix frontend run mock && CIRRUS_API_TARGET=http://127.0.0.1:13901 npm --prefix frontend run dev
```

## 功能

| 模块 | 能力 |
|---|---|
| 文件 | 浏览（网格/列表、排序、过滤）、新建文件夹、重命名、移动、复制、删除（入回收站）、面包屑/历史导航 |
| 上传 | OS 拖拽（含整个文件夹递归）、Ctrl+V 粘贴文件、粘贴本地路径直读、按钮选择文件/目录；秒传与分片续传由库内置 |
| 下载 | 任务式（单文件直下、目录自动打包 zip）、传输中心进度/取消 |
| 预览 | 图片（含缩略图缓存 ≤512px）、视频/音频（Range 流式可拖动）、文本 |
| 同步 | 本地 ↔ 云端计划预览（dry-run）、执行与进度 |
| 设置 | 明暗主题（跟随系统）、模糊强度、缩略图开关、缓存清理、账号登出 |

> cloud139 库当前仅支持**个人云**；搜索/分享/相册/家庭云/回收站还原等协议能力库未实现，故本客户端暂不提供。

## 架构

```
crates/cirrus     axum 后端：REST API + SSE 进度 + 凭据自动续期 + 缓存
frontend          Vue3 + TS + Vite + Tailwind v4 + daisyUI5 + vite-plugin-pwa
DESIGN.md         总体设计与 API 契约
```

进度链路：`Cloud139::with_progress` 工厂 → 任务注册表 → broadcast → SSE `/api/events`（≥250ms 节流）。所有 cloud139 调用经 `spawn_blocking + block_on` 桥接（规避 rustc #102472 Send 泛化问题）。
