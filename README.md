# Cirrus — 第三方中国移动云盘（139）Web 客户端

本地运行的 139 云盘网页客户端：**Rust 后端**（[Cnotech/cloud139](https://github.com/Cnotech/cloud139) 的 vendored 补丁版）+ **PWA 前端**（Win11 资源管理器交互 × zashboard 玻璃拟态视觉）。

- 单 exe 交付（前端产物经 rust-embed 嵌入）
- 默认只监听 `127.0.0.1`；可在设置里开启「允许远程连接」（白名单 IP / 域名 + 独立访问密码）
- 多标签页 + 任意递归分屏（左右/上下对开）、拖拽重排
- 完整 PWA：`display_override: ["window-controls-overlay"]`（安装后标题栏与窗口控件融合，同 Win11 Explorer）、离线回退、可安装、自更新

## 快速开始

### 下载

[Releases](https://github.com/WuJunkai2004/Cirrus/releases) 里每个版本都有预编译包，前端已嵌入、解压即用：

| 平台 | 包 |
|---|---|
| Windows x64 | `cirrus-<版本>-win-x64.zip` |
| Linux x64（glibc ≥ 2.39，Ubuntu 24.04 / Debian 13 起） | `cirrus-<版本>-linux-gnu-x64.tar.gz` |
| Linux x64（musl，静态链接，不挑发行版） | `cirrus-<版本>-linux-musl-x64.tar.gz` |
| macOS Apple Silicon（11 起） | `cirrus-<版本>-macos-arm64.tar.gz` |

系统托盘、开机自启、「已安装为应用」只在 Windows 上有，Linux / macOS 上是普通后台进程。macOS 包没有签名与公证，浏览器下载解压后要先 `xattr -d com.apple.quarantine cirrus`。

### 获取 Token

1. 浏览器登录 [yun.139.com](https://yun.139.com)
2. F12 → Network → 任一请求 → Request Headers，复制 `authorization` 的值（`Basic xxx` 整串即可）；或从 Cookie 里复制 `authorization=` 的值
3. 启动 Cirrus 后在登录引导卡里粘贴

> Token 过期前 7 天会自动用 refresh_token 续期（凭据存于 `%APPDATA%\cirrus`）。

### 构建与运行

```bash
# 克隆要带 submodule：git clone --recurse-submodules <仓库地址>（已克隆的：make init）
# 前置：rustc ≥ 1.88（edition 2024）、Node ≥ 20.19（Vite 8 要求）、GNU make
make init                           # 拉 submodule + 安装前端依赖
make webui                          # 产物 frontend/dist（release 会嵌进二进制）
make release                        # 单 exe：target/release/cirrus.exe
./target/release/cirrus.exe         # 默认 http://127.0.0.1:13900（占用自动 +1）
./target/release/cirrus.exe --open  # 启动后自动打开浏览器
# 日常开发用 debug：make webui && make build && ./target/debug/cirrus.exe
```

### 开发模式

```bash
make run                            # 后端（debug 构建运行时读磁盘上的 frontend/dist）
make dev                            # Vite dev server，/api 代理到 13900
# 无后端联调：make mock（13901）+ make dev-mock（5173 → 13901）
```

### 发布新版本

版本号只在 根目录 `Cargo.toml` 的 `version` 里。改成新版本 → commit → push 到 `main`，GitHub Actions 会编译上面四个平台的包并发布到 Releases；版本号没变的 push 不会发布。有平台编译失败时什么都不发，下次 push 自动重来；包没挂齐就中断的，下次 push 会补齐。

## 功能

| 模块 | 能力 |
|---|---|
| 文件 | 浏览（网格/列表、排序、过滤）、新建文件夹、重命名、移动、复制、删除（入回收站）、面包屑/历史导航、固定文件夹、颜色标签 |
| 上传 | OS 拖拽（含整个文件夹递归）、Ctrl+V 粘贴文件、粘贴本地路径直读、按钮选择文件/目录；秒传与分片续传由库内置 |
| 下载 | 任务式（单文件直下、目录自动打包 zip）、传输中心进度/取消、下载到本机文件夹 |
| 预览 | 图片（含缩略图缓存 ≤512px）、视频/音频（Range 流式可拖动）、文本 |
| 图片 | 跨目录聚合的时间线视图，按修改时间倒序分月 |
| 回收站 | 列出（游标翻页）/ 还原到原位置 / 彻底删除 |
| 同步 | 本地 ↔ 云端计划预览（dry-run）、定时 / 文件夹监控、执行与进度 |
| WebDAV | 把云盘暴露成 WebDAV（挂在主服务 `/dav`，没有独立端口），按账号认证与限定根文件夹 |
| 账号 / 远程 | 全局账号（名字 + 密码 + 根文件夹 + 一组权限）、「允许远程连接」（IP / 域名白名单 + 访问密码），远程会话按权限与根受限 |
| 设置 | 明暗主题（跟随系统）、模糊强度、缩略图开关、缓存清理、开机自启、账号登出 |
| 桌面集成 | 系统托盘、单实例、开机自启、PWA 安装与自更新 |

> cloud139 库当前仅支持**个人云**；搜索/分享/家庭云等协议能力上游未提供，本客户端不做。回收站能力来自 `vendor/cloud139` 的本地补丁（上游未实现，见 `vendor/cloud139/README.md`）。

## 安全边界

- 主服务默认只监听 `127.0.0.1`；对外暴露只有一条显式开启的路——「允许远程连接」= 白名单 IP（地址 / CIDR）+ 白名单域名 + 独立访问密码（argon2id）
- 白名单外的来源在连接层直接重置，不回任何 HTTP 字节
- 远程请求一律先过 Basic 认证出身份：**主人**（固定用户名 `admin` + 访问密码）全权限；**账号**（账号名 + 密码）只能访问自己的根文件夹，没有的权限对应接口一律 403，管理类接口（设置 / 同步 / 账号管理）不可用
- WebDAV 挂在主服务 `/dav`，与网页同一道闸门，只认带 WebDAV 权限账号的凭据
- 139 token 不写日志、不进响应；对外暴露是明文 HTTP + Basic，请自行评估（设置页有提醒）

## 架构

```
src/              axum 后端：REST API + SSE 进度 + WebDAV + 远程访问闸门 + 桌面集成
frontend          Vue3 + TS + Vite + Tailwind v4 + daisyUI5 + vite-plugin-pwa
vendor/cloud139   139 客户端库（submodule：fork 的 cirrus 分支 = 上游 + 少量功能提交）
specs/            设计与 API 契约（DESIGN.md）、下一轮计划（NEXT.md）、未来计划（todo.md）
```

进度链路：`Cloud139::with_progress` 工厂 → 任务注册表 → broadcast → SSE `/api/events`（≥250ms 节流）。所有 cloud139 调用经 `spawn_blocking + block_on` 桥接（规避 rustc #102472 Send 泛化问题）。

## 许可证

[MIT](LICENSE)。`vendor/cloud139` 是 [Cnotech/cloud139](https://github.com/Cnotech/cloud139)（MIT）的 fork 的 submodule。
