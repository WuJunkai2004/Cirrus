// 无头浏览器验证：需要 mock server (13901) + vite dev (5173) 已启动。
// 用法：node scripts/verify.mjs
// 前端地址可用 CIRRUS_VERIFY_BASE 覆盖（默认 http://127.0.0.1:5173 不变）。
// 开头会对每个设置了的地址重置 mock 的契约自检报告（POST /api/__contract/reset），
// 收尾做 SSE 健康检查并断言报告零违规（见文件尾）。
import puppeteer from 'puppeteer-core'
import { existsSync } from 'node:fs'
import { resolve, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { runRegressionChecks } from './verify-regressions.mjs'

const BASE = (process.env.CIRRUS_VERIFY_BASE ?? 'http://127.0.0.1:5173').replace(/\/+$/, '')

// 参与契约收尾检查的前端地址：BASE 恒在；其余没设就跳过（对应回归节不跑，mock 实例也不存在）
const CONTRACT_BASES = [
  BASE,
  process.env.CIRRUS_VERIFY_REMOTE_BASE,
  process.env.CIRRUS_VERIFY_ACCOUNT_BASE,
  process.env.CIRRUS_VERIFY_ACCOUNT_DELETE_BASE,
]
  .filter(Boolean)
  .map((b) => b.replace(/\/+$/, ''))

const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
]

const executablePath = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))
if (!executablePath) {
  console.error('未找到 Chrome/Edge，请设置 CHROME_PATH 环境变量')
  process.exit(2)
}

const here = dirname(fileURLToPath(import.meta.url))
const shot = (name) => resolve(here, `../verify-${name}.png`)

const errors = []
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const browser = await puppeteer.launch({
  executablePath,
  headless: true,
  args: ['--no-sandbox', '--disable-gpu'],
})
const page = await browser.newPage()
await page.setViewport({ width: 1440, height: 900 })
page.on('console', (msg) => {
  if (msg.type() === 'error') errors.push(`[console.error] ${msg.text()}`)
})
page.on('pageerror', (err) => errors.push(`[pageerror] ${err.message}`))

const results = {}

// 逐项检查的输出方式（末尾两节回归用）：PASS/FAIL 行即时打印；
// 通过 / 失败计数由 verify-picker-pins.mjs 返回，写进 results 并计入退出码
const check = (name, ok, detail = '') =>
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${!ok && detail ? '  — ' + detail : ''}`)

// mock 对自己的响应按契约自检（违规记录在它的报告里）：每次运行从干净的报告开始。
// 地址是前端 dev 的，/api 经 vite 代理转到 mock，报告端点同样走得通。
for (const base of CONTRACT_BASES) {
  try {
    const r = await fetch(base + '/api/__contract/reset', { method: 'POST' })
    if (!r.ok) console.error(`[contract] 重置契约报告失败（${base}）：HTTP ${r.status}（mock 没有报告端点？）`)
  } catch (e) {
    console.error(`[contract] 重置契约报告失败（${base}）：${e?.message ?? e}`)
  }
}

// 1. 首页
await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 30000 })
await page.waitForSelector('#app *', { timeout: 10000 })
await new Promise((r) => setTimeout(r, 800))
results.title = await page.title()
// Explorer 式外壳：页面渲染 = 侧栏导航与标签条都在（旧探针找的「Cirrus」字样已不在界面上）
results.heroVisible = await page.evaluate(
  () => !!document.querySelector('aside nav button') && document.querySelectorAll('.tab-pill').length > 0
)
await page.screenshot({ path: shot('home') })

// 2. 个人云（文件列表）。入口按钮找不到时该项判失败——探针靠界面结构定位，
// 改版后「不报错」不等于「在断言」，找不到控件就跳过一律记 FAIL
results.navFiles = await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('个人云'))
  if (!btn) return false
  btn.click()
  return true
})
await page.waitForSelector('[data-file-item]', { timeout: 10000 })
await new Promise((r) => setTimeout(r, 600))
results.fileItems = await page.evaluate(() => document.querySelectorAll('[data-file-item]').length)
await page.screenshot({ path: shot('files') })

// 3. 进入子目录（双击「文档」，非空目录）
results.openDocs = await page.evaluate(() => {
  const el = document.querySelector('[data-file-item="文档"]')
  if (!el) return false
  el.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
  return true
})
await new Promise((r) => setTimeout(r, 800))
results.subdirItems = await page.evaluate(() => document.querySelectorAll('[data-file-item]').length)

// 4. 右键菜单
results.ctxOpened = await page.evaluate(() => {
  const el = document.querySelector('[data-file-item]')
  if (!el) return false
  el.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 300, clientY: 300 }))
  return true
})
await new Promise((r) => setTimeout(r, 400))
results.contextMenuItems = await page.evaluate(() =>
  [...document.querySelectorAll('.menu-item')].map((el) => el.textContent?.trim()).filter(Boolean)
)
await page.screenshot({ path: shot('context-menu') })
await page.keyboard.press('Escape')

// 5. 分屏（命令栏「向右拆分」，聚焦切到新窗格）
results.splitClicked = await page.evaluate(() => {
  const btn = document.querySelector('button[title="向右拆分"]')
  if (!btn) return false
  btn.click()
  return true
})
await new Promise((r) => setTimeout(r, 900))
results.paneRoots = await page.evaluate(() => document.querySelectorAll('[data-pane-root]').length)
results.panes = await page.evaluate(() => document.querySelectorAll('[data-file-item]').length)
await page.screenshot({ path: shot('split') })

// 横幅地址行 / 聚焦标记跟随聚焦窗格：新（右）窗格进入子目录 → 面包屑跟着走、标记在右窗格
const crumbsOf = () =>
  page.evaluate(() => {
    // 地址栏 = 含「根目录」按钮的那个 .no-scrollbar 容器（标签条也用了这个类）
    const bar = [...document.querySelectorAll('.no-scrollbar')].find((el) =>
      [...el.querySelectorAll('button')].some((b) => b.textContent.trim() === '根目录')
    )
    return bar
      ? [...bar.querySelectorAll('button')]
          .map((b) => b.textContent.trim())
          .filter(Boolean)
          .join('>')
      : ''
  })
results.navReport = await page.evaluate(() => {
  // 双击右（第二个）窗格里的「项目报告」：聚焦不换、只导航
  const rows = document.querySelectorAll('[data-file-item="项目报告"]')
  const el = rows[rows.length - 1]
  if (!el) return false
  el.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
  return true
})
await new Promise((r) => setTimeout(r, 900))
results.crumbFollowsFocused = (await crumbsOf()) === '根目录>文档>项目报告'
results.focusMarkRight = await page.evaluate(() => {
  const roots = document.querySelectorAll('[data-pane-root]')
  return (
    roots.length === 2 && !roots[0].classList.contains('pane-focused') && roots[1].classList.contains('pane-focused')
  )
})
results.leftPaneDown = await page.evaluate(() => {
  // 点左窗格（mousedown 即聚焦）：标记与横幅地址栏都切回左窗格
  const el = document.querySelector('[data-pane-root]')
  if (!el) return false
  el.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
  return true
})
await new Promise((r) => setTimeout(r, 300))
results.focusMarkLeft = await page.evaluate(() => {
  const roots = document.querySelectorAll('[data-pane-root]')
  return (
    roots.length === 2 && roots[0].classList.contains('pane-focused') && !roots[1].classList.contains('pane-focused')
  )
})
results.crumbBackLeft = (await crumbsOf()) === '根目录>文档'

// 5.5 文本预览模态（双击左窗格的 .txt；两窗格同在 /文档，querySelector 先命中左窗格）
results.openPreview = await page.evaluate(() => {
  const el = document.querySelector('[data-file-item="工作计划.txt"]')
  if (!el) return false
  el.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
  return true
})
await new Promise((r) => setTimeout(r, 900))
results.previewText = await page.evaluate(() => document.body.innerText.includes('Cirrus mock 预览内容'))
await page.screenshot({ path: shot('preview') })
await page.keyboard.press('Escape')
await new Promise((r) => setTimeout(r, 500))

// 6. 新建标签页
results.newTabClicked = await page.evaluate(() => {
  const btn = document.querySelector('button[title="新建标签页"]')
  if (!btn) return false
  btn.click()
  return true
})
await new Promise((r) => setTimeout(r, 400))
results.tabCount = await page.evaluate(() => document.querySelectorAll('.tab-pill').length)

// 6.1 横幅跟随标签页：切换标签页时 FileView 不重新挂载、只换 props（组件树形状相同，Vue 复用
// 实例），横幅的地址行 / 命令栏靠 FileView 按窗格 id 重新登记才跟得过去——新建标签页、切回旧标签页
// 之后横幅都必须还是三行，地址栏是各自标签页聚焦窗格的路径（第 5 步末聚焦在第一个标签页的左窗格 /文档）
const bannerRowsOf = () =>
  page.evaluate(() => document.querySelector('.tab-pill')?.closest('header')?.parentElement?.children.length ?? 0)
await new Promise((r) => setTimeout(r, 300))
results.bannerRowsNewTab = (await bannerRowsOf()) === 3 && (await crumbsOf()) === '根目录'
await page.keyboard.down('Control')
await page.keyboard.press('1')
await page.keyboard.up('Control')
await new Promise((r) => setTimeout(r, 700))
results.bannerRowsBackTab = (await bannerRowsOf()) === 3 && (await crumbsOf()) === '根目录>文档'
await page.keyboard.down('Control')
await page.keyboard.press('2')
await page.keyboard.up('Control')
await new Promise((r) => setTimeout(r, 400))

// 7. 传输页 + dock 展开（SSE 驱动的任务列表）
results.navTransfer = await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button.nav-item')].find((b) => b.textContent?.includes('传输'))
  if (!btn) return false
  btn.click()
  return true
})
await new Promise((r) => setTimeout(r, 500))
// 右下角胶囊条（button.rounded-full）展开传输坞。「传输任务」四个字在传输页页头也有，
// 不能只靠正文判断坞展开——这里直接断言胶囊上方真的出现了面板
results.dockOpened = await page.evaluate(() => {
  const pill = document.querySelector('button.rounded-full')
  if (!pill) return false
  pill.click()
  return true
})
await new Promise((r) => setTimeout(r, 500))
results.dockVisible = await page.evaluate(() => {
  const pill = document.querySelector('button.rounded-full')
  const panel = pill?.parentElement?.firstElementChild
  return (
    !!panel &&
    panel !== pill &&
    panel.classList.contains('cirrus-glass-strong') &&
    panel.textContent.includes('传输任务')
  )
})
await page.screenshot({ path: shot('dock') })

// 8. 同步页 / 设置页渲染
results.navSync = await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('同步'))
  if (!btn) return false
  btn.click()
  return true
})
await new Promise((r) => setTimeout(r, 400))
// 同步页的标题现在是「同步任务」（旧探针文本「同步配置」已随 UI 改版失效）
results.syncVisible = await page.evaluate(() => document.body.innerText.includes('同步任务'))
results.navSettings = await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('设置'))
  if (!btn) return false
  btn.click()
  return true
})
await new Promise((r) => setTimeout(r, 400))
// 稳的判据：外观面板锚点在 + 正文有「透明度」（旧文案「玻璃模糊强度」已改成「模糊」，
// 「模糊」两个字太泛、不能当判据）
results.settingsVisible = await page.evaluate(
  () => !!document.querySelector('[data-settings-group="appearance"]') && document.body.innerText.includes('透明度')
)
await page.screenshot({ path: shot('settings') })

// 8.1 护栏：功能页横幅恒三行、内容卡片上缘与文件页一致（切页面不跳）。
// 侧栏入口是「顶替当前标签页」：先顶替回文件页取基线，再逐个顶替到功能页量一遍，
// 做完顶替回文件页（不把功能页状态留给后面的节）
const cardTopOf = () =>
  page.evaluate(() => document.querySelector('main > div.cirrus-glass')?.getBoundingClientRect().top ?? null)
results.navFilesBack = await page.evaluate(() => {
  const btn = document.querySelector('aside nav button[title="个人云"]')
  if (!btn) return false
  btn.click()
  return true
})
await new Promise((r) => setTimeout(r, 600))
const filesCardTop = await cardTopOf()
results.featureBanner = {}
for (const [key, title] of [
  ['transfer', '传输'],
  ['sync', '同步'],
  ['gallery', '图片'],
  ['settings', '设置'],
]) {
  const navOk = await page.evaluate((t) => {
    const btn = document.querySelector(`aside nav button[title="${t}"]`)
    if (!btn) return false
    btn.click()
    return true
  }, title)
  await new Promise((r) => setTimeout(r, 600))
  const rows = await bannerRowsOf()
  const top = await cardTopOf()
  results.featureBanner[key] = navOk && rows === 3 && top != null && Math.abs(top - filesCardTop) <= 1
}
await page.evaluate(() => {
  document.querySelector('aside nav button[title="个人云"]')?.click()
})
await new Promise((r) => setTimeout(r, 600))
results.featureBannerRestored = (await bannerRowsOf()) === 3 && (await crumbsOf()) === '根目录'

// 8.2 护栏：侧栏右缘拖拽调宽（把手贴右缘 6px；松手落盘 cirrus.sidebarWidth），拖完拖回默认宽
const asideBox = () =>
  page.$eval('aside', (el) => {
    const b = el.getBoundingClientRect()
    return { y: b.y, h: b.height, right: b.right, w: b.width }
  })
results.sidebarInitial = await page.evaluate(() => {
  const aside = document.querySelector('aside')
  const ls = localStorage.getItem('cirrus.sidebarWidth')
  return !!aside && Math.abs(aside.getBoundingClientRect().width - 220) <= 0.5 && (ls === null || ls === '220')
})
const dragEdge = async (dx) => {
  const a = await asideBox()
  const y = a.y + a.h / 2
  await page.mouse.move(a.right - 3, y)
  await page.mouse.down()
  await page.mouse.move(a.right - 3 + dx, y, { steps: 8 })
  await page.mouse.up()
  await new Promise((r) => setTimeout(r, 250))
}
await dragEdge(80) // 220 + 80 → 300
const a1 = await asideBox()
results.sidebarDragWidth = Math.abs(a1.w - 300) <= 0.5
results.sidebarDragPersist = (await page.evaluate(() => localStorage.getItem('cirrus.sidebarWidth'))) === '300'
await dragEdge(-80) // 拖回 220，不把加宽状态留给后面
const a2 = await asideBox()
results.sidebarDragRestored = Math.abs(a2.w - 220) <= 0.5
results.sidebarDragPersistBack = (await page.evaluate(() => localStorage.getItem('cirrus.sidebarWidth'))) === '220'

// 8.3 护栏：导航按钮（后退 / 前进 / 上级 / 刷新）在所有页面同一组、同一位置。
// 功能页上：上级恒禁用；后退回到来之前的文件页（目录原样）；前进再回去；刷新让当前页重新拉数据
const navState = () =>
  page.evaluate(() => {
    const btns = ['后退', '前进', '上级目录', '刷新'].map((t) =>
      document.querySelector(`[data-header-row] button[title="${t}"]`)
    )
    return {
      all: btns.every((b) => !!b),
      state: btns.map((b) => (b ? (b.disabled ? '禁用' : '可用') : '缺失')).join(' '),
      // 第一个按钮的左缘：功能页与文件页必须落在同一位置
      x: btns[0] ? Math.round(btns[0].getBoundingClientRect().x) : null,
    }
  })
const clickNav = (title) =>
  page.evaluate((t) => document.querySelector(`[data-header-row] button[title="${t}"]`)?.click(), title)
const filesNav = await navState()
await page.evaluate(() => document.querySelector('aside nav button[title="图片"]')?.click())
await new Promise((r) => setTimeout(r, 900))
const gNav = await navState()
let galleryHits = 0
const countGallery = (r) => {
  if (r.url().includes('/api/gallery')) galleryHits += 1
}
page.on('request', countGallery)
await clickNav('刷新')
await new Promise((r) => setTimeout(r, 900))
page.off('request', countGallery)
await clickNav('后退')
await new Promise((r) => setTimeout(r, 900))
const backOk = (await bannerRowsOf()) === 3 && (await crumbsOf()) === '根目录'
await clickNav('前进')
await new Promise((r) => setTimeout(r, 900))
const fwdOk = await page.evaluate(() => !!document.querySelector('[data-view-command-slot] .gallery-seg-item'))
results.navButtons = {
  group: filesNav.all && gNav.all && gNav.state === '可用 禁用 禁用 可用' && gNav.x !== null && gNav.x === filesNav.x,
  refresh: galleryHits >= 1,
  back: backOk,
  forward: fwdOk,
}
await page.evaluate(() => {
  document.querySelector('aside nav button[title="个人云"]')?.click()
})
await new Promise((r) => setTimeout(r, 600))

// 9–19. 回归十二节：「选择云端文件夹」对话框 + 侧栏固定项高亮 + 传输进度显示 +
// 叠放弹窗的 Esc + 上传后自动刷新 + 排序菜单（两级 + 类型）+ 图片页与回收站页 +
// 账号管理 + 远程访问设置 + 远程会话隐藏本机入口 + 账号会话受限形态 + 同步任务运行历史
// （未设 CIRRUS_VERIFY_REMOTE_BASE / CIRRUS_VERIFY_ACCOUNT_BASE 时对应节跳过、零计数）
// （实现在 verify-regressions.mjs / verify-regressions-remote.mjs）。各节跑在独立的隐身上下文里：
// 预置的 localStorage 与请求拦截都随上下文一起销毁，不影响上面各节、也不会漏到下一遍运行。
const regression = await runRegressionChecks({ browser, check, errors })
results.pickerChecks = regression.picker
results.pinsChecks = regression.pins
results.transferChecks = regression.transfers
results.escStackChecks = regression.escStack
results.uploadChecks = regression.upload
results.sortChecks = regression.sort
results.viewsChecks = regression.views
results.accountChecks = regression.accounts
results.remoteChecks = regression.remote
results.remoteEntryChecks = regression.remoteEntries
results.accountSessionChecks = regression.accountSessions
results.progressChecks = regression.progress
results.syncHistoryChecks = regression.syncHistory

await browser.close()

results.consoleErrors = errors
console.log(JSON.stringify(results, null, 2))

// —— 收尾：SSE 健康检查 + mock 的契约自检报告（对每个设置了的地址，process.exit 之前）——
// 放在收尾是因为：SSE 健康检查会登记一个真实任务行，别影响前面各节的断言；
// 报告要等全部请求发完才完整。回归节用的是 FakeEventSource 替身，mock 的真实推送
// 坏掉在这里才守得住。
/**
 * 对一个前端地址做 SSE 健康检查：不经浏览器、直接建一条到 /api/events 的真实连接，
 * 再触发一个上传登记任务（目标目录用该会话的根），断言几秒内收到至少一条 data: 行。
 */
async function sseHealth(base) {
  const status = await (await fetch(base + '/api/auth/status')).json()
  const root = status?.session?.root ?? '/'
  const ac = new AbortController()
  const lines = []
  const res = await fetch(base + '/api/events', { signal: ac.signal, headers: { accept: 'text/event-stream' } })
  if (!res.ok || !res.body) throw new Error(`建流失败：HTTP ${res.status}`)
  const pump = (async () => {
    const reader = res.body.getReader()
    const decoder = new TextDecoder()
    let buf = ''
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      buf += decoder.decode(value, { stream: true })
      let i
      while ((i = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, i).trim()
        buf = buf.slice(i + 1)
        if (line.startsWith('data: ')) lines.push(line.slice(6))
      }
    }
  })()
  pump.catch(() => {}) // 收尾 abort 会让泵以错误收场，单独吞掉
  try {
    const begin = await fetch(base + '/api/upload/begin', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ path: root, files: [{ name: 'sse-health.txt', size: 1024 }] }),
    })
    if (!begin.ok) throw new Error(`触发任务失败：POST /api/upload/begin → HTTP ${begin.status}`)
    const deadline = Date.now() + 8000
    while (lines.length === 0 && Date.now() < deadline) await sleep(100)
    return lines.length > 0
  } finally {
    ac.abort()
  }
}

let contractFailures = 0
for (const base of CONTRACT_BASES) {
  // 1) SSE 健康检查（守住 B：mock 的真实推送——回归节守不住它）
  let sseOk = false
  let sseDetail = ''
  try {
    sseOk = await sseHealth(base)
    if (!sseOk) sseDetail = '几秒内没收到任何 data: 行'
  } catch (e) {
    sseDetail = e?.message ?? String(e)
  }
  check(`SSE 真实推送（${base}）`, sseOk, sseDetail)
  if (!sseOk) contractFailures++
  // 2) 契约自检报告：违规必须为 0；校验过的数量与没覆盖到的路由只打印、不计失败
  try {
    const r = await fetch(base + '/api/__contract')
    if (!r.ok) throw new Error(`HTTP ${r.status}`)
    const report = await r.json()
    check(`mock 契约加载（${base}）`, report.schema_ok === true, 'schema_ok = false（契约 / Ajv 加载失败）')
    if (report.schema_ok !== true) contractFailures++
    const violations = report.violations ?? []
    check(`mock 响应符合契约（${base}）`, violations.length === 0, JSON.stringify(violations))
    if (violations.length > 0) contractFailures++
    console.log(
      `契约（${base}）：已校验 ${report.checked_responses} 个响应 / ${report.checked_events} 条事件` +
        (report.uncovered?.length ? `；未覆盖的路由：${report.uncovered.join('、')}` : '；契约路由全覆盖')
    )
  } catch (e) {
    check(`mock 响应符合契约（${base}）`, false, `取报告失败：${e?.message ?? e}`)
    contractFailures++
  }
}

const failed =
  errors.length > 0 ||
  !results.heroVisible ||
  !results.navFiles ||
  !results.fileItems ||
  !results.openDocs ||
  !results.subdirItems ||
  !results.ctxOpened ||
  !results.contextMenuItems?.length ||
  !results.splitClicked ||
  results.paneRoots !== 2 ||
  !results.panes ||
  !results.navReport ||
  !results.previewText ||
  !results.openPreview ||
  !results.crumbFollowsFocused ||
  !results.focusMarkRight ||
  !results.leftPaneDown ||
  !results.focusMarkLeft ||
  !results.crumbBackLeft ||
  !results.newTabClicked ||
  results.tabCount !== 2 ||
  !results.bannerRowsNewTab ||
  !results.bannerRowsBackTab ||
  !results.navTransfer ||
  !results.dockOpened ||
  !results.dockVisible ||
  !results.navSync ||
  !results.syncVisible ||
  !results.navSettings ||
  !results.settingsVisible ||
  !results.navFilesBack ||
  !results.featureBanner?.transfer ||
  !results.featureBanner?.sync ||
  !results.featureBanner?.gallery ||
  !results.featureBanner?.settings ||
  !results.featureBannerRestored ||
  !results.sidebarInitial ||
  !results.sidebarDragWidth ||
  !results.sidebarDragPersist ||
  !results.sidebarDragRestored ||
  !results.sidebarDragPersistBack ||
  !results.navButtons?.group ||
  !results.navButtons?.refresh ||
  !results.navButtons?.back ||
  !results.navButtons?.forward ||
  results.pickerChecks.failed > 0 ||
  results.pinsChecks.failed > 0 ||
  results.transferChecks.failed > 0 ||
  results.escStackChecks.failed > 0 ||
  results.uploadChecks.failed > 0 ||
  results.sortChecks.failed > 0 ||
  results.viewsChecks.failed > 0 ||
  results.accountChecks.failed > 0 ||
  results.remoteChecks.failed > 0 ||
  results.remoteEntryChecks.failed > 0 ||
  results.accountSessionChecks.failed > 0 ||
  results.progressChecks.failed > 0 ||
  results.syncHistoryChecks.failed > 0 ||
  contractFailures > 0
process.exit(failed ? 1 : 0)
