# 交接：UI 全面改版（2026-12-14 ~ 12-15）

> 给下一个会话的上下文。长期约定在 `AGENTS.md`，架构与设计在 `DESIGN.md`；本文件只记录「做到哪了、还剩什么」，事情做完就删掉对应条目。

## 用户偏好

- 简体中文；喜欢直接行动，反感过度规划（原话：「你不要想具体的代码怎么写」「直接开智能体，不要反复思考」）。
- 界面文案要少：见 `AGENTS.md`「界面文案原则」。
- 「139 官方是否支持某能力」这类问题直接问用户，不要自己猜。
- 工作模式：主智能体统筹，GLM-5.3-Flash 子智能体执行，见 `AGENTS.md`「多个子智能体并行改代码」。

## 本轮已完成（已构建并验收）

| 模块 | 内容 | 验收 |
|---|---|---|
| 外壳 | 侧栏通到窗口顶部；files 视图右侧为一张连续玻璃卡（标签条 + 内容，激活标签与内容相连）；标签条不伸入原生窗口按钮区；标签右键菜单；Ctrl+Tab / Ctrl+1~9 等标签快捷键 | `diag-ui.mjs` |
| 三行头部 | 地址行（导航 + 可点击编辑的地址栏 + 搜索）+ 命令栏 `CommandBar.vue`（新建 / 剪切 / 复制 / 粘贴 / 重命名 / 删除 / 排序 / 查看 / 全部选中 / 刷新 / 向右拆分 / 向下拆分 / 关闭窗格，全部平铺；不够宽时只留图标，仍放不下才从右往左收进「更多」） | `diag-ui.mjs` + 多宽度实测 |
| 内部剪贴板 | `stores/clip.ts`，Ctrl+C / X / V，跨窗格跨标签；F2、F5、Alt+方向键、Ctrl+L、Ctrl+F/E | `diag-clip.mjs` 7/7 |
| 透明度 | 设置页「玻璃透明度」滑杆，映射到 `--app-glass-*` 变量 | `diag-ui.mjs` |
| 颜色标签 + 固定 | `stores/labels.ts`、`stores/pins.ts`；右键「颜色」色板行、「固定到侧边栏」；图标着色；标签页 / 侧栏色点、面包屑文字着色；重命名 / 移动 / 删除联动迁移或清除 | `diag-ui.mjs` |
| 属性 | `PropsDialog.vue`；右键「属性」「复制路径」「复制名称」 | 目视 |
| 后端加固 | `guard.rs` 请求来源校验（18 个单测）；缓存上限 thumbs 512 MiB / preview 2 GiB；vite dev 代理改写 Origin | `cargo test`、curl 实测 |
| 账号 | 设置页显示「自动续期：… 起」；账号状态静默刷新（10 分钟 / 回到窗口 / 进设置页） | 类型检查 |
| 右键菜单 | Win11 式：空白处菜单为 粘贴 / 粘贴上传 / 新建 › / 排序方式 › / 查看 › / 全部选中 / 刷新；`MenuList.vue` 统一行样式（固定图标位、行尾勾选与箭头）；`ContextMenu.vue` 支持多级子菜单（右缘翻转、上下不出屏、Esc 逐层关闭）；文案精简（无括号说明、无快捷键提示）；侧栏固定项导航后焦点落到窗格；条目菜单去掉 移动到 / 复制到 / 分享，色板 7 色（旧标签 cyan → blue、brown → orange 自动迁移） | `diag-ui.mjs` + 截图目视 |

后端已 `cargo build`（debug）并重启；`cargo clippy --all-targets` 零警告。右键菜单合并后主智能体修了子智能体没抓到的两处：色板样式因 scoped 放错组件整组失效（「无颜色」块不可见）；子菜单与父面板重叠 2px。

## 进行中

- WebDAV 服务已做完并验收，等用户在设置页试用后的反馈。UI 改版同理。

## 已知问题与注意点

- 右键菜单的两个小瑕疵（未处理，影响小）：子菜单没有悬停延迟，斜着移向子菜单时掠过相邻行会立刻收起（Win11 有安全三角形延迟）；鼠标停在禁用行上时已打开的子菜单不收起（禁用行 `pointer-events: none`，收不到 mouseenter）。
- Ctrl+T / Ctrl+W / Ctrl+Tab 是否能被页面收到取决于浏览器（PWA 窗口可能保留这些键），没有在真实 PWA 窗口里验证过。
- 用户浏览器右上角有一个浏览器自带的浮层按钮区（截图里约 340px 宽）。标签条的预留宽度取决于 `getTitlebarAreaRect()` 报的值；如果标签仍被遮挡，调 `useTitlebarArea.ts` 的 `controlsInset`。
- `.cirrus-glass-strong`（菜单 / 弹窗 / dock）默认不透明度从 78% 提到了 88%，比以前略实；用户还没评价。
- 命令栏显示文字的阈值是 63rem（全部按钮带文字实测 991px 加余量），窗格不够宽时只留图标。窗格窄于约 330px（三层以上分屏才会出现）时，栏上右侧的「排序 / 查看」会被裁掉，仍可用空白处右键菜单操作。
- 复制到源目录本身不会自动生成「副本」，会弹同名冲突确认（后端 API 限制）。
- `scripts/mock-server.mjs` 没有同步本轮的接口变化（如 `/api/auth/status` 的 `refresh_due` 是布尔值）；`/api/system/webdav` 已同步。

## WebDAV 服务（12-15 新增）

设置页「WebDAV」卡片：开关、公网访问、只读、端口（默认 13980）、账号、密码；保存即启停。独立监听 + Basic 认证，把云盘根目录暴露成 WebDAV。设计与约定见 `AGENTS.md`「WebDAV 服务」一节。

- **事故记录**：首轮验收脚本对真实云盘发了 `DELETE /`，dav-server 把它当成「清空根目录」逐项删除（它对根目录没有保护，删目录的方式是自己递归遍历）。用户 `/手机图片` 下 4 个文件夹被移入回收站、1 个文件夹的内容被部分删除，已告知用户去回收站还原。之后加了两道防护（针对根目录的写请求 403；DELETE 一律改写 `Depth: 0`），都由脱网单测锁定；并立了规矩：对接真实账号的脚本不得发「预期会被拒绝」的破坏性请求。
- 已知限制：
  - 公网模式是明文 HTTP（用户已知情），真要从外网访问还需路由器端口映射；Windows 首次监听 `0.0.0.0` 可能弹防火墙提示。
  - 带改名的 COPY（如资源管理器的「xxx - 副本」）经本机中转：下载再上传，大文件会占满整个请求时长并落一次盘。带改名的跨目录 MOVE 是「先改名再移动」，中间态窗口很短；极少数情况下（原目录已有同名条目）会先落到一个临时名，移动后再改回来，这一步失败只记日志。
  - 同名的 COPY 是云端异步任务：返回 201 后立刻读目标可能暂时 404。
  - 列目录走 5 分钟 TTL 缓存：手机端等外部改动最多 5 分钟后才在 WebDAV 里可见（本进程的写操作会立刻失效缓存）。
  - PUT 覆盖已有文件 = 先把旧文件移入回收站再上传；上传中途失败，旧文件在回收站里。
  - 限速按来源 IP：同一出口 IP 后的多个客户端共享计数；反向代理之后所有请求同源，限速会误伤。不支持 `X-Forwarded-For`。
  - 进程崩溃时正在进行的 PUT 会留下 `uploads_dir/<uuid>/` 暂存目录，设置页「清空缓存」可清。
  - 公网模式列出的局域网地址已排除代理虚拟网卡的保留网段（198.18.0.0/15）；Tailscale 一类的 100.64.0.0/10 地址会一并列出。
- 没做：内置 HTTPS、WebDAV 传输进度进任务页、按子目录暴露（现在只能暴露整个云盘根）。

## 仓库状态

- UI 改版已提交为 `eec7f59`。WebDAV 是之后单独的一个提交（用户已同意由主智能体提交）。
- `frontend/verify-ui-*.png`、`frontend/verify-*.png` 是验收截图，已加进 `.gitignore`。
- `vendor/cloud139/target/`（约 1.6 GB，跑库测试才生成）和 `vendor/cloud139/Cargo.lock` 已 gitignore，可随时删除释放空间。
- 调试服务：`target/debug/cirrus.exe`，`http://127.0.0.1:13900`，日志 `%LOCALAPPDATA%\Temp\opencode\cirrus-debug.log`。重启步骤：`taskkill //IM cirrus.exe //F` → `cargo build` → 后台启动。release 无增量，约 5 分钟，只在最终交付时做。

## 验证入口

```bash
cd frontend && npm run build            # vue-tsc 类型检查 + vite build；debug 后端即时读取 dist
node scripts/diag-ui.mjs                # 14 项界面断言 + verify-ui-*.png；只读云端
node scripts/diag-clip.mjs              # 内部剪贴板端到端；会新建临时目录并复制 1 个最小文件，结束时删除
node scripts/diag-webdav.mjs            # WebDAV 端到端 71 项；写操作只落在自建的临时目录里，结束时删除并关闭 WebDAV
cargo clippy --all-targets && cargo test -p cirrus   # 89 个单测，含根目录保护与「删目录是一次整体调用」
```

来源校验的 curl 冒烟：`-H "Origin: http://evil.example"` 的 POST、`-H "Host: evil.example:13900"`、`-H "Sec-Fetch-Site: cross-site" -H "Sec-Fetch-Mode: cors"` 都应 403；正常请求与 `-H "Sec-Fetch-Mode: navigate"` 的跨站导航放行。

## 候选优化（已向用户提出，尚未挑选）

网格缩放滑杆（状态栏）、超大目录虚拟滚动、详细信息窗格、原地重命名、主页显示固定 / 最近文件夹、拖文件夹到侧栏即可固定、重新打开已关闭标签页、`/api/auth/status` 在到期窗口内主动触发续期、传输并发与限速。
