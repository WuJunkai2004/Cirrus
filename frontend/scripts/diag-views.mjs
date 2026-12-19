// 一次性诊断：真实服务（默认 13900，可用 CIRRUS_API 换）上对「图片」「回收站」两页做**只读**验收。
// 图片页：外壳几何（横幅 / 导航窗格 / 内容卡片）、悬停、月份槽位（固定行、无底色、滚动切月、
// 标签随自带标题滚出顶缘淡入）、每月自带标题（静态行、无底色）、分段筛选、预览能打开；
// 回收站页：外壳几何、固定列头（不随滚动动、与行逐列对齐）、点选 / Ctrl+A 的「已选」胶囊。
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
  /** 顶替当前标签页为某种页面（侧栏点击走的就是这条） */
  const go = (kind, theme = 'light') =>
    page.evaluate(
      ({ kind, theme }) => {
        document.querySelector('#app').__vue_app__.config.globalProperties.$pinia._s.get('tabs').navigateActive(kind)
        document.documentElement.dataset.theme = theme
      },
      { kind, theme }
    )
  const rectOf = (sel) =>
    page.evaluate((s) => {
      const el = document.querySelector(s)
      if (!el) return null
      const b = el.getBoundingClientRect()
      return [b.left, b.top, b.right, b.bottom].map((v) => Math.round(v * 10) / 10)
    }, sel)
  /** 外壳内容卡片 = main 的直接子元素（App.vue 提供） */
  const CARD = 'main > div.cirrus-glass'
  const SCROLLER = `${CARD} .overflow-y-auto`
  const cardRect = () => rectOf(CARD)

  // ---------- 外壳几何（两页共用）----------
  const vh = 900
  const vw = 1440
  /** 横幅 = 标签条所在的玻璃块（在当前页面上量） */
  const bannerRect = () =>
    page.evaluate(() => {
      const b = document.querySelector('.tab-pill').closest('header').parentElement.getBoundingClientRect()
      return [b.left, b.top, b.right, b.bottom].map((v) => Math.round(v * 10) / 10)
    })

  const shellOk = async (card, rows) => {
    const banner = await bannerRect()
    const aside = await rectOf('aside')
    return (
      card[0] === aside[2] + 8 &&
      card[2] === vw - 8 &&
      card[3] === vh - 8 &&
      Math.abs(card[1] - (banner[3] + 8)) < 0.5 &&
      aside[1] === banner[3] &&
      aside[3] === vh &&
      banner[0] === 0 &&
      banner[2] === vw &&
      banner[3] === rows * 44
    )
  }

  // ---------- 图片页 ----------
  console.log('[图片页]')
  await go('gallery')
  await page.waitForSelector('.gallery-cell img', { timeout: 60000 })
  await sleep(4000)
  const gcard = await cardRect()
  check(
    '图片页：横幅 3 行通到窗口两边、导航窗格在其下贴左到底、内容卡片四周各留 8px',
    await shellOk(gcard, 3),
    JSON.stringify({ card: gcard })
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
    return {
      ring: after.boxShadow,
      transform: img ? getComputedStyle(img).transform : '',
      shadow: getComputedStyle(c).boxShadow,
    }
  })
  check(
    '悬停：描边变主题色（primary 45%）',
    /0\.407843 0\.396078 0\.776471 \/ 0\.45/.test(hover.ring),
    hover.ring.slice(0, 80)
  )
  check('悬停：图片放大', hover.transform !== 'none' && !/matrix\(1, 0, 0, 1,/.test(hover.transform), hover.transform)
  await page.screenshot({
    path: join(OUT, 'gallery-hover.png'),
    clip: { x: gcard[0], y: gcard[1], width: 700, height: 420 },
  })
  await page.mouse.move(10, 500)

  // 视频角标数量 = 视频数
  const stats = await page.evaluate(() => {
    const g = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia._s.get('gallery')
    return {
      all: g.items.length,
      video: g.items.filter((i) => i.media === 'video').length,
      badges: document.querySelectorAll('.gallery-badge').length,
      months: g.months.map((m) => m.key),
    }
  })
  check('视频格子都有角标', stats.badges === stats.video, `${stats.badges} 个角标 / ${stats.video} 个视频`)

  // 月份槽位：卡片顶部、滚动区外的固定行，没有自己的底色；滚动时切换成当前月
  const slotOf = () =>
    page.evaluate((sel) => {
      const slot = document.querySelector('.gallery-month-slot')
      const scroller = document.querySelector(sel)
      return {
        top: Math.round(slot.getBoundingClientRect().top),
        text: slot.textContent.replace(/\s+/g, ' ').trim(),
        bg: getComputedStyle(slot).backgroundColor,
        aboveScroller: slot.getBoundingClientRect().bottom <= scroller.getBoundingClientRect().top + 0.5,
        scrollTop: scroller.scrollTop,
      }
    }, SCROLLER)
  const slot0 = await slotOf()
  check(
    '月份槽位在滚动区外、紧贴其上，且没有自己的底色',
    slot0.aboveScroller && slot0.bg === 'rgba(0, 0, 0, 0)',
    JSON.stringify(slot0)
  )

  // 槽位文字在 40px 行内垂直居中：外层行居中、内层行负责片段间基线对齐
  const slotCenter = await page.evaluate(() => {
    const slot = document.querySelector('.gallery-month-slot')
    const line = slot?.querySelector('.gallery-month-line')
    if (!slot || !line) return null
    const s = slot.getBoundingClientRect()
    const l = line.getBoundingClientRect()
    const spans = [...line.querySelectorAll('span')].map((x) => x.getBoundingClientRect())
    const u = spans.length
      ? { top: Math.min(...spans.map((r) => r.top)), bottom: Math.max(...spans.map((r) => r.bottom)) }
      : null
    return { lineGap: [l.top - s.top, s.bottom - l.bottom], spanGap: u ? [u.top - s.top, s.bottom - u.bottom] : null }
  })
  check(
    '槽位文字在 40px 行内垂直居中（内层行与文字 span 的上下留白差都 ≤ 2px）',
    slotCenter != null &&
      Math.abs(slotCenter.lineGap[0] - slotCenter.lineGap[1]) <= 2 &&
      slotCenter.spanGap != null &&
      Math.abs(slotCenter.spanGap[0] - slotCenter.spanGap[1]) <= 2,
    JSON.stringify(slotCenter)
  )

  // 每月自带标题（滚动区里、随内容滚走）：第一个月没有，后续月份节开头有；静态行、无底色
  const heads = await page.evaluate(() => {
    const secs = [...document.querySelectorAll('.gallery-month')]
    return {
      firstHasHead: secs[0]?.querySelector('[data-gallery-month-head]') != null,
      rest: secs.slice(1).map((s) => {
        const h = s.querySelector('[data-gallery-month-head]')
        return h && s.firstElementChild === h
          ? {
              key: h.getAttribute('data-gallery-month-head'),
              pos: getComputedStyle(h).position,
              bg: getComputedStyle(h).backgroundColor,
              text: h.textContent.replace(/\s+/g, ' ').trim(),
              // 标题文字相对本节网格左缘的偏移：应为 0（同一列）
              dx:
                h.querySelector('span').getBoundingClientRect().left -
                s.querySelector('.gallery-grid').getBoundingClientRect().left,
            }
          : null
      }),
    }
  })
  check('第一个月份节没有自带标题（顶部槽位就是它的标题）', !heads.firstHasHead, JSON.stringify(heads.firstHasHead))
  if (heads.rest.length > 0)
    check(
      '后续月份节开头都有自带标题：静态行、无底色、与网格左对齐',
      heads.rest.every((h) => h && h.pos === 'static' && h.bg === 'rgba(0, 0, 0, 0)' && Math.abs(h.dx) <= 1),
      JSON.stringify(heads.rest)
    )
  else console.log('SKIP  每月自带标题（只有一个月份节）')
  if (stats.months.length >= 2) {
    // 把窗口压矮，让后面的月份有可能滚到视口顶端（最后一个月往往不满一屏，900px 高时滚到底
    // 视口顶端仍可能停在倒数第二个月里——那时槽位不换是正确的）。循环逼近：月份节带
    // content-visibility，滚过去才知道真实高度。
    await page.setViewport({ width: vw, height: 560, deviceScaleFactor: 1 })
    await sleep(600)
    await page.evaluate((sel) => {
      const s = document.querySelector(sel)
      let last = -1
      const step = () => {
        s.scrollTop = s.scrollHeight
        if (s.scrollTop !== last) {
          last = s.scrollTop
          setTimeout(step, 150)
        }
      }
      step()
    }, SCROLLER)
    await sleep(2500)
    const slotBottom = await slotOf()
    // 期望值按界面自己的规则从几何算：顶缘已滚过滚动区顶的最后一个月份节
    const expected = await page.evaluate((sel) => {
      const s = document.querySelector(sel)
      const top = s.getBoundingClientRect().top + 1
      const secs = [...s.querySelectorAll('.gallery-month')]
      let idx = 0
      for (let i = 0; i < secs.length; i++) {
        if (secs[i].getBoundingClientRect().top <= top) idx = i
        else break
      }
      return { idx, reached: secs[1].getBoundingClientRect().top <= top, maxScroll: s.scrollHeight - s.clientHeight }
    }, SCROLLER)
    const lastLabel = `${Number(stats.months[stats.months.length - 1].slice(5, 7))} 月`
    check(
      '压矮窗口后滚到底：槽位按几何规则显示当前月（最后一个月不满一屏时可能是倒数第二个月）',
      slotBottom.top === slot0.top &&
        expected.reached &&
        slotBottom.text.includes(`${Number(stats.months[expected.idx].slice(5, 7))} 月`) &&
        slotBottom.text !== slot0.text,
      JSON.stringify({ slotBottom, expected, months: stats.months.length })
    )
    check(
      '最后一个月的顶缘滚得到视口顶端时，槽位显示它',
      await (async () => {
        // 最后一个月通常不满一屏：按它的高度把窗口压到刚好能让它的顶缘滚到滚动区顶
        // （内容卡片下边距 8px；最后一个月的底边就是滚动内容的底边，底下没有余量）
        const vp = await page.evaluate((sel) => {
          const s = document.querySelector(sel)
          const secs = s.querySelectorAll('.gallery-month')
          const h = secs[secs.length - 1].getBoundingClientRect().height
          return Math.max(220, Math.round(s.getBoundingClientRect().top + h - 8))
        }, SCROLLER)
        await page.setViewport({ width: vw, height: vp, deviceScaleFactor: 1 })
        await sleep(600)
        await page.evaluate((sel) => document.querySelector(sel).scrollTo(0, 999999), SCROLLER)
        await sleep(900)
        const t = await slotOf()
        return t.text.includes(lastLabel)
      })(),
      lastLabel
    )
    await page.screenshot({ path: join(OUT, 'gallery-scrolled.png') })
    await page.setViewport({ width: vw, height: vh, deviceScaleFactor: 1 })
    await sleep(600)
    await page.evaluate((sel) => document.querySelector(sel).scrollTo(0, 0), SCROLLER)
    await sleep(600)
    const slotTop = await slotOf()
    check(
      '滚回顶部：槽位回到第一个月',
      slotTop.scrollTop === 0 && slotTop.text.includes(`${Number(stats.months[0].slice(5, 7))} 月`),
      JSON.stringify(slotTop)
    )

    // 标签淡入：槽位标签透明度 = 当前月自带标题滚出滚动区顶缘的比例（精确 scrollTo）。
    // 第二个月份节顶缘在滚动内容里的坐标每次现场量（content-visibility 只在远离视口时才
    // 改布局，这里只往深处走一点点，几何稳定）
    const fadeProbe = (dy) =>
      page.evaluate(
        ({ sel, dy }) => {
          const cont = document.querySelector(sel)
          const sec = cont.querySelectorAll('.gallery-month')[1]
          const at = sec.getBoundingClientRect().top - cont.getBoundingClientRect().top + cont.scrollTop
          cont.scrollTo(0, at + dy)
        },
        { sel: SCROLLER, dy }
      )
    const fadeState = () =>
      page.evaluate((sel) => {
        const slot = document.querySelector('.gallery-month-slot')
        const line = slot?.querySelector('.gallery-month-line')
        return {
          label: slot ? slot.textContent.replace(/\s+/g, ' ').trim() : null,
          opacity: line ? Number(getComputedStyle(line).opacity) : null,
          scrollTop: document.querySelector(sel).scrollTop,
        }
      }, SCROLLER)
    const m1 = `${Number(stats.months[1].slice(5, 7))} 月`
    const m0 = `${Number(stats.months[0].slice(5, 7))} 月`
    await sleep(300)
    await fadeProbe(42)
    await sleep(500)
    const f1 = await fadeState()
    check(
      '第二个月标题完全滚出顶缘：槽位显示它、标签透明度 1',
      f1.label.includes(m1) && f1.opacity === 1,
      JSON.stringify(f1)
    )
    await fadeProbe(20)
    await sleep(500)
    const f2 = await fadeState()
    check(
      '标题滚出一半：槽位标签透明度 ≈ 0.5',
      f2.opacity != null && Math.abs(f2.opacity - 0.5) <= 0.15,
      JSON.stringify(f2)
    )
    await fadeProbe(-80)
    await sleep(500)
    const f3 = await fadeState()
    check('自带标题还在视口里时槽位仍显示上一个月', f3.label.includes(m0) && !f3.label.includes(m1), JSON.stringify(f3))
    await page.evaluate((sel) => document.querySelector(sel).scrollTo(0, 0), SCROLLER)
    await sleep(300)

    // ---------- 月份刻度条（右缘覆盖层，只读）----------
    // 静止 hidden → 指针到右缘 shown → 条数 = 月份数 → 悬停第二条出胶囊 → 点击对齐。
    // 全程只滚动 / 悬停 / 点击刻度，不动任何真实条目。
    await sleep(600) // 等滚动的 800ms 显示窗走完，回到静止态
    const rail0 = await page.evaluate(() => {
      const rail = document.querySelector('[data-gallery-rail]')
      const card = document.querySelector('main > div.cirrus-glass')
      const cont = card?.querySelector('.overflow-y-auto')
      const ticks = [...(rail?.querySelectorAll('[data-gallery-rail-tick]') ?? [])]
      const r = (el) => {
        if (!el) return null
        const b = el.getBoundingClientRect()
        return { left: b.left, top: b.top, right: b.right, bottom: b.bottom }
      }
      return {
        state: rail?.getAttribute('data-state') ?? null,
        canClick: rail?.classList.contains('can-click') ?? false,
        count: ticks.length,
        firstCurrent: ticks[0]?.getAttribute('data-current') === '1',
        sb: cont ? cont.offsetWidth - cont.clientWidth : null,
        cont: r(cont),
        rail: r(rail),
        tick2: r(ticks[1]),
        gridRight: card?.querySelector('.gallery-month .gallery-grid')?.getBoundingClientRect().right ?? null,
        currentLine: r(document.querySelector('[data-gallery-rail-tick][data-current="1"] .gallery-rail-line')),
      }
    })
    check(
      '刻度条：静止时逻辑态 hidden、不可交互',
      rail0.state === 'hidden' && !rail0.canClick,
      JSON.stringify({ state: rail0.state, canClick: rail0.canClick })
    )
    check(
      '刻度条：右缘在滚动条左缘左侧、长刻度不进格子区域',
      rail0.cont != null &&
        rail0.rail != null &&
        rail0.currentLine != null &&
        rail0.rail.right <= rail0.cont.right - rail0.sb - 0.5 &&
        rail0.currentLine.left >= rail0.gridRight - 0.5,
      JSON.stringify({
        railRight: rail0.rail?.right,
        sbLeft: rail0.cont ? rail0.cont.right - rail0.sb : null,
        lineLeft: rail0.currentLine?.left,
        gridRight: rail0.gridRight,
      })
    )
    await page.mouse.move(rail0.cont.right - 12, rail0.cont.bottom - 60, { steps: 3 })
    await sleep(400)
    const rail1 = await page.evaluate(() => ({
      state: document.querySelector('[data-gallery-rail]')?.getAttribute('data-state') ?? null,
      count: document.querySelectorAll('[data-gallery-rail-tick]').length,
      firstCurrent: document.querySelector('[data-gallery-rail-tick]')?.getAttribute('data-current') === '1',
    }))
    check(
      `刻度条：指针到右缘显示、条数 = 月份数（${stats.months.length}）、当前月 = 第一个月`,
      rail1.state === 'shown' && rail1.count === stats.months.length && rail1.firstCurrent,
      JSON.stringify(rail1)
    )
    if (rail0.tick2) {
      await page.mouse.move((rail0.tick2.left + rail0.tick2.right) / 2, (rail0.tick2.top + rail0.tick2.bottom) / 2, {
        steps: 2,
      })
      await sleep(200)
      const label = await page.evaluate(
        () => document.querySelector('[data-gallery-rail-label]')?.textContent.replace(/\s+/g, ' ').trim() ?? null
      )
      check('刻度条：悬停第二条出现月份胶囊', label != null && label.includes('月'), label)
      await page.mouse.click((rail0.tick2.left + rail0.tick2.right) / 2, (rail0.tick2.top + rail0.tick2.bottom) / 2)
      await sleep(800)
      const jumped = await page.evaluate((sel) => {
        const cont = document.querySelector(sel)
        const sec = cont.querySelectorAll('.gallery-month')[1]
        const slot = document.querySelector('.gallery-month-slot')
        const line = slot?.querySelector('.gallery-month-line')
        return {
          align: sec.getBoundingClientRect().top - cont.getBoundingClientRect().top,
          label: slot?.textContent.replace(/\s+/g, ' ').trim() ?? null,
          opacity: line ? Number(getComputedStyle(line).opacity) : null,
          secondCurrent: document.querySelectorAll('[data-gallery-rail-tick]')[1]?.getAttribute('data-current') === '1',
        }
      }, SCROLLER)
      check(
        '刻度条：点击第二条后该月自带标题整行滚出顶缘（节顶缘在滚动区顶缘上方 40px，±1px）、槽位完全可见、高亮切过去',
        Math.abs(jumped.align + 40) <= 1 &&
          jumped.label.includes('月') &&
          Math.abs(jumped.opacity - 1) <= 0.05 &&
          jumped.secondCurrent,
        JSON.stringify(jumped)
      )
      // 收尾：回顶，把指针移开（后面的筛选 / 预览用例在顶部开始）
      await page.evaluate((sel) => document.querySelector(sel).scrollTo(0, 0), SCROLLER)
      await page.mouse.move(10, 500)
      await sleep(300)
    }
  } else {
    console.log('SKIP  滚动切月与月份刻度条（相册只有一个月，滚不出第二个月）')
  }

  // 分段筛选
  const clickSeg = (label) =>
    page.evaluate((l) => {
      const b = [...document.querySelectorAll('.gallery-seg-item')].find((x) => x.textContent.trim() === l)
      b.click()
    }, label)
  const HEADER = '[data-view-header-slot]'
  // 还原 / 彻底删除的动作按钮在横幅第 3 行的命令栏里（页头只有标题与数量 / 已选胶囊）
  const COMMAND = '[data-view-command-slot]'
  const countText = () =>
    page.evaluate((s) => document.querySelector(s).textContent.replace(/\s+/g, ' ').trim(), HEADER)
  await clickSeg('视频')
  await sleep(400)
  const videoState = await page.evaluate(
    (s) => ({
      cells: document.querySelectorAll('.gallery-cell').length,
      badges: document.querySelectorAll('.gallery-badge').length,
      text: document.querySelector(s).textContent.replace(/\s+/g, ' ').trim(),
    }),
    HEADER
  )
  check(
    '筛「视频」：只剩视频、数量跟随',
    videoState.cells === stats.video &&
      videoState.badges === stats.video &&
      videoState.text.includes(`${stats.video} 项`),
    JSON.stringify(videoState)
  )
  await page.screenshot({ path: join(OUT, 'gallery-filter-video.png') })
  await clickSeg('图片')
  await sleep(400)
  const imageCount = await page.evaluate(() => document.querySelectorAll('.gallery-cell').length)
  check(
    '筛「图片」：数量 = 图片数',
    imageCount === stats.all - stats.video,
    `${imageCount} / ${stats.all - stats.video}`
  )
  await clickSeg('全部')
  await sleep(400)

  // 预览能打开（点第一张），Esc 关闭
  await page.evaluate((sel) => document.querySelector(sel).scrollTo(0, 0), SCROLLER)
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
  check('回收站页：外壳几何与图片页完全一致', await shellOk(rcard, 3), JSON.stringify(rcard))
  const cols = await page.evaluate(() => {
    const edgesOf = (el) =>
      [...el.children].map((c) => {
        const b = c.getBoundingClientRect()
        return [Math.round(b.left * 10) / 10, Math.round(b.right * 10) / 10]
      })
    const head = document.querySelector('[data-recycle-head] .recycle-grid')
    const row = document.querySelector('[data-recycle-row]')
    return { head: edgesOf(head), row: edgesOf(row) }
  })
  check(
    '列头与行的四列左右缘都对齐（列头补上了滚动条宽度）',
    cols.head.every((e, i) => e[0] === cols.row[i][0] && e[1] === cols.row[i][1]),
    JSON.stringify(cols)
  )
  const headGap = await page.evaluate(() => {
    const spans = [...document.querySelectorAll('[data-recycle-head] .recycle-grid span')]
    return Math.round(spans[2].getBoundingClientRect().left - spans[1].getBoundingClientRect().right)
  })
  check('列头「大小」与「删除时间」之间留出间距（≥ 16px）', headGap >= 16, `${headGap}px`)

  // 固定列头：在滚动区外，滚动时纹丝不动、没有自己的底色
  const headState = () =>
    page.evaluate((sel) => {
      const scroller = document.querySelector(sel)
      const head = document.querySelector('[data-recycle-head]')
      return {
        head: Math.round(head.getBoundingClientRect().top),
        scroller: Math.round(scroller.getBoundingClientRect().top),
        scrollTop: scroller.scrollTop,
        bg: getComputedStyle(head).backgroundColor,
      }
    }, SCROLLER)
  const head0 = await headState()
  check(
    '列头在滚动区外、紧贴其上，且没有自己的底色',
    head0.head < head0.scroller && head0.bg === 'rgba(0, 0, 0, 0)',
    JSON.stringify(head0)
  )
  await page.evaluate((sel) => document.querySelector(sel).scrollTo(0, 600), SCROLLER)
  await sleep(500)
  const head1 = await headState()
  check('滚动后列头不动（行从它下面穿过）', head1.scrollTop > 0 && head1.head === head0.head, JSON.stringify(head1))
  await page.screenshot({ path: join(OUT, 'recycle-scrolled.png') })
  await page.evaluate((sel) => document.querySelector(sel).scrollTo(0, 0), SCROLLER)
  await sleep(300)

  // 点选 / Ctrl+A
  const rowCount = await page.evaluate(() => document.querySelectorAll('[data-recycle-row]').length)
  const headerText = () =>
    page.evaluate((s) => document.querySelector(s).textContent.replace(/\s+/g, ' ').trim(), HEADER)
  await page.click('[data-recycle-row]')
  await sleep(200)
  const t1 = await headerText()
  const enabled = await page.evaluate((s) => {
    const btns = [...document.querySelectorAll(`${s} button`)].filter((b) => /还原|彻底删除/.test(b.textContent))
    return btns.length === 2 && btns.every((b) => !b.disabled)
  }, COMMAND)
  check('点选一行：页头出现「已选 1 项」、命令栏「还原」「彻底删除」可用', t1.includes('已选 1 项') && enabled, t1)
  await page.screenshot({
    path: join(OUT, 'recycle-selected.png'),
    clip: { x: 0, y: 0, width: vw, height: rcard[1] + 260 },
  })
  await page.keyboard.down('Control')
  await page.keyboard.press('a')
  await page.keyboard.up('Control')
  await sleep(300)
  const tAll = await headerText()
  const selectedRows = await page.evaluate(() => document.querySelectorAll('[data-recycle-row].selected').length)
  check(
    'Ctrl+A：全部选中',
    tAll.includes(`已选 ${rowCount} 项`) && selectedRows === rowCount,
    `${selectedRows} / ${rowCount}`
  )
  await page.evaluate((sel) => document.querySelector(sel).click(), SCROLLER)
  await sleep(200)
  const tNone = await headerText()
  check('点空白处清空选区', !tNone.includes('已选'), tNone)
  check(
    '全程没有弹出确认框',
    await page.evaluate(() => ![...document.querySelectorAll('h2, h3')].some((h) => /彻底删除/.test(h.textContent)))
  )
} catch (e) {
  check('脚本执行中断', false, String(e).slice(0, 300))
} finally {
  await browser.close()
}
if (errors.length) console.log('控制台报错：', errors.slice(0, 5))
const failed = results.filter((ok) => !ok).length
console.log(`合计 ${results.length} 项，失败 ${failed} 项；截图 → ${OUT}`)
process.exit(failed ? 1 : 0)
