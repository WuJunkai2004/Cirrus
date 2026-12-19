# NEXT — 下一轮要做的事

> 最后更新：2026-12-19。这一份只写**下一轮**：做完、提交之后，整份重写成再下一轮的内容，不留历史。全部计划见根目录 `todo.md`，项目约定见根目录 `AGENTS.md`。

## 账号权限的收尾（代码里已确认的未竟点）

- [ ] 服务端没登录 139 时，账号会话被「登录 Cirrus」遮罩挡住：`auth.gateVisible` 只看 `logged_in`，不分 会话身份——遮罩引导贴的是主人自己的 `authorization`，账号用户既没有这个凭据，账号会话也没有设置页可登录。要么给账号会话一条出路，要么明确提示「等待服务端登录 139」。
- [ ] 账号会话里越界地址被 `tabs.clampToRoot` 无声落到根文件夹（地址栏输入、恢复的会话路径都走它），没有任何提示；后端此时会回 403 `out_of_scope`，前端可补一条 toast 或视觉反馈。
- [ ] 图片页缓存不随根变化失效：`stores/gallery.ts` 只有 60 秒去重，`session.root` 变了（账号根文件夹被改、同一窗口换身份）`loadedAt` 也不重置，最长一分钟显示旧根的媒体。
- [ ] 跑一遍受影响的 diag 与冒烟：`diag-remote`（账号会话段是新加的，改 `guard.rs` / `api/accounts.rs` / `remote.rs` 后必须跑）、`diag-webdav`（建删账号已改走 `/api/system/accounts`）、`diag-sync-tasks`、`diag-update`、`diag-desktop`（放在所有验收之后）；`diag-dnd` 仍标记「别跑」。mock 冒烟要含新加的「账号会话受限形态」一节（起法见 `AGENTS.md`）。跑会写云盘的脚本之前先告诉用户，写操作只落 `/cirrus-test/`。

## 环境

- 用户实例：`target\debug\cirrus.exe`（debug），由 `powershell Start-Process … -WindowStyle Hidden` 拉起的独立进程，监听 `0.0.0.0:13900`（「允许远程连接」开着）。日志 `%LOCALAPPDATA%\cirrus\logs\cirrus.log`；`config.toml` 里 `auto_open = true`，后台拉起必须带 `--hidden`。
- WebDAV 挂在 `/dav`（设置里开着，账号 `demoUser`，在设置页「账号」卡）；远程白名单：IP `203.0.113.52`（dav-client），域名 `203.0.113.119` / tailnet 域名 / `desk`。**别动 `demoUser` 账号**。
- 冒烟跑法见 `AGENTS.md`「验证与测试」；mock（13901）/ dev（5173、5174、5175）跑完必须收干净。
- 留给用户亲手验证的（自动化做不了）：Windows 映射网络盘连 `http://127.0.0.1:13900/dav/`；dav-client 用 `demoUser` 连 `http://203.0.113.119:13900/dav/` 读写；远程用账号登录网页、确认只看得到自己的根文件夹。
