# NEXT — 当前状态与接续步骤（压缩上下文后从这里继续）

> 最后更新：2026-12-16（凌晨）。项目约定见根目录 `AGENTS.md`；回收站接口调研在 `recycle-research.md`；上一轮交接见 `handoff-2026-12-15-ui-overhaul.md`。
> 提交链：`36ff205`（WebDAV）→ `afd0b44`（桌面化 / 同步任务 / 图片 / 下载落盘）→ `3ec6f20`（回收站 + 传输修复）→ `40f5557`（应用图标）→ `343d763`（文档）。

## 0. 一句话现状

用户点名的几件事都做完并提交了：回收站、logo（选定的 a-2「C 形波涛」已矢量重画）、上游 PR 转正。**压缩时有一件进行中的修复没完**（第 1 节），其余全部真机验收通过（第 4 节）。

## 1. 进行中（压缩时未完，恢复后先处理）

**`favicon.svg` 是坏的，正在修。** 现象：用户在浏览器打开 `/favicon.svg`、在 PWA 侧栏顶部都看到「缺一块」——上臂 + 浪头那条路径整条没画出来。
- 原因：`frontend/scripts/render-icons.mjs` 的 `svgFavicon()` 用 `String.replace('url(#gt)', 'url(#g)')` 改渐变 id，字符串模式**只替换第一处**；`svgTray()` 输出里 `url(#gt)` 有两处，第二条 path 仍引用不存在的 `#gt`，于是不渲染。这是我（主智能体）写的 bug。托盘 PNG / ICO / PWA 三张是脚本拿完整 SVG 直接渲染的，**没有问题**。
- 一开始误诊成「16px 下笔画太细」并派了子智能体重做 16px 字形，随后叫停并改成：只修 `svgFavicon`（`replaceAll`）、保留现有 `*_TRAY` 几何、加「程序化验收」五条检查（四个象限都要有墨 / 开口与内腔通透 / 背脊竖向连续 / 主体占比），重新生成全套资源，出一张对照图 `logo\check-16.png`。
- 子智能体会话：`ses_d857a33daffel0v0AscxabsU6B`（`zhipuai-coding-plan/glm-5.3-flash`）。压缩时它还在跑；若迟迟没有汇报，直接看现场：`frontend/public/favicon.svg` 里应当只有 `id="g"` 和两处 `url(#g)`。

**恢复后的步骤（按序）：**
1. 收子智能体汇报 → 逐条复核：`grep -o 'id="[a-z]*"\|url(#[a-z]*)' frontend/public/favicon.svg | sort | uniq -c` 必须是 `1 个 id="g"` + `2 个 url(#g)`；看 `logo\check-16.png`（16px@1x 必须像 C，上臂 / 背脊 / 浪尾 / 开口四边都在）。
2. `cd frontend && npm run build` → `taskkill //IM cirrus.exe //F` → `cargo build -p cirrus`（托盘 PNG 是编译期 `include_bytes!`，重新生成后必须重编）→ `./target/debug/cirrus.exe --hidden`（后台，日志重定向到 `C:\Users\user\AppData\Local\Temp\opencode\cirrus-debug.log`）。
3. 自己在 1 倍密度下截一次侧栏顶部放大图确认（写法：puppeteer-core 无头 Chrome，`deviceScaleFactor: 1`，对 `aside img` 的盒子截图后 `image-rendering: pixelated` 放大 8 倍拼图）。**不要只在 2 倍密度下看**——这次就是被 2 倍密度下的好效果骗了。
4. 提交：`frontend/scripts/render-icons.mjs`、`frontend/public/*`、`crates/cirrus/assets/*`、`crates/cirrus/src/main.rs`（见下）、`specs/NEXT.md`。提交信息中文。
5. 告诉用户：PWA 窗口被 Service Worker 缓存着旧文件，要**关掉重开**（或按两次 Ctrl+R）才能看到新图标。

**其它未提交改动：**
- `crates/cirrus/src/main.rs`：`use tracing_subscriber::fmt::writer::MakeWriterExt;` 加了 `#[cfg(debug_assertions)]`——它只在 debug 分支（`.and(stdout)`）用到，release 构建报「unused import」。**尚未用 release 配置验证**（dev 的 clippy 看不出来）。
- `specs/recycle-research.md`：从临时目录挪进来的调研报告（用户要求挪进项目）。
- `logo\`（项目根目录，已 gitignore，内容 `*`）：候选图、对照图、`cirrus-master.svg`（大尺寸母版的独立副本）。用户会翻看。

## 2. 图标做完后的收尾

6. **release 构建与冒烟**：`cargo build --release`（上次 8 分 38 秒）→ 确认零警告 → `taskkill //IM cirrus.exe //F` → `./target/release/cirrus.exe --hidden`（release 无控制台）→ 13900 响应、日志有「托盘图标已创建」、`(Get-Item target\release\cirrus.exe).VersionInfo` 显示 Cirrus 0.1.0 → `./target/release/cirrus.exe --quit` 后进程数归零 → 再以 `--hidden` 启动一个服务留给用户用（debug 或 release 皆可；debug 读磁盘上的 `frontend/dist`，release 是编译期嵌入）。
7. 临时目录 `C:\Users\user\AppData\Local\Temp\opencode\` 里本轮剩下的：`shot-dpr.png`、`cirrus-debug.log`（在用）。别的项目的文件不要动（`cirrus-baseline`、`cirrus-server.log` 不是这次建的，用途不明，先留着）。

## 3. 接下来做什么（建议，按优先级，供用户挑）

**收尾类（建议都做，工作量小）**
- **更新体验**：前端由 vite-plugin-pwa 的 Service Worker 缓存，后端更新后界面可能停在旧版（这次 favicon 就被缓存了）。改成 `registerType: 'autoUpdate'` 或加「有新版本，刷新」提示；`GET /api/system/info` 带上版本号（`CARGO_PKG_VERSION`），设置页显示。
- **diag 一键回归**：`frontend/scripts/diag-all.mjs`——先备份 `%APPDATA%\cirrus\config.toml`，按序跑 sync-tasks → local → recycle → webdav → ui → clip → desktop，结束后恢复配置并重启服务。`diag-webdav` / `diag-desktop` 每次都会改写用户配置，靠人记着恢复已经出过两次险。
- **diag 脚本清理自己的回收站条目**：`diag-sync-tasks` / `diag-webdav` / `diag-clip` 删掉的临时目录都留在用户回收站里（规矩已写进 `AGENTS.md`，脚本还没改）。抽一个共享 helper：按「id + 名字前缀」双重匹配后调 `/api/recycle/delete`。
- **防再犯的锁**：把 `state.replace_settings(next)` 换成闭包式 `update_settings(|current| AppSettings { .. })`，读锁在闭包返回时就释放，从结构上杜绝「读锁写进实参」的自锁（这次开 WebDAV 锁死整个服务的那类 bug）。
- **mock 对齐真实后端**：`POST /api/upload` mock 返回 `{received}`，真实是 `{task_id}`；逐个核对一遍 `AGENTS.md` 里「改接口要三处同步」那条。

**回馈上游**
- 回收站三个接口（`recycle_list_page` / `recycle_restore` / `recycle_delete`）整理成第三个 PR（fork `WuJunkai2004/cloud139`，先开 issue 再开 PR，正文用 `--body-file`，放行前复核隐私信息）。等用户用一段时间确认稳定再做。

**功能候选（未做）**
- 「发送到 Cirrus」：资源管理器右键上传。单实例探测与 `/api/upload/local` 都已具备，差 `cirrus.exe --upload <paths>` 转交运行中实例 + 注册表项 + 设置页开关。
- 托盘气泡通知：网页通知需要授权，拒授权的用户收不到完成提醒；托盘气泡不需要。
- 会话恢复分屏结构（现在只还原每个标签第一窗格的路径）。
- 文件夹右键「查看此文件夹的图片」：后端 `GET /api/gallery?path=` 已支持限定目录。
- 图片页首次加载慢（缩略图要下载原图现做）：后台预生成可见范围内的缩略图。
- 同步任务的内容校验（按哈希比较，而非仅大小 / 时间）。
- WebDAV 传输进度进传输页。
- 内置 HTTPS；回收站「清空」（调研只有官方前端一个来源，没做）。

## 4. 真机验收记录

- `diag-sync-tasks` 32/32、`diag-local` 14/14（选择器段需 `CIRRUS_DIALOG_TEST=1`）、`diag-webdav` 71/71、`diag-ui` 14/14、`diag-clip` 7/7、`diag-desktop` 16/16、`diag-recycle` 28/28（最后一次界面回归在图标提交前）。
- 回收站：真实条目上验证了还原（目录带文件回原位）与彻底删除；回收站页 / 右键菜单 / 确认弹窗截图核对通过（确认弹窗只截图后取消）。
- 传输：真实下载 104320 / 104320、上传 14 / 14；传输页刷新后能看到历史任务与备注。
- 回收站清理：按「名字以 `cirrus-` 开头」清掉了 32 条验收脚本留下的测试目录；**剩 28 条没动**（名字是 `sub`、`a.txt` 这类通用名，很可能也是同步脚本的残留，但无法按名字证明），已告知用户可在回收站页自行删除，或等 30 天自动清除。
- exe：debug 构建的文件属性显示 Cirrus 0.1.0，关联图标 32×32；release 构建成功过一次（有 1 条 unused import 警告，已修待验）。
- 图标：PWA 三张、托盘 32、ICO 四尺寸经看图核对无误；**favicon.svg 曾是坏的（见第 1 节）**。

## 5. 教训（这次新增）

- **别在 2 倍密度下判断小尺寸图标**：只在 `deviceScaleFactor: 2` 下截图会掩盖 1 倍密度的问题；小图标必须看 16px@1x 的放大图，最好有程序化的墨迹检查。
- **目视诊断要先排除「文件本身坏了」**：这次先入为主以为是笔画太细，差点让子智能体白重做一遍；直接打开 `/favicon.svg`（用户做了，我没做）就能立刻看出是整条路径缺失。
- JS 的 `String.replace` 传字符串只替换第一处——批量替换用 `replaceAll` 或带 `g` 的正则。
- **改了共享状态的锁语义必须重跑所有会写它的验收**（WebDAV 死锁就是这样漏的）；优雅退出要盘点所有不会自己结束的响应（SSE）。
- 调研来的云端接口必须先**只读**打一次真实账号（回收站每页上限 100 就是真机才暴露的）；验收脚本自己也会有 bug（回收站条目名不带开头的斜杠）。
- `diag-desktop` / `diag-webdav` 会改写用户的 `config.toml`，每次跑完恢复成三行：`port = 13900` / `auto_open = true` / `enable_thumbs = true`。
- rc 脚本的引号字符串里反斜杠是转义符，路径要写双反斜杠。
- 仍然有效的旧教训：会弹系统对话框 / 窗口的测试必须显式开启且有人在电脑前；子智能体并发上限约 5 个；`/api/system/info` 的 `account` 是手机号，不复述；子智能体的汇报要逐条复核（这次靠这个抓到了 SSE 没带 `note`、mock 的 limit 上限）。
- 用户的偏好：希望产物放在项目目录里看得见（临时目录里的东西他找不到）；不可跟踪的资料放 `.gitignore` 内容为 `*` 的目录（如 `logo\`）。

## 6. 已知待定点

- 「下载到…」前端的 409 覆盖确认是死代码；同步页「下次运行」不自动前移；恢复旧文件失败会留下 `.cirrus-old-*`；图片接口对不存在的起点返回 200 + 空结果。
- 回收站条目的 `parent_id` 在真实账号上恒为 `null`（云端不返回），所以页面上不显示「原位置」；`remaining_days` 实测为整数（29）。
- 上游 PR #25 / #27 是 fork PR，没有 CI check，等维护者；提交者邮箱是用户的私人 QQ 邮箱（已告知）。
