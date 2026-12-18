# Cirrus — Agent 指南

第三方中国移动云盘（139）本地 Web 客户端：Rust（axum）后端 + Vue3 PWA 前端，单 exe 交付。全仓中文（注释、文档、UI 文案、提交信息）。

设计与 API 契约见 `DESIGN.md`，文档可能滞后于代码。冲突时以代码为准：Rust handler > mock > 文档。

## 布局

- `crates/cirrus/` — 唯一的 workspace 成员，纯 bin crate（没有 `lib.rs`）。入口 `src/main.rs`；全部路由集中在 `src/api/mod.rs::router`，每个域一个 handler 文件；共享状态是 `src/state.rs::AppState`。桌面集成（托盘 / 单实例 / 打开窗口 / 开机自启）在 `src/desktop.rs` + `desktop/`，托盘图标资源 `assets/tray-icon.png`（32px 专用版）；`build.rs` 把 `assets/cirrus.ico` 连同版本信息嵌进 exe（仅 Windows；rc 脚本的引号字符串里反斜杠是转义符，路径要写成双反斜杠）；同步任务的持久化 / 调度 / 监控在 `api/sync_tasks.rs` + `api/sync_tasks/`（model / store / run / schedule / watcher / handlers）；选择器 / 下载落盘 / 图片时间线 / 回收站 / 系统信息分别是 `api/{dialog,downloads,gallery,recycle,system}.rs`；主服务的远程访问闸门在 `remote.rs`（连接层白名单 / 连接重置 / Basic 访问密码）+ `api/remote.rs`（设置接口），设置页对应的两张卡是 WebDAV（账号列表）与「远程访问」。环境变量 `CIRRUS_CONFIG_DIR` / `CIRRUS_CACHE_DIR` 覆盖配置 / 缓存目录、`CIRRUS_NO_TRAY` 关掉托盘（多实例、服务器部署、测试实例）。
- `vendor/cloud139/` — 139 客户端库的 vendored 补丁版（上游 5.0，源提交 `554f4a8`），path 依赖且被 `exclude` 出 workspace：根目录 `cargo test` 不会跑它的测试，而 `cargo fmt --all` 会把它一起格式化。相对上游的补丁有三处（回收站接口 `recycle_*`——上游没有、尚未提 PR；`parse_personal_time` 对无时区时间按东八区解析——139 返回北京墙钟，上游按 UTC 会偏 8 小时；`FileItem::for_test`——non_exhaustive 下宿主单测的构造入口），清单在其 `README.md`，改补丁时同步更新。它自己的 `target/` 很大（跑库测试才生成），已 gitignore。
- `frontend/` — Vue3 + TS + Vite + Tailwind v4 + daisyUI5 + vite-plugin-pwa。`dist/` 被 rust-embed 嵌入，已 gitignore。同步任务 / 图片 / 回收站页的 store 与组件：`stores/{syncTasks,gallery}.ts`、`components/sync/`、`components/views/{GalleryView,RecycleView}.vue`；系统通知与安装引导：`composables/{useTransferNotify,useInstallPrompt}.ts`；选择器 / 图片 / 回收站接口封装：`api/{dialog,gallery,recycle}.ts`。`HomeView.vue` 已删除。应用图标（`public/favicon.svg`、`pwa-*.png`、`maskable-512x512.png`，连同后端的托盘 PNG 与 ICO）全部由 `frontend/scripts/render-icons.mjs` 渲染，SVG 路径常量就在脚本里：大尺寸用细节完整的母版，favicon / 托盘用小尺寸优化版；改 logo 只改脚本再重跑，不要手工改位图（`npm run icons` 指向它）。**摆位也要过验收**：渲染前按 alpha 加权重心做光学校正——外框居中为底、重心向画布中心校正 50%（`CENTER_K`），小尺寸版只做横向校正，maskable 刻意只做外框居中，写盘前有「图案外框中心偏离画布 ≤1%」的硬断言（maskable 曾因 `shootMaskable` 少一个花括号整段偏在左上角，一直没人发现）。`--check=1` 打印逐产物摆位表，`--compare` 出三档对照与任务栏贴片。参考图 `logo/a-2.png` 与对照图都在仓库的 `logo/`（已 gitignore），中间文件在系统临时目录。**改完图标后任务栏不会自己换**：Chrome 生成的 `Cirrus.ico` 已是新图，但资源管理器按路径缓存，要重启资源管理器；PWA 要重装或等 Chrome 的更新检查才会重新下载图标。

## 命令

```bash
# 构建：顺序固定。frontend/dist 不存在时 cargo 直接编译失败（rust-embed 要求目录存在，已实测）
npm --prefix frontend install
npm --prefix frontend run build      # vue-tsc -b 类型检查 + vite build → frontend/dist
cargo build --release                # → target/release/cirrus.exe（编译期嵌入 dist）

# 开发联调（两个进程）
cargo run -p cirrus                  # http://127.0.0.1:13900，端口被占用自动 +1（最多 +20）
npm --prefix frontend run dev        # Vite 5173，/api 代理到 13900

# 没有 139 账号时用 mock
npm --prefix frontend run mock       # 127.0.0.1:13901
CIRRUS_API_TARGET=http://127.0.0.1:13901 npm --prefix frontend run dev

# 校验
cargo clippy --all-targets           # 当前零警告，保持
(cd frontend && npx vue-tsc -b)      # 只做类型检查，不产出 dist
```

debug 构建（`cargo run`）在运行时从磁盘读取 `frontend/dist`：改完前端只需 `npm run build`，不必重编 Rust；release 则在编译期嵌入。已打开的窗口会自己换到新版本（见「前端约定」的自更新）：下次获得焦点 / 重新可见 / 每 15 分钟检查一次，安全时自动重载，不用再提醒重开窗口。只有还跑着旧版前端（没有自更新逻辑）的窗口例外，重开一次即可。

## 验证与测试

- 无 CI、无 git hook：Rust 单元测试都是模块内 `#[cfg(test)]` 的脱网测试（纯函数或只碰本机临时目录），覆盖 `guard.rs`（请求来源分类 `classify`、本机规则 `verify_origin`、远程的跨站与免密码静态资源）、`remote.rs`（IP / CIDR 白名单、主机名校验、访问密码与限速）、`webdav/`（多账号认证与分发、OPTIONS 的兜底应答、根目录拼接、根目录保护、云盘适配的换算）、`config.rs`（旧主账号迁移）、`api/webdav.rs` 与 `api/remote.rs`（设置校验）、`api/sync_tasks/`（任务校验与同步护栏）、`api/downloads.rs`（覆盖回滚）、`list_cache.rs`（墓碑）、`api/gallery.rs`、`desktop/`、`main.rs`（监听的在线换绑）等。Rust 改动的门槛是 `cargo clippy --all-targets`（当前零警告，保持）；前端的门槛是 `vue-tsc`（开了 `noUnusedLocals` / `noUnusedParameters`）。
- **Rust 代码保持 rustfmt 格式**：全部源码（含 `vendor/cloud139` 的本地补丁代码）已整体格式化过，没有 `rustfmt.toml`、用默认配置（rustfmt 1.8.0-stable），`cargo fmt --all -- --check` 是干净的。改完 Rust 跑一遍 `cargo fmt --all`，不要手写与它相左的排版。只查不改必须用 `--check`：rustfmt 的 `--files-with-diff`（`-l`）在列出差异文件的同时**会写盘**，不是预览。
- 前端冒烟：先起 mock（13901）和指向它的 dev（`CIRRUS_API_TARGET=http://127.0.0.1:13901`，5173），再 `npm --prefix frontend run verify`（puppeteer-core 驱动本机 Chrome/Edge，找不到时设 `CHROME_PATH`；约 2 分钟，任何一项失败退出码非 0）。除基本界面外，末尾九节是回归（各跑在独立的隐身上下文里，拦截接口成假数据 / 可控延迟）：云端文件夹选择器、侧栏固定项高亮、传输进度显示、叠放弹窗的 Esc 与底层快捷键、上传后自动刷新（系统选择器在用例里固定拦截成假路径，不会弹到桌面）、图片页与回收站页（卡片几何 / 分段筛选 / 月份标题吸顶 / 列头与行对齐 / 选区 / 剩余天数分档；其中「图片页数量胶囊 = mock 的媒体数」一条顺带锁住 mock 的 `/api/gallery` 不再返回空）、WebDAV 账号管理与远程访问设置（`verify-regressions.mjs`）、远程会话隐藏本机入口（`verify-regressions-remote.mjs`）。前端地址可用 `CIRRUS_VERIFY_BASE` 覆盖（默认 `http://127.0.0.1:5173`）——在隔离 worktree 里用别的端口跑冒烟时设它。**第九节需要一个「主机名不是回环名」的前端地址**：再起一个 dev（`CIRRUS_API_TARGET=http://127.0.0.1:13901 CIRRUS_VITE_HOST=127.0.0.2 npx vite --port 5174 --strictPort`，回环别名，不暴露到局域网），跑冒烟时设 `CIRRUS_VERIFY_REMOTE_BASE=http://127.0.0.2:5174`；不设则该节跳过、零计数。**第二个 dev 必须用 `CIRRUS_VITE_HOST` 而不是 `--host`**：`vite.config.ts` 据此把依赖缓存分到 `node_modules/.vite-127.0.0.2`；两个 dev 共用 `node_modules/.vite` 时依赖预优化互相覆盖（`EPERM: rename deps_temp_…`），浏览器加载到两份 pinia，首屏起不来（`no active Pinia`）。写这类用例的两个坑：真实的双击必须是两次按下 / 松开（第二次 `clickCount: 2`），puppeteer 的 `click({ clickCount: 2 })` 不产生 `dblclick`；断言「不出现 0%」要匹配独立的 0%（`100%` 含子串 `0%`）。负向用例故意触发 400 时浏览器会把它记成资源加载失败，接控制台报错要过滤（`wireErrors` 的 `ignore4xx`）。截图落在 `frontend/verify-*.png`，未被 gitignore，提交时别带上。**UI 改版后要跑一遍**——第 8 节的探针文案曾因改版失效，一直没人发现。
- 真实后端需要已登录的 139 账号：凭据在 `%APPDATA%\cirrus\credentials.toml`（首次要在 UI 里粘贴 yun.139.com 的 `authorization`），拿不到就只用 mock。同目录 `config.toml` 默认 `auto_open = true`，每次启动都会弹浏览器，后台运行前改成 `false`。日志级别用 `RUST_LOG`（默认 `info,cloud139=warn`）；缓存目录是 `%LOCALAPPDATA%\cirrus\`。
- `frontend/scripts/diag-*.mjs` 是针对真实后端的一次性诊断脚本，不是回归测试。**对接真实账号的脚本绝不能发「预期会被拒绝」的破坏性请求**（如 `DELETE /`）：服务端一旦没拒绝就是真删。这类断言只写成脱网单测；脚本的写操作只能落在自己新建的临时目录里。`frontend/scripts/diag-webdav.mjs` 是这一原则的范例。
- 三个新 diag 脚本：`diag-sync-tasks.mjs`（同步任务全链路：校验 / 手动 / 预览 / 护栏 / 监控 / 定时；写操作只落在自建的云端与本机临时目录）；`diag-local.mjs`（下载落盘 + 系统选择器；云端只读，写落本机临时目录）；`diag-desktop.mjs`（托盘 / 自启 / 单实例 / 退出）——它会 `--quit` 停掉服务、会改写 `config.toml`、`open` 会拉起窗口，**必须放在所有验收之后跑**，跑完把 `config.toml` 恢复原样。
- `diag-recycle.mjs`（回收站全链路：只读列出 / 参数校验 / 还原回原位 / 彻底删除）：写操作只落在自建的 `/cirrus-recycle-<随机>/`；对回收站的 restore / delete 只针对脚本自己创建、按完整名字找到的那个条目。
- `diag-update.mjs`（前端自更新，只读）：给 `frontend/dist/sw.js` 追加注释制造「新版本」（开始时备份、结束后逐字节恢复，不用重新构建），在无头 Chrome 里验证各种状态下是否重载——空闲时自动重载且只一次；弹窗开着 / 刚按过键 / 焦点在输入框 / 请求在途 / 后台且有请求在途时不重载，条件解除后才重载。改 `useAppUpdate.ts` 的重载判定后跑一遍。
- `diag-upload-refresh.mjs`（上传后自动刷新，真服务）：在无头 Chrome 里对自建的 `/cirrus-refresh-<随机>/` 各做一次粘贴上传与本机路径上传，记录「请求返回 → 云端完成 → 提示 → 目录重新请求 → 文件出现在视图」的时间线，断言完成前没有提示也没有刷新、完成后自动出现且只刷新一次、传输列表只有一行。本机路径上传直接打开确认弹窗，不碰系统选择器。写操作只落在自建临时目录，清理按「id + 完整名字」彻底删除。改 `stores/transfer.ts` 的上传收尾逻辑后跑一遍。
- `diag-views.mjs`（图片页与回收站页，真实服务，**只读** 18 项）：卡片四周 8px、悬停描边与放大、滚动后月份标题 / 列头吸顶、分段筛选的数量、列头与行逐列对齐、回收站的点选 / Ctrl+A / 点空白清空。回收站页只做点选——**绝不按 Delete、不点还原或彻底删除**。改 `GalleryView.vue` / `RecycleView.vue` 后跑一遍。
- `diag-remote.mjs`（主服务「远程访问」全链路，57 项，**自包含**）：用独立的临时配置起一个回环模式的实例（`CIRRUS_CONFIG_DIR` / `CIRRUS_CACHE_DIR` / `CIRRUS_NO_TRAY`，端口 13921，不碰 13900 与真实配置，结束时只杀自己起的那个进程）。接口级：本机不受影响、未开启时非本机请求一律连接重置、设置校验、白名单域名 + Basic、`local_only`、跨站写保护、错密码限速、关闭后恢复重置、重启后设置仍在；无头 Chrome 经两个本地「反向代理」：frp / cloudflared 形态（Host 原样透传）下认证 / SSE / PWA 清单都正常，nginx 默认形态（Host 被改写）拿不到任何内容。**只打回环地址、不弹系统窗口**：实例始终绑 `127.0.0.1`——直接监听公网那一段（按对端 IP 重置）在开发机上验证会弹 Windows 防火墙提示，由脱网单测覆盖。它测的是 `target/debug/cirrus.exe`，与用户实例是同一个文件：构建前先停掉用户的实例，测完重新启动。改 `guard.rs` / `remote.rs` / `api/remote.rs` 后跑一遍。
- `diag-local.mjs` / `diag-clip.mjs` 都假定 `/手机图片` 下有直属文件可以当样本（挑最小的下载 / 复制），该目录没有直属文件时会在挑样本处崩（`Cannot read properties of undefined (reading 'name')`）——这是脚本对账号内容的旧假设，不是后端回归；先确认样本目录，或临时改脚本的样本路径再跑。`diag-webdav.mjs` 不依赖样本目录：它自建一个临时账号（根 = 自建的云端临时目录）跑完全部检查，结束时删账号、恢复 `enabled` / `public` / `port`，并把回收站里自己的条目按运行唯一前缀彻底删掉，绝不碰不是自己建的账号。
- **diag 脚本删临时目录会进用户回收站**：`diag-sync-tasks` / `diag-webdav` / `diag-clip` 清理自己的云端临时目录时，条目进用户的回收站（30 天后云端自动清除）。要么在脚本的 `finally` 里用 `/api/recycle` 按「id + 名字前缀」双重匹配把自己的条目彻底删掉（参考 `diag-recycle.mjs` 的兜底清理），要么至少在汇报里说明留下了多少条——**绝不能**为了省事去清空回收站或按模糊匹配批删。
- **会弹系统对话框 / 原生窗口的测试必须显式开启且有人在电脑前**（对话框直接弹到用户桌面，曾有两个「选择文件夹」框弹给正在用电脑的用户）：`diag-local.mjs` 的选择器段默认跳过，`CIRRUS_DIALOG_TEST=1` 且有人在场才跑。`diag-webdav.mjs` 的公网绑定段同理，`CIRRUS_WEBDAV_PUBLIC_TEST=1` 且有人在场才跑（它会在 `0.0.0.0` 上新开监听，防火墙通知开着时桌面会弹「安全中心警报」）；这个脚本跑起来还会反复重启 13980，用户正用着 WebDAV 时别跑。`diag-webdav.mjs` / `diag-desktop.mjs` 会改写用户的 `config.toml`，跑完要恢复。
- **脱网测试测不出云端行为问题**：上传同步的云端目标目录不存在（库在扫描阶段才报「文件不存在」，生成计划前要先建好目标）、删除成功后父目录列表间歇性滞后（旧列表被缓存 5 分钟、把已删条目重新显示出来）这两个 bug 都是单测全绿、真机才抓到的。同步 / 删除类改动只过单测不算数。

## 后端约定（crates/cirrus）

- **所有 cloud139 调用都必须经 `AppState::blocking`（`spawn_blocking` + `Handle::block_on`）**，包括"轻量"调用：库的 async future 过不了 rustc 的 Send 推断（rust-lang/rust#102472）。闭包只捕获 owned 值；有返回值时给绑定显式标注类型（rustc 1.92 下推断不收敛，参考 `api/auth.rs::login`、`state.rs::fresh_config`）。
- 取客户端用 `state.client().await?`：未登录返回 401，token 临期自动续期（单飞锁 + 落盘）。不要自己 `Cloud139::new`。
- **目录列表缓存**（`list_cache.rs`，TTL 5 分钟）：任何写操作（mkdir / rename / move / copy / delete / upload）成功后必须 `state.invalidate_dirs(...)` 失效受影响目录（父目录 + 目标目录；move 还要含来源自身），否则前端会看到旧列表。同步执行 / 回收站还原后整体 `list_cache.clear()`（墓碑一并清）。`/api/files/list` 的分页只是缓存切片。
- **列表墓碑**（`list_cache.rs` 的 `hide` / `unhide` / `unhide_tree`，60 秒 TTL）：删除 / 移走条目成功后 `hide(父目录, 名字)`；任何会在某目录下创建名字的写操作（mkdir、rename 的新名、move / copy 的目标、上传）要 `unhide`，整目录上传用 `unhide_tree`。原因：云端「移入回收站」成功后父目录列表偶尔滞后，旧列表会被缓存 5 分钟、把已删条目重新显示出来。新加写操作路径照此处理。
- **传输任务**（上传 / 下载 / 同步）固定套路：`register_transfer` → `tokio::spawn` → `attach_handle` → `complete(...)` → `emit_transfer(force = true)`。临时目录用 `register_cleanup` 登记——`Transfer::abort` 不会执行任务体内的清理。进度经 `progress_client` 桥接，SSE 每 250ms 节流。**进度总量的不变量**：`state.rs::make_progress` 按工厂给的文件大小累计任务总量，`progress.rs::FileProgress::new` 必须以同一个大小作为 `expected` 的初值——库随后调 `set_length` 报相同大小时差值才是 0；从 0 起步会让总量翻倍、任务完成后进度条停在 50%（真机抓到过）。成功但有细节的收尾用 `Transfer::set_note()`（快照带 `note` 字段，如「N 项已存在，已跳过」），失败才用 `error`——别把「部分成功」报成失败。
- `POST /api/upload` 把 multipart 落到临时盘就返回 `{task_id}`，真正的云端上传在后台任务里进行，进度走 SSE。
- 静态资源的缓存头在 `api/mod.rs::cache_control_for`，按「文件名带不带哈希」一刀切：带哈希的 `assets/*` 与 workbox 运行时 `workbox-*.js` 是一年 `immutable`，其余一律 `no-cache`——入口文件 `index.html` / `sw.js` / `manifest.webmanifest` 靠它做 Service Worker 的更新检查（曾经是一小时，浏览器一小时内发现不了新版本）；`favicon.svg`、`pwa-*.png`、`maskable-*.png` 这些图标同理，浏览器为 PWA 安装 / 更新下载清单图标走的是 HTTP 缓存而不是 SW，一小时缓存意味着改完图标后一小时内重装 PWA 还会拿到旧图。有单测锁定。
- 错误统一用 `ApiError`（`{code, message}` + HTTP 状态码），handler 返回 `ApiResult<T>`。
- 安全边界不能破：**主服务默认只监听 `127.0.0.1`**，能对外暴露的只有两条显式开启的路——主服务的「远程访问」（下两条：白名单 + 独立访问密码，其余来源连接重置）和 WebDAV 监听（见下节，独立端口、独立凭据）；token 绝不写进日志 / 响应；`/api/upload/local` 直读任意本地路径是刻意的（单用户可信模型，**仅限本机会话**），前端必须显式确认。
- **请求来源分类**（`guard.rs::classify`，纯函数 + 表驱动单测）挂在全部路由上（`api/mod.rs::router`），新加路由自动受保护。三分类：
  - **本机直连** = 对端回环 + Host 是 `127.0.0.1:端口` / `localhost:端口` / `[::1]:端口` + HTTP/1.1 及以上 + **没有任何转发头**（`X-Forwarded-For` / `X-Forwarded-Host` / `X-Real-IP` / `Forwarded` / `Via`）。走原来的 `verify_origin` 三条规则（Host 校验防 DNS 重绑定、非幂等方法带 `Origin` 必须同源、`Sec-Fetch-Site: cross-site` 且非 navigate 的 403），一字不改。「转发头或 HTTP/1.0 不算本机」是刻意的：nginx 默认把 Host 改写成上游地址并用 HTTP/1.0 回源，否则远程请求会伪装成本机请求而免密。
  - **拒绝 → 连接重置，不回任何 HTTP 字节**：远程访问没开、对端 IP 不在白名单、Host 的主机名不在域名白名单。重置在连接层做（`remote.rs`）：对端 IP 不合格的在 accept 后、读任何字节之前 RST；读完请求头才判出的，经每连接的重置标志让 IO 层以 `ConnectionReset` 收场（`SO_LINGER=0`）。axum 中间件只能返回 HTTP 响应，做不到重置——别把 Reject 改回 403。
  - **远程** = 其余通过分类的请求：**一律要 Basic 访问密码**（页面、静态资源、`/api`、SSE 都算；用户名随意，只校验密码；独立的凭据缓存 / 按 IP 限速 / argon2 并发闸，与 WebDAV 的表互不相干），再套适配远程的跨站规则（`Origin` 与 Host 的主机名 + 端口一致即同源，scheme 忽略——TLS 可能在反向代理终结）。唯一的例外是 PWA 清单与图标的 GET / HEAD（`is_public_static`）：浏览器抓清单不带凭据，要密码会让远程站点装不成应用。
  - vite dev 代理靠 `configure` 钩子改写 `origin` 才能通过校验，别删。改规则要同步补单测，并跑 `diag-remote.mjs`。
- **远程访问**（`remote.rs` + `api/remote.rs`，设置在 `config.toml` 的 `[remote]` 段，默认全关）：白名单 IP（地址或 CIDR）+ 白名单域名 + 独立访问密码（argon2id，与 WebDAV 的凭据无关）；`GET / PUT /api/system/remote`。有效监听地址 = 开启且 `listen = public` 时 `0.0.0.0`，否则 `127.0.0.1`；变化时经 `main.rs::serve_loop` 在线换绑——中止旧 serve 任务只会关掉监听套接字，已有连接继续服务完（axum 的连接任务是独立 spawn 的），触发换绑的 PUT 照常拿到应答；换绑失败则监听留在原地址且不落盘。白名单与密码改完立即生效（`RemoteGate` 持 `Arc<RemoteSettings>` 快照，密码变更清凭据缓存）。「白 IP」只对直接公网监听有效：经反向代理 / 穿透时对端永远是代理（本机），**不信任 `X-Forwarded-For`**（可伪造），靠域名白名单 + 密码——所以要把浏览器访问用的域名加进白名单，并让代理原样透传 Host。重置 ≠ 拒绝连接：握手会完成，扫描器看得到端口是开的，只是任何请求都拿不到字节；要连「端口开着」都看不见得靠服务器上的防火墙规则。经代理时对方看到的是代理的行为（nginx 回 502、frp 断开），不是裸的 RST。
- **远程会话禁用依赖本机桌面的接口**（`is_local_only`）：`POST /api/upload/local`、`/api/downloads/local`、`/api/dialog/pick`、`/api/system/open` → 403 `{code:"local_only"}`。前端用 `utils/remote.ts::isRemoteSession`（主机名不是回环名）把这些入口直接隐藏（「不可用的功能直接隐藏」）——新增依赖本机桌面 / 本地路径的接口时两头都要加。
- 缓存目录上限在 `state.rs` 顶部常量：缩略图 512 MiB、预览原图 2 GiB，启动时清一次，新缓存落盘后经 `schedule_cache_trim()` 节流（10 分钟）清理。`trim_dir` 只扫一层（两个目录都是平铺的）；新增落盘缓存目录时要决定是否纳入。
- token 自动续期是**惰性**的：剩余 ≤ 7 天时，下一次 `state.client()` 才用 refresh token 换新并落盘，没有后台定时器；refresh token 在旧 token 过期后仍可用。
- `state.settings` 是 `RwLock<AppSettings>`：改设置一律走 `state.replace_settings()`（先落盘再更新内存），只改内存会与 `config.toml` 脱节。**读锁的克隆必须先绑定成局部变量再传进去**：把 `settings.read()` 写进它的实参，守卫会活到语句结束、与内部写锁自锁，之后所有读设置的请求全部挂起（真机上开一次 WebDAV 就把整个服务锁死过）。
- 系统选择器（`api/dialog.rs`）：`POST /api/dialog/pick` 弹的是模态系统对话框、**出现在用户桌面上**，请求挂起直到选择或取消；全进程同一时刻只允许一个（第二个请求 409），取消返回 `{paths: []}`。
- 下载落盘（`api/downloads.rs::local`）：`POST /api/downloads/local {paths, local_dir, overwrite?}` → `{task_id}`。同名默认跳过并以备注收尾；覆盖 = 旧目标改名挪开（`.cirrus-old-*`）→ 下载 → 就位 → 删旧副本，失败回滚改回原名；恢复失败会留下 `.cirrus-old-*`（有 warn 日志）。
- 回收站（`api/recycle.rs`）：`GET /api/recycle?cursor=&limit=`（默认 100、**上限 100**——云端限制每页 1~100 条，超出直接报错——真机实测 `pageSize=101` 返回业务码 04000002「分页显示数量最小限制1，最大限制 100」）、`POST /api/recycle/restore {ids}`（还原到删除前原位置）、`POST /api/recycle/delete {ids}`（彻底删除，不可恢复）；`ids` 非空且 ≤ 100。回收站条目只有名字，**不带路径、没有开头的斜杠**，还原 / 删除都按 `id`。没有「清空回收站」接口（调研只找到官方前端一个来源，刻意不做）。
- **同步任务护栏**（`api/sync_tasks/`，脱网单测锁定，不可破）：自动执行（定时 / 文件夹监控）永不删除；手动镜像删除在来源为空或来源目录不存在时不出手（整次 skipped）；保存时拒绝「镜像删除 + 云端根目录 / 盘符根」；文件夹监控只支持上传方向；上传方向生成计划前先确保云端目标目录存在（`run.rs::ensure_cloud_target`）；每次同步运行结束整体 `list_cache.clear()`。
- 桌面集成（`desktop.rs`）：单实例——首选端口被占时探测 `/api/system/info`，应答是 Cirrus 就通知它打开窗口后本进程退出（**换新 exe 前必须先杀旧进程**，否则新进程静默退出）；release 无控制台（`windows_subsystem = "windows"`）；日志在 `<cache_dir>/logs/cirrus.log`（每次启动截断）；CLI `--open` / `--hidden` / `--quit`；`POST /api/system/open` 优先启动 PWA 快捷方式（系统会聚焦已有窗口），找不到才开浏览器；托盘 / 自启等 Windows 能力失败只降级，不影响主服务。退出：`/api/events` 的 SSE 流在收到退出请求时主动结束（无限流不断开，优雅关闭会一直等它、进程退不出去），`shutdown_signal` 另有 5 秒看门狗线程兜底强退。
- **托盘左键一次手势（单击 / 双击 / 连点）只打开一次**（`desktop/tray.rs::ClickGesture`，脱网单测锁定）：托盘库 tray-icon 0.24 的窗口类没注册 `CS_DBLCLKS`，Windows 根本不发 `WM_LBUTTONDBLCLK`，双击在事件层就是两组 `Click{Down}` / `Click{Up}`，与两次单击无法靠事件序列区分——只能按系统双击时长（`GetDoubleClickTime`）做时间窗口：距上一次左键松开不足窗口的按下算同一次手势。打开窗口 / URL 拉起的 `cmd` 必须带 `CREATE_NO_WINDOW`：主程序没有控制台，否则每次单击托盘都会闪一个黑框。
- **PWA 检测只认真正的 PWA 启动快捷方式**（`desktop/shortcut.rs`，两层判定从严）：路径上排除任何 `Startup` 目录（「开机自启」的快捷方式也叫 `Cirrus.lnk`、落在开始菜单 `Programs\Startup\` 下，而搜索根就是 `Programs`——曾把它当成 PWA，双击托盘启动的是又一个 cirrus.exe，调试版闪控制台，新实例再请旧实例开窗口，循环拉起、窗口永远开不出来）；再用 COM（`IShellLinkW`）读目标：必须存在、不能是本程序自己的 exe、得是浏览器应用模式启动器（`chrome_proxy.exe` / `msedge_proxy.exe` / 带 `--app-id=`、`--app=` / `explorer.exe shell:AppsFolder\…`）。拿不准一律当「没装」——`open_window` 回退到浏览器，`app_installed` 为 false。新增会拉起本程序的快捷方式时别放进搜索根，或同步更新判定。

## WebDAV 服务（`crates/cirrus/src/webdav/`）

独立监听（默认 13980）+ Basic 认证，把云盘以 WebDAV 暴露出去，设置页可开、可选监听 `0.0.0.0` 供公网访问。协议交给 `dav-server` crate，我们只写适配。模块：`mod.rs`（监听启停、中间件）、`auth.rs`（认证、校验缓存、限速）、`fs/`（云盘 → WebDAV 文件系统）；设置接口在 `api/webdav.rs`。

- **这个监听上只有 WebDAV 处理器**：没有静态资源、没有 `/api`、不挂 `guard.rs`（对端不是浏览器，Host 校验会把它拦掉）。别往 `build_router` 里加别的路由。
- **中间件 `harden` 是防事故的，别删**：dav-server 删目录的方式是自己递归遍历、逐个子项调文件系统删、出错只跳过，而且对根目录没有保护——`DELETE /` 曾真的把用户云盘当空目录开始清。所以：目标是根目录（或 COPY / MOVE 的 Destination 是根目录）的非只读请求直接 403；所有 DELETE 改写成 `Depth: 0`，dav-server 就只调一次 `fs.remove_dir`，整个文件夹由一次云端调用进回收站（还原时也是一个整体）。路径是否指向根目录用 dav-server 自己的 `DavPath::new` 判断，规则与它一致。
- 认证：argon2id 校验，成功后凭据的带键摘要进 5 分钟缓存（不存明文），每个请求不必重算；同一 IP 10 分钟内失败 10 次封 10 分钟；全局最多同时 8 个 argon2，拿到名额后复查封禁——否则并发的错误密码能把 CPU 吃光。认证必须发生在读请求体之前。日志里不出现凭据。
- **账号（没有主次之分）**：`[webdav]` 只有 `enabled` / `public` / `port`，登录账号全在 `[[webdav.users]]`（名字 + 密码 + 根文件夹 + 只读），`root` 为 `/` 的就是全盘账号。旧配置顶层的 `username` / `password_hash` / `read_only`（主账号）读入时折算成一条根为 `/` 的账号（两个凭据字段都非空才折算、与现有账号重名则跳过），文件里还留着旧键就在 `load_or_create_settings` 里写回一次——新代码写出的配置里不许再出现这三个键。不变量「开启 ⇒ 至少一个账号」由两处把守：`PUT /api/system/webdav` 在开启且账号数为 0 时 400；开启状态下 `DELETE /api/system/webdav/users/{id}` 删最后一个账号时 400（要先关服务再删）。`AuthState` 按用户名解析出账号 id 放进请求扩展，分发层按 id 选该账号的 `DavHandler`（`handlers_for`：每个账号一个，文件系统带各自的根前缀 `fs::join_root`，只读账号用 `WEBDAV_RO` 方法集——在协议层就没有写方法）。**查不到 id 的非 OPTIONS 请求一律 401，绝不回退到兜底处理器**。`harden` 在分发层之上，对每个账号就是它自己的根文件夹。账号 id 重复 / 为空、用户名重复（大小写不敏感）、哈希损坏时拒绝启动。管理接口 `POST / PUT / DELETE /api/system/webdav/users[/{id}]`（名字大小写不敏感唯一、root 归一化并拒绝点段、上限 64），增删改后重启监听即时生效；`PUT /api/system/webdav` 只管 `enabled` / `public` / `port`、不感知账号（请求里多出来的旧字段被忽略）。WebDAV 端口本身没有白名单 / 连接重置那一套，靠各自的密码 + 限速。
- **OPTIONS 一律免凭据，全部落到兜底处理器**（`capability_handler`，没有「已认证的 OPTIONS」）。它挂着占位文件系统 `PlaceholderFs`：任何路径都报「已存在的目录」，只是为了让 dav-server 算出 `Allow`；其余方法一律拒绝、拿不出任何内容。所以应答与路径是否存在、与账号都无关——根路径 `Allow: OPTIONS,PROPFIND,COPY,LOCK,UNLOCK`，其它路径再多 `MOVE,DELETE`（`DAV` / `MS-Author-Via` 头由 dav-server 照常给出）。旧版兜底挂的是主账号的真实云盘，等于不用登录就能按路径探出任意路径是否存在；**别把兜底换回带真实文件系统的处理器**，也别给它挂 `FakeLs` 之外的任何真实东西。
- 云端接口的语义决定了适配层的写法，改 `fs/` 前先知道：
  - 下载公开接口只有「落盘」一种，流式读取走 vendored 补丁 `Cloud139::open_file(remote, range)`；读文件是「按位置开一条流、顺序读复用、`seek` 变位才重开」。`read_bytes` 出错必须返回 `Err`，**绝不能返回空块**——dav-server 把空块当「文件被截断」会补零发给客户端。
  - 上传只接受本地路径、以本地文件名作云端名：PUT 先落到 `uploads_dir/<uuid>/<目标名>`，`flush()` 才上传；覆盖已有文件 = 先把旧的移入回收站再上传；`flush()` 是唯一提交点，中途断开靠 `Drop` 清暂存。
  - 复制 / 移动是「按 ID 搬进目标目录」的云端任务：**名字不变**，复制还是异步完成的。所以带改名的 COPY 得经本机中转（下载再上传），带改名的跨目录 MOVE 得先改名再移动。
  - 所有删除都进回收站；没有对云端任意路径的直接「彻底删除」（只有回收站条目可按 `id` 彻底删，见 `api/recycle.rs`）；不要为临时用途建目录（删掉也会进回收站）。
- 公网模式是明文 HTTP + Basic 认证（用户已知情），界面上有一句提醒。真要从外网访问还需要路由器端口映射，程序管不了。

## 前端约定（frontend/src）

- 没有 vue-router：整页视图由 `stores/ui.ts` 的 `view` 切换，只有 files / gallery / transfer / sync / recycle / settings（「主页」已去掉）；标签页 / 分屏是 `stores/tabs.ts` 里的 `PaneTree`（二叉树，leaf = 一个 `FileView`），URL 始终不变。打开即进「个人云」，并按 localStorage 的 `cirrus.session_tabs` 恢复上次标签页位置（每个标签只还原第一窗格的路径，分屏结构不恢复）。弹窗和右键菜单都通过 store 打开（`stores/dialogs.ts`、`stores/context.ts`），由 `App.vue` 全局挂载的 `DialogHost` / `ContextMenu` 渲染。
- **弹窗 store 是栈**：`open` 入栈、`current` 是栈顶的 getter、`DialogHost` 逐层渲染（后开的盖住先开的，比如在「添加账号」对话框上叠开「选择云端文件夹」），Esc 由 `GlassModal` 的 `modalStack` 逐层关。`dialogs.close()` 弹的是**当时**的栈顶——按钮 / Esc 这类从栈顶发起的调用用它；**异步操作做完后的收尾必须写 `dialogs.close(props.req)`**（只关自己那一层，已不在栈里就什么都不做）：操作在途时这层弹窗可能已被 Esc 关掉、栈顶换了人，弹栈顶会误关别的弹窗（五个弹窗组件的提交收尾都是这么写的）。监听「某个确认框被取消」同理盯住那个请求是否还在 `dialogs.stack` 里，不要看 `current` 是否为空。
- **远程会话没有本机桌面**：`utils/remote.ts::isRemoteSession`（主机名不是回环名）为真时，依赖系统选择器 / 本机路径的入口（「下载到…」「上传文件」「上传文件夹」、本机路径的粘贴与拖入、同步编辑器的本机文件夹「选择」按钮）一律 `v-if` 不渲染——后端对这些接口一律 403 `local_only`。浏览器自己的文件上传、普通下载、内部剪贴板不受影响。新增这类入口时两头都要处理。
- API 封装在 `api/*.ts`，统一走 `api/client.ts` 的 `http`：非 2xx 自动弹 toast，409 冲突不弹、交给调用方处理。传输进度只来自 SSE `/api/events`（`stores/transfer.ts`）；同步任务的运行也出现在这份普通任务列表里（不再有单独的 `syncState`），任务快照的 `note` 是「成功但有细节」的备注，界面已展示（`TransferView.vue` / `TransferDock.vue`），SSE 归一化（`api/sse.ts::normalizeEvent`）也映射了它。业务请求一律经 `http`：它维护在途计数（`apiInFlight()`），前端自更新靠它判断「有请求没跑完，先别重载」——绕开它直接 `fetch` 的请求不计入（目前只有 `PreviewModal.vue` 的文本预览，而弹窗开着时本来就不重载）。
- 任务行的进度显示统一走 `stores/transfer.ts::transferProgress`（传输页与传输坞共用）：已成功结束的一律按 100%；终态且 `total <= 0`（如整次没有内容需要传输的同步——刷新后 `GET /api/transfers` 里就是 `0 / 0`）不画条、不显示百分比和字节数，**绝不能显示成 0%**。
- 同步页（`SyncView.vue`）：任务列表与运行态在 `stores/syncTasks.ts`（进行中的运行按视图的 `run_task_id` 映射 SSE 进度），卡片 / 编辑器 / 计划预览是 `components/sync/` 的展示组件。
- 图片页（`GalleryView.vue`）：`stores/gallery.ts` 一次拉全量媒体、按修改时间倒序分组月份（60 秒去重，刷新按钮强制重拉）；月份分节用 `content-visibility: auto` 跳过视口外渲染，缩略图复用 `ThumbImg`。**形态是「工作区类」视图**：整页一张悬浮玻璃卡（`h-full p-2 pt-0` + `section.cirrus-glass rounded-2xl`，四周各离标题条 / 窗口边 8px，与 files 视图的卡面同一套），卡内 = 固定页头（52px：标题 + 数量胶囊 + 分段筛选 + 刷新）+ 滚动区。分段筛选（全部 / 图片 / 视频）的状态在 store 的 `filter` 里（切走再回来保留），`months` / `indexOf` / 预览的 `list` 全部基于筛选结果——预览翻页只在当前筛选内翻。格子保持统一方形裁切（瀑布流需要后端给出图片尺寸，Chrome 也没有原生 masonry，刻意不做）；悬停 = 图片放大 + 内描边变主题色 + 投影，**不要用变淡**（像禁用态）。首次加载是骨架屏（与正式网格同一套列模板，加载完不跳版）。
- 回收站页（`RecycleView.vue` + `api/recycle.ts`）：游标翻页；还原 / 彻底删除按后端上限 100 个一批顺序发，成功的 id 才从列表移除，还原后 `tabs.bumpRefresh()`；彻底删除复用现有 `ConfirmDialog`（`dialogs.open({kind:'confirm', danger:true})`，文案「彻底删除 N 项？」／「无法撤销。」）；条目没有路径，图标用 `KindIcon`、**不用 `ThumbImg`**；侧栏「回收站」在「同步」与「设置」之间。形态与图片页同一套（悬浮玻璃卡 + 固定页头 + 滚动区）：带吸顶列头的表格（名称 / 大小 / 删除时间 / 剩余，列头 / 行 / 骨架共用 `.recycle-grid` 一套列模板），有选中项时页头多一枚「已选 N 项」胶囊；剩余天数做成胶囊按 `remaining_days` 分档（`null` 显示「—」、> 7 灰、1~7 警示色、0 显示「今天」用错误色）。键盘快捷键挂在滚动容器上（`tabindex="0"`）；点空白清空选区走 `onListClick`——行列表有包裹层，`click.self` 点不到内边距。
- **两页共同的吸顶规矩**：滚动区**不要给上下 padding**（留白放在月份节 / 行列表上），否则吸顶条上方会漏出一条滚过的内容；吸顶条（月份标题 / 列头）的底色用 `--app-glass-strong-alpha` 而不是卡面的 `--app-glass-alpha`——它在卡面之上、下面就是滚过的缩略图 / 行，卡面那个透明度盖不住。
- 两个 composable：`useTransferNotify`（任务从进行中变终态时合并发一条系统通知，仅页面不可见、设置开启且已授权时发）；`useInstallPrompt`（接住 `beforeinstallprompt` 事件，设置页「安装应用」用）。
- 目录缓存有两层：后端 TTL 缓存 + 前端 `stores/dirs.ts`（60s stale-while-revalidate）。任何写操作后调用 `tabs.bumpRefresh()`，所有 `FileView` 才会强制走网络。**上传例外**：`POST /api/upload`（`/local`）返回只代表本地服务收下了文件，云端上传在后台任务里继续——不要再在 POST 返回处提示完成或刷新目录。发起上传时先在 transfer store 登记待认领槽位，响应带回 `task_id` 后交接（`adoptUpload` / `claimUploadTask`；SSE 广播先于响应到达也一样合并），全程任务只剩一行、id 是后端的。「上传完成 / 失败」提示与 `bumpRefresh()` 只由**实时终态事件**触发（页面加载的历史重放 `live = false` 绝不触发），统一走 500ms 合并窗口：多任务并发完成合并成一次提示 + 一次刷新，失败带原因，取消不弹提示但同样刷新（多文件上传可能传了一半）。新增上传入口照此接线；同步任务（`kind = sync`）刻意没纳入（定时同步空跑会周期性刷新）。
- `FileView` 里**条目的完整路径一律按 `entriesDir` 算，不要用 `state.path`**：进入没缓存的目录时旧列表会留在屏上直到新列表返回（只有 `entries` 为空才转圈），这期间 `state.path` 已是新路径，按它拼路径会让旧目录的颜色标签 / 缩略图瞬间丢失。`load()` 只认最后一次发起的请求（`loadSeq`），连续导航时先发后到的响应直接丢弃。「当前目录」语义的操作（新建、粘贴目标、上传目标、空白处落点）仍用 `state.path`。
- 「选择云端文件夹」（`components/dialogs/PickerDialog.vue`）与 `FileView` 同一套规矩：**单击 = 选中、双击 = 进入**；行的完整路径只按 `entriesDir`（列表实际所属目录）拼，`goTo` 是唯一导航入口（带 `loadSeq`，先发后到的响应丢弃），加载中列表整段替换成加载提示、旧行不在 DOM 里。曾因「单击改路径 + 双击再按当前路径拼一次」把路径拼成 `/A/A/A`。侧栏固定项（`PinnedList.vue`）只在窗格路径与它**完全相等**时高亮，在它的子目录下不高亮。
- 缩略图经后端代理 `/api/thumb?path=&v=<size>-<modified>`（`ThumbImg.vue`），版本参数用于在文件变化时击穿浏览器缓存。
- 样式：主题与组件类都在 `assets/styles/main.css`（daisyUI 自定义 light / dark 主题 + Tailwind `@theme` / `@utility`）。玻璃卡面用 `.cirrus-glass` / `.cirrus-glass-strong`，**不要用 `.glass`**（与 daisyUI 自带类同名冲突，`frontend/README.md` 里的 `.glass` 是旧名）；复用 `.icon-btn`、`.menu-item`、`.nav-item`、`.file-item` 等现有类。视觉 token 见 `DESIGN.md`「前端设计规范」。
- **改接口要三处同步**：Rust handler → `api/types.ts` → `scripts/mock-server.mjs`。mock 是手写的，可能与真实后端有偏差（上传接口曾返回 `{received}` 而真实后端是 `{task_id}`，已对齐；`/api/gallery` 曾因 `for (const it of list)` 遍历的是 `Map` 而一直返回空，图片页在 mock 下永远是空态，没人发现）。以 Rust handler 为准。mock 的 `/api/thumb` 返回按 `path` 哈希出确定色相的 SVG 占位图；`CIRRUS_MOCK_RICH=1` 时额外种入 `/相册` 下跨 7 个月的 84 个媒体文件（不设时种子树不变，冒烟脚本依赖这一点）——要看的图片页有多月份分节时用。设置页用到的 `/api/system/webdav`（含 `users`）、`/api/system/webdav/users*`、`/api/system/remote` 在 mock 里都有一份，校验规则照 Rust handler 抄（改后端校验时同步）。
- **外壳**（Edge / Win11 式）：`App.vue` 左右两栏。**侧栏在任何视图都贴窗口左缘、通到上下边、不带外边距**（左边不能露出背景条），只 `transition-[width]`（缩起 / 展开照旧动画）。侧栏右侧的规矩按视图分两种：files 视图右侧是一张连续玻璃卡（`TitleBar` + `FilesWorkspace`），卡面四周留 8px——含与侧栏之间那道空隙，是悬浮的样子；其他视图（图片 / 传输 / 同步 / 回收站 / 设置）的标题条紧接侧栏右缘、顶部与右缘贴窗口边、不留空隙。不要给侧栏或非文件视图的标题条加外壳外边距。标题条下面的内容分两类：图片 / 回收站是四周 8px 的悬浮玻璃卡（工作区类，见下文两条）；传输 / 同步 / 设置是 `p-4` 里居中的窄卡（文档类）。侧栏顶部 `titlebarHeight` 高度是拖拽区（放侧栏开关和应用名）。侧栏是一条**固定的图标列**（`.nav-icon` 槽，中心距侧栏左缘 28px；缩起态栏宽 56 = 2×28，正好是展开态左缘那一条）：展开 / 缩起只决定是否露出文字，图标横竖都不位移；展开态「缩起」按钮在标题行右端（logo 对齐图标列、应用名对齐标签列），标签列（导航 / 固定 / 「已固定」/ 底部账号）左缘统一；缩起态在「已固定」的位置留一行高并画分隔线。新加侧栏条目必须把图标放进 `.nav-icon` 槽、文字对齐标签列，否则两态又会对不齐。files 视图的连续玻璃卡里，激活标签靠 `.tab-pill.active` 的 `z-index: 1` 盖住标签条底部的 1px 分隔线、与内容连成一体。
- `useTitlebarArea().controlsInset` 是标签条右侧给原生窗口按钮预留的宽度。**只有 `navigator.windowControlsOverlay.visible` 为真才采信 `getTitlebarAreaRect()`**——普通标签页里它返回全零矩形而不是 null（曾把标签条挤成 0 宽）。另有 40% 窗宽上限兜底。
- 每个 `FileView` 是三行头部：地址行（导航按钮 + `Breadcrumb.vue` 地址栏，点击空白或 Ctrl+L 可直接输入路径，同时也是拖放落点）+ 命令栏（`CommandBar.vue` 只接 props / 发 emit，动作全部在 `FileView.vue` 里执行）。新的窗格操作放进命令栏，不要退回「一行图标堆」。
- 命令栏的所有操作默认平铺，没有固定的「更多」菜单。宽度不够时先只留图标（容器查询 ≥ 63rem 才显示文字，即全部按钮带文字的实测宽度加余量），仍放不下才从右往左收进「更多」。判定在 `CommandBar.vue::relayout`：按实测宽度算，项的显隐直接写 `hidden` 属性（不走响应式），带子菜单的项标了 `data-cb-keep`、永远留在栏上。新加按钮要带 `data-cb-item`，并在「更多」里加对应的 `v-if` 项。「更多」必须和项列表是并列的弹性子项——排在项列表末尾的话，极窄时它自己会被挤出可视区。
- 右键菜单统一走 `utils/menu.ts` 的 `MenuItem`：固定宽度的前置图标位（没图标也留空，保证文字对齐），行尾只放勾选和子菜单箭头；二级菜单用 `children`，弹出 / 翻转 / 保持打开由 `ContextMenu.vue` 负责。菜单行和色板都由 `MenuList.vue` 渲染，**样式要放在渲染它的组件的 scoped 块里**——`ContextMenu.vue` 的 scoped 选择器匹配不到 `MenuList` 内部元素（拆组件时色板样式曾因此整组失效，「无颜色」块变成透明圆）。子菜单定位按父面板边缘算，不能按行边缘算（面板有内边距）。
- 三个 localStorage 小 store：`stores/labels.ts`（文件夹颜色标签，路径 → 颜色键）、`stores/pins.ts`（固定到侧边栏）、`stores/clip.ts`（Explorer 式内部剪贴板，仅会话内）。**任何重命名 / 移动 / 删除云端条目的新代码路径都必须调用 `labels.repath` / `pins.repath` 或两者的 `removeTree`**，否则标签和固定会指向失效路径。
- Ctrl+V 的优先级：系统剪贴板有文件 → 上传；否则内部剪贴板有内容 → 内部粘贴（copy = 复制，cut = 移动）。浏览器只在系统剪贴板有可读内容时派发 `paste`，所以 `FileView` 在 keydown 里用短超时兜底，两者不能只留其一。
- 窗格快捷键只在 `FileView` 根节点（`tabindex="0"`）有焦点时生效。从 FileView 子树之外（如侧栏固定项）触发导航后要把焦点移回目标窗格，否则 Ctrl+C / Delete 无效。
- 玻璃的模糊度 / 透明度是设置页的两个旋钮：`settings.apply()` 写 `--app-blur`、`--app-glass-alpha`、`--app-glass-strong-alpha`、`--app-glass-split`。`.cirrus-glass*` 一律用变量，不要写死百分比。
- 账号状态由 `auth.refresh(true)` 静默刷新（10 分钟一次 / 回到窗口 / 进设置页），token 自动续期后界面上的到期时间才会更新。
- **弹窗栈**（`components/common/modalStack.ts`）：`GlassModal` 打开时入栈、关闭即出栈，Esc 只关栈顶那一层（每个弹窗各自监听 window 的 keydown，同一次按键全都会收到，靠栈判定谁在最上面）。弹窗开着时底下的视图要让出快捷键：`FileView`（keydown 与系统粘贴入口）、`RecycleView` 的键盘入口开头都有 `hasOpenModal()` 守卫——双击文件行打开预览后焦点仍在窗格根，不守卫的话 Esc 会顺手清空选区、Delete / Ctrl+C / Ctrl+V 照常生效。`TitleBar` 的标签页快捷键**刻意不守卫**：提前返回而不 `preventDefault`，Ctrl+W 会漏给浏览器关掉整个窗口。
- **前端自更新**（`composables/useAppUpdate.ts`，`App.vue` 挂载）：注册走 `virtual:pwa-register`（`vite.config.ts` 里 `injectRegister: null`、`registerType: 'autoUpdate'`），加载时 / 每 15 分钟 / 重新可见与获得焦点时 `registration.update()`；新 SW 激活（`onNeedReload`，不提供这个回调时插件默认无条件 `location.reload()`）后只在安全时机重载：没有弹窗与右键菜单、焦点不在输入控件、没有进行中的传输、没有在途 API 请求，且距最近一次 keydown / pointerdown / pointerup / paste 满 3 秒（点「确定」之后才发出的请求、回车提交的重命名不能被打断）；页面在后台时只要没有浏览器端上传和在途请求就直接重载。不安全就挂起，由 store 变化、可见性 / 焦点变化和一次性定时器补判断，不做高频轮询；重载前在 sessionStorage 留标记，30 秒冷却防重载循环。dev 下 `devOptions.enabled` 为 false，没有 SW。改完前端不用再提醒用户重开窗口。

## 界面文案原则（用户明确要求）

- **能不说就不说**：菜单、按钮、输入框占位文字只写功能名。不要括号补充说明，不要解释「切换后的效果」，不要在界面上标快捷键（按钮的 `title` 也只写功能名）。快捷键功能照常实现，只是不写出来。
- 需要表达状态时用勾选 / 禁用 / 图标，不用文字解释。toast 里的结果提示除外。
- **不可用的功能直接隐藏**：后端或库不支持的能力（如分享）不要用置灰项占位。菜单保持精简，用户认为没必要的入口（「移动到」「复制到」）已拿掉——拖拽和剪贴板仍能完成同样的操作。按选区置灰（多选时「重命名」不可用）属于上下文状态，照常保留。

## 多个子智能体并行改代码

工作模式：主智能体只做统筹（拆任务、定边界、验收），具体改动交给 GLM-5.3-Flash 子智能体（`zhipuai-coding-plan/glm-5.3-flash`）；简报写清目标、边界和验收方式即可，不要替它把代码设计完。

- **一个文件在同一时间只能有一个属主**，按「波次」划分。热点文件（`FileView.vue`、`main.css`、`TitleBar.vue`、`SideBar.vue`）每波只归一个智能体，`main.css` 可按规则块再细分；需要跨属主的接线留到下一波。
- 并发上限约 5 个（`zhipuai-coding-plan/glm-5.3-flash`）：9 个同启时 4 个被「账户已达到速率限制」打断。被打断的子智能体**可能已经改了文件**（留过半成品）或留下临时克隆目录，重派前先看现场。
- 并行期间**禁止子智能体构建**：并发的 `npm run build` 会互相破坏 `dist/`。只允许各自用独立的 tsbuildinfo 做类型检查，并且只看自己文件的报错：
  `npx vue-tsc --noEmit --incremental -p tsconfig.app.json --tsBuildInfoFile "<各自的临时路径>"`
  后端同理：不 `cargo build`（会覆盖正在运行的 exe），只 `cargo check` / `cargo test`。
- 只有最后一个（属主唯一的）智能体可以 `npm run build` 并跑浏览器验收。
- 主智能体负责：合并后统一构建、截图验收（`frontend/scripts/diag-ui.mjs`）、`cargo clippy --all-targets`、重启调试服务。
- 子智能体的汇报要如实列出「没做好 / 不确定」的点，主智能体逐条复核——本轮靠这个抓到了合并后才暴露的 bug。
- **并行的前端子智能体会互相干扰**：任何源码保存都会让主目录的开发服务器热重载，正在跑的浏览器回归会闪断。需要并行时给每个子智能体开一个隔离的 git worktree（`git worktree add --detach ../Cirrus-wt-<名字> HEAD`，`frontend/node_modules` 用目录联接指回主仓库），各自用独立端口（mock `CIRRUS_MOCK_PORT=13911`、vite `--port 5183 --strictPort`）和自己的量测脚本；主目录那路交回后，再把 worktree 的 `git diff --binary` 应用回主目录统一跑完整回归。简报里写明：仓库脚本不要写死本机绝对路径（用 `os.tmpdir()` / 环境变量）。**收尾的硬规矩（出过事故）**：`git worktree remove --force` 会**顺着目录联接走进主仓库把目标内容删光**——有一次 `rmdir` 联接报「找不到路径」没停手，主仓库的 `frontend/node_modules`（281 项）和 `frontend/dist` 被删空，用户的服务页面打不开了几分钟。所以顺序必须是：① `cmd //c "rmdir <联接的绝对路径>"`；② **确认联接已经不在了**（`[ ! -e <worktree>/<联接路径> ]`，失败就停下来查路径，不要继续）；③ 才 `git worktree remove`。删完再看一眼主仓库的 `frontend/node_modules` 条目数（当前 281）和 `frontend/dist/index.html` 在不在。**同一份 `frontend/node_modules` 上不要跑两个配置不同的 vite dev**（典型：一个绑 127.0.0.1、一个绑 127.0.0.2 模拟远程会话）：它们共用 `node_modules/.vite`，依赖预优化互相覆盖（`EPERM: rename deps_temp_…`），浏览器加载到两份 pinia，首屏起不来——子智能体遇到过、重跑才恢复，容易误判成自己的改动有问题。用 `CIRRUS_VITE_HOST` 启动第二个（缓存目录随 host 分开），或者让各路用互不相干的端口串行跑。
