# NEXT — 当前状态与接续步骤（压缩上下文后从这里继续）

> 最后更新：2026-12-16（凌晨）。项目约定见根目录 `AGENTS.md`；回收站接口调研在 `recycle-research.md`；上一轮交接见 `handoff-2026-12-15-ui-overhaul.md`。
> 提交链：`36ff205`（WebDAV）→ `afd0b44`（桌面化 / 同步任务 / 图片 / 下载落盘）→ `3ec6f20`（回收站 + 传输修复）→ `40f5557`（应用图标）→ `343d763`（文档）→ `8d0d234`（文档）→ `47249a3`（修复 favicon）。

## 0. 一句话现状

用户点名的几件事都做完并提交了：回收站、logo（选定的 a-2「C 形波涛」已矢量重画并接入全套图标）、上游 PR 转正。favicon 缺上臂的 bug 已修并提交。工作区干净。**只剩 release 构建与冒烟没做**（第 1 节）；之后的计划在第 2 节，供用户挑。

## 1. 接下来按顺序做

1. **release 构建与冒烟**：`cargo build --release`（约 8 分半）→ 确认零警告（上一次 release 构建有 1 条 `unused import: MakeWriterExt`，已改成 `#[cfg(debug_assertions)]` 导入，**尚未用 release 配置验证**；dev 的 clippy 看不出来）→ `taskkill //IM cirrus.exe //F` → `./target/release/cirrus.exe --hidden`（release 无控制台）→ 确认 13900 响应、日志里有「托盘图标已创建」、PowerShell `(Get-Item target\release\cirrus.exe).VersionInfo` 显示 Cirrus 0.1.0 → `./target/release/cirrus.exe --quit` 后进程数归零 → 再以 `--hidden` 启动一个服务留给用户用（debug 或 release 皆可；debug 读磁盘上的 `frontend/dist`，release 是编译期嵌入）。
   - 压缩前可能已经有一次 release 构建在后台跑过（基于 `47249a3` 之前的代码或正在跑）；重跑一次 `cargo build --release` 是幂等的，只会增量编译。
2. **提醒用户**：PWA 窗口被 Service Worker 缓存着旧文件，要**关掉重开**（或按两次 Ctrl+R）才能看到修复后的图标。这个「更新后界面停在旧版」的问题本身列在第 2 节。
3. 临时目录 `C:\Users\user\AppData\Local\Temp\opencode\` 里本轮剩下的只有 `cirrus-debug.log`（在用）。别的项目的文件不要动（`cirrus-baseline`、`cirrus-server.log` 不是这次建的，用途不明，先留着）。
4. `config.toml` 应保持用户原来的三行：`port = 13900` / `auto_open = true` / `enable_thumbs = true`（`diag-webdav` / `diag-desktop` 会改写它）。

## 2. 接下来做什么（建议，按优先级，供用户挑）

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

## 3. 真机验收记录

- `diag-sync-tasks` 32/32、`diag-local` 14/14（选择器段需 `CIRRUS_DIALOG_TEST=1`）、`diag-webdav` 71/71、`diag-ui` 14/14、`diag-clip` 7/7、`diag-desktop` 16/16、`diag-recycle` 28/28。`diag-ui` 在 favicon 修复后重跑过（14/14）。
- 回收站：真实条目上验证了还原（目录带文件回原位）与彻底删除；回收站页 / 右键菜单 / 确认弹窗截图核对通过（确认弹窗只截图后取消）。
- 传输：真实下载 104320 / 104320、上传 14 / 14；传输页刷新后能看到历史任务与备注。
- 回收站清理：按「名字以 `cirrus-` 开头」清掉了 32 条验收脚本留下的测试目录；**剩 28 条没动**（名字是 `sub`、`a.txt` 这类通用名，很可能也是同步脚本的残留，但无法按名字证明），已告知用户可在回收站页自行删除，或等 30 天自动清除。
- exe：debug 构建的文件属性显示 Cirrus 0.1.0，关联图标 32×32。
- 图标：PWA 三张、托盘 32、ICO 四尺寸经看图核对；favicon 在 **1 倍密度 16px** 下是完整的 C（放大 8 倍核对过，白底 / 深底都清楚）；渲染脚本的五条程序化检查全过（四象限墨数 左上 23 / 左下 25 / 右上 9 / 右下 17；开口区 3；内腔 1；背脊竖条每行 ≥ 1；总墨 74、外接框 13×13）。

## 4. 教训（这次新增）

- **别在 2 倍密度下判断小尺寸图标**：只在 `deviceScaleFactor: 2` 下截图会掩盖 1 倍密度的问题；小图标必须看 16px@1x 的放大图，并且要有程序化的墨迹检查（`render-icons.mjs` 现在每次运行都跑）。
- **目视诊断要先排除「文件本身坏了」**：favicon 缺一块，我先入为主以为是笔画太细，差点让子智能体白重做一遍；其实是我拼 `favicon.svg` 时 `String.replace` 只替换了第一处渐变 id，第二条路径整条没渲染——用户直接打开 `/favicon.svg` 一眼就看出来了。批量替换用 `replaceAll` 或带 `g` 的正则。
- puppeteer 的 `page.screenshot()` 返回 Uint8Array，`.toString('base64')` 不生效，要 `Buffer.from(buf).toString('base64')`；拼图页面要等 `document.images` 全部 `complete` 再截图。
- **改了共享状态的锁语义必须重跑所有会写它的验收**（WebDAV 死锁就是这样漏的）；优雅退出要盘点所有不会自己结束的响应（SSE）。
- 调研来的云端接口必须先**只读**打一次真实账号（回收站每页上限 100 就是真机才暴露的）；验收脚本自己也会有 bug（回收站条目名不带开头的斜杠）。
- `diag-desktop` / `diag-webdav` 会改写用户的 `config.toml`，每次跑完恢复成三行。
- rc 脚本的引号字符串里反斜杠是转义符，路径要写双反斜杠。
- 仍然有效的旧教训：会弹系统对话框 / 窗口的测试必须显式开启且有人在电脑前；子智能体并发上限约 5 个；`/api/system/info` 的 `account` 是手机号，不复述；子智能体的汇报要逐条复核（这次靠这个抓到了 SSE 没带 `note`、mock 的 limit 上限；它也有误报，比如「`logo\` 没被 gitignore」，要用 `git status` 核实）。
- 用户的偏好：希望产物放在项目目录里看得见（临时目录里的东西他找不到）；不可跟踪的资料放 `.gitignore` 内容为 `*` 的目录（如 `logo\`）；界面上很在意细节（图标缺一块、进度条停在 50% 这种一眼能看出的瑕疵要主动查）。

## 5. 已知待定点

- 「下载到…」前端的 409 覆盖确认是死代码；同步页「下次运行」不自动前移；恢复旧文件失败会留下 `.cirrus-old-*`；图片接口对不存在的起点返回 200 + 空结果。
- 回收站条目的 `parent_id` 在真实账号上恒为 `null`（云端不返回），所以页面上不显示「原位置」；`remaining_days` 实测为整数（29）。
- 上游 PR #25 / #27 是 fork PR，没有 CI check，等维护者；提交者邮箱是用户的私人 QQ 邮箱（已告知）。
- 图标程序化检查里右上象限（9，下限 8）与总墨（74，下限 70）余量偏小，再动几何时这两项最先破线。
