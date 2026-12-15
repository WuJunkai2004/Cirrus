# NEXT — 当前状态与接续步骤（压缩上下文后从这里继续）

> 最后更新：2026-12-15（深夜，桌面化那批提交之后）。项目约定见根目录 `AGENTS.md`；上一轮交接见 `handoff-2026-12-15-ui-overhaul.md`。
> **进行中：回收站（三个子智能体并行）、logo（候选已出，等用户挑）。**

## 0. 一句话现状

桌面化 + 同步任务 + 图片时间线 + 下载落盘这一批**已提交**，五套真机验收全过（见第 5 节）。上游 PR #25 / #27 已从 draft 转为正式。回收站接口已调研清楚，实现分给三个子智能体并行（见第 2 节）。

## 1. 已完成（这一轮）

| 主题 | 结论 |
|---|---|
| 桌面集成 | 托盘 / 单实例 / 开机自启 / 打开 PWA 窗口 / 日志落盘 / 退出，`diag-desktop` 16/16 |
| 同步任务 | 上传 / 下载两方向，手动 / 间隔 / 每天定时，上传方向文件夹监控；自动执行永不删除，`diag-sync-tasks` 32/32 |
| 图片时间线 | 跨文件夹按月分组、全量翻页预览（148 项） |
| 下载落盘 + 选择器 | `diag-local` 14/14（选择器段需 `CIRRUS_DIALOG_TEST=1`） |
| 回归 | `diag-webdav` 71/71、`diag-ui` 14/14、`diag-clip` 7/7 |
| 上游 | PR #25（缩略图直链）、PR #27（流式下载）已 ready；fork 的提交者邮箱是用户的私人 QQ 邮箱（用户知情）；fork PR 没有 CI check，等维护者 |
| 文档 | `AGENTS.md` / `DESIGN.md` 已跟上这批代码 |

真机抓到并修掉的三个 bug：① 上传同步的云端目标目录不存在（`ensure_cloud_target`）；② 删除后父目录列表间歇性滞后 → 列表墓碑（60 秒）；③ `api/webdav.rs` 把 `settings.read()` 写进 `replace_settings` 的实参，读锁与写锁自锁、整个服务挂死（已修并在 `replace_settings` 注释里写明）；④ 退出时 SSE 无限流让优雅关闭永远等待 → SSE 随退出请求结束 + 5 秒看门狗。

## 2. 回收站（进行中）

- 调研报告：`C:\Users\user\AppData\Local\Temp\opencode\recycle-research.md`（官方网页版 bundle + 两处第三方实现互相印证）。
- 端点（POST JSON，鉴权 / 请求头与库里的 `trash` 完全一致，批量操作是异步任务、响应带 `taskId`）：
  - 列出 `/recyclebin/list` `{"pageInfo":{"pageSize":100,"pageCursor":null}}`，翻页回传 `nextPageCursor`（确定）
  - 还原 `/recyclebin/batchRestore` `{"fileIds":[…]}`，只恢复到原位置（确定）
  - 彻底删除 `/file/batchDelete` `{"fileIds":[…]}`（确定）
  - 清空 `/recyclebin/clear` `{}`——只有官方前端一个来源（较可信），**本轮不做**
- **契约（已冻结，前后端两个子智能体都按它做）**：
  - `GET /api/recycle?cursor=&limit=` → `{items: RecycleItem[], next_cursor: string|null}`；`RecycleItem {id, name, is_dir, size, trashed_at, remaining_days, parent_id}`，时间单位与 `/api/files/list` 的条目一致。
  - `POST /api/recycle/restore {ids}`、`POST /api/recycle/delete {ids}` → `{ok: true, task_id: string|null}`；`ids` 非空且 ≤ 100，否则 400。还原后 `list_cache.clear()`。
- 分工（文件属主互不重叠）：
  - 后端：vendored 库新增回收站服务 + `Cloud139` 方法、`api/recycle.rs`、路由、`diag-recycle.mjs`。
  - 前端：`api/recycle.ts`、`types.ts`、mock、`RecycleView.vue`、侧栏 / `stores/ui.ts` / `App.vue`。
  - 小修：传输页展示 `note`（此前只渲染 `error`）。
- **真机验证（主智能体做）**：先只读 `GET /api/recycle` 核对字段；还原与彻底删除只拿脚本自己删除的 `cirrus-recycle-*` 临时条目来测，绝不动用户回收站里的既有内容。
- 调研没查清的点：`remainingTime` 是否恒为整数天、到期后由谁清理；回收站条目的完整字段（真实样例靠真机抓）；`/task/get` 在 personal host 下是否可用。

## 3. Logo（等用户挑）

候选 10 张在 `C:\Users\user\AppData\Local\Temp\opencode\logo\`，对照表 `shrink-preview.png`（原图 / 32px / 16px）。子智能体 + 主智能体都看过的前三：
- `b-2.png` 磨砂紫云——唯一 16px 仍清晰的，托盘和大图标都能用，但偏「通用云盘图标」。
- `a-2.png` 紫蓝渐变的 C 形波涛——「C = Cirrus」双关，辨识度最高，适合托盘 / favicon（需矢量重画修顺边缘）。
- `a-3.png` 石板蓝线稿云 + 风丝——最贴「卷云」气质，适合大图标 / 侧栏标识（托盘需加粗、换品牌色）。
- 每张右下角有极淡的水印残迹，定稿时裁掉或重画。

定稿后的步骤：按选中的设计**重画 SVG**（托盘必须是矢量，位图缩到 16px 必糊）→ 生成 `frontend/public/{favicon.svg,pwa-192x192.png,pwa-512x512.png,maskable-512x512.png}` 与 `crates/cirrus/assets/tray-icon.png`（16 / 32 两尺寸的 ICO 或多尺寸 PNG）。

## 4. 接下来按顺序做

1. 等三个子智能体汇报 → 逐条复核 → `cargo clippy -p cirrus --all-targets`（零警告）、`cargo test -p cirrus`、`cd frontend && npm run build`。
2. 杀旧进程 → `cargo build -p cirrus` → `./target/debug/cirrus.exe --hidden`（后台，日志重定向到 `C:\Users\user\AppData\Local\Temp\opencode\cirrus-debug.log`）。
3. 真机验证回收站：只读列出 → `node scripts/diag-recycle.mjs` → 回收站页截图验收（参考 `diag-ui.mjs` 的无头浏览器写法）。
4. 文档补回收站（`AGENTS.md` / `DESIGN.md`），提交（全中文提交信息；`frontend/verify-*.png` 已 gitignore）。
5. Logo 定稿并替换图标资源，提交。
6. `cargo build --release` → 冒烟：无控制台 + 托盘 + `--quit` 能退干净。
7. 清理 `C:\Users\user\AppData\Local\Temp\opencode\` 下的临时脚本与截图、上游克隆 `up-thumb/` / `up-open/`、`yun139-web/`。
8. 全部做完后把调试服务恢复为 `--hidden` 运行，`config.toml` 保持用户原来的三行（`port = 13900` / `auto_open = true` / `enable_thumbs = true`）。

## 5. 真机验收记录

`diag-sync-tasks` 32/32、`diag-local` 14/14（选择器段跳过；此前用户亲手选过一次文件夹，路径返回正确）、`diag-webdav` 71/71、`diag-ui` 14/14、`diag-clip` 7/7、`diag-desktop` 16/16。`--quit` 后日志 2 毫秒内打出「Cirrus 已退出」，进程数归零。

## 6. 教训（本轮新增）

- **改了共享状态的锁语义（如 `settings` 改成 `RwLock`）必须重跑所有会写它的验收**——WebDAV 的死锁就是这样漏掉的：单测全绿，真机一开就锁死整个服务。
- 优雅退出要盘点**所有不会自己结束的响应**（SSE、长下载流），否则进程退不出去。
- `diag-desktop` / `diag-webdav` 会改写用户的 `config.toml`，每次跑完都要恢复。
- 之前的教训仍然有效：会弹系统对话框 / 窗口的测试必须显式开启且有人在电脑前；子智能体并发上限约 5 个；`/api/system/info` 的 `account` 是手机号，不复述。

## 7. 待定点 / 候选

- 「下载到…」前端的 409 覆盖确认是死代码，可简化。
- 同步页「下次运行」不自动前移；编辑弹窗里「预览」会先保存。
- 取消只能落在条目之间；恢复旧文件失败会留下 `.cirrus-old-*`。
- 图片接口对不存在的起点返回 200 + 空结果。
- 回收站的「清空」接口未实现；回收站能力稳定后可以考虑作为第三个 PR 回馈上游。
- 候选：托盘气泡通知、恢复分屏结构、文件夹右键「查看全部图片」、「发送到 Cirrus」、同步内容校验、WebDAV 进度进任务页、内置 HTTPS。
