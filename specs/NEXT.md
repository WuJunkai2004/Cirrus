# NEXT — 当前状态与接续步骤（压缩上下文后从这里继续）

> 最后更新：2026-12-16。项目约定见根目录 `AGENTS.md`；回收站接口调研在 `recycle-research.md`；上一轮交接见 `handoff-2026-12-15-ui-overhaul.md`。
> 提交链：… → `c344c2a`（文档）→ `840ed01`（托盘）→ `7bc98a1`（云端文件夹选择器）→ `b890a2c`（侧栏固定项高亮）→ `41ad73f`（传输 0%）→ 本文档所在的提交（冒烟回归 + 文档）。

## 0. 一句话现状

用户边用边报的 5 个界面 / 桌面问题全部修完并提交，各自在浏览器或脱网单测里验证过；三组界面回归已并入 `npm --prefix frontend run verify`。工作区干净。用户现在运行的是 **debug 版**，没有未完事项。

## 1. 用户刚明确的偏好（重要，别忘）

- **只构建 debug，不构建 release**。原话：「现在没必要构建 release，只需要 debug，我还没满意到觉得你可以出 release 包，而且 release 构建太慢了」。除非用户明确说要出包，**不要再跑 `cargo build --release`**（一次 7 分钟左右）。
  - 改前端：`npm --prefix frontend run build` 即可——debug 版在运行时读磁盘上的 `frontend/dist`，用户刷新页面就能看到（PWA 窗口被 Service Worker 缓存时要关掉重开或按两次 Ctrl+R，每次都要提醒）。
  - 改后端：`taskkill //IM cirrus.exe //F` → `cargo build -p cirrus`（增量约 1 分钟）→ `./target/debug/cirrus.exe --hidden`（后台，日志重定向到 `C:\Users\user\AppData\Local\Temp\opencode\cirrus-debug.log`）。
  - `target/release/cirrus.exe` 在磁盘上但不是最新（不含传输 0% 的前端），别当交付物。release 构建本身验证过两次（零警告、版本信息 Cirrus 0.1.0、`--quit` 退干净）。
- **修复一律开子智能体**（`zhipuai-coding-plan/glm-5.3-flash`，并发 ≤ 5）：主智能体只做摸现场、写简报、划文件归属、复核汇报、浏览器实测、统一构建 / 重启 / 提交。用户会连续报问题，一个文件同一时间只能有一个属主。
- 用户在意一眼能看出的瑕疵（图标缺一块、0%、闪黑框、高亮不对），会自己反复试；这类问题修完要请用户亲手确认。
- 旧偏好仍有效：产物放项目目录里；不可跟踪的资料放 `.gitignore` 内容为 `*` 的目录（如 `logo\`）；会弹系统窗口的测试必须显式开启且有人在电脑前；允许主智能体直接提交（全中文提交信息）。

## 2. 本轮修了什么（根因，供追溯）

| 问题 | 根因 | 修法 |
|---|---|---|
| 托盘双击打开两次 | 托盘库 tray-icon 0.24 的窗口类没注册 `CS_DBLCLKS`，Windows 不发双击消息；双击 = 两组按下 / 松开，原先每次松开都打开 | `desktop/tray.rs::ClickGesture`：按系统双击时长（`GetDoubleClickTime`）做时间窗口，一次手势只开一次；9 个脱网单测 |
| 单击托盘闪终端 | 打开窗口用 `cmd /C start` 拉起 cmd.exe，主程序无控制台 → 子进程新开控制台 | 两处加 `CREATE_NO_WINDOW` |
| 「选择云端文件夹」双击后路径成 `/A/A/A` | 一行同时挂单击（按当前路径改 dir、不刷新）和双击（再按当前路径拼一次）；一次双击 = click、click、dblclick | 单击 = 选中、双击 = 进入；路径只按 `entriesDir` 拼；`goTo` 唯一导航入口 + `loadSeq`；加载中旧行移出 DOM |
| 侧栏固定项在子目录下也高亮 | `isActive` 写的是「等于或在其下」 | 归一化结尾斜杠后完全相等才高亮 |
| 刷新后已完成传输显示 0% | `GET /api/transfers` 里整次没内容的同步是 `0 / 0`，界面无条件画条，`percent()` 对 `total <= 0` 返回 0 | `stores/transfer.ts::transferProgress`：已成功一律 100%；终态且无字节不画条；传输页与传输坞共用 |

注意：「很卡、可以点多次」那个报障其实是确定性的逻辑 bug，网速快也会复现——以后遇到「卡」先排除逻辑问题。

## 3. 接下来做什么（候选，供用户挑）

- **托盘手感待用户确认**：单击开一次、双击开一次、不闪黑框（自动化不能模拟点击托盘）。若用户反馈仍不对，先看 `ClickGesture` 的时间窗口（`GetDoubleClickTime`）。
- 更新体验：前端被 Service Worker 缓存，每次改完用户都要重开窗口才生效（这轮提醒了好几次）。改成自动更新或「有新版本，刷新」提示；`GET /api/system/info` 带版本号，设置页显示。**这轮的痛点，建议优先。**
- diag 一键回归（自动备份 / 恢复 `config.toml`）；diag 脚本清理自己留在回收站的条目；`replace_settings` 改闭包式防自锁；mock 对齐真实后端（`POST /api/upload` 返回 `{task_id}`）。
- 回收站三个接口整理成上游第三个 PR（等用户确认稳定）。
- 小问题（已发现未修）：编辑器弹窗上再开选择器时按 Esc 会把两层弹窗一起关掉（两个 `GlassModal` 都监听 window 的 keydown，应只关最上层）。
- 功能候选：「发送到 Cirrus」右键上传、托盘气泡通知、分屏结构恢复、文件夹级图片视图、缩略图预生成、同步内容校验、WebDAV 传输进度进传输页。

## 4. 验收记录（本轮）

- 后端：`cargo test -p cirrus` 153 通过（含托盘新增 9 个）；`cargo clippy --all-targets` 零警告。
- 浏览器实测（mock 13901 + dev 5173，拦截接口成假数据 + 可控延迟）：选择器 22/22、固定项 7/7、传输 16/16。已并入 `npm --prefix frontend run verify`（共 45 项回归，主智能体连跑两遍退出码 0、无控制台错误）。
- `verify.mjs` 原第 8 节的探针文案「同步配置」早已随 UI 改版失效（现为「同步任务」），本轮修正——说明这个套件在改版后没跟着跑，**UI 改版后要跑一遍**。
- 用户的真实后端：debug 服务在 13900 运行（PID 见 `tasklist`），提供的前端产物哈希与磁盘一致。
- 上一轮的真机验收仍有效：`diag-sync-tasks` 32/32、`diag-local` 14/14、`diag-webdav` 71/71、`diag-ui` 14/14、`diag-clip` 7/7、`diag-desktop` 16/16、`diag-recycle` 28/28。

## 5. 教训（本轮新增）

- **简报里的事实要标明「已核实」还是「推断」**：我在托盘简报里把「Windows 双击 = 四条消息」当事实写进去，子智能体核实后发现托盘库的窗口类根本收不到双击消息。主智能体的假设同样要被复核——要求子智能体「先核对事实再动手」是对的。
- **浏览器实测失败先怀疑脚本**：这轮脚本的三个 bug——puppeteer 的 `click({ clickCount: 2 })` 不产生 `dblclick`；「100%」含子串「0%」；标签条和地址栏共用 `.no-scrollbar`——都差点被误判成组件问题。断言失败时先在页面里挂监听器看实际事件。
- **用假目录树 + 可控延迟拦截接口**可以离线、确定性地复现慢网问题，不碰用户真实账号；时序敏感的连点用例要「加载中才点、列表一渲染就停」并限时。
- 子智能体并发时把 `verify.mjs` 这类共享文件单独划属主，第二个需要改它的任务用「追加任务」发回同一个会话，避免两个会话互相覆盖。
- 后台 shell 的句柄在上下文压缩后会丢，进程可能还在也可能被带走：恢复后先 `tasklist` / `curl 13900` 核实再决定是否重启。
- 仍然有效的旧教训：小图标看 16px@1x 的放大图并有程序化检查；目视诊断先排除「文件本身坏了」；`String.replace` 传字符串只替换第一处；改共享状态的锁语义要重跑所有会写它的验收；`/api/system/info` 的 `account` 是手机号，不复述。

## 6. 已知待定点

- 回收站里 28 条通用名条目（`sub`、`a.txt` 等）未动，用户可自行删除或等 30 天自动清除。
- 上游 PR #25 / #27 是 fork PR，没有 CI check，等维护者；提交者邮箱是用户的私人 QQ 邮箱（已告知）。
- 「下载到…」前端的 409 覆盖确认是死代码；同步页「下次运行」不自动前移；恢复旧文件失败会留下 `.cirrus-old-*`；图片接口对不存在的起点返回 200 + 空结果。
- 回收站条目的 `parent_id` 恒为 `null`（云端不返回）；`remaining_days` 实测为整数。
- 图标程序化检查里右上象限（9，下限 8）与总墨（74，下限 70）余量偏小。
- 进行中的任务刚创建、还没收到 `set_length` 的瞬间会短暂显示 0%（真实的 0 进度，随即被覆盖）。

## 7. 环境

- 用户的 `config.toml` 应保持三行：`port = 13900` / `auto_open = true` / `enable_thumbs = true`（`diag-webdav` / `diag-desktop` 会改写它）。
- 跑界面冒烟：`npm --prefix frontend run mock`（13901）+ `CIRRUS_API_TARGET=http://127.0.0.1:13901 npm --prefix frontend run dev`（5173），再 `npm --prefix frontend run verify`；跑完停掉这两个（本轮收尾时已停）。
- 临时目录 `C:\Users\user\AppData\Local\Temp\opencode\` 里 Cirrus 相关只剩 `cirrus-debug.log`（在用）；`cirrus-baseline`、`cirrus-server.log` 不是这次建的，用途不明，不要动。
