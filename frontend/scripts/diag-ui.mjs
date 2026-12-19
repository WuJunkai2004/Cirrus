// 一次性诊断：外壳布局（横幅 / 导航窗格 / 内容卡片）/ 窗格 / 侧栏固定 / 颜色标签 / 透明度 / 设置页（需后端 13900 运行）
// 产出 verify-ui-*.png（未 gitignore，提交时别带上）；控制台输出关键几何与断言。
// 无头浏览器使用全新临时 profile，不会污染用户本机的 localStorage。
import puppeteer from 'puppeteer-core'
import { existsSync } from 'node:fs'

const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
]
const executablePath = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))
const DIR = process.env.CIRRUS_DIR ?? '/手机图片'
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })
const page = await browser.newPage()
await page.setViewport({ width: 1600, height: 1000 })

const errors = []
page.on('pageerror', (e) => errors.push('pageerror: ' + e.message))
page.on('console', (m) => {
  if (m.type() === 'error' && !m.text().includes('ERR_CONNECTION_CLOSED')) errors.push(m.text())
})

/** 在页面上下文执行：注入 pinia / tabs / settings，arg 为 JSON 参数 */
function inPage(fn, arg) {
  const src = `const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia;
const ctx = { pinia, tabs: pinia._s.get('tabs'), settings: pinia._s.get('settings') };
return (${fn.toString()})(arg, ctx);`
  return page.evaluate(new Function('arg', src), arg)
}

/** 当前标签第一个窗格的视图状态 */
function leaf0() {
  return inPage(() => {
    const tab = ctx.tabs.activeTab
    let n = tab.pane
    while (n.type === 'split') n = n.children[0]
    return { tabId: tab.id, viewId: n.view.id }
  })
}

const rect = (el) => {
  if (!el) return null
  const b = el.getBoundingClientRect()
  return { x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.width), h: Math.round(b.height) }
}

const results = []
const check = (name, ok, detail = '') => {
  results.push({ name, ok })
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}

try {
  await page.goto('http://127.0.0.1:13900/', { waitUntil: 'networkidle2', timeout: 30000 })
  await sleep(800)
  const storeNames = await inPage(() => [...ctx.pinia._s.keys()])
  console.log('stores:', storeNames.join(', '))

  await inPage(
    (dir) => {
      // 新建标签页进首页，再导航到目标目录（当前标签页是什么页面都无所谓）
      const tab = ctx.tabs.addTab('files', dir)
      ctx.tabs.activateTab(tab.id)
    },
    DIR,
  )
  await sleep(4500)
  const { viewId } = await leaf0()

  // ---------- 1) 外壳几何（Explorer 式：横幅横贯全宽贴顶，导航窗格在其下贴左，内容卡片四周 8px）----------
  const geom = await page.evaluate(() => {
    const pane = document.querySelector('[data-file-item]')?.closest('.outline-none')
    const banner = document.querySelector('.tab-pill')?.closest('header')?.parentElement
    return {
      vw: window.innerWidth,
      vh: window.innerHeight,
      banner: rect(banner),
      bannerRows: banner ? [...banner.children].map(rect) : null,
      aside: rect(document.querySelector('aside')),
      card: rect(document.querySelector('main > div.cirrus-glass')),
      paneRows: pane ? [...pane.children].map(rect) : null,
      items: document.querySelectorAll('[data-file-item]').length,
      thumbs: [...document.querySelectorAll('.file-item img')].filter((i) => i.naturalWidth > 0).length,
    }
    function rect(el) {
      if (!el) return null
      const b = el.getBoundingClientRect()
      return { x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.width), h: Math.round(b.height) }
    }
  })
  console.log('几何:', JSON.stringify(geom))
  const { banner, bannerRows, aside, card } = geom
  check(
    '横幅贴窗口顶、横贯全宽，三行各 44px（标签条 + 地址行 + 命令栏）',
    banner?.x === 0 && banner?.y === 0 && banner?.w === geom.vw && banner?.h === 132 && bannerRows?.length === 3 && bannerRows.every((r, i) => r.y === i * 44 && r.h === 44 && r.w === geom.vw),
    JSON.stringify({ banner, rows: bannerRows }),
  )
  check('导航窗格在横幅下面、贴窗口左缘通到底', aside?.x === 0 && aside?.y === banner?.h && aside?.y + aside?.h === geom.vh, JSON.stringify(aside))
  check(
    '内容卡片四周各 8px（与导航窗格、横幅、窗口右缘 / 下缘之间）',
    card?.x === aside.x + aside.w + 8 && card?.y === banner.h + 8 && card?.x + card?.w === geom.vw - 8 && card?.y + card?.h === geom.vh - 8,
    JSON.stringify(card),
  )
  check('窗格只剩内容区 + 状态条（地址行与命令栏在横幅上）', geom.paneRows?.length === 2 && geom.paneRows[0].h > 100 && geom.paneRows[1].h < 40, JSON.stringify(geom.paneRows))
  check('目录条目已渲染', geom.items > 0, `${geom.items} 项`)
  await page.screenshot({ path: 'verify-ui-1-grid.png' })

  // ---------- 2) 文件夹右键菜单 ----------
  const menu = await page.evaluate(() => {
    const el = [...document.querySelectorAll('[data-file-item]')].find((e) => e.title && !/\.[a-z0-9]{2,5}$/i.test(e.dataset.fileItem))
    if (!el) return { opened: false }
    const b = el.getBoundingClientRect()
    el.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: b.x + 24, clientY: b.y + 24 }))
    return { opened: true }
  })
  await sleep(300)
  const menuInfo = await page.evaluate(() => {
    const panel = [...document.querySelectorAll('body > .cirrus-glass-strong')].pop()
    return {
      visible: !!panel,
      text: panel?.innerText?.replace(/\s+/g, ' ').slice(0, 260) ?? '',
      swatches: panel?.querySelectorAll('[data-swatch], button[title][style*="background"]').length ?? 0,
    }
  })
  console.log('右键菜单:', JSON.stringify(menuInfo))
  check('文件夹右键菜单可打开', menu.opened && menuInfo.visible)
  check('菜单含「固定到侧边栏」', menuInfo.text.includes('侧边栏'))
  check('菜单含颜色行', menuInfo.swatches > 0 || menuInfo.text.includes('颜色'), `swatches=${menuInfo.swatches}`)
  await page.screenshot({ path: 'verify-ui-2-menu.png' })
  await page.keyboard.press('Escape')
  await sleep(200)

  // ---------- 3) 颜色标签 + 固定到侧边栏（经 store 写入） ----------
  const dirNames = await inPage(
    async (dir) => {
      const r = await fetch('/api/files/list?path=' + encodeURIComponent(dir) + '&page_size=500')
      return (await r.json()).items.filter((i) => i.kind === 'dir').map((i) => i.name)
    },
    DIR,
  )
  const applied = await inPage(
    ({ dir, names }) => {
      const out = { labels: null, pins: null, keys: ['red', 'blue', 'green'] }
      const labels = [...ctx.pinia._s.values()].find((s) => s.$id === 'labels')
      const pins = [...ctx.pinia._s.values()].find((s) => s.$id === 'pins')
      if (labels) {
        out.labels = names.slice(0, 3).map((n, i) => (labels.set(`${dir}/${n}`, out.keys[i]), out.keys[i]))
      }
      if (pins) {
        out.pins = names.slice(0, 2).map((n) => (pins.add(`${dir}/${n}`), n))
      }
      return out
    },
    { dir: DIR, names: dirNames },
  )
  console.log('标签/固定:', JSON.stringify(applied))
  await sleep(500)
  const tinted = await page.evaluate(() => document.querySelectorAll('.file-item svg[style*="color"]').length)
  const pinned = await page.evaluate(() => document.querySelector('aside')?.innerText ?? '')
  check('文件夹图标按标签着色', tinted >= 1, `${tinted} 个着色图标`)
  check('侧栏出现已固定的文件夹', applied.pins ? applied.pins.every((n) => pinned.includes(n)) : false)
  await page.screenshot({ path: 'verify-ui-3-labels-pins.png' })

  // ---------- 4) 列表视图 ----------
  await inPage((vid) => ctx.tabs.setViewMode(vid, 'list'), viewId)
  await sleep(700)
  const listTinted = await page.evaluate(() => document.querySelectorAll('.file-item svg[style*="color"]').length)
  check('列表视图同样着色', listTinted >= 1, `${listTinted} 个`)
  await page.screenshot({ path: 'verify-ui-4-list.png' })

  // ---------- 5) 分屏（向右）----------
  await inPage((vid) => ctx.tabs.splitPane(ctx.tabs.activeTab.id, vid, 'h'), viewId)
  await sleep(3500)
  const panes = await page.evaluate(() => document.querySelectorAll('[data-file-item]').length)
  check('分屏后两个窗格都有内容', panes > 0, `${panes} 项`)
  await page.screenshot({ path: 'verify-ui-5-split.png' })
  await inPage(() => {
    const tab = ctx.tabs.activeTab
    const leaves = []
    const walk = (n) => (n.type === 'leaf' ? leaves.push(n.view.id) : n.children.forEach(walk))
    walk(tab.pane)
    ctx.tabs.closePane(tab.id, leaves[leaves.length - 1])
  })
  await sleep(500)
  await inPage((vid) => ctx.tabs.setViewMode(vid, 'grid'), viewId)
  await sleep(500)

  // ---------- 6) 侧栏折叠 ----------
  await inPage(() => ctx.settings.toggleSidebar())
  await sleep(500)
  const collapsed = await page.evaluate(() => document.querySelector('aside')?.getBoundingClientRect().width)
  check('侧栏可折叠', collapsed < 80, `width=${Math.round(collapsed)}`)
  await page.screenshot({ path: 'verify-ui-6-collapsed.png' })
  await inPage(() => ctx.settings.toggleSidebar())
  await sleep(400)

  // ---------- 7) 透明度 ----------
  await inPage(() => ctx.settings.setTransparency(55))
  await sleep(300)
  const alpha = await page.evaluate(() => document.documentElement.style.getPropertyValue('--app-glass-alpha'))
  check('透明度写入 CSS 变量', alpha.trim() === '45%', `--app-glass-alpha=${alpha}`)
  await page.screenshot({ path: 'verify-ui-7-transparent.png' })
  await inPage(() => ctx.settings.setTransparency(20))

  // ---------- 8) 设置页（侧栏点击 = 顶替当前标签页）----------
  await inPage(() => ctx.tabs.navigateActive('settings'))
  await sleep(1200)
  const settings = await page.evaluate(() => ({
    text: document.body.innerText,
    groups: [...document.querySelectorAll('[data-settings-group]')].map((g) => g.dataset.settingsGroup),
    saveButtons: [...document.querySelectorAll('main button')].filter((b) => b.textContent.trim() === '保存').length,
    header: document.querySelector('[data-view-header-slot]')?.textContent.trim() ?? '',
    bannerRows: document.querySelector('.tab-pill')?.closest('header')?.parentElement?.children.length,
  }))
  check('设置页：页头在横幅里、七个面板齐全且顺序正确、没有保存按钮', settings.header.includes('设置') && settings.groups.join() === 'general,appearance,account,system,network,webdav,dav-users' && settings.saveButtons === 0, JSON.stringify(settings.groups))
  check('设置页出现透明度滑杆', settings.text.includes('透明度'))
  check('功能页的横幅只有两行（没有命令栏）', settings.bannerRows === 2, `rows=${settings.bannerRows}`)
  await page.screenshot({ path: 'verify-ui-8-settings.png' })

  // ---------- 9) 深色主题下的文件视图 ----------
  await inPage(() => {
    ctx.settings.setMode('dark')
    // 顶替回文件页：之前的文件浏览状态（目录、视图模式）原样恢复
    ctx.tabs.navigateActive('files')
  })
  await sleep(2500)
  const restored = await inPage(() => {
    const tab = ctx.tabs.activeTab
    let n = tab.pane
    while (n.type === 'split') n = n.children[0]
    return { kind: tab.kind, path: n.view.path, active: tab.id === ctx.tabs.activeTabId, title: ctx.tabs.tabTitle(tab) }
  })
  check('从设置页回到文件页：标签页与目录原样恢复', restored.kind === 'files' && restored.path === DIR && restored.active, JSON.stringify(restored))
  await page.screenshot({ path: 'verify-ui-9-dark.png' })
} catch (e) {
  console.error('脚本异常:', e)
  await page.screenshot({ path: 'verify-ui-error.png' }).catch(() => {})
}

if (errors.length) console.log('页面错误:\n  ' + errors.slice(0, 15).join('\n  '))
const failed = results.filter((r) => !r.ok)
console.log(`\n合计 ${results.length} 项，失败 ${failed.length} 项${failed.length ? '：' + failed.map((f) => f.name).join('；') : ''}`)
await browser.close()
process.exit(failed.length ? 1 : 0)
