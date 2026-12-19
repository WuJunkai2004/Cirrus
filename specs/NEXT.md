# NEXT — 下一轮要做的事

> 最后更新：2026-12-19。这一份只写**下一轮**：做完、提交之后，整份重写成再下一轮的内容，不留历史。全部计划见根目录 `todo.md`，项目约定见根目录 `AGENTS.md`。

## 收尾：外壳改版（代码已提交，等用户亲手验证）

用户在做体验测试，会连续、快速地报问题：每条都要明确回应（做完了 / 没做完、原因）。**体验测试永远交给用户**，自动化只做 mock 冒烟，不要长时间跑真机测试。

- [ ] 用户在真实窗口里过一遍：横幅在所有页面恒三行（切标签页时内容卡片不跳）、侧栏拖宽（默认 220px，160–400px，松手记住）、固定项上方那条细线、设置页第 3 行的面板跳转、精简后的文案（设置页「模糊」「透明度」「到期时间」等）。有不对的逐条修 → mock 冒烟 → 提交 → 构建（debug 实例读磁盘上的 `frontend/dist`，窗口会自更新，不用提醒重开）。
- 回收站里 12-16 留下的 4 条旧测试条目（`cirrus-剪贴板测试-mxow5zea`、`cirrus-sync-test-mxow4mng` 及 `-guard` / `-mirror`）：**用户明确说不用动**——别再提，也别顺手清。
- [ ] 本轮没跑的 diag：`diag-remote`（新 exe 已就绪，可以直接跑）、`diag-sync-tasks`、`diag-webdav`、`diag-update`、`diag-desktop`；`diag-dnd` 仍标记「别跑」，先改成只用自建临时目录。**跑会写云盘的脚本之前先告诉用户**，写操作只落 `/cirrus-test/`。

## 第 3 轮：账号登录网页

完整说明在 `todo.md`。**动手前先跟用户确认一次**：有没有「给别人用浏览器看某个文件夹」的场景；没有就不做、从 `todo.md` 删掉。确认要做，再把执行细节展开到这里。

## 环境

- 用户实例：`target\debug\cirrus.exe`（debug），由 `powershell Start-Process … -WindowStyle Hidden` 拉起的独立进程，监听 `0.0.0.0:13900`（「允许远程连接」开着）。日志 `%LOCALAPPDATA%\cirrus\logs\cirrus.log`；`config.toml` 里 `auto_open = true`，后台拉起必须带 `--hidden`。
- WebDAV 挂在 `/dav`（设置里开着，账号 `demoUser`）；远程白名单：IP `203.0.113.52`（dav-client），域名 `203.0.113.119` / tailnet 域名 / `desk`。**别动 `demoUser` 账号**。
- 冒烟跑法见 `AGENTS.md`「验证与测试」；mock（13901）/ dev（5173、5174）跑完必须收干净。
- 留给用户亲手验证的（自动化做不了）：Windows 映射网络盘连 `http://127.0.0.1:13900/dav/`；dav-client 用 `demoUser` 连 `http://203.0.113.119:13900/dav/` 读写。
