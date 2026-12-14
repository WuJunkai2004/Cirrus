# Cirrus — Agent 指南

第三方中国移动云盘（139）本地 Web 客户端：Rust（axum）后端 + Vue3 PWA 前端，单 exe 交付。全仓中文（注释、文档、UI 文案、提交信息）。

设计与 API 契约见 `DESIGN.md`，但部分内容已滞后于代码（例：文档称网格缩略图直连 CDN 直链，实际走 `/api/thumb` 代理）。冲突时以代码为准：Rust handler > mock > 文档。

## 布局

- `crates/cirrus/` — 唯一的 workspace 成员，纯 bin crate（没有 `lib.rs`，也没有测试）。入口 `src/main.rs`；全部路由集中在 `src/api/mod.rs::router`，每个域一个 handler 文件；共享状态是 `src/state.rs::AppState`。
- `vendor/cloud139/` — 139 客户端库的 vendored 补丁版，path 依赖且被 `exclude` 出 workspace：根目录 `cargo test` 不会跑它的测试，而 `cargo fmt --all` 会把它一起格式化。相对上游的补丁有两处（`FileItem.thumbnail_url`、流式下载接口 `Cloud139::open_file`），清单在其 `README.md`，改补丁时同步更新。它自己的 `target/` 很大（跑库测试才生成），已 gitignore。
- `frontend/` — Vue3 + TS + Vite + Tailwind v4 + daisyUI5 + vite-plugin-pwa。`dist/` 被 rust-embed 嵌入，已 gitignore。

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

debug 构建（`cargo run`）在运行时从磁盘读取 `frontend/dist`：改完前端只需 `npm run build` 再刷新页面，不必重编 Rust；release 则在编译期嵌入。

## 验证与测试

- 无 CI、无 git hook：Rust 侧的单元测试都是纯函数测试——`guard.rs`（请求来源校验 `verify_origin`）、`webdav/`（认证、根目录保护、云盘适配的换算）、`api/webdav.rs`（设置校验），`cargo test` 只跑这些。Rust 改动的门槛是 `cargo clippy --all-targets`（当前零警告，保持）；前端的门槛是 `vue-tsc`（开了 `noUnusedLocals` / `noUnusedParameters`）。
- **不要顺手整体 `cargo fmt`**：现有代码按 2021 风格排序 import，多行调用 / let-chain 的排版也是手写的，在当前工具链（rustfmt 1.92）下 `cargo fmt --check` 几乎每个源文件都有 diff。整体格式化会制造触及所有文件的无关 diff；新代码跟随周围风格。
- 前端冒烟：先起 mock（13901）和 dev（5173），再 `npm --prefix frontend run verify`（puppeteer-core 驱动本机 Chrome/Edge，找不到时设 `CHROME_PATH`）。截图落在 `frontend/verify-*.png`，未被 gitignore，提交时别带上。
- 真实后端需要已登录的 139 账号：凭据在 `%APPDATA%\cirrus\credentials.toml`（首次要在 UI 里粘贴 yun.139.com 的 `authorization`），拿不到就只用 mock。同目录 `config.toml` 默认 `auto_open = true`，每次启动都会弹浏览器，后台运行前改成 `false`。日志级别用 `RUST_LOG`（默认 `info,cloud139=warn`）；缓存目录是 `%LOCALAPPDATA%\cirrus\`。
- `frontend/scripts/diag-*.mjs` 是针对真实后端的一次性诊断脚本，不是回归测试。**对接真实账号的脚本绝不能发「预期会被拒绝」的破坏性请求**（如 `DELETE /`）：服务端一旦没拒绝就是真删。这类断言只写成脱网单测；脚本的写操作只能落在自己新建的临时目录里。`frontend/scripts/diag-webdav.mjs` 是这一原则的范例。

## 后端约定（crates/cirrus）

- **所有 cloud139 调用都必须经 `AppState::blocking`（`spawn_blocking` + `Handle::block_on`）**，包括"轻量"调用：库的 async future 过不了 rustc 的 Send 推断（rust-lang/rust#102472）。闭包只捕获 owned 值；有返回值时给绑定显式标注类型（rustc 1.92 下推断不收敛，参考 `api/auth.rs::login`、`state.rs::fresh_config`）。
- 取客户端用 `state.client().await?`：未登录返回 401，token 临期自动续期（单飞锁 + 落盘）。不要自己 `Cloud139::new`。
- **目录列表缓存**（`list_cache.rs`，TTL 5 分钟）：任何写操作（mkdir / rename / move / copy / delete / upload）成功后必须 `state.invalidate_dirs(...)` 失效受影响目录（父目录 + 目标目录；move 还要含来源自身），否则前端会看到旧列表。同步执行完整体 `list_cache.clear()`。`/api/files/list` 的分页只是缓存切片。
- **传输任务**（上传 / 下载 / 同步）固定套路：`register_transfer` → `tokio::spawn` → `attach_handle` → `complete(...)` → `emit_transfer(force = true)`。临时目录用 `register_cleanup` 登记——`Transfer::abort` 不会执行任务体内的清理。进度经 `progress_client` 桥接，SSE 每 250ms 节流。
- `POST /api/upload` 把 multipart 落到临时盘就返回 `{task_id}`，真正的云端上传在后台任务里进行，进度走 SSE。
- 错误统一用 `ApiError`（`{code, message}` + HTTP 状态码），handler 返回 `ApiResult<T>`。
- 安全边界不能破：**主服务**只监听 `127.0.0.1`；token 绝不写进日志 / 响应；`/api/upload/local` 直读任意本地路径是刻意的（单用户可信模型），前端必须显式确认。唯一能对外的是 WebDAV 监听（见下节），它和主服务是两个端口，上面没有网页、没有 `/api`。
- **请求来源校验**（`guard.rs`）挂在全部路由上（`api/mod.rs::router`），新加路由自动受保护。判定是纯函数 `verify_origin`：`Host` 必须是回环地址 + 实际端口（防 DNS 重绑定）；非 GET/HEAD/OPTIONS 带 `Origin` 时必须同源；`Sec-Fetch-Site: cross-site` 且非 navigate 的请求 403。改规则要同步补单测。vite dev 代理靠 `configure` 钩子改写 `origin` 才能通过校验，别删。
- 缓存目录上限在 `state.rs` 顶部常量：缩略图 512 MiB、预览原图 2 GiB，启动时清一次，新缓存落盘后经 `schedule_cache_trim()` 节流（10 分钟）清理。`trim_dir` 只扫一层（两个目录都是平铺的）；新增落盘缓存目录时要决定是否纳入。
- token 自动续期是**惰性**的：剩余 ≤ 7 天时，下一次 `state.client()` 才用 refresh token 换新并落盘，没有后台定时器；refresh token 在旧 token 过期后仍可用。

## WebDAV 服务（`crates/cirrus/src/webdav/`）

独立监听（默认 13980）+ Basic 认证，把云盘以 WebDAV 暴露出去，设置页可开、可选监听 `0.0.0.0` 供公网访问。协议交给 `dav-server` crate，我们只写适配。模块：`mod.rs`（监听启停、中间件）、`auth.rs`（认证、校验缓存、限速）、`fs/`（云盘 → WebDAV 文件系统）；设置接口在 `api/webdav.rs`。

- **这个监听上只有 WebDAV 处理器**：没有静态资源、没有 `/api`、不挂 `guard.rs`（对端不是浏览器，Host 校验会把它拦掉）。别往 `build_router` 里加别的路由。
- **中间件 `harden` 是防事故的，别删**：dav-server 删目录的方式是自己递归遍历、逐个子项调文件系统删、出错只跳过，而且对根目录没有保护——`DELETE /` 曾真的把用户云盘当空目录开始清。所以：目标是根目录（或 COPY / MOVE 的 Destination 是根目录）的非只读请求直接 403；所有 DELETE 改写成 `Depth: 0`，dav-server 就只调一次 `fs.remove_dir`，整个文件夹由一次云端调用进回收站（还原时也是一个整体）。路径是否指向根目录用 dav-server 自己的 `DavPath::new` 判断，规则与它一致。
- 认证：argon2id 校验，成功后凭据的带键摘要进 5 分钟缓存（不存明文），每个请求不必重算；同一 IP 10 分钟内失败 10 次封 10 分钟；全局最多同时 8 个 argon2，拿到名额后复查封禁——否则并发的错误密码能把 CPU 吃光。认证必须发生在读请求体之前。日志里不出现凭据。
- 云端接口的语义决定了适配层的写法，改 `fs/` 前先知道：
  - 下载公开接口只有「落盘」一种，流式读取走 vendored 补丁 `Cloud139::open_file(remote, range)`；读文件是「按位置开一条流、顺序读复用、`seek` 变位才重开」。`read_bytes` 出错必须返回 `Err`，**绝不能返回空块**——dav-server 把空块当「文件被截断」会补零发给客户端。
  - 上传只接受本地路径、以本地文件名作云端名：PUT 先落到 `uploads_dir/<uuid>/<目标名>`，`flush()` 才上传；覆盖已有文件 = 先把旧的移入回收站再上传；`flush()` 是唯一提交点，中途断开靠 `Drop` 清暂存。
  - 复制 / 移动是「按 ID 搬进目标目录」的云端任务：**名字不变**，复制还是异步完成的。所以带改名的 COPY 得经本机中转（下载再上传），带改名的跨目录 MOVE 得先改名再移动。
  - 所有删除都进回收站，库没有「彻底删除」；不要为临时用途建目录（删掉也会进回收站）。
- 公网模式是明文 HTTP + Basic 认证（用户已知情），界面上有一句提醒。真要从外网访问还需要路由器端口映射，程序管不了。

## 前端约定（frontend/src）

- 没有 vue-router：整页视图由 `stores/ui.ts` 的 `view` 切换；标签页 / 分屏是 `stores/tabs.ts` 里的 `PaneTree`（二叉树，leaf = 一个 `FileView`），URL 始终不变。弹窗和右键菜单都通过 store 打开（`stores/dialogs.ts`、`stores/context.ts`），由 `App.vue` 全局挂载的 `DialogHost` / `ContextMenu` 渲染。
- API 封装在 `api/*.ts`，统一走 `api/client.ts` 的 `http`：非 2xx 自动弹 toast，409 冲突不弹、交给调用方处理。传输进度只来自 SSE `/api/events`（`stores/transfer.ts`）。
- 目录缓存有两层：后端 TTL 缓存 + 前端 `stores/dirs.ts`（60s stale-while-revalidate）。任何写操作后调用 `tabs.bumpRefresh()`，所有 `FileView` 才会强制走网络。
- `FileView` 里**条目的完整路径一律按 `entriesDir` 算，不要用 `state.path`**：进入没缓存的目录时旧列表会留在屏上直到新列表返回（只有 `entries` 为空才转圈），这期间 `state.path` 已是新路径，按它拼路径会让旧目录的颜色标签 / 缩略图瞬间丢失。`load()` 只认最后一次发起的请求（`loadSeq`），连续导航时先发后到的响应直接丢弃。「当前目录」语义的操作（新建、粘贴目标、上传目标、空白处落点）仍用 `state.path`。
- 缩略图经后端代理 `/api/thumb?path=&v=<size>-<modified>`（`ThumbImg.vue`），版本参数用于在文件变化时击穿浏览器缓存。
- 样式：主题与组件类都在 `assets/styles/main.css`（daisyUI 自定义 light / dark 主题 + Tailwind `@theme` / `@utility`）。玻璃卡面用 `.cirrus-glass` / `.cirrus-glass-strong`，**不要用 `.glass`**（与 daisyUI 自带类同名冲突，`frontend/README.md` 里的 `.glass` 是旧名）；复用 `.icon-btn`、`.menu-item`、`.nav-item`、`.file-item` 等现有类。视觉 token 见 `DESIGN.md`「前端设计规范」。
- **改接口要三处同步**：Rust handler → `api/types.ts` → `scripts/mock-server.mjs`。mock 是手写的，已与真实后端有偏差（例：`GET /api/transfers` 真实返回数组，mock 返回 `{active, finished}`）。以 Rust handler 为准。
- **外壳**（Edge / Win11 式）：`App.vue` 左右两栏。侧栏通到窗口顶部，其顶部 `titlebarHeight` 高度是拖拽区（放侧栏开关和应用名）。files 视图下右侧是一张连续玻璃卡（`TitleBar` + `FilesWorkspace`），激活标签靠 `.tab-pill.active` 的 `z-index: 1` 盖住标签条底部的 1px 分隔线、与内容连成一体；其他视图的标题条是独立玻璃卡。
- `useTitlebarArea().controlsInset` 是标签条右侧给原生窗口按钮预留的宽度。**只有 `navigator.windowControlsOverlay.visible` 为真才采信 `getTitlebarAreaRect()`**——普通标签页里它返回全零矩形而不是 null（曾把标签条挤成 0 宽）。另有 40% 窗宽上限兜底。
- 每个 `FileView` 是三行头部：地址行（导航按钮 + `Breadcrumb.vue` 地址栏，点击空白或 Ctrl+L 可直接输入路径，同时也是拖放落点）+ 命令栏（`CommandBar.vue` 只接 props / 发 emit，动作全部在 `FileView.vue` 里执行）。新的窗格操作放进命令栏，不要退回「一行图标堆」。
- 命令栏的所有操作默认平铺，没有固定的「更多」菜单。宽度不够时先只留图标（容器查询 ≥ 63rem 才显示文字，即全部按钮带文字的实测宽度加余量），仍放不下才从右往左收进「更多」。判定在 `CommandBar.vue::relayout`：按实测宽度算，项的显隐直接写 `hidden` 属性（不走响应式），带子菜单的项标了 `data-cb-keep`、永远留在栏上。新加按钮要带 `data-cb-item`，并在「更多」里加对应的 `v-if` 项。「更多」必须和项列表是并列的弹性子项——排在项列表末尾的话，极窄时它自己会被挤出可视区。
- 右键菜单统一走 `utils/menu.ts` 的 `MenuItem`：固定宽度的前置图标位（没图标也留空，保证文字对齐），行尾只放勾选和子菜单箭头；二级菜单用 `children`，弹出 / 翻转 / 保持打开由 `ContextMenu.vue` 负责。菜单行和色板都由 `MenuList.vue` 渲染，**样式要放在渲染它的组件的 scoped 块里**——`ContextMenu.vue` 的 scoped 选择器匹配不到 `MenuList` 内部元素（拆组件时色板样式曾因此整组失效，「无颜色」块变成透明圆）。子菜单定位按父面板边缘算，不能按行边缘算（面板有内边距）。
- 三个 localStorage 小 store：`stores/labels.ts`（文件夹颜色标签，路径 → 颜色键）、`stores/pins.ts`（固定到侧边栏）、`stores/clip.ts`（Explorer 式内部剪贴板，仅会话内）。**任何重命名 / 移动 / 删除云端条目的新代码路径都必须调用 `labels.repath` / `pins.repath` 或两者的 `removeTree`**，否则标签和固定会指向失效路径。
- Ctrl+V 的优先级：系统剪贴板有文件 → 上传；否则内部剪贴板有内容 → 内部粘贴（copy = 复制，cut = 移动）。浏览器只在系统剪贴板有可读内容时派发 `paste`，所以 `FileView` 在 keydown 里用短超时兜底，两者不能只留其一。
- 窗格快捷键只在 `FileView` 根节点（`tabindex="0"`）有焦点时生效。从 FileView 子树之外（如侧栏固定项）触发导航后要把焦点移回目标窗格，否则 Ctrl+C / Delete 无效。
- 玻璃的模糊度 / 透明度是设置页的两个旋钮：`settings.apply()` 写 `--app-blur`、`--app-glass-alpha`、`--app-glass-strong-alpha`、`--app-glass-split`。`.cirrus-glass*` 一律用变量，不要写死百分比。
- 账号状态由 `auth.refresh(true)` 静默刷新（10 分钟一次 / 回到窗口 / 进设置页），token 自动续期后界面上的到期时间才会更新。

## 界面文案原则（用户明确要求）

- **能不说就不说**：菜单、按钮、输入框占位文字只写功能名。不要括号补充说明，不要解释「切换后的效果」，不要在界面上标快捷键（按钮的 `title` 也只写功能名）。快捷键功能照常实现，只是不写出来。
- 需要表达状态时用勾选 / 禁用 / 图标，不用文字解释。toast 里的结果提示除外。
- **不可用的功能直接隐藏**：后端或库不支持的能力（如分享）不要用置灰项占位。菜单保持精简，用户认为没必要的入口（「移动到」「复制到」）已拿掉——拖拽和剪贴板仍能完成同样的操作。按选区置灰（多选时「重命名」不可用）属于上下文状态，照常保留。

## 多个子智能体并行改代码

用户在 UI 改版这一轮明确要求的工作模式：主智能体只做统筹（拆任务、定边界、验收），具体改动交给 GLM-5.3-Flash 子智能体（`zhipuai-coding-plan/glm-5.3-flash`）；简报写清目标、边界和验收方式即可，不要替它把代码设计完。

- **一个文件在同一时间只能有一个属主**，按「波次」划分。热点文件（`FileView.vue`、`main.css`、`TitleBar.vue`、`SideBar.vue`）每波只归一个智能体，`main.css` 可按规则块再细分；需要跨属主的接线留到下一波。
- 并行期间**禁止子智能体构建**：并发的 `npm run build` 会互相破坏 `dist/`。只允许各自用独立的 tsbuildinfo 做类型检查，并且只看自己文件的报错：
  `npx vue-tsc --noEmit --incremental -p tsconfig.app.json --tsBuildInfoFile "<各自的临时路径>"`
  后端同理：不 `cargo build`（会覆盖正在运行的 exe），只 `cargo check` / `cargo test`。
- 只有最后一个（属主唯一的）智能体可以 `npm run build` 并跑浏览器验收。
- 主智能体负责：合并后统一构建、截图验收（`frontend/scripts/diag-ui.mjs`）、`cargo clippy --all-targets`、重启调试服务。
- 子智能体的汇报要如实列出「没做好 / 不确定」的点，主智能体逐条复核——本轮靠这个抓到了合并后才暴露的 bug。
