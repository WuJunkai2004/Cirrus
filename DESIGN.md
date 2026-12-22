# Cirrus — 第三方中国移动云盘（139）Web 客户端

Rust 后端 + PWA 前端的本地第三方 139 云盘客户端。**默认仅监听 127.0.0.1**（安全上下文，浏览器剪贴板/文件粘贴可用）；设置页开启「远程访问」后改绑 `0.0.0.0`，可经反向代理 / 内网穿透或直接公网访问——白名单 IP / 域名 + Basic 认证（主人的访问密码，或受限的账号），其余来源一律连接重置。WebDAV 没有独立端口，挂在主服务的 `/dav`，受同一道闸门保护（细节见 `AGENTS.md`「后端约定」）。

## 目录结构

```
Cirrus/
├── Cargo.toml              # workspace
├── DESIGN.md
├── crates/
│   └── cirrus/             # 主程序（纯 bin crate）
│       ├── Cargo.toml
│       ├── assets/         # 托盘图标资源
│       └── src/
│           ├── main.rs     # 入口：CLI、单实例、日志、托盘
│           ├── config.rs   # 凭据与设置持久化
│           ├── state.rs    # AppState（cloud139 client、列表缓存、SSE 广播）
│           ├── desktop.rs + desktop/  # 桌面集成：托盘 / 单实例 / 打开窗口 / 开机自启
│           ├── api/        # REST API 模块（按域拆文件；sync_tasks/ 带子模块）
│           ├── webdav/     # WebDAV 服务（挂在主服务 /dav + 账号 Basic 认证 + 云盘适配）
│           ├── remote.rs   # 主服务远程访问闸门（白名单 / 连接重置 / Basic 认证出主人或账号会话）
│           └── events.rs   # SSE 事件（传输进度）
├── vendor/cloud139/        # 139 客户端库的 vendored 补丁版（path 依赖）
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
    │   │   └── dialogs/    # 重命名/属性/目录选择/预览等
    │   └── views/          # 整页视图：传输 / 同步 / 图片 / 回收站 / 设置
    └── public/             # 图标、manifest 图标
```

构建产物：`frontend/dist` 由 rust-embed 嵌入二进制，单 exe。开发时 Vite dev server 代理 `/api`。

## 后端（crates/cirrus）

- axum + tokio，绑定 `127.0.0.1:13900`（占用则顺延 +1，最多 +20，启动时打印 URL）；设置页开启「远程访问」时改绑 `0.0.0.0`（在线换绑，不重启进程）。环境变量 `CIRRUS_NO_PUBLIC_LISTEN` 可强制恒绑回环（测试 / 诊断实例用）。
- 依赖 `cloud139`（**vendored 本地补丁版** `vendor/cloud139`）作为库调用，封装为**安全的 REST API**（全部 `/api/*`，JSON）。
- 上传流：浏览器先在 Worker 里分块算好每个文件的 SHA-256，`POST /api/upload/begin` 交清单（可带 `sha256`；预检云端：同名同大小的跳过、同名不同大小的 409），再 `POST /api/upload?task=` 流式发 multipart；后端**边收边传**——带哈希的文件字节经内存管道直传云端、不落盘（云端按哈希秒传时不收字节），没带哈希的走落盘暂存（额度 64 MiB，用完暂停读请求体），进度通过 SSE `GET /api/events` 推送（transfer_id, bytes, total, status）。
- 下载：单文件 `GET /api/files/download` 取对象存储的预签名直链，浏览器直连、不经服务中转；目录 `POST /api/downloads` + `GET /api/downloads/{id}` 边拉云端边打包流式下发（进度 = 已推给浏览器的字节）；「下载到…」走 `POST /api/downloads/local`；缩略图走 `/api/thumb` 代理（稳定 URL `?path=&v=<size>-<modified>`：磁盘缓存 + 浏览器 7 天强缓存，未命中才取官方缩略图直链，文件变更时版本参数轮换）。
- **请求来源分类**（`guard.rs`，挂在所有路由上）：本机直连（回环对端 + 回环 Host + HTTP/1.1 及以上 + 无转发头）走原规则——`Host` 必须是回环地址 + 实际端口（防 DNS 重绑定）；非 GET/HEAD/OPTIONS 带 `Origin` 时必须同源（防跨站写）；`Sec-Fetch-Site: cross-site` 且非 navigate 的请求一律 403。其余请求在远程访问未开启、对端 IP 不在白名单、Host 不在域名白名单时**连接重置**（不回 HTTP 字节）；通过的要求 Basic 认证出一种身份——**主人**（固定用户名 `admin` + 访问密码，全权限；账号名禁用 `admin` 保留给主人）或**账号**（账号名 + 账号密码，要有 `web` 权限），认证结果是 `Session` 随请求传递：账号会话按权限受限（路由 → 访问级别映射见 `guard.rs::required_access`，权限不够或碰管理类接口 403 `forbidden`）、限定在自己根文件夹内（越界 403 `out_of_scope`）、传输任务按发起账号隔离；依赖本机桌面的接口对远程一律 403 `local_only`（`/api/upload/local`、`/api/downloads/local`、`/api/dialog/pick`、`/api/system/open`）。`GET /api/auth/status` 带 `session` 字段（`{kind, name, root, permissions}`）。例外：`/dav` 只认带 WebDAV 权限账号的密码（不要访问密码、不套本机规则与跨站规则），但来源分类照常先行。vite dev 代理转发时改写 `Origin`。
- **缓存上限**：缩略图目录 512 MiB、预览原图目录 2 GiB，超限按修改时间从旧到新清理到 80%；启动时清一次，新缓存落盘后节流（10 分钟）后台清理。
- 本地路径上传：`POST /api/upload/local {local_path, remote_dir, force?}` —— 因为只跑在本机，允许后端直接读本地文件上传（单用户可信模型），UI 需显式确认。
- 凭据持久化到 `%APPDATA%/cirrus/`（dirs crate），不在 URL/日志中泄漏 token。
- **WebDAV 服务**（`webdav/`）：挂在主服务的 `/dav` 路径下 + Basic 账号认证，把云盘暴露成 WebDAV，可在设置页开启。**没有独立端口**：谁能连到它，和网页是同一套规则——本机恒可用，别的设备要开「远程访问」且来源在白名单里；地址 `http://<主机>:<端口>/dav/`。**账号**：全局的（`config.toml` 顶层 `[[accounts]]`，管理接口 `/api/system/accounts*`），没有主次之分，每个账号 = 名字 + 密码 + 一个根文件夹 + 一组权限（`dav-read` / `dav-write` / `web` / `web-upload` / `web-delete`，设置页添加；`web-manage` 是旧配置的兼容别名，等价 `web-delete`）；隐含关系是链：`dav-write` ⇒ `dav-read`，`web-delete` ⇒ `web-upload` ⇒ `web`。`web-delete` 只管网页（防篡改：没有它的账号能上传、能新建，但改名 / 移动 / 复制 / 删除 / 回收站不可用，上传也不能顶掉已有同名条目），WebDAV 仍只看 `dav-read` / `dav-write`；账号名 `admin` 保留给远程主人。带 WebDAV 权限的账号才能登 `/dav`，带 `web` 的才能登网页（网页同样限定在自己的根文件夹内）。根文件夹为 `/` 的就是全盘账号；登录后根目录 `/` 就是它的根文件夹，出不去。旧配置的账号表 `[[webdav.users]]`、更早的主账号三键、以及独立端口时代的 `port` / `public` 在读入时自动折算或丢弃。密码以 argon2id 哈希存进 `config.toml`。开启服务至少要有一个带 WebDAV 权限的账号（服务开着时不能删掉 / 改掉最后一个）；账号增删改即时生效。删除一律移入云盘回收站，删目录是一次整体调用；针对账号根目录的写请求一律拒绝。Service Worker 不接管 `/dav`。明文 HTTP + Basic 认证，对外暴露时由用户自行评估（「远程访问」卡上有一句提醒）。
- 错误统一 `{ code, message }` JSON，HTTP 状态码正确。权限 / 范围类的错误码：`forbidden`（账号没有此权限）、`out_of_scope`（超出账号的根文件夹）、`local_only`（远程会话碰依赖本机桌面的接口）。

## 前端设计规范（Win11 Explorer × zashboard 玻璃风）

### 玻璃 token（源自 zashboard 调研，必须遵守）
- 透明度体系（基于 `--color-base-content`）：边框 `8%`；列表 hover `3%`、active `5%`；分隔线 `8%`；次要文字 `40~60%`。
- 卡面 `bg-base-100/70~90` + `backdrop-filter: blur(10px)`（全局可调，关键面板 `blur(20px) saturate(180%)`）。**用户可调两个旋钮**（设置页 → `stores/settings.ts::apply()`）：模糊度 `--app-blur`；透明度 → `--app-glass-alpha`（= 100 − 透明度，默认 80%）、`--app-glass-strong-alpha`（浮层，下限 88%）、`--app-glass-split`（两层同值叠加 ≈ 主玻璃，供标签/框架分层用，`.cirrus-glass-frame`）。
- 高光阴影：`box-shadow: 0 4px 16px rgb(0 0 0 / .06), inset 0 1px 0 rgb(255 255 255 / .35), inset 0 0 0 1px rgb(255 255 255 / .06)`。
- 圆角阶梯：控件 `0.625rem`、卡片 `1rem`、dock `1.5rem`、胶囊 `full`。
- 缓动：`cubic-bezier(0.32, 0.72, 0, 1)`，0.2~0.35s；支持 `prefers-reduced-motion`。
- 明暗主题：daisyUI 多主题 + `data-theme` 切换，跟随系统。

### 布局（自上而下）
1. **外壳（Explorer 式）**：顶部横幅横贯全宽、贴窗口顶，**所有页面恒三行、每行 44px**（切页面时内容卡片不跳）——标签条（PWA 窗口按钮所在的标题栏区，也是拖动窗口的区域；激活标签盖住标签条底部分隔线）/ 第 2 行（所有页面同一组导航按钮：后退 / 前进 / 上级 / 刷新；地址框与文件页是同一个框，功能页里面是本页的图标 + 名字 + 数量；文件页末尾是搜索框）/ 第 3 行命令栏（文件页 = 文件操作，功能页 = 该页的动作，同一套幽灵按钮）。横幅下面：左侧导航窗格（贴窗口左缘、通到底）+ 内容卡片（四周 8px 的悬浮玻璃卡，所有页面同一种）。标签条不得伸进原生窗口按钮区：预留宽度 = 窗口内宽 − 标题栏可用区右边界（仅当 `windowControlsOverlay.visible` 才采信——普通标签页里 `getTitlebarAreaRect()` 返回全零矩形；并设 40% 窗宽上限兜底）。
2. **标签页**：导航的单位——每个标签页自带页面种类（文件 / 图片 / 传输 / 同步 / 回收站 / 设置），侧栏点一下顶替当前标签页（文件浏览状态保留），新标签页进首页，关掉最后一个标签页就关窗口。每个标签页带一条页面轨迹，后退 / 前进跨页面（在文件页与窗格的目录历史接成一条线）。顶部多标签（新建/关闭/切换/拖拽重排/中键关闭）。**标签页可分屏**：pane 布局为二叉树（水平/垂直分割、可递归任意分割、分隔条可拖、可关闭子 pane、标签可拖入分屏）。根布局为 `tab → paneTree(leaf = FileView)`。标签右键菜单：新建 / 关闭 / 关闭其他 / 关开右侧标签页。
3. **导航窗格**：个人云/图片/传输/同步/回收站/设置 + 固定文件夹（`stores/pins.ts`，文件右键「固定到侧边栏」；点击在当前标签的聚焦窗格打开，右键可上移/下移/取消固定），两组之间只有一条细线、不放文字。永远展开、没有折叠态：默认 220px，右缘可拖到 160–400px（宽度记在 localStorage）。没有「主页」：新标签页进「个人云」根目录，按 localStorage 恢复上次的标签页。
4. **FileView（每个 pane）**：地址行与命令栏在横幅上、跟随聚焦窗格（分屏时聚焦窗格画主题色内描边），窗格自己只有内容 + 状态条：
   - 地址行：后退 / 前进 / 上级 / 刷新 + 地址栏（`Breadcrumb.vue`：点击空白或 Ctrl+L 直接输入路径；也是拖放落点）+ 搜索框。
   - 命令栏（`CommandBar.vue`）：新建▾（文件夹 / 上传文件 / 上传文件夹）、剪切、复制、粘贴、重命名、删除、排序▾（两级分组：上组键 名称 / 修改时间 / 类型 / 大小 四选一、分隔线、下组方向 递增 / 递减 二选一，各带主题色对勾；点键切键方向不变、点方向只改方向。「类型」按后缀名分组，目录恒在文件前，方向只翻转组序、组内恒按名称升序，无后缀组递增最前递减最后）、查看▾（网格|列表）、全部选中、刷新、向右拆分、向下拆分、关闭窗格，全部平铺；按选区禁用；窗格不够宽时只留图标，仍放不下的从右往左收进 ⋯（全放得下时 ⋯ 不出现）。
   - 内容：多选（点击/Ctrl/Shift/空白处拖拽框选 marquee，近边缘自动滚动）、**内部拖拽**（拖已选集到文件夹/面包屑段/空白区/另一窗格 = 移动，Ctrl = 复制；拖入自身或子目录被拒绝；合法落点虚线高亮）、右键上下文菜单（打开、下载、固定到侧边栏、颜色、剪切、复制、重命名、删除、属性、复制路径/名称）、双击进入/预览、拖放上传。
   - 状态条：条目数 / 已选数与大小。
5. **Explorer 式内部剪贴板**（`stores/clip.ts`，会话内）：Ctrl+C / Ctrl+X 放入选区，Ctrl+V 粘贴（copy → 复制，cut → 移动，成功后清空），跨窗格跨标签可用。与「粘贴上传」共存：系统剪贴板有文件时上传优先；浏览器只在系统剪贴板有可读内容时派发 `paste`，故 keydown 里有短超时兜底走内部剪贴板。
6. **文件夹颜色标签**（`stores/labels.ts`，localStorage，路径 → 颜色键）：右键「颜色」色板行（`utils/itemMenu.ts` + `ContextMenu` 的 swatches）；网格/列表图标着色，面包屑段文字直接用标签色，标签页标题 / 侧栏固定项显示色点；重命名 / 移动时 `repath` 迁移（含后代），删除时 `removeTree`。
7. **快捷键**：Ctrl+A 全选，Ctrl+C/X/V，Delete 删除，F2 重命名，F5 刷新，Enter 打开，Backspace 上级，Alt+←/→/↑ 导航，Ctrl+L 地址栏，Ctrl+F/E 搜索；标签：Ctrl+Tab / Ctrl+PgUp/PgDn、Ctrl+1~9、Ctrl+T / Ctrl+W（后两者浏览器可能保留）。
8. **传输浮窗**：右下角 dock 玻璃浮窗，SSE 驱动进度条；合计胶囊只累计确定量，进行中的行都还没有总量（算哈希、列整棵树、做计划）时画滑动小节。
9. **预览**：图片/视频/音频/文本模态预览；「属性」对话框（`PropsDialog.vue`）。
10. **目录缓存（`stores/dirs.ts`）**：会话内 stale-while-revalidate（60s TTL）——进有缓存的目录瞬间上屏旧数据后台刷新；分屏关窗格后幸存窗格组件重建直接吃缓存，消除闪动。网格缩略图（`ThumbImg`）经 `/api/thumb` 稳定 URL 加载，浏览器强缓存 + 懒加载 + 失败回退图标。
11. **功能页**（都在同一张内容卡片里，页头 / 动作在横幅）：图片页 = 月份槽位 + 方形网格；回收站页 = 固定列头 + 行；传输页 = 整卡表格（名称 / 进度 / 大小 / 速度 / 状态 / 操作，窄容器收列）；同步页 = 任务卡两列；设置页 = 两列面板（左 常规 / 外观 / 139 账号 / 系统，右 网络 / WebDAV / 账号；窄于 56rem 折一列），**全部即存、没有保存按钮**，横幅第 3 行是七个面板的跳转。
12. **操作进度弹窗**（`composables/operationProgress.ts`，参照资源管理器删除 / 移动时的进度对话框，不进任务坞）：批量删除、回收站的还原 / 彻底删除 = 确定进度（「操作 N 项」、计数「k / N 项」、列表项随做随消失，可取消——取消立刻关窗、在途的照常结算）；移动 / 复制 = 不确定进度 + 一行「从 … 到 …」，**没有取消按钮也关不掉**（请求一旦发出，云端调用停不下来）。批量超过 400ms、单项超过 2 秒仍在进行才弹（单项的「0 / 1 项」没有信息量，弹半秒就关像闪烁）；有失败项时弹窗留在原地显示失败数与第一条原因，单项失败不再逐条弹提示。

### PWA 要求
- manifest：`display: standalone`、`display_override: ["window-controls-overlay"]`、图标 192/512 + maskable、`theme_color`、`file_handlers`（可选）。
- vite-plugin-pwa：precache app shell、`navigateFallback`、离线回退页；处理 `windowControlsOverlay` 几何变化事件。
- `start_url` 为站点根（`.`）。

## API 契约（REST，/api 前缀，JSON；已按 cloud139 实际能力修订）

vendored cloud139（上游 5.2.0，源提交 `36ed8ef`）实际能力：**仅个人云**；列表（分页，响应原生带官方缩略图直链 `FileItem.thumbnails`）/ 元数据、目录操作（mkdir / rename / move / copy / remove，删除进回收站）、上传（本地路径；或「已知长度 + SHA-256」的字节流直传 `upload_stream`，不落盘、秒传时云端不读输入）、下载（库侧：落盘任务，或 `open_file_with_options` → `OpenedFile` 流式读——可 Range、不落盘，另可取对象存储直链 `download_url[_by_id]`）、回收站（列出 / 还原 / 彻底删除，上游 5.1 起有）、单向同步；部分能力有按文件 ID 的变体（`open_file_by_id` / `download_url_by_id`），回收站条目按 id 操作；**无** 搜索 / 分享 / 相册 / 最近 / 家庭云 / 配额（对照 `PersonalDrive` 全部公开方法核实）。Cirrus 自己实现的、库没有的：浏览器保存目录的流式 zip（`zip_stream.rs`）、`/api/thumb` 的磁盘缓存代理、图片页聚合（`api/gallery.rs`）、目录列表 TTL 缓存与墓碑。Cirrus 的浏览器保存不落服务器的盘：单文件把直链交给浏览器直连（`GET /api/files/download`），目录 `POST /api/downloads` 流式 zip 下发；「下载到…」的本机落盘是另一条任务式接口（`POST /api/downloads/local`）。凭据 = 浏览器 Cookie `authorization` 值 + refresh_token 自动续期（调用方负责持久化）。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | /api/auth/status | `{logged_in, account, token_expire_time, refresh_due, session}`；`session = {kind: local\|owner\|account, name, root, permissions}`（本机 / 主人 = 全部权限、根 `/`；账号会话的 `account` / `token_expire_time` 为 null、`refresh_due = false`） |
| POST | /api/auth/login | `{token}`，接受原始 authorization 值或完整 Cookie 串（后端解析出 authorization） |
| POST | /api/auth/logout | 清除凭据 |
| GET | /api/files/list | `?path=&page=&page_size=`（默认 `/`、1、500，size 上限 500）→ `{path,total,items:[{name,kind,size,modified,content_hash,content_hash_algorithm,thumb_url}]}`；`thumb_url` 为官方 CDN 缩略图直链（预签名有时效） |
| POST | /api/files/mkdir | `{path}`（mkdir_all 语义） |
| POST | /api/files/rename | `{source, target_name, force?}` |
| POST | /api/files/move | `{sources:[], target_dir}` |
| POST | /api/files/copy | `{sources:[], target_dir, allow_file_conflict?}` |
| POST | /api/files/delete | `{path, recursive?}`（移入回收站） |
| GET | /api/recycle | `?cursor=&limit=`（默认 100、上限 100——云端限制每页 1~100 条）→ `{items:[{id,name,is_dir,size,trashed_at,remaining_days}], next_cursor}`；条目名不带路径 |
| POST | /api/recycle/restore | `{ids}`（非空且 ≤ 100）批量还原到删除前原位置；成功后整体清列表缓存 |
| POST | /api/recycle/delete | `{ids}`（非空且 ≤ 100）彻底删除，不可恢复；库先核对整批 id 都在回收站，有一个不在就整批 404、不提交；没有「清空回收站」接口 |
| GET | /api/files/download | `?path=`（单个文件）→ `{url}`：对象存储的预签名直链（约 15 分钟有效，不绑定 IP）。前端让浏览器直连对象存储取字节，不经过本服务、不产生任务行；目录 / 空 / 根 → 400，不存在 → 404 |
| POST | /api/downloads | `{remote_path}` → `{task_id}`：只登记一个 `pending` 任务（60 秒内没人取则作废） |
| GET | /api/downloads/{id} | 流式下发：浏览器一连上就认领（`pending` → `running`，一个任务只能取一次，再次 409），文件原样透传、目录边从云端拉边打包成 zip（不压缩，`Content-Length` 精确）；进度 = 已推给浏览器的文件字节。中途出错（云端读失败 / 浏览器断开 / 取消）就掐断连接，浏览器不会把半个文件当完整的存下 |
| DELETE | /api/downloads/{id} | 取消/移除 |
| POST | /api/downloads/local | `{paths:[], local_dir, overwrite?}` → `{task_id}`：下载到已存在的本机文件夹（后台任务，进度走 SSE）；同名默认跳过并以备注收尾，覆盖 = 挪开旧目标（`.cirrus-old-*`）→ 下载 → 就位 → 删旧，失败回滚改回原名 |
| POST | /api/upload/begin | `{path, force?, files:[{name, size, sha256?}]}` → `{task_id, name, skip}`：浏览器上传第一步。`sha256`（64 位十六进制，大小写都收、后端统一小写）是浏览器流式算好的内容哈希：带了的文件数据请求走**流式直传**（不落盘，云端可秒传），没带的走落盘暂存，同一清单可混；形状不对整个请求 400、不建任务。对着目标目录的实时列表预检——同名同大小的在 `skip` 里（上次传上去的，不用再发），同名不同大小 / 同名目录没带 `force` 时 409，受限账号撞任何同名条目 403；有要传的才登记任务（`task_id`，按清单预登记总量），全部跳过时 `task_id` 为 `null`。登记后 60 秒没人传数据作废 |
| POST | /api/upload | multipart：字段 `path`(远程目录)/`force` + 文件 parts。带 `?task=<id>`（新前端）：边收边传——清单带 `sha256` 的文件字节经内存管道直传云端、不落盘（字段超长立即 400；该文件上传失败且剩余 > 64 MiB 时中断整个数据请求），没带哈希的落盘暂存（额度 64 MiB）；文件名 / 字节数必须与清单相符；不带（旧前端）：先整批落临时盘再后台 cloud.upload |
| POST | /api/upload/local | `{local_path, remote_dir, force?}` 后端直读本机文件上传（需 UI 确认） |
| POST | /api/dialog/pick | `{kind:"files"|"folder", multiple?, dir?, title?}` → `{paths}`（取消为空数组）；弹模态系统对话框、出现在用户桌面，全进程同时只允许一个（第二个请求 409） |
| GET | /api/transfers | 全部任务快照数组（按创建时间升序；`TransferEvent[]`） |
| DELETE | /api/transfers/{id} | 取消任务 |
| GET | /api/events | SSE：transfer 事件 `{id,kind,name,total,processed,confirmed,status,error,note}`（≥250ms 节流）；同步任务的运行（kind=sync）也在其中 |
| POST | /api/sync/plan | `{source:{type:local|cloud,path}, dest:{...}, options}` → plan（存 state，返回 plan_id + actions） |
| POST | /api/sync/execute | `{plan_id}` → 后台任务执行，SSE 进度 |
| GET / POST | /api/sync/tasks | 全部任务 `{tasks:[SyncTaskView]}` / 新建任务（body = SyncTaskDef，校验失败 400）；持久化在 `<config_dir>/sync-tasks.toml` |
| PUT / DELETE | /api/sync/tasks/{id} | 替换任务定义（目录 / 方向 / 计划 / 监控立即生效）/ 删除任务 |
| POST | /api/sync/tasks/{id}/run | 手动运行一次 → `{task_id}`（正在运行时 409） |
| POST | /api/sync/tasks/{id}/preview | 只读扫描 → `{plan_id, actions}` |
| POST | /api/sync/tasks/{id}/execute | `{plan_id}` → `{task_id}`：执行此前预览的计划，结果记入任务的 `last_run` |
| GET | /api/preview | `?path=`：图片/媒体文件下载到缓存后带 Range 服务（视频拖动） |
| GET | /api/thumb | `?path=&v=`：缩略图代理（磁盘缓存 + 浏览器 7 天强缓存；优先官方缩略图直链落盘，失败且是图片才下载原图本地缩放，可开关）。网格与图片页统一走此端点，**不直连 CDN 直链** |
| GET | /api/gallery | `?path=/`：跨目录汇总图片与视频 → `{items:[{path,parent,name,size,modified,media}], dirs, truncated}`，按修改时间倒序（目录数上限 1000，超限 `truncated` 为真） |
| GET | /api/system/info | 版本/端口/缓存目录/凭据状态 + `tray`（托盘是否可用）/ `app_installed`（是否已装 PWA）/ `log_path` |
| GET / PUT | /api/system/settings | `{auto_open, autostart}`；PUT 改「开机自启」会同步创建 / 删除启动项快捷方式，落盘失败回滚副作用 |
| POST | /api/system/open | 打开（或聚焦）窗口 → `{ok, mode:"app"|"browser"}`：已安装 PWA 时启动其快捷方式（聚焦已有窗口），否则开浏览器 |
| POST | /api/system/quit | 优雅退出（与托盘菜单「退出」同一出口） |
| POST | /api/system/clear-cache | 清空临时缓存目录 |
| GET / PUT | /api/system/webdav | WebDAV 服务开关：`{enabled}`；PUT 只认 `{enabled}`，开启时没有一个带 WebDAV 权限的账号 → 400；立即生效（先构建新快照、再落盘、后替换），关闭时 `/dav` 回 404 |
| GET / POST | /api/system/accounts | 全部账号 `{accounts:[AccountView]}` / 新建 ← `{name, password, root?, permissions?}`（`root` 缺省 `/`；`permissions` 缺省 `["dav-read"]`）→ `AccountView`；校验失败 400 |
| PUT / DELETE | /api/system/accounts/{id} | 部分更新（省略 = 不改；密码省略 / null / 空串 = 不改）/ 删除 → `{ok:true}`。`AccountView = {id, name, root, permissions, password_set}`（不外泄哈希；`permissions` 已补齐隐含项、按固定顺序排列）。名字大小写不敏感唯一、`root` 归一化并拒绝点段、上限 64；服务开启时不允许删掉 / 改掉最后一个 WebDAV 账号（400）；只有本机 / 主人会话能到（账号会话 403）；增删改即时生效 |
| GET / PUT | /api/system/remote | 远程访问：`{enabled, allowed_ips:[], allowed_hosts:[], password_set}`；PUT 可带 `password`（省略 / 空 = 不改），开启需已有密码、且白名单至少一条（IP 或域名）；开 ↔ 关即换绑监听地址（`0.0.0.0` ↔ `127.0.0.1`），换绑失败返回 500 且不落盘 |

同步任务（`/api/sync/tasks`，持久化在 `<config_dir>/sync-tasks.toml`）：方向二选一——上传到云盘 / 下载到本地（底层库只支持单向，无双向）；计划为手动 / 间隔（≥5 分钟）/ 每天定时，上传方向另支持文件夹变化自动跑（事件停歇 5 秒触发、两次运行至少间隔 30 秒）。安全护栏：自动执行（定时 / 监控）永不删除；手动镜像删除在来源为空或来源目录不存在时不出手；「镜像删除 + 云端根目录 / 盘符根」在保存时拒绝。任务的一次运行就是一个普通传输任务（进度走 SSE）。

后端细节要求：
- `cloud139` 以 **vendored 本地补丁版**（`vendor/cloud139`，上游 5.2.0、源提交 `36ed8ef`，见其 README.md）引入，本地补丁三处：① `FileItem::for_test`（`FileItem` 是 `#[non_exhaustive]`，宿主脱网单测的构造入口）；② 目录下载的进度对象按整份计划一次性登记（`plan_progress`——上游每开始一个文件才登记，进度条会反复跳 100% 再回落）；③ 取下载直链 `PersonalDrive::download_url` / `download_url_by_id`（上游只内部使用；直链是对象存储预签名 URL，不绑定 IP / UA，2026-12-20 真机验证）。流式读不用补丁：上游 5.0 的 `open_file_with_options` → `OpenedFile`（可 Range、不落盘，WebDAV 边下边传用）。回收站与时区两处老补丁已随上游 5.1 落地、本地版删掉（回收站用 `list_trash_with_options` / `restore_from_trash` / `purge_from_trash`）。
- **目录列表 TTL 缓存**（`list_cache.rs`）：每目录全量条目缓存 5 分钟，写操作（mkdir/rename/move/copy/delete/upload）精准失效目标目录及后代，同步执行后整体清空；`/api/files/list` 的分页只是缓存切片，`stat_remote`（预览定位）同样吃缓存。实测冷 922ms → 热 7ms。
- 每次操作前检查 `is_token_refresh_due()` → `refresh_token_if_due()` → 原子持久化（tokio Mutex 单飞防并发续期）。
- 进度桥接：`Cloud139::with_progress` 工厂 → 每任务独立 `TransferProgress` 实现 → 更新任务注册表 + tokio broadcast → SSE。
- `ClientError` → JSON `{code, message}` + 正确 HTTP 状态码；凭据 token 绝不进日志/响应。
- rust-embed 嵌入 `frontend/dist`：目录不存在时编译直接失败，构建前端必须先行。
- tracing 日志 + `tower-http` trace。
