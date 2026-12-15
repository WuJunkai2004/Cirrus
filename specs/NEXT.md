# NEXT — 当前状态与接续步骤（压缩上下文后从这里继续）

> 最后更新：2026-12-16（凌晨）。项目约定见根目录 `AGENTS.md`；上一轮交接见 `handoff-2026-12-15-ui-overhaul.md`。
> 提交链：`36ff205`（WebDAV）→ `afd0b44`（桌面化 / 同步任务 / 图片 / 下载落盘）→ `3ec6f20`（回收站 + 传输修复）→ `40f5557`（应用图标）→ 文档提交。

## 0. 一句话现状

用户点名的几件事都做完并提交了：回收站、logo（选定的 a-2「C 形波涛」已矢量重画并接入全套图标）、上游 PR 转正。全部真机验收通过（见第 3 节）。**只剩 release 构建与冒烟没做**（见第 2 节）。

## 1. 这次会话完成了什么

| 主题 | 结论 |
|---|---|
| 回收站 | `GET /api/recycle`、`POST /api/recycle/restore`、`POST /api/recycle/delete`；侧栏「回收站」页（多选 / 右键菜单 / 彻底删除二次确认）。vendored 库新增第三处本地补丁（上游没有）。云端每页上限 100。没做「清空回收站」（单一来源）。 |
| Logo | 矢量母版 + 小尺寸优化版；favicon、PWA 192 / 512 / maskable、32px 托盘、多尺寸 ICO，`build.rs` 把 ICO 与版本信息嵌进 exe；侧栏顶部用新 logo。渲染脚本 `frontend/scripts/render-icons.mjs`。 |
| 上游 | PR #25 / #27 已转正式 PR（fork PR 没有 CI check，等维护者）。提交者邮箱是用户的私人 QQ 邮箱（已告知）。 |
| 文档 | `AGENTS.md` / `DESIGN.md` 跟上了全部改动；vendor README 补丁清单三处。 |

真机抓到并修掉的 bug（单测都是绿的）：
1. `api/webdav.rs` 把 `settings.read()` 写进 `replace_settings` 的实参 → 读写锁自锁，开一次 WebDAV 整个服务挂死。
2. 退出时 SSE 无限流让优雅关闭永远等待 → SSE 随退出请求结束 + 5 秒看门狗。
3. 云端限制回收站每页 ≤ 100，我们上限写成了 200。
4. 传输 store 按旧 mock 的 `{active, finished}` 读列表 → 刷新后历史任务不显示。
5. `FileProgress::new` 的 `expected` 从 0 起步 → 总量翻倍，已完成任务进度条停在 50%。

## 2. 接下来按顺序做

1. **release 构建与冒烟**：`cargo build --release`（约 5 分钟以上）→ `taskkill //IM cirrus.exe //F` → `./target/release/cirrus.exe --hidden`（release 无控制台）→ 确认 13900 响应、托盘图标创建、`(Get-Item …\cirrus.exe).VersionInfo` 有「Cirrus 0.1.0」→ `./target/release/cirrus.exe --quit` 确认进程退干净 → 重新以 `--hidden` 启动调试服务（或直接留着 release 运行，二者都能用）。
2. 清理临时目录 `C:\Users\user\AppData\Local\Temp\opencode\` 里本轮的东西：`recycle-research.md`、`logo/`、`yun139-web/`（8.9M 的官方 bundle，可删）、`progress-check.mjs`、`shot-*.png`、`commit-msg.txt`、`test.res`（如有）、`*.tsbuildinfo`。别的项目的文件不要动（`cirrus-baseline`、`cirrus-server.log` 不是这次建的，没查过用途，先留着）。
3. 候选的下一步（供用户挑，都未做）：见第 5 节。

## 3. 真机验收记录

- `diag-sync-tasks` 32/32、`diag-local` 14/14（选择器段需 `CIRRUS_DIALOG_TEST=1`）、`diag-webdav` 71/71、`diag-ui` 14/14、`diag-clip` 7/7、`diag-desktop` 16/16、`diag-recycle` 28/28。
- 回收站：真实条目上验证了还原（目录带文件回原位）与彻底删除；回收站页 / 右键菜单 / 确认弹窗截图核对通过（确认弹窗只截图后取消）。
- 传输：真实下载 104320 / 104320、上传 14 / 14；传输页刷新后能看到历史任务与备注。
- 回收站清理：按「名字以 `cirrus-` 开头」清掉了 32 条验收脚本留下的测试目录；**剩 28 条没动**（名字是 `sub`、`a.txt` 这类通用名，很可能也是同步脚本的残留，但无法按名字证明），已告知用户可在回收站页自行删除，或等 30 天自动清除。
- exe：文件属性显示 Cirrus 0.1.0，关联图标 32×32。

## 4. 教训（这次新增）

- **改了共享状态的锁语义必须重跑所有会写它的验收**（WebDAV 死锁就是这样漏的）。
- 优雅退出要盘点所有不会自己结束的响应（SSE、长下载流）。
- 调研来的云端接口必须先**只读**打一次真实账号：分页上限（100）就是真机才暴露的；验收脚本也有 bug（回收站条目名不带开头的斜杠）。
- `diag-desktop` / `diag-webdav` 会改写用户的 `config.toml`，每次跑完恢复成三行：`port = 13900` / `auto_open = true` / `enable_thumbs = true`。
- rc 脚本的引号字符串里反斜杠是转义符，路径要写双反斜杠。
- 之前的教训仍有效：会弹系统对话框 / 窗口的测试必须显式开启且有人在电脑前；子智能体并发上限约 5 个；`/api/system/info` 的 `account` 是手机号，不复述；子智能体的汇报要逐条复核（这次靠这个抓到了 SSE 没带 `note`、mock 的 limit 上限）。

## 5. 待定点 / 候选

- diag 脚本删临时目录会进用户回收站：`diag-sync-tasks` / `diag-webdav` / `diag-clip` 还没在 `finally` 里清自己的条目（规矩已写进 `AGENTS.md`，脚本待补）。
- 回收站能力稳定后可以整理成第三个上游 PR（`recycle_list_page` / `recycle_restore` / `recycle_delete`）。
- 「下载到…」前端的 409 覆盖确认是死代码；同步页「下次运行」不自动前移；恢复旧文件失败会留下 `.cirrus-old-*`；图片接口对不存在的起点返回 200 + 空结果。
- 候选：托盘气泡通知、恢复分屏结构、文件夹右键「查看全部图片」、「发送到 Cirrus」、同步内容校验、WebDAV 进度进任务页、内置 HTTPS。
