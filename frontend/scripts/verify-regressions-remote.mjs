// 远程会话回归一节：Cirrus 支持从公网域名 / 别的机器打开后，依赖「运行 Cirrus 那台
// 电脑」的本机桌面与本地文件系统的入口必须直接隐藏（不渲染；后端对这些接口一律
// 403 {code:"local_only"}）：
// - 文件右键菜单 / 图片页右键菜单里的「下载到…」（下载到本机文件夹）
// - 「新建」下拉里的「上传文件」「上传文件夹」（系统选择器上传）
// - 同步任务编辑器里本机文件夹的「选择」按钮（路径输入框保留，仍可手输）
// 正常（本机）地址下这些入口必须照常存在——别把本机的功能藏没了。
//
// 自包含的一节：导出 remoteSection({ browser, check, errors })，返回 { total, failed }，
// 由主脚本（verify.mjs）接线调用。只在设置了 CIRRUS_VERIFY_REMOTE_BASE（一个主机名
// 不是回环名的前端地址，用来模拟远程会话）时执行远程侧用例，否则打印「跳过」；
// 正常地址仍从 CIRRUS_VERIFY_BASE 读（默认 http://127.0.0.1:5173）。
//
// 第二个 dev 服务器这样起（回环别名 127.0.0.2，不暴露到局域网）：
//   CIRRUS_API_TARGET=http://127.0.0.1:13901 CIRRUS_VITE_HOST=127.0.0.2 npx vite --port 5174 --strictPort
//   CIRRUS_VERIFY_REMOTE_BASE=http://127.0.0.2:5174 npm run verify
// 必须用环境变量 CIRRUS_VITE_HOST 而不是 `--host`：vite.config.ts 据此把依赖缓存分到
// node_modules/.vite-127.0.0.2，两个服务器共用 node_modules/.vite 时预优化会互相覆盖。
//
// 账号会话回归一节（本文件末尾的 accountSessionSection）：针对一套
// CIRRUS_MOCK_SESSION=account 的 mock + dev，验证受限账号的界面形态（默认权限
// web,web-upload、根文件夹 /相册）。环境这样起（主机名不能是回环名，否则前端不进远程
// 形态；CIRRUS_VITE_HOST 必须与另外两个 dev 不同，依赖缓存才分得开）：
//   CIRRUS_MOCK_PORT=13912 CIRRUS_MOCK_SESSION=account node scripts/mock-server.mjs
//   CIRRUS_API_TARGET=http://127.0.0.1:13912 CIRRUS_VITE_HOST=127.0.0.3 npx vite --port 5175 --strictPort
//   CIRRUS_VERIFY_ACCOUNT_BASE=http://127.0.0.3:5175 npm run verify
// 未设 CIRRUS_VERIFY_ACCOUNT_BASE 时该节跳过、零计数。
//
// 账号删除会话回归一节（deleteScopedScenario）：同一套起法的第三套 mock + dev，
// 权限带 web-delete 但根文件夹仍不是 /（回收站接口对限定根的账号一律拒绝，入口要隐藏）：
//   CIRRUS_MOCK_PORT=13913 CIRRUS_MOCK_SESSION=account CIRRUS_MOCK_SESSION_PERMS=web,web-upload,web-delete node scripts/mock-server.mjs
//   CIRRUS_API_TARGET=http://127.0.0.1:13913 CIRRUS_VITE_HOST=127.0.0.4 npx vite --port 5176 --strictPort
//   CIRRUS_VERIFY_ACCOUNT_DELETE_BASE=http://127.0.0.4:5176 npm run verify
// 未设 CIRRUS_VERIFY_ACCOUNT_DELETE_BASE 时该节跳过、零计数。
//
// 与 verify-regressions.mjs 同一套隔离约定（勿破坏）：
// - 每个场景各开一个独立的隐身上下文（createBrowserContext），节末随上下文销毁；
// - 本模块新产生的截图一律落在临时目录，不进 frontend/verify-*.png。
import { mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

// 正常地址：默认 vite dev(5173)
const BASE = (process.env.CIRRUS_VERIFY_BASE ?? 'http://127.0.0.1:5173').replace(/\/+$/, '')
// 远程模拟地址：主机名不能是本机回环名（utils/remote.ts 按 localhost / ::1 /
// 127.0.0.1 / *.localhost 判本机），否则前端不会进入远程形态
const REMOTE_BASE = (process.env.CIRRUS_VERIFY_REMOTE_BASE ?? '').replace(/\/+$/, '')
// 账号会话地址：一套 CIRRUS_MOCK_SESSION=account 的 mock + dev（见文件头注释）
const ACCOUNT_BASE = (process.env.CIRRUS_VERIFY_ACCOUNT_BASE ?? '').replace(/\/+$/, '')
// 账号删除会话地址：权限带 web-delete、根文件夹不是 / 的第三套 mock + dev（见文件头注释）
const ACCOUNT_DELETE_BASE = (process.env.CIRRUS_VERIFY_ACCOUNT_DELETE_BASE ?? '').replace(/\/+$/, '')

// 临时截图目录：只在排查失败时看，不进仓库（系统临时目录，不依赖用户名）
const TMP_SHOT_DIR = join(tmpdir(), 'cirrus-verify')
const tmpShot = (name) => {
  mkdirSync(TMP_SHOT_DIR, { recursive: true })
  return resolve(TMP_SHOT_DIR, name)
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

// 独立隐身上下文：localStorage 与页面状态都随上下文销毁，场景互不可见
async function withFreshContext(browser, run) {
  const ctx = await browser.createBrowserContext()
  try {
    await run(ctx)
  } finally {
    await ctx.close().catch(() => {})
  }
}

// 运行时错误并入 errors（参与主脚本退出码）；同时本地留一份，供「无控制台报错」断言。
// opts.ignore4xx：账号会话里后端对越权请求的 4xx 是预期行为，浏览器会把非 2xx 响应
// 当资源错误打进 console——这类已知噪音不计入全局失败。
function wireErrors(page, tag, errors, opts = {}) {
  const local = []
  page.on('pageerror', (err) => {
    errors.push(`[pageerror][${tag}] ${String(err.message ?? err).slice(0, 200)}`)
    local.push(`pageerror: ${String(err).slice(0, 120)}`)
  })
  page.on('console', (msg) => {
    if (msg.type() === 'error') {
      if (opts.ignore4xx && /Failed to load resource.*status of 4\d\d/.test(msg.text())) return
      errors.push(`[console.error][${tag}] ${msg.text()}`)
      local.push(msg.text().slice(0, 120))
    }
  })
  return local
}

// 轮询快照直到 pred 成立；超时把最后一次快照带进报错，方便定位卡在哪一步
async function waitFor(snap, pred, label, timeout = 15000) {
  const end = Date.now() + timeout
  let last
  while (Date.now() < end) {
    last = await snap()
    if (pred(last)) return last
    await sleep(50)
  }
  throw new Error(`等待超时：${label}；最后状态 ${JSON.stringify(last)}`)
}

// 文字必须按「独立条目」精确相等匹配：右键菜单里「下载」「下载到…」并存，子串匹配会互相误伤
const hasExact = (texts, label) => texts.some((t) => t === label)

/**
 * 一个场景 = 一个前端地址 + 期望形态：
 * - expect = 'hidden'：远程会话，本机入口一律不出现；
 * - expect = 'shown'：本机会话，入口照常在（回归保护）。
 * 四个检查点：文件右键菜单、「新建」下拉、图片页右键菜单、同步任务编辑器。
 */
async function entriesScenario(browser, hit, errors, tag, base, expect) {
  const hidden = expect === 'hidden'
  const T = (name) => `${tag} ${name}`
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    const consoleErrors = wireErrors(page, tag, errors)

    // 右键菜单渲染在 [data-menu-panel] 浮层里；Dropdown（「新建」）的面板没有这个标记，
    // 单独按全局 .menu-item 读（读它之前右键菜单已关闭，不会混入）
    const menuTexts = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('[data-menu-panel] .menu-item')].map((el) =>
          el.textContent.replace(/\s+/g, ' ').trim()
        )
      )
    const dropdownTexts = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('.menu-item')].map((el) => el.textContent.replace(/\s+/g, ' ').trim())
      )
    const menuOpen = () => page.evaluate(() => document.querySelectorAll('[data-menu-panel]').length > 0)
    const sideButton = (title) =>
      page.evaluate((t) => {
        const btn = document.querySelector(`aside nav button[title="${t}"]`)
        if (!btn) throw new Error(`找不到侧栏入口：${t}`)
        btn.click()
      }, title)

    try {
      await page.goto(`${base}/`, { waitUntil: 'networkidle2', timeout: 90000 })
      await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, {
        timeout: 30000,
      })

      // —— 检查点 1：文件右键菜单的「下载到…」——
      await page.click('[data-file-item="readme.txt"]', { button: 'right' })
      // 「下载」（流式下发）在远程会话照常保留，用它当「菜单已打开」的锚点
      await waitFor(menuTexts, (t) => hasExact(t, '下载'), '文件右键菜单打开')
      const fileMenu = await menuTexts()
      hit(
        T(hidden ? 'R1 远程：文件右键菜单没有「下载到…」' : 'L1 本机：文件右键菜单有「下载到…」'),
        hidden ? !hasExact(fileMenu, '下载到…') : hasExact(fileMenu, '下载到…'),
        fileMenu.join(' | ')
      )
      hit(T('文件右键菜单的「下载」（流式下发）保留'), hasExact(fileMenu, '下载'), fileMenu.join(' | '))
      await page.screenshot({ path: tmpShot(`remote-${tag}-file-menu.png`) })
      await page.keyboard.press('Escape')
      await waitFor(menuOpen, (o) => !o, '文件右键菜单关闭')

      // —— 检查点 2：「新建」下拉里的「上传文件」「上传文件夹」——
      // 下拉里只剩「文件夹」不会变空，下拉本体应保留；万一实现整体隐藏了，也断言它不存在
      const trigger = await page.$('button[title="新建"]')
      if (!trigger) {
        hit(T(hidden ? 'R2 远程：「新建」下拉整体隐藏' : 'L2 本机：「新建」下拉还在'), hidden, '找不到按钮「新建」')
      } else {
        await trigger.click()
        await waitFor(dropdownTexts, (t) => hasExact(t, '文件夹'), '「新建」下拉打开')
        const newMenu = await dropdownTexts()
        hit(T('「新建」下拉的「文件夹」保留'), hasExact(newMenu, '文件夹'), newMenu.join(' | '))
        hit(
          T(
            hidden
              ? 'R2 远程：「新建」下拉没有「上传文件」「上传文件夹」'
              : 'L2 本机：「新建」下拉有「上传文件」「上传文件夹」'
          ),
          hidden
            ? !hasExact(newMenu, '上传文件') && !hasExact(newMenu, '上传文件夹')
            : hasExact(newMenu, '上传文件') && hasExact(newMenu, '上传文件夹'),
          newMenu.join(' | ')
        )
        await page.screenshot({ path: tmpShot(`remote-${tag}-new-menu.png`) })
        // 点空白处收起下拉（Dropdown 靠 onClickOutside 关闭）
        await page.mouse.click(700, 600)
        await waitFor(dropdownTexts, (t) => t.length === 0, '「新建」下拉收起')
      }

      // —— 检查点 3：图片页右键菜单的「下载到…」——
      await sideButton('图片')
      await page.waitForFunction(() => document.querySelectorAll('.gallery-month .gallery-cell').length > 0, {
        timeout: 20000,
      })
      await page.click('.gallery-month .gallery-cell', { button: 'right' })
      await waitFor(menuTexts, (t) => hasExact(t, '下载'), '图片页右键菜单打开')
      const galleryMenu = await menuTexts()
      hit(
        T(hidden ? 'R3 远程：图片页右键菜单没有「下载到…」' : 'L3 本机：图片页右键菜单有「下载到…」'),
        hidden ? !hasExact(galleryMenu, '下载到…') : hasExact(galleryMenu, '下载到…'),
        galleryMenu.join(' | ')
      )
      hit(T('图片页右键菜单的「下载」（流式下发）保留'), hasExact(galleryMenu, '下载'), galleryMenu.join(' | '))
      await page.screenshot({ path: tmpShot(`remote-${tag}-gallery-menu.png`) })
      await page.keyboard.press('Escape')
      await waitFor(menuOpen, (o) => !o, '图片页右键菜单关闭')

      // —— 检查点 4：同步任务编辑器的「选择」按钮（路径输入框保留）——
      await sideButton('同步')
      await page.waitForFunction(
        () =>
          [...document.querySelectorAll('button')].some(
            (b) => b.textContent.replace(/\s+/g, ' ').trim() === '新建同步任务'
          ),
        { timeout: 20000 }
      )
      await page.evaluate(() => {
        const btn = [...document.querySelectorAll('button')].find(
          (b) => b.textContent.replace(/\s+/g, ' ').trim() === '新建同步任务'
        )
        btn.click()
      })
      await page.waitForFunction(
        () => [...document.querySelectorAll('h2')].some((h) => h.textContent.trim() === '新建同步任务'),
        { timeout: 20000 }
      )
      const editor = await page.evaluate(() => {
        const rowOf = (el) =>
          [...el.parentElement.querySelectorAll('button')].map((b) => b.textContent.replace(/\s+/g, ' ').trim())
        const local = [...document.querySelectorAll('input')].find((i) => i.placeholder === 'D:\\data')
        const cloud = [...document.querySelectorAll('input')].find((i) => i.placeholder === '/备份')
        return {
          localInput: !!local,
          localButtons: local ? rowOf(local) : null,
          cloudInput: !!cloud,
          cloudButtons: cloud ? rowOf(cloud) : null,
        }
      })
      hit(T('同步编辑器：本地文件夹路径输入框保留（可手输）'), editor.localInput, JSON.stringify(editor))
      hit(
        T('同步编辑器：云端文件夹「浏览」按钮保留（云端选择器不是本机能力）'),
        editor.cloudInput && editor.cloudButtons?.includes('浏览'),
        JSON.stringify(editor.cloudButtons)
      )
      hit(
        T(hidden ? 'R4 远程：没有「选择」本机文件夹的按钮' : 'L4 本机：「选择」本机文件夹的按钮在'),
        editor.localButtons != null &&
          (hidden ? editor.localButtons.every((t) => t !== '选择') : editor.localButtons.includes('选择')),
        JSON.stringify(editor.localButtons)
      )
      await page.screenshot({ path: tmpShot(`remote-${tag}-sync-editor.png`) })

      hit(T('页面没有控制台报错'), consoleErrors.length === 0, consoleErrors.join(' | '))
    } catch (e) {
      hit(T('脚本执行中断'), false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot(`remote-${tag}-error.png`) }).catch(() => {})
    }
  })
}

// 入口：远程侧（必须设置 CIRRUS_VERIFY_REMOTE_BASE 才跑）+ 本机侧（回归保护）。
// 未设置远程地址时整节跳过，返回零计数——主脚本照常接线、不需要条件判断。
export async function remoteSection({ browser, check, errors }) {
  if (!REMOTE_BASE) {
    console.log('—— 回归：远程会话隐藏本机入口 —— 跳过（未设置 CIRRUS_VERIFY_REMOTE_BASE）')
    return { total: 0, failed: 0 }
  }
  console.log('—— 回归：远程会话隐藏本机入口 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await entriesScenario(browser, hit, errors, '远程', REMOTE_BASE, 'hidden')
  await entriesScenario(browser, hit, errors, '本机', BASE, 'shown')
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 账号会话回归：受限账号的界面形态 ----------
// 针对「账号登录」的远程形态（mock 侧 CIRRUS_MOCK_SESSION=account，默认权限
// web,web-upload、根文件夹 /相册）断言：
// - 侧栏没有「同步」「设置」「回收站」（账号没有 web-delete，回收站进不去）；
// - 侧栏固定项只显示根文件夹之内的；
// - 命令栏没有删除类入口（剪切 / 复制 / 粘贴 / 重命名 / 删除都要 web-delete），「新建」在
//   （新建文件夹归 web-upload）；右键菜单同理；「上传文件」不出现（账号会话是远程形态，
//   依赖本机选择器的上传一律隐藏），浏览器直传的「下载」与「粘贴上传」保留；
// - 上传已存在的名字被拒：没有 web-delete 的账号只能上传目标位置不存在的名字，
//   mock 对同名上传回 403 forbidden，界面要弹出提示；
// - 面包屑首段是根文件夹名「相册」而不是「根目录」，横幅「上级目录」在根处禁用；
// - 后端拒绝可观测：fetch /api/files/list?path=/ → 403 out_of_scope，path=/相册 → 200。
async function accountScenario(browser, hit, errors) {
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    const consoleErrors = wireErrors(page, '账号会话', errors, { ignore4xx: true })
    // 预置两个固定项：根文件夹内的 /相册 应显示，根外的 /手机图片 不应显示
    await page.evaluateOnNewDocument(() => {
      localStorage.setItem('cirrus.pins', JSON.stringify(['/手机图片', '/相册']))
      localStorage.removeItem('cirrus.session_tabs')
    })

    // 右键菜单渲染在 [data-menu-panel] 浮层里
    const menuTexts = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('[data-menu-panel] .menu-item')].map((el) =>
          el.textContent.replace(/\s+/g, ' ').trim()
        )
      )
    const menuOpen = () => page.evaluate(() => document.querySelectorAll('[data-menu-panel]').length > 0)

    try {
      await page.goto(`${ACCOUNT_BASE}/`, { waitUntil: 'networkidle2', timeout: 90000 })
      await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, {
        timeout: 30000,
      })

      // —— 侧栏与固定项 ——
      const side = await page.evaluate(() => ({
        sync: !!document.querySelector('aside nav button[title="同步"]'),
        settings: !!document.querySelector('aside nav button[title="设置"]'),
        recycle: !!document.querySelector('aside nav button[title="回收站"]'),
        pinOutside: !!document.querySelector('aside button.nav-item[title="/手机图片"]'),
        pinRoot: !!document.querySelector('aside button.nav-item[title="/相册"]'),
      }))
      hit(
        'A1 账号会话：侧栏没有「同步」「设置」「回收站」',
        !side.sync && !side.settings && !side.recycle,
        JSON.stringify(side)
      )
      hit(
        'A2 账号会话：固定项只显示根文件夹之内的（/相册 在、/手机图片 不在）',
        side.pinRoot && !side.pinOutside,
        JSON.stringify(side)
      )

      // —— 命令栏：没有删除类入口（要 web-delete），有「新建」（新建文件夹归 web-upload）——
      const cmd = await page.evaluate(() => {
        const btn = (t) => !!document.querySelector(`button[title="${t}"]`)
        return {
          新建: btn('新建'),
          剪切: btn('剪切'),
          复制: btn('复制'),
          粘贴: btn('粘贴'),
          重命名: btn('重命名'),
          删除: btn('删除'),
        }
      })
      hit(
        'A3 账号会话：命令栏没有「剪切」「复制」「粘贴」「重命名」「删除」，有「新建」',
        !cmd.剪切 && !cmd.复制 && !cmd.粘贴 && !cmd.重命名 && !cmd.删除 && cmd.新建,
        JSON.stringify(cmd)
      )

      // —— 横幅：上级目录在根处禁用 ——
      const upDisabled = await page.evaluate(
        () => document.querySelector('[data-header-row] button[title="上级目录"]')?.disabled ?? null
      )
      hit('A4 账号会话：根处「上级目录」禁用', upDisabled === true, String(upDisabled))

      // —— 面包屑首段是根文件夹名「相册」而不是「根目录」——
      // 地址栏的按钮 = 第 2 行（data-header-row）里排除导航按钮（固定的四个 title）后的全部按钮
      const crumbs = await page.evaluate(() => {
        const nav = ['后退', '前进', '上级目录', '刷新']
        return [...document.querySelectorAll('[data-header-row] button')]
          .map((b) => b.textContent.replace(/\s+/g, ' ').trim())
          .filter((t) => t && !nav.includes(t))
      })
      hit(
        'A5 账号会话：面包屑首段是根文件夹名「相册」而不是「根目录」',
        crumbs[0] === '相册' && !crumbs.includes('根目录'),
        JSON.stringify(crumbs)
      )
      await page.screenshot({ path: tmpShot('account-session-files.png') })

      // —— 右键菜单：删除类入口没有，浏览器上传入口保留 ——
      await page.click('[data-file-item="账号样本.txt"]', { button: 'right' })
      await waitFor(menuOpen, (o) => o, '右键菜单打开')
      const fileMenu = await menuTexts()
      hit(
        'A6 账号会话：右键菜单没有「重命名」「删除」「剪切」「复制」',
        !hasExact(fileMenu, '重命名') &&
          !hasExact(fileMenu, '删除') &&
          !hasExact(fileMenu, '剪切') &&
          !hasExact(fileMenu, '复制'),
        fileMenu.join(' | ')
      )
      hit(
        'A7 账号会话：右键菜单没有「上传文件」（账号会话即远程形态，本机选择器上传隐藏），「下载」保留',
        !hasExact(fileMenu, '上传文件') && hasExact(fileMenu, '下载'),
        fileMenu.join(' | ')
      )
      await page.screenshot({ path: tmpShot('account-session-menu.png') })
      await page.keyboard.press('Escape')
      await waitFor(menuOpen, (o) => !o, '右键菜单关闭')

      // —— 空白处右键：没有「粘贴」（内部剪贴板），有「粘贴上传」（浏览器上传）与「新建」 ——
      await page.mouse.click(400, 600, { button: 'right' })
      await waitFor(menuOpen, (o) => o, '空白右键菜单打开')
      const blankMenu = await menuTexts()
      hit(
        'A6b 账号会话：空白右键菜单没有「粘贴」，有「粘贴上传」与「新建」',
        !hasExact(blankMenu, '粘贴') && hasExact(blankMenu, '粘贴上传') && hasExact(blankMenu, '新建'),
        blankMenu.join(' | ')
      )
      await page.keyboard.press('Escape')
      await waitFor(menuOpen, (o) => !o, '空白右键菜单关闭')

      // —— 后端拒绝可观测（页面内 fetch，经 vite 代理打到 mock）——
      const scope = await page.evaluate(async () => {
        const out = {}
        const r1 = await fetch('/api/files/list?path=/')
        out.outside = { status: r1.status, code: (await r1.json().catch(() => ({})))?.code ?? null }
        const r2 = await fetch(`/api/files/list?path=${encodeURIComponent('/相册')}`)
        out.inside = { status: r2.status }
        return out
      })
      hit(
        'A8 账号会话：fetch /api/files/list?path=/ → 403 且 code=out_of_scope',
        scope.outside.status === 403 && scope.outside.code === 'out_of_scope',
        JSON.stringify(scope.outside)
      )
      hit(
        'A9 账号会话：fetch /api/files/list?path=/相册 → 200',
        scope.inside.status === 200,
        JSON.stringify(scope.inside)
      )

      // —— 上传已存在的名字：没有 web-delete 的账号只能上传目标位置不存在的名字 ——
      // 往窗格内容区投递一个合成 drop 事件（文件名与目录里已有的「账号样本.txt」同名、大小不同）。
      // 两步上传下这道闸在登记接口（POST /api/upload/begin）就判：403 forbidden，前端撤掉本地行、
      // 弹出后端原话（与 api/upload.rs::begin 同一句；老流程整批发数据时才是「目标目录已有同名条目」）
      await page.evaluate(() => {
        const zone = document.querySelector('[data-pane-root]')?.firstElementChild
        if (!zone) throw new Error('找不到拖放目标（窗格内容区）')
        const dt = new DataTransfer()
        dt.items.add(new File(['hello'], '账号样本.txt', { type: 'text/plain' }))
        zone.dispatchEvent(new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true }))
      })
      let deniedToast = false
      try {
        await page.waitForFunction(() => document.body.innerText.includes('云端已有同名条目'), { timeout: 8000 })
        deniedToast = true
      } catch {
        deniedToast = false
      }
      hit('A10 账号会话：上传已存在的名字被 403 拒绝并弹出提示', deniedToast, deniedToast ? '' : '没有看到 403 的提示')
      // 登记被拒：本地行撤掉，不留一条永远「进行中」的行
      const localRows = await page.evaluate(() => {
        const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
        return pinia._s.get('transfer').tasks.filter((t) => t.id.startsWith('local-')).length
      })
      hit('A11 账号会话：登记被拒后传输列表没有残留的本地行', localRows === 0, `${localRows} 行`)

      hit('页面没有非 4xx 的控制台报错', consoleErrors.length === 0, consoleErrors.join(' | '))
    } catch (e) {
      hit('账号会话：脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('account-session-error.png') }).catch(() => {})
    }
  })
}

// ---------- 账号删除会话回归：有 web-delete 但根文件夹不是 / ----------
// 回收站条目没有路径、没法按根过滤，回收站接口对限定根的账号一律拒绝——
// 这类账号即便有删除权限，「回收站」入口也不能出现（免得点开是报错）；
// 删除类入口（命令栏的剪切 / 复制 / 粘贴 / 重命名 / 删除）与上传类入口照常在。
async function deleteScopedScenario(browser, hit, errors) {
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    const consoleErrors = wireErrors(page, '账号删除会话', errors, { ignore4xx: true })
    await page.evaluateOnNewDocument(() => {
      localStorage.removeItem('cirrus.session_tabs')
    })
    try {
      await page.goto(`${ACCOUNT_DELETE_BASE}/`, { waitUntil: 'networkidle2', timeout: 90000 })
      await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, {
        timeout: 30000,
      })

      const recycle = await page.evaluate(() => !!document.querySelector('aside nav button[title="回收站"]'))
      hit('D1 账号删除会话：侧栏没有「回收站」（根不是 /，回收站接口一律拒绝）', !recycle, String(recycle))

      const cmd = await page.evaluate(() => {
        const btn = (t) => !!document.querySelector(`button[title="${t}"]`)
        return { 新建: btn('新建'), 剪切: btn('剪切'), 复制: btn('复制'), 重命名: btn('重命名'), 删除: btn('删除') }
      })
      hit(
        'D2 账号删除会话：命令栏有「新建」与删除类入口（剪切 / 复制 / 重命名 / 删除）',
        cmd.新建 && cmd.剪切 && cmd.复制 && cmd.重命名 && cmd.删除,
        JSON.stringify(cmd)
      )

      const scope = await page.evaluate(async () => {
        const r = await fetch('/api/recycle')
        return { status: r.status, code: (await r.json().catch(() => ({})))?.code ?? null }
      })
      hit(
        'D3 账号删除会话：fetch /api/recycle → 403 forbidden（限定根的账号与权限无关）',
        scope.status === 403 && scope.code === 'forbidden',
        JSON.stringify(scope)
      )

      hit('页面没有非 4xx 的控制台报错', consoleErrors.length === 0, consoleErrors.join(' | '))
    } catch (e) {
      hit('账号删除会话：脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('account-delete-error.png') }).catch(() => {})
    }
  })
}

// 入口：只设了 CIRRUS_VERIFY_ACCOUNT_BASE 才跑，否则跳过、零计数——主脚本照常接线。
export async function accountSessionSection({ browser, check, errors }) {
  if (!ACCOUNT_BASE) {
    console.log('—— 回归：账号会话受限形态 —— 跳过（未设置 CIRRUS_VERIFY_ACCOUNT_BASE）')
    return { total: 0, failed: 0 }
  }
  console.log('—— 回归：账号会话受限形态 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await accountScenario(browser, hit, errors)
  if (ACCOUNT_DELETE_BASE) {
    console.log('—— 回归：账号删除会话形态 ——')
    await deleteScopedScenario(browser, hit, errors)
  } else {
    console.log('—— 回归：账号删除会话形态 —— 跳过（未设置 CIRRUS_VERIFY_ACCOUNT_DELETE_BASE）')
  }
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}
