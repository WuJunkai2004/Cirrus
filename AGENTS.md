# Cirrus — Agent 指南

第三方中国移动云盘（139）本地 Web 客户端：Rust（axum）后端 + Vue3 PWA 前端，单 exe 交付。全仓中文（注释、文档、UI 文案、提交信息）。

文档分工：`DESIGN.md` 设计与 API 契约（可能滞后；冲突时以代码为准：Rust handler > mock > 文档）；`specs/NEXT.md` 下一轮要做的事；`todo.md` 未来计划。文档只留工作时必须知道的，做完的历史、过时的内容直接删。

## 布局

- `crates/cirrus/` — 唯一的 workspace 成员，纯 bin crate。入口 `src/main.rs`；路由集中在 `src/api/mod.rs::router`（`dialog`、`sync_tasks` 的子 router 在此 merge；**`router()` 只在启动时调用一次**），每个域一个 handler 文件；共享状态 `src/state.rs::AppState`。其余：
  - 桌面集成（托盘 / 单实例 / 打开窗口 / 开机自启）：`desktop.rs` + `desktop/`。`build.rs` 把 `assets/cirrus.ico` 连同版本信息嵌进 exe（仅 Windows；rc 脚本引号串里反斜杠是转义符，路径写双反斜杠）；托盘图标 `assets/tray-icon.png`。
  - 同步任务：`api/sync_tasks.rs` + `api/sync_tasks/`（model / store / run / schedule / watcher / handlers）。
  - `api/{dialog,downloads,gallery,recycle,system}.rs`：选择器 / 下载（浏览器保存的流式下发 `zip_stream.rs` + 下载落盘）/ 图片时间线 / 回收站 / 系统信息。
  - 远程访问闸门 `remote.rs` + `api/remote.rs`（决定主服务监听回环还是 `0.0.0.0`、按来源重置或认证会话）；账号 `api/accounts.rs`（全局账号 `[[accounts]]` 的增删改）；WebDAV `webdav/` + `api/webdav.rs`（挂在主服务的 `/dav`，没有独立监听）。设置页对应的三张卡：账号（账号列表 + 权限）、WebDAV（只剩服务开关）、「远程访问」。
- `vendor/cloud139/` — 139 客户端库的 vendored 补丁版（上游 5.2.0，源提交 `36ed8ef`），path 依赖、`exclude` 出 workspace：根目录 `cargo test` 不跑它的测试，`cargo fmt --all` 却会格式化它（改完在本目录单独跑一遍 `cargo test`）。补丁三处：`FileItem::for_test`（non_exhaustive 的构造入口）、目录下载的进度对象按整份计划一次性登记（逐个登记会让进度条反复跳 100%）、取下载直链 `PersonalDrive::download_url` / `download_url_by_id`（上游只在内部用）。回收站与时区两处老补丁已随上游 5.1 落地、本地版删掉：回收站用上游的 `list_trash_with_options` / `restore_from_trash` / `purge_from_trash`。清单与同步上游的步骤在其 `README.md`，改补丁时同步。
- `frontend/` — Vue3 + TS + Vite + Tailwind v4 + daisyUI5 + vite-plugin-pwa；`dist/` 由 rust-embed 嵌入。`scripts/`：`mock-server.mjs`、`verify*.mjs`（冒烟）、`diag-*.mjs`（真机诊断）、`render-icons.mjs`（图标）。
  - 图标（`public/favicon.svg`、`pwa-*.png`、`maskable-512x512.png` 与后端的托盘 PNG、ICO）全部由 `render-icons.mjs` 渲染，**改 logo 只改脚本再重跑**（`npm run icons`），不手改位图。摆位经光学校正（外框居中为底、重心向画布中心校正 50%，`CENTER_K`；小尺寸版只校正横向，maskable 只做外框居中）；写盘前两道程序化断言（16px@1x 五条硬指标、maskable 外框中心偏离画布 ≤1%），不过就不写盘、非零退出。`--check=1` 打印摆位表并把对照图写进 `logo/`（不是只读，会重渲产物）；`--compare` 的对照图只写系统临时目录。`logo/` 整个目录已 gitignore。改完图标任务栏不会自己换（资源管理器按路径缓存，要重启它；PWA 要重装或等 Chrome 更新检查）。
- `.github/workflows/release.yml` — 发布工作流，唯一的触发是 push 到 `main`。「判定版本」作业读 `crates/cirrus/Cargo.toml` 的 `version`：`v<版本>` 的 Release 已存在且四个包挂齐 → 跳过；存在但没挂齐（发布中途失败）→ 重新编译补齐；不存在 → 与基线比（基线 = 最近一次发布的 tag，一次都没发过 = 接入本工作流之前的那个提交），不同才发布——所以只改代码、不改版本号的 push 什么都不发。读 GitHub 接口失败（重试三次后）是作业失败，不能把「读不到」当成「没发过」。四个平台并行编译（`win-x64` / `linux-gnu-x64` / `linux-musl-x64` / `macos-arm64`：各自先构建前端，再 `cargo build --release --locked`，然后启动冒烟——起服务、比对 `/api/system/info` 的版本号、取首页）→ `release` 作业建 tag `v<版本>`（指向触发的那次提交）与 Release（自动生成说明）。gnu 包的 glibc 门槛 = runner 的版本（`ubuntu-24.04` → 2.39，日志里打印），macOS 的最低系统版本 = 矩阵里的 `deploy`（11.0，不设就是 runner 的版本）。action 版本固定为各自的最新 release，升级前用 `gh api repos/<owner>/<repo>/releases/latest --jq .tag_name` 查。

## 命令

```bash
# 构建：顺序固定。frontend/dist 不存在时 cargo 直接编译失败（rust-embed 要求目录存在）
npm --prefix frontend install
npm --prefix frontend run build      # vue-tsc -b 类型检查 + vite build → frontend/dist
cargo build -p cirrus                # → target/debug/cirrus.exe（日常只用 debug）
cargo build --release                # 只在用户明确要出包时跑（编译期嵌入 dist）

# 开发联调（两个进程）
cargo run -p cirrus                  # http://127.0.0.1:13900，端口被占用自动 +1（最多 +20）
npm --prefix frontend run dev        # Vite 5173，/api 代理到 13900

# 没有 139 账号时用 mock
npm --prefix frontend run mock       # 127.0.0.1:13901
CIRRUS_API_TARGET=http://127.0.0.1:13901 npm --prefix frontend run dev

# 校验
cargo fmt --all -- --check
cargo clippy --all-targets           # 当前零警告，保持
(cd frontend && npx vue-tsc -b)      # 只做类型检查，不产出 dist
npm --prefix frontend run format:check  # Prettier（配置在 frontend/.prettierrc）
```

- debug 构建运行时读磁盘上的 `frontend/dist`：改前端只需 `npm run build`；release 编译期嵌入。已打开的窗口会自更新，不用提醒重开。
- **换调试服务的 exe 前先杀旧进程**（单实例：新进程发现旧实例，会通知它开窗口然后自己退出）：`taskkill //IM cirrus.exe //F` → `cargo build -p cirrus` → 重新拉起。拉起用 `powershell -NoProfile -Command "Start-Process -FilePath '<仓库>\target\debug\cirrus.exe' -ArgumentList '--hidden' -WindowStyle Hidden"`：这样它是独立进程。**别把它挂在后台 shell 任务下**（OpenCode 服务器重启会连带把用户的实例杀掉，出过）。日志在 `<缓存目录>\logs\cirrus.log`。

| 环境变量 | 作用 |
|---|---|
| `CIRRUS_CONFIG_DIR` / `CIRRUS_CACHE_DIR` / `CIRRUS_NO_TRAY` | 覆盖配置目录（默认 `%APPDATA%\cirrus`）/ 缓存目录（默认 `%LOCALAPPDATA%\cirrus`）；不建托盘。多实例、测试实例用 |
| `CIRRUS_NO_PUBLIC_LISTEN` | 设了任意值：主服务恒只监听 `127.0.0.1`，即使「允许远程连接」开着。测试实例、自包含的诊断脚本用（要在回环上模拟远程访问，又不能触发防火墙提示） |
| `RUST_LOG` | 日志过滤器，默认 `info,cloud139=warn` |
| `CIRRUS_API_TARGET` / `CIRRUS_VITE_HOST` | dev 的 `/api` 代理目标（默认 `http://127.0.0.1:13900`）/ 绑定地址（默认 `127.0.0.1`；非默认时依赖缓存分到 `node_modules/.vite-<host>`） |
| `CIRRUS_MOCK_PORT` / `CIRRUS_MOCK_RICH` | mock 端口（默认 13901）；`=1` 时追加 `/相册` 下 84 个媒体 |
| `CIRRUS_MOCK_SESSION*` | mock 的账号会话模拟：`CIRRUS_MOCK_SESSION=account` 后 `/api/auth/status` 恒报账号形态，接口按权限 / 根文件夹拒绝；名字 / 根 / 权限用 `CIRRUS_MOCK_SESSION_NAME` / `CIRRUS_MOCK_SESSION_ROOT`（默认 `/相册`）/ `CIRRUS_MOCK_SESSION_PERMS`（默认 `web,web-upload`）改 |
| `CIRRUS_VERIFY_BASE` / `CIRRUS_VERIFY_REMOTE_BASE` / `CIRRUS_VERIFY_ACCOUNT_BASE` / `CIRRUS_VERIFY_ACCOUNT_DELETE_BASE` | 冒烟的前端地址（默认 `http://127.0.0.1:5173`）/「远程会话」一节 /「账号会话」一节 / 其中「有删除权限但根不是 `/`」小节的地址（不设则对应节跳过） |
| `CHROME_PATH` | puppeteer / 图标脚本用的浏览器（只自动探测 `Program Files` 下的 Chrome / Edge） |
| `CIRRUS_API` / `CIRRUS_EXE` | diag 脚本的后端地址（默认 13900；`diag-webdav` 的 WebDAV 地址是它加 `/dav`）/ `diag-desktop` 用的 exe |
| `CIRRUS_DIAG_PORT` / `CIRRUS_DIAG_DEL_PORT` / `CIRRUS_DIR` / `CIRRUS_SHOT_DIR` | `diag-remote` 实例端口（默认 13921，另占 +4 / +5 做代理）/ `diag-delete-perm` 实例端口（默认 13941，另占 +4 做代理）/ `diag-ui` 打开的目录（默认 `/手机图片`）/ 截图目录 |
| `CIRRUS_DIALOG_TEST` | `=1` 且有人在电脑前，才跑会弹系统窗口的 diag 段落 |

## 工作方式（用户要求）

### 用户偏好

- **只构建 debug**，除非用户明确要出包。
- **版本号只能用户自己改**：唯一来源是 `crates/cirrus/Cargo.toml` 的 `version`，智能体永远不改它。发新版 = 用户改它 → commit → push，发布工作流全自动出四个平台的包，不需要在 GitHub 上手动点任何东西。
- **每轮做完直接提交，不用问**（全中文提交信息；纯格式化之类的改动单独成一个提交）。
- **提交标题带类型前缀**：`类型: 中文描述`（冒号半角、后接空格），类型用 `feat` / `fix` / `docs` / `refactor` / `chore` / `test` / `ci` / `build` / `perf` / `style`。
- **布局 / 设计类需求先对齐再动手**；开放式需求只就**返工代价最大的那一个取舍**用选择题问一次，其余按现有设计语言直接做。
- 用户会**连续、快速地**报问题并自行补充：每条都要明确回应（做完了 / 没做完、原因、谁在做）；长任务中途给阶段性汇报。
- 用户在意一眼能看出的瑕疵，修完请用户亲手确认；喜欢直接行动，反感过度规划。
- 「139 官方是否支持某能力」直接问用户，不猜。
- **安全相关的实现主智能体逐处复核**，不信子智能体的自述。
- 已授权直接向上游（`Cnotech/cloud139`）发 issue / PR（维护者偏好「看 issue 场景后自己实现」）。
- 产物放项目目录里；仓库脚本不写死本机绝对路径（用 `os.tmpdir()` / 环境变量）。`/api/system/info` 的 `account` 是手机号，不复述。
- **界面文案能不说就不说**：菜单、按钮、占位文字只写功能名——不加括号补充、不解释效果、不标快捷键（`title` 也只写功能名）；快捷键照常实现。状态用勾选 / 禁用 / 图标表达，不用文字解释（toast 的结果提示除外）。**不可用的功能直接隐藏**，不用置灰项占位（「移动到」「复制到」已因此拿掉）；按选区置灰（多选时「重命名」）属于上下文状态，照常保留。

### 多个子智能体并行改代码

- 主智能体只做统筹（拆任务、定边界、写简报、验收），改动交给 GLM-5.3-Flash 子智能体（`zhipuai-coding-plan/glm-5.3-flash`）；简报写目标、边界、验收方式，不替它设计代码。两三行的收尾修正主智能体直接改；任务书本身的设计缺陷由主智能体修。
- **一个文件同一时间只有一个属主**，按波次划分。热点文件（`FileView.vue`、`main.css`、`TitleBar.vue`、`SideBar.vue`）每波只归一个智能体（`main.css` 可按规则块细分）；跨属主的接线留到下一波；两路改同一文件时在简报里钉死插入位置。
- 并发上限约 5 个（9 个同启时 4 个被「账户已达到速率限制」打断）。被打断的子智能体**可能已改了文件**或留下临时克隆目录，重派前先看现场。
- **并行期间禁止子智能体构建**（并发 `npm run build` 会互相破坏 `dist/`）：类型检查各自用独立的 tsbuildinfo，只看自己文件的报错——`npx vue-tsc --noEmit --incremental -p tsconfig.app.json --tsBuildInfoFile "<临时路径>"`；后端只 `cargo check` / `cargo test`（`cargo build` 会覆盖正在运行的 exe）。只有最后一个（属主唯一的）智能体可以 `npm run build` 并跑浏览器验收。
- 主智能体负责合并后统一构建、截图验收（`frontend/scripts/diag-ui.mjs`）、`cargo clippy --all-targets`、重启调试服务。
- 子智能体的汇报要如实列出「没做好 / 不确定」的点，主智能体逐条复核；**它对第三方库 / 底层行为的断言要实测核对**。简报里涉及安全 / 生命周期的流程先想清楚「谁在等谁」（触发换绑的请求自己就在被中止的任务里）。
- **并行的前端子智能体会互相干扰**（任何保存都会让主目录的 dev 热重载，打断浏览器回归）：给每个子智能体开隔离的 git worktree（`git worktree add --detach ../Cirrus-wt-<名字> HEAD`，`frontend/node_modules` 用目录联接指回主仓库），各用独立端口（mock `CIRRUS_MOCK_PORT=13911`、vite `--port 5183 --strictPort`）；交回后把 worktree 的 `git diff --binary` 应用回主目录统一跑完整回归。
- **收尾硬规矩（出过事故）**：`git worktree remove --force` 会顺着目录联接删光主仓库的内容。顺序：① `cmd //c "rmdir <联接绝对路径>"`；② 确认联接已不存在（`[ ! -e <worktree>/<联接路径> ]`，失败就停下来查，不要继续）；③ 才 `git worktree remove`。之后再看主仓库 `frontend/node_modules` 条目数（当前 282，与 `package-lock.json` 在 Windows 上的顶层清单一致）和 `frontend/dist/index.html` 在不在。任何「预期成功却报错」的清理步骤都要停下来查。

## 验证与测试

- 没有测试 CI、没有 git hook（只有发布工作流，见「布局」）。Rust 单测都是模块内 `#[cfg(test)]` 的脱网测试，锁定了这些模块的规则：`guard.rs`（来源分类与路由 → 访问级别映射）、`remote.rs`、`webdav/`、`config.rs`（旧配置迁移）、`api/accounts.rs`（账号校验）、`api/webdav.rs` 与 `api/remote.rs`（设置校验）、`api/sync_tasks/`（任务校验与护栏）、`api/downloads.rs`（覆盖回滚、下发计划的排序与跳过、管道断开、响应体在 EOF 处报错）、`zip_stream.rs`（流式 zip 的格式：用 `zip` crate 的读取器往返校验，含 zip64）、`list_cache.rs`（墓碑）、`api/gallery.rs`、`desktop/`、`main.rs`（监听在线换绑）。
- **门槛**：Rust 改动要 `cargo fmt --all -- --check` 干净、`cargo clippy --all-targets` 零警告（保持）；前端 `vue-tsc` 零报错（开了 `noUnusedLocals` / `noUnusedParameters`）。
- **rustfmt**：没有 `rustfmt.toml`，全部源码（含 `vendor/cloud139` 的补丁代码）都按默认配置格式化过；改完 Rust 跑 `cargo fmt --all`，不手写相左的排版。只查不改必须用 `--check`——`--files-with-diff`（`-l`）会写盘。
- **非 Windows 平台本机检查不了**（`cargo check --target …` 会卡在 `aws-lc-sys` 的构建脚本上，它要目标平台的 C 编译器），只有发布工作流编译 Linux / macOS。动到平台门控、依赖或工作流后，在临时分支上跑「试运行版」：触发分支改成它、`release` 作业加 `draft: true`，判定原样——先验「版本号没变 → 跳过」这条首次运行必经的路；要验完整的编译 / 发布链路，再把判定里的 `if [ "$now" = "$before" ]` 改成 `if false`。跑完删分支与草稿（草稿不产生 tag）。CI 的构建带 `--locked`：改了 `Cargo.toml` 的依赖，`Cargo.lock` 要一起提交。
- **前端冒烟**：起 mock（13901）和指向它的 dev（`CIRRUS_API_TARGET=http://127.0.0.1:13901`，5173），跑 `npm --prefix frontend run verify`（puppeteer-core 驱动本机 Chrome/Edge，约 2 分钟，任一项失败退出码非 0）。除基本界面外有十节回归，各在独立的隐身上下文里跑，多数把接口拦截成假数据 / 可控延迟：`verify-regressions.mjs`（选择云端文件夹、侧栏固定项高亮、传输进度、叠放弹窗的 Esc 与底层快捷键、上传后自动刷新、图片页与回收站页、账号管理、远程访问设置）、`verify-regressions-remote.mjs`（远程会话隐藏本机入口、账号会话受限形态）。**UI 改版后要把探针对一遍**——探针靠界面文案定位控件，改版后不报错、只是空转。
  - 前端地址用 `CIRRUS_VERIFY_BASE` 覆盖。「远程会话」一节另需一个非回环主机名：再起一个 dev（`CIRRUS_API_TARGET=http://127.0.0.1:13901 CIRRUS_VITE_HOST=127.0.0.2 npx vite --port 5174 --strictPort`）并设 `CIRRUS_VERIFY_REMOTE_BASE=http://127.0.0.2:5174`。「账号会话」一节要单独一套 mock + dev（起法以 `verify-regressions-remote.mjs` 文件头为准）：mock `CIRRUS_MOCK_PORT=13912 CIRRUS_MOCK_SESSION=account node scripts/mock-server.mjs`，dev `CIRRUS_API_TARGET=http://127.0.0.1:13912 CIRRUS_VITE_HOST=127.0.0.3 npx vite --port 5175 --strictPort`，设 `CIRRUS_VERIFY_ACCOUNT_BASE=http://127.0.0.3:5175`；不设则该节跳过、零计数。其中「有删除权限但根不是 `/`」的小节另要第三套（mock `CIRRUS_MOCK_PORT=13913 CIRRUS_MOCK_SESSION=account CIRRUS_MOCK_SESSION_PERMS=web,web-upload,web-delete`，dev `CIRRUS_VITE_HOST=127.0.0.4 npx vite --port 5176 --strictPort`），设 `CIRRUS_VERIFY_ACCOUNT_DELETE_BASE=http://127.0.0.4:5176`，不设则该小节跳过。第二个 dev **必须用 `CIRRUS_VITE_HOST` 而不是 `--host`**：共用 `node_modules/.vite` 的两个 dev 依赖预优化互相覆盖（`EPERM: rename deps_temp_…`），页面加载到两份 pinia、首屏起不来（`no active Pinia`），所以三套 dev 的 `CIRRUS_VITE_HOST` 必须互不相同、依赖缓存才分得开。整套冒烟换到别的端口隔离跑时（如并行的子智能体）也一样：`CIRRUS_VITE_HOST=localhost npx vite --port 5183 --strictPort`，地址用 `http://localhost:5183`。**别把 `CIRRUS_VERIFY_BASE` 指向别的回环 IP**（如 `127.0.0.3`）：前端只把 `localhost` / `127.0.0.1` / `::1` / `*.localhost` 当本机会话，其余会被当成远程会话、本机入口隐藏，上传节必挂。
  - 写用例的坑：真实双击是两次按下 / 松开（第二次 `clickCount: 2`；puppeteer 的 `click({ clickCount: 2 })` 不产生 `dblclick`）；断言「不出现 0%」要匹配独立的 0%；负向用例的 400 会被浏览器记成资源加载失败，接控制台报错要过滤（`wireErrors` 的 `ignore4xx`）。
- **diag 脚本**（`frontend/scripts/diag-*.mjs`）：针对真实后端的一次性诊断，不是回归测试，都不用 mock / dev。改到对应模块后跑一遍。

  | 脚本 | 测什么 | 云端 | 本机副作用 | 前置 |
  |---|---|---|---|---|
  | `diag-ui` | 外壳、右键菜单、标签与固定、分屏、设置页；出截图 | 只读 | 默认在当前目录写 `verify-ui-*.png`（`CIRRUS_SHOT_DIR` 可改） | `/手机图片`（`CIRRUS_DIR`） |
  | `diag-views` | 图片页 / 回收站页 33 项只读断言（改 `GalleryView` / `RecycleView` 后跑） | 只读 | 截图落临时目录 | 有媒体、回收站非空 |
  | `diag-blur` / `diag-thumbs` | 模糊旋钮 / 缩略图稳定 URL，只观察不断言 | 只读 | 当前目录写一张截图 | `/手机图片` 有图片 |
  | `diag-clip` | 内部剪贴板 | 只在 `/cirrus-test/` 里操作：样本文件是自己造的，临时目录与回收站条目清干净 | 无 | — |
  | `diag-dnd` | 框选 + 内部拖拽 | **动用户真实文件**（拖进第一个子目录再移回），开头还有硬编码的「归还」 | 写 `verify-marquee.png` | **别跑**，先改成只用自建临时目录 |
  | `diag-local` | 下载落盘 + 系统选择器 | 只读 | 选择器段弹系统对话框，默认跳过（`CIRRUS_DIALOG_TEST=1`） | `/手机图片` 有直属文件 |
  | `diag-download-progress` | 目录下载的进度是否单调：总量从第一个事件起就是整个目录的大小、到过 100% 不回落（改 vendor 的 `services/download.rs`、`api/downloads.rs`、`progress.rs` 后跑；进度对象必须按整份计划一次性登记，逐个登记会让总量每开始一个文件才长一截） | 只读 | 系统临时目录，清干净 | `CIRRUS_DIR`（默认 `/手机图片`）下有 3 个以上直属文件、0.5~80 MiB 的目录 |
  | `diag-transfer-progress` | 三条链路的进度单调：multipart 上传（旧形态）、本机目录上传、多选落盘（第一次 / 重复全部跳过 / 覆盖）——总量从第一个带字节的事件起不变、到过 100% 不回落、收尾时已传 = 总量；顺带锁定目录拖拽上传时不同子目录的同名文件不互相覆盖；④ 两步上传（登记 → 流式发数据）：盯着服务器暂存目录的峰值不超过额度、数据没发完云端已在传、发到一半掐断后再登记只传剩下的、同名冲突 409、登记后不发数据到点作废（改 `transfer.rs` 的预登记额度、`state.rs::make_progress`、`api/upload.rs`（含 `begin` / `stream` / `Staging`）、`api/downloads.rs` 的本机落盘后跑） | 只在自建的 `/cirrus-test/cirrus-transfer-<时间戳>/` 里上传约 100 MiB 自己造的随机样本，清干净 | 系统临时目录，清干净 | 已登录；脚本与服务在同一台机器（要看它的缓存目录） |
  | `diag-download` | 浏览器保存的两条链路（改 `api/files.rs` 的 `download`、`api/downloads.rs`、`zip_stream.rs`、vendor 的 `download_url` 后跑）：单文件直链（指向对象存储、可 Range、整文件字节数）、目录流式 zip（`Content-Length` 精确、首字节远早于收完、zip 末尾 EOCD、条目数与云端一致、系统 tar 解得开且大小一致、进度单调、再取 409）、单文件透传、中途断开按取消、登记不取 60 秒作废 | 只读 | 系统临时目录，清干净；末尾要等 60 秒 | 已登录；同上的样本目录（Windows 用自带的 `System32\tar.exe` 解包，没有就跳过那两项） |
  | `diag-recycle` | 回收站全链路 | 只在自建的 `/cirrus-test/cirrus-recycle-<随机>/` 里操作，清干净 | 无 | — |
  | `diag-upload-refresh` | 上传后自动刷新的时机（改 `stores/transfer.ts` 上传收尾后跑） | 自建 `/cirrus-test/cirrus-refresh-<随机>/`，清干净 | 无 | 已登录 |
  | `diag-sync-tasks` | 同步任务全链路 | 自建 3 个临时目录；**回收站留 ≥5 条** | 在真实的 `sync-tasks.toml` 建删 5 个任务 | — |
  | `diag-update` | 自更新重载时机（改 `useAppUpdate.ts` 后跑） | 无 | **原地改写 `dist/sw.js`**（结束恢复）；期间其它窗口会重载；只对 debug 有效 | `dist` 已构建 |
  | `diag-webdav` | WebDAV 全链路（挂 `/dav` 之后：设置接口形状（只有 `enabled`）、账号接口、认证、读写、只读账号（经账号接口切权限）、爬出前缀、Destination 前缀、远程白名单闸门的只读检查、限速、开关） | 自建临时账号（经 `/api/system/accounts`，根 = 自建临时目录），清干净 | 反复开关**用户实例**的 WebDAV 服务、建删临时账号（结束恢复）；限速段把 `127.0.0.1` 对 WebDAV 认证封 10 分钟，靠关 / 开服务重建认证快照解封（所以排最后）；白名单闸门段只 `GET /api/system/remote` | 用户没在用 WebDAV 时 |
  | `diag-desktop` | 系统信息 / 自启 / 打开窗口 / 单实例 / `--quit` | 无 | 改写 `config.toml`（结束恢复）、建删 `Cirrus.lnk`、**会开窗口**、**最后停掉服务** | 有托盘且装了 PWA；放在所有验收之后 |
  | `diag-remote` | 「允许远程连接」+ `/dav` 闸门 + 账号会话（登录与限定：session 形态、主人只认用户名 `admin`、账号名 `admin` 保留、没有 `web` 的账号 401、根限定 `out_of_scope`、权限 `forbidden`（mkdir 归上传、删除类与回收站归删除）、离线实例上只上传账号的上传判不了同名就不放行、管理 / 同步 / 登出 403、传输列表按账号隔离；改 `guard.rs` / `remote.rs` / `api/accounts.rs` / `api/remote.rs` / `webdav/` 后跑） | 无 | **自包含**：临时配置 + `CIRRUS_NO_PUBLIC_LISTEN` 起回环实例（13921，另占 +4 / +5 做两个代理），只杀自己起的进程；有 netstat 断言盯着实例没绑 `0.0.0.0` | 不需要服务在跑；测的是 `target/debug/cirrus.exe`，构建前先停用户实例 |
  | `diag-delete-perm` | 「删除」权限在真实云端上的行为：只上传账号上传时目标已有同名 → 整个请求 403、一个都不传（新名字放行、多文件一撞全拒、`force` 不豁免、目录上传按完整目标路径判；两步上传的登记接口同一道闸，同名同大小的算上次传的、跳过不算撞，别的账号喂不进任务）、目录上传的文件落进子目录、删除类路由的归类、回收站的根限定、老账号（只有 `web-manage`）不变（改 `api/upload.rs` 的覆盖闸 / `begin` / `run_upload`、`state.rs` 的 `fresh_dir_names` / `fresh_dir_items`、`guard.rs` 的归类、`config.rs` 的隐含链后跑——脱网测试测不出云端列表的行为） | 只在自建的 `/cirrus-test/diag-del-<时间戳>/` 里操作，样本文件自己造；结束时自建目录移入回收站，再按「id + 名字前缀」把自己的条目彻底删掉 | **自包含**：临时配置（**放一份真实凭据的副本**，结束即删）+ `CIRRUS_NO_PUBLIC_LISTEN` 起回环实例（`CIRRUS_DIAG_DEL_PORT`，默认 13941，另占 +4 做代理），只杀自己起的进程 | 本机已登录 139；测的是 `target/debug/cirrus.exe`，构建前先停用户实例；**会写真实云盘，跑之前先告诉用户** |

  - **红线**：对接真实账号的脚本不发「一旦没被拒就真删」的请求（如 `DELETE /`），这类断言只写成脱网单测；「预期 4xx」的请求只带无害载荷。
  - **真实账号上的写操作只落在专用测试目录 `/cirrus-test/` 里**（没有就由脚本建一个；用户明确要求，2026-12-19）：所有会新建 / 复制 / 移动 / 删除云端条目的 diag 脚本，自建的临时目录一律挂在它下面，样本文件也是自己造的（不从用户的真实目录里挑文件来复制）。**绝不在用户的真实目录（如 `/手机图片` 及其子目录）里建、改、删任何东西，也不在云盘根下留临时目录**。只读的脚本（截图、几何、悬停）可以看真实目录。清理时把自己的条目按「id + 完整名字」从回收站彻底删掉，不留在用户的回收站里。对接真实账号跑会写云盘的脚本之前先告诉用户。
  - diag 删临时目录会进用户回收站：在 `finally` 里用 `/api/recycle` 按「id + 名字前缀」把自己的条目彻底删掉（范例：`diag-webdav` / `diag-recycle` / `diag-upload-refresh`）。**绝不清空回收站或模糊批删**。
  - **会弹系统对话框 / 原生窗口的段落默认跳过**，开关变量开了且有人在电脑前才跑。`diag-webdav` / `diag-desktop` 在 `finally` 里恢复设置，被中途杀掉才要手工检查：`diag-webdav` 可能留下 WebDAV `enabled = false`、一个 `diag-<时间戳>` 账号和 `/cirrus-test/` 下的 `/cirrus-webdav-test-<时间戳>/`。
  - `diag-local` / `diag-dnd` 写死 `/手机图片` 当只读的样本来源（`diag-ui` 默认它；`diag-thumbs` 在它下面没有直属图片时自动改用第一个有直属图片的子目录），目录下要有可当样本的直属文件，否则在挑样本处崩——是脚本的账号内容假设，不是后端回归。
  - **浏览器实测先怀疑脚本**：无头 Chrome 没有认证处理器时把带认证的导航报成 `ERR_INVALID_AUTH_CREDENTIALS`；「没登录 139」的 401 与「访问密码的 401」靠 `WWW-Authenticate` 区分；经代理的连接重置表现为 `ERR_EMPTY_RESPONSE`；Windows 控制台里 curl 的中文参数会坏编码；临时目录里的 ESM 脚本要用 `createRequire` 指向仓库的 `package.json` 才找得到 `puppeteer-core`。
- 真实后端要已登录的 139 账号：凭据 `%APPDATA%\cirrus\credentials.toml`（首次在 UI 里粘贴 yun.139.com 的 `authorization`），拿不到就只用 mock。`config.toml` 默认 `auto_open = true`，后台运行要改掉或带 `--hidden`。日志 `<缓存目录>/logs/cirrus.log`（每次启动截断），级别 `RUST_LOG`。
- **脱网测试测不出云端行为问题**（目标目录不存在、删除后父目录列表间歇性滞后这两个 bug 都是单测全绿、真机才抓到）：同步 / 删除类改动只过单测不算数。

## 后端约定（crates/cirrus）

- **cloud139 调用一律经 `AppState::blocking`**（`spawn_blocking` + `Handle::block_on`），包括「轻量」调用；4.x 时是因 Send 推断问题（rust-lang/rust#102472），5.0 起不再需要但运行模型不变。闭包只捕获 owned 值；有返回值时显式标注类型（rustc 1.92 下推断不收敛，参考 `api/auth.rs::login`、`state.rs::fresh_config`）。
- 取客户端用 `state.client().await?`（未登录 401，临期自动续期：单飞锁 + 落盘）。不要自己 `Cloud139::new`。
- **目录列表缓存**（`list_cache.rs`，TTL 5 分钟）：写操作（mkdir / rename / move / copy / delete / upload）成功后必须 `state.invalidate_dirs(...)` 失效受影响目录（父目录 + 目标目录；move 含来源自身）。同步执行 / 回收站还原后整体 `list_cache.clear()`。`/api/files/list` 的分页只是缓存切片。
- **列表墓碑**（`hide` / `unhide` / `unhide_tree`，60 秒 TTL）：云端「移入回收站」后父目录列表偶尔滞后，旧列表会被缓存 5 分钟。删除 / 移走成功后 `hide(父目录, 名字)`；会在某目录下创建名字的写操作（mkdir、rename 的新名、move / copy 的目标、上传）要 `unhide`，整目录上传用 `unhide_tree`。新加写操作路径照此处理。
- **传输任务**：`register_transfer` → `tokio::spawn` → `attach_handle` → `complete(...)` → `emit_transfer(force = true)`；临时目录用 `register_cleanup` 登记（`Transfer::abort` 不执行任务体内的清理）；进度经 `progress_client` 桥接，SSE 每 250ms 节流。流式上传的后台任务是例外：不 `attach_handle`（`abort` 只会让阻塞线程里的库调用变成没人等的孤儿、暂存文件没人删），取消靠协作——生产者停读、它传完当前文件就停、自己清理。进程启动时清空 `uploads` 暂存目录（被杀 / 崩溃留下的半截文件不占磁盘）。
  - **进度总量的不变量**：`progress.rs::FileProgress::new` 的 `expected` 初值必须等于工厂给 `state.rs::make_progress` 的文件大小——从 0 起步会让总量翻倍、完成后进度条停在 50%。
  - **整批大小已知的任务必须预登记**（`Transfer::plan_bytes`：开工前一次性计入总量；之后 `make_progress` 只从额度里核销（`claim_planned`），不再累计）：库是每开始一个文件才向进度工厂要对象，总量那时才累计的话，每传完一个文件「已传」都恰好追平「总量」，进度条反复跳到 100% 再回落（multipart 上传、本机目录上传、多选落盘都出过）。条目可能被跳过 / 中断的任务在每个条目结束后 `release_planned` 退回多登记的额度，任务收尾前 `settle_planned`。库内部的目录下载走 vendor 补丁 `plan_progress`（它自己有整份计划）。新加多文件 / 多条目的传输路径照此处理；同步任务仍是逐个动作登记（库的 executor，没改）。
  - 成功但有细节用 `Transfer::set_note()`（快照带 `note`），失败才用 `error`——别把「部分成功」报成失败。
  - 同步任务的运行是例外：不 `attach_handle`（守护任务 await 句柄，panic 时清运行标记），取消只把它标成 cancelled、同步照常跑完；skipped / partial / failed 在传输任务上都是 `failed + 原因`，只有任务的 `last_run.status` 区分。
- **浏览器上传是两步**（`api/upload.rs`，服务器不必把整个文件夹收完才开始传）：
  - `POST /api/upload/begin {path, force, files:[{name, size}]}` 交清单。对着每个落地目录的**实时**列表预检（`fresh_dir_items`，绕过缓存——刚传上去的文件缓存里没有；并发 8）：同名**同大小** = 上次传上去的，跳过（中断后重新拖入同一文件夹即续传）；同名不同大小 / 云端没给大小 = 冲突，没带 `force` 409；同名目录 409（`force` 也不行）；受限账号撞任何同名条目 403（跳过的不算）。有要传的才登记任务（按清单预登记总量）并返回 `{task_id, name, skip}`，全部跳过时 `task_id` 为 `null`。暂存目录按任务 id 命名；登记后 60 秒没人来传数据作废（`PENDING_TTL`）。
  - `POST /api/upload?task=<id>` 流式收数据，**边收边传**（`Staging`：生产者 = 请求 handler，消费者 = 后台上传）。一个文件字段落完盘就交给后台传 139，传完即删；暂存额度（`STAGING_BUDGET`，64 MiB）= 排队 + 正在接收的总量，用完就暂停读请求体（TCP 背压）；单个文件比额度大时照收但不再预收下一个——所以磁盘上永远只有「额度 + 正在传的那个大文件」。数据请求只能被认领一次（重放 / 过期 / 取消后 409），且必须来自登记它的会话。文件名要在清单里、不重复、字节数与清单相符。单个文件失败不停整批（与库的目录上传同口径），连续 10 个失败才停；浏览器断开时已落盘的照传完，任务按失败收尾（「…：已传 N/M 项，重新拖入同一文件夹可续传」）。
  - 不带 `task` 的 `POST /api/upload` 是旧前端（PWA 没更新）的形态：整个请求落完临时盘再整批上传（`legacy_multipart`）。两条路每个字段都独占一个 uuid 子目录（落盘名 = 云端名）：平铺在请求目录里会让目录拖拽上传时不同子目录的同名文件互相覆盖、两个云端文件都拿到后一份的内容（出过）。
  - **单个大文件仍要整个落盘**：139 的上传协议先要整文件的 SHA-256（秒传判定），库只接受本地路径或「已知哈希的流」。要做「单个文件也纯流式」得浏览器先流式算好哈希随清单交上来（`upload_stream` 目前是 `pub(crate)`，要加 vendor 补丁），没做。
- 静态资源缓存头（`api/mod.rs::cache_control_for`）：带哈希的 `assets/*`、`workbox-*.js` 一年 `immutable`，其余一律 `no-cache`——入口文件靠它做 SW 更新检查，图标（`favicon.svg`、`pwa-*.png`、`maskable-512x512.png`）走的是 HTTP 缓存而非 SW，长缓存会让重装 PWA 还拿到旧图。有单测锁定。
- 错误统一 `ApiError`（`{code, message}` + 状态码），handler 返回 `ApiResult<T>`。
- **安全边界不能破**：主服务默认只监听 `127.0.0.1`；能对外暴露的只有一条显式开启的路——「允许远程连接」（下三条）。WebDAV 没有独立监听，挂在主服务的 `/dav`，同一道闸门管它。token 绝不写进日志 / 响应；`/api/upload/local` 直读任意本地路径是刻意的（单用户可信模型，**仅限本机会话**），前端必须显式确认。
- **配置文件损坏时先备份再重置**（`config.rs::load_or_create_settings`）：`config.toml` 解析失败 → 改名成 `config.toml.broken` 再写默认设置；备份失败就只在本次用默认设置、不覆盖原文件。里面有账号哈希和白名单，直接覆盖等于全抹掉。给配置加迁移时同理：旧键的值不认识（甚至类型不对）只能告警后按默认处理，**不能让解析失败**。
- **请求来源分类**（`guard.rs::classify`，纯函数 + 表驱动单测）挂在全部路由上，新加路由自动受保护：
  - **本机直连** = 对端回环 + Host 是 `127.0.0.1:端口` / `localhost:端口` / `[::1]:端口` + HTTP/1.1 及以上 + **没有任何转发头**（`X-Forwarded-For` / `X-Forwarded-Host` / `X-Real-IP` / `Forwarded` / `Via`）。走 `verify_origin` 三条规则（Host 校验防 DNS 重绑定、非幂等方法带 `Origin` 必须同源——同源名单与 Host 名单逐一对应，含 `http://[::1]:端口`，经 SSH 隧道访问时页面用的就是它、漏了整页写操作都 403（出过）、`Sec-Fetch-Site: cross-site` 且非 navigate 的 403），一字不改。「带转发头或 HTTP/1.0 不算本机」是刻意的：nginx 默认改写 Host、用 HTTP/1.0 回源，否则远程请求会伪装成本机而免密。
  - **拒绝 → 连接重置，不回任何 HTTP 字节**（远程访问没开、对端 IP 不在白名单、Host 不在域名白名单）。重置只能做在连接层（`remote.rs`）：对端 IP 不合格的在 accept 后、读任何字节前 RST；读完请求头才判出的经每连接的重置标志让 IO 层以 `ConnectionReset` 收场（`SO_LINGER=0`）。axum 中间件做不到重置——别把 Reject 改回 403。
  - **远程** = 其余：先 Basic 认证出身份（页面、静态资源、`/api`、SSE 都算；独立的凭据缓存 / 按 IP 限速 / argon2 并发闸，与 WebDAV 的表互不相干），再套适配远程的跨站规则（`Origin` 与 Host 的主机名 + 端口一致即同源，scheme 忽略）。身份两种（`remote.rs::AuthGate`，先账号后主人）：**主人** = 固定用户名 `admin`（区分大小写）+ 访问密码，全权限（账号名大小写不敏感地禁用 `admin`——保留给主人，否则「同名账号 + 相同密码」会把主人挤成受限账号；配置里已有的同名账号不迁移）；**账号** = 账号名（精确匹配、区分大小写）+ 账号密码，要有 `web` 权限，没有的账号登不了网页（当它不存在）。认证结果是 `Session`（放进请求扩展；本机直连是 `Session::local()`）：`has(权限)`（本机 / 主人恒真）与 `check_path`（账号限定在自己的根文件夹内，越界 403 `out_of_scope`）；账号表或密码一变凭据缓存即清空（`RemoteGate::replace`）。`GET /api/auth/status` 带 `session` 字段（`{kind, name, root, permissions}`），前端据此隐藏入口。例外两个：PWA 清单与图标的 GET / HEAD（`is_public_static`）免密码——浏览器抓清单不带凭据；**`/dav` 对浏览器规则全部让路**（`is_dav`：本机三规则、访问密码、跨站规则都不套，只认带 WebDAV 权限账号的密码——客户端发来的 `Authorization` 是账号凭据，不能被拿去当访问密码校验）。让路排在 `Reject` 之后：来源不合格的连接照样重置，到不了 `/dav`。
  - vite dev 代理靠 `configure` 钩子改写 `origin` 才能过校验，别删。改规则要补单测并跑 `diag-remote.mjs`。
- **路由 → 访问级别**（`guard.rs::required_access`，纯函数 + 表驱动单测覆盖全部路由；未知的 `/api/` 路径一律 `Owner`，fail closed）：`Web`（`auth/status`、`files/list`、`files/download`、`preview`、`thumb`、`gallery`、`downloads`、`transfers`、`events`）→ 任何会话可读；`Upload`（`files/mkdir`、`/api/upload`、`/api/upload/begin`）→ 要 `web-upload`；`Delete`（files 的 rename / move / copy / delete、`recycle*`）→ 要 `web-delete`；`Owner`（`auth/login|logout`、`sync*`、`system*`、`system/accounts*`）→ 账号一律 403；`LocalOnly`（`upload/local`、`downloads/local`、`dialog/pick`、`system/open`）→ 远程会话（含主人）403 `local_only`。账号权限不够 / 碰 Owner 类 → 403 `{code:"forbidden", message:"账号没有此权限"}`；账号的根不是 `/` 时 `/api/recycle*` 一律 403（回收站条目没有路径，没法按根过滤）。
- **上传覆盖闸**（`api/upload.rs`，防篡改）：没有 `web-delete` 的账号会话上传，任何一个文件在云端的落点已有同名条目 → **整个请求 403 `forbidden`（「云端已有同名条目：…，该账号不能覆盖」）、一个都不传**，在登记传输任务之前就判，`force` 不豁免。新前端在 `begin` 判（同名**同大小**的是上次传上去的、跳过不碰云端，不算撞）；旧形态在整个请求落盘后判（`legacy_multipart`）。带子路径的文件（目录拖拽上传）按它的完整目标路径逐个判——顶层文件夹已存在不影响里面新名字的文件。落点目录由 `target_dir_of` 决定，**建父目录、闸门、预检、真正的上传四处共用**（库上传单个文件只会「传进给定目录 + 以本地文件名作云端名」，落点错了闸门就白查）。「存在与否」用 `state.fresh_dir_names` / `fresh_dir_items` 实时拉：绕过 TTL 缓存、照常过墓碑（刚删掉的名字视为不存在）、目标目录在云端还不存在 = 空集（新文件夹里不可能有东西）、其余失败（未登录 / 网络）整个请求被拒——判不了「不存在」就不放行。它是请求时点的判定，判后传前别人建了同名的竞态由库兜底（`force=false` 同名直接报错，`force=true` 也只是另起新名，不会覆盖）。本机 / 主人 / 带 `web-delete` 的账号完全不过闸。真实云端上的行为由 `diag-delete-perm.mjs` 验证。
- **带路径的接口都要过 `Session::check_path`**：files 的 list / mkdir / rename / move / copy / delete、`upload`（multipart 的 `path`、`begin` 的 `path` 与清单 / 目录上传每个文件的 `sub_path`——账号会话下必须是相对路径且不含 `.` / `..` 段）、`downloads` 的 `remote_path`、`preview` / `thumb` 的 `path`；`gallery` 对账号会话忽略请求起点、强制从根开始。**新加带路径的读 / 写接口时两头都加**（后端 `check_path`，前端按 `session.root` 收敛）。
- **传输任务按发起账号隔离**：账号只看得到、只能取消自己发起的任务（任务列表与 SSE 事件流都过滤——SSE 没有历史重放，连接时只有一条注释帧；取消别人的 → 404「任务不存在」）；任务的 JSON 形态不变。
- **允许远程连接**（`remote.rs` + `api/remote.rs`，`[remote]` 段默认全关，设置页的卡叫「远程访问」）：白名单 IP（地址或 CIDR）+ 白名单域名 + 独立访问密码（argon2id）；`GET / PUT /api/system/remote`，`[remote]` 只有 `enabled` / `allowed_ips` / `allowed_hosts` / `password_hash`（没有 `listen`——「启用 + 仅本机」那个中间状态已取消）。有效监听地址 = 开启时 `0.0.0.0`，否则 `127.0.0.1`，开 ↔ 关就是一次在线换绑（经 `main.rs::serve_loop`：中止旧 serve 任务只关监听套接字，已有连接继续服务完，触发换绑的 PUT 照常拿到应答；换绑失败则留在原地址且不落盘）。开启的校验先密码后白名单（都缺时报密码那条）。白名单与密码改完立即生效（`RemoteGate` 持 `Arc<RemoteSettings>` 快照，密码变更清凭据缓存）。
  - `CIRRUS_NO_PUBLIC_LISTEN`（设了任意值）让主服务恒绑 `127.0.0.1`，即使远程访问开着（`main.rs::effective_listen_host`，启动绑定与运行时换绑两处都过它）。只收紧不放松，给测试实例和自包含诊断脚本用：它们要在回环上模拟远程访问，而开发机首次监听非回环地址会弹 Windows 防火墙提示。
  - 「白 IP」只对直接公网监听有效：经反向代理 / 穿透时对端永远是代理，**不信任 `X-Forwarded-For`**（可伪造），靠域名白名单 + 密码——访问用的域名要进白名单，代理要原样透传 Host。
  - 重置 ≠ 拒绝连接：握手会完成，扫描器看得到端口开着，只是拿不到字节；要连端口都看不见得靠服务器防火墙。经代理时对方看到的是代理的行为（nginx 回 502、frp 断开）。
- **远程会话禁用依赖本机桌面的接口**（访问级别 `LocalOnly`）：`/api/upload/local`、`/api/downloads/local`、`/api/dialog/pick`、`/api/system/open` → 403 `local_only`（主人远程会话照旧被拦）。前端用 `utils/remote.ts::isRemoteSession` 隐藏这些入口；新增这类接口时两头都加。
- 缓存目录上限（`state.rs` 顶部常量）：缩略图 512 MiB、预览原图 2 GiB；启动清一次，新缓存落盘后经 `schedule_cache_trim()` 节流（10 分钟）清理；`trim_dir` 只扫一层，新增落盘缓存目录时要决定是否纳入。
- token 续期是**惰性**的：剩余 ≤ 7 天（或过期时间缺失）时下一次 `state.client()` 才换新并落盘，没有后台定时器。
- `state.settings` 是 `RwLock<AppSettings>`：改设置一律走 `state.replace_settings()`（先落盘再更新内存）。**读锁的克隆先绑定成局部变量再传参**：写进实参里守卫会活到语句结束、与内部写锁自锁，之后所有读设置的请求全部挂起。
- 系统选择器（`POST /api/dialog/pick`）：弹的是模态系统对话框、**出现在用户桌面上**，请求挂起到选择或取消；全进程同时只允许一个（第二个 409），取消返回 `{paths: []}`。
- 下载落盘（`POST /api/downloads/local {paths, local_dir, overwrite?}` → `{task_id}`）：同名默认跳过并以备注收尾；覆盖 = 旧目标改名挪开（`.cirrus-old-*`）→ 下载 → 就位 → 删旧，失败回滚；恢复失败会留下 `.cirrus-old-*`。开工前先把整批的完整大小预登记（目录含整棵树，走目录缓存；同名会被跳过的条目不统计），所以目录条目的树会多列一遍。
- **浏览器保存**（任何会话，不落服务器的盘）：单文件 `GET /api/files/download?path=` → `{url}`（对象存储的预签名直链，约 15 分钟有效；**不绑定 IP、不绑定 UA**，2026-12-20 真机验证），前端让浏览器直连对象存储，不经过本进程、不产生任务行；目录 `POST /api/downloads` 只登记 `pending` 任务，`GET /api/downloads/{id}` 一连上就认领（`Transfer::claim_pending`，只能取一次，再次 409）并流式下发——文件原样透传，目录边拉云端边打包（目录树走 `dir_items` 缓存 + 墓碑；某个子目录列不出来就整体失败、一个字节都不发）。zip 是 `zip_stream.rs` 自己写的「数据描述符」式前推写入：`zip` crate 的 `ZipWriter` 写完每个文件要回头改本地头，只能用在可 seek 的输出上，管道里用不了；条目一律 Store，响应长度事先算得出，`Content-Length` 精确（浏览器自己显示百分比、也认得出截断）。进度 = 已推给浏览器的文件字节；字节经 `tokio::io::duplex` 管道从阻塞线程流向响应体（背压靠管道容量，读端随响应体走）。**中途出错就掐断连接**：云端读失败 / 字节数与列表不符 → 响应体在 EOF 处回 `Err`（结果要在管道写端丢弃之前记下，否则读端会当成正常结束）；浏览器断开 → 写管道 `BrokenPipe` → 按取消收场；用户取消 → 看取消标记。登记后 60 秒没人取 → `expire_pending` 作废。真实行为由 `diag-download.mjs` 验证。
- 回收站（`api/recycle.rs`）：`GET /api/recycle?cursor=&limit=`（默认 100、**上限 100**，云端硬限制）、`POST /api/recycle/restore {ids}`（还原到原位置）、`POST /api/recycle/delete {ids}`（彻底删除）；`ids` 非空且 ≤ 100。条目只有名字、不带路径，一律按 `id` 操作。彻底删除前库会先翻回收站核对整批 id，有一个不在（已还原 / 已删除）就整批不提交（404）。没有「清空回收站」接口（刻意不做）。
- **同步任务护栏**（`api/sync_tasks/`，脱网单测锁定）：自动执行（定时 / 监控）永不删除；手动镜像删除在来源为空或无法确认来源非空时不出手（来源为空 → skipped，来源目录不存在 → failed）；保存时拒绝「镜像删除 + 云端根目录 / 盘符根」；文件夹监控只支持上传方向；上传方向生成计划前先确保云端目标目录存在（`ensure_cloud_target`）；每次运行结束整体 `list_cache.clear()`。
- 桌面集成（`desktop.rs`）：单实例——首选端口被占时探测 `/api/system/info`，是 Cirrus 就通知它开窗口、自己退出；release 无控制台；日志 `<cache_dir>/logs/cirrus.log`（每次启动截断）；CLI `--open` / `--hidden` / `--quit`；`POST /api/system/open` 优先启动 PWA 快捷方式，找不到才开浏览器；Windows 能力失败只降级。退出时 `/api/events` 的 SSE 流主动结束（否则优雅关闭一直等它、进程退不出去），`shutdown_watcher` 有 5 秒看门狗兜底强退。debug 构建的 stdout 日志写入器必须吞掉写错误（`SafeStdout`），否则控制台 / 管道断开时会 panic 并杀死处理请求的任务。
- **平台门控**：托盘（`desktop/tray.rs`）、快捷方式（`desktop/shortcut.rs`）、对话框挂主窗口只在 Windows 编译，`tray-icon` / `windows` / `raw-window-handle` 是 `[target.'cfg(windows)'.dependencies]`——新增 Windows 专属的 crate 或模块照此处理，否则 Linux / macOS 的发布构建直接挂。`rfd` 不带默认的 `wayland` 特性：它会动态链接系统 `libwayland-client`，musl 包就不是纯静态的了（Linux 的系统选择器走 XDG portal，不依赖 GTK）。
- **托盘左键一次手势（单击 / 双击 / 连点）只打开一次**（`desktop/tray.rs::ClickGesture`）：tray-icon 0.24 的窗口类没注册 `CS_DBLCLKS`，双击就是两组按下 / 松开，只能按系统双击时长（`GetDoubleClickTime`）做时间窗口。打开窗口 / URL 拉起的 `cmd` 必须带 `CREATE_NO_WINDOW`，否则每次单击托盘闪一个黑框。
- **PWA 检测只认真正的 PWA 启动快捷方式**（`desktop/shortcut.rs`）：路径上排除任何 `Startup` 目录（「开机自启」的快捷方式也叫 `Cirrus.lnk`，当成 PWA 会让托盘双击拉起又一个 cirrus.exe、循环拉起）；再用 COM（`IShellLinkW`）读目标，必须是浏览器应用模式启动器（`chrome_proxy.exe` / `msedge_proxy.exe` / 带 `--app-id=`、`--app=` / `explorer.exe shell:AppsFolder\…`）且不是本程序。拿不准一律当「没装」（`open_window` 回退到浏览器）。新增会拉起本程序的快捷方式时别放进搜索根，或同步更新判定。

## WebDAV 服务（`crates/cirrus/src/webdav/`）

挂在主服务的 `/dav` 路径下 + Basic 账号认证，把云盘以 WebDAV 暴露出去；**没有独立监听、没有独立端口**（能连到主服务 `/dav` 的只有本机直连和「允许远程连接」白名单内的来源，同一道闸门）。协议交给 `dav-server`，我们只写适配：`mod.rs`（服务快照、`/dav` 入口处理、根目录保护）、`auth.rs`（认证、缓存、限速）、`fs/`（云盘 → WebDAV 文件系统）；设置接口 `api/webdav.rs`（只剩服务开关），账号在 `api/accounts.rs`。

- **路由永远注册**（`api/mod.rs::router`：`/dav`、`/dav/`、`/dav/{*path}` → `webdav::serve`；带尾斜杠的 `/dav/` 通配路由接不住，必须显式注册），开关在运行时看 `state.webdav`（`RwLock<Option<Arc<DavService>>>`）：关闭 = 404 空体。`fallback` 对 `/dav` 前缀另有一道 404——`/dav` 下的请求绝不能回成 `index.html`。别在 `/dav` 下加别的路由。
- **单条请求的顺序不能变**（`DavService::handle`）：① 路径必须落在前缀内 → 否则 404；② 认证（在读请求体之前）；③ 根目录保护；④ 按账号 id 分发。
  - **前缀校验用 dav-server 自己的解析器**（`DavPath::new`：逐段解码、合并 `.` / `..`），规范化后等于 `/dav` 或以 `/dav/` 开头才放行。必须查：dav-server 的 `strip_prefix` 是**字节前缀匹配**，`/dav/../davx/y`（规范化后 `/davx/y`）会被 axum 的通配路由接住、再被它当成账号根下的 `x/y`。`/dav/..` 规范化成 `/`、`/dav/%2e%2e` 同理，都在入口 404。`/dav/%` 这种非法编码不算逃逸（当成账号根下名为 `%` 的条目），不用管。
  - 认证：`OPTIONS` 免凭据；其余 Basic 账号密码，401 的 realm 是 `Cirrus WebDAV`（与主服务访问密码的 `Cirrus` 必须不同——网页和 WebDAV 现在是同一个源，浏览器可能把一方的密码缓存放给另一方）。
  - `Destination` 不带 `/dav` 前缀（或前缀不符）时 dav-server 回 **502**（`DavError::IllegalPath` 的映射），解析发生在任何文件系统调用之前、不会创建目标。这是库的行为，别当 bug 修；`diag-webdav` 按实测断言。
- **根目录保护 `harden` 是防事故的，别删**：dav-server 删目录是自己递归、逐项删、出错只跳过，且对根目录没有保护（`DELETE` 账号根会真的清空它的根文件夹）。所以：目标是账号根（或 COPY / MOVE 的 Destination 是账号根）的非只读请求 403；所有 DELETE 改写成 `Depth: 0`，让 dav-server 只调一次 `fs.remove_dir`，整个文件夹一次进回收站（还原也是一个整体）。「账号根」= 规范化后等于 `/dav` 或 `/dav/`（`is_account_root`，`/dav/a/..`、`/dav//` 都算），与 dav-server 判根的条件完全等价——两边不一致就是「一边放行、另一边当成根」的事故。
- 认证：argon2id；凭据的带键摘要进 5 分钟缓存（不存明文）；同一 IP 10 分钟内失败 10 次封 10 分钟；全局最多 8 个 argon2 并发，拿到名额后复查封禁。认证必须发生在读请求体之前；日志不出现凭据。
- **账号是全局的**（`config.rs`，TOML 顶层 `[[accounts]]`）：一个账号 = 名字 + 密码 + 根文件夹 + 权限（`dav-read` / `dav-write` / `web` / `web-upload` / `web-delete`，kebab-case；另有兼容别名 `web-manage`）。隐含关系是链：`dav-write` ⇒ `dav-read`，`web-delete` ⇒ `web-upload` ⇒ `web`（所以不存在「可删除但不可写」的账号）；`web-manage` 只为旧配置保留（⇒ `web-delete`），界面不再展示、接口不应再新授，但仍可识别、老账号行为不变。保存时 `normalize_permissions` 补齐整条隐含链并按固定顺序排列，**读取时同样补齐**（`Account` 的反序列化），所以进内存的权限表永远是闭包——账号接口与会话 JSON 直接用它；`Account::has` / `Session::has` 沿链认整条，没补齐的表也认。`web-delete` 单独成一项是为了防篡改：没有它的账号能上传、能新建，但动不了已有条目（改名 / 移动 / 复制 / 删除 / 回收站要它，上传也不能顶掉已有同名，见「上传覆盖闸」）；它**只管网页**，WebDAV 仍只看 `dav-read` / `dav-write`。`root` 归一化并拒绝点段，`/` 即全盘，没有主次之分；账号名 `admin` 保留给远程主人，新建 / 改名 400。`[webdav]` 只剩 `enabled`；带 WebDAV 权限（`dav-read` / `dav-write`）的账号才能登 `/dav`，带 `web` 的才能登网页。旧键读入时折算：账号表 `[[webdav.users]]` 与更早的主账号三键（`username` / `password_hash` / `read_only`）折算进 `[[accounts]]`（权限按 `read_only` 折算：只读 = 读 WebDAV；凭据齐全才折算、重名跳过），`public` / `port`（独立监听时代）读入即丢；文件里留着旧键就在 `load_or_create_settings` 写回一次——新配置里不许再出现这些键。不变量「开启 ⇒ 至少一个带 WebDAV 权限的账号」：开启且一个都没有时 `PUT /api/system/webdav` 400；服务开着时把最后一个 WebDAV 账号删掉 / 改掉权限 400（「WebDAV 开启时至少保留一个 WebDAV 账号」）。
- **服务是一份可整体热替换的快照**（`DavService` = `AuthState` + 每个带 WebDAV 权限的账号一个 `DavHandler` + 兜底处理器；每个处理器都 `strip_prefix("/dav")`，所以 PROPFIND 的 href 带 `/dav`、`Destination` 也要带、文件系统看到的路径不带）。路由只在启动时建一次，生效 = 把快照放进 `state.webdav`：改账号 / 开关的接口固定「先构建新快照（服务开着时；失败 → 开关接口 400、账号接口 500，什么都不落盘）→ 落盘（`replace_settings`，顺带刷新远程闸门的账号表）→ 替换快照」，服务没开着只落盘。在途请求拿着旧快照处理完，不需要失效逻辑。`AuthState` 解析出账号 id，分发层按 id 选处理器（带各自的根前缀 `fs::join_root`，没有 `dav-write` 的账号挂只读方法集 `WEBDAV_RO`——协议层就没有写方法）；**查不到 id 的非 OPTIONS 请求一律 401，绝不回退到兜底处理器**。账号 id 重复 / 为空、用户名重复（大小写不敏感）、哈希损坏、一个能登的账号都没有 → 构建失败。账号管理接口 `POST / PUT / DELETE /api/system/accounts[/{id}]`（名字大小写不敏感唯一、上限 64）；`PUT /api/system/webdav` 只管 `enabled`。`state.webdav_settings` 是 `settings.webdav` 的独立副本，`replace_settings` 会顺带刷新它。
- **OPTIONS 一律免凭据，全落兜底处理器**（`capability_handler`，挂占位文件系统 `PlaceholderFs`）：任何路径都报「已存在的目录」，只为让 dav-server 算出 `Allow`（根路径 `OPTIONS,PROPFIND,COPY,LOCK,UNLOCK`，其它路径再多 `MOVE,DELETE`），其余方法一律拒绝。应答与路径是否存在、与账号都无关——**别把兜底换成带真实文件系统的处理器**（等于免登录探路径），也别挂 `FakeLs` 之外的任何真实东西。
- 云端接口的语义决定适配层的写法，改 `fs/` 前先知道：
  - 下载公开接口只有「落盘」，流式读取走上游 5.0 的 `personal().open_file_with_options(path, OpenFileOptions::range(a..=b))`；按位置开流、顺序读复用、`seek` 变位才重开。`read_bytes` 出错必须返回 `Err`，**绝不能返回空块**（dav-server 会当「文件被截断」补零发给客户端）。
  - 上传只接受本地路径、以本地文件名作云端名：PUT 先落 `uploads_dir/<uuid>/<目标名>`，`flush()` 才上传（唯一提交点，断开靠 `Drop` 清暂存；进程崩溃会留下暂存目录，设置页「清空缓存」可清）；覆盖 = 旧的先移入回收站。
  - 复制 / 移动是「按 ID 搬进目标目录」的云端任务：**名字不变**，复制是异步的。带改名的 COPY 要经本机中转，带改名的跨目录 MOVE 先改名再移动。
  - 所有删除都进回收站；没有对任意路径的「彻底删除」（只有回收站条目能按 `id` 删）；不要为临时用途建目录。
- 对外暴露跟着主服务走：本机直连恒可用；别的设备要先开「允许远程连接」且来源在白名单里，地址是 `http://<主机>:<端口>/dav/`。所以本机的 WebDAV 客户端也要用回环名当 Host（`127.0.0.1` / `localhost`），或者远程连接开着且所用的主机名在域名白名单里——用别的写法（如局域网 IP）会被当成非法来源重置。经反向代理 / 穿透时同样要透传 Host。明文 HTTP + Basic（「远程访问」卡上有提醒）；`OPTIONS *`（asterisk-form）进不了 `/dav` 路由（主服务回 405），HTTP/1.0 的客户端会被当成非本机。
- 前端：Service Worker 不能接管 `/dav` 和 `/api`——workbox 的 `navigateFallbackDenylist` 匹配的是「路径 + 查询串」，正则 `/^\/dav(?:[/?]|$)/`、`/^\/api(?:[/?]|$)/`；写成匹配完整 URL 的形态对 `/dav/…` 永远不命中，等于没配（出过）。`/api` 也排除了：对接口的导航（如下载地址）被回成 `index.html` 时，浏览器拿到一份应用外壳、下载悄悄落空（出过）。验证：无头 Chrome 打开首页、等 SW 控制页面后导航 `/dav/`，请求应当打到网络（401 质询）而不是被回成 `index.html`。dev 代理只转 `/api`，`/dav` 不经 vite。

## 前端约定（frontend/src）

- 没有 vue-router。**标签页是导航的单位**（`stores/tabs.ts`）：每个标签页自带页面种类 `TabKind`（files / gallery / transfer / sync / recycle / settings），侧栏点一下 `tabs.navigateActive(kind)` **顶替当前标签页**（files 的浏览状态保留，切回原样恢复）；新标签页进首页（个人云根目录）；关掉最后一个标签页调 `window.close()`，关不掉就显示空标签页状态；按 localStorage 的 `cirrus.session_tabs` 恢复（记录带 kind，兼容旧的纯路径格式；分屏结构不恢复）。文件标签页里是 `PaneTree`（二叉树，leaf = `FileView`），URL 不变。每个标签页带一条**页面轨迹**（`Tab.trail` / `trailIndex`：换页面时记一笔，同一页面里的目录浏览另算），横幅的「后退 / 前进」跨页面走它；新的目录浏览会丢掉轨迹上的前进分支（同浏览器）；轨迹不进会话记录。`addTab` / `navigateActive` 对「第一个参数是路径」的旧调用有运行时兜底（诊断脚本经 pinia 直接调，没有类型检查；没有它会把路径当页面种类、渲染出一张空卡片）。弹窗和右键菜单经 store 打开（`stores/dialogs.ts`、`stores/context.ts`），由 `App.vue` 挂载的 `DialogHost` / `ContextMenu` 渲染——例外：同步页的任务编辑器与计划预览是本地 `ref` + `GlassModal`，不进 dialogs 栈。
- **弹窗是栈**（`stores/dialogs.ts` + `components/common/modalStack.ts`）：
  - `open` 入栈、`current` 是栈顶、`DialogHost` 逐层渲染；`GlassModal` 打开入 `modalStack`，Esc 只关栈顶（各弹窗都监听 window 的 keydown，靠栈判定谁在最上面）。
  - `dialogs.close()` 弹的是**当时**的栈顶：按钮 / Esc 这类从栈顶发起的调用用它；**异步操作做完后的收尾必须写 `dialogs.close(props.req)`**（只关自己那层）——操作在途时这层可能已被 Esc 关掉、栈顶换了人。监听「确认框被取消」同理盯住那个请求是否还在 `dialogs.stack` 里。
  - 弹窗开着时底下的视图让出快捷键：`FileView`（keydown 与系统粘贴）、`RecycleView` 的键盘入口都有 `hasOpenModal()` 守卫（双击文件行打开预览后焦点仍在窗格根）。`TitleBar` 的标签页快捷键**刻意不守卫**：提前返回而不 `preventDefault`，Ctrl+W 会漏给浏览器关掉整个窗口。
- **会话身份**（`stores/session.ts`，数据来自 `/api/auth/status` 的 `session` 字段，`auth.refresh` 后 `session.adopt`）：`can(p)`（是否拥有某权限，本机 / 主人恒真）、`root`（可见范围的顶）、`scoped`（账号且根不是 `/`）、`kindVisible`（侧栏页面显隐：账号一律没有设置页 / 同步页，回收站要 `web-delete` **且**根是 `/`——后端对限定根的账号一律拒绝回收站接口，只看权限不看根会让入口出现、点开是报错，出过）。前端只负责按它隐藏入口与收敛路径——真正的强制在后端；**旧后端 / 旧 mock 没有 `session` 字段 = 全权限、根为 `/`**。带路径的导航统一过 `tabs.clampToRoot`（根外一律落到根），会话信息就位后 `tabs.convergeToRoot()` 把被隐藏的页面与越界路径收敛掉（`App.vue` watch `session.info`，幂等）。
- 设置页的账号卡（`AccountsPanel.vue`）：账号列表 + 「添加账号」；权限胶囊（`PermissionCapsules.vue`）**点胶囊即存**——乐观更新这一行、失败回滚，请求在途只禁用这一行的胶囊；开一项自动带上隐含前置（写含读、删除 ⇒ 上传 ⇒ 访问网页），关前置连带关依赖项，最终以后端回填为准。添加 / 编辑是 `AccountDialog.vue`（编辑时密码留空 = 不改；根文件夹可叠开「选择云端文件夹」，从已保存的根开始找）。
- **远程会话没有本机桌面**：`utils/remote.ts::isRemoteSession`（主机名不是回环名；模块加载时算一次，运行时不变——测远程形态只能换主机名，如 `127.0.0.2`）为真时，依赖系统选择器 / 本机路径的入口（「下载到…」「上传文件」「上传文件夹」、本机路径的粘贴、同步编辑器的本机文件夹「选择」）一律不渲染——后端对这些接口一律 403 `local_only`。浏览器自己的文件上传、普通下载、内部剪贴板不受影响。新增这类入口两头都处理。**账号权限同理**：入口按 `session.can()` 显隐——上传 / 新建文件夹要 `web-upload`，改名 / 剪切 / 复制 / 粘贴（内部剪贴板）/ 删除 / 内部拖拽 / 回收站要 `web-delete`（`FileView.vue` 里是 `canUpload` / `canDelete` 两个能力，不是过去的一个 `canManage`），新增依赖权限的入口两头都处理（前端隐藏 + 后端访问级别）。设置页账号卡的权限胶囊是「访问 / 上传 / 删除」，开「删除」自动带上「上传」「访问」，关「上传」连带关「删除」，关「访问」连带关「上传」「删除」；「管理」胶囊已拿掉。
- **浏览器下载的触发**（`stores/transfer.ts::navigateDownload`）：隐藏 iframe 当 target，锚点带 `download` 属性。**同源地址必须带 `download`**——没有它就是一次路由导航，会被 Service Worker 的导航回退接管、回成 `index.html`，下载悄悄落空、任务 60 秒后作废（出过，CDP 里表现为 `type=Document`、`mime=text/html`、`fromCache=true`）；跨源的对象存储直链上该属性被浏览器忽略，文件名由响应的 `Content-Disposition` 决定。单文件（`createDownload(…, isDir = false)`）先经 `http` 取直链再导航：接口报错由 `http` 弹 toast，不建任务；目录建任务后**立即**导航到取流地址（不等 SSE），任务在实时事件里 `failed` 才弹「下载失败」，`cancelled` 不弹。
- API 封装在 `api/*.ts`，统一走 `api/client.ts` 的 `http`（非 2xx 自动弹 toast，409 不弹、交给调用方）。`http` 维护在途计数 `apiInFlight()`，前端自更新靠它判断「有请求没跑完，先别重载」——绕开它的请求不计入：`PreviewModal.vue` 的文本预览、浏览器端 multipart 上传的 XHR（`api/uploads.ts`，为拿 `upload.onprogress`，失败要调用方自己弹 toast）、SSE。传输进度：浏览器 → 本地服务一段来自上传 XHR，之后由 SSE `/api/events` 接管（`stores/transfer.ts`）；同步任务的运行也在同一份任务列表里，快照的 `note` 是「成功但有细节」的备注（界面已展示，`api/sse.ts::normalizeEvent` 也映射了）。
- 任务行进度统一走 `stores/transfer.ts::transferProgress`：成功结束按 100%；终态且 `total <= 0`（如没有内容要传的同步）不画条、不显示百分比和字节数，**绝不能显示成 0%**。
- 同步页（`SyncView.vue`）：任务列表与运行态在 `stores/syncTasks.ts`（进行中的运行按 `run_task_id` 映射 SSE 进度），卡片 / 编辑器 / 计划预览在 `components/sync/`。
- 图片页（`GalleryView.vue`）：`stores/gallery.ts` 拉全量媒体、按修改时间倒序分月（60 秒去重，刷新强制重拉）；月份分节用 `content-visibility: auto`。**形态是「工作区类」视图**：内容卡片里 = 月份槽位（滚动区**外面**的固定行，40px，显示当前滚到最上面的那个月；标签透明度 = 该月自带标题滚出顶缘的比例，第一个月 / 骨架期恒 1——同一个月不会同屏都清楚；骨架期占位，空态 / 失败态不显示）+ 滚动区（除第一个月外，每月节开头自带一行静态月份标题，内容与槽位同款：随内容滚走、无底色、**绝不吸顶**）。右缘一列月份刻度（覆盖层，滚动区外、不随内容滚，月份 ≥ 2 才渲染）：静止完全不可见，指针靠到卡片右缘（≤ 24px、滚动区上下范围内，根上 `pointermove` 判定，不放悬停区元素）或正在滚动时淡入，移开（160ms 缓冲）/ 停下（800ms）/ 弹窗打开时淡出；一个月一条、**等距**（不按内容高度：中心距 16px、放不下缩到最小 4px），当前月主题色长刻度、悬停深灰并出「YYYY M 月」胶囊；点击立即跳月（滚到该月自带标题整行滚出顶缘，落点与第一个月静止时同观感；之后几帧复测校正 content-visibility 的估算高度）；右端锚在滚动条左侧 2px（`offsetWidth − clientWidth` 实测），可交互区不压滚动条、长刻度不进格子区域；根不接收指针事件、只有指针在右缘区时各条才放行，wheel 转给滚动区。探针：`data-gallery-rail`（带 `data-state`）、`data-gallery-rail-tick="<key>"`（当前月带 `data-current`）、`data-gallery-rail-label`。页头（图标 + 标题 + 数量胶囊）与动作（分段筛选 + 刷新）经 Teleport 放进横幅的第 2 / 3 行。筛选状态在 store 的 `filter` 里（切走再回来保留），`months` / `indexOf` / 预览的 `list` 都基于筛选结果。格子统一方形裁切（瀑布流刻意不做：后端不给图片尺寸）；悬停 = 放大 + 内描边变主题色 + 投影，**不要用变淡**（像禁用态）。首屏骨架屏与正式网格同一套列模板。
- 回收站页（`RecycleView.vue` + `api/recycle.ts`）：游标翻页；还原 / 彻底删除按 100 个一批顺序发，成功的 id 才移除，还原后 `tabs.bumpRefresh()`；彻底删除复用 `ConfirmDialog`（`dialogs.open({kind:'confirm', danger:true})`，文案「彻底删除 N 项？」／「无法撤销。」）；条目没有路径，图标用 `KindIcon`、**不用 `ThumbImg`**；侧栏「回收站」在「同步」与「设置」之间。形态与图片页同一套：列头是滚动区外面的固定行（名称 / 大小 / 删除时间 / 剩余，列头 / 行 / 骨架共用 `.recycle-grid`），有选中项时页头多一枚「已选 N 项」胶囊，动作（还原 / 彻底删除 / 刷新）在横幅第 3 行；剩余天数按 `remaining_days` 分档（`null`「—」、> 7 灰、1~7 警示色、0「今天」错误色）。快捷键挂在滚动容器上（`tabindex="0"`）；点空白清空选区走 `onListClick`（行列表有包裹层，`click.self` 点不到内边距）。
- **两页共同的规矩**：滚动区不给上下 padding（留白放在月份节 / 行列表上）；列头 / 月份槽位是滚动区**外面**的固定行、不带底色——不要做回吸顶条（玻璃底色盖不住下面滚过的内容，出过一条白条）；图片页滚动区里的月份自带标题是随内容滚走的静态行，同样不是吸顶条。
- `useTransferNotify`（任务从进行中变终态时合并发一条系统通知，仅页面不可见、设置开启且已授权）；`useInstallPrompt`（接住 `beforeinstallprompt`，设置页「安装应用」用）。
- 目录缓存两层：后端 TTL + 前端 `stores/dirs.ts`（60s stale-while-revalidate）。写操作后调 `tabs.bumpRefresh()`，`FileView` 才强制走网络。**上传例外**：上传接口返回只代表本地服务收下了数据——不要在它返回处提示完成或刷新目录（只有下面说的回退路径才这样做）。「上传完成 / 失败」提示与 `bumpRefresh()` 只由**实时终态事件**触发（历史重放 `live = false` 不触发），500ms 合并窗口；取消不弹提示但同样刷新。新增上传入口照此接线；同步任务（`kind = sync`）刻意没纳入（定时同步空跑会周期性刷新）。
  - **浏览器上传的常态（事件通道在线）是两步**：拖入当下先 `addLocalUpload` 建本地行给反馈（登记要列云端目录，大文件夹要几秒，不能这几秒什么都没有）→ `beginUpload` 交清单 → 登记响应一到 `adoptUpload` 把本地行并进后端任务（之后进度按 SSE 的云端字节走，不看 XHR 进度）→ `uploadMultipart(…, task)` 只发没被跳过的条目。409（同名不同大小）撤掉本地行、走「覆盖上传」确认框后带 `force` 重来；`task_id` 为 `null` = 全部已在云端，撤行并弹「已在云端，跳过 N 项」；其它登记失败撤行并弹原因（`dropLocalUpload`）。数据流的 XHR 失败**不弹提示**：后端会感知断开让任务失败（终态事件弹）；连接半开时后端感知不到，`settleBrokenUpload` 等 30 秒还没到终态就取消它。
  - **回退到老流程**（本地任务行 `addLocalUpload` + XHR 进度，响应带回 `task_id` 后 `adoptUpload` 并入后端任务）：SSE 没连上，或 `begin` 回 404（旧后端没有登记接口）。响应没有 `task_id`（旧后端）时立即收尾并提示。
- `FileView` 里**条目的完整路径按 `entriesDir` 算，不用 `state.path`**：进入没缓存的目录时旧列表会留到新列表返回，这期间 `state.path` 已是新路径。`load()` 只认最后一次请求（`loadSeq`）。「当前目录」语义的操作（新建、粘贴目标、上传目标、空白处落点）仍用 `state.path`。
- 「选择云端文件夹」（`PickerDialog.vue`）同一套规矩：**单击 = 选中、双击 = 进入**；路径只按 `entriesDir` 拼；`goTo` 是唯一导航入口（带 `loadSeq`）；加载中列表整段替换成加载提示。侧栏固定项（`PinnedList.vue`）只在窗格路径与它**完全相等**时高亮。
- 缩略图经后端代理 `/api/thumb?path=&v=<size>-<modified>`（`ThumbImg.vue`），版本参数用于击穿浏览器缓存。
- 拖放上传（`utils/dnd.ts`）：`webkitGetAsEntry` 必须在 drop 事件的同步阶段调用（第一个 `await` 之前），否则文件夹收集不到。
- **短条目的列表输入**（远程访问白名单，IP 与域名合并一张表）用 `components/settings/WhitelistEditor.vue`：一行单行添加栏（右端「添加」段与框一体；有内容时左侧出现清除 ×）+ 下面一行一条的表（无表头，先全部 IP 再全部域名，按输入内容自动判型：IPv4 / IPv6 / CIDR → IP，其余一律域名，形状不对的错误交给后端校验）。行首类型小字可点击切换 IP ⇄ 域名（钩子 `data-whitelist-type`），用来纠正自动判型——用 IP 地址访问时 Host 就是那个 IP，必须放在域名表里。逗号 / 分号 / 任意空白 / 回车都是分隔符，去重不区分大小写、已在表里的不再加，输入法组合中的回车不提交；添加 / 删除后立即保存（父级 `NetworkPanel` 即存，请求在途时「添加」与删除 × 禁用——输入框刻意不禁，禁了浏览器会夺走焦点，加完一条就没法接着打下一条）。**多行粘贴必须在 `paste` 事件里拦**——单行 `<input>` 的 `value` 会被浏览器剥掉换行（`a\nb` 读回 `ab`），不拦会把两条粘成一条。外框挂 daisyUI 的 `.input`（固定 `h-7`，与同卡输入框同高同聚焦样式），别手搓边框 / 聚焦色。探针钩子七个：`data-whitelist`（整块根）、`data-whitelist-input`（添加框）、`data-whitelist-clear`（清除 ×，仅有内容时存在）、`data-whitelist-add`（「添加」，无可添加内容时 `disabled`）、`data-whitelist-row`（表行，带 `data-type="ip"|"host"` 与 `data-value`）、`data-whitelist-remove`（行尾删除 ×）、`data-whitelist-type`（行首类型小字，点它切换 IP ⇄ 域名）。
- 样式都在 `assets/styles/main.css`（daisyUI 自定义主题 + Tailwind `@theme` / `@utility`）。玻璃卡面用 `.cirrus-glass` / `.cirrus-glass-strong`，**不要用 `.glass`**（与 daisyUI 的类冲突；`frontend/README.md` 里是旧名）；复用 `.icon-btn`、`.menu-item`、`.nav-item`、`.file-item`。视觉 token 见 `DESIGN.md`。代码风格由 Prettier 统一（`frontend/.prettierrc`：无分号 / 单引号 / 行宽 120），改完前端跑 `npm run format`。
- **改接口三处同步**：Rust handler → `api/types.ts` → `scripts/mock-server.mjs`。mock 是手写的，偏差过（上传接口的响应形态、`/api/gallery` 一直返回空），以 Rust handler 为准。mock 的 `/api/upload/begin` 不模拟预检（不跳过、不冲突，只建任务），带 `?task=` 的 `/api/upload` 沿用同一个任务。mock 的 `/api/thumb` 返回按 `path` 哈希出确定色相的 SVG；`CIRRUS_MOCK_RICH=1` 时追加 `/相册` 下跨 7 个月的 84 个媒体（不设时种子树不变，冒烟依赖这一点）。设置页用到的 `/api/system/webdav`（只有 `enabled`）、`/api/system/accounts*`、`/api/system/remote` 在 mock 里都有，校验规则照 Rust handler 抄。
- **外壳**（Explorer 式，`App.vue`）：顶部横幅横贯全宽、贴窗口顶，**所有页面恒为三行、每行 44px**（切页面时内容卡片不跳；没有标签页的空状态也是三行）。① 标签条 `TitleBar`——PWA 窗口按钮所在的标题栏区（WCO），也是拖动窗口的区域；② 第 2 行（`HeaderRow`，带 `data-header-row`；**所有页面共用的三列骨架**：导航按钮组（固定 7.625rem）｜ 地址框（撑满）｜ 行尾（固定 8rem，文件页放搜索框）——两头列宽固定、功能页留空，地址框才会在每个页面落在同一个位置、同一个宽度，切页面时不跳）：文件页由 `AddressBar` 填三列（导航按钮 / `Breadcrumb` / 搜索框），功能页由 `App.vue` 填。**导航列在所有页面都是同一组四个按钮**（`NavButtons.vue`：后退 / 前进 / 上级 / 刷新，只上报意图）：文件页问聚焦窗格，功能页问标签页的页面轨迹——上级恒禁用（保留按钮、置灰），刷新经 `ui.refreshView()` 发信号、各功能页 `watch(() => ui.viewRefresh)` 重新拉数据（设置页给面板网格换 key 整体重挂），功能页第 3 行不再放「刷新」。**后退 / 前进在文件页是一条线**（`FileView.vue::back` / `forward`，横幅按钮与 Alt+方向键共用）：后退先退页面轨迹、到了起点再退窗格的目录历史；前进先走目录历史、走完再前进到轨迹上的下一个页面。功能页的地址框是 `<div data-view-header-slot class="crumb-bar">`（`.crumb-bar` 与面包屑的框是同一个类，在 `main.css`），各页把「图标 + 名字 + 数量胶囊」Teleport 进来，图标与名字的样式同路径段（13px、图标 60% 不透明）——**别把它做回裸的「图标 + 大标题」**；③ 第 3 行命令栏（根节点带 `data-command-row`）：文件页是 `CommandBar`，功能页是 `CommandRow` + `<div data-view-command-slot>`，各页把动作按钮 Teleport 进来，按钮用公共的 `.cb-btn` / `.cb-sep` / `.cb-label`（样式在 `main.css` 层外，与 `CommandBar` 共用一份；按下不接键盘焦点，焦点留在下面的视图里）。文件页的两行由 `FilesChrome` 按聚焦窗格的登记对象（`explorer/paneChrome.ts`）渲染、跟随聚焦窗格（分屏时聚焦窗格画主题色内描边）；注册表按窗格 id 登记，`FileView` 要 `watch` `props.state.id` 重登记——切标签页时 `FileView` 实例被复用、只换 props，不重登记横幅就跟不过去（出过）。窗格自己只剩内容区 + 状态条。横幅下面左右分栏：**导航窗格**（`SideBar.vue`，贴窗口左缘、通到底、不带外边距）+ 内容卡片（四周 8px 的悬浮玻璃卡，所有页面同一种）。导航窗格永远展开、没有折叠态：默认 220px，右缘把手可拖（160–400px 且 ≤ 窗宽一半；存 `cirrus.sidebarWidth`，拖动中只改内存、松手落盘，不加过渡动画）；主项与固定项之间只有一条细线、不放文字。新加侧栏条目：图标放进 `.nav-icon` 槽、文字对齐标签列。功能页新增动作放进第 3 行，别退回页头堆按钮。激活标签靠 `.tab-pill.active` 的 `z-index: 1` 盖住标签条底部的 1px 分隔线。
- `useTitlebarArea().controlsInset` 是标签条右侧给原生窗口按钮的预留宽度：**只有 `navigator.windowControlsOverlay.visible` 为真才采信 `getTitlebarAreaRect()`**（普通标签页里它是全零矩形，会把标签条挤成 0 宽），另有 40% 窗宽上限兜底。
- 地址行（导航按钮 + `Breadcrumb.vue` 地址栏：点击空白或 Ctrl+L 直接输入路径，也是拖放落点；末尾是搜索框）和命令栏都在横幅上、作用于当前标签页的聚焦窗格；窗格自己只有内容 + 状态条。`CommandBar.vue` 只接 props / 发 emit，动作全在 `FileView.vue`；新的窗格操作放进命令栏，不要退回「一行图标堆」。
- 命令栏 = 平铺按钮 + 三个固定下拉（新建 / 排序 / 查看，用 `Dropdown.vue`，不走菜单体系），没有固定的「更多」。不够宽时先只留图标（容器查询 ≥ 63rem 才显示文字），再放不下才从右往左收进「更多」（`CommandBar.vue::relayout` 按实测宽度算，显隐直接写 `hidden` 属性；带子菜单的项标 `data-cb-keep`、永远留在栏上）。新加按钮要带 `data-cb-item` 并在「更多」里加对应的 `v-if` 项。「更多」必须和项列表是并列的弹性子项，否则极窄时自己会被挤出可视区。
- 右键菜单统一走 `utils/menu.ts` 的 `MenuItem`（固定宽度的前置图标位，行尾只放勾选和子菜单箭头；二级菜单用 `children`）。菜单行和色板由 `MenuList.vue` 渲染，**样式放在渲染它的组件的 scoped 块里**（`ContextMenu.vue` 的 scoped 选择器匹配不到 `MenuList` 内部）。子菜单定位按父面板边缘算（面板有内边距）。
- 三个 localStorage 小 store：`stores/labels.ts`（文件夹颜色标签）、`stores/pins.ts`（固定到侧边栏）、`stores/clip.ts`（内部剪贴板，仅会话内）。**任何重命名 / 移动 / 删除云端条目的新代码路径都要调 `labels.repath` / `pins.repath` 或两者的 `removeTree`**。
- Ctrl+V 优先级：系统剪贴板有文件 → 上传；否则内部剪贴板有内容 → 内部粘贴（copy = 复制，cut = 移动）。浏览器只在系统剪贴板有可读内容时派发 `paste`，所以 `FileView` 在 keydown 里用短超时兜底，两者不能只留其一。
- 窗格快捷键只在 `FileView` 根节点（`tabindex="0"`）有焦点时生效；从子树之外（如侧栏固定项）触发导航后要把焦点移回目标窗格。
- 玻璃模糊度 / 透明度是设置页的两个旋钮：`settings.apply()` 写 `--app-blur`、`--app-glass-alpha`、`--app-glass-strong-alpha`、`--app-glass-split`；`.cirrus-glass*` 一律用变量。
- 账号状态由 `auth.refresh(true)` 静默刷新（10 分钟 / 回到窗口 / 进设置页）。
- **前端自更新**（`composables/useAppUpdate.ts`）：注册走 `virtual:pwa-register`（`vite.config.ts` 里 `injectRegister: null`、`registerType: 'autoUpdate'`），加载时 / 每 15 分钟 / 重新可见与获得焦点时 `registration.update()`。新 SW 激活（`onNeedReload`；不给这个回调时插件默认无条件 `location.reload()`）后只在安全时机重载：dialogs 栈顶没有弹窗（同步页的本地弹窗不算）、右键菜单没开、焦点不在输入控件、没有进行中的传输、没有在途 API 请求，且距最近一次 keydown / pointerdown / pointerup / paste 满 3 秒（点「确定」后的请求、回车提交的重命名不能被打断）；页面在后台时没有进行中的传输和在途请求就重载。不安全就挂起，由 store 变化、可见性 / 焦点变化和一次性定时器补判断，不做高频轮询；重载前在 sessionStorage 留标记，30 秒冷却防重载循环。dev 下没有 SW。
