# NEXT — 下一轮要做的事

> 最后更新：2026-12-18。这一份只写**下一轮**：做完、提交之后，整份重写成再下一轮的内容，不留历史。全部计划见根目录 `todo.md`，项目约定见根目录 `AGENTS.md`。

## 第 1 轮：网络与 WebDAV

目标：主服务只监听一个端口；「谁能从外面连」只有一份白名单，网页和 WebDAV 共用。

### 已定下的决定（用户拍板，不再问）

- WebDAV 挂到主服务的 `/dav`，取消独立端口 13980；`[webdav]` 只剩 `enabled` + `users`。
- 白名单（IP + 域名）网页与 WebDAV 共用；「允许远程连接」与「启用 WebDAV」两个开关各自独立。
- 「允许远程连接」合成一道开关，开了就是监听 `0.0.0.0`；`[remote]` 去掉 `listen`。
- 设置页把「远程访问」挪到 WebDAV 上面——留到第 2 轮重排时一起做，本轮不动设置页布局。

### 任务清单

**1.1 WebDAV 挂到 `/dav`**

- [ ] 配置：`[webdav]` 去掉 `port` / `public`；旧键读入时丢弃并写回一次
- [ ] 路由：`/dav` 与 `/dav/*` 交给 dav-server，带 `/dav` 前缀（PROPFIND 返回的 href 必须带前缀，客户端靠它拼下一层路径）；WebDAV 关闭时 `/dav` 回 404；`/dav` 不能落到网页的兜底路由
- [ ] 规则：
  - 连接层的白名单闸门照常，`/dav` 自动受它保护（这是合并端口的主要收益）
  - 面向浏览器的规则（本机三规则、跨站检查、远程访问密码）不对 `/dav` 生效——`/dav` 只认账号密码
  - `harden`、OPTIONS 一律免凭据落兜底处理器、查不到账号的非 OPTIONS 请求一律 401，三条原样保留
- [ ] 接口：`GET / PUT /api/system/webdav` 去掉 `port` / `public` / `running` / `error`（不再有独立监听，也就没有端口冲突）；账号增删改后即时生效
- [ ] 前端：Service Worker 不接管 `/dav`；WebDAV 地址改成 `http://<主机>:<端口>/dav/`，「允许远程连接」开启时照旧列出局域网 / Tailscale 地址；设置页 WebDAV 卡去掉「公网访问」与端口
- [ ] 测试：`/dav` 的来源分类与拒绝路径、关闭时 404、无账号凭据 401、前缀映射；删掉独立监听的相关用例

**1.2 「允许远程连接」合成一道开关**

- [ ] 开启时校验：已设访问密码、白名单至少一条（IP 或域名），不满足回 400 并说明缺什么
- [ ] 配置：`[remote]` 去掉 `listen`；旧配置按 `enabled && listen == public` 折算成开，密码和白名单原样保留

**1.3 脚本与文档**

- [ ] `diag-webdav.mjs`：地址改 `/dav`；「公网绑定」段换成「白名单闸门对 `/dav` 生效」
- [ ] `diag-remote.mjs`：补 `/dav` 的用例（仍然只打回环地址；它自起的实例在 13921，两个本地代理在 13925 / 13926）
- [ ] mock 与冒烟：`/api/system/webdav`、`/api/system/remote` 的新形态（`verify-regressions.mjs` 的 WebDAV 账号管理与远程访问两节、`verify-regressions-remote.mjs`）
- [ ] `AGENTS.md` / `DESIGN.md` / `README.md`：WebDAV 不再是独立监听，相关的安全边界描述重写（等代码定型后再做）

### 现状：独立监听散落在哪

- `webdav/mod.rs`：`start()` 绑独立 `TcpListener`、`stop()`、`Instance`、`urls()`（回环 + 公网时各网卡 IPv4）、`build_router()`（按账号分发 + `harden` + `require_auth`）、`harden` / `is_root` / `destination_is_root`、`handlers_for` / `capability_handler` / `PlaceholderFs`。
- `api/webdav.rs`：`put()` 按 `need_restart` 停 / 起监听、`autostart()`、`start_and_store()`、`persist_users()`（账号变化就重启监听）、`snapshot_json()`（`running` / `error` / `port` / `public` / `urls`）。
- `state.rs`：`webdav_settings`、`webdav: Mutex<Option<Instance>>`、`webdav_error`；`main.rs`：启动时 `api::webdav::autostart`。
- `webdav/auth.rs`：`AuthState` 随监听构建（账号表 + 按对端 IP 的限速表）。
- `config.rs`：`WebdavSettings { enabled, public, port, users }`、`DEFAULT_WEBDAV_PORT`；`RemoteSettings { enabled, listen, … }`、`listen_host()`。
- 前端：`SettingsView.vue`（`wdPort` / `wdPublic`、「监听」下拉）、`api/types.ts`（`WebdavStatus` / `WebdavSetRequest` / `RemoteStatus` / `RemoteSetRequest`）、`api/system.ts`、`vite.config.ts`（workbox）。

### 已识别的坑（动手前先看）

1. **dav-server 自带前缀支持**：`DavHandler::builder().strip_prefix("/dav")`。请求路径与 `Destination` 头都按前缀解析（`DavPath::from_str_and_prefix`），PROPFIND 的 href 自动带前缀。先读它的实现，再决定用它还是自己剥前缀。
2. **`harden` 的根目录判定按「不带前缀」的路径算**（`is_root(req.uri().path())`、`destination_is_root`）：挂到 `/dav` 后 `DELETE /dav` 不再等于 `/`。这是当初 `DELETE /` 清空云盘那条事故的防线，改路由必须一起改；`rejects_destructive_requests_targeting_root` / `rejects_copy_move_onto_root` 这类用例改成带前缀的路径后必须保留。
3. **`guard.rs::classify` 现在不看路径**。Reject（重置）对 `/dav` 要照常生效；`origin_guard` 里 Local → `verify_origin`、Remote → 访问密码 + 跨站规则这两支要对 `/dav` 让路。WebDAV 客户端不发 `Sec-Fetch-*`、一般也不发 `Origin`，用的是 `PROPFIND` / `MKCOL` / `COPY` / `MOVE` / `LOCK` 这类方法，浏览器规则对它没有意义。分类是纯函数 + 表驱动单测，改规则必须补表。
4. **连接层 IP 闸**（`remote.rs::ip_gate_allows`）在 accept 后就按对端 IP 重置，不看路径：远程访问没开时非回环对端到不了 `/dav`。要用用例锁住。
5. **Basic 域现在是分开的**：网页 `realm="Cirrus"`，WebDAV `realm="Cirrus WebDAV"`。同一个端口之后必须保持不同，否则浏览器会把一方的密码缓存放给另一方用。
6. **账号增删改的生效方式**：现在是「重启监听」（处理器表与凭据表随监听构建）。没有独立监听之后要改成不重启主服务的热替换。
7. **「启停 WebDAV」变成「路由在不在」**：`api/mod.rs::fallback` 会把非 `/api` 的 GET 回退成 `index.html`，`/dav` 关闭时的 404 不能落到它上面。
8. **Service Worker**：workbox 现在只配了 `navigateFallback: 'index.html'`（没有运行时缓存规则），要把 `/dav` 排除在导航兜底之外。dev 代理只转 `/api`，`/dav` 不经 vite。
9. **旧配置迁移**：`WebdavSettings` 的自定义 `Deserialize` 现在只接住主账号三个旧键；`port` / `public` 与 `[remote]` 的 `listen` 会被 serde 静默丢弃。要让「发现旧键就写回一次」（`has_legacy_webdav_owner` 的写法）也认它们。
10. **限速**：WebDAV 与远程访问密码的限速表按对端 IP 计数、互不相干。经反向代理时对端都是代理，限速会误伤——既有行为，本轮不处理，别顺手改。

**注意**

- 网页和 WebDAV 成了同一个源：两个 Basic 域不同，但浏览器可能把 WebDAV 的密码缓存给网页用。WebDAV 客户端都是独立程序，不受影响；不要在装了应用的浏览器里打开 `/dav`。
- 主端口被占用会自动 +1，WebDAV 地址会跟着变；服务器上端口固定，不受影响。
- 反向代理必须透传 Host 并用 HTTP/1.1（和网页的要求相同）。

### 验收

- 脱网单测 + `diag-remote.mjs` 全过；冒烟全绿；重写后的 `diag-webdav.mjs` 完整跑一遍（会弹系统窗口的段落需要用户在场）。
- 真机：dav-client 用 `demoUser` 账号连 `http://203.0.113.119:13900/dav/` 读写正常；13980 不再监听。
- 用户真实配置的迁移：动手前备份 `%APPDATA%\cirrus\config.toml`，迁移后逐行对比——`[webdav]` 的 `port` / `public` 与 `[remote]` 的 `listen` 消失，账号、白名单、密码哈希原样保留。
- 「按对端 IP 重置」至今只有脱网单测（开发机上切公网会弹 Windows 防火墙提示）。用户的实例本来就开着「允许远程连接」，真机验收时顺带确认一次：非白名单来源拿不到任何字节。
- 收尾照 `todo.md` 的通用清单。

### 环境

- 用户实例：debug 版 `target/debug/cirrus.exe`，13900（公网监听）+ 13980（WebDAV），一个 WebDAV 账号 `demoUser`。它和 `diag-remote.mjs` 测的是同一个 exe：构建前先 `taskkill //IM cirrus.exe //F`，验收完重新拉起。
- `config.toml` 里 `auto_open = true`：后台拉起要带 `--hidden`，否则每次启动都弹浏览器。
- 调试日志重定向到 `C:\Users\user\AppData\Local\Temp\opencode\cirrus-debug.log`。同目录的 `cirrus-baseline\`、`cirrus-server.log` 不是我们建的，不要动；`after\` 是历史截图，可删。
- 冒烟用的 mock（13901）/ dev（5173、5174）当前都没在跑。
