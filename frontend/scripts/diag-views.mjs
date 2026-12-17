// 一次性诊断：真实服务（默认 13900，可用 CIRRUS_API 换）上对「图片」「回收站」两页做**只读**验收，18 项。
// 图片页：卡片几何、悬停、滚动吸顶、分段筛选、预览能打开；回收站页：卡片几何、列头吸顶、点选 / Ctrl+A 的「已选」胶囊。
// 回收站页只做点选与 Ctrl+A——绝不按 Delete、不点「还原」「彻底删除」。不弹任何系统窗口。
// 截图落 <系统临时目录>/cirrus-views-accept（可用 CIRRUS_SHOT_DIR 换），不进仓库。改 GalleryView / RecycleView 后跑一遍。
// 前置：调试服务在 13900 且已登录（debug 构建直接读磁盘上的 dist）。
import { existsSync, mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import puppeteer from 'puppeteer-core'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const OUT = process.env.CIRRUS_SHOT_DIR ?? join(tmpdir(), 'cirrus-views-accept')
mkdirSync(OUT, { recursive: true })
const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
]
if (!CHROME_PATHS.find((p) => existsSync(p)) && !process.env.CHROME_PATH) {
  console.error('未找到 Chrome/Edge，请设置 CHROME_PATH 环境变量')
  process.exit(2)
}
const executablePath = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  — ' + detail : ''}`)
}

const browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })
const errors = []
try {
  const page = await browser.newPage()
  await page.setViewport({ width: 1440, height: 900, deviceScaleFactor: 1 })
  page.on('pageerror', (e) => errors.push('pageerror: ' + e.message))
  page.on('console', (m) => {
    if (m.type() === 'error' && !m.text().includes('ERR_CONNECTION_CLOSED')) errors.push(m.text().slice(0, 160))
  })
  await page.goto(API + '/', { waitUntil: 'networkidle2', timeout: 60000 })
  await page.waitForSelector('[data-pane-root]', { timeout: 30000 })
  const go = (view, theme = 'light') =>
    page.evaluate(
      ({ view, theme }) => {
        const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
        pinia._s.get('ui').go(view)
        document.documentElement.dataset.theme = theme
      },
      { view, theme },
    )
  const rectOf = (sel) =>
    page.evaluate((s) => {
      const el = document.querySelector(s)
      if (!el) return null
      const b = el.getBoundingClientRect()
      return [b.left, b.top, b.right, b.bottom].map((v) => Math.round(v * 10) / 10)
    }, sel)
  /** 页面卡片 = 视图根下的 section.cirrus-glass */
  const cardRect = () => rectOf('main section.cirrus-glass')

  // ---------- 图片页 ----------
  console.log('[图片页]')
  await go('gallery')
  await page.waitForSelector('.gallery-cell img', { timeout: 60000 })
  await sleep(4000)
  const aside = await rectOf('aside')
  const gcard = await cardRect()
  const vh = 900
  const vw = 1440
  check(
    '图片页卡片四周各留 8px',
    gcard[0] === aside[2] + 8 && gcard[2] === vw - 8 && gcard[3] === vh - 8 && gcard[1] === 52,
    JSON.stringify({ aside, card: gcard }),
  )
  const noHScroll = await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)
  check('页面没有横向滚动', noHScroll)
  const cellGap = await page.evaluate(() => {
    const cells = [...document.querySelectorAll('.gallery-cell')]
    if (cells.length < 2) return null
    return Math.round((cells[1].getBoundingClientRect().left - cells[0].getBoundingClientRect().right) * 10) / 10
  })
  check('格子间距 8px', cellGap === 8, `${cellGap}px`)

  // 悬停：描边变主题色 + 图片放大
  const cell = await page.$('.gallery-cell')
  await cell.hover()
  await sleep(500)
  const hover = await page.evaluate(() => {
    const c = document.querySelector('.gallery-cell')
    const after = getComputedStyle(c, '::after')
    const img = c.querySelector('img')
    return { ring: after.boxShadow, transform: img ? getComputedStyle(img).transform : '', shadow: getComputedStyle(c).boxShadow }
  })
  check('悬停：描边变主题色（primary 45%）', /0\.407843 0\.396078 0\.776471 \/ 0\.45/.test(hover.ring), hover.ring.slice(0, 80))
  check('悬停：图片放大', hover.transform !== 'none' && !/matrix\(1, 0, 0, 1,/.test(hover.transform), hover.transform)
  await page.screenshot({ path: join(OUT, 'gallery-hover.png'), clip: { x: 228, y: 52, width: 700, height: 420 } })
  await page.mouse.move(10, 500)

  // 视频角标数量 = 视频数
  const stats = await page.evaluate(() => {
    const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
    const g = pinia._s.get('gallery')
    return { all: g.items.length, video: g.items.filter((i) => i.media === 'video').length, badges: document.querySelectorAll('.gallery-badge').length }
  })
  check('视频格子都有角标', stats.badges === stats.video, `${stats.badges} 个角标 / ${stats.video} 个视频`)

  // 滚动吸顶
  await page.evaluate(() => document.querySelector('main section.cirrus-glass .overflow-y-auto').scrollTo(0, 900))
  await sleep(600)
  const sticky = await page.evaluate(() => {
    const scroller = document.querySelector('main section.cirrus-glass .overflow-y-auto')
    const titles = [...document.querySelectorAll('.gallery-month-title')]
    const top = scroller.getBoundingClientRect().top
    const vis = titles.filter((t) => {
      const b = t.getBoundingClientRect()
      return b.bottom > top && b.top < top + 60
    })
    const t = vis[vis.length - 1]
    return { top: Math.round(t.getBoundingClientRect().top), scrollerTop: Math.round(top), text: t.textContent.replace(/\s+/g, ' ').trim() }
  })
  check('滚动后月份标题吸顶在滚动区顶缘', sticky.top === sticky.scrollerTop, JSON.stringify(sticky))
  await page.screenshot({ path: join(OUT, 'gallery-scrolled.png') })

  // 分段筛选
  const clickSeg = (label) =>
    page.evaluate((l) => {
      const b = [...document.querySelectorAll('.gallery-seg-item')].find((x) => x.textContent.trim() === l)
      b.click()
    }, label)
  const countText = () => page.evaluate(() => document.querySelector('.gallery-header').textContent.replace(/\s+/g, ' ').trim())
  await clickSeg('视频')
  await sleep(400)
  const videoState = await page.evaluate(() => ({
    cells: document.querySelectorAll('.gallery-cell').length,
    badges: document.querySelectorAll('.gallery-badge').length,
    text: document.querySelector('.gallery-header').textContent.replace(/\s+/g, ' ').trim(),
  }))
  check('筛「视频」：只剩视频、数量跟随', videoState.cells === stats.video && videoState.badges === stats.video && videoState.text.includes(`${stats.video} 项`), JSON.stringify(videoState))
  await page.screenshot({ path: join(OUT, 'gallery-filter-video.png') })
  await clickSeg('图片')
  await sleep(400)
  const imageCount = await page.evaluate(() => document.querySelectorAll('.gallery-cell').length)
  check('筛「图片」：数量 = 图片数', imageCount === stats.all - stats.video, `${imageCount} / ${stats.all - stats.video}`)
  await clickSeg('全部')
  await sleep(400)

  // 预览能打开（点第一张），Esc 关闭
  await page.evaluate(() => document.querySelector('main section.cirrus-glass .overflow-y-auto').scrollTo(0, 0))
  await sleep(300)
  await page.click('.gallery-cell')
  await sleep(1200)
  const previewOpen = await page.evaluate(() => document.querySelector('body > div.fixed.inset-0') !== null)
  check('点格子打开预览', previewOpen)
  await page.keyboard.press('Escape')
  await sleep(400)

  // ---------- 回收站页（只点选，不还原、不删除）----------
  console.log('[回收站页]')
  await go('recycle')
  await page.waitForSelector('[data-recycle-row]', { timeout: 30000 })
  await sleep(1200)
  const rcard = await cardRect()
  check(
    '回收站页卡片四周各留 8px',
    rcard[0] === aside[2] + 8 && rcard[2] === vw - 8 && rcard[3] === vh - 8 && rcard[1] === 52,
    JSON.stringify(rcard),
  )
  const cols = await page.evaluate(() => {
    const cellsOf = (el) => [...el.children].map((c) => Math.round(c.getBoundingClientRect().left * 10) / 10)
    const head = document.querySelector('[data-recycle-head] .recycle-grid')
    const row = document.querySelector('[data-recycle-row]')
    return { head: cellsOf(head), row: cellsOf(row) }
  })
  check('列头与行的四列左缘对齐', cols.head.every((v, i) => v === cols.row[i]), JSON.stringify(cols))
  const headGap = await page.evaluate(() => {
    const spans = [...document.querySelectorAll('[data-recycle-head] .recycle-grid span')]
    return Math.round(spans[2].getBoundingClientRect().left - spans[1].getBoundingClientRect().right)
  })
  check('列头「大小」与「删除时间」之间留出间距（≥ 16px）', headGap >= 16, `${headGap}px`)

  // 列头吸顶
  await page.evaluate(() => document.querySelector('main section.cirrus-glass .overflow-y-auto').scrollTo(0, 600))
  await sleep(500)
  const rsticky = await page.evaluate(() => {
    const scroller = document.querySelector('main section.cirrus-glass .overflow-y-auto')
    const head = document.querySelector('[data-recycle-head]')
    return { head: Math.round(head.getBoundingClientRect().top), scroller: Math.round(scroller.getBoundingClientRect().top) }
  })
  check('滚动后列头吸顶在滚动区顶缘', rsticky.head === rsticky.scroller, JSON.stringify(rsticky))
  await page.screenshot({ path: join(OUT, 'recycle-scrolled.png') })
  await page.evaluate(() => document.querySelector('main section.cirrus-glass .overflow-y-auto').scrollTo(0, 0))
  await sleep(300)

  // 点选 / Ctrl+A
  const rowCount = await page.evaluate(() => document.querySelectorAll('[data-recycle-row]').length)
  const headerText = () => page.evaluate(() => document.querySelector('main section.cirrus-glass > header').textContent.replace(/\s+/g, ' ').trim())
  await page.click('[data-recycle-row]')
  await sleep(200)
  const t1 = await headerText()
  const enabled = await page.evaluate(() => [...document.querySelectorAll('main section.cirrus-glass > header button')].filter((b) => /还原|彻底删除/.test(b.textContent)).every((b) => !b.disabled))
  check('点选一行：出现「已选 1 项」、按钮可用', t1.includes('已选 1 项') && enabled, t1)
  await page.screenshot({ path: join(OUT, 'recycle-selected.png'), clip: { x: 228, y: 52, width: 1204, height: 300 } })
  await page.keyboard.down('Control')
  await page.keyboard.press('a')
  await page.keyboard.up('Control')
  await sleep(300)
  const tAll = await headerText()
  const selectedRows = await page.evaluate(() => document.querySelectorAll('[data-recycle-row].selected').length)
  check('Ctrl+A：全部选中', tAll.includes(`已选 ${rowCount} 项`) && selectedRows === rowCount, `${selectedRows} / ${rowCount}`)
  await page.evaluate(() => document.querySelector('main section.cirrus-glass .overflow-y-auto').click())
  await sleep(200)
  const tNone = await headerText()
  check('点空白处清空选区', !tNone.includes('已选'), tNone)
  check('全程没有弹出确认框', await page.evaluate(() => ![...document.querySelectorAll('h2, h3')].some((h) => /彻底删除/.test(h.textContent))))
} catch (e) {
  check('脚本执行中断', false, String(e).slice(0, 300))
} finally {
  await browser.close()
}
if (errors.length) console.log('控制台报错：', errors.slice(0, 5))
const failed = results.filter((ok) => !ok).length
console.log(`合计 ${results.length} 项，失败 ${failed} 项；截图 → ${OUT}`)
process.exit(failed ? 1 : 0)
