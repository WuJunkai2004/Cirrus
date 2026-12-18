// 无头浏览器验证：需要 mock server (13901) + vite dev (5173) 已启动。
// 用法：node scripts/verify.mjs
// 前端地址可用 CIRRUS_VERIFY_BASE 覆盖（默认 http://127.0.0.1:5173 不变）。
import puppeteer from 'puppeteer-core'
import { existsSync } from 'node:fs'
import { resolve, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { runRegressionChecks } from './verify-regressions.mjs'

const BASE = (process.env.CIRRUS_VERIFY_BASE ?? 'http://127.0.0.1:5173').replace(/\/+$/, '')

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

// 1. 首页
await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 30000 })
await page.waitForSelector('#app *', { timeout: 10000 })
await new Promise((r) => setTimeout(r, 800))
results.title = await page.title()
results.heroVisible = await page.evaluate(() => document.body.innerText.includes('Cirrus'))
await page.screenshot({ path: shot('home') })

// 2. 个人云（文件列表）
await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('个人云'))
  btn?.click()
})
await page.waitForSelector('[data-file-item]', { timeout: 10000 })
await new Promise((r) => setTimeout(r, 600))
results.fileItems = await page.evaluate(() => document.querySelectorAll('[data-file-item]').length)
await page.screenshot({ path: shot('files') })

// 3. 进入子目录（双击「文档」，非空目录）
await page.evaluate(() => {
  const el = document.querySelector('[data-file-item="文档"]')
  el?.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
})
await new Promise((r) => setTimeout(r, 800))
results.subdirItems = await page.evaluate(() => document.querySelectorAll('[data-file-item]').length)

// 4. 右键菜单
await page.evaluate(() => {
  const el = document.querySelector('[data-file-item]')
  el?.dispatchEvent(
    new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 300, clientY: 300 }),
  )
})
await new Promise((r) => setTimeout(r, 400))
results.contextMenuItems = await page.evaluate(() =>
  [...document.querySelectorAll('.menu-item')].map((el) => el.textContent?.trim()).filter(Boolean),
)
await page.screenshot({ path: shot('context-menu') })
await page.keyboard.press('Escape')

// 5. 分屏
await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button')].find((b) => b.title === '拆分窗格')
  btn?.click()
})
await new Promise((r) => setTimeout(r, 300))
await page.evaluate(() => {
  const item = [...document.querySelectorAll('.menu-item')].find((el) => el.textContent?.includes('向右拆分'))
  item?.click()
})
await new Promise((r) => setTimeout(r, 900))
results.panes = await page.evaluate(() => document.querySelectorAll('[data-file-item]').length)
await page.screenshot({ path: shot('split') })

// 5.5 文本预览模态（双击 .txt）
await page.evaluate(() => {
  const el = document.querySelector('[data-file-item="工作计划.txt"]')
  el?.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
})
await new Promise((r) => setTimeout(r, 900))
results.previewText = await page.evaluate(() =>
  document.body.innerText.includes('Cirrus mock 预览内容'),
)
await page.screenshot({ path: shot('preview') })
await page.keyboard.press('Escape')
await new Promise((r) => setTimeout(r, 500))

// 6. 新建标签页
await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button')].find((b) => b.title === '新建标签页 (Ctrl+T)')
  btn?.click()
})
await new Promise((r) => setTimeout(r, 400))
results.tabCount = await page.evaluate(() => document.querySelectorAll('.tab-pill').length)

// 7. 传输页 + dock 展开（SSE 驱动的任务列表）
await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button.nav-item')].find((b) =>
    b.textContent?.includes('传输'),
  )
  btn?.click()
})
await new Promise((r) => setTimeout(r, 500))
await page.evaluate(() => {
  const btn = document.querySelector('button.rounded-full')
  btn?.click()
})
await new Promise((r) => setTimeout(r, 500))
results.dockVisible = await page.evaluate(() => document.body.innerText.includes('传输任务'))
await page.screenshot({ path: shot('dock') })

// 8. 同步页 / 设置页渲染
await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('同步'))
  btn?.click()
})
await new Promise((r) => setTimeout(r, 400))
// 同步页的标题现在是「同步任务」（旧探针文本「同步配置」已随 UI 改版失效）
results.syncVisible = await page.evaluate(() => document.body.innerText.includes('同步任务'))
await page.evaluate(() => {
  const btn = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('设置'))
  btn?.click()
})
await new Promise((r) => setTimeout(r, 400))
results.settingsVisible = await page.evaluate(() => document.body.innerText.includes('玻璃模糊强度'))
await page.screenshot({ path: shot('settings') })

// 9–17. 回归九节：「选择云端文件夹」对话框 + 侧栏「已固定」项高亮 + 传输进度显示 +
// 叠放弹窗的 Esc + 上传后自动刷新 + 图片页与回收站页 + WebDAV 子用户管理 + 远程访问设置 +
// 远程会话隐藏本机入口（未设 CIRRUS_VERIFY_REMOTE_BASE 时该节跳过、零计数）
// （实现在 verify-regressions.mjs / verify-regressions-remote.mjs）。各节跑在独立的隐身上下文里：
// 预置的 localStorage 与请求拦截都随上下文一起销毁，不影响上面各节、也不会漏到下一遍运行。
const regression = await runRegressionChecks({ browser, check, errors })
results.pickerChecks = regression.picker
results.pinsChecks = regression.pins
results.transferChecks = regression.transfers
results.escStackChecks = regression.escStack
results.uploadChecks = regression.upload
results.viewsChecks = regression.views
results.webdavUserChecks = regression.webdavUsers
results.remoteChecks = regression.remote
results.remoteEntryChecks = regression.remoteEntries

await browser.close()

results.consoleErrors = errors
console.log(JSON.stringify(results, null, 2))

const failed =
  errors.length > 0 ||
  !results.heroVisible ||
  !results.fileItems ||
  !results.subdirItems ||
  !results.contextMenuItems?.length ||
  !results.panes ||
  !results.previewText ||
  !results.dockVisible ||
  !results.syncVisible ||
  !results.settingsVisible ||
  results.pickerChecks.failed > 0 ||
  results.pinsChecks.failed > 0 ||
  results.transferChecks.failed > 0 ||
  results.escStackChecks.failed > 0 ||
  results.uploadChecks.failed > 0 ||
  results.viewsChecks.failed > 0 ||
  results.webdavUserChecks.failed > 0 ||
  results.remoteChecks.failed > 0 ||
  results.remoteEntryChecks.failed > 0
process.exit(failed ? 1 : 0)
